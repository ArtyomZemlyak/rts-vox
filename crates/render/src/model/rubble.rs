//! Bounded presentation of consolidated loose matter, within its collision box.
//! Four angular shards share the former solid pile's 44-triangle budget.
use super::{tri, MeshBuf, Vec3};

pub fn rubble_pile_to_mesh(variant: u8, colour: [f32; 4]) -> MeshBuf {
    let mut seed = u32::from(variant % 16)
        .wrapping_add(1)
        .wrapping_mul(0x9e37_79b9);
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 0xffff) as f32 / 65535.0
    };
    // The .01 margin is the same as fragment_to_mesh's closed 4-cell box.
    const EDGE: f32 = 1.99;
    let split_x = -0.3 + noise() * 0.6;
    let split_z = -0.3 + noise() * 0.6;
    let boxes = [
        (
            [-EDGE, -EDGE, -EDGE],
            [split_x + 0.7, -0.2 + noise() * 0.6, split_z + 0.6],
        ),
        (
            [split_x + 0.25, -EDGE, -EDGE + 0.2 + noise() * 0.4],
            [EDGE, 0.2 + noise() * 0.6, EDGE],
        ),
        (
            [-EDGE, -EDGE, split_z + 0.15],
            [split_x + 0.5, 0.5 + noise() * 0.6, EDGE],
        ),
        (
            [-0.9 + noise() * 0.3, -0.7, -0.8 + noise() * 0.3],
            [0.7 + noise() * 0.3, EDGE, 0.9 + noise() * 0.3],
        ),
    ];
    let mut out = MeshBuf::default();
    for (piece, (lo, hi)) in boxes.into_iter().enumerate() {
        let wedge = piece == 3;
        let mut vertices = if wedge {
            vec![
                [lo[0], lo[1], lo[2]],
                [hi[0], lo[1], lo[2]],
                [lo[0], hi[1], lo[2]],
                [lo[0], lo[1], hi[2]],
                [hi[0], lo[1], hi[2]],
                [lo[0], hi[1], hi[2]],
            ]
        } else {
            let mut points: Vec<_> = (0..8)
                .map(|i| {
                    [
                        if i & 1 == 0 { lo[0] } else { hi[0] },
                        if i & 2 == 0 { lo[1] } else { hi[1] },
                        if i & 4 == 0 { lo[2] } else { hi[2] },
                    ]
                })
                .collect();
            // Fractured top planes; the bottom remains seated on its support.
            for i in [2, 3, 6, 7] {
                points[i][1] -= (hi[1] - lo[1]) * (0.08 + noise() * 0.3);
            }
            points
        };
        for p in &mut vertices {
            if variant & 4 != 0 {
                p[0] = -p[0];
            }
            for _ in 0..variant % 4 {
                *p = [-p[2], p[1], p[0]];
            }
        }
        let centre = vertices.iter().copied().map(Vec3::from).sum::<Vec3>() / vertices.len() as f32;
        let faces: &[[usize; 3]] = if wedge {
            &[
                [0, 1, 2],
                [3, 5, 4],
                [0, 4, 1],
                [0, 3, 4],
                [0, 2, 5],
                [0, 5, 3],
                [1, 4, 5],
                [1, 5, 2],
            ]
        } else {
            &[
                [0, 1, 3],
                [0, 3, 2],
                [4, 6, 7],
                [4, 7, 5],
                [0, 4, 5],
                [0, 5, 1],
                [2, 3, 7],
                [2, 7, 6],
                [0, 2, 6],
                [0, 6, 4],
                [1, 5, 7],
                [1, 7, 3],
            ]
        };
        let shade = 0.82 + noise() * 0.25;
        let tint = [
            colour[0] * shade,
            colour[1] * shade,
            colour[2] * shade,
            colour[3],
        ];
        for face in faces {
            let mut p = face.map(|i| vertices[i]);
            let [a, b, c] = p.map(Vec3::from);
            let mut normal = (b - a).cross(c - a).normalize();
            if normal.dot((a + b + c) / 3.0 - centre) < 0.0 {
                p.swap(1, 2);
                normal = -normal;
            }
            tri(p, normal.to_array(), tint, &mut out);
        }
    }
    debug_assert_eq!(out.idx.len(), 44 * 3);
    out
}

