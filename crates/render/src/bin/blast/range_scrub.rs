//! Patchy scrub on scree fans and fine-leaved willow colonising the wet
//! margin. Clumps are anchored to simulation columns and grouped by tile.
use super::range_landscape::{downhill, ground, hash, roll};
use super::*;
use render::ground_survey::GroundSurvey;
use std::collections::{BTreeMap, HashSet};

const TILE: i32 = 320;

#[derive(Clone, Copy)]
struct Bush {
    base: [i32; 3],
    radius: f32,
    moisture: f32,
    seed: u32,
}

impl Bush {
    fn present(&self, sim: &BlastRange) -> bool {
        let [x, y, z] = self.base;
        let material = |h| sim_core::blast::material(&sim.world, [x, h, z]);
        matches!(material(y - 1), 1 | 6 | 7 | 8 | 10)
            && material(y) == 0
            && !grass::is_water_submerged(sim, x, y, z)
    }

    fn emit(&self, geo: &mut grass::TileGeometry, fields: &GroundSurvey) {
        let r = |i| roll(self.seed, i);
        let wet = self.moisture;
        let variant = if wet > 0.54 && r(36) < 0.78 {
            if r(41) < 0.45 {
                2
            } else {
                5
            }
        } else if self.radius < 3.9 || r(37) < 0.32 {
            [3, 4, 7][(self.seed % 3) as usize]
        } else if r(38) < 0.46 {
            6
        } else {
            self.seed & 1
        };
        let narrow = matches!(variant, 2..=5 | 7);
        let gold = Vec3::new(0.62, 0.47, 0.24);
        let olive = Vec3::new(0.24, 0.34, 0.16);
        let colour = if variant == 6 {
            Vec3::new(0.36, 0.40, 0.23).lerp(Vec3::new(0.17, 0.27, 0.16), r(19))
        } else if variant >= 4 {
            Vec3::new(0.47, 0.41, 0.27).lerp(Vec3::new(0.39, 0.50, 0.24), wet)
        } else if narrow {
            Vec3::new(0.67, 0.59, 0.42).lerp(Vec3::new(0.47, 0.61, 0.29), wet)
        } else {
            gold.lerp(olive, (0.53 * r(4) + 0.61 * wet).min(1.0))
        } * (0.74 + r(8) * 0.59);
        let grade = plant_grade(fields, self.base[0], self.base[2]);
        let base = Vec3::from_array(self.base.map(|c| c as f32)) + Vec3::new(0.5, -1.02, 0.5);
        let rays = if narrow {
            3
        } else if self.radius < 4. {
            4
        } else {
            6
        };
        for i in 0..rays {
            let uid = i * 10 + 91;
            let phase = (r(1) + i as f32 * 0.38197 + r(uid) * 0.091) * std::f32::consts::TAU;
            let forward = Vec3::new(phase.sin(), 0., phase.cos());
            let side = Vec3::new(-forward.z, 0., forward.x);
            let width = self.radius * (0.43 + r(uid + 2) * 0.44);
            let spread = if narrow {
                0.39
            } else if variant == 6 {
                0.69
            } else {
                1.0
            };
            let out = self.radius * (0.32 + r(uid + 3) * 0.88) * spread;
            let h = self.radius
                * (0.86 + 0.52 * wet)
                * (1.27 - out / self.radius * 0.58)
                * (0.72 + 0.57 * r(uid + 4));
            let shoulder = base + forward * out + Vec3::Y * h;
            let j = geo.positions.len() as u32;
            for (u, v) in [(0., 1.), (1., 1.), (1., 0.), (0., 0.)] {
                let edge = side * (u * 2. - 1.);
                let point = if v > 0.5 {
                    base + edge * (width * 0.46)
                } else {
                    shoulder + edge * width
                };
                let relative = point - base;
                let follow = grade.dot(relative.xz()) * if v > 0.5 { 1. } else { 0.49 };
                let point = point + Vec3::Y * follow;
                // The outer spray is sunlit while the inner branch is occluded
                // by both its neighbours and the plant itself.
                let front = out / (self.radius * spread);
                let normal = (Vec3::Y + forward * (0.49 + 0.48 * front) + edge * 0.51).normalize();
                let tint =
                    colour * (1.02 - 0.89 * v) * (0.62 + 0.39 * r(uid + 6)) * (0.53 + 0.48 * front);
                geo.positions.push(point.to_array());
                geo.normals.push(normal.to_array());
                geo.colors.push(tint.extend(1.).to_array());
                geo.uvs.push([
                    ((variant & 3) as f32 + 0.012 + u * 0.976) * 0.25,
                    (variant / 4) as f32 * 0.5 + 0.003 + v * 0.494,
                ]);
            }
            geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
        }
    }
}

