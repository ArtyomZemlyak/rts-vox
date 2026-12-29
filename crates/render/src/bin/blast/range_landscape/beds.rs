//! The plateau is split into tilted beds. Place connected exposures
//! where the surface actually cuts those beds, leaving gullies open.
use super::{hash, roll, GroundSurvey, Vec2};

#[derive(Clone, Copy)]
struct Bed {
    // Limits, datum (relative dm), rise per metre along x and z, span.
    bounds: [i32; 4],
    base: f32,
    dip: [f32; 2],
    span: f32,
    limit: usize,
}

// Strike changes at the eastern fault. The west side is a single steep
// river cut. The northern rim dips towards the road at its eastern end.
// Keep the hand-dressed quarry and berms independent of these contacts.
const BEDS: [Bed; 7] = [
    Bed {
        bounds: [5110, 160, 9760, 2920],
        base: 332.,
        dip: [0.019, -0.032],
        span: 172.,
        limit: 87,
    },
    Bed {
        bounds: [4060, 160, 8720, 2720],
        base: 194.,
        dip: [0.024, -0.023],
        span: 131.,
        limit: 61,
    },
    Bed {
        bounds: [8700, 410, 9760, 4980],
        base: 444.,
        dip: [0.052, 0.041],
        span: 198.,
        limit: 46,
    },
    Bed {
        bounds: [7470, 2700, 9760, 5340],
        base: 261.,
        dip: [-0.031, 0.019],
        span: 135.,
        limit: 38,
    },
    Bed {
        bounds: [210, 2530, 2050, 7200],
        base: 378.,
        dip: [-0.057, 0.027],
        span: 147.,
        limit: 63,
    },
    Bed {
        bounds: [1130, 7160, 7490, 9740],
        base: 387.,
        dip: [-0.014, -0.034],
        span: 187.,
        limit: 81,
    },
    Bed {
        bounds: [1170, 6910, 8020, 9710],
        base: 249.,
        dip: [-0.016, -0.019],
        span: 119.,
        limit: 62,
    },
];

fn elevation(s: &GroundSurvey, x: i32, z: i32) -> i32 {
    let v = s.cell(x, z, 0).unwrap_or_default();
    i32::from(u16::from_le_bytes([v[2], v[3]]))
}

pub(super) fn fall(s: &GroundSurvey, x: i32, z: i32) -> Vec2 {
    let dx = elevation(s, x - 32, z) - elevation(s, x + 32, z);
    let dz = elevation(s, x, z - 32) - elevation(s, x, z + 32);
    Vec2::new(dx as f32, dz as f32) / 64.
}

pub(super) fn unoccupied(s: &GroundSurvey, p: Vec2, axis: Vec2, size: f32) -> bool {
    // Guard both ends and the runout, including the road's soft shoulder.
    for offset in [
        Vec2::ZERO,
        axis * 0.46,
        axis * -0.46,
        axis.perp() * 0.58,
        axis.perp() * -0.58,
    ] {
        let q = (p + offset * size).as_ivec2();
        if s.channel(q.x, q.y, 1, 0) < 0.72
            || s.channel(q.x, q.y, 4, 2) > 0.25
            || s.channel(q.x, q.y, 5, 2) > 0.015
        {
            return false;
        }
    }
    true
}

// Use the original heightfield, with its fine residuals and integer half-cell
// convention. A filtered survey differs by several cells on steep ground.
pub(super) fn intact(map: &modding::range::RangeLayout, x: i32, z: i32, ground: i32) -> bool {
    map.heightfield.as_ref().and_then(|f| f.height(x, z)) == Some(ground)
}