fn push_bipyramid(
    out: &mut MeshBuf,
    center: Vec3,
    axis: Vec3,
    right: Vec3,
    up: Vec3,
    half_len: f32,
    half_w: f32,
    half_t: f32,
    tint: [f32; 4],
) {
    let tip_a = center + axis * half_len;
    let tip_b = center - axis * (half_len * 0.85);
    let r0 = center + right * half_w;
    let r1 = center + up * half_t;
    let r2 = center - right * half_w;
    let r3 = center - up * half_t;
    let ring = [r0, r1, r2, r3];
    for i in 0..4 {
        let a = ring[i];
        let b = ring[(i + 1) & 3];
        for (p0, p1, p2) in [(tip_a, a, b), (tip_b, b, a)] {
            let mut verts = [p0.to_array(), p1.to_array(), p2.to_array()];
            let mut n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
            if n.dot((p0 + p1 + p2) / 3.0 - center) < 0.0 {
                verts.swap(1, 2);
                n = -n;
            }
            tri(verts, n.to_array(), tint, out);
        }
    }
}

/// Crossed irregular conifer needle-tuft cluster for felled `mat == 4` foliage debris.
pub fn foliage_tuft_to_mesh(variant: u8, half_extent: f32, colour: [f32; 4]) -> MeshBuf {
    let mut seed = u32::from(variant)
        .wrapping_add(17)
        .wrapping_mul(0x9e37_79b9);
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 0xffff) as f32 / 65535.0
    };
    let mut out = MeshBuf::default();
    let e = half_extent.max(0.2);
    for idx in 0..4 {
        let yaw = (idx as f32) * 1.57 + (noise() - 0.5) * 0.75;
        let pitch = (noise() - 0.35) * 1.15;
        let axis = Vec3::new(
            yaw.cos() * pitch.cos(),
            pitch.sin(),
            yaw.sin() * pitch.cos(),
        )
        .normalize_or(Vec3::X);
        let ref_up = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let right = ref_up.cross(axis).normalize_or(Vec3::Z);
        let up = axis.cross(right).normalize_or(Vec3::Y);
        let offset = Vec3::new(
            (noise() - 0.5) * e * 0.45,
            (noise() - 0.5) * e * 0.38,
            (noise() - 0.5) * e * 0.45,
        );
        let half_len = e * (0.68 + noise() * 0.32);
        let half_w = e * (0.28 + noise() * 0.16);
        let half_t = e * (0.14 + noise() * 0.10);
        let shade = 0.76 + noise() * 0.34;
        let tint = [
            colour[0] * shade,
            colour[1] * shade,
            colour[2] * shade,
            colour[3],
        ];
        push_bipyramid(&mut out, offset, axis, right, up, half_len, half_w, half_t, tint);
    }
    out
}

/// Jagged elongated bark/timber splinters for felled `mat == 5` wood debris.
pub fn wood_splinter_to_mesh(variant: u8, half_extent: f32, colour: [f32; 4]) -> MeshBuf {
    let mut seed = u32::from(variant)
        .wrapping_add(41)
        .wrapping_mul(0x85eb_ca6b);
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 0xffff) as f32 / 65535.0
    };
    let mut out = MeshBuf::default();
    let e = half_extent.max(0.2);
    for idx in 0..3 {
        let yaw = (idx as f32) * 2.09 + (noise() - 0.5) * 0.65;
        let pitch = (noise() - 0.5) * 0.75;
        let axis = Vec3::new(
            yaw.cos() * pitch.cos(),
            pitch.sin(),
            yaw.sin() * pitch.cos(),
        )
        .normalize_or(Vec3::X);
        let ref_up = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let right = ref_up.cross(axis).normalize_or(Vec3::Z);
        let up = axis.cross(right).normalize_or(Vec3::Y);
        let offset = Vec3::new(
            (noise() - 0.5) * e * 0.36,
            (noise() - 0.5) * e * 0.28,
            (noise() - 0.5) * e * 0.36,
        );
        let half_len = e * (0.85 + noise() * 0.28);
        let half_w = e * (0.16 + noise() * 0.10);
        let half_t = e * (0.12 + noise() * 0.08);
        let shade = 0.78 + noise() * 0.34;
        let tint = [
            colour[0] * shade,
            colour[1] * shade,
            colour[2] * shade,
            colour[3],
        ];
        push_bipyramid(&mut out, offset, axis, right, up, half_len, half_w, half_t, tint);
    }
    out
}

/// Number of deterministic chipped irregular single-voxel debris shard archetypes.
pub const DEBRIS_SHARD_VARIANTS: u8 = 6;

