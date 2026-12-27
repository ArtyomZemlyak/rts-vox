//! Weathered cap rock on the outside of the playable valley. The heightfield
//! carries the long slope. A few coherent clusters of scanned bedrock break its
//! cross section without changing movement, editing, ore or water boundaries.
use super::super::range_fringes::patch;
use super::*;

#[derive(Component)]
pub(super) struct ShelfInstance;

// Each of the two LOD1 meshes and two materials is already resident. Reserve
// enough room for the instance records and all four shadow views.
pub(super) const MAX_SHELVES: usize = 424;

fn grade(field: &GroundSurvey, p: Vec2, r: f32) -> Option<Vec2> {
    let h = |q: Vec2| field.exterior_surface(q.x, q.y).map(|s| s.0);
    let dx = Vec2::X * r;
    let dz = Vec2::Y * r;
    Some(Vec2::new(h(p - dx)? - h(p + dx)?, h(p - dz)? - h(p + dz)?) / (2. * r))
}

fn clearance([w, d]: [u32; 2], p: Vec2) -> f32 {
    (-p.x).max(-p.y).max(p.x - w as f32).max(p.y - d as f32)
}

pub(super) fn scatter(
    field: &GroundSurvey,
    profiles: &[rim::Profile; 2],
    mut place: impl FnMut(talus::Piece),
) {
    if field.exterior.is_none() || field.layers() < render::ground_survey::HORIZON_LAYERS {
        return;
    }
    let [w, d] = field.size.map(|v| v as i32);
    let band = 2740.min(w.min(d) / 2);
    let mut seeds = Vec::new();
    // Reject the interior before sampling the virtual triangles. A patch
    // spans multiple candidate cells, leaving open flanks between outcrops.
    const STEP: usize = 116;
    for z in (-band..d + band).step_by(STEP) {
        for x in (-band..w + band).step_by(STEP) {
            let key = hash((x as u32).wrapping_mul(65536) ^ (z as u32) ^ 0x7dcb_d359);
            let u = x + (STEP as f32 * roll(key, 1)) as i32;
            let v = z + (STEP as f32 * roll(key, 2)) as i32;
            let p = Vec2::new(u as f32 + 0.5, v as f32 + 0.5);
            let s = clearance(field.size, p);
            if s < 104. || s > band as f32 {
                continue;
            }
            let supply = 0.74 * patch(u, v, 468, [29, 65]) + 0.26 * patch(u, v, 219, [-13, 37]);
            if supply < 0.34 || roll(key, 17) > supply * 1.15 {
                continue;
            }
            let Some((_, slope)) = field.exterior_surface(p.x, p.y) else {
                continue;
            };
            let steep = Vec2::from_array(slope).length();
            if !(0.58..4.2).contains(&steep) {
                continue;
            }
            // Prefer a broad break in slope to an isolated steep triangle.
            let Some(down) = grade(field, p, 36.) else {
                continue;
            };
            if down.length() >= 0.55 {
                seeds.push((hash(key ^ 0x31c3_d752), key, p, down.normalize()));
            }
        }
    }
    // A deterministic draw across the entire border keeps the budget
    // independent of sweep direction and camera motion.
    seeds.sort_unstable_by_key(|s| s.0);
    let mut count = 0;
    for (_, seed, point, down) in seeds {
        let span = 96. + 126. * roll(seed, 3);
        let sign: f32 = if seed & 4 == 0 { 1. } else { -1. };
        let tone = ((seed >> 5) & 1) as usize;
        for i in 0..=2u32 {
            if count == MAX_SHELVES {
                return;
            }
            let key = hash(seed ^ i.wrapping_mul(0x89e2_1bf3));
            let (along, fall, size) = match i {
                0 => (0., 0., 1.),
                1 => (
                    sign * (0.38 + roll(key, 18) * 0.37),
                    0.1,
                    0.48 + 0.37 * roll(key, 19),
                ),
                _ => (
                    -sign * 0.22,
                    0.24 + 0.26 * roll(key, 20),
                    0.37 + 0.2 * roll(key, 21),
                ),
            };
            let p = point + span * (along * down.perp() + fall * down);
            let length = span * size;
            let run = clearance(field.size, p);
            if run <= 1.2 * length + 4. || run > band as f32 {
                continue;
            }
            let Some(slope) = grade(field, p, (length * 0.22).max(14.)) else {
                continue;
            };
            if slope.dot(down) < 0.48 {
                continue;
            }
            let Some((y, _)) = field.exterior_surface(p.x, p.y) else {
                continue;
            };
            let kind = (key & 1) as usize;
            let mut centre = Vec3::new(p.x, y, p.y);
            // Test the recessed edge of both meshes against the very same
            // triangle interpolation that draws the exterior, including seams.
            let Some((rotation, scale)) =
                profiles[kind].ledge(&mut centre, slope, length, key, kind, |q| {
                    field
                        .exterior_surface(q.x, q.z)
                        .map_or(f32::NEG_INFINITY, |s| s.0)
                })
            else {
                continue;
            };
            if scale.x < 38. {
                continue;
            }
            let pose = Transform {
                translation: centre,
                rotation,
                scale,
            };
            if !profiles[kind].lips.iter().any(|&v| {
                let v = pose.transform_point(v);
                field
                    .exterior_surface(v.x, v.z)
                    .is_some_and(|(floor, _)| v.y > floor + 0.04 * scale.y)
            }) {
                continue;
            }
            place(talus::Piece { pose, kind, tone });
            count += 1;
        }
    }
}

