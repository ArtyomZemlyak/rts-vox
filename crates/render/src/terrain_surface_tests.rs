//! Renderer-only oracle. Double precision scalar tensor products and dense
//! bracketing are independent of the packed shader's separable f32 evaluation.
use bevy::math::{DVec3, Vec3};

fn occupied(scene: usize, x: i32, y: i32, z: i32) -> bool {
    match scene {
        0 => y < 0,
        1 => 2 * y + x - z < 0,
        2 => y < 0 && x * x + y * y + z * z >= 64,
        3 => y < 8 && x * x + y * y >= 25,
        _ => y < -3 || (y >= 2 && y < 7 && x + z < 5),
    }
}
fn stencil(scene: usize, q: [i32; 3]) -> u32 {
    let [x, y, z] = q;
    (0..27).fold(0, |mask, i| {
        let v = occupied(scene, x + i % 3 - 1, y + i / 9 - 1, z + i / 3 % 3 - 1);
        mask | (v as u32) << i
    })
}
fn oracle(u: DVec3, bits: u32) -> f64 {
    let basis = |t: f64| [0.5 * (1. - t).powi(2), 0.5 + t - t * t, 0.5 * t * t];
    let [x, y, z] = u.to_array().map(basis);
    let mut f = 0.5;
    for i in 0..27 {
        if bits & (1 << i) != 0 {
            f -= x[i % 3] * y[i / 9] * z[i / 3 % 3];
        }
    }
    f
}
fn evaluate(u: Vec3, bits: u32) -> (Vec3, f32) {
    let [x, y, z] = u
        .to_array()
        .map(|t| Vec3::new(0.5 * (1. - t) * (1. - t), 0.5 + t - t * t, 0.5 * t * t));
    let [dx, dy, dz] = u.to_array().map(|t| Vec3::new(t - 1., 1. - 2. * t, t));
    let mut normal = Vec3::ZERO;
    let mut f = 0.5;
    for j in 0..9 {
        let v = bits >> (3 * j);
        let row = Vec3::new((v & 1) as f32, ((v >> 1) & 1) as f32, ((v >> 2) & 1) as f32);
        let h = row.dot(x);
        let (a, b) = (j / 3, j % 3);
        normal -= Vec3::new(
            row.dot(dx) * y[a] * z[b],
            h * dy[a] * z[b],
            h * y[a] * dz[b],
        );
        f -= h * y[a] * z[b];
    }
    (normal, f)
}

fn root(u: Vec3, rd: Vec3, span: f32, bits: u32) -> Option<f32> {
    let f = |t| evaluate(u + rd * t, bits).1;
    let slope = rd.abs().element_sum();
    if f(0.) <= 0.000002 {
        return Some(0.);
    }
    if f(0.) > span * slope + 0.00002 {
        return None;
    }
    let (mut start, mut width) = (0u32, 128u32);
    for _ in 0..32 {
        let mid = span * (start as f32 + 0.5 * width as f32) / 128.;
        let radius = 0.5 * span * width as f32 / 128.;
        let fm = f(mid);
        if fm <= slope * radius + 0.00002 {
            if width > 1 {
                width >>= 1;
                continue;
            }
            if fm <= 0.000002 {
                return Some(mid);
            }
            if f(mid + radius) <= 0.000002 {
                return Some(mid + radius);
            }
        }
        start += width;
        if start >= 128 {
            return None;
        }
        width = start & start.wrapping_neg();
    }
    if f(span) > 0. {
        return None;
    }
    let (mut a, mut b) = (span * start as f32 / 128., span);
    for _ in 0..8 {
        let mid = 0.5 * (a + b);
        if f(mid) > 0. {
            a = mid;
        } else {
            b = mid;
        }
    }
    Some(b)
}

