//! Software alpha masks for shared ray geometry. One build, material and
//! sampler per cache. Positions and vertex tint remain per primitive.
use super::{Coating, HashMap, Vec2, Vec3};

// The eight far atlas islands have six ordered UV triangles each.
// Bound scratch also for arbitrary meshes with no chart reuse.
const MAX_CHARTS: usize = 64;
pub(super) const MIN_REPEATS: usize = 4;

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct Chart([[u32; 3]; 3]);

impl Chart {
    pub(super) fn new(uv: [Vec2; 3], alpha: Vec3) -> Option<Self> {
        if !alpha.is_finite() || uv.iter().any(|p| !p.is_finite()) {
            return None;
        }
        // Preserve corner order, including horizontal flips and reversed UV winding.
        Some(Self(std::array::from_fn(|i| {
            uv[i].extend(alpha[i]).to_array().map(f32::to_bits)
        })))
    }
}

#[derive(Default)]
struct Slot {
    count: usize,
    fine: bool,
    ready: Option<Pattern>,
}

#[derive(Default)]
pub(super) struct Patterns(HashMap<Chart, Slot>);

impl Patterns {
    pub(super) fn count(&mut self, chart: Chart) {
        if self.0.len() < MAX_CHARTS {
            self.0.entry(chart).or_default().count += 1;
        } else if let Some(slot) = self.0.get_mut(&chart) {
            slot.count += 1;
        }
    }

    // Each shared chart saves (count - 1) passes over its 64 cells.
    // Three such passes pay for one upgrade. Even a rare branch can
    // keep its mask after a cut if the rest of the page pays for it.
    pub(super) fn allocate(&mut self) {
        let savings: usize = self.0.values().map(|s| s.count - 1).sum();
        let upgrades = savings / (MIN_REPEATS - 1);
        if upgrades >= self.0.len() {
            for slot in self.0.values_mut() {
                slot.fine = true;
            }
        } else if upgrades > 0 {
            let mut order: Vec<_> = self.0.iter_mut().collect();
            // A complete tie-break keeps the decision independent of the
            // hash table seed or declaration order of the same charts.
            order.sort_unstable_by_key(|(key, s)| (std::cmp::Reverse(s.count), **key));
            for (_, slot) in order.into_iter().take(upgrades) {
                slot.fine = true;
            }
        }
    }