/// Broad, short bunches remain resident outside the fine 96 m ring. Two
/// oblique fans rather than a camera-facing quad keep the footprint readable
/// from the RTS view. The crown tilts with the surface at its root.
fn emit_bunch(geo: &mut grass::TileGeometry, site: &Bush, fields: &GroundSurvey) {
    let r = |i| roll(site.seed, i);
    let [x, y, z] = site.base;
    let base = Vec3::new(x as f32 + 0.5, y as f32 - 0.48, z as f32 + 0.5);
    let grade = plant_grade(fields, x, z);
    let wet = site.moisture;
    let variant = if r(8) < 0.78 {
        3u32
    } else if r(9) > 0.54 {
        4
    } else {
        7
    };
    let tint =
        Vec3::new(0.65, 0.53, 0.31).lerp(Vec3::new(0.28, 0.43, 0.17), wet) * (0.66 + 0.54 * r(3));
    let width = site.radius;
    let height = 0.85 + width * (0.33 + 0.40 * r(4));
    let heading = r(2) * std::f32::consts::TAU;
    for i in 0..2 {
        let angle = heading + (i as f32) * (1.91 + 0.74 * r(6));
        let axis = Vec3::new(angle.sin(), 0., angle.cos());
        let wind = Vec3::new(-axis.z, 0., axis.x);
        let j = geo.positions.len() as u32;
        for (u, t) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
            let side = axis * (u * 2. - 1.);
            let offset = width * (side * (0.48 + 0.46 * t) + wind * (0.09 + 0.58 * t));
            let lift = height * t * (0.84 + 0.33 * r(11 + i)) + grade.dot(offset.xz());
            let normal = (Vec3::Y + side * 0.44 + wind * 0.59 * t).normalize();
            geo.positions
                .push((base + offset + Vec3::Y * lift).to_array());
            geo.normals.push(normal.to_array());
            geo.colors
                .push((tint * (0.32 + t * 0.73)).extend(1.).to_array());
            geo.uvs.push([
                ((variant & 3) as f32 + 0.012 + u * 0.976) * 0.25,
                (variant / 4) as f32 * 0.5 + 0.003 + (1. - t) * 0.494,
            ]);
        }
        geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
    }
}

/// One site per survey cell. Bound dense sites per tile independently, so
/// a fertile valley on one side of the map cannot starve the other side.
const BUNCH_LIMIT: usize = 304;
fn seed_bunches(fields: &GroundSurvey, mut plant: impl FnMut(i32, i32, f32, u32) -> bool) {
    const PITCH: i32 = modding::ground_survey::PITCH as i32;
    const N: i32 = TILE / PITCH;
    let [w, d] = fields.size.map(|s| s as i32);
    for tz in (0..d).step_by(TILE as usize) {
        for tx in (0..w).step_by(TILE as usize) {
            let mut used = 0;
            // A permutation of 20 x 20 strata, so saturation cannot cut
            // off the far rows. Children of a site stay on the same tile.
            for k in 0..N * N {
                let idx = (k * 233) % (N * N);
                let u = tx + (idx % N) * PITCH + PITCH / 2;
                let v = tz + (idx / N) * PITCH + PITCH / 2;
                let Some([turf, rock, water, _]) = fields.cell(u, v, 2) else {
                    continue;
                };
                if turf < 38 || rock > 167 {
                    continue;
                }
                let seed = hash((u as u32 * 65536 + v as u32) ^ 0xea38_2def);
                let cover = f32::from(turf) / 255.;
                let wet = f32::from(water) / 255.;
                let chance = cover * (0.19 + cover * 0.26 + 0.11 * wet);
                if roll(seed, 1) > chance {
                    continue;
                }
                let x = u - PITCH / 2 + (seed % PITCH as u32) as i32;
                let z = v - PITCH / 2 + ((seed >> 8) % PITCH as u32) as i32;
                let drift = Vec2::from_angle(roll(seed, 7) * std::f32::consts::TAU);
                let count = 2 + (seed >> 22) % 4;
                for child in 0..count {
                    let s = hash(seed ^ child.wrapping_mul(0xda45_fe53));
                    let len = if child == 0 {
                        0.
                    } else {
                        4. + roll(s, 18) * 13.
                    };
                    let r = drift * (2. * roll(s, 17) - 1.) + drift.perp() * (roll(s, 13) - 0.5);
                    let px = x + (r.x * len).round() as i32;
                    let pz = z + (r.y * len).round() as i32;
                    if px < tx || px >= (tx + TILE).min(w) || pz < tz || pz >= (tz + TILE).min(d) {
                        continue;
                    }
                    if fields.filtered(px, pz, 1, 0) < 0.49 || fields.filtered(px, pz, 5, 2) > 0.09
                    {
                        continue;
                    }
                    let size = (2.9 + 3.8 * roll(s, 14) + 1.5 * wet) * (1. - 0.022 * len);
                    if plant(px, pz, size, s) {
                        used += 1;
                        if used == BUNCH_LIMIT {
                            break;
                        }
                    }
                }
                if used == BUNCH_LIMIT {
                    break;
                }
            }
        }
    }
}