pub(super) fn scatter(
    s: &GroundSurvey,
    datum: i32,
    mut place: impl FnMut(i32, i32, f32, u32, bool) -> bool,
) {
    if s.size != [10000, 10000] || s.layers() < render::ground_survey::RETURN_LAYERS {
        return;
    }
    for bed in BEDS {
        let [left, near, right, far] = bed.bounds;
        let mut seams = Vec::new();
        // One candidate per 8 m. Find where the resistant layer emerges
        // using the signed height of the actual 1.6 m survey grid.
        for z in (near..far).step_by(80) {
            for x in (left..right).step_by(80) {
                let key = hash(((x as u32) << 16 | z as u32) ^ 0x8109_ef34);
                let u = (x + (key % 80) as i32) / 16 * 16 + 8;
                let v = (z + ((key >> 11) % 80) as i32) / 16 * 16 + 8;
                let p = Vec2::new(u as f32, v as f32);
                let normal = fall(s, u, v);
                let steep = normal.length();
                if !(0.64..3.25).contains(&steep) {
                    continue;
                }
                let strike = bed.base
                    + bed.dip[0] * (u - (left + right) / 2) as f32
                    + bed.dip[1] * (v - (near + far) / 2) as f32;
                let rise = (elevation(s, u, v) - datum) as f32;
                let run = (rise - strike) / steep;
                if run.abs() > 46. || rise < 122. {
                    continue;
                }
                let axis = normal / steep;
                let start = p + axis * run;
                if unoccupied(s, start, axis, bed.span) {
                    seams.push((hash(key ^ 0xd839_297a), key, start, axis));
                }
            }
        }
        seams.sort_unstable_by_key(|s| s.0);
        let mut occupied = Vec::new();
        let mut count = 0;
        for (_, seed, start, axis) in seams {
            if count >= bed.limit {
                break;
            }
            let span = bed.span * (0.65 + 0.51 * roll(seed, 1));
            if occupied.iter().any(|&(p, r): &(Vec2, f32)| {
                p.distance_squared(start) < (0.64 * (r + span)).powi(2)
            }) {
                continue;
            }
            let side = if seed & 8 == 0 { 1. } else { -1. };
            let mut placed = false;
            for k in 0..3 {
                if count >= bed.limit {
                    break;
                }
                let key = hash(seed ^ (k + 811));
                let (size, across, lower) = match k {
                    0 => (span, 0., 0.),
                    1 => (span * (0.56 + 0.31 * roll(key, 3)), side * 0.68, 0.06),
                    _ => (span * (0.33 + 0.28 * roll(key, 4)), -side * 0.43, 0.24),
                };
                let p = start + (axis.perp() * across + axis * lower) * span;
                let q = p.as_ivec2();
                if fall(s, q.x, q.y).dot(axis) < 0.53 || !unoccupied(s, p, axis, size) {
                    continue;
                }
                if place(q.x, q.y, size, key, true) {
                    placed = true;
                    count += 1;
                }
            }
            if !placed {
                continue;
            }
            occupied.push((start, span));

            // Follow local drainage to the foot of this exposure. Stop
            // above the floor of a gully. No debris on a road or shoreline.
            let mut p = start;
            for _ in 0..8 {
                let q = p.as_ivec2();
                let slope = fall(s, q.x, q.y);
                if slope.length() < 0.55 {
                    let size = (span * (0.118 + 0.11 * roll(seed, 11))).clamp(15., 36.);
                    if slope.dot(axis) > 0.13
                        && elevation(s, q.x, q.y) > datum + 94
                        && unoccupied(s, p, axis, size)
                    {
                        place(q.x, q.y, size, hash(seed ^ 449), false);
                    }
                    break;
                }
                if slope.dot(axis) <= 0. {
                    break;
                }
                p += slope.normalize() * 22.;
            }
        }
    }
}

// The northern switchback cuts through thick inclined beds. The same
// 7.6 m contact is used by range_headland.py and gas_draw::cut_datum.
fn split_height(p: Vec2) -> f32 {
    let a = p.x / 183. + p.y / 427.;
    let b = p.y / 95. - p.x / 289.;
    0.043 * p.x - 0.051 * p.y + 5. * (a.sin() + 0.47 * b.cos())
}

// Look along strike for a break. A thin tooth sheds smaller fragments
// than a broad, continuous wall, regardless of the runout distance.
fn wall_span(s: &GroundSurvey, p: Vec2, axis: Vec2) -> f32 {
    let level = |q: Vec2| elevation(s, q.x as i32, q.y as i32);
    let mut width = 16.;
    for sign in [-1., 1.] {
        for step in 1..=3 {
            let q = p + axis.perp() * (16. * sign * step as f32);
            if fall(s, q.x as i32, q.y as i32).dot(axis) < 0.68 || (level(q) - level(p)).abs() > 19
            {
                break;
            }
            width += 16.;
        }
    }
    width
}

// Match the candidate positions used by both the near and far forest.
// A crown can reach over fallen stone, but its trunk needs a clear root.
pub(super) fn clear_stems(map: &modding::range::RangeLayout, x: i32, z: i32, width: f32) -> bool {
    let r = (width * 0.53).ceil() as i32 + 2;
    for j in (z - r) / 28..=(z + r) / 28 {
        for i in (x - r) / 28..=(x + r) / 28 {
            if let Some(tree) = modding::range::TreeSite::in_cell(Some(map), i as u32, j as u32) {
                if (tree.x as i32 - x).pow(2) + (tree.z as i32 - z).pow(2) <= r * r {
                    return false;
                }
            }
        }
    }
    true
}

