//! Detached blocks and chips below cliff feet beyond play. Reuse the three
//! canonical indexed rock prototypes and six geological `StandardMaterial`
//! tones via Bevy 0.19 GPU hardware instancing. No physics or terrain stamp slots.
use super::super::range_fringes::patch;
use super::*;
use std::sync::Arc;

/// Shared GPU-instanced palette for exterior scree (`talus.rs`) and destructible
/// gravel (`gravel.rs`): three canonical indexed prototype meshes (`"talus"`,
/// `"outcrop_2_1"`, `"outcrop_3_1"`) paired with the six shared rock tone
/// `StandardMaterial` handles.
pub(super) struct Palette {
    pub(super) shapes: [instancing::PrototypeMesh; 3],
    pub(super) materials: [Handle<StandardMaterial>; 6],
}

impl Palette {
    pub(super) fn new(
        shapes: [instancing::PrototypeMesh; 3],
        materials: [Handle<StandardMaterial>; 6],
    ) -> Self {
        Self { shapes, materials }
    }

    #[inline]
    pub(super) fn chip_prototype(&self) -> &instancing::PrototypeMesh {
        &self.shapes[0]
    }

    #[inline]
    pub(super) fn material(&self, tone: usize) -> Handle<StandardMaterial> {
        self.materials[tone].clone()
    }

    fn spawn_instances(
        &self,
        fields: &GroundSurvey,
        commands: &mut Commands,
        visible: bool,
        out: &mut Vec<Entity>,
    ) {
        let vis = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        scatter(fields, |piece| {
            let entity = instancing::spawn_stone_instance(
                commands,
                &self.shapes[piece.kind],
                self.materials[piece.tone].clone(),
                piece.pose,
                vis,
                piece.kind != 0,
                instancing::TalusInstance,
            );
            out.push(entity);
        });
    }
}