// The toes of the earthworks collect stones and occasional low scrub.
// Exclude the three firing lines, the concrete pads and target buildings.
pub(super) fn disturbed_bank(x: i32, z: i32) -> bool {
    if !(3730..4270).contains(&z) || !(5250..5870).contains(&x) {
        return false;
    }
    [(5304, 4260), (5480, 4080), (5640, 4160), (5816, 4250)]
        .iter()
        .any(|&(axis, end)| (x - axis).abs() < 47 && z < end)
}

/// Drop the outside corners of a plant along the fitted earthen surface.
/// The support check stays on the physical column at its stem.
pub(super) fn plant_grade(fields: &GroundSurvey, x: i32, z: i32) -> Vec2 {
    let n = Vec2::new(fields.filtered(x, z, 0, 0), fields.filtered(x, z, 0, 1)) * 2.0 - Vec2::ONE;
    let rise = -n / (1. - n.length_squared()).max(0.35).sqrt();
    rise.clamp_length_max(0.90)
}

fn site(sim: &BlastRange, x: i32, z: i32) -> Option<i32> {
    if (5300..5830).contains(&x) && (3420..4300).contains(&z) && !disturbed_bank(x, z)
        || (5850..6360).contains(&x) && (3390..4020).contains(&z)
        || (5130..5262).contains(&x) && (3683..3826).contains(&z)
        || grass::on_layout_road(sim.layout.as_ref(), x, z)
    {
        return None;
    }
    let y = ground(sim, x, z);
    if y <= 1 || downhill(sim, x, z, 5).length_squared() > 0.72 {
        return None;
    }
    Some(y)
}

#[derive(Default)]
struct Tile {
    plants: Vec<Bush>,
    bunches: Vec<Bush>,
    entity: Option<Entity>,
}

#[derive(Default)]
pub(super) struct Understory {
    generation: Option<u64>,
    last_tick: u32,
    last_removed: usize,
    tiles: BTreeMap<[i32; 2], Tile>,
    material: Option<Handle<StandardMaterial>>,
}