/// Deterministic chipped irregular single-voxel debris shard (beveled concrete chunk,
/// jagged armor splinter, fractured wedge, chipped slab, broken corner block, tapered
/// shrapnel) strictly enclosed within `[-0.49, 0.49]^3` (matching unit voxel physical
/// bounds so debris never floats or clips) with exact 12-triangle / 1-meshlet budget.
pub fn debris_shard_to_mesh(variant: u8, colour: [f32; 4]) -> MeshBuf {
    const E: f32 = 0.49;
    // Closed 8-vertex hexahedron topology (12 triangles = 36 indices = 1 GPU meshlet).
    // Corner index bits: bit0 = +X, bit1 = +Y, bit2 = +Z.
    const FACES: [[usize; 3]; 12] = [
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
    ];
    // Per-facet tonal variation so chipped fracture diagonals catch directional light.
    const FACET_SHADE: [f32; 12] = [
        0.92, 0.96, 1.00, 0.94, 0.88, 0.91, 1.04, 0.98, 0.93, 0.89, 1.02, 0.95,
    ];

    // Each archetype preserves at least one vertex on all six bounds `+-E`, guaranteeing
    // exact `[-0.49, 0.49]^3` AABB bounds and a closed watertight outward-facing manifold.
    let corners: [[f32; 3]; 8] = match variant % DEBRIS_SHARD_VARIANTS {
        // 0: Beveled concrete chunk (broad base on -Y, asymmetric chipped top corners)
        0 => [
            [-E, -E, -E],
            [E, -E, -0.78 * E],
            [-E, 0.72 * E, -E],
            [0.48 * E, E, -0.62 * E],
            [-0.82 * E, -E, E],
            [E, -E, E],
            [-0.70 * E, E, 0.76 * E],
            [0.36 * E, 0.34 * E, 0.58 * E],
        ],
        // 1: Jagged armor splinter (oblique tapered metallic shard)
        1 => [
            [-E, -E, -0.42 * E],
            [E, -0.58 * E, -0.26 * E],
            [-0.64 * E, 0.74 * E, -E],
            [0.86 * E, E, -0.30 * E],
            [-0.88 * E, -0.62 * E, 0.32 * E],
            [0.72 * E, -0.44 * E, E],
            [-0.42 * E, 0.86 * E, 0.68 * E],
            [E, 0.62 * E, 0.52 * E],
        ],
        // 2: Fractured wedge (steep roof-to-side masonry cleavage)
        2 => [
            [-E, -E, -E],
            [E, -E, -0.84 * E],
            [-E, E, -0.78 * E],
            [0.14 * E, 0.08 * E, -0.72 * E],
            [-E, -E, E],
            [E, -0.74 * E, E],
            [-0.72 * E, E, E],
            [0.28 * E, -0.05 * E, 0.82 * E],
        ],
        // 3: Chipped slab (angled plate bevels & undercut rear edge)
        3 => [
            [-E, -E, -E],
            [E, -0.82 * E, -E],
            [-0.76 * E, 0.42 * E, -0.82 * E],
            [0.82 * E, 0.24 * E, -0.68 * E],
            [-0.74 * E, -0.72 * E, E],
            [E, -E, 0.80 * E],
            [-0.54 * E, E, 0.62 * E],
            [0.64 * E, 0.38 * E, E],
        ],
        // 4: Broken corner block (three recessed blasted corners)
        4 => [
            [-0.52 * E, -0.58 * E, -0.54 * E],
            [E, -E, -E],
            [-E, E, -0.76 * E],
            [0.62 * E, 0.68 * E, -E],
            [-E, -E, E],
            [0.68 * E, -0.64 * E, E],
            [-0.64 * E, E, 0.56 * E],
            [E, 0.44 * E, 0.66 * E],
        ],
        // 5: Tapered shrapnel shard (skewed multi-faceted blast splinter)
        _ => [
            [-E, -0.66 * E, -0.74 * E],
            [0.58 * E, -E, -E],
            [-0.48 * E, E, -0.52 * E],
            [E, 0.52 * E, -0.60 * E],
            [-0.62 * E, -E, 0.64 * E],
            [E, -0.46 * E, E],
            [-0.82 * E, 0.60 * E, E],
            [0.40 * E, 0.78 * E, 0.48 * E],
        ],
    };

    let mut out = MeshBuf::default();
    for (face_idx, face) in FACES.into_iter().enumerate() {
        let verts = face.map(|i| corners[i]);
        let [a, b, c] = verts.map(Vec3::from);
        let normal = (b - a).cross(c - a).normalize();
        let shade = FACET_SHADE[face_idx];
        let tint = [
            colour[0] * shade,
            colour[1] * shade,
            colour[2] * shade,
            colour[3],
        ];
        tri(verts, normal.to_array(), tint, &mut out);
    }
    debug_assert_eq!(out.idx.len(), 36);
    out
}
