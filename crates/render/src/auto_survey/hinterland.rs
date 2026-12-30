//! Visual extension for a runtime survey. Samples occupy the same two RGBA
//! planes as an authored V5 terrain. No outside cells enter the voxel world.
use super::{PITCH, Vec2, Vec3, smoothstep, to_u8};

struct Shelf<'a> {
    size: Vec2,
    nx: usize,
    nz: usize,
    edge: &'a [f32],
    datum: f32,
    seed: u32,
    scale: f32,
    uplands: [Vec<f32>; 4],
}

#[inline]
fn hash(x: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e3779b9) ^ (z as u32).wrapping_mul(0x85ebca6b) ^ seed;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    ((h ^ (h >> 16)) >> 8) as f32 * (2. / 16777216.) - 1.
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn field(p: Vec2, seed: u32) -> f32 {
    let i = p.floor();
    let [x, z] = i.as_ivec2().to_array();
    let t = p - i;
    let f = t * t * (Vec2::splat(3.) - t * 2.);
    mix(
        mix(hash(x, z, seed), hash(x + 1, z, seed), f.x),
        mix(hash(x, z + 1, seed), hash(x + 1, z + 1, seed), f.x),
        f.y,
    )
}

// The immediate rim can be flat even where a high range rises behind it.
// Keep one broad elevation per edge sample. Require three consecutive
// inland measurements of dry natural ground to reject props and needles.
fn uplands(cols: &[[u16; 4]], nx: usize, nz: usize, datum: f32) -> [Vec<f32>; 4] {
    let depth = (nx.min(nz) / 8).min(12);
    std::array::from_fn(|side| {
        if depth < 6 {
            return Vec::new();
        }
        let count = if side < 2 { nx } else { nz };
        let mut sustained = vec![0.0_f32; count];
        for (i, peak) in sustained.iter_mut().enumerate() {
            let (mut prev, mut before) = (0.0_f32, 0.0_f32);
            for j in 0..depth {
                let index = match side {
                    0 => j * nx + i,
                    1 => (nz - 1 - j) * nx + i,
                    2 => i * nx + j,
                    _ => i * nx + nx - 1 - j,
                };
                let [h, mat, water, flags] = cols[index];
                let relief = if matches!(mat, 6 | 7) && water <= h && flags & 2 == 0 {
                    (f32::from(h) - datum).max(0.)
                } else {
                    0.
                };
                *peak = (*peak).max(relief.min(prev).min(before));
                (before, prev) = (prev, relief);
            }
        }
        // Triangular filter over 14.4 m along the strike. Zero extension at
        // corners is deliberate. Each side tapers out before the diagonal.
        (0..count)
            .map(|i| {
                let mut sum = 0.;
                for j in i.saturating_sub(4)..=(i + 4).min(count - 1) {
                    sum += (5 - i.abs_diff(j)) as f32 * sustained[j];
                }
                sum / 25.
            })
            .collect()
    })
}

