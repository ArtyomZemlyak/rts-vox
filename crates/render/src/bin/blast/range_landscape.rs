//! Surface dressing for the two escarpments on the proving ground.
//! The collision surface and gameplay remain the deformable heightfield.
//! A scar that takes out an anchor also takes its visual relief with it.
use super::*;
use render::ground_survey::GroundSurvey;
use render::world_props::pack;

#[path = "range_landscape/foreland.rs"]
mod foreland;
#[path = "range_landscape/gravel.rs"]
mod gravel;
#[path = "range_landscape/instancing.rs"]
mod instancing;
#[path = "range_landscape/rim.rs"]
mod rim;
#[path = "range_landscape/talus.rs"]
mod talus;

const STONE: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-rocks.bin");
const DIFFUSE: &[u8] =
    include_bytes!("../../../../../data/asset-studio/world/range-rocks-diff.rgba");
const NORMAL: &[u8] =
    include_bytes!("../../../../../data/asset-studio/world/range-rocks-nor_gl.rgba");
const ORM: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-rocks-arm.rgba");

struct Stone {
    entity: Entity,
    anchor: [i32; 3],
    kind: usize,
    near_radius_sq: f32,
    fine: bool,
}

struct Library {
    profiles: [rim::Profile; 2],
    shapes: [[instancing::PrototypeMesh; 2]; 4],
    debris: talus::Palette,
    materials: [Handle<StandardMaterial>; 6],
}

impl Library {
    fn load(
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        images: &mut Assets<Image>,
    ) -> Self {
        let mut entries = pack::decode(STONE).expect("baked range outcrops");
        let profiles = std::array::from_fn(|kind| rim::Profile::load(&entries, kind));
        let talus_chip = instancing::PrototypeMesh::register(
            meshes,
            entries.remove("talus").expect("low detail scree").mesh,
        );
        let shapes: [[instancing::PrototypeMesh; 2]; 4] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let name = format!("outcrop_{i}_{j}");
                instancing::PrototypeMesh::register(
                    meshes,
                    entries.remove(&name).expect("rock mesh").mesh,
                )
            })
        });
        let mut add = |rgba: &[u8], srgb| {
            images.add(render::tex::tile_image(
                render::look::Tile {
                    size: 1024,
                    mips: 11,
                    rgba: rgba.to_vec(),
                },
                srgb,
            ))
        };
        let albedo = add(DIFFUSE, true);
        let normal = add(NORMAL, false);
        let orm = add(ORM, false);
        let colors = [
            [0.91, 0.68, 0.54],
            [0.82, 0.59, 0.48],
            [0.88, 0.77, 0.65],
            [0.81, 0.71, 0.62],
            // Iron-depleted split faces, and dark rubble with a damp patina.
            [0.76, 0.69, 0.61],
            [0.57, 0.52, 0.43],
        ]
        .map(|[r, g, b]| Color::srgb(r, g, b));
        let mut stone = |base_color| {
            materials.add(StandardMaterial {
                base_color,
                base_color_texture: Some(albedo.clone()),
                normal_map_texture: Some(normal.clone()),
                metallic_roughness_texture: Some(orm.clone()),
                occlusion_texture: Some(orm.clone()),
                perceptual_roughness: 1.0,
                reflectance: 0.32,
                ..default()
            })
        };
        let materials = colors.map(&mut stone);
        let chips = [talus_chip, shapes[2][1].clone(), shapes[3][1].clone()];
        let debris = talus::Palette::new(chips, materials.clone());
        Self {
            profiles,
            shapes,
            materials,
            debris,
        }
    }
}

type EditStamp = (
    usize,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
);

fn edit_stamp(edits: &[voxel::Edit]) -> EditStamp {
    let key = |e: &voxel::Edit| (e.x, e.y, e.z, e.mat);
    (
        edits.len(),
        edits.first().map(key),
        edits.get(edits.len() / 2).map(key),
        edits.last().map(key),
    )
}

#[derive(Default)]
pub(super) struct Landscape {
    generation: Option<u64>,
    library: Option<Library>,
    rocks: Vec<Stone>,
    apron: talus::Debris,
    gravel: gravel::Gravel,
    removed: usize,
    tick: u32,
    last_edits: EditStamp,
    last_terrain_revision: u64,
    last_window: TerrainWindow,
}