    pub(super) fn resolve(
        &mut self,
        chart: Chart,
        cutoff: f32,
        alpha: &dyn Fn(Vec2) -> f32,
        sample: &impl Fn(Vec2) -> Coating,
    ) -> Option<Pattern> {
        let slot = self.0.get_mut(&chart);
        if let Some(pattern) = slot.as_ref().and_then(|s| s.ready) {
            return Some(pattern);
        }
        let fine = slot.as_ref().is_some_and(|s| s.fine);
        let pattern = bake(chart, cutoff, alpha, sample, fine)?;
        if let Some(slot) = slot {
            slot.ready = Some(pattern);
        }
        Some(pattern)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Pattern {
    masks: [u64; 4],
    weights: [Vec3; 3],
    pub(super) coat: Coating,
}

impl Pattern {
    pub(super) fn tint(&self, [a, b, c]: [Vec3; 3]) -> Vec3 {
        let [x, y, z] = self.weights;
        a * x + b * y + c * z
    }

    pub(super) fn mask(&self, triangle: [Vec3; 3]) -> [u32; 2] {
        let m = self.masks[phase(triangle)];
        [m as u32, (m >> 32) as u32]
    }
}

// Rest-pose positions survive page rebuilds, vertex welds and instance
// motion. Avoid a face index seed: felling a neighbour would reseed a page.
fn phase(points: [Vec3; 3]) -> usize {
    let mut h = 0u32;
    for p in points {
        for value in p.to_array() {
            let bits = if value == 0. { 0 } else { value.to_bits() };
            h = (h ^ bits).wrapping_mul(0x9e37_79b1).rotate_left(13);
        }
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    (h & 3) as usize
}

fn bake(
    chart: Chart,
    cutoff: f32,
    alpha: &dyn Fn(Vec2) -> f32,
    sample: &impl Fn(Vec2) -> Coating,
    fine: bool,
) -> Option<Pattern> {
    let [a, b, c] = chart.0.map(|q| Vec3::from_array(q.map(f32::from_bits)));
    let mut weights = [Vec3::ZERO; 3];
    let mut properties = Vec3::ZERO;
    let mut masks = [0u64; 4];
    let mut hits = 0usize;
    // In units of 1/48, an upright cell has corners (0,0),(6,0),(0,6).
    // Take its centre and the centres of the three outer subtriangles.
    // Reflection about (3,3) maps them to an inverted cell.
    let taps = [(2, 2), (1, 1), (4, 1), (1, 4)];
    for y in 0..8 {
        for i in 0..(15 - 2 * y) {
            let bit = y * (16 - y) + i;
            let mut covered = 0;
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
                weights[0] += mat.rgb * w;
                weights[1] += mat.rgb * u;
                weights[2] += mat.rgb * v;
                covered += 1;
            }
            // Allocate passing taps cyclically to four binary masks.
            // A cell with k hits appears in exactly k variants. The total
            // coverage of each variant differs by less than a bit from
            // the estimate. Tiny features can survive in just one phase.
            if fine {
                for j in hits..hits + covered {
                    masks[j & 3] |= 1u64 << bit;
                }
            } else if covered != 0 {
                for m in &mut masks {
                    *m |= 1u64 << bit;
                }
            }
            hits += covered;
        }
    }
    let divisor = hits.max(1) as f32;
    let mean = properties / divisor;
    Some(Pattern {
        masks,
        weights: weights.map(|v| v / (48. * divisor)),
        coat: Coating {
            rgb: Vec3::ONE,
            roughness: mean.x.sqrt(),
            metallic: mean.y,
            emission: mean.z,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn chart() -> Chart {
        Chart::new([Vec2::ZERO, Vec2::X, Vec2::Y], Vec3::ONE).unwrap()
    }

    fn white(_: Vec2) -> Coating {
        Coating::diffuse(Vec3::ONE)
    }

    #[test]
    fn tiny_feature_has_one_quarter_bit_and_no_transparent_material() {
        let gap = |p: Vec2| if p.x + p.y < 0.06 { 1. } else { 0. };
        let old = bake(chart(), 0.5, &gap, &white, false).unwrap();
        assert_eq!(old.masks, [0; 4]);
        let fine = bake(
            chart(),
            0.5,
            &gap,
            &|p| {
                assert_eq!(gap(p), 1.);
                Coating {
                    metallic: 0.25,
                    emission: 1.,
                    ..white(p)
                }
            },
            true,
        )
        .unwrap();
        assert_eq!(fine.masks, [1, 0, 0, 0]);
        assert_eq!(fine.coat.metallic, 0.25);
        assert_eq!(fine.coat.emission, 1.);
        let weights = fine.tint([Vec3::X, Vec3::Y, Vec3::Z]);
        assert!((weights - Vec3::new(46., 1., 1.) / 48.).length() < 1e-6);
    }

    #[test]
    fn inverted_cells_and_mirrored_coordinates_keep_their_alpha_and_tint() {
        let mirror = Chart::new([Vec2::ZERO, Vec2::Y, Vec2::X], Vec3::ONE).unwrap();
        let fade = Chart::new([Vec2::ZERO, Vec2::X, Vec2::Y], Vec3::ZERO).unwrap();
        let mut cache = Patterns::default();
        for key in [chart(), mirror, fade] {
            for _ in 0..8 {
                cache.count(key);
            }
        }
        cache.allocate();
        let calls = Cell::new(0);
        let alpha = |p: Vec2| {
            calls.set(calls.get() + 1);
            if p.x < 0.125 && p.y < 0.25 {
                1.
            } else {
                0.
            }
        };
        for _ in 0..8 {
            let a = cache.resolve(chart(), 0.5, &alpha, &white).unwrap();
            let b = cache.resolve(mirror, 0.5, &alpha, &white).unwrap();
            let c = cache.resolve(fade, 0.5, &alpha, &white).unwrap();
            // Upright and inverted cells in the first rectangle, then
            // the next row (or the adjacent column after mirroring).
            assert_eq!(a.masks, [3 | (3 << 15); 4]);
            assert_eq!(b.masks, [15; 4]);
            assert_eq!(c.masks, [0; 4]);
            assert!((a.tint([Vec3::Z; 3]) - Vec3::Z).length() < 1e-6);
            assert!((b.tint([Vec3::Y; 3]) - Vec3::Y).length() < 1e-6);
        }
        assert_eq!(calls.get(), 3 * 256);
        assert!(Chart::new([Vec2::ZERO; 3], Vec3::splat(f32::NAN)).is_none());
        assert!(bake(
            chart(),
            0.5,
            &|_| 1.,
            &|p| Coating {
                roughness: f32::NAN,
                ..white(p)
            },
            true
        )
        .is_none());
    }

    #[test]
    fn mask_area_is_bounded_and_positions_survive_removal_of_a_neighbour() {
        let hits = Cell::new(0usize);
        let alpha = |p: Vec2| {
            let pass = p.x * 0.7 + p.y > 0.39;
            hits.set(hits.get() + usize::from(pass));
            if pass {
                1.
            } else {
                0.
            }
        };
        let pattern = bake(chart(), 0.5, &alpha, &white, true).unwrap();
        let counts = pattern.masks.map(|m| m.count_ones() as usize);
        assert_eq!(counts.iter().sum::<usize>(), hits.get());
        assert!(counts.iter().all(|&n| (4 * n).abs_diff(hits.get()) < 4));
        let plane = |z: usize| {
            let p = Vec3::Z * z as f32;
            [p, p + Vec3::X, p + Vec3::Y]
        };
        let mut bins = [0; 4];
        for i in 0..1024 {
            bins[phase(plane(i))] += 1;
        }
        assert!(bins.iter().all(|&n| (185..330).contains(&n)));
        let build = |start| {
            let mut cache = Patterns::default();
            for _ in start..9 {
                cache.count(chart());
            }
            cache.allocate();
            (start..9)
                .map(|i| {
                    cache
                        .resolve(chart(), 0.5, &alpha, &white)
                        .unwrap()
                        .mask(plane(i))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(&build(0)[1..], build(1).as_slice());
    }

    #[test]
    fn sparse_chart_keeps_quality_after_four_to_three_repeats_on_a_busy_page() {
        let other = Chart::new([Vec2::Y, Vec2::X, Vec2::ZERO], Vec3::ONE).unwrap();
        for repeats in [4, 3, 2, 1] {
            let mut cache = Patterns::default();
            for _ in 0..repeats {
                cache.count(chart());
            }
            for _ in 0..7 {
                cache.count(other);
            }
            cache.allocate();
            assert!(cache.0.values().all(|slot| slot.fine));
        }
        // Two equally frequent triples can afford only one upgrade.
        let selection = |order: [Chart; 2]| {
            let mut cache = Patterns::default();
            for key in order {
                for _ in 0..3 {
                    cache.count(key);
                }
            }
            cache.allocate();
            assert_eq!(cache.0.values().filter(|s| s.fine).count(), 1);
            cache.0.get(&chart()).unwrap().fine
        };
        assert_eq!(selection([chart(), other]), selection([other, chart()]));
    }

    #[test]
    fn unique_sheets_limit_temporary_cache_and_do_not_multiply_samples() {
        let mut cache = Patterns::default();
        let key = |i| Chart::new([Vec2::splat(i as f32); 3], Vec3::ONE).unwrap();
        for i in 0..512 {
            cache.count(key(i));
        }
        assert_eq!(cache.0.len(), MAX_CHARTS);
        cache.allocate();
        let calls = Cell::new(0);
        for i in 0..512 {
            cache
                .resolve(
                    key(i),
                    1.,
                    &|_| {
                        calls.set(calls.get() + 1);
                        1.
                    },
                    &white,
                )
                .unwrap();
        }
        assert_eq!(calls.get(), 512 * 64);
    }
}