pub(super) fn spawn(
    field: &GroundSurvey,
    lib: &Library,
    commands: &mut Commands,
    out: &mut Vec<Entity>,
) {
    scatter(field, &lib.profiles, |piece| {
        out.push(instancing::spawn_stone_instance(
            commands,
            &lib.shapes[piece.kind][1],
            lib.materials[piece.tone].clone(),
            piece.pose,
            Visibility::Inherited,
            true,
            ShelfInstance,
        ));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn shelves_are_grounded_along_the_scanned_contour_and_clear_of_the_playable_area() {
        let map = world_quality::built_in();
        let data = pack::decode(STONE).unwrap();
        let profiles = std::array::from_fn(|k| rim::Profile::load(&data, k));
        let mut pieces = Vec::new();
        scatter(&map, &profiles, |piece| pieces.push(piece));
        let mut sides = [0; 4];
        let mut kinds = [0; 2];
        eprintln!("Exterior rock shelves {}", pieces.len());
        assert!((64..=MAX_SHELVES).contains(&pieces.len()));
        let mut next = pieces.iter();
        scatter(&map, &profiles, |piece| {
            assert_eq!(next.next(), Some(&piece));
            kinds[piece.kind] += 1;
            let tf = piece.pose;
            assert!(tf.rotation.is_normalized() && piece.tone < 2);
            let p = tf.translation;
            let side = if p.x < 0. {
                0
            } else if p.x > map.size[0] as f32 {
                1
            } else if p.z < 0. {
                2
            } else {
                3
            };
            sides[side] += 1;
            for local in profiles[piece.kind].contacts {
                let v = tf.transform_point(local);
                let floor = map.exterior_surface(v.x, v.z).expect("exterior shoulder").0;
                assert!(v.y + 0.63 < floor);
            }
            // LOD1 is the only mesh emitted outside the operational map.
            let mesh = &data[&format!("outcrop_{}_1", piece.kind)].mesh;
            let Some(VertexAttributeValues::Float32x3(vertices)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("no rock vertices")
            };
            let mut exposed = 0.;
            for &local in vertices {
                let v = tf.transform_point(Vec3::from_array(local));
                assert!(clearance(map.size, Vec2::new(v.x, v.z)) > 0.);
                let floor = map.exterior_surface(v.x, v.z).unwrap().0;
                exposed = f32::max(exposed, v.y - floor);
            }
            assert!(exposed > 0., "fully buried rock contributes no geometry");
        });
        assert!(next.next().is_none());
        assert!(sides.iter().all(|&n| n > 0));
        assert!(kinds.iter().all(|&n| n > 0));
    }
}
