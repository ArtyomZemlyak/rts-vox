//! Exposed beds on the inside bends of the proving ground passes.
//! All distances are decimetres along the road, across it and along strike.
//! Follow the actual centre lines. Leave the low saddles and the drainage
//! gaps between groups bare. Nothing here changes the navigable surface.
use super::{GroundSurvey, Quat, Vec2, Vec3, hash};
use modding::range::RangeLayout;

struct Cut {
    road: usize,
    segment: usize,
    ledges: &'static [[i16; 3]],
}

const CUTS: [Cut; 4] = [
    Cut {
        road: 7,
        segment: 1,
        ledges: &[
            [121, 70, 47],
            [181, 73, 69],
            [201, 62, 39],
            [281, 65, 63],
            [307, 88, 81],
            [347, 96, 55],
            [359, 77, 51],
        ],
    },
    Cut {
        road: 7,
        segment: 2,
        ledges: &[
            [18, 72, 61],
            [51, 87, 94],
            [76, 68, 66],
            [109, 96, 55],
            [220, 86, 84],
            [261, 88, 73],
            [247, 60, 44],
            [290, 68, 52],
            [371, 76, 54],
            [402, 66, 43],
        ],
    },
    Cut {
        road: 4,
        segment: 1,
        ledges: &[
            [17, 67, 57],
            [74, 75, 103],
            [94, 57, 61],
            [128, 99, 66],
            [135, 66, 54],
            [209, 91, 96],
            [233, 69, 91],
            [219, 57, 39],
            [271, 58, 68],
            [307, 73, 74],
            [347, 85, 85],
            [356, 64, 48],
        ],
    },
    Cut {
        road: 3,
        segment: 1,
        ledges: &[
            [41, -72, 50],
            [84, -87, 67],
            [151, -82, 51],
            [215, -62, 43],
            [232, -79, 74],
            [283, -90, 95],
            [293, -61, 47],
            [385, -65, 64],
            [94, 84, 76],
            [147, 91, 55],
            [255, 68, 47],
            [323, 84, 61],
        ],
    },
];

// The surface in the packed heightfield predates the road cut. These
// ledges may only sit on the carved bed, never on a mound, ramp or pad.
pub(super) fn bed_y(map: &RangeLayout, x: i32, z: i32) -> Option<i32> {
    let natural = map.heightfield.as_ref()?.height(x, z)?;
    if natural <= map.ground_level {
        return Some(natural);
    }
    let rise = (natural - map.ground_level) as u32;
    let mut height = rise;
    for road in &map.roads {
        for pair in road.points.windows(2) {
            if let Some(y) =
                sim_core::blast::road_grade(x, z, pair[0], pair[1], road.width / 2, rise)
            {
                height = height.min(y);
            }
        }
    }
    Some(map.ground_level + height as i32)
}

pub(super) fn scatter(
    s: &GroundSurvey,
    map: &RangeLayout,
    mut place: impl FnMut(i32, i32, f32, u32, bool) -> bool,
) {
    if !map.scattered_forest
        || s.size != [10000, 10000]
        || s.layers() < render::ground_survey::FLOODPLAIN_LAYERS
    {
        return;
    }
    for cut in CUTS {
        let Some(road) = map.roads.get(cut.road) else {
            continue;
        };
        let Some(pair) = road.points.get(cut.segment..=cut.segment + 1) else {
            continue;
        };
        let start = Vec2::new(pair[0][0] as f32, pair[0][1] as f32);
        let delta = Vec2::new(pair[1][0] as f32, pair[1][1] as f32) - start;
        let Some(tangent) = delta.try_normalize() else {
            continue;
        };
        for &[station, offset, length] in cut.ledges {
            let at = start + tangent * f32::from(station) - tangent.perp() * f32::from(offset);
            let [x, z] = at.round().as_ivec2().to_array();
            if f32::from(station) > delta.length()
                || s.filtered(x, z, 1, 0) * 144. - 64. < 18.
                || s.filtered(x, z, 4, 2) > 0.25
                || s.filtered(x, z, 5, 2) > 0.015
            {
                continue;
            }
            let seed = hash((x as u32).rotate_left(16) ^ z as u32 ^ 0xb269_2814);
            place(x, z, f32::from(length), seed, true);
        }
    }
}

