//! Weathered cap rock on the outside of the playable valley. The heightfield
//! carries the long slope. A few coherent clusters of scanned bedrock break its
//! cross section without changing movement, editing, ore or water boundaries.
use super::super::range_fringes::patch;
use super::*;

#[derive(Component)]
pub(super) struct ShelfInstance;

// The two LOD1 meshes and their biome tints are already resident. Reserve
// enough room for the instance records and all four shadow views.
pub(super) const MAX_SHELVES: usize = 424;
const MAX_HEADWALLS: usize = 96;
const APRON: i32 = 2740;

fn grade(field: &GroundSurvey, p: Vec2, r: f32) -> Option<Vec2> {
    let h = |q: Vec2| field.exterior_surface(q.x, q.y).map(|s| s.0);
    let dx = Vec2::X * r;
    let dz = Vec2::Y * r;
    Some(Vec2::new(h(p - dx)? - h(p + dx)?, h(p - dz)? - h(p + dz)?) / (2. * r))
}

fn clearance([w, d]: [u32; 2], p: Vec2) -> f32 {
    (-p.x).max(-p.y).max(p.x - w as f32).max(p.y - d as f32)
}

// Both ranges have open backs. Fit the entire recessed contour, then
// require a visible lip on the low-detail mesh which actually gets drawn.
fn seat(
    field: &GroundSurvey,
    profiles: &[rim::Profile; 2],
    p: Vec2,
    slope: Vec2,
    length: f32,
    key: u32,
    kind: usize,
) -> Option<Transform> {
    let y = field.exterior_surface(p.x, p.y)?.0;
    let mut translation = Vec3::new(p.x, y, p.y);
    let (rotation, scale) =
        profiles[kind].ledge(&mut translation, slope, length, key, kind, |q| {
            field
                .exterior_surface(q.x, q.z)
                .map_or(f32::NEG_INFINITY, |s| s.0)
        })?;
    let pose = Transform {
        translation,
        rotation,
        scale,
    };
    (scale.x >= 38.
        && profiles[kind].lips.iter().any(|&v| {
            let v = pose.transform_point(v);
            field
                .exterior_surface(v.x, v.z)
                .is_some_and(|(floor, _)| v.y > floor + 0.04 * scale.y)
        }))
    .then_some(pose)
}

struct Wall {
    rank: f32,
    seed: u32,
    point: Vec2,
    y: f32,
    down: Vec2,
}

// Leave the high (possibly snowy) crest and the toe alone. Look for
// long, steep flanks that face the valley, even in an oblique side view.
// Work in dm and use the relief range of this survey, not named landmarks.
fn walls(field: &GroundSurvey) -> Vec<Wall> {
    let Some([low, high]) = field.exterior else {
        return Vec::new();
    };
    let [w, d] = field.size.map(|v| v as i32);
    let reach = w.min(d).min(10_500);
    if reach < APRON + 900 || high - low < 420 {
        return Vec::new();
    }
    let centre = Vec2::new(w as f32, d as f32) * 0.5;
    let mut seeds = Vec::new();
    const STEP: usize = 390;
    for z in (-reach..d + reach).step_by(STEP) {
        for x in (-reach..w + reach).step_by(STEP) {
            let seed = hash((x as u32).wrapping_mul(65536) ^ z as u32 ^ 0xad51_8b43);
            let p = Vec2::new(x as f32, z as f32)
                + STEP as f32 * Vec2::new(roll(seed, 1), roll(seed, 2));
            let run = clearance(field.size, p);
            if run <= APRON as f32 + 480. || run > reach as f32 {
                continue;
            }
            let Some((y, local)) = field.exterior_surface(p.x, p.y) else {
                continue;
            };
            let relief = (y - f32::from(low)) / f32::from(high - low);
            if !(0.12..0.47).contains(&relief) || Vec2::from_array(local).length_squared() < 0.56 {
                continue;
            }
            let Some(slope) = grade(field, p, 122.) else {
                continue;
            };
            let steep = slope.length();
            if !(0.78..3.2).contains(&steep) {
                continue;
            }
            let down = slope / steep;
            let facing = down.dot((centre - p).normalize());
            if facing < 0.36 {
                continue;
            }
            // Prefer spurs over recessed gullies. A broad patch of resistant
            // stone can carry several walls separated by stretches of scree.
            let wing = down.perp() * 210.;
            let Some((a, _)) = field.exterior_surface(p.x + wing.x, p.y + wing.y) else {
                continue;
            };
            let Some((b, _)) = field.exterior_surface(p.x - wing.x, p.y - wing.y) else {
                continue;
            };
            let spur = ((y - (a + b) * 0.5) / (210. * steep)).clamp(-0.6, 0.5);
            let hard = patch(p.x as i32, p.y as i32, 1650, [-21, 36]);
            let rank = 0.42 * facing + 0.38 * spur + 0.52 * hard + 0.28 * roll(seed, 3);
            seeds.push(Wall {
                rank,
                seed,
                point: p,
                y,
                down,
            });
        }
    }
    seeds.sort_unstable_by(|a, b| b.rank.total_cmp(&a.rank).then(a.seed.cmp(&b.seed)));
    seeds
}