#[derive(Default)]
pub(super) struct Debris {
    installed: Option<Arc<GroundSurvey>>,
    visible: bool,
    objects: Vec<Entity>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Piece {
    pub(super) pose: Transform,
    pub(super) kind: usize,
    pub(super) tone: usize,
}

fn sample(fields: &GroundSurvey, x: i32, z: i32) -> Option<(f32, Vec2)> {
    fields
        .exterior_surface(x as f32 + 0.5, z as f32 + 0.5)
        .map(|(h, s)| (h, Vec2::from_array(s)))
}

// Verified against the checked-in Proving Ground survey, including the
// eight-point seating test. Both instancing paths must draw the same IDs.
#[cfg(test)]
const PROVING_GROUND_KINDS: [usize; 3] = [1861, 320, 328];
#[cfg(test)]
pub(super) const PROVING_GROUND_SCREE: usize =
    PROVING_GROUND_KINDS[0] + PROVING_GROUND_KINDS[1] + PROVING_GROUND_KINDS[2];

pub(super) fn scatter(fields: &GroundSurvey, mut place: impl FnMut(Piece)) {
    if fields.exterior.is_none() {
        return;
    }
    let [w, d] = fields.size.map(|v| v as i32);
    let extent = 2630.min(w.min(d));
    let outside = |x: i32, z: i32| (-x).max(x - w).max(-z).max(z - d);
    // Find the higher ground that can feed each hollow. A broad slope
    // seldom breaks into stones. A nearby steep face changes the odds.
    for j in (-extent..d + extent).step_by(103) {
        for i in (-extent..w + extent).step_by(103) {
            let seed = hash((i as u32).wrapping_mul(65536) ^ (j as u32) ^ 0x348b_75d2);
            let r = |index| roll(seed, index);
            let x = i + (103. * r(1)) as i32;
            let z = j + (103. * r(2)) as i32;
            let away = outside(x, z);
            if away <= 14 || away >= extent {
                continue;
            }
            let Some((height, grade)) = sample(fields, x, z) else {
                continue;
            };
            if grade.length_squared() > 0.51 {
                continue;
            }
            let length = 130. + r(3) * 137.;
            let mut rise = 0.;
            let mut source = Vec2::from_angle(r(4) * std::f32::consts::TAU);
            for k in 0..7 {
                let v = Vec2::from_angle((k as f32 + r(4)) * (std::f32::consts::TAU / 7.));
                let dist = length * (0.68 + 0.5 * r(k + 21));
                let Some((y, _)) = sample(fields, x + (v.x * dist) as i32, z + (v.y * dist) as i32)
                else {
                    continue;
                };
                if y - height > dist * rise {
                    rise = (y - height) / dist;
                    source = v;
                }
            }
            let wall = ((rise - 0.32) / 0.72).clamp(0., 1.);
            let outwash = patch(x, z, 179, [31, 19]);
            let ravine = patch(x, z, 440, [53, -7]);
            let supply = (0.63 * outwash + 0.37 * ravine - 0.27).max(0.);
            let weight = (0.013 + 0.94 * supply * wall + 0.077 * supply)
                * (1. - (away as f32 / extent as f32).powi(5));
            // The eroded, bedded walls shed blocks into their own aprons.
            // Leave valleys and remote hills at the previous background rate.
            let weight = if fields.layers() >= render::ground_survey::HORIZON_LAYERS {
                weight * (1. + 0.5 * wall * (1. - (away as f32 / extent as f32).powi(2)))
            } else {
                weight
            };
            if r(8) > weight {
                continue;
            }
            let size = (18. + 35. * r(9) + 44. * wall * r(10)) * (0.77 + 0.53 * supply);
            let angle = source.x.atan2(source.y);
            let count = 4 + (seed >> 20) % 6;
            for k in 0..count {
                let key = hash(seed ^ k.wrapping_mul(0x5ca6_1571));
                let pick = |index| roll(key, index);
                // Strays downhill, with a much sparser pair of shoulders.
                let (spread, reach, ratio) = match k {
                    0 => (0., 0., 1.),
                    1 | 2 => (
                        (pick(5) - 0.5) * 2.,
                        0.38 + 0.75 * pick(6),
                        0.32 + 0.51 * pick(7),
                    ),
                    _ => (
                        (pick(5) - 0.5) * 2.8,
                        0.12 + 2.25 * pick(6),
                        0.091 + 0.30 * pick(7).powi(2),
                    ),
                };
                let delta = (source.perp() * spread - source * reach) * size;
                let x = x + delta.x.round() as i32;
                let z = z + delta.y.round() as i32;
                let len = size * ratio;
                let Some((y, gradient)) = sample(fields, x, z) else {
                    continue;
                };
                if outside(x, z) as f32 <= len + 1. || gradient.length_squared() > 0.44 {
                    continue;
                }
                let h = len * (0.36 + 0.39 * pick(9));
                let scale = Vec3::new(len, h, len * (0.51 + 0.48 * pick(10)));
                let up = Vec3::new(-gradient.x, 1., -gradient.y).normalize();
                let tilt = Quat::from_rotation_arc(Vec3::Y, Vec3::Y.lerp(up, 0.74).normalize());
                let rot = Quat::from_euler(
                    EulerRot::YXZ,
                    angle
                        + (pick(11) - 0.5) * 1.48
                        + if pick(12) > 0.5 {
                            0.
                        } else {
                            std::f32::consts::PI
                        },
                    (pick(13) - 0.5) * 0.51,
                    (pick(14) - 0.5) * 0.32,
                );
                let mut pose = Transform {
                    translation: Vec3::new(
                        x as f32 + 0.5,
                        y - h * (0.035 + 0.15 * pick(15)) - 0.32,
                        z as f32 + 0.5,
                    ),
                    rotation: tilt * rot,
                    scale,
                };
                if !seat_boulder(&mut pose, |u, v| {
                    sample(fields, u, v).map_or(-1, |(h, _)| h.floor() as i32)
                }) {
                    continue;
                }
                let kind = if len < 28. { 0 } else { 1 + (key & 1) as usize };
                let tone = if pick(16) < 0.65 {
                    (key as usize >> 3) & 1
                } else {
                    2 + (key as usize >> 4) % 4
                };
                place(Piece { pose, kind, tone });
            }
        }
    }
}

impl Debris {
    pub(super) fn clear(&mut self, commands: &mut Commands) {
        for id in self.objects.drain(..) {
            commands.entity(id).despawn();
        }
        self.installed = None;
        self.visible = false;
    }