// A separating plane through the nearest point of each road capsule
// protects its entire width. Project the rotated extents of BOTH meshes,
// since a centre or even a buried skirt alone can miss an overhanging lip.
pub(super) fn clear_of_roads(map: &RangeLayout, centre: Vec3, rotation: Quat, half: Vec3) -> bool {
    let c = Vec2::new(centre.x, centre.z);
    let inverse = rotation.inverse();
    let radius = half.length();
    map.roads.iter().all(|road| {
        let verge = road.width as f32 * 0.5 + 4.;
        road.points.windows(2).all(|pair| {
            let a = Vec2::new(pair[0][0] as f32, pair[0][1] as f32);
            let v = Vec2::new(pair[1][0] as f32, pair[1][1] as f32) - a;
            let t = ((c - a).dot(v) / v.length_squared().max(1.)).clamp(0., 1.);
            let d = c - (a + v * t);
            if d.length_squared() > (verge + radius).powi(2) {
                return true;
            }
            let distance = d.length();
            let local = inverse * Vec3::new(d.x, 0., d.y);
            distance > verge && (distance - verge) * distance > half.dot(local.abs())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{STONE, grass, pack, rim, world_quality};
    use super::*;
    use bevy::mesh::{Mesh, VertexAttributeValues};

    fn proving_ground() -> RangeLayout {
        RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap()
    }

    #[test]
    fn both_meshes_have_supported_lips_and_leave_the_passes_clear() {
        let map = proving_ground();
        let top = |x, z| bed_y(&map, x, z).unwrap();
        let floor = |p: Vec3| top(p.x.floor() as i32, p.z.floor() as i32) as f32;
        let library = pack::decode(STONE).unwrap();
        let profiles = [0, 1].map(|kind| rim::Profile::load(&library, kind));
        let mut groups = [0; 4];
        scatter(
            world_quality::built_in(),
            &map,
            |x, z, length, seed, face| {
                assert!(face);
                let r = (length * 0.26).clamp(3., 25.) as i32;
                let slope = Vec2::new(
                    (top(x - r, z) - top(x + r, z)) as f32,
                    (top(x, z - r) - top(x, z + r)) as f32,
                ) / (r as f32 * 2.);
                let mut c = Vec3::new(x as f32 + 0.5, top(x, z) as f32, z as f32 + 0.5);
                let kind = seed as usize & 1;
                let shape = &profiles[kind];
                let Some((q, scale)) = shape.ledge(&mut c, slope, length, seed, kind, floor) else {
                    return false;
                };
                if !shape.exposed(c, q, scale, floor)
                    || !clear_of_roads(&map, c, q, scale * shape.extent)
                {
                    return false;
                }
                let at = |v: Vec3| c + q * (scale * v);
                assert!(shape.contacts.iter().all(|&v| at(v).y < floor(at(v))));
                for lod in 0..2 {
                    let mesh = &library[&format!("outcrop_{kind}_{lod}")].mesh;
                    let Some(VertexAttributeValues::Float32x3(vertices)) =
                        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    else {
                        panic!("missing rock positions")
                    };
                    assert!(vertices.iter().all(|&v| {
                        let p = at(Vec3::from_array(v));
                        !grass::on_layout_road(Some(&map), p.x.floor() as i32, p.z.floor() as i32)
                    }));
                }
                groups[if x < 4750 {
                    0
                } else if x < 6100 {
                    1
                } else if z < 5140 {
                    2
                } else {
                    3
                }] += 1;
                true
            },
        );
        assert!(groups.iter().all(|&n| n >= 3), "{groups:?}");
    }

    #[test]
    fn a_ledge_over_the_verge_is_rejected_even_with_a_legal_anchor() {
        let mut map = proving_ground();
        map.roads.truncate(1);
        map.roads[0].width = 64;
        map.roads[0].points = vec![[100, 500], [500, 500]];
        let c = Vec3::new(300., 200., 550.);
        let half = Vec3::new(44., 9., 7.);
        assert!(!grass::on_layout_road(Some(&map), 300, 550));
        assert!(clear_of_roads(&map, c, Quat::IDENTITY, half));
        assert!(!clear_of_roads(
            &map,
            c,
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            half
        ));
        assert!(!clear_of_roads(
            &map,
            Vec3::new(560., 200., 500.),
            Quat::IDENTITY,
            half
        ));
        map.scattered_forest = false;
        scatter(world_quality::built_in(), &map, |_, _, _, _, _| {
            panic!("legacy terrain")
        });
    }
}