pub(super) fn hash(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

pub(super) fn roll(seed: u32, salt: u32) -> f32 {
    (hash(seed ^ salt) >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[derive(Clone, Copy)]
struct Placement {
    anchor: [i32; 3],
    pose: Transform,
    kind: usize,
    tone: usize,
}

fn natural(sim: &BlastRange, [x, y, z]: [i32; 3]) -> bool {
    matches!(
        sim_core::blast::material(&sim.world, [x, y - 1, z]),
        1 | 6 | 7 | 8 | 10
    ) && matches!(
        sim_core::blast::material(&sim.world, [x, y, z]),
        0 | 4 | 5 | modding::water::MATERIAL
    )
}

pub(super) fn ground(sim: &BlastRange, x: i32, z: i32) -> i32 {
    sim.world.soil_height(x as u32, z as u32).unwrap_or(0) as i32
}

pub(super) fn downhill(sim: &BlastRange, x: i32, z: i32, r: i32) -> Vec2 {
    Vec2::new(
        (ground(sim, x - r, z) - ground(sim, x + r, z)) as f32,
        (ground(sim, x, z - r) - ground(sim, x, z + r)) as f32,
    ) / (2 * r) as f32
}

// Sample a transect from the road towards the old quarry. A shelf is
// the actual break in slope, not a row of props at a fixed elevation.
#[derive(Clone, Copy, Debug)]
struct Break {
    toe: i32,
    face: i32,
    rise: f32,
}

fn slope_break(mut elevation: impl FnMut(i32) -> i32) -> Option<Break> {
    let line: [i32; 42] = std::array::from_fn(|i| elevation(103 + 5 * i as i32));
    let rise = |i: usize| line[i + 2] - line[i - 2];
    let edge = (4..38).max_by_key(|&i| rise(i))?;
    if rise(edge) < 10 {
        return None;
    }
    let foot = (3..edge).rev().find(|&i| rise(i) < 7).unwrap_or(3);
    Some(Break {
        toe: 103 + 5 * foot as i32,
        face: 103 + 5 * edge as i32,
        rise: rise(edge) as f32 / 20.,
    })
}

// Closed boulders are normalized to a unit box before packing. Test a
// footprint inside both scans, in the tilted local frame. Deep ledges
// which would expose a slab's underside are unsuitable for loose rubble.
fn seat_boulder(pose: &mut Transform, mut elevation: impl FnMut(i32, i32) -> i32) -> bool {
    if pose.scale.x < 4. {
        return true;
    }
    let h = pose.scale.y;
    let mut sink = 0.0f32;
    for (u, v) in [
        (-0.30, 0.),
        (0.30, 0.),
        (0., -0.31),
        (0., 0.31),
        (-0.21, -0.19),
        (-0.21, 0.19),
        (0.21, -0.19),
        (0.21, 0.19),
    ] {
        let base = pose.transform_point(Vec3::new(u, -0.13, v));
        let floor = elevation(base.x.floor() as i32, base.z.floor() as i32);
        sink = sink.max(base.y - floor as f32 + 0.45);
    }
    if sink > 0.28 * h + 0.4 {
        return false;
    }
    pose.translation.y -= sink;
    true
}

fn rockfall_size(i: u32, key: u32, size: f32) -> (f32, f32) {
    let fraction = roll(key, 24);
    let scale = roll(key, 30);
    let (progress, proportion) = match i {
        0 => (0.50 + 0.42 * fraction, 1.0),
        1..=4 => (0.24 + 0.72 * fraction, 0.38 + 0.44 * scale),
        5..=15 => (fraction, 0.19 + 0.41 * scale * scale),
        _ => (fraction * fraction, 0.09 + 0.27 * scale * scale),
    };
    (progress, (size * proportion).max(1.7))
}

fn road_cut(sim: &BlastRange, fields: &GroundSurvey, mut emit: impl FnMut(Placement)) {
    let along = Vec2::splat(std::f32::consts::FRAC_1_SQRT_2);
    let toward = along.perp();
    let centre = Vec2::splat(3760.);
    let place = |s: f32, t: f32| (centre + along * s + toward * t).round().as_ivec2();
    let point = |s, t| {
        let a = place(s, t);
        ground(sim, a.x, a.y)
    };
    for station in (-448i32..382).step_by(18) {
        let seed = hash((station + 1584) as u32 * 24583);
        let r = |k| roll(seed, k);
        let s = station as f32 + 12. * r(1);
        let Some(profile) = slope_break(|t| point(s, t as f32)) else {
            continue;
        };
        let fractured = (profile.rise - 0.45).clamp(0.15, 1.);
        if r(20) > 0.40 + 0.53 * fractured {
            continue;
        }
        // Use the entire runout between the face and the flattening toe.
        // On a broad scree apron those lines can be several metres apart.
        // The first few plates outlast the smaller chips on the slope.
        let size = 9. + (6. + 10. * fractured) * r(21);
        let total = 31 + seed % 29;
        let width = (profile.face - profile.toe) as f32;
        for i in 0..total {
            let key = hash(seed ^ (i + 301));
            let (runout, length) = rockfall_size(i, key, size);
            let across = s + (roll(key, 25) - 0.5) * (13. + runout * (24. + 18. * r(28)));
            let dist = profile.face as f32 - 4. - runout * (width + 9. + 14. * r(23))
                + (roll(key, 22) - 0.5) * 11.;
            if dist < 99. + 0.55 * length {
                continue;
            }
            let [x, z] = place(across, dist).to_array();
            let y = ground(sim, x, z);
            let anchor = [x, y, z];
            if fields.filtered(x, z, 1, 0) * 144. - 64. < length * 0.72 + 11.
                || !natural(sim, anchor)
            {
                continue;
            }
            let slope = downhill(sim, x, z, (length * 0.31).max(4.) as i32);
            if slope.length_squared() > 0.87 {
                continue;
            }
            let normal = Vec3::new(slope.x, 1., slope.y).normalize();
            let rotation = Quat::from_rotation_arc(Vec3::Y, normal)
                * Quat::from_euler(
                    EulerRot::YXZ,
                    roll(key, 31) * std::f32::consts::TAU,
                    roll(key, 32) * 0.37 - 0.14,
                    roll(key, 33) * 0.45 - 0.18,
                );
            let h = length * (0.36 + 0.32 * roll(key, 34));
            let mut pose = Transform {
                translation: Vec3::new(x as f32 + 0.5, y as f32 - h * 0.18, z as f32 + 0.5),
                rotation,
                scale: Vec3::new(length, h, length * (0.53 + 0.4 * roll(key, 35))),
            };
            if !seat_boulder(&mut pose, |u, v| ground(sim, u, v)) {
                continue;
            }
            emit(Placement {
                anchor,
                pose,
                kind: 2 + (key as usize & 1),
                tone: if roll(key, 44) < 0.77 { (key as usize >> 1) & 1 } else { 2 + (key as usize & 1) },
            });
        }
    }
}

fn place(
    sim: &BlastRange,
    fields: &GroundSurvey,
    profiles: &[rim::Profile; 2],
    mut emit: impl FnMut(Placement),
) {
    road_cut(sim, fields, &mut emit);
    // The small elliptical rock mounds around the eastern pool have
    // real collision and extend below the water line. Fit a closed scan
    // to the volume of each one, keyed to its own destructible crest.
    if let Some(layout) = &sim.layout {
        for &idx in &layout.rock_mounds {
            let Some(mound) = layout.mounds.get(idx as usize) else {
                continue;
            };
            let [x, _, z] = std::array::from_fn(|i| (mound.min[i] + mound.max[i]) / 2);
            let top = mound.max[1];
            let anchor = [x, top, z];
            if ground(sim, x, z) != top || !natural(sim, anchor) {
                continue;
            }
            let seed = hash((x as u32) ^ (z as u32).rotate_left(16));
            let size = Vec3::from_array(std::array::from_fn(|i| {
                (mound.max[i] - mound.min[i]) as f32
            }));
            let yaw = (roll(seed, 1) - 0.5) * 1.33
                + if seed & 1 == 1 {
                    std::f32::consts::PI
                } else {
                    0.
                };
            // Keep the widest ring of each scan in contact with the
            // ground on both sides, including the low water-facing edge.
            let sign = if seed & 2 == 0 { 1. } else { -1. };
            let roll_x = sign * (0.12 + roll(seed, 2) * 0.23);
            let roll_z = (roll(seed, 3) - 0.5) * 0.47;
            let scale = size * Vec3::new(0.97, 1.08, 0.88);
            let centre = Vec3::new(x as f32 + 0.5, top as f32 - 0.52 * size.y, z as f32 + 0.5);
            emit(Placement {
                anchor,
                pose: Transform {
                    translation: centre,
                    rotation: Quat::from_euler(EulerRot::YXZ, yaw, roll_x, roll_z),
                    scale,
                },
                kind: 2 + ((seed >> 5) & 1) as usize,
                tone: [3, 4, 5, 5][(seed >> 11) as usize % 4],
            });
        }
    }
    let mut stone = |x: i32, z: i32, length: f32, seed: u32, face: bool| {
        let y = ground(sim, x, z);
        let anchor = [x, y, z];
        if y < 1 || !natural(sim, anchor) {
            return;
        }
        let r = |i| roll(seed, i);
        let slope = downhill(sim, x, z, (length * 0.26).clamp(3., 25.) as i32);
        let steep = slope.length();
        let kind = (if face { 0 } else { 2 }) + (seed as usize & 1);
        let mut centre = Vec3::new(x as f32 + 0.5, y as f32, z as f32 + 0.5);
        let (rotation, scale) = if face {
            // The scans face local +Z, the lip towards -Z. Fit the
            // vertical fall to the backing slope and overlap the edges.
            if steep < 0.48 {
                return;
            }
            // A broad fractured sill and a narrower band of dipping beds.
            // Fit dimensions along the slope rather than pulling a flat
            // patch vertically across the top of the cliff.
            let span = if kind == 0 { 0.89 } else { 0.52 };
            let depth = length * span * (0.91 + r(7) * 0.24) / (1. + steep * steep).sqrt();
            let height = (depth * steep).clamp(length * 0.22, length * 1.05);
            let yaw = slope.x.atan2(slope.y) + (r(8) - 0.5) * 0.14;
            // Open scans have no underside. Require a solid back at both
            // shoulders so they never cantilever across a summit or gully.
            let forward = Vec2::new(yaw.sin(), yaw.cos());
            let roll = (r(5) - 0.5) * 0.12;
            let pitch = (steep.atan() - (height / depth).atan()).clamp(-0.25, 0.44);
            let rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll);
            let scale = Vec3::new(length, height, depth);
            centre.y -= height * (0.007 + r(9) * 0.018);
            centre += Vec3::new(forward.x, 0., forward.y) * depth * 0.018;
            let Some(scale) = profiles[kind].fit(&mut centre, rotation, scale, |u, v| {
                ground(sim, u, v)
            }) else {
                return;
            };
            (rotation, scale)
        } else {
            // Loose stone comes to rest on shelves or at the foot of the wall.
            // High-angle faces are occupied by the bedrock mesh alone.
            if steep > 0.78 || (length > 32. && steep > 0.52) {
                return;
            }
            let up = Vec3::new(slope.x, 1., slope.y).normalize();
            let tilt = Quat::from_rotation_arc(Vec3::Y, Vec3::Y.lerp(up, 0.70).normalize());
            let h = length * (0.28 + 0.29 * r(2));
            let size = Vec3::new(length, h, length * (0.48 + 0.51 * r(4)));
            centre.y -= h * (r(3) * 0.11 + 0.065) + length * steep * 0.048;
            let turn = Quat::from_euler(
                EulerRot::YXZ,
                r(1) * std::f32::consts::TAU,
                r(8) * 0.55 - 0.27,
                r(9) * 0.34 - 0.17,
            );
            (tilt * turn, size)
        };
        let margin = fields.channel(x, z, 4, 2);
        let tone = if !face && r(169) < 0.16 + 0.53 * margin {
            4 + (hash(seed ^ 202) % 2) as usize
        } else if fields.channel(x, z, 5, 3) > 0.64 {
            (hash(seed) % 2) as usize
        } else {
            2 + (hash(seed) % 2) as usize
        };
        let mut pose = Transform {
            translation: centre,
            rotation,
            scale,
        };
        if !face && !seat_boulder(&mut pose, |u, v| ground(sim, u, v)) {
            return;
        }
        emit(Placement {
            anchor,
            pose,
            kind,
            tone,
        });
    };
    // The cleft on the west wall and the low northern bench are
    // exposed to the water. Overlap the broken beds along their strike.
    for (x, z, span) in [
        (3170, 4355, 66.),
        (3163, 4338, 59.),
        (3190, 4388, 44.),
        (3194, 4318, 32.),
        (3204, 4286, 64.),
        (3213, 4299, 28.),
        (3166, 4354, 48.),
        (3175, 4358, 33.),
        (3220, 4310, 46.),
        (3206, 4324, 32.),
        (3246, 4306, 53.),
        (3243, 4265, 70.),
        (3247, 4251, 44.),
        (3245, 4364, 43.),
        (3356, 4548, 49.),
        (3385, 4542, 63.),
        (3406, 4538, 52.),
        (3426, 4518, 46.),
        (3446, 4505, 64.),
        (3466, 4496, 34.),
        (3483, 4509, 43.),
        (3519, 4531, 48.),
        (3569, 4482, 44.),
    ] {
        let seed = hash(x as u32 * 1871 + z as u32);
        stone(x, z, span, seed, true);
        stone(x + 7, z - 5, span * 0.66, hash(seed), true);
    }
    for (x0, z0, x1, z1) in [(2640, 3760, 3880, 4920), (4470, 4220, 6810, 5060)] {
        for z0 in (z0..z1).step_by(43) {
            for x0 in (x0..x1).step_by(46) {
                let seed = hash(x0 as u32 ^ (z0 as u32 * 65536));
                let x = x0 + (seed % 43) as i32;
                let z = z0 + ((seed >> 8) % 41) as i32;
                if (5200..5850).contains(&x) && z < 4330 {
                    continue;
                }
                let y = ground(sim, x, z);
                let cliff = downhill(sim, x, z, 20);
                let slope = cliff.length();
                if y < 311 || slope < 0.115 {
                    continue;
                }
                let r = |i| roll(seed, i);
                let down = cliff.normalize();
                if slope > 0.50 && r(20) < 0.96 {
                    let span = 57. + 81. * r(24);
                    stone(x, z, span, seed, true);
                    let step = down.perp() * span * (r(33) - 0.5);
                    stone(
                        x + step.x as i32,
                        z + step.y as i32,
                        span * (0.39 + 0.33 * r(34)),
                        hash(seed ^ 220),
                        true,
                    );
                }
                // Follow the fall line until the slope eases. Stalled
                // stones make a skirt of debris instead of studs on the rock.
                let mut centre = Vec2::new(x as f32, z as f32);
                if slope > 0.55 {
                    for _ in 0..10 {
                        let grad = downhill(sim, centre.x as i32, centre.y as i32, 10);
                        if grad.length_squared() < 0.28 {
                            break;
                        }
                        centre += 10. * grad.normalize();
                    }
                }
                let (x, z) = (centre.x as i32, centre.y as i32);
                let slope = downhill(sim, x, z, 11).length();
                if slope > 0.73
                    || ground(sim, x, z) <= 308
                    || ((5180..5860).contains(&x) && z < 4310)
                    || r(21) > 0.32 + 0.36 * slope + 0.26 * cliff.length().min(1.0)
                {
                    continue;
                }
                let size = 9. + 36. * r(32).powi(2);
                stone(x, z, size, hash(seed), false);
                for i in 0..(5 + seed % 6) {
                    let dist = size * (0.26 + r(78 + i) * 0.94);
                    let across = size * (r(110 + i) - 0.5) * 1.7;
                    let a = x + (down.x * dist - down.y * across) as i32;
                    let b = z + (down.y * dist + down.x * across) as i32;
                    if ground(sim, a, b) > 298 && !((5180..5860).contains(&a) && b < 4310) {
                        stone(
                            a,
                            b,
                            size * (0.09 + r(160 + i).powi(2) * 0.41),
                            hash(seed ^ i ^ 41),
                            false,
                        );
                    }
                }
            }
        }
    }
    // Follow the deposited mass, including pockets midway down a cliff.
    // The survey already excludes deep water and graded roads. Recheck
    // individual pebbles against the live substrate at their own anchors.
    for (x0, z0, x1, z1) in [(2610, 3720, 3950, 4860), (4470, 4220, 6810, 5060)] {
        for u in (x0..x1).step_by(23) {
            for v in (z0..z1).step_by(23) {
                let key = hash(u as u32 * 65536 + v as u32 + 9191);
                let r = |i| roll(key, i);
                let x = u + (23. * r(1)) as i32;
                let z = v + (23. * r(2)) as i32;
                let mass = fields.channel(x, z, 4, 1);
                if mass < 0.23 + 0.68 * r(3) || fields.channel(x, z, 1, 0) < 0.58 {
                    continue;
                }
                // Follow the steep wall behind the deposit. Use a random
                // rotation only for detached deposits on a flat terrace.
                let fall = downhill(sim, x, z, 26)
                    .try_normalize()
                    .unwrap_or_else(|| Vec2::from_angle(r(11) * std::f32::consts::TAU));
                let span = (14. + 24. * mass) * (0.32 + 0.81 * r(7).powi(2));
                for k in 0..(5 + key % 6) {
                    let travel = if k == 0 { 0. } else { r(40 + k).sqrt() };
                    let at = fall * (travel - 0.23) * 36.
                        + fall.perp() * (r(70 + k) - 0.5) * (7. + 44. * travel);
                    let a = x + at.x as i32;
                    let b = z + at.y as i32;
                    let size = if k == 0 {
                        span
                    } else {
                        span * (0.13 + r(100 + k).powi(2) * 0.61) * (1. - 0.38 * travel)
                    };
                    let clear = fields.channel(a, b, 1, 0) * 144. - 64.;
                    if clear < size * 0.71
                        || fields.channel(a, b, 4, 2) > 0.95
                        || ground(sim, a, b) < 282
                        || ((5180..5860).contains(&a) && b < 4310)
                    {
                        continue;
                    }
                    stone(a, b, size, hash(key ^ (k + 311)), false);
                }
            }
        }
    }
    // Continue the road cuts above the valley. The wide open scans are
    // reserved for the steepest parts, with small closed stones below.
    for (x0, z0, x1, z1) in [
        (1460, 3260, 2670, 6740),
        (2540, 4940, 7100, 7700),
        (3630, 4100, 4580, 4920),
        (3650, 3020, 4560, 3720),
    ] {
        for z0 in (z0..z1).step_by(93) {
            for x0 in (x0..x1).step_by(86) {
                let seed = hash(x0 as u32 * 65536 + z0 as u32);
                let x = x0 + (seed % 85) as i32;
                let z = z0 + ((seed >> 13) % 91) as i32;
                let y = ground(sim, x, z);
                if y < 350 || fields.channel(x, z, 1, 0) < 0.79 {
                    continue;
                }
                let fall = downhill(sim, x, z, 27);
                if fall.length_squared() > 0.36 {
                    let span = 78. + 102. * roll(seed, 451);
                    stone(x, z, span, seed, true);
                    let step = fall.normalize().perp() * span * (roll(seed, 77) - 0.5);
                    stone(
                        x + step.x as i32,
                        z + step.y as i32,
                        span * 0.52,
                        hash(seed ^ 125),
                        true,
                    );
                } else if fields.channel(x, z, 4, 1) > 0.26 {
                    stone(x, z, 19. + 29. * roll(seed, 9), seed, false);
                }
            }
        }
    }
    // A fan of angular gravel follows each hollow. Leave the hard
    // running surface, foundations and firing lanes clear.
    for (x0, z0, x1, z1, spacing) in [
        (2230, 3080, 4540, 5750, 48),
        (3090, 4100, 3760, 4540, 18),
        (3820, 3080, 4330, 3730, 32),
        (4780, 3670, 5100, 3940, 22),
        (4340, 4720, 6890, 6310, 69),
    ] {
        for z0 in (z0..z1).step_by(spacing) {
            for x0 in (x0..x1).step_by(spacing) {
                let seed = hash(x0 as u32 * 65536 + z0 as u32 + 1319);
                let r = |i| roll(seed, i);
                let x = x0 + (r(1) * spacing as f32) as i32;
                let z = z0 + (r(2) * spacing as f32) as i32;
                let shore = fields.channel(x, z, 4, 2);
                let debris = fields.channel(x, z, 4, 1);
                let verge = fields.channel(x, z, 1, 0);
                if verge < 0.44 || r(7) > 0.062 + 0.29 * debris + 0.41 * shore {
                    continue;
                }
                let direction = r(8) * std::f32::consts::TAU;
                let axis = Vec2::from_angle(direction);
                let size = 3.8 + (8.5 + debris * 10.0 + shore * 5.0) * r(9).powi(2);
                let count = 3 + seed % 6;
                for i in 0..count {
                    let length = if i == 0 {
                        size
                    } else {
                        size * (0.14 + 0.66 * r(11 + i).powi(3))
                    };
                    let spread = axis * ((r(24 + i) - 0.5) * size * 4.8)
                        + axis.perp() * ((r(48 + i) - 0.5) * size * 2.7);
                    let a = x + spread.x as i32;
                    let b = z + spread.y as i32;
                    let edge = (fields.channel(a, b, 1, 0) * 144.0 - 64.0).max(0.);
                    if edge < length * 0.67
                        || ground(sim, a, b) < 255
                        || grass::on_layout_road(sim.layout.as_ref(), a, b)
                    {
                        continue;
                    }
                    stone(a, b, length, hash(seed ^ (i + 621)), false);
                }
            }
        }
    }
    // Loose scree along the firing berms. Sizes stay below the height
    // of a tyre, keeping the top of each bank and the lanes readable.
    for z in (3730..4270).step_by(19) {
        for x in (5250..5870).step_by(24) {
            let seed = hash(x as u32 * 65536 + z as u32);
            if roll(seed, 1) > 0.21 || !range_scrub::disturbed_bank(x, z) {
                continue;
            }
            for i in 0..(2 + seed % 5) {
                let key = hash(seed ^ i);
                let px = x + (roll(key, 10) * 31.0 - 15.0) as i32;
                let pz = z + (roll(key, 11) * 64.0 - 32.0) as i32;
                if range_scrub::disturbed_bank(px, pz) && ground(sim, px, pz) > 273 {
                    stone(px, pz, 2.1 + 8.7 * roll(key, 12).powi(2), key, false);
                }
            }
        }
    }
    foreland::scatter(
        |x, z| (ground(sim, x, z) - sim.ground_level(), downhill(sim, x, z, 10)),
        &mut stone,
    );
    // A few asymmetric spits, not a continuous necklace around the water.
    for (x, z, scale) in [
        (3321, 4314, 26),
        (3359, 4250, 13),
        (3470, 4414, 17),
        (3550, 4357, 31),
        (3579, 4286, 20),
        (3338, 4376, 29),
        (3276, 4244, 19),
        (3623, 4210, 12),
        (4917, 3776, 13),
        (5009, 3798, 10),
        (4941, 3857, 13),
        (5019, 3836, 8),
    ] {
        let seed = hash(x as u32 + z as u32 * 10000);
        for i in 0..21 {
            let r = |n| roll(hash(seed ^ i), n);
            let a = (r(2) - 0.5) * scale as f32 * 3.0;
            let b = (r(3) - 0.5) * scale as f32 * 1.4;
            let length = if i == 0 {
                scale as f32
            } else {
                scale as f32 * (0.065 + 0.61 * r(4).powi(3))
            };
            stone(
                x + a as i32,
                z + (b + a * 0.4) as i32,
                length,
                hash(seed ^ i),
                false,
            );
        }
    }
}

pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    gas: Res<GasInput>,
    streaming: Res<streaming::Streaming>,
    camera: Query<(&Transform, &Projection), With<GasCamera>>,
    mut state: Local<Landscape>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let cut = streaming.rebase_lod(gas.window);
    let fields = gas
        .ground_survey
        .as_deref()
        .filter(|_| gas.params.world_quality.z > 1.5);
    let active = fields.is_some();
    let generation = active.then_some(scene.generation);
    let state = &mut *state;
    let reset = generation != state.generation || scene.sim.tick < state.tick;
    let missed = scene.sim.tick > state.tick.saturating_add(1);
    let damage = scene.sim.removed != state.removed;
    if reset {
        state.gravel.clear(&mut commands);
        for stone in state.rocks.drain(..) {
            commands.entity(stone.entity).despawn();
        }
        state.generation = generation;
        if let Some(fields) = fields {
            let lib = state
                .library
                .get_or_insert_with(|| Library::load(&mut meshes, &mut materials, &mut images));
            place(&scene.sim, fields, &lib.profiles, |rock| {
                if state.gravel.take(rock) {
                    return;
                }
                let shape = &lib.shapes[rock.kind][1];
                let entity = commands
                    .spawn((
                        Mesh3d(shape.handle.clone()),
                        MeshMaterial3d(lib.materials[rock.tone].clone()),
                        rock.pose,
                        GlobalTransform::from(rock.pose),
                        shape.aabb,
                    ))
                    .id();
                state.rocks.push(Stone {
                    entity,
                    anchor: rock.anchor,
                    kind: rock.kind,
                    near_radius_sq: (rock.pose.scale.x * 12.).clamp(95., 980.).powi(2),
                    fine: false,
                });
            });
            state.removed = scene.sim.removed;
        }
    }
    // The edit stream covers only the latest tick. An earlier terrain
    // change may already be gone when the renderer catches up.
    let edits = scene.sim.world.edits();
    let stamp = edit_stamp(edits);
    let current = scene.sim.tick == state.tick;
    let edits_flushed = !reset && current && stamp != state.last_edits && !edits.is_empty();
    let revision_flushed = !reset
        && gas.terrain_revision != state.last_terrain_revision
        && gas.window == state.last_window;
    let paused_edit = edits_flushed || revision_flushed;
    let edited = !current && !edits.is_empty();
    if active && (reset || missed || damage || edited || paused_edit) {
        state.gravel.publish(
            &state.library.as_ref().unwrap().debris,
            &scene.sim,
            reset,
            missed || (revision_flushed && !edits_flushed),
            &mut commands,
        );
    }
    state.apron.sync(&mut commands, state.library.as_ref(), &gas);
    state.tick = scene.sim.tick;
    state.last_edits = stamp;
    state.last_terrain_revision = gas.terrain_revision;
    state.last_window = gas.window;
    if !active {
        return;
    }
    if missed || edited || paused_edit || scene.sim.removed != state.removed {
        state.removed = scene.sim.removed;
        state.rocks.retain(|rock| {
            let alive = natural(&scene.sim, rock.anchor);
            if !alive {
                commands.entity(rock.entity).despawn();
            }
            alive
        });
    }
    let Some((pose, projection)) = camera.iter().next() else {
        return;
    };
    let lib = state.library.as_ref().unwrap();
    let eye = pose.translation;
    let focus = eye
        + *pose.forward()
            * ((scene.sim.ground_level() as f32 - eye.y) / pose.forward().y.min(-0.01)).max(0.);
    let ortho = matches!(projection, Projection::Orthographic(_));
    for rock in &mut state.rocks {
        let origin = Vec3::from_array(rock.anchor.map(|i| i as f32));
        let distance_sq = if ortho {
            origin.distance_squared(focus) + 360. * 360.
        } else {
            origin.distance_squared(eye)
        };
        let fine = distance_sq < rock.near_radius_sq * if rock.fine && !cut { 1.21 } else { 1.0 };
        if fine != rock.fine {
            rock.fine = fine;
            let shape = &lib.shapes[rock.kind][usize::from(!fine)];
            commands
                .entity(rock.entity)
                .insert((Mesh3d(shape.handle.clone()), shape.aabb));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_plates_reach_the_apron_and_fines_cluster_near_the_face() {
        let mut sums = [0.; 2];
        for i in 0..256 {
            let key = hash(i);
            let (far, plate) = rockfall_size(0, key, 18.);
            let (near, grit) = rockfall_size(19, key, 18.);
            assert!(far >= 0.50 && far <= 1. && (0.0..=1.0).contains(&near));
            assert!(grit >= 1.7 && grit < plate);
            sums[0] += far;
            sums[1] += near;
        }
        assert!(sums[0] > sums[1] * 1.75);
    }

    #[test]
    fn toe_follows_the_local_profile_and_rejects_flat_or_reversed_slopes() {
        assert!(slope_break(|_| 513).is_none());
        assert!(slope_break(|x| 900 - x).is_none());
        let cut = |offset: i32| slope_break(|x| 23 + 2 * (x - offset).clamp(0, 39)).unwrap();
        let lower = cut(153);
        let higher = cut(198);
        assert!(lower.toe < lower.face && lower.rise == 2.);
        assert_eq!(higher.toe - lower.toe, 45);
        assert_eq!(higher.face - lower.face, 45);
        let raised = slope_break(|x| 723 + 2 * (x - 153).clamp(0, 39)).unwrap();
        assert_eq!((raised.toe, raised.face), (lower.toe, lower.face));
    }

    #[test]
    fn loose_stones_rest_on_a_shelf_and_skip_unsupported_edges() {
        let shape = Transform {
            translation: Vec3::new(22.5, 30., 34.5),
            scale: Vec3::new(20., 8., 10.),
            ..default()
        };
        let mut flat = shape;
        assert!(seat_boulder(&mut flat, |_, _| 30));
        assert_eq!(flat.translation.y, 30.);
        let mut low = shape;
        assert!(seat_boulder(&mut low, |x, _| if x < 20 { 28 } else { 30 }));
        assert!((28.0..29.0).contains(&low.translation.y));
        assert!(!seat_boulder(&mut low, |x, _| if x > 26 { 18 } else { 30 }));
        let mut tilted = shape;
        tilted.rotation = Quat::from_rotation_z(0.25);
        assert!(seat_boulder(&mut tilted, |x, _| 30 + (x - 22) / 4));
        assert!(!seat_boulder(&mut tilted, |_, z| if z < 32 {
            17
        } else {
            30
        }));
    }

    #[test]
    fn range_outcrops_have_two_real_lods_and_complete_mips() {
        let lib = pack::decode(STONE).unwrap();
        assert_eq!(lib.len(), 9);
        assert_eq!(lib["talus"].mesh.count_vertices(), 384);
        for i in 0..4 {
            let high = &lib[&format!("outcrop_{i}_0")].mesh;
            let low = &lib[&format!("outcrop_{i}_1")].mesh;
            assert!(low.count_vertices() * 3 < high.count_vertices());
            assert!(high.count_vertices() <= 15000);
        }
        for image in [NORMAL, DIFFUSE, ORM] {
            assert_eq!(
                image.len(),
                (0..=10).map(|lod| 4usize << (2 * lod)).sum::<usize>()
            );
        }
    }

    #[test]
    fn paused_terrain_dig_and_put_prune_boulders_and_gravel_immediately() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.course = None;
        layout.authored_surface = true;
        layout.blocks.clear();
        layout.units.clear();
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: vec![layout.ground_level; 40 * 40],
            materials: vec![0; 40 * 40],
            interpolated: false,
            relief: Vec::new(),
        });
        // Place 2 large rock mounds (`scale.x >= 12` -> 3D boulders) and 2 small ones (`scale.x < 12` -> gravel)
        // at `z < 100` (outside `foreland::scatter`).
        layout.mounds = vec![
            modding::range::RangeMound {
                min: [80, 16, 60],
                max: [100, 26, 80],
            },
            modding::range::RangeMound {
                min: [200, 16, 60],
                max: [220, 26, 80],
            },
            modding::range::RangeMound {
                min: [340, 16, 60],
                max: [350, 24, 70],
            },
            modding::range::RangeMound {
                min: [360, 16, 60],
                max: [370, 24, 70],
            },
        ];
        layout.rock_mounds = vec![0, 1, 2, 3];
        let survey = Arc::new(render::auto_survey::synthesize(&layout).unwrap());
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 2.0;

        let mut app = App::new();
        app.insert_resource(Scene {
            sim,
            generation: 5,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        })
        .insert_resource(gas)
        .init_resource::<streaming::Streaming>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<Image>>()
        .add_systems(Update, publish);

        let count_scene_meshes = |app: &mut App| -> (usize, usize) {
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Option<&instancing::GravelInstance>)>();
            let items: Vec<_> = q
                .iter(world)
                .map(|(m, g)| (m.0.clone(), g.is_some()))
                .collect();
            let meshes = world.resource::<Assets<Mesh>>();
            assert_eq!(
                meshes.len(),
                9,
                "only the 9 canonical prototype meshes may reside in Assets<Mesh>"
            );
            let mut boulders = 0usize;
            let mut gravel_indices = 0usize;
            let mut gravel_mesh_id = None;
            for (h, is_gravel) in items {
                if is_gravel {
                    assert_eq!(*gravel_mesh_id.get_or_insert(h.id()), h.id());
                    if let Some(idx) = meshes.get(&h).and_then(|m| m.indices()) {
                        gravel_indices += idx.len();
                    }
                } else {
                    boulders += 1;
                }
            }
            (boulders, gravel_indices)
        };

        app.update();
        let (boulders_0, gravel_0) = count_scene_meshes(&mut app);
        assert_eq!(boulders_0, 2, "expected 2 3D boulder entities");
        assert_eq!(gravel_0, 2 * 384, "expected 2 hardware-instanced gravel chips (384 indices each)");

        // 1. Paused `Edit::dig` under boulder 0 `(90, 25, 70)` and gravel 2 `(345, 23, 65)` (`tick == 0`, `removed == 0`).
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(90, 25, 70));
            scene.sim.world.queue_edit(voxel::Edit::dig(345, 23, 65));
            assert_eq!(scene.sim.world.flush().applied, 2);
            assert_eq!(scene.sim.tick, 0);
            assert_eq!(scene.sim.removed, 0);
        }
        app.update();
        assert_eq!(
            count_scene_meshes(&mut app),
            (1, 384),
            "paused Edit::dig must immediately prune floating boulder and gravel chip"
        );

        // 2. Paused `Edit::put` burying boulder 1 `(210, 26, 70)` and gravel 3 `(365, 24, 65)`.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::put(210, 26, 70, 7));
            scene.sim.world.queue_edit(voxel::Edit::put(365, 24, 65, 7));
            assert_eq!(scene.sim.world.flush().applied, 2);
            assert_eq!(scene.sim.tick, 0);
        }
        app.update();
        assert_eq!(
            count_scene_meshes(&mut app),
            (0, 0),
            "paused Edit::put must immediately prune buried boulder and gravel chip"
        );

        // 3. Unpausing on a tick without new edits (`edits()` flushed empty, `tick` advances) keeps them pruned.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.paused = false;
            scene.sim.world.flush();
            scene.sim.tick = 1;
            assert!(scene.sim.world.edits().is_empty());
        }
        app.update();
        assert_eq!(count_scene_meshes(&mut app), (0, 0));
    }

    #[test]
    fn gpu_instancing_cuts_proving_ground_gravel_and_talus_vram_under_three_mib() {
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let lib = Library::load(&mut meshes, &mut materials, &mut Assets::default());

        assert_eq!(meshes.len(), 9, "expected exactly 9 canonical rock prototype meshes");
        assert_eq!(materials.len(), 6, "expected exactly 6 shared rock tone materials");
        assert_eq!(instancing::GPU_INSTANCE_INPUT_BYTES, 96);
        assert_eq!(instancing::GPU_INSTANCE_CULL_BYTES, 32);
        assert_eq!(instancing::GPU_INSTANCE_STRIDE_BYTES, 128);

        // Validate every single canonical prototype mesh (`talus` + 8 `outcrop_{0..4}_{0..2}`)
        // has indexed topology, valid indices, finite MikkTSpace tangents, and positive AABB.
        let mut all_9_proto_bytes = lib.debris.chip_prototype().gpu_bytes;
        instancing::assert_valid_indexed_tangent_space(
            meshes.get(&lib.debris.chip_prototype().handle).unwrap(),
        );
        for row in &lib.shapes {
            for proto in row {
                let mesh = meshes.get(&proto.handle).unwrap();
                instancing::assert_valid_indexed_tangent_space(mesh);
                assert!(proto.aabb.half_extents.min_element() > 0.0);
                all_9_proto_bytes += proto.gpu_bytes;
            }
        }

        // Exact `talus` scatter on built-in 1 km survey (`2,535` stones) + measured
        // `range-proving-ground-v2.ron` gravel count (`10,981` stones).
        let survey = world_quality::built_in();
        let mut talus_stones = 0usize;
        let mut legacy_talus_bytes = 0usize;
        talus::scatter(&survey, |piece| {
            talus_stones += 1;
            let proto = &lib.debris.shapes[piece.kind];
            legacy_talus_bytes += proto.vertex_count * 64 + proto.index_count * 4;
        });
        assert_eq!(talus_stones, 2535);

        const PROVING_GROUND_GRAVEL_STONES: usize = 10_981;
        let chip = lib.debris.chip_prototype();
        let legacy_gravel_bytes =
            PROVING_GROUND_GRAVEL_STONES * (chip.vertex_count * 64 + chip.index_count * 4);
        assert_eq!(legacy_gravel_bytes, 107_525_952);
        let legacy_total_bytes = legacy_gravel_bytes + legacy_talus_bytes;

        let debris_unique_proto_bytes: usize = lib.debris.shapes.iter().map(|p| p.gpu_bytes).sum();
        let gravel_instance_bytes =
            PROVING_GROUND_GRAVEL_STONES * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let talus_instance_bytes = talus_stones * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let total_instance_bytes = gravel_instance_bytes + talus_instance_bytes;
        let gravel_talus_total_bytes = debris_unique_proto_bytes + total_instance_bytes;
        let full_landscape_total_bytes = all_9_proto_bytes + total_instance_bytes;

        eprintln!(
            "VRAM_REPORT legacy_gravel={legacy_gravel_bytes} B legacy_talus={legacy_talus_bytes} B legacy_total={legacy_total_bytes} B | \
             talus_chip_proto={} B debris_3_protos={debris_unique_proto_bytes} B all_9_protos={all_9_proto_bytes} B | \
             gravel_instances={gravel_instance_bytes} B talus_instances={talus_instance_bytes} B | \
             gravel_talus_total={gravel_talus_total_bytes} B full_landscape_total={full_landscape_total_bytes} B",
            chip.gpu_bytes,
        );

        assert!(legacy_total_bytes > 140 * 1024 * 1024);
        assert!(
            gravel_talus_total_bytes < 2 * 1024 * 1024,
            "gravel + talus prototypes + GPU instance buffers must stay < 2 MiB, got {gravel_talus_total_bytes} B"
        );
        assert!(
            full_landscape_total_bytes < 3 * 1024 * 1024,
            "all 9 rock prototypes + gravel/talus GPU instance buffers must stay < 3 MiB (< 10 MiB budget), got {full_landscape_total_bytes} B"
        );
    }
}