impl Shelf<'_> {
    // Transfer broad relief to an offset spur of the exterior fold.
    // Keep the first survey step, subtract existing gullies and retain the
    // sightline envelope. Do not mirror local peaks across the boundary.
    fn spur(&self, q: Vec2, d: f32, rim: f32, bend: f32, signal: f32, rise: f32) -> f32 {
        let pitch = PITCH as f32;
        if d <= pitch || d >= self.scale * 0.52 {
            return rise;
        }
        let (side, s, length) = if q.x == 0. || q.x == self.size.x {
            (2 + usize::from(q.x > 0.), q.y, self.size.y)
        } else {
            (usize::from(q.y > 0.), q.x, self.size.x)
        };
        let line = &self.uplands[side];
        if line.is_empty() || s <= 0. || s >= length {
            return rise;
        }
        let direction = if self.seed & (1 << side) != 0 { 1. } else { -1. };
        let along = s + direction * d * (0.21 + 0.34 * bend);
        let i = (along / pitch - 0.5).clamp(0., (line.len() - 1) as f32);
        let j = i as usize;
        let relief = mix(line[j], line[(j + 1).min(line.len() - 1)], i - j as f32);
        let mass = relief - (rim - self.datum).max(0.) - pitch;
        if mass <= 6. {
            return rise;
        }
        let reach = 6. * pitch;
        let gain = smoothstep(0., reach, s.min(length - s))
            * smoothstep(pitch, reach, d)
            * (1. - smoothstep(0.24 * self.scale, 0.52 * self.scale, d))
            * smoothstep(6., 55., mass);
        let crest = (mass * (0.22 + 0.51 * signal)).min((0.105 + 0.13 * signal) * d);
        let delta = crest - rise.max(0.);
        rise + gain * delta.max(0.68 * delta)
    }

    fn border(&self, p: Vec2) -> f32 {
        let q = (p / PITCH as f32 - Vec2::splat(0.5)).clamp(
            Vec2::ZERO,
            Vec2::new((self.nx - 1) as f32, (self.nz - 1) as f32),
        );
        let i = q.floor();
        let [x, z] = i.as_uvec2().to_array().map(|v| v as usize);
        let f = q - i;
        let row = |j| {
            let r = &self.edge[j * self.nx..(j + 1) * self.nx];
            mix(r[x], r[(x + 1).min(self.nx - 1)], f.x)
        };
        mix(row(z), row((z + 1).min(self.nz - 1)), f.y)
    }

    fn height(&self, p: Vec2) -> f32 {
        let q = p.clamp(Vec2::ZERO, self.size);
        let d = p.distance(q);
        // Continue the *same* spur across the rim. Splay its shoulders and fade
        // to the local datum before that single column becomes a long fin.
        let shoulder = (p - q).perp() * 0.43;
        let rim =
            self.border(q) * 0.56 + (self.border(q + shoulder) + self.border(q - shoulder)) * 0.22;
        let seat = mix(rim, self.datum, smoothstep(0., self.scale * 0.49, d));

        // Oblique ridges cut by tributaries. The map aspect affects only the
        // packing coordinates. The physical wavelength is the same on both axes.
        let t = p / self.scale;
        let bend = field(t * 1.8, self.seed);
        let a = t.dot(Vec2::new(0.8, 0.6));
        let b = t.dot(Vec2::new(-0.6, 0.8));
        let belt = Vec2::new(a + 0.27 * bend, b - 0.11 * bend);
        let rock = field(belt * Vec2::new(1.6, 4.1), self.seed ^ 0x3412);
        let fold = field(belt * Vec2::new(4.5, 8.7), self.seed ^ 0x917e);
        let notch = field(belt * Vec2::new(14.3, 7.2), self.seed ^ 0x36a7);
        let rib = (1. - (rock + 0.23 * fold).abs()).max(0.);
        let relief = (0.14 + 0.30 * bend + 0.63 * rib * rib + 0.21 * fold
            - 0.18 * (1. - notch.abs()).powi(3))
        .clamp(-0.32, 1.);
        let shoulder = mix(0.05, 0.21, smoothstep(0., self.scale * 0.67, d));
        let rise = self.scale * shoulder * relief;
        // Preserve the camera's downhill sightline and keep the immediate
        // margin traversable by the eye even on a 100 m battlefield.
        let rise = rise.clamp(-d * 0.14, d * 0.24);
        let signal = smoothstep(0.04, 0.89, rib - 0.35 * fold + 0.24 * notch);
        (seat + self.spur(q, d, rim, bend, signal, rise)).clamp(1., u16::MAX as f32)
    }
}

// Recover the world-space slope from the two actual texture tangents. On
// a packed side strip, radial and along-edge directions are not orthogonal.
fn plane(
    dst: &mut [u8],
    width: usize,
    height: usize,
    shelf: &Shelf<'_>,
    position: impl Fn(usize, usize) -> Vec2,
    bounds: &mut [u16; 2],
) {
    let mut h = Vec::with_capacity(width * height);
    for j in 0..height {
        for i in 0..width {
            h.push(shelf.height(position(i, j)));
        }
    }
    for j in 0..height {
        let top = j.saturating_sub(1);
        let bottom = (j + 1).min(height - 1);
        for i in 0..width {
            let left = i.saturating_sub(1);
            let right = (i + 1).min(width - 1);
            let a = position(right, j) - position(left, j);
            let b = position(i, bottom) - position(i, top);
            let da = h[j * width + right] - h[j * width + left];
            let db = h[bottom * width + i] - h[top * width + i];
            let det = a.perp_dot(b);
            let gx = (b.y * da - a.y * db) / det;
            let gz = (a.x * db - b.x * da) / det;
            let normal = Vec3::new(-gx, 1., -gz).normalize();
            let k = j * width + i;
            let y = h[k].round() as u16;
            bounds[0] = bounds[0].min(y);
            bounds[1] = bounds[1].max(y);
            let [lo, hi] = y.to_le_bytes();
            dst[4 * k..4 * k + 4].copy_from_slice(&[
                lo,
                hi,
                to_u8(0.5 + 0.5 * normal.x),
                to_u8(0.5 + 0.5 * normal.z),
            ]);
        }
    }
}

