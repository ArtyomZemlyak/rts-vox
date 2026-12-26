//! Preserve the area of each plant or branch after both mip reduction
//! and bilinear filtering. Every sampled chart has a separate histogram.
//! Overlap is measured with the sampler's wrap at the outer atlas edges.
use super::foliage_ext::castano_coverage_mips;

#[derive(Clone, Copy)]
struct Atlas {
    side: usize,
    columns: usize,
    rows: usize,
    first: usize,
}
const FIELD: Atlas = Atlas {
    side: 1024,
    columns: 4,
    rows: 2,
    first: 3,
};
const NEEDLES: Atlas = Atlas {
    side: 1024,
    columns: 2,
    rows: 2,
    first: 2,
};
const LEAVES: Atlas = Atlas {
    side: 512,
    columns: 1,
    rows: 1,
    first: 2,
};

fn bilinear_axis(i: usize, side: usize, pitch: usize) -> (usize, usize, f32) {
    // Match tile_sampler: sample at quad centres and wrap the whole atlas.
    let x = (i as f32 + 0.5) / pitch as f32 - 0.5;
    let left = x.floor();
    let a = (left as i32).rem_euclid(side as i32) as usize;
    (a, (a + 1) % side, x - left)
}

fn alpha_scale(hist: &[u32; 256], samples: u32, target: u32, pixels: u32, cutoff: f32) -> f32 {
    if target == 0 || target == pixels {
        return 1.;
    }
    let rank = ((samples - 1) as f32 * target as f32 / pixels as f32).round() as u32;
    let mut count = 0;
    for pivot in (1..=255).rev() {
        count += hist[pivot];
        if count > rank {
            return (cutoff / pivot as f32).clamp(0.72, 1.60);
        }
    }
    // Never invent coverage where the source has already gone transparent.
    1.
}

impl Atlas {
    fn card(self, x: usize, z: usize, side: usize) -> usize {
        self.columns * (z / (side / self.rows)) + x / (side / self.columns)
    }

    fn filtered_histograms(self, alpha: &[u8], side: usize) -> (Vec<[u32; 256]>, u32) {
        let pitch = (128 / side).max(2);
        let extent = pitch * side;
        let taps: Vec<_> = (0..extent).map(|p| bilinear_axis(p, side, pitch)).collect();
        let mut hist = vec![[0u32; 256]; self.rows * self.columns];
        let fetch = |x: usize, z: usize| f32::from(alpha[4 * (z * side + x) + 3]);
        for (j, &(v0, v1, dv)) in taps.iter().enumerate() {
            for (i, &(u0, u1, du)) in taps.iter().enumerate() {
                let at = |v| fetch(u0, v) * (1. - du) + fetch(u1, v) * du;
                let filtered = at(v0) * (1. - dv) + at(v1) * dv;
                hist[self.card(i, j, extent)][filtered.round() as usize] += 1;
            }
        }
        let count = extent * extent / hist.len();
        (hist, count as u32)
    }

    fn calibrate(self, src: &[u8], mut out: Vec<u8>, cutoff: f32) -> Vec<u8> {
        let mut target = vec![0u32; self.rows * self.columns];
        let width = self.side;
        let limit = cutoff * 255.;
        for (y, row) in src[..width * width * 4].chunks_exact(4 * width).enumerate() {
            for (x, strip) in row.chunks_exact(4 * (width / self.columns)).enumerate() {
                let card = self.card(x * (width / self.columns), y, width);
                target[card] += strip
                    .chunks_exact(4)
                    .filter(|p| f32::from(p[3]) >= limit)
                    .count() as u32;
            }
        }
        let pixels = (width * width / target.len()) as u32;
        let mut start = 0;
        for level in 0..=7 {
            let side = width >> level;
            let end = start + side * side * 4;
            // Beyond LOD 7 a field card is only one pixel wide. Leave
            // the original filter at both ends of each mip chain.
            if level >= self.first {
                let rgba = &src[start..end];
                let (hist, samples) = self.filtered_histograms(rgba, side);
                let scale: Vec<_> = hist
                    .iter()
                    .zip(&target)
                    .map(|(h, &n)| alpha_scale(h, samples, n, pixels, limit))
                    .collect();
                for (p, (original, pixel)) in rgba
                    .chunks_exact(4)
                    .zip(out[start..end].chunks_exact_mut(4))
                    .enumerate()
                {
                    let card = self.card(p % side, p / side, side);
                    pixel[3] = (f32::from(original[3]) * scale[card]).round() as u8;
                }
            }
            start = end;
        }
        out
    }
}

