use super::{band, fit, pines};
use super::super::{CrownSite, Tree, crown_page, grass};
use bevy::prelude::{Vec3, Vec2};
use render::gas::water_rays::{Coating, Surface};

#[test]
fn canopy_whorl_sparse_atlas_keeps_the_previous_branch() {
    for empty in [band(|_, _| false), band(|_, y| y == 100), band(|x, y| x == 4 && y < 40)] {
        let w = fit(0.46, empty, true);
        assert_eq!(w.peak, Vec2::new(0.46, 0.175));
        assert_eq!(w.radius, 0.427);
        let (t, reach, uv) = w.tip(0.47, 1.08, -0.29, 0.709);
        assert_eq!((t, reach), (0.47, 1.08));
        assert_eq!(uv, Vec2::new(0.46 - 0.29, 0.709));
    }
}

#[test]
fn canopy_whorl_quartiles_follow_real_foliage_and_stay_on_the_chart() {
    let high = band(|_, y| y < 256).unwrap();
    let low = band(|_, y| y >= 192).unwrap();
    assert_eq!((high.top, high.centre, high.bottom), (8.5/64., 0.5, 24.5/64.));
    let tall = fit(0.46, Some(high), true);
    let skirt = fit(0.46, Some(low), true);
    assert!(tall.radius > skirt.radius && tall.lift > skirt.lift);
    for band in [high, low] {
        let full = fit(0.46, Some(band), true);
        let planted = fit(0.46, Some(band), false);
        assert_eq!((planted.radius, planted.lift), (0.427, 0.));
        assert_eq!(planted.peak, full.peak);
        let (t, r, uv) = full.tip(0.47, 1.17, 0.348, 0.744);
        assert!(t < full.height && r * full.radius < 0.64);
        assert!(uv.min_element() > 0. && uv.max_element() < 1.);
        assert_eq!(planted.tip(0.47, 1.17, 0.348, 0.744).2, uv);
    }
}

#[test]
fn canopy_whorl_all_charts_keep_ray_geometry_and_shared_uvs() {
    let atlas = pines();
    for tile in 0..8 {
        let draw = |site| {
            let mut g = grass::TileGeometry::default();
            Tree::silhouette(&mut g, [420, 77, 360], 47, tile << 18, site);
            g
        };
        // Keep the island number fixed to compare three types of owner.
        let g = draw(CrownSite::Scattered(1., false));
        for site in [CrownSite::Planted(22.), CrownSite::Stock] {
            let other = draw(site);
            assert_eq!(g.indices, other.indices);
            assert_eq!(g.uvs, other.uvs);
        }
        assert_eq!((g.positions.len(), g.indices.len()), (17, 30));
        for &[u, v] in &g.uvs {
            assert_eq!((u*4.) as u32 + 4*(v*2.) as u32, tile);
        }
        let up = super::super::grove_variation(420, 360).rest_rotation() * Vec3::Y;
        let peak = Vec3::from_array(g.positions[12]);
        let width = Vec3::from_array(g.positions[0]).distance(Vec3::from_array(g.positions[1])) / 1.1;
        for i in 0..4 {
            let a = Vec3::from_array(g.positions[13 + i]) - peak;
            let b = Vec3::from_array(g.positions[13 + (i+1)%4]) - peak;
            assert!(a.cross(b).dot(up) > 0. && a.dot(up) < 0.);
            let extent = a.cross(up).length() / width;
            assert!((0.48..0.64).contains(&extent));
        }
        let mesh = crown_page(g);
        let surface = Surface::read_cutout(
            &mesh, 0.42, |_| Coating::diffuse(Vec3::ONE),
            |uv| {
                let texel = (uv * 1024.).as_uvec2();
                let i = (texel.y * 1024 + texel.x) as usize;
                atlas[i * 4 + 3] as f32 / 255.
            },
        ).unwrap();
        assert_eq!(surface.len(), 10);
    }
}