pub(super) fn pack(
    pixels: &mut [u8],
    heights: &[f32],
    cols: &[[u16; 4]],
    nx: usize,
    nz: usize,
    datum: f32,
    key: u64,
) -> [u16; 2] {
    let grid = Vec2::new(nx as f32, nz as f32);
    let size = grid * PITCH as f32;
    let shelf = Shelf {
        size,
        nx,
        nz,
        edge: heights,
        uplands: if std::env::var("RTS_RIM_UPLANDS").as_deref() == Ok("1") {
            uplands(cols, nx, nz, datum)
        } else {
            std::array::from_fn(|_| Vec::new())
        },
        datum,
        seed: (key ^ (key >> 32)) as u32,
        scale: (size.min_element() * 0.82).clamp(380., 3600.),
    };
    let n = nx.max(nz) as f32;
    let len = nx * nz * 4;
    let mut bounds = [u16::MAX, 0];
    // The coarse plane covers [-2,3] in map UV. Layer 12 remains untouched.
    plane(
        &mut pixels[11 * len..12 * len],
        nx,
        nz,
        &shelf,
        |i, j| {
            let cell = Vec2::new(i as f32 + 0.5, j as f32 + 0.5);
            (cell * 5. - grid * 2.) * PITCH as f32
        },
        &mut bounds,
    );
    let rows = nz / 4;
    if rows >= 12 {
        let belt = &mut pixels[13 * len..14 * len];
        for side in 0..4 {
            let bytes = nx * rows * 4;
            plane(
                &mut belt[side * bytes..(side + 1) * bytes],
                nx,
                rows,
                &shelf,
                |i, j| {
                    let r = j as f32 / n;
                    let along = i as f32 / (nx - 1) as f32 * (1. + 2. * r) - r;
                    let outside = if side % 2 == 0 { -r } else { 1. + r };
                    let uv = if side < 2 {
                        Vec2::new(along, outside)
                    } else {
                        Vec2::new(outside, along)
                    };
                    uv * size
                },
                &mut bounds,
            );
        }
    }
    // Frustum culling must include heights touched by the join, including
    // narrow spurs that fall between two packed strip samples.
    for i in 0..nx {
        for index in [i, (nz - 1) * nx + i] {
            let y = heights[index] as u16;
            bounds[0] = bounds[0].min(y);
            bounds[1] = bounds[1].max(y);
        }
    }
    for j in 0..nz {
        for index in [j * nx, (j + 1) * nx - 1] {
            let y = heights[index] as u16;
            bounds[0] = bounds[0].min(y);
            bounds[1] = bounds[1].max(y);
        }
    }
    bounds
}

#[cfg(test)]
mod tests {
    use super::super::{STOCK_SUNS, landscape_with_suns, synthesize};
    use modding::range::RangeLayout;

    #[test]
    fn uplands_require_a_sustained_dry_rise_on_natural_ground() {
        let (nx, nz) = (80, 56);
        let mut cols = vec![[80, 7, 0, 0]; nx * nz];
        let mut fill = |col: [u16; 4], rows: usize| {
            for j in 2..2 + rows {
                cols[j * nx + 20..j * nx + 60].fill(col);
            }
            super::uplands(&cols, nx, nz, 80.)
        };
        assert_eq!(fill([180, 6, 0, 0], 2)[0][40], 0.);
        for col in [[180, 6, 181, 0], [180, 7, 0, 2], [180, 17, 0, 0], [180, 8, 0, 0]] {
            assert_eq!(fill(col, 3)[0][40], 0.);
        }
        let a = fill([180, 6, 0, 0], 3);
        assert_eq!(a[0][40], 100.);
        assert_eq!(a[0][19], 40.);
        assert!(a[1..].iter().flatten().all(|v| *v == 0.));
        let tiny = super::uplands(&[[140, 6, 0, 0]; 64], 8, 8, 80.);
        assert!(tiny.iter().all(Vec::is_empty));
    }

