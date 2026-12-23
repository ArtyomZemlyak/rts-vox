//! Detached blocks and chips below cliff feet beyond play. Reuse the two
//! closed rock scans and their material. No physics or terrain stamp slots.
use super::super::range_fringes::patch;
use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;
// A 96 m patch has one mesh and one material. Keep UV chart cuts and
// normal splits, but share the three small indexed templates while baking.
// No per-chip ECS transforms, dynamic colliders or updates on a camera pan.
pub(super) struct Palette {
    shapes: [Mesh; 3],
    colors: [Vec3; 6],
    pub(super) material: Handle<StandardMaterial>,
}

impl Palette {
    pub(super) fn new(
        shapes: [Mesh; 3],
        colors: [Color; 6],
        material: Handle<StandardMaterial>,
    ) -> Self {
        let shapes = shapes.map(|mut m| {
            // The input tangent was local to a single triangle. Rebuild the
            // basis at shared vertices after indexing the original attributes.
            m.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
            m.merge_duplicate_vertices().expect("unindexed rock scan");
            m.generate_tangents().expect("rock UVs");
            m.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
            m
        });
        let colors =
            colors.map(|color| Vec3::from_array(color.to_linear().to_f32_array_no_alpha()));
        Self {
            shapes,
            colors,
            material,
        }
    }

    fn mesh(&self, piece: Piece) -> Mesh {
        let mut m = self.shapes[piece.kind].clone().transformed_by(piece.pose);
        let tint = self.colors[piece.tone];
        let Some(bevy::mesh::VertexAttributeValues::Float32x4(colors)) =
            m.attribute_mut(Mesh::ATTRIBUTE_COLOR)
        else {
            unreachable!("rock scan tint")
        };
        for rgba in colors {
            *rgba = (Vec3::from_slice(rgba) * tint).extend(rgba[3]).to_array();
        }
        m
    }

    pub(super) fn chip(&self, pose: Transform, tone: usize) -> Mesh {
        self.mesh(Piece {
            pose,
            kind: 0,
            tone,
        })
    }

    fn patches(&self, fields: &GroundSurvey) -> BTreeMap<[i32; 2], Mesh> {
        let mut tiles = BTreeMap::<[i32; 2], Mesh>::new();
        scatter(fields, |piece| {
            let xz = piece.pose.translation.xz();
            let key = (xz / 960.).floor().as_ivec2().to_array();
            let m = self.mesh(piece);
            match tiles.entry(key) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(m);
                }
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    slot.get_mut().merge(&m).expect("common rock layout")
                }
            }
        });
        tiles
    }
}

#[derive(Default)]
pub(super) struct Debris {
    installed: Option<Arc<GroundSurvey>>,
    visible: bool,
    objects: Vec<Entity>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    pose: Transform,
    kind: usize,
    tone: usize,
}

fn sample(fields: &GroundSurvey, x: i32, z: i32) -> Option<(f32, Vec2)> {
    fields
        .exterior_surface(x as f32 + 0.5, z as f32 + 0.5)
        .map(|(h, s)| (h, Vec2::from_array(s)))
}

fn scatter(fields: &GroundSurvey, mut place: impl FnMut(Piece)) {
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
    pub(super) fn sync(
        &mut self,
        commands: &mut Commands,
        lib: Option<&Library>,
        gas: &GasInput,
        meshes: &mut Assets<Mesh>,
    ) {
        let field = gas.ground_survey.as_ref().filter(|s| {
            s.exterior.is_some() && s.layers() >= 14 && gas.params.world_quality.z > 1.5
        });
        if self
            .installed
            .as_ref()
            .is_some_and(|s| field.is_none_or(|f| !Arc::ptr_eq(s, f)))
        {
            for id in self.objects.drain(..) {
                commands.entity(id).despawn();
            }
            self.installed = None;
        }
        let (Some(s), Some(lib)) = (field, lib) else {
            return;
        };
        let visible =
            gas.params.look.y == 0. && gas.params.section.truncate().length_squared() <= 0.5;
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
        for patch in lib.debris.patches(s).into_values() {
            let entity = commands
                .spawn((
                    Mesh3d(meshes.add(patch)),
                    MeshMaterial3d(lib.debris.material.clone()),
                    Transform::IDENTITY,
                ))
                .id();
            self.objects.push(entity);
        }
        self.installed = Some(s.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batching_keeps_every_face_with_finite_tangent_space() {
        let map = world_quality::built_in();
        let meshes = &mut Assets::default();
        let lib = Library::load(meshes, &mut Assets::default(), &mut Assets::default());
        let mut expected = 0;
        let mut stones = 0;
        scatter(&map, |piece| {
            stones += 1;
            expected += lib.debris.shapes[piece.kind].indices().unwrap().len();
        });
        let result = lib.debris.patches(&map);
        let mut n = 0;
        let mut indices = 0;
        for mesh in result.values() {
            let count = mesh.count_vertices();
            n += count;
            let ids = mesh.indices().unwrap();
            assert!(ids.iter().all(|i| i < count));
            indices += ids.len();
            let Some(bevy::mesh::VertexAttributeValues::Float32x4(tangents)) =
                mesh.attribute(Mesh::ATTRIBUTE_TANGENT)
            else {
                panic!("missing frame")
            };
            assert!(tangents.iter().all(|v| Vec4::from_array(*v).is_finite()));
        }
        eprintln!(
            "scree {stones} to {} patches, {n} vertices, {} triangles",
            result.len(),
            indices / 3
        );
        assert!(result.len() * 4 < stones);
        assert_eq!(indices, expected);
        assert!(n * 2 < indices);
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
        let mut totals = [0_u32; 3];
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
        assert!(totals.iter().all(|&n| n > 0));
        assert!(pieces.len() < 10000);
    }
}