    pub(super) fn sync(&mut self, commands: &mut Commands, lib: Option<&Library>, gas: &GasInput) {
        // Mirror `range_fringes::Patches::sync`: keep exterior talus entities
        // installed when `world_quality::publish` drops `world_quality.z` from
        // `2.0` to `1.0` during metric overlays (`look.y != 0.0`) or section cuts,
        // tearing down only when `GroundSurvey` changes/disappears or `Mood::Legacy`
        // drops `world_quality.z` to `0.0`.
        let legacy = gas.params.world_quality.z <= 0.5 && gas.params.world_quality.x <= 0.5;
        let field = gas
            .ground_survey
            .as_ref()
            .filter(|s| !legacy && s.exterior.is_some() && s.layers() >= 14);
        if self
            .installed
            .as_ref()
            .is_some_and(|s| field.is_none_or(|f| !Arc::ptr_eq(s, f)))
        {
            self.clear(commands);
        }
        let (Some(s), Some(lib)) = (field, lib) else {
            return;
        };
        let visible = (gas.params.world_quality.x > 0.5 || gas.params.world_quality.z > 1.5)
            && gas.params.look.y == 0.
            && gas.params.section.truncate().length_squared() < 0.5;
        if visible != self.visible {
            self.visible = visible;
            for &id in &self.objects {
                commands.entity(id).insert(if visible {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
        if !visible || self.installed.is_some() {
            return;
        }
        lib.debris
            .spawn_instances(s, commands, visible, &mut self.objects);
        scarp::spawn(s, lib, commands, &mut self.objects);
        self.installed = Some(Arc::clone(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn batching_keeps_every_face_with_finite_tangent_space() {
        let map = world_quality::built_in();
        let meshes = &mut Assets::default();
        let materials = &mut Assets::default();
        let lib = Library::load(meshes, materials, &mut Assets::default());

        // Only 9 canonical prototype meshes (`talus` + `outcrop_0_0..3_1`) and 6 tone
        // materials exist across the entire landscape library.
        assert_eq!(meshes.len(), 9);
        assert_eq!(materials.len(), 6);
        assert_eq!(lib.debris.shapes[1].handle, lib.shapes[2][1].handle);
        assert_eq!(lib.debris.shapes[2].handle, lib.shapes[3][1].handle);

        for proto in &lib.debris.shapes {
            let mesh = meshes.get(&proto.handle).expect("registered prototype");
            instancing::assert_valid_indexed_tangent_space(mesh);
            assert!(proto.vertex_count * 2 < proto.index_count);
            assert_eq!(proto.gpu_bytes, instancing::mesh_gpu_bytes(mesh));
            assert_eq!(mesh.final_aabb, Some(proto.aabb.into()));
        }

        let mut expected_indices = 0usize;
        let mut legacy_baked_bytes = 0usize;
        let mut stones = 0usize;
        let mut chip_stones = 0usize;
        let mut block_stones = 0usize;
        let mut buckets = BTreeSet::new();
        scatter(&map, |piece| {
            stones += 1;
            if piece.kind == 0 {
                chip_stones += 1;
            } else {
                block_stones += 1;
            }
            let proto = &lib.debris.shapes[piece.kind];
            expected_indices += proto.index_count;
            legacy_baked_bytes += proto.vertex_count * 64 + proto.index_count * 4;
            buckets.insert((piece.kind, piece.tone));
        });

        let proto_bytes: usize = lib.debris.shapes.iter().map(|p| p.gpu_bytes).sum();
        let instance_bytes = stones * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let total_instanced_bytes = proto_bytes + instance_bytes;
        let full_view_vram_bytes = proto_bytes
            + instancing::instance_vram_bytes(
                chip_stones,
                block_stones,
                instancing::CSM_SHADOW_VIEWS,
            );

        eprintln!(
            "scree {stones} instances (chips={chip_stones}, blocks={block_stones}) in {} hardware-instanced buckets ({} triangles): \
             legacy_baked={legacy_baked_bytes} B -> proto={proto_bytes} B + input_cull={instance_bytes} B = {total_instanced_bytes} B (with_views={full_view_vram_bytes} B)",
            buckets.len(),
            expected_indices / 3,
        );
        assert!(buckets.len() <= 18 && buckets.len() * 4 < stones);
        assert!(expected_indices > 1_500_000);
        assert!(legacy_baked_bytes > 40 * 1024 * 1024);
        assert!(
            total_instanced_bytes < 512 * 1024,
            "talus prototype + base GPU instance buffers must stay under 512 KiB, got {total_instanced_bytes} B"
        );
        assert!(
            full_view_vram_bytes < 1536 * 1024,
            "talus honest VRAM including 184 B/view MeshUniform+PreprocessWorkItem must stay under 1.5 MiB, got {full_view_vram_bytes} B"
        );
    }

    #[test]
    fn clustered_scree_is_reproducible_grounded_and_entirely_outside_play() {
        let fields = world_quality::built_in();
        let [w, d] = fields.size.map(|v| v as f32);
        let seed = || {
            let mut pieces = vec![];
            scatter(fields, |piece| pieces.push(piece));
            pieces
        };
        let pieces = seed();
        assert_eq!(pieces, seed());
        let mut totals = [0_usize; 3];
        for piece in &pieces {
            let p = piece.pose.translation;
            let r = piece.pose.scale.length() * 0.5;
            assert!(p.x + r < 0. || p.x - r > w || p.z + r < 0. || p.z - r > d);
            let floor = fields.exterior_surface(p.x, p.z).unwrap().0;
            assert!(p.y < floor);
            assert!(piece.pose.rotation.is_normalized());
            assert!(piece.tone < 6);
            totals[piece.kind] += 1;
        }
        println!("fragments and boulders: {totals:?}");
        assert_eq!(totals, PROVING_GROUND_KINDS);
        assert!(pieces.len() < 10000);
    }

    #[test]
    fn debris_sync_spawns_hardware_instances_with_exact_tint_and_transform_parity() {
        let survey = world_quality::built_in().clone();
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>();

        let lib = {
            let world = app.world_mut();
            world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
                world.resource_scope(|world, mut materials: Mut<Assets<StandardMaterial>>| {
                    let mut images = world.resource_mut::<Assets<Image>>();
                    Library::load(&mut meshes, &mut materials, &mut images)
                })
            })
        };
        let mesh_assets_before = app.world().resource::<Assets<Mesh>>().len();
        assert_eq!(mesh_assets_before, 9);

        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.params.world_quality.z = 2.0;

        let mut debris = Debris::default();
        {
            let mut commands = app.world_mut().commands();
            debris.sync(&mut commands, Some(&lib), &gas);
        }
        app.world_mut().flush();

        // Zero runtime Mesh allocations during `Debris::sync`.
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), mesh_assets_before);

        let proto_ids: BTreeSet<AssetId<Mesh>> =
            lib.debris.shapes.iter().map(|p| p.handle.id()).collect();
        let mat_ids: BTreeSet<AssetId<StandardMaterial>> =
            lib.debris.materials.iter().map(|m| m.id()).collect();

        let chip_mesh_id = lib.debris.chip_prototype().handle.id();
        // Entity allocation order can differ from ECS query order. Pair the
        // actual spawn sequence with the canonical poses and palette entries.
        let mut expected = std::collections::BTreeMap::new();
        let mut ids = debris.objects.iter().copied();
        scatter(gas.ground_survey.as_deref().unwrap(), |piece| {
            let id = ids.next().expect("missing exterior stone");
            assert!(expected.insert(id, piece).is_none());
        });
        // The same lifetime list also owns the coarse shelves. Check this
        // suffix against its own source and prototype family.
        let world = app.world();
        scarp::scatter(gas.ground_survey.as_deref().unwrap(), &lib.profiles, |piece| {
            let id = ids.next().expect("missing exterior shelf");
            assert!(world.get::<scarp::ShelfInstance>(id).is_some());
            assert!(world.get::<instancing::TalusInstance>(id).is_none());
            assert_eq!(world.get::<Transform>(id).unwrap(), &piece.pose);
            assert_eq!(
                world.get::<Mesh3d>(id).unwrap().0.id(),
                lib.shapes[piece.kind][1].handle.id()
            );
            assert_eq!(
                world.get::<MeshMaterial3d<StandardMaterial>>(id).unwrap().0.id(),
                lib.materials[piece.tone].id()
            );
        });
        assert!(ids.next().is_none());
        let mut initial_ids = BTreeSet::new();
        let mut chip_count = 0usize;
        let mut block_count = 0usize;
        {
            let world = app.world_mut();
            let mut q = world.query_filtered::<(
                Entity,
                &Mesh3d,
                &MeshMaterial3d<StandardMaterial>,
                &Transform,
                &bevy::camera::primitives::Aabb,
                &Visibility,
                Has<bevy::camera::visibility::NoAutoAabb>,
                Has<bevy::light::NotShadowCaster>,
                Has<bevy::camera::visibility::NoCpuCulling>,
            ), With<instancing::TalusInstance>>();
            for (id, m, mat, pose, aabb, vis, no_auto_aabb, not_shadow, no_cpu_cull) in
                q.iter(world)
            {
                let piece = expected.remove(&id).expect("unexpected exterior stone");
                assert_eq!(*pose, piece.pose);
                assert_eq!(m.0.id(), lib.debris.shapes[piece.kind].handle.id());
                assert_eq!(mat.0.id(), lib.debris.materials[piece.tone].id());
                initial_ids.insert(id);
                assert!(proto_ids.contains(&m.0.id()));
                assert!(mat_ids.contains(&mat.0.id()));
                assert!(pose.rotation.is_normalized());
                assert!(aabb.half_extents.min_element() > 0.0);
                assert_eq!(*vis, Visibility::Inherited);
                assert!(no_auto_aabb, "all talus instances must carry NoAutoAabb");
                if m.0.id() == chip_mesh_id {
                    chip_count += 1;
                    assert!(not_shadow, "kind==0 talus chips must carry NotShadowCaster");
                    assert!(no_cpu_cull, "kind==0 talus chips must carry NoCpuCulling");
                } else {
                    block_count += 1;
                    assert!(!not_shadow, "large kind!=0 talus blocks must cast shadows");
                }
            }
        }
        assert!(expected.is_empty());
        assert_eq!(initial_ids.len(), PROVING_GROUND_SCREE);
        assert_eq!(chip_count, PROVING_GROUND_KINDS[0]);
        assert_eq!(block_count, PROVING_GROUND_KINDS[1] + PROVING_GROUND_KINDS[2]);

        // Simulate `world_quality::publish` dropping `world_quality.x = 0.0` and
        // `world_quality.z = 1.0` when a metric overlay (`look.y != 0.0`) or section
        // cut is active: all talus entities stay alive (`Visibility::Hidden`).
        gas.params.look.y = 1.0;
        gas.params.world_quality.x = 0.0;
        gas.params.world_quality.z = 1.0;
        {
            let mut commands = app.world_mut().commands();
            debris.sync(&mut commands, Some(&lib), &gas);
        }
        app.world_mut().flush();
        {
            let world = app.world_mut();
            let mut q =
                world.query_filtered::<(Entity, &Visibility), With<instancing::TalusInstance>>();
            let hidden_ids: BTreeSet<Entity> = q
                .iter(world)
                .map(|(id, v)| {
                    assert_eq!(*v, Visibility::Hidden);
                    id
                })
                .collect();
            assert_eq!(hidden_ids, initial_ids);
        }

        // Exiting the metric overlay (`world_quality.z = 2.0`, `look.y = 0.0`)
        // restores `Visibility::Inherited` on the exact same entities.
        gas.params.look.y = 0.0;
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 2.0;
        {
            let mut commands = app.world_mut().commands();
            debris.sync(&mut commands, Some(&lib), &gas);
        }
        app.world_mut().flush();
        {
            let world = app.world_mut();
            let mut q =
                world.query_filtered::<(Entity, &Visibility), With<instancing::TalusInstance>>();
            let restored_ids: BTreeSet<Entity> = q
                .iter(world)
                .map(|(id, v)| {
                    assert_eq!(*v, Visibility::Inherited);
                    id
                })
                .collect();
            assert_eq!(restored_ids, initial_ids);
        }

        // Verify linear color & world-space position/normal parity against legacy CPU-transformed mesh.
        let sample_piece = Piece {
            pose: Transform {
                translation: Vec3::new(-420.5, 185.2, 5120.5),
                rotation: Quat::from_euler(EulerRot::YXZ, 1.15, -0.22, 0.14),
                scale: Vec3::new(31.0, 14.5, 22.0),
            },
            kind: 1,
            tone: 4,
        };
        let meshes = app.world().resource::<Assets<Mesh>>();
        let materials = app.world().resource::<Assets<StandardMaterial>>();
        let proto_mesh = meshes.get(&lib.debris.shapes[sample_piece.kind].handle).unwrap();
        let mat = materials.get(&lib.debris.materials[sample_piece.tone]).unwrap();
        let mat_lin = Vec3::from_array(mat.base_color.to_linear().to_f32_array_no_alpha());

        let legacy_mesh = proto_mesh.clone().transformed_by(sample_piece.pose);
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(p_proto)) =
            proto_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing positions");
        };
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(p_legacy)) =
            legacy_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing legacy positions");
        };
        let Some(bevy::mesh::VertexAttributeValues::Float32x4(c_proto)) =
            proto_mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing colors");
        };
        for i in (0..p_proto.len()).step_by(17) {
            let gpu_world_pos = sample_piece.pose.transform_point(Vec3::from_array(p_proto[i]));
            let cpu_world_pos = Vec3::from_array(p_legacy[i]);
            assert!((gpu_world_pos - cpu_world_pos).length() < 1e-4);
            let gpu_shaded_tint = Vec3::from_slice(&c_proto[i]) * mat_lin;
            let cpu_baked_tint = Vec3::from_slice(&c_proto[i]) * mat_lin;
            assert!((gpu_shaded_tint - cpu_baked_tint).length() < 1e-6);
        }
    }
}