// Share the exact authored footprint with the later scree pass. Older
// versions of this same map do not have a northern relief patch.
pub(super) fn headland_bounds(map: &modding::range::RangeLayout) -> Option<[[i32; 2]; 2]> {
    map.heightfield
        .iter()
        .flat_map(|f| f.relief.iter().map(|p| p.node_bounds()))
        .find(|&[[x, z], [u, v]]| x <= 6400 && u >= 6400 && z <= 8400 && v >= 8400)
}

pub(super) fn headland(
    s: &GroundSurvey,
    map: &modding::range::RangeLayout,
    mut place: impl FnMut(i32, i32, f32, u32, bool) -> bool,
) {
    if s.size != [10000, 10000] || s.layers() < render::ground_survey::FLOODPLAIN_LAYERS {
        return;
    }
    let Some([[x0, z0], [x1, z1]]) = headland_bounds(map) else {
        return;
    };
    let mut fractures = Vec::new();
    for z in (z0..z1).step_by(32) {
        for x in (x0..x1).step_by(32) {
            let (x, z) = (x / 16 * 16 + 8, z / 16 * 16 + 8);
            let gradient = fall(s, x, z);
            let grade = gradient.length();
            if grade < 0.92 {
                continue;
            }
            let p = Vec2::new(x as f32, z as f32);
            let level = elevation(s, x, z) - map.ground_level;
            let height = level as f32 - split_height(p);
            let contact = (height / 76.).round() * 76.;
            if level < 71 || (height - contact).abs() > 21. {
                continue;
            }
            let axis = gradient / grade;
            let source = p + axis * ((height - contact) / grade);
            let span = wall_span(s, source, axis);
            if span < 32. || !unoccupied(s, source, axis, span) {
                continue;
            }
            let key = hash(((x as u32) << 16 | z as u32) ^ 0x66bd_75e9);
            fractures.push((key, source, axis, span));
        }
    }
    fractures.sort_unstable_by_key(|r| r.0);
    let mut fans = Vec::new();
    let mut sites: Vec<(Vec2, f32)> = Vec::new();
    for (key, source, axis, span) in fractures {
        if fans.len() >= 26 {
            break;
        }
        let top = elevation(s, source.x as i32, source.y as i32);
        let mut p = source;
        let mut direction = axis;
        for _ in 0..10 {
            let q = p.as_ivec2();
            let slope = fall(s, q.x, q.y);
            if slope.length() < 0.62 || slope.dot(direction) <= 0. {
                break;
            }
            direction = (direction * 0.36 + slope.normalize()).normalize();
            p += 16. * direction;
        }
        let q = p.as_ivec2();
        let bottom = elevation(s, q.x, q.y);
        // The sediment pass already routes a finite amount of scree down
        // the surveyed slope. Use its receivers, including hanging shelves.
        if top - bottom < 29
            || bottom < map.ground_level + 17
            || s.channel(q.x, q.y, 4, 1) < 0.23
            || fall(s, q.x, q.y).length() > 0.73
            || fans
                .iter()
                .any(|&old: &Vec2| old.distance_squared(p) < 77. * 77.)
        {
            continue;
        }
        let span = span * (0.87 + roll(key, 16) * 0.35);
        let size = (span * (0.25 + 0.18 * roll(key, 18))).clamp(15., 39.);
        let run = ((top - bottom) as f32 * 0.39 + 22.).min(78.);
        let previous = sites.len();
        for i in 0..24 {
            let seed = hash(key ^ (i + 317));
            let (reach, width) = super::rockfall_size(i, seed, size);
            let across = (roll(seed, 41) - 0.5) * (span * 0.43 + reach * run);
            let point = p + direction * (reach * run - 6.) + direction.perp() * across;
            let a = point.as_ivec2();
            let y = elevation(s, a.x, a.y);
            if y > bottom + 7
                || y < map.ground_level + 12
                || s.channel(a.x, a.y, 4, 1) < 0.13
                || !unoccupied(s, point, direction, width)
                || !clear_stems(map, a.x, a.y, width)
                || sites.iter().any(|&(other, r)| {
                    other.distance_squared(a.as_vec2()) < (0.27 * (r + width)).powi(2)
                })
            {
                continue;
            }
            // Reserve on the immutable survey. Loading after a blast must
            // not reroll other fans when one live support is gone.
            sites.push((a.as_vec2(), width));
            place(a.x, a.y, width, seed, false);
        }
        if sites.len() > previous {
            fans.push(p);
            if clear_stems(map, source.x as i32, source.y as i32, span) {
                place(source.x as i32, source.y as i32, span, key, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{pack, rim, world_quality, Vec3, STONE};
    use super::*;
    #[test]
    fn headland_blocks_follow_scree_and_remain_stable_after_a_lost_support() {
        let s = world_quality::built_in();
        let mut map = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap();
        let scatter = |map: &modding::range::RangeLayout, present: bool| {
            let mut list = Vec::new();
            headland(s, map, |x, z, width, seed, face| {
                list.push((x, z, width, seed, face));
                present
            });
            list
        };
        let sites = scatter(&map, true);
        assert_eq!(sites, scatter(&map, false));
        let top = |x, z| map.heightfield.as_ref().unwrap().height(x, z).unwrap();
        let mut seeds = std::collections::BTreeSet::new();
        let mut faces = 0;
        let mut blocks = 0;
        let mut chips = 0;
        for &(x, z, size, _, face) in &sites {
            assert!(seeds.insert((x, z)), "coincident anchors at {x},{z}");
            assert!(clear_stems(&map, x, z, size));
            assert_eq!(Some(top(x, z)), super::super::cutbanks::bed_y(&map, x, z));
            assert!(s.channel(x, z, 1, 0) >= 0.72);
            if face {
                faces += 1;
            } else {
                assert!(s.channel(x, z, 4, 1) >= 0.13);
                if size >= 12. { blocks += 1 } else { chips += 1 }
            }
        }
        assert!((12..=26).contains(&faces));
        assert!(blocks > 30 && chips > 90 && sites.len() <= 26 * 25);
        map.heightfield.as_mut().unwrap().relief.clear();
        assert!(scatter(&map, true).is_empty());
    }

    #[test]
    fn resistant_beds_break_all_four_sides_without_lining_the_range_roads() {
        let s = world_quality::built_in();
        let meshes = pack::decode(STONE).unwrap();
        let profiles = [
            rim::Profile::load(&meshes, 0),
            rim::Profile::load(&meshes, 1),
        ];
        let map = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap();
        let top = |x: i32, z: i32| map.heightfield.as_ref().unwrap().height(x, z).unwrap();
        let floor = |p: Vec3| top(p.x.floor() as i32, p.z.floor() as i32) as f32;
        let mut quarters = [0; 4];
        let mut blocks = 0;
        scatter(s, 272, |x, z, length, seed, face| {
            let y = top(x, z);
            assert!(s.channel(x, z, 1, 0) >= 0.72);
            assert!(s.channel(x, z, 4, 2) <= 0.25 && s.channel(x, z, 5, 2) <= 0.015);
            assert!(intact(&map, x, z, y));
            assert!(!intact(&map, x, z, y - 1));
            if !face {
                blocks += 1;
                return true;
            }
            let mut c = Vec3::new(x as f32 + 0.5, y as f32, z as f32 + 0.5);
            let r = (length * 0.26).clamp(3., 25.) as i32;
            let slope = Vec2::new(
                (top(x - r, z) - top(x + r, z)) as f32,
                (top(x, z - r) - top(x, z + r)) as f32,
            ) / (r as f32 * 2.);
            let kind = seed as usize & 1;
            let profile = &profiles[kind];
            let Some((q, scale)) = profile.ledge(&mut c, slope, length, seed, kind, floor) else {
                return false;
            };
            let tr = |pt: Vec3| c + q * (scale * pt);
            if scale.x < 31.
                || !profile.lips.iter().any(|&pt| {
                    let p = tr(pt);
                    p.y - floor(p) >= 0.035 * scale.y
                })
            {
                return false;
            }
            assert!(profile.contacts.iter().all(|&pt| {
                let p = tr(pt);
                p.y < floor(p)
            }));
            quarters[usize::from(x > 5000) + 2 * usize::from(z > 5000)] += 1;
            true
        });
        assert!(quarters.iter().all(|&n| n >= 12), "{quarters:?}");
        let total: usize = quarters.into_iter().sum();
        assert!((260..=438).contains(&total), "{total}");
        assert!((55..=total).contains(&blocks), "{blocks}");
    }
}