pub(crate) fn atlas_mips(src: &[u8], cutoff: f32) -> Vec<u8> {
    FIELD.calibrate(
        src,
        castano_coverage_mips(src, FIELD.side, 11, cutoff),
        cutoff,
    )
}
pub(crate) fn twig_mips(src: &[u8; 5_592_404]) -> Vec<u8> {
    NEEDLES.calibrate(src, src.to_vec(), 0.42)
}
pub(crate) fn leaf_mips(src: &[u8; 1_398_100]) -> Vec<u8> {
    LEAVES.calibrate(src, src.to_vec(), 0.42)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(atlas: Atlas, alpha: &[u8], cutoff: f32, card: usize, level: usize) -> f32 {
        // Independent, odd grid, different phase from the fit. Blend midway
        // between neighbouring levels as the camera travels through a LOD.
        let sample = |lod: usize, u: f32, v: f32| {
            let width = atlas.side >> lod;
            let pos = |t: f32| (t * width as f32 - 0.5).rem_euclid(width as f32);
            let (x, y) = (pos(u), pos(v));
            let (a, b) = (x as usize, y as usize);
            let off = (atlas.side * atlas.side - width * width) * 4 / 3;
            let get = |i: usize, j: usize| {
                f32::from(alpha[(off + (j % width) * width + (i % width)) * 4 + 3])
            };
            let lerp = |j| get(a, j) * (1. - x.fract()) + get(a + 1, j) * x.fract();
            lerp(b) * (1. - y.fract()) + lerp(b + 1) * y.fract()
        };
        let mut passed = 0;
        for i in 0..2039u32 {
            let u =
                ((card % atlas.columns) as f32 + (i as f32 + 0.5) / 2039.) / atlas.columns as f32;
            let v = ((card / atlas.columns) as f32 + ((i * 779 % 2039) as f32 + 0.5) / 2039.)
                / atlas.rows as f32;
            let a = sample(level / 2, u, v);
            let b = sample(level.div_ceil(2), u, v);
            passed += usize::from(a + b >= cutoff * 510.);
        }
        passed as f32 / 2039.
    }

    #[test]
    fn eight_foliage_islands_keep_area_under_filtered_minification() {
        let atlases: &[(&str, &[u8], f32)] = &[
            (
                "pine",
                include_bytes!("../../../../../../data/asset-studio/world/range-pines.rgba"),
                0.42,
            ),
            (
                "scrub",
                include_bytes!("../../../../../../data/asset-studio/world/range-scrub.rgba"),
                0.41,
            ),
            (
                "meadow",
                include_bytes!("../../../../../../data/asset-studio/world/range-meadow.rgba"),
                0.42,
            ),
        ];
        for &(name, pixels, cutoff) in atlases {
            let old = castano_coverage_mips(pixels, FIELD.side, 11, cutoff);
            let new = atlas_mips(pixels, cutoff);
            let prefix = (FIELD.side * FIELD.side - 128 * 128) * 4 / 3 * 4;
            assert!(old[..prefix] == new[..prefix], "{name} fine levels");
            for (p, q) in pixels.chunks_exact(4).zip(new.chunks_exact(4)) {
                assert_eq!(&p[..3], &q[..3], "{name} RGB changed");
                if p[3] == 0 {
                    assert_eq!(q[3], 0);
                }
            }
            let mut before = 0.;
            let mut after = 0.;
            for card in 0..8 {
                let goal = coverage(FIELD, pixels, cutoff, card, 0);
                for lod in 5..=14 {
                    let delta =
                        |mips: &[u8]| (coverage(FIELD, mips, cutoff, card, lod) - goal).abs();
                    before += delta(&old);
                    let residual = delta(&new);
                    assert!(
                        residual < 0.066,
                        "{name} card {card} level {lod}/2 area drift {residual}"
                    );
                    after += residual;
                }
            }
            assert!(
                after < before * 0.62,
                "{name} aggregate error {before} -> {after}"
            );
        }
    }

    #[test]
    fn needle_fans_and_deciduous_sprays_keep_gaps_and_fine_detail() {
        let needles =
            include_bytes!("../../../../../../data/asset-studio/world/range-needles.rgba");
        let leaves = include_bytes!("../../../../../../data/asset-studio/world/range-leaves.rgba");
        for (atlas, name, src, result) in [
            (NEEDLES, "needles", needles.as_slice(), twig_mips(needles)),
            (LEAVES, "leaves", leaves.as_slice(), leaf_mips(leaves)),
        ] {
            let count = atlas.side * atlas.side * 5;
            assert_eq!(src.len(), result.len());
            assert!(src[..count] == result[..count]);
            assert!(src
                .chunks_exact(4)
                .zip(result.chunks_exact(4))
                .all(|(p, q)| p[..3] == q[..3] && (p[3] != 0 || q[3] == 0)));
            let (mut original, mut adjusted) = (0., 0.);
            for card in 0..atlas.rows * atlas.columns {
                let fraction = |data: &[u8], lod| coverage(atlas, data, 0.42, card, lod);
                let goal = fraction(src, 0);
                for lod in 3..=14 {
                    let before = (fraction(src, lod) - goal).abs();
                    let after = (fraction(&result, lod) - goal).abs();
                    assert!(after < 0.042, "{name} {card} level {lod}/2 drift {after}");
                    original += before;
                    adjusted += after;
                }
            }
            assert!(
                adjusted < original * 0.55,
                "{name} aggregate {original} -> {adjusted}"
            );
        }
    }
}
