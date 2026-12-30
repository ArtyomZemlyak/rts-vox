use super::{grass, pine_variation, pines, world_quality, CrownSite, Tree};
use bevy::prelude::*;
use render::gas::water_rays::{Coating, Object, Surface};

fn exterior(root: [i32; 3], tile: u32, height: i32) -> grass::TileGeometry {
    let survey = world_quality::built_in();
    let seed = (tile << 18) | (tile << 27);
    let mut g = grass::TileGeometry::default();
    Tree::silhouette(
        &mut g,
        root,
        height,
        seed,
        CrownSite::Exterior(survey, 0.64),
    );
    g
}

#[test]
fn canopy_exterior_preserves_the_six_face_budget_and_folds_across_the_axis() {
    let map = world_quality::built_in();
    let [w, d] = map.size.map(|v| v as i32);
    for [x, z] in [
        [-29, d / 2],
        [w + 28, d / 2],
        [w / 2, -29],
        [w / 2, d + 28],
        [-23, -22],
    ] {
        let var = pine_variation(x, z);
        let axis = var.rest_rotation() * Vec3::Y;
        let root = vec2(x as f32 + 0.5, z as f32 + 0.5) + var.jitter_xz;
        let border = root.clamp(Vec2::ZERO, vec2(w as f32, d as f32));
        let away = (root - border).normalize();
        let (ground, _) = map.exterior_surface(root.x, root.y).unwrap();
        for tile in 0..8 {
            for height in [16, 78] {
                let g = exterior([x, 0, z], tile, height);
                assert_eq!((g.positions.len(), g.indices.len()), (12, 18));
                assert_eq!(
                    (g.uvs.len(), g.uvs_b.len(), g.normals.len(), g.colors.len()),
                    (12, 12, 12, 12)
                );
                let p = |i: usize| Vec3::from(g.positions[i]);
                for i in 0..12 {
                    let point = p(i);
                    // The entire convex hull must lie beyond the supporting
                    // plane, including the tallest trees at a corner.
                    assert!((point.xz() - border).dot(away) >= 0.23);
                    assert!((Vec3::from(g.normals[i]).length() - 1.).abs() < 1e-4);
                    let [u, v] = g.uvs[i];
                    assert_eq!((u * 4.) as u32 + 4 * (v * 2.) as u32, tile);
                    assert_eq!(g.uvs_b[i][1], g.uvs_b[0][1]);
                    assert!((g.uvs_b[i][0] - (point.y - ground).max(0.)).abs() < 1e-4);
                }
                let a = p(8);
                let b = p(9);
                let c = p(10);
                let d = p(11);
                let n0 = (b - a).cross(c - a);
                let n1 = (c - a).cross(d - a);
                assert!(n0.dot(axis) > 0. && n1.dot(axis) > 0.);
                assert!(n0.normalize().dot(n1.normalize()) < 0.999);
                let span = p(1).distance(p(0)) / 1.1;
                let overhead = (n0 + n1).dot(axis) * 0.5;
                assert!((0.27..0.62).contains(&(overhead / (span * span))));
            }
        }
    }
}

#[test]
fn canopy_exterior_all_charts_reach_ray_masks_without_extra_geometry() {
    let atlas = pines();
    for tile in 0..8 {
        let g = exterior([-72, 0, 384], tile, 54);
        let mesh = g.into_mesh();
        assert_eq!(Surface::face_capacity(&mesh), Some(6));
        let shape = Surface::read_cutout(
            &mesh,
            0.42,
            |_| Coating::diffuse(Vec3::ONE),
            |uv| {
                let p = (uv * 1024.).as_uvec2();
                atlas[4 * (p.y * 1024 + p.x) as usize + 3] as f32 / 255.
            },
        )
        .unwrap();
        assert_eq!(shape.len(), 6, "atlas tile {tile}");
        assert_eq!(shape.payload_bytes(), 12 * 12 + 18 * 2 + 6 * (8 + 8));
        assert!(Object::new(shape, &GlobalTransform::IDENTITY, Vec3::ONE).is_some());
    }
}