impl Understory {
    fn seed(&mut self, sim: &BlastRange, fields: &GroundSurvey, authored: bool) {
        seed_bunches(fields, |x, z, radius, seed| {
            let y = ground(sim, x, z);
            if y <= 1
                || !matches!(
                    sim_core::blast::material(&sim.world, [x, y - 1, z]),
                    1 | 7 | 10
                )
            {
                return false;
            }
            let bunch = Bush {
                base: [x, y, z],
                radius,
                seed,
                moisture: fields.channel(x, z, 2, 2),
            };
            if !bunch.present(sim) || downhill(sim, x, z, 5).length_squared() > 0.62 {
                return false;
            }
            self.tiles
                .entry([x / TILE, z / TILE])
                .or_default()
                .bunches
                .push(bunch);
            true
        });
        if !authored {
            return;
        }
        // A few sheltered plants under each surviving group of mature
        // trees. Test the soil and water separately at each offset.
        if let Some(layout) = sim.layout.as_ref() {
            for stem in layout.blocks.iter().filter(|b| b.material == 5) {
                let x = (stem.min[0] + stem.max[0]) / 2;
                let z = (stem.min[2] + stem.max[2]) / 2;
                let seed = hash(x as u32 * 65536 + z as u32);
                for i in 0..(5 + seed % 9) {
                    let s = hash(seed ^ i);
                    let angle = roll(s, 1) * std::f32::consts::TAU;
                    let radius = 4.1 + roll(s, 2).powi(2) * 13.0;
                    let px = x + (angle.cos() * radius) as i32;
                    let pz = z + (angle.sin() * radius) as i32;
                    let Some(y) = site(sim, px, pz) else {
                        continue;
                    };
                    let bush = Bush {
                        base: [px, y, pz],
                        radius: 2.8 + roll(s, 3).powi(2) * 4.8,
                        moisture: 0.4 + fields.channel(px, pz, 2, 2) * 0.46,
                        seed: s,
                    };
                    if bush.present(sim) {
                        self.tiles
                            .entry([px / TILE, pz / TILE])
                            .or_default()
                            .plants
                            .push(bush);
                    }
                }
            }
        }
        // A sparse ground layer across the whole kilometre. Denser plots
        // occupy sheltered gullies and bands along the two shorelines.
        for (x0, z0, x1, z1, step) in [
            (85, 85, 9915, 9915, 65),
            (2580, 3630, 3980, 4870, 18),
            (3120, 3000, 4530, 4130, 25),
            (2700, 4740, 4290, 5680, 32),
            (4390, 2910, 6830, 4910, 24),
            (3180, 4100, 3710, 4540, 10),
            (3170, 4080, 3750, 4550, 19),
            (4810, 3650, 5110, 4010, 9),
            (5260, 3730, 5870, 4270, 11),
        ] {
            for z0 in (z0..z1).step_by(step) {
                for x0 in (x0..x1).step_by(step) {
                    let seed = hash((x0 as u32) * 65536 + z0 as u32);
                    let r = |i| roll(seed, i);
                    let x = x0 + (r(1) * step as f32) as i32;
                    let z = z0 + (r(2) * step as f32) as i32;
                    let moisture = fields.channel(x, z, 2, 2);
                    let rock = fields.channel(x, z, 2, 1);
                    let verge = fields.filtered(x, z, 1, 0);
                    let shore = fields.channel(x, z, 3, 2);
                    let habitat = grass::habitat(x, z);
                    let lowland = (0.25 + moisture - 0.62 * rock).clamp(0.0, 1.0);
                    let leeward = fields.channel(x, z, 4, 3);
                    let scree = fields.filtered(x, z, 4, 1);
                    let bank = disturbed_bank(x, z);
                    if step == 11 && !bank {
                        continue;
                    }
                    // Broad contiguous patches on the sheltered side of
                    // each watershed, with clean gaps between them. Heavy
                    // scree buries seedlings. Fine alluvium retains water.
                    let patch = (0.58 * habitat.cover
                        + 0.32 * habitat.clump
                        + 0.54 * lowland
                        + 0.31 * leeward
                        - 0.27
                        - 0.39 * scree)
                        .clamp(0., 1.);
                    let chance =
                        (0.028 + 0.61 * patch * patch + 0.13 * shore + 0.06 * habitat.edge)
                            * if step <= 19 { 0.65 } else { 1.0 };
                    if r(3) > chance || verge < 0.42 || (step <= 10 && moisture < 0.24) {
                        continue;
                    }
                    let extent = 6. + 27. * r(8);
                    let max = if bank {
                        2.6 + 3.1 * r(6)
                    } else {
                        3.6 + 8.6 * r(6).powi(2) + 1.4 * moisture + 2.8 * patch
                    };
                    let along = downhill(sim, x, z, 15)
                        .try_normalize()
                        .map(Vec2::perp)
                        .unwrap_or_else(|| Vec2::from_angle(r(11) * std::f32::consts::TAU));
                    let count = 4 + seed % 5 + (6. * patch) as u32;
                    for i in 0..count {
                        let angle = r(12 + i) * std::f32::consts::TAU;
                        let radius = r(29 + i).powf(0.78) * extent;
                        let radial = along * angle.cos() + along.perp() * angle.sin() * 0.54;
                        let px = x + (radial.x * radius) as i32;
                        let pz = z + (radial.y * radius) as i32;
                        if bank && !disturbed_bank(px, pz) {
                            continue;
                        }
                        let Some(y) = site(sim, px, pz) else {
                            continue;
                        };
                        let distance = radius / extent;
                        let scale = (0.44 + 0.76 * r(50 + i)) * (1.0 - 0.61 * distance);
                        let bush = Bush {
                            base: [px, y, pz],
                            radius: (max * scale).max(2.4),
                            moisture: fields.channel(px, pz, 2, 2),
                            seed: hash(seed ^ i),
                        };
                        if bush.present(sim) {
                            self.tiles
                                .entry([px / TILE, pz / TILE])
                                .or_default()
                                .plants
                                .push(bush);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    gas: Res<GasInput>,
    mut state: Local<Understory>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let state = &mut *state;
    let fields = gas
        .ground_survey
        .as_deref()
        .filter(|_| gas.params.world_quality.x > 0.5);
    let active = fields.is_some();
    let generation = active.then_some(scene.generation);
    let reset = generation != state.generation || scene.sim.tick < state.last_tick;
    if reset {
        for t in state.tiles.values() {
            if let Some(e) = t.entity {
                commands.entity(e).despawn();
            }
        }
        state.tiles.clear();
        state.generation = generation;
        if let Some(fields) = fields {
            state.seed(&scene.sim, fields, gas.params.world_quality.z > 1.5);
        }
    }
    let damage = scene.sim.removed != state.last_removed;
    let edits = scene.sim.world.edits();
    let missed = scene.sim.tick > state.last_tick.saturating_add(1);
    let current = scene.sim.tick == state.last_tick;
    state.last_tick = scene.sim.tick;
    state.last_removed = scene.sim.removed;
    let Some(fields) = fields else {
        return;
    };
    if !reset && !damage && (current || edits.is_empty()) {
        return;
    }
    let dirty: HashSet<_> = edits
        .iter()
        .map(|pos| [pos.x as i32 / TILE, pos.z as i32 / TILE])
        .collect();
    let mat = state.material.get_or_insert_with(|| {
        let pixels: &[u8; 5_592_404] =
            include_bytes!("../../../../../data/asset-studio/world/range-scrub.rgba");
        let image = render::tex::tile_image(
            render::look::Tile {
                size: 1024,
                mips: 11,
                rgba: pixels.to_vec(),
            },
            true,
        );
        materials.add(StandardMaterial {
            base_color_texture: Some(images.add(image)),
            reflectance: 0.06,
            perceptual_roughness: 0.93,
            alpha_mode: AlphaMode::Mask(0.41),
            cull_mode: None,
            ..default()
        })
    });
    for (&coord, t) in &mut state.tiles {
        if !reset {
            if !dirty.contains(&coord) && !(damage && (missed || dirty.is_empty())) {
                continue;
            }
            let n = t.plants.len() + t.bunches.len();
            t.plants.retain(|b| b.present(&scene.sim));
            t.bunches.retain(|b| b.present(&scene.sim));
            if n == t.plants.len() + t.bunches.len() {
                continue;
            }
        }
        let mut geo = grass::TileGeometry::default();
        for b in &t.plants {
            b.emit(&mut geo, fields);
        }
        for b in &t.bunches {
            emit_bunch(&mut geo, b, fields);
        }
        if let Some(e) = t.entity.take() {
            commands.entity(e).despawn();
        }
        if !geo.indices.is_empty() {
            t.entity = Some(
                commands
                    .spawn((
                        Mesh3d(meshes.add(geo.into_mesh())),
                        MeshMaterial3d(mat.clone()),
                        Transform::IDENTITY,
                    ))
                    .id(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn perennial_bunches_are_stable_bounded_and_clear_the_road() {
        let map = world_quality::built_in();
        let generate = || {
            let mut list = Vec::new();
            let mut tiles = BTreeMap::new();
            seed_bunches(&map, |x, z, _, seed| {
                assert!(map.filtered(x, z, 1, 0) >= 0.49);
                assert!(map.filtered(x, z, 5, 2) <= 0.09);
                let n = tiles.entry([x / TILE, z / TILE]).or_insert(0);
                *n += 1;
                assert!(*n <= BUNCH_LIMIT);
                list.push((x, z, seed));
                true
            });
            list
        };
        let points = generate();
        assert_eq!(points, generate());
        assert!(points.len() > 15000);
        for &(x, z, seed) in points.iter().step_by(1209) {
            let mut g = grass::TileGeometry::default();
            let bunch = Bush {
                base: [x, 310, z],
                radius: 5.,
                moisture: 0.3,
                seed,
            };
            emit_bunch(&mut g, &bunch, &map);
            assert_eq!(g.triangle_count(), 4);
            assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
            assert!(g.uvs.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn survey_tracks_real_roads_and_wet_banks() {
        let fields = world_quality::built_in();
        assert_eq!(fields.grid(), [625, 625]);
        assert_eq!(
            fields.pixels().len(),
            625 * 625 * render::ground_survey::LAYERS as usize * 4
        );
        assert!(fields.channel(3024, 3024, 1, 1) < 0.05);
        assert!(fields.channel(3450, 4420, 2, 2) > 0.42);
        assert!(fields.channel(3490, 4420, 2, 2) > fields.channel(2520, 1620, 2, 2));
    }
}
