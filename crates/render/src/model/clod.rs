//! Loose earth. Only an entirely filled rectangular subvolume receives a
//! fractured exterior. Concave pieces, thin rods and vehicle parts keep their
//! actual occupancy. All dimensions below are in fragment-local cell units.
use super::{tri, MeshBuf, Vec3};

pub const FIRST_CLOD: u8 = 71;
pub const CLOD_FORMS: u8 = 8;

/// Interior gaps must never be bridged. A solid prism is uniquely defined by
/// the lowest/highest occupied bit, then verified with at most sixteen rows.
pub fn clod_span(mask: u64, side: u8) -> Option<[u8; 3]> {
    if !(2..=4).contains(&side) || mask.count_ones() < 3 {
        return None;
    }
    let stride = u32::from(side);
    let decode = |i: u32| [i % stride, i / stride % stride, i / (stride * stride)];
    let lo = decode(mask.trailing_zeros());
    let hi = decode(63 - mask.leading_zeros());
    if hi[2] >= stride || (0..3).any(|k| hi[k] < lo[k]) {
        return None;
    }
    let span: [u32; 3] = std::array::from_fn(|k| hi[k] - lo[k] + 1);
    if span.iter().filter(|&&s| s > 1).count() < 2
        || span.iter().product::<u32>() != mask.count_ones()
    {
        return None;
    }
    let row = ((1u64 << span[0]) - 1) << lo[0];
    let mut expected = 0;
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            expected |= row << (stride * (y + stride * z));
        }
    }
    (mask == expected).then(|| span.map(|n| n as u8))
}

/// Seven irregular split faces, a sheared shoulder and two offset tips.
/// A prism's physical centre coincides with its box centre for every mask
/// offset. Fit each axis to the same 0.01-cell clearance as fragment_to_mesh.
pub fn clod_to_mesh(span: [u8; 3], form: u8, colour: [f32; 4]) -> MeshBuf {
    const N: usize = 7;
    let mut seed = (u32::from(form % CLOD_FORMS) + 1).wrapping_mul(0x9e37_79b9);
    let mut rand = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 0xffff) as f32 / 65535.
    };
    let thin = (0..3).min_by_key(|&a| span[a]).unwrap();
    let mut pts = [Vec3::ZERO; 2 * N + 2];
    let start = std::f32::consts::TAU * rand();
    let shift = 0.07 + 0.16 * rand();
    for i in 0..N {
        let angle = start + (i as f32 + 0.29 * rand()) * std::f32::consts::TAU / N as f32;
        let r = 0.81 + 0.25 * rand();
        let top = 0.56 + 0.36 * rand();
        let shear = angle + shift;
        pts[i] = Vec3::new(r * angle.cos(), r * angle.sin(), -0.91 + 0.51 * rand());
        pts[i + N] = Vec3::new(top * shear.cos(), top * shear.sin(), 0.14 + 0.70 * rand());
    }
    pts[2 * N] = Vec3::new(0.5 * rand() - 0.25, 0.5 * rand() - 0.25, -1.);
    pts[2 * N + 1] = Vec3::new(0.7 * rand() - 0.35, 0.7 * rand() - 0.35, 1.);
    let lo = pts.into_iter().reduce(Vec3::min).unwrap();
    let hi = pts.into_iter().reduce(Vec3::max).unwrap();
    let size = Vec3::from_array(span.map(|v| f32::from(v) - 0.02));
    for v in &mut pts {
        let unit = (*v - lo) / (hi - lo) - Vec3::splat(0.5);
        *v = size
            * match thin {
                0 => Vec3::new(unit.z, unit.x, unit.y),
                1 => Vec3::new(unit.y, unit.z, unit.x),
                _ => unit,
            };
    }
    let mut mesh = MeshBuf::default();
    let mut facet = |a: usize, b: usize, c: usize| {
        let [a, b, c] = [pts[a], pts[b], pts[c]];
        let normal = (b - a).cross(c - a).normalize();
        let tint = 0.74 + 0.32 * rand();
        let [r, g, b0, alpha] = colour;
        tri(
            [a.to_array(), b.to_array(), c.to_array()],
            normal.to_array(),
            [r * tint, g * tint, b0 * tint, alpha],
            &mut mesh,
        );
    };
    for i in 0..N {
        let j = (i + 1) % N;
        facet(2 * N, j, i);
        facet(i, j, i + N);
        facet(i + N, j, j + N);
        facet(2 * N + 1, i + N, j + N);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn only_complete_prisms_with_a_broad_face_are_admitted() {
        for mask in [0, 1, 3, 15, 0x13, 0x9009, 0x27, 0x57, 0x1248] {
            assert_eq!(clod_span(mask, 4), None);
        }
        assert_eq!(clod_span(0x33, 4), Some([2, 2, 1]));
        assert_eq!(clod_span(0x33 << 42, 4), Some([2, 2, 1]));
        assert_eq!(clod_span(0x33 << 42, 2), None);
        assert_eq!(clod_span(0x33, 2), Some([2, 1, 2]));
        assert_eq!(clod_span(0xff, 2), Some([2; 3]));
        assert_eq!(clod_span(0xffff_ffff_ffff_0000, 4), Some([4, 4, 3]));
        // A missing corner replaced by another occupied cell is not a prism.
        assert_eq!(clod_span(0x35, 4), None);
    }

    #[test]
    fn every_clod_is_closed_outward_wound_bounded_and_within_two_meshlets() {
        for form in 0..CLOD_FORMS {
            for span in [[2, 2, 1], [4, 1, 3], [1, 3, 2], [2, 2, 2], [4, 4, 3]] {
                let mesh = clod_to_mesh(span, form, [1.; 4]);
                assert_eq!(mesh.idx.len(), 28 * 3);
                let mut edges = BTreeMap::new();
                let mut volume = 0.;
                for indices in mesh.idx.chunks_exact(3) {
                    let [a, b, c] = [indices[0], indices[1], indices[2]]
                        .map(|i| Vec3::from_array(mesh.pos[i as usize]));
                    let cross = (b - a).cross(c - a);
                    let normal = Vec3::from_array(mesh.nrm[indices[0] as usize]);
                    assert!(cross.length_squared() > 1e-6);
                    assert!(normal.dot(cross.normalize()) > 0.999);
                    volume += a.dot(cross) / 6.;
                    for (a, b) in [(a, b), (b, c), (c, a)] {
                        let a = a.to_array().map(f32::to_bits);
                        let b = b.to_array().map(f32::to_bits);
                        let (key, sign) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                        let edge = edges.entry(key).or_insert((0, 0));
                        edge.0 += 1;
                        edge.1 += sign;
                    }
                }
                assert!(edges.values().all(|v| *v == (2, 0)));
                let mut bbox_volume = 1.;
                for (i, cells) in span.into_iter().enumerate() {
                    let limit = f32::from(cells) * 0.5 - 0.01;
                    let values = mesh.pos.iter().map(|p| p[i]);
                    assert!((values.clone().reduce(f32::min).unwrap() + limit).abs() < 1e-5);
                    assert!((values.reduce(f32::max).unwrap() - limit).abs() < 1e-5);
                    bbox_volume *= 2. * limit;
                }
                assert!((0.26..0.95).contains(&(volume / bbox_volume)));
            }
        }
    }
}