#[test]
fn ten_thousand_first_hits_planes_diagonals_craters_caves_and_overhangs() {
    let mut seed = 42u32;
    let mut sample = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f64 / u32::MAX as f64
    };
    let (mut max_t, mut max_angle) = (0.0_f64, 0.0_f64);
    for scene in 0..5 {
        for _ in 0..2000 {
            let px = sample() * 6. - 3.;
            let pz = sample() * 6. - 3.;
            let mut eye = DVec3::new(px, 9., pz);
            let mut rd =
                DVec3::new(0.12 * (sample() - 0.5), -1., 0.12 * (sample() - 0.5)).normalize();
            if scene >= 3 {
                eye.y = 0.;
                rd.y = -rd.y;
                if scene == 4 {
                    eye.x -= 3.;
                }
            }
            // Reference first entrance, including a root exactly on a boundary.
            let field = |t: f64| {
                let p = eye + rd * t;
                let q = p.floor();
                oracle(p - q, stencil(scene, q.as_ivec3().to_array()))
            };
            let mut b = (0..=400)
                .map(|i| i as f64 / 16.)
                .find(|&t| field(t) <= 1e-12)
                .expect("reference hit");
            let mut a = b - 1. / 16.;
            for _ in 0..32 {
                let mid = 0.5 * (a + b);
                if field(mid) > 0. {
                    a = mid;
                } else {
                    b = mid;
                }
            }
            let mut t = 0.;
            let (hit, normal) = loop {
                assert!(t < 25., "hole in scene {scene}");
                let p = eye + rd * t;
                let q = (p + rd.signum() * 1e-9).floor();
                let face = q + rd.signum().max(DVec3::ZERO);
                let next = ((face - eye) / rd).min_element();
                let bits = stencil(scene, q.as_ivec3().to_array());
                let u = (p - q).as_vec3();
                if let Some(dt) = root(u, rd.as_vec3(), (next - t) as f32, bits) {
                    break (
                        t + dt as f64,
                        evaluate(u + rd.as_vec3() * dt, bits)
                            .0
                            .as_dvec3()
                            .normalize(),
                    );
                }
                t = next;
            };
            let point = eye + rd * b;
            let density = |p: DVec3| {
                oracle(
                    p - p.floor(),
                    stencil(scene, p.floor().as_ivec3().to_array()),
                )
            };
            let reference = DVec3::from_array(
                [DVec3::X, DVec3::Y, DVec3::Z]
                    .map(|e| density(point + e * 1e-5) - density(point - e * 1e-5)),
            )
            .normalize();
            let angle = normal.dot(reference).clamp(-1., 1.).acos().to_degrees();
            assert!(
                (hit - b).abs() <= 0.02 && angle <= 1.,
                "scene {scene} at {point} dt={} angle={angle}",
                hit - b
            );
            max_t = max_t.max((hit - b).abs());
            max_angle = max_angle.max(angle);
        }
    }
    println!("10000 rays: max dt={max_t:.7}, max angle={max_angle:.5}, holes=0");
}

#[test]
fn stencil_is_continuous_across_brick_and_ring_boundaries() {
    for x in [4, 8, 16, 32, 1280] {
        let mut a = 0u32;
        let mut b = 0u32;
        for i in 0..27 {
            let row = i / 3;
            let k = x + i % 3 + row * 7;
            a |= u32::from(k % 5 < 2) << i;
            b |= u32::from((k + 1) % 5 < 2) << i;
        }
        for y in [0., 0.3, 1.] {
            let (n, f) = evaluate(Vec3::new(1., y, 0.45), a);
            let (m, g) = evaluate(Vec3::new(0., y, 0.45), b);
            assert!((f - g).abs() < 1e-6 && (n - m).length() < 1e-6);
        }
    }
}

#[test]
fn perimeter_stencil_replicates_only_the_last_live_column_including_corners() {
    let source = include_str!("terrain_surface.wgsl");
    for fragment in [
        "bits=perimeter_stencil(q,lo,hi)",
        "hi.xz!=p.distant_bounds.xz",
        "first!=vec2(0)",
        "if b==0x80000000u {return b;}",
        "packed_material(clamp(q+off,first,last))",
        "((b&~0x4924924u)<<1u)|(b&0x1249249u)",
        "((b&~0x1249249u)>>1u)|(b&0x4924924u)",
        "((b&~0x70381c0u)<<3u)|(b&0x01c0e07u)",
        "((b&~0x01c0e07u)>>3u)|(b&0x70381c0u)",
    ] {
        assert!(source.contains(fragment), "{fragment}");
    }
    // Compare every basis coefficient with a scalar clamped lookup.
    // A bit crossing into the next Z row or Y plane fails this test.
    for dx in -1i32..=1 {
        for dz in -1i32..=1 {
            for bit in 0..27 {
                let mut b = 1u32 << bit;
                b = match dx {
                    -1 => ((b & !0x4924924) << 1) | (b & 0x1249249),
                    1 => ((b & !0x1249249) >> 1) | (b & 0x4924924),
                    _ => b,
                };
                b = match dz {
                    -1 => ((b & !0x70381c0) << 3) | (b & 0x01c0e07),
                    1 => ((b & !0x01c0e07) >> 3) | (b & 0x70381c0),
                    _ => b,
                };
                let expected = (0i32..27).fold(0u32, |mask, i| {
                    let x = (i % 3 + dx).clamp(0, 2);
                    let z = (i / 3 % 3 + dz).clamp(0, 2);
                    mask | (u32::from(x + 3 * z + 9 * (i / 9) == bit) << i)
                });
                assert_eq!(b, expected, "dx={dx} dz={dz} bit={bit}");
            }
        }
    }
}

#[test]
fn one_cell_rise_meets_the_perimeter_with_a_continuous_tangent() {
    // Earth below y=0 and a single extra layer starting at z=1.
    // The unsmoothed last rows jump from 0 to 1 at this point.
    let lower = 0x1ff | (0b111_000_000 << 9);
    let upper = 0x1ff | (0b111_111_000 << 9);
    for x in [0., 0.5, 1.] {
        for (bits, z) in [(lower, 1.), (upper, 0.)] {
            let t = root(Vec3::new(x, 1., z), Vec3::NEG_Y, 1., bits).unwrap();
            assert!((t - 0.5).abs() < 0.001);
            let (normal, field) = evaluate(Vec3::new(x, 0.5, z), bits);
            assert!(field.abs() < 1e-6);
            assert!((normal - Vec3::new(0., 0.5, -0.75)).length() < 1e-6);
        }
    }
}