    #[test]
    fn spur_joins_the_rim_without_exceeding_the_sightline() {
        use super::{Shelf, Vec2};
        let shelf = Shelf {
            size: Vec2::splat(1536.),
            nx: 96,
            nz: 96,
            edge: &[],
            datum: 112.,
            seed: 4,
            scale: 1260.,
            uplands: std::array::from_fn(|_| vec![140.; 96]),
        };
        let width = shelf.size.x;
        for q in [Vec2::new(0., 640.), Vec2::new(width, 640.),
                  Vec2::new(640., 0.), Vec2::new(640., width)] {
            assert!(shelf.spur(q, 200., 112., 0., 0.9, 0.) > 32.);
            assert_eq!(shelf.spur(q, 200., 250., 0., 0.9, 5.), 5.);
            for d in [0., 16., 32., 80., 200., 300., 490., 700.] {
                for k in [-0.14, -0.08, 0., 0.12, 0.24] {
                    for signal in [0., 0.5, 1.] {
                        let h = shelf.spur(q, d, 112., -0.15, signal, d * k);
                        assert!(h >= -0.14 * d - 1e-4 && h <= 0.24 * d + 1e-4);
                        if d <= 16. || d >= 700. {
                            assert_eq!(h, d * k);
                        }
                        assert_eq!(shelf.spur(Vec2::ZERO, d, 112., 0., signal, d * k), d * k);
                    }
                }
            }
        }
    }

    #[test]
    fn runtime_hinterland_keeps_the_interior_and_matches_all_four_sides() {
        for source in [
            include_str!("../../../../data/range-mycelium-branches.ron"),
            include_str!("../../../../data/range-living-veins.ron"),
        ] {
            let map = RangeLayout::from_ron(source).unwrap();
            let base = synthesize(&map).unwrap();
            let full = landscape_with_suns(&map, STOCK_SUNS).unwrap();
            assert_eq!(
                full.pixels(),
                landscape_with_suns(&map, STOCK_SUNS).unwrap().pixels()
            );
            assert_eq!(base.key, full.key);
            assert_eq!(base.layers(), full.layers());
            let [nx, nz] = full.grid().map(|v| v as usize);
            let bytes = nx * nz * 4;
            let limits = full.exterior.unwrap();
            assert!(limits[1] > limits[0] + 12);
            for i in 0..14 {
                if i == 11 || i == 13 {
                    continue;
                }
                let plane = i * bytes..(i + 1) * bytes;
                assert_eq!(&base.pixels()[plane.clone()], &full.pixels()[plane]);
            }
            let [w, d] = full.size.map(|v| v as f32);
            assert_eq!(full.exterior_surface(0.5 * w, 0.5 * d), None);
            assert_eq!(full.exterior_surface(-2.1 * w, d * 0.5), None);
            let n = nx.max(nz);
            for i in 0..=n {
                let t = i as f32 / n as f32;
                for r in [0.00001, 0.02, 0.15, 0.45, 1.85] {
                    for [x, z] in [
                        [-r * w, t * d],
                        [(1. + r) * w, t * d],
                        [t * w, -r * d],
                        [t * w, (1. + r) * d],
                    ] {
                        let (y, slopes) = full.exterior_surface(x, z).unwrap();
                        assert!(y.is_finite() && slopes.iter().all(|v| v.is_finite()));
                        assert!((limits[0] as f32 - 0.1..=limits[1] as f32 + 0.1).contains(&y));
                    }
                }
            }
        }
    }

    #[test]
    fn runtime_hinterland_has_continuous_corner_ties_and_small_map_fallback() {
        let mut map = modding::map_studio::plain(1024, 48).unwrap();
        for [w, d] in [
            [128, 128],
            [1040, 752],
            [992, 784],
            [1280, 1024],
            [832, 1824],
        ] {
            map.size[0] = w;
            map.size[2] = d;
            let pack = landscape_with_suns(&map, STOCK_SUNS).unwrap();
            let [wf, df] = [w as f32, d as f32];
            for r in [0.00001, 0.04, 0.11, 0.61, 1.1] {
                for x in [-r, 1. + r] {
                    for z in [-r, 1. + r] {
                        let sample = |u, v| pack.exterior_surface(u * wf, v * df).unwrap().0;
                        let y = sample(x, z);
                        assert!((y - sample(x + 0.000001, z)).abs() < 0.07);
                        assert!((y - sample(x, z + 0.000001)).abs() < 0.07);
                        if r < 0.001 {
                            assert!((y - 48.).abs() < 0.05);
                        }
                    }
                }
            }
        }
    }
}
