//! Opaque armor cross-section shared by all VXM2 packs. No role data,
//! paint sample, or heat source participates in the material.
use super::polygon::qoi::{self, MipMode, QoiImage};
use crate::look::Tile;
use bevy::math::Vec3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Finish(usize),
    Shell(u8),
    Cut,
}

pub const SIDE: usize = 512;

fn grain(x: usize, y: usize) -> f32 {
    let mut h = ((x % SIDE) + (y % SIDE) * SIDE) as u32;
    h = (h ^ (h >> 11)).wrapping_mul(0x7feb352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

fn band(v: f32, period: f32) -> f32 {
    ((v + period * 0.5).rem_euclid(period) - period * 0.5).abs()
}

pub fn tiles() -> (Tile, Tile, Tile) {
    let image = || QoiImage {
        width: SIDE as u32,
        height: SIDE as u32,
        rgba: Vec::with_capacity(SIDE * SIDE * 4),
    };
    let (mut albedo, mut normal, mut orm) = (image(), image(), image());
    let mut heights = Vec::with_capacity(SIDE * SIDE);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let g = grain(x, y);
            let u = x as f32;
            let v = y as f32;
            let tear = (grain(x / 4, y / 4) - 0.5) * 2.8 + (g - 0.5) * 1.6;
            // Unequal laminate pitches, intermittent cross braces and
            // broken lips avoid a regular brick pattern at tactical zoom.
            let slab = (x + 17) / 128;
            let layer = band(u + 17., 128.);
            let joint = band(v + [14., 97., 33., 189.][slab%4], 256.);
            let brace = if layer > 16. { joint } else { 64. };
            let rib = layer.min(brace+1.);
            let seam = band(u + 17. + tear, 32.);
            let chip = (rib - 8. + tear).abs();
            let streak = grain(x, y / 16);
            let (l, h, ao, r, m) = if rib < 4. {
                (34., -2., 115., 0.92, 0.02)
            } else if (chip < 2.3 && grain(x/11,y/9) > 0.23) || (seam < 1.6 && streak > 0.62) {
                (137., 1.2, 246., 0.38 + 0.20 * g, 0.83)
            } else if rib < 12. {
                (97., 0.8, 212., 0.58, 0.70)
            } else if seam < 3. {
                (46., -0.9, 158., 0.86, 0.08)
            } else {
                (
                    61. + grain(x / 32, y / 64) * 20.,
                    0.,
                    215.,
                    0.80 + 0.15 * g,
                    0.06,
                )
            };
            let value = l + (g - 0.5) * 16. + (streak - 0.5) * 12.;
            albedo.rgba.extend([
                value as u8,
                (value * 0.945) as u8,
                (value * 0.89) as u8,
                255,
            ]);
            orm.rgba
                .extend([ao as u8, (r * 255.) as u8, (m * 255.) as u8, 255]);
            heights.push(h + 0.25 * g + 0.14 * streak);
        }
    }
    let at = |x: usize, y: usize| heights[(y % SIDE) * SIDE + x % SIDE];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let n = Vec3::new(
                at(x + SIDE - 1, y) - at(x + 1, y),
                at(x, y + SIDE - 1) - at(x, y + 1),
                4.8,
            )
            .normalize();
            normal
                .rgba
                .extend(n.to_array().map(|f| ((f + 1.) * 127.5).round() as u8));
            normal.rgba.push(255);
        }
    }
    let (normal, orm) = qoi::normal_orm(Some(normal), Some(orm), 1., 1.);
    (
        qoi::build_tile(albedo, MipMode::SrgbColor),
        normal.unwrap(),
        orm.unwrap(),
    )
}

pub fn scorch(col: &mut [f32; 4], weight: f32) {
    for (c, ash) in col.iter_mut().zip([0.105, 0.061, 0.038]) {
        *c += (ash - *c) * weight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeatable_dielectric_channels_and_torn_metal() {
        let (a, n, o) = tiles();
        let (a2, n2, o2) = tiles();
        assert_eq!((a.size, n.size, o.size), (512, 512, 512));
        assert_eq!(a.rgba, a2.rgba);
        assert_eq!(n.rgba, n2.rgba);
        assert_eq!(o.rgba, o2.rgba);
        let count = |metal: bool| {
            o.rgba[..SIDE * SIDE * 4]
                .chunks_exact(4)
                .filter(|p| {
                    if metal {
                        p[2] > 200 && (96..=153).contains(&p[1])
                    } else {
                        p[2] < 30 && (204..=243).contains(&p[1])
                    }
                })
                .count()
        };
        assert!(count(true) > 10000 && count(false) > 10000);
        for p in n.rgba[..SIDE * SIDE * 4].chunks_exact(4) {
            let length = Vec3::new(
                p[0] as f32 - 127.5,
                p[1] as f32 - 127.5,
                p[2] as f32 - 127.5,
            )
            .length();
            assert!((length - 127.5).abs() < 1.);
        }
    }
}
