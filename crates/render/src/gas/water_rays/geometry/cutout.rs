//! Reuse the alpha test only within one material and one mesh build.
//! Store UVs canonically, but preserve the GPU's original primitive order.
use super::{Coating, HashMap, Vec2, Vec3};

const MAX_CHARTS: usize = 64;
const MIN_REPEATS: usize = 4;

fn bits(v: f32) -> u32 {
    if v == 0. {
        0
    } else {
        v.to_bits()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Chart([[u32; 3]; 3]);

impl Chart {
    pub(super) fn ordered(
        uv: [Vec2; 3],
        alpha: Vec3,
        points: [Vec3; 3],
    ) -> Option<(Self, [usize; 3])> {
        if !alpha.is_finite() || uv.iter().any(|p| !p.is_finite()) {
            return None;
        }
        let mut order = [0usize, 1, 2];
        let keys = order.map(|i| uv[i].extend(alpha[i]).to_array().map(bits));
        // Ties in UV and alpha are possible even on a valid triangle.
        // Positions only break ties, never enter the shared material key.
        order.sort_unstable_by(|&i, &j| {
            keys[i].cmp(&keys[j]).then_with(|| {
                points[i]
                    .to_array()
                    .map(bits)
                    .cmp(&points[j].to_array().map(bits))
            })
        });
        Some((Self(order.map(|i| keys[i])), order))
    }
}

#[derive(Default)]
struct Slot {
    count: usize,
    ready: Option<[Layer; 4]>,
}

#[derive(Default)]
pub(super) struct Patterns(HashMap<Chart, Slot>);

impl Patterns {
    pub(super) fn count(&mut self, chart: Chart) {
        if self.0.len() < MAX_CHARTS {
            self.0.entry(chart).or_default().count += 1;
        } else if let Some(slot) = self.0.get_mut(&chart) {
            slot.count += 1;
        } else {
            // Misra-Gries. Cancellation spends 65 distinct observations.
            // Counts can underestimate reuse but can never buy extra taps.
            self.0.retain(|_, slot| {
                slot.count -= 1;
                slot.count != 0
            });
        }
    }

    pub(super) fn resolve(
        &mut self,
        chart: Chart,
        points: [Vec3; 3],
        cutoff: f32,
        alpha: &dyn Fn(Vec2) -> f32,
        sample: &impl Fn(Vec2) -> Coating,
    ) -> Option<Layer> {
        let Some(slot) = self.0.get_mut(&chart) else {
            return Some(bake(chart, cutoff, alpha, sample, false)?[0]);
        };
        // Four repeats of this exact chart fund four taps per cell.
        // Never borrow sampling budget from an unrelated transparent sheet.
        let fine = slot.count >= MIN_REPEATS;
        if slot.ready.is_none() {
            slot.ready = Some(bake(chart, cutoff, alpha, sample, fine)?);
        }
        let index = if fine { phase(points) } else { 0 };
        Some(slot.ready.as_ref()?[index])
    }
}

// The shader numbers upright and inverted cells by row. Permute the
// integer barycentric centroid of each cell in units of 1/24. The first
// two entries of a permutation determine the remaining corner.
const fn permutations() -> [[[u8; 64]; 3]; 3] {
    let mut tables = [[[0u8; 64]; 3]; 3];
    let mut y = 0;
    while y < 8 {
        let mut i = 0;
        while i < 15 - 2 * y {
            let bit = y * (16 - y) + i;
            let d = 1 + (i & 1);
            let u = 3 * (i / 2) + d;
            let v = 3 * y + d;
            let mut a = 0;
            while a < 3 {
                let mut b = 0;
                while b < 3 {
                    if a != b {
                        let mut source = [0usize; 3];
                        source[a] = 24 - u - v;
                        source[b] = u;
                        source[3 - a - b] = v;
                        let row = source[2] / 3;
                        tables[a][b][bit] = (row * (16 - row) + 2 * (source[1] / 3) + d - 1) as u8;
                    }
                    b += 1;
                }
                a += 1;
            }
            i += 1;
        }
        y += 1;
    }
    tables
}

#[derive(Clone, Copy)]
pub(super) struct Layer {
    pub(super) mask: u64,
    weights: [Vec3; 3],
    pub(super) coat: Coating,
}

impl Layer {
    pub(super) fn tint(&self, [a, b, c]: [Vec3; 3]) -> Vec3 {
        let [x, y, z] = self.weights;
        a * x + b * y + c * z
    }

    pub(super) fn in_source_order(&self, order: [usize; 3]) -> [u32; 2] {
        static TABLE: [[[u8; 64]; 3]; 3] = permutations();
        let mut m = self.mask;
        if order != [0, 1, 2] && m != u64::MAX {
            let row = &TABLE[order[0]][order[1]];
            let mut pending = m;
            m = 0;
            while pending != 0 {
                m |= 1u64 << row[pending.trailing_zeros() as usize];
                pending &= pending - 1;
            }
        }
        [m as u32, (m >> 32) as u32]
    }
}

fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^ (h >> 15)
}

fn hash(words: [[u32; 3]; 3]) -> u32 {
    let mut h = 0u32;
    for x in words.into_iter().flatten() {
        h = (h ^ x).wrapping_mul(0x9e37_79b1).rotate_left(13);
    }
    mix(h)
}

// Use the rest pose, not the frame, primitive index or wind. Quantize
// only the seed to reduce sensitivity to low-bit differences at rebuild.
fn phase(points: [Vec3; 3]) -> usize {
    let mut q = points.map(|p| {
        p.to_array().map(|v| {
            if v.abs() < 1e-7 {
                0
            } else {
                (bits(v) + 32) & !63
            }
        })
    });
    q.sort_unstable();
    (hash(q) & 3) as usize
}

// Select distinct phases with the fewest assigned bits. A different
// tie-break per cell avoids pairing the same two masks on every half-hit.
// A full cell contributes equally to every phase and preserves the ties.
fn phases(low: &mut u32, covered: usize, seed: u32) -> u32 {
    if covered == 4 {
        return 15;
    }
    let mut chosen = 0u32;
    let start = mix(seed) & 3;
    for _ in 0..covered {
        let eligible = *low & !chosen;
        let first = eligible.rotate_right(start).trailing_zeros();
        let flag = 1u32 << ((first + start) & 3);
        chosen |= flag;
        *low &= !flag;
        if *low == 0 {
            *low = 15;
        }
    }
    chosen
}

fn bake(
    chart: Chart,
    cutoff: f32,
    alpha: &dyn Fn(Vec2) -> f32,
    sample: &impl Fn(Vec2) -> Coating,
    fine: bool,
) -> Option<[Layer; 4]> {
    let [a, b, c] = chart.0.map(|q| Vec3::from_array(q.map(f32::from_bits)));
    let mut layers = [Layer {
        mask: 0,
        weights: [Vec3::ZERO; 3],
        coat: Coating {
            rgb: Vec3::ONE,
            roughness: 0.,
            metallic: 0.,
            emission: 0.,
        },
    }; 4];
    let seed = hash(chart.0);
    let mut low = 15u32;
    // Cell corners (0,0),(6,0),(0,6) in units of 1/48. The centroid
    // and the three outer subtriangle centres cover equal areas.
    let taps = [(2, 2), (1, 1), (4, 1), (1, 4)];
    for y in 0..8 {
        for i in 0..(15 - 2 * y) {
            let bit = y * (16 - y) + i;
            let mut covered = 0;
            let mut rgb = [Vec3::ZERO; 3];
            let mut properties = Vec3::ZERO;
            for &(du, dv) in &taps[..if fine { 4 } else { 1 }] {
                let offset = |d| if i & 1 == 0 { d } else { 6 - d };
                let u = (6 * (i / 2) + offset(du)) as f32;
                let v = (6 * y + offset(dv)) as f32;
                let w = 48. - u - v;
                let p = (a * w + b * u + c * v) / 48.;
                if !p.is_finite() {
                    return None;
                }
                let uv = p.truncate();
                let opacity = alpha(uv) * p.z;
                if !opacity.is_finite() {
                    return None;
                }
                if opacity < cutoff {
                    continue;
                }
                let mat = sample(uv);
                let values = Vec3::new(mat.roughness, mat.metallic, mat.emission);
                if !mat.rgb.is_finite() || !values.is_finite() {
                    return None;
                }
                let r = mat.roughness.clamp(0., 1.);
                properties += Vec3::new(
                    r * r,
                    mat.metallic.clamp(0., 1.),
                    mat.emission.clamp(0., 16.),
                );
                let color = mat.rgb.clamp(Vec3::ZERO, Vec3::ONE);
                rgb[0] += color * w;
                rgb[1] += color * u;
                rgb[2] += color * v;
                covered += 1;
            }
            if covered == 0 {
                continue;
            }
            // Every represented cell has equal area. Average within a
            // cell first, then only over bits present in this phase.
            let scale = 1. / covered as f32;
            let cell = properties * scale;
            let mut selected = if fine {
                phases(&mut low, covered, seed ^ bit)
            } else {
                1
            };
            while selected != 0 {
                let layer = &mut layers[selected.trailing_zeros() as usize];
                selected &= selected - 1;
                layer.mask |= 1u64 << bit;
                for (dst, value) in layer.weights.iter_mut().zip(rgb) {
                    *dst += value * scale;
                }
                layer.coat.roughness += cell.x;
                layer.coat.metallic += cell.y;
                layer.coat.emission += cell.z;
            }
        }
    }
    for layer in &mut layers[..if fine { 4 } else { 1 }] {
        let n = layer.mask.count_ones().max(1) as f32;
        layer.weights = layer.weights.map(|v| v / (48. * n));
        layer.coat.roughness = (layer.coat.roughness / n).sqrt();
        layer.coat.metallic /= n;
        layer.coat.emission /= n;
    }
    Some(layers)
}

#[cfg(test)]
mod tests {
    use super::super::{Mesh, PrimitiveTopology, Surface};
    use super::*;
    use bevy::{asset::RenderAssetUsages, mesh::Indices};
    use std::cell::Cell;

    const ABC: [Vec3; 3] = [Vec3::ZERO, Vec3::X, Vec3::Y];
    const UV: [Vec2; 3] = [Vec2::ZERO, Vec2::X, Vec2::Y];

    fn chart() -> Chart {
        Chart::ordered(UV, Vec3::ONE, ABC).unwrap().0
    }

    fn white(_: Vec2) -> Coating {
        Coating::diffuse(Vec3::ONE)
    }

    fn mesh(points: Vec<[f32; 3]>, uv: Vec<[f32; 2]>) -> Mesh {
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, points);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        m
    }

    #[test]
    fn collapsed_faces_cannot_buy_samples_displace_charts_or_poison_valid_uvs() {
        for (empty, live, expected) in [(7, 1, 64), (64, 12, 256), (8, 0, 0)] {
            let mut points = vec![[0.; 3]; 3 * empty];
            let mut uv: Vec<_> = (0..3 * empty).map(|i| [i as f32, 0.]).collect();
            uv[0][0] = f32::NAN;
            let mut colors = vec![[1., 1., 1., f32::NAN]; 3 * empty];
            for _ in 0..live {
                points.extend(ABC.map(|v| v.to_array()));
                uv.extend(UV.map(|v| v.to_array()));
                colors.extend([[1.; 4]; 3]);
            }
            let mut m = mesh(points, uv);
            m.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
            let calls = Cell::new(0);
            let surface = Surface::read_cutout(&m, 0.5, white, |_| {
                calls.set(calls.get() + 1);
                1.
            })
            .unwrap();
            assert_eq!(surface.len(), live);
            assert_eq!(surface.masks, vec![[u32::MAX; 2]; live]);
            assert_eq!(calls.get(), expected);
            assert!(calls.get() <= 64 * live);
        }
        let mut bad = UV.map(|p| p.to_array()).to_vec();
        bad[1][0] = f32::NAN;
        let m = mesh(ABC.map(|v| v.to_array()).to_vec(), bad);
        assert!(Surface::read_cutout(&m, 0.5, white, |_| 1.).is_none());
    }

    #[test]
    fn empty_cutout_is_valid_but_never_a_blas_or_an_opaque_surface() {
        for m in [
            mesh(Vec::new(), Vec::new()),
            mesh(vec![[0.; 3]; 3], Vec::new()),
        ] {
            let s = Surface::read_cutout(&m, 0.5, white, |_| unreachable!()).unwrap();
            assert!(s.is_empty());
            assert!(s.masks.is_empty());
            assert_eq!(s.payload_bytes(), 0);
            assert!(Surface::read(&m).is_none());
        }
        let mut m = mesh(
            ABC.map(|v| v.to_array()).to_vec(),
            UV.map(|v| v.to_array()).to_vec(),
        );
        m.insert_indices(Indices::U16(Vec::new()));
        assert_eq!(Surface::face_capacity(&m), Some(0));
        assert!(Surface::read_cutout(&m, 0.5, white, |_| unreachable!())
            .unwrap()
            .is_empty());
        m.insert_indices(Indices::U16(vec![0, 0, 17]));
        assert!(Surface::read_cutout(&m, 0.5, white, |_| unreachable!()).is_none());
    }

    #[test]
    fn frequent_charts_survive_a_unique_prefix_and_signed_zero_shares_a_slot() {
        let signed = Chart::ordered([Vec2::new(-0., 0.), Vec2::X, Vec2::Y], Vec3::ONE, ABC)
            .unwrap()
            .0;
        assert_eq!(signed, chart());
        let mut cache = Patterns::default();
        for i in 0..64 {
            cache.count(
                Chart::ordered([Vec2::splat(i as f32); 3], Vec3::ONE, ABC)
                    .unwrap()
                    .0,
            );
        }
        for _ in 0..100 {
            cache.count(chart());
        }
        assert!(cache.0.len() <= MAX_CHARTS);
        let calls = Cell::new(0usize);
        for _ in 0..100 {
            cache
                .resolve(
                    chart(),
                    ABC,
                    0.5,
                    &|_| {
                        calls.set(calls.get() + 1);
                        1.
                    },
                    &white,
                )
                .unwrap();
        }
        assert_eq!(calls.get(), 256);
    }

    #[test]
    fn isolated_chart_never_borrows_from_transparent_neighbours() {
        for repeats in [0, 7] {
            let mut points = Vec::new();
            let mut uv = Vec::new();
            for _ in 0..repeats {
                points.extend(ABC.map(|p| p.to_array()));
                uv.extend([[0.; 2]; 3]);
            }
            points.extend(ABC.map(|p| p.to_array()));
            uv.extend([[1.; 2]; 3]);
            let m = mesh(points, uv);
            let calls = Cell::new(0);
            let s = Surface::read_cutout(
                &m,
                0.5,
                |p| {
                    calls.set(calls.get() + 1);
                    white(p)
                },
                |p| p.x,
            )
            .unwrap();
            assert_eq!(s.len(), 1);
            assert_eq!(calls.get(), 64);
        }
        for (n, expected) in [(2, 64), (3, 64), (4, 256)] {
            let mut m = mesh(
                ABC.map(|v| v.to_array()).to_vec(),
                UV.map(|v| v.to_array()).to_vec(),
            );
            m.insert_indices(Indices::U16([0u16, 1, 2].repeat(n)));
            let calls = Cell::new(0);
            Surface::read_cutout(&m, 0.5, white, |_| {
                calls.set(calls.get() + 1);
                1.
            })
            .unwrap();
            assert_eq!(calls.get(), expected);
        }
    }

    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];

    fn cell([_, u, v]: [usize; 3]) -> usize {
        let row = v / 3;
        row * (16 - row) + 2 * (u / 3) + usize::from(u % 3 + v % 3 > 3)
    }

    #[test]
    fn all_windings_restore_the_same_physical_mask_color_and_word_boundary() {
        let mut cache = Patterns::default();
        for _ in ORDERS {
            cache.count(chart());
        }
        let mut colors = Vec::new();
        let mut masks = Vec::new();
        for perm in ORDERS {
            let points = perm.map(|i| ABC[i]);
            let (key, order) = Chart::ordered(perm.map(|i| UV[i]), Vec3::ONE, points).unwrap();
            assert_eq!(key, chart());
            assert_eq!(phase(points), phase(ABC));
            let layer = cache
                .resolve(
                    key,
                    points,
                    0.5,
                    &|p| {
                        if p.x * 0.7 + p.y > 0.39 {
                            1.
                        } else {
                            0.
                        }
                    },
                    &white,
                )
                .unwrap();
            let color = perm.map(|i| [Vec3::X, Vec3::Y, Vec3::Z][i]);
            colors.push(layer.tint(order.map(|i| color[i])));
            let mask = layer.in_source_order(order);
            let mut restored = 0u64;
            let mut seen = 0u64;
            for y in 0..8 {
                for i in 0..15 - 2 * y {
                    let d = 1 + (i & 1);
                    let u = 3 * (i / 2) + d;
                    let v = 3 * y + d;
                    let original = [24 - u - v, u, v];
                    let target = cell(perm.map(|j| original[j]));
                    let bit = cell(original);
                    seen |= 1 << target;
                    if mask[target / 32] & (1 << (target & 31)) != 0 {
                        restored |= 1 << bit;
                    }
                    let one = Layer {
                        mask: 1u64 << cell(order.map(|j| original[perm[j]])),
                        ..layer
                    };
                    let single = one.in_source_order(order);
                    assert_eq!(single[target / 32], 1u32 << (target & 31));
                    assert_eq!(single[1 - target / 32], 0);
                }
            }
            assert_eq!(seen, u64::MAX);
            masks.push(restored);
        }
        assert!(masks[0] != 0 && masks[0] != u64::MAX);
        assert!(masks.iter().all(|&m| m == masks[0]));
        assert!(colors.iter().all(|&c| c == colors[0]));
    }

    #[test]
    fn tiny_features_keep_their_own_material_and_integrated_energy() {
        // Two disjoint one-tap features in the canonical chart.
        let alpha = |p: Vec2| {
            if p.min_element() < 0.03 && (p.max_element() - 7. / 48.).abs() < 0.001 {
                1.
            } else {
                0.
            }
        };
        let layers = bake(
            chart(),
            0.5,
            &alpha,
            &|p| {
                if p.x < p.y {
                    Coating {
                        rgb: Vec3::new(-5., 4., 0.),
                        roughness: 0.5,
                        metallic: 1.,
                        emission: 3.,
                    }
                } else {
                    Coating {
                        rgb: Vec3::X,
                        roughness: 0.25,
                        metallic: 0.,
                        emission: 0.,
                    }
                }
            },
            true,
        )
        .unwrap();
        let mut total = Vec3::ZERO;
        let mut occupied = 0;
        for layer in layers {
            if layer.mask == 0 {
                continue;
            }
            assert_eq!(layer.mask.count_ones(), 1);
            occupied += 1;
            let rgb = layer.tint([Vec3::ONE; 3]);
            total += rgb;
            if layer.coat.emission > 0. {
                assert!((rgb - Vec3::Y).length() < 1e-6);
                assert_eq!(layer.coat.roughness, 0.5);
                assert_eq!(layer.coat.metallic, 1.);
            } else {
                assert!((rgb - Vec3::X).length() < 1e-6);
                assert_eq!(layer.coat.roughness, 0.25);
                assert_eq!(layer.coat.metallic, 0.);
            }
        }
        assert_eq!(occupied, 2);
        assert!((total - Vec3::X - Vec3::Y).length() < 1e-6);
    }

    #[test]
    fn balanced_variants_break_fixed_pairs_and_tolerate_small_rest_noise() {
        let mut low = 15;
        let mut masks = [0u64; 4];
        for bit in 0..64 {
            let chosen = phases(&mut low, 2, hash(chart().0) ^ bit);
            assert_eq!(chosen.count_ones(), 2);
            for (i, mask) in masks.iter_mut().enumerate() {
                if chosen & (1 << i) != 0 {
                    *mask |= 1u64 << bit;
                }
            }
        }
        assert!(masks.iter().all(|m| m.count_ones() == 32));
        assert_ne!(masks[0], masks[1]);
        let mut noisy = ABC;
        noisy[1].x = f32::from_bits(1f32.to_bits() + 1);
        assert_eq!(phase(noisy), phase(ABC));
        let mut bins = [0usize; 4];
        for z in 0..4096 {
            bins[phase(ABC.map(|p| p + Vec3::Z * z as f32))] += 1;
        }
        assert!(bins.iter().all(|&n| (900..1150).contains(&n)));
    }
}