fn headwalls(
    field: &GroundSurvey,
    profiles: &[rim::Profile; 2],
    place: &mut impl FnMut(talus::Piece),
) -> usize {
    let mut occupied: Vec<(Vec2, f32)> = Vec::new();
    let mut count = 0;
    // Bound the contour tests even for noisy relief with no solid backing.
    for wall in walls(field).into_iter().take(144) {
        let Wall {
            seed,
            point,
            y,
            down,
            ..
        } = wall;
        let span = 490. + 350. * roll(seed, 4);
        if occupied
            .iter()
            .any(|&(q, length)| point.distance_squared(q) < (0.91 * (length + span)).powi(2))
        {
            continue;
        }
        let strike = down.perp() * if seed & 1 == 0 { 1. } else { -1. };
        let dip = 0.04 + 0.16 * roll(seed, 5);
        // A vertical rib, a lateral split and a lower, thinner bed. Follow
        // one dipping contact across the wall instead of a straight row of
        // identical stamps. Never bridge a ravine to reach the next block.
        let mut width = span;
        for i in 0..4u32 {
            if count == MAX_HEADWALLS {
                return count;
            }
            let key = hash(seed ^ i.wrapping_mul(0x7c91_178d));
            let (along, drop, size, kind) = match i {
                0 => (0., 0., 1., 0),
                1 => (0.64, 0., 0.60 + 0.29 * roll(key, 6), (key & 1) as usize),
                2 => (-0.56, 0.14, 0.48 + 0.32 * roll(key, 7), 1),
                _ => (0.19, 0.41, 0.57 + 0.34 * roll(key, 8), 1),
            };
            let length = width * size;
            let mut p = point + strike * (width * along);
            if i != 0 {
                let Some((height, _)) = field.exterior_surface(p.x, p.y) else {
                    continue;
                };
                let Some(near) = grade(field, p, 88.) else {
                    continue;
                };
                let fall = near.dot(down);
                let offset = height - y + width * (drop + dip * along);
                if fall < 0.54 || offset.abs() > width * (drop + 0.32) * fall {
                    continue;
                }
                p += down * (offset / fall);
            }
            let pose = grade(field, p, length * 0.21)
                .filter(|slope| {
                    slope.dot(down) >= 0.61
                        && clearance(field.size, p) > APRON as f32 + length * 0.5
                })
                .and_then(|slope| seat(field, profiles, p, slope, length, key, kind));
            let Some(pose) = pose.filter(|tf| tf.scale.x >= 155.) else {
                if i == 0 {
                    break;
                }
                continue;
            };
            if i == 0 {
                occupied.push((point, span));
                width = pose.scale.x;
            }
            // Cooler exposed stone on the rib, weathered bands below.
            // Sun, occlusion and aerial perspective remain view-dependent.
            let tone = if i == 3 {
                4
            } else {
                2 + ((seed >> 5) & 1) as usize
            };
            place(talus::Piece { pose, kind, tone });
            count += 1;
        }
    }
    count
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
    let band = APRON.min(w.min(d) / 2);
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
    let mut count = headwalls(field, profiles, &mut place);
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
            let kind = (key & 1) as usize;
            let Some(pose) = seat(field, profiles, p, slope, length, key, kind) else {
                continue;
            };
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
        let mut distant = [0usize; 4];
        let mut large_ribs = 0;
        let mut lower_beds = 0;
        let mut kinds = [0; 2];
        eprintln!("Exterior rock shelves {}", pieces.len());
        assert!((64..=MAX_SHELVES).contains(&pieces.len()));
        let mut next = pieces.iter();
        scatter(&map, &profiles, |piece| {
            assert_eq!(next.next(), Some(&piece));
            kinds[piece.kind] += 1;
            let tf = piece.pose;
            assert!(tf.rotation.is_normalized());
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
            let distance = clearance(map.size, Vec2::new(p.x, p.z));
            if distance > APRON as f32 + 20. {
                assert!((2..=4).contains(&piece.tone));
                assert!((155.0..=840.0).contains(&tf.scale.x));
                distant[side] += 1;
                if piece.kind == 0 && tf.scale.x > 320. && exposed > 35. {
                    large_ribs += 1;
                }
                if piece.tone == 4 {
                    assert_eq!(piece.kind, 1);
                    lower_beds += 1;
                }
            } else {
                assert!(piece.tone < 2);
            }
        });
        assert!(next.next().is_none());
        assert!(sides.iter().all(|&n| n > 0));
        assert!(kinds.iter().all(|&n| n > 0));
        let far = distant.iter().sum::<usize>();
        eprintln!("Headwalls {distant:?}, large ribs {large_ribs}, lower beds {lower_beds}");
        assert!((12..=MAX_HEADWALLS).contains(&far));
        assert!(pieces.len() - far >= 64, "the valley lost its near shelves");
        assert!(distant.iter().filter(|&&n| n > 0).count() >= 2);
        assert!(large_ribs >= 3 && lower_beds >= 2);
    }
}
