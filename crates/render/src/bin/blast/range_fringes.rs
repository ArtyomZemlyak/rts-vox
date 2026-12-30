//! Static groups beyond the battlefield. Share the authored silhouettes
//! and actual rasterised slopes, never the active root or destruction lists.
#[path = "range_fringes/crown.rs"]
pub(super) mod crown;
use super::range_landscape::{hash, roll};
use super::*;
use render::ground_survey::GroundSurvey;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Patches {
    installed: Option<Arc<GroundSurvey>>,
    pub(super) light: Option<Arc<render::gas::FringeLight>>,
    visible: bool,
    entities: Vec<Entity>,
}

#[derive(Clone, Copy)]
pub(super) struct Site {
    pub base: [i32; 3],
    pub seed: u32,
    pub size: f32,
    pub moisture: f32,
    pub grade: Vec2,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Layer {
    Trees,
    Brush,
}

// Match noise2_grad and the exterior ground shader. The soil colour lives
// in the same hollows as the visible tree groups on either side of zero.
pub(super) fn patch(x: i32, z: i32, step: i32, offset: [i32; 2]) -> f32 {
    let curve = |a: i32| {
        let v = (a.rem_euclid(step) as f32 + 0.5) / step as f32;
        v * v * v * (v * (v * 6. - 15.) + 10.)
    };
    let (u, v) = (curve(x), curve(z));
    let (a, b) = (
        x.div_euclid(step) + offset[0],
        z.div_euclid(step) + offset[1],
    );
    let value = |i: i32, j: i32| {
        let h = (i as u32)
            .wrapping_mul(374761393)
            .wrapping_add((j as u32).wrapping_mul(668265263));
        let h = (h ^ (h >> 13)).wrapping_mul(1274126177);
        ((h ^ (h >> 16)) & 65535) as f32 / 65535.
    };
    let at = |j| value(a, j) * (1. - u) + value(a + 1, j) * u;
    at(b) * (1. - v) + at(b + 1) * v
}

// Only the inner tree belt has silhouettes large enough for the sun map.
// Split whole mesh batches at installation. The far forest and every brush
// card keep the low-frequency survey lighting without any extra shadow draw.
const NEAR_PINE_BELT: i32 = 1280;

fn in_tree_belt(size: [u32; 2], x: i32, z: i32) -> bool {
    let [w, d] = size.map(|v| v as i32);
    let dx = x - x.clamp(0, w);
    let dz = z - z.clamp(0, d);
    let r2 = i64::from(dx).pow(2) + i64::from(dz).pow(2);
    r2 > 0 && r2 <= i64::from(NEAR_PINE_BELT).pow(2)
}

fn casts_sun(survey: &GroundSurvey, layer: Layer, x: i32, z: i32) -> bool {
    layer == Layer::Trees
        && survey.layers() >= render::ground_survey::HORIZON_LAYERS
        && in_tree_belt(survey.size, x, z)
}

fn fringe_mesh(geometry: grass::TileGeometry, retain: bool) -> Mesh {
    let mut mesh = geometry.into_mesh();
    if retain {
        // Share the illuminated raster mesh and its existing atlas.
        // The far belt and all brush remain render-world only.
        mesh.asset_usage |= bevy::asset::RenderAssetUsages::MAIN_WORLD;
    }
    mesh
}

// Match the short ecological transition in gas_draw::exterior_surface.
// This is a probability, not an extra row of instances or interior trees.
fn verge_weight(distance: f32, field: f32) -> f32 {
    let t = ((distance - 22.) / (214. + 178. * field)).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}

fn verge_cover(old: f32, pine: bool, distance: f32, field: f32, turf: f32, forest: f32) -> f32 {
    let carry = verge_weight(distance, field);
    let local = if pine {
        // Do not plant a second forest where the interior is an open flat.
        old.max(0.56 * forest * (0.45 + 0.55 * field))
    } else {
        // The inner grass is patchy. Keep open sightlines instead of
        // following the last turf texel at a constant shrub density.
        let clump = (0.18 + 1.37 * field).clamp(0., 1.);
        (0.76 * turf + 0.18 * forest).min(0.84) * clump
    };
    old + carry * (local - old)
}

fn sites(s: &GroundSurvey, layer: Layer, mut place: impl FnMut(Site)) {
    if s.exterior.is_none() {
        return;
    }
    let [w, d] = s.size.map(|v| v as i32);
    let pine = layer == Layer::Trees;
    let (pitch, reach, salt) = if pine {
        (26, 9300, 0x6847ad03u32)
    } else {
        (16, 1030, 0x345fcd18u32)
    };
    let limit = reach.min(w.min(d) * 19 / 10);
    for j in (-limit..d + limit).step_by(pitch as usize) {
        for i in (-limit..w + limit).step_by(pitch as usize) {
            if i >= 0 && j >= 0 && i + pitch <= w && j + pitch <= d {
                continue;
            }
            let key = (i as u32).wrapping_mul(65536) ^ (j as u32);
            let seed = hash(key ^ salt);
            let r = |index| roll(seed, index);
            let x = i + (pitch as f32 * (0.11 + 0.78 * r(3))) as i32;
            let z = j + (pitch as f32 * (0.11 + 0.78 * r(4))) as i32;
            let u = x.clamp(0, w - 1);
            let v = z.clamp(0, d - 1);
            let distance = ((x - u) as f32).hypot((z - v) as f32);
            if distance >= limit as f32 || distance < if pine { 29. } else { 5. } {
                continue;
            }
            let fade = ((limit as f32 - distance) / (limit as f32 * 0.41)).min(1.);
            let basin = patch(x, z, 580, [5, 11]);
            let group = patch(x, z, 221, [17, 23]);
            let field = patch(x, z, 67, [31, 43]);
            let mixture = 0.42 * basin + 0.43 * group + 0.15 * field;
            // Catchments and dry divides are wider than a stand of trees.
            // Work in two oblique frames so the broad habitats do not echo the
            // small patch grid. Coordinates in gas_draw mirror this transform.
            let wood = pine && s.layers() >= render::ground_survey::RETURN_LAYERS;
            let terrain = if wood {
                let strand = patch((4*x+3*z).div_euclid(5), (4*z-3*x).div_euclid(9), 1730, [67, 25]);
                let ravine = patch((5*x-12*z).div_euclid(13), (12*x+5*z).div_euclid(13), 880, [23, 55]);
                0.62*strand + 0.38*ravine
            } else {
                mixture
            };
            let habitat = if wood {
                0.58*terrain + 0.19*basin + 0.17*group + 0.06*field
            } else {
                mixture
            };
            let cover = if pine {
                // The interior of a grove can close, while a few loose
                // stands survive at its edge. Avoid rows on the open flats.
                let shoulder = (distance / 500.).min(1.);
                let penumbra = (0.32 + field * 1.18).min(1.);
                let share = if wood {
                    (habitat - 0.482) * 6.71
                } else {
                    (mixture - 0.498) * 5.2
                };
                share.clamp(0., 0.94) * penumbra * shoulder
            } else {
                let turf = s.filtered(
                    (2 * u - x).clamp(0, w - 1),
                    (2 * v - z).clamp(0, d - 1),
                    2,
                    0,
                );
                let live = (1. - distance / 420.).max(0.);
                let mix = 0.32 * mixture + 0.68 * field;
                let chance =
                    0.62 * live * turf + (0.005 + (mix - 0.42).max(0.) * 1.14) * (1. - 0.5 * live);
                chance.min(0.84)
            };
            let runtime = s.layers() == render::ground_survey::LAYERS;
            let cover = if runtime && distance < 414. {
                let a = (u + (u - x).clamp(-96, 96)).clamp(0, w - 1);
                let b = (v + (v - z).clamp(-96, 96)).clamp(0, d - 1);
                let turf = s.filtered(a, b, 2, 0);
                let forest = s.filtered(a, b, 4, 0);
                verge_cover(cover, pine, distance, field, turf, forest)
            } else {
                cover
            };
            if r(8) > cover * fade {
                continue;
            }
            let Some((height, gradient)) = s.exterior_surface(x as f32 + 0.5, z as f32 + 0.5)
            else {
                continue;
            };
            let grade = Vec2::from_array(gradient);
            let slope = grade.length();
            let rocky = if pine {
                0.37 + r(12) * 0.46
            } else {
                0.51 + r(13) * 0.19
            };
            if slope > rocky {
                continue;
            }
            let moisture = (habitat + 0.16 * r(14) - 0.25 * slope - 0.12).clamp(0.08, 0.64);
            let size = if pine {
                // A hollow below the broad shoulders can sustain older conifers.
                let altitude = (height - 270.).max(0.);
                if altitude > 1650. + r(15) * 320. {
                    continue;
                }
                let grade_factor = (0.79 + 0.42 * moisture - 0.23 * slope).clamp(0.68, 1.065);
                // Neighbouring crowns share a growing season. Individual
                // saplings break up the canopy even in a mature hollow.
                let mature = if wood {
                    (0.41 + 2.57 * (habitat - 0.48) + 0.39 * (group - 0.5)
                        + 0.18 * (grade.x + grade.y) - 0.20 * slope).clamp(0., 1.)
                } else {
                    ((group - 0.36) * 1.66 + 0.29 * basin).clamp(0., 1.)
                };
                let age = r(6).powf(1.7 - 1.14 * mature);
                (18. + 49. * age + 11. * mature) * grade_factor
            } else {
                2.83 + 4.32 * r(7) + moisture * 1.31
            };
            place(Site {
                base: [x, height.round() as i32, z],
                seed,
                size,
                moisture,
                grade,
            });
        }
    }
}

impl Patches {
    pub(super) fn clear(&mut self, commands: &mut Commands) {
        for e in self.entities.drain(..) {
            commands.entity(e).despawn();
        }
        self.installed = None;
        self.light = None;
        self.visible = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync(
        &mut self,
        layer: Layer,
        gas: &GasInput,
        camera: &Query<&Projection, With<GasCamera>>,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        material: &Handle<grass::FoliageMaterial>,
        emit: impl Fn(&mut grass::TileGeometry, Site),
    ) {
        let Some(s) = gas.ground_survey.as_ref().filter(|s| s.exterior.is_some()) else {
            self.clear(commands);
            return;
        };
        let p = &gas.params;
        let enabled = p.world_quality.x > 0.5
            && p.survey_grid.x > 0.
            && p.look.y == 0.
            && p.section.truncate().length_squared() <= 0.5
            && matches!(camera.single(), Ok(Projection::Perspective(_) | Projection::Orthographic(_)));
        if self
            .installed
            .as_ref()
            .is_some_and(|old| !Arc::ptr_eq(old, s))
        {
            self.clear(commands);
        }
        if self.visible != enabled {
            self.visible = enabled;
            for &e in &self.entities {
                commands.entity(e).insert(if enabled {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
        if !enabled || self.installed.is_some() {
            return;
        }
        // The near shadow belt is already batched separately on horizon
        // surveys. On older surveys split only when rays need that geometry.
        let collect = layer == Layer::Trees && reflectors::collect_trees();
        let mut tiles = BTreeMap::<([i32; 2], bool, bool), grass::TileGeometry>::new();
        let tile = if layer == Layer::Trees { 1568 } else { 800 };
        let mut exposure = (layer == Layer::Trees).then(|| crown::Exposure::new(s)).flatten();
        sites(s, layer, |site| {
            if let Some(light) = &mut exposure {
                light.pine(s, site);
            }
            let [x, _, z] = site.base;
            let key = (
                [x.div_euclid(tile), z.div_euclid(tile)],
                casts_sun(s, layer, x, z),
                collect && in_tree_belt(s.size, x, z),
            );
            emit(tiles.entry(key).or_default(), site);
        });
        self.light = exposure.map(|light| light.finish(s.clone()));
        for ((_, casts, retain), mut geometry) in tiles {
            if !geometry.indices.is_empty() {
                if let Some(light) = &self.light {
                    crown::illuminate(light, &mut geometry);
                }
                let proof = if layer == Layer::Trees {
                    reflectors::forest_proof::CrownSet::capture(&geometry.positions, true)
                } else {
                    None
                };
                let mut entity = commands.spawn((
                    Mesh3d(meshes.add(fringe_mesh(geometry, retain))),
                    MeshMaterial3d(material.clone()),
                    Transform::IDENTITY,
                ));
                if let Some(proof) = proof { entity.insert(proof); }
                if retain {
                    entity.insert(reflectors::Secondary::Fringe);
                }
                if !casts {
                    entity.insert(bevy::light::NotShadowCaster);
                }
                self.entities.push(entity.id());
            }
        }
        self.installed = Some(s.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verge_follows_stands_without_a_line_of_brush_or_a_distant_change() {
        for field in [0., 0.25, 0.5, 0.75, 1.] {
            assert_eq!(verge_weight(0., field), 1.);
            assert_eq!(verge_weight(414., field), 0.);
            for pine in [true, false] {
                let mut prior = 1.;
                for away in 0..=414 {
                    let w = verge_weight(away as f32, field);
                    assert!(w <= prior && w >= 0.);
                    prior = w;
                    let cover = verge_cover(0.07, pine, away as f32, field, 0.9, 0.85);
                    assert!((0.0..=1.0).contains(&cover));
                }
                assert_eq!(verge_cover(0.07, pine, 414., field, 0.9, 0.85), 0.07);
                assert_eq!(verge_cover(0., pine, 33., field, 0., 0.), 0.);
            }
        }
        assert!(verge_cover(0.02, true, 56., 0.63, 0.4, 0.85) > 0.30);
    }

    #[test]
    fn runtime_verge_anchors_stay_outside_and_follow_the_same_triangles() {
        let map = modding::map_studio::plain(512, 48).unwrap();
        let s = render::auto_survey::landscape_with_suns(&map, render::auto_survey::STOCK_SUNS).unwrap();
        let [w, d] = s.size.map(|n| n as i32);
        for layer in [Layer::Trees, Layer::Brush] {
            let mut count = 0;
            sites(&s, layer, |site| {
                let [x, y, z] = site.base;
                let distance = ((x-x.clamp(0, w-1)) as f32).hypot((z-z.clamp(0, d-1)) as f32);
                assert!(distance >= if layer == Layer::Trees { 29. } else { 5. });
                let (height, grade) = s.exterior_surface(x as f32 + 0.5, z as f32 + 0.5).unwrap();
                assert_eq!(height.round() as i32, y);
                assert_eq!(Vec2::from_array(grade), site.grade);
                count += 1;
            });
            assert!(count > 0);
        }
    }

    #[test]
    fn ray_belt_reuses_the_same_lit_sheet_and_stops_at_the_sun_boundary() {
        use bevy::asset::RenderAssetUsages;
        let size = [10_000, 10_000];
        for (x, z) in [(-1280, 23), (10_004, 10_003), (2, 10_001), (11_280, 0)] {
            assert!(in_tree_belt(size, x, z));
        }
        for (x, z) in [(-1280, -1), (0, 0), (2, 2), (11_281, 0)] {
            assert!(!in_tree_belt(size, x, z));
        }
        for retain in [false, true] {
            let mut g = grass::TileGeometry::default();
            g.positions.extend([[-4., 0., 0.], [-3., 0., 0.], [-4., 6., 0.]]);
            g.colors.extend([[0.2, 0.4, 0.1, 1.]; 3]);
            g.normals.extend([[0., 1., 0.]; 3]);
            g.uvs.extend([[0., 0.], [1., 0.], [0., 1.]]);
            g.indices.extend([0, 1, 2]);
            let mesh = fringe_mesh(g, retain);
            assert_eq!(mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD), retain);
            assert!(mesh.asset_usage.contains(RenderAssetUsages::RENDER_WORLD));
            assert_eq!(mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap().len(), 3);
            assert_eq!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).unwrap().len(), 3);
            assert_eq!(mesh.indices().unwrap().len(), 3);
        }
    }

    #[test]
    fn neighbouring_groves_follow_the_raster_and_stay_out_of_play() {
        let map = world_quality::built_in();
        assert!(map.exterior.is_some());
        let [w, d] = map.size.map(|v| v as i32);
        for layer in [Layer::Trees, Layer::Brush] {
            let one = || {
                let mut roots = Vec::new();
                sites(map, layer, |site| {
                    let [x, y, z] = site.base;
                    assert!(x < 0 || x >= w || z < 0 || z >= d);
                    let h = map
                        .exterior_surface(x as f32 + 0.5, z as f32 + 0.5)
                        .unwrap()
                        .0;
                    assert!((h - y as f32).abs() <= 0.501);
                    assert!(site.grade.length() <= 0.85);
                    assert!((0.08..=0.64).contains(&site.moisture));
                    assert!(site.size > 0. && site.size < 85.);
                    roots.push((x, z, site.seed));
                });
                roots
            };
            let roots = one();
            assert_eq!(roots, one());
            let casters = roots.iter().filter(|&&(x, z, _)| casts_sun(map, layer, x, z)).count();
            if layer == Layer::Trees {
                assert!(casters > 0 && 5 * casters < roots.len(), "near trees {casters} / {}", roots.len());
                assert!(casts_sun(map, layer, -NEAR_PINE_BELT, 10));
                assert!(!casts_sun(map, layer, -NEAR_PINE_BELT, -1));
                assert!(!casts_sun(map, layer, 3, 5));
            } else {
                assert_eq!(casters, 0);
            }
            println!("{layer:?} sun casters {casters} of {}", roots.len());
            let mut corners = [0; 4];
            for &(x, z, _) in &roots {
                let bank = if x < 0 {
                    0
                } else if x >= w {
                    1
                } else if z < 0 {
                    2
                } else {
                    3
                };
                corners[bank] += 1;
            }
            println!(
                "{layer:?} across the boundary: {} sites, {corners:?}",
                roots.len()
            );
            assert!((1000..110000).contains(&roots.len()));
            assert!(corners.iter().all(|n| *n > 100));
        }
    }

    #[test]
    fn fringe_cross_cards_carry_not_shadow_caster_and_activate_on_modern_quality() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<grass::FoliageMaterial>>();

        let mat = app
            .world_mut()
            .resource_mut::<Assets<grass::FoliageMaterial>>()
            .add(grass::FoliageMaterial::default());
        app.world_mut().spawn((
            GasCamera,
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));

        let mut gas = GasInput::default();
        gas.ground_survey = Some(Arc::clone(world_quality::built_in()));
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 1.0; // non-PG modern map quality
        gas.params.survey_grid.x = 1.0 / 10_000.0;

        #[derive(Resource)]
        struct Probe {
            patches: Patches,
            mat: Handle<grass::FoliageMaterial>,
        }
        app.insert_resource(gas);
        app.insert_resource(Probe {
            patches: Patches::default(),
            mat,
        });
        app.add_systems(
            Update,
            |mut commands: Commands,
             gas: Res<GasInput>,
             camera: Query<&Projection, With<GasCamera>>,
             mut probe: ResMut<Probe>,
             mut meshes: ResMut<Assets<Mesh>>| {
                let mat = probe.mat.clone();
                probe
                    .patches
                    .sync(Layer::Brush, &gas, &camera, &mut commands, &mut meshes, &mat, |geo, site| {
                        let base = Vec3::from_array(site.base.map(|c| c as f32));
                        let j = geo.positions.len() as u32;
                        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (1.0, 2.0), (-1.0, 2.0)] {
                            geo.positions.push((base + Vec3::new(dx, dy, 0.0)).to_array());
                            geo.normals.push([0.0, 1.0, 0.0]);
                            geo.colors.push([0.5, 0.6, 0.3, 1.0]);
                            geo.uvs.push([0.5, if dy > 0.0 { 0.0 } else { 1.0 }]);
                        }
                        geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
                    });
            },
        );
        app.update();

        let world = app.world_mut();
        let mut q = world.query::<(&Mesh3d, Has<bevy::light::NotShadowCaster>)>();
        let mut count = 0usize;
        for (_, not_shadow) in q.iter(world) {
            assert!(not_shadow, "range_fringes cross-card must carry NotShadowCaster");
            count += 1;
        }
        assert!(count > 0, "expected spawned exterior fringe tiles");
    }
}
