use super::{CameraMarker, OVERLAY, Pair, Stage, VIEW_LAYERS, rig::Piece};
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::ecs::system::SystemParam;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
use serde::Deserialize;

#[derive(Clone, PartialEq, Deserialize)]
pub(super) struct Patch {
    origin_mm: [i32; 2],
    step_mm: i32,
    size: usize,
    floor_mm: Vec<i32>,
}

impl Patch {
    pub(super) fn valid(&self) -> bool {
        (2..=32).contains(&self.size)
            && (1..=2000).contains(&self.step_mm)
            && self.floor_mm.len() == self.size * self.size
    }

    fn mesh(&self) -> Mesh {
        let mut surface = Surface::default();
        let stride = self.step_mm as f32 * 0.001;
        let median = self.floor_mm[self.floor_mm.len() / 2] as f32;
        for z in 0..self.size {
            for x in 0..self.size {
                let here = self.floor_mm[z * self.size + x];
                let y = here as f32 * 0.001 - 0.009;
                let left = x as f32 * stride;
                let front = z as f32 * stride;
                let [a, b, c, d] = [
                    [left, y, front],
                    [left, y, front + stride],
                    [left + stride, y, front + stride],
                    [left + stride, y, front],
                ];
                let gain = ((here as f32 - median) * 0.00009).clamp(-0.055, 0.10);
                let edge = x.min(z).min(self.size - 1 - x).min(self.size - 1 - z);
                let fade = if edge == 0 { 0.052 } else { 0. };
                let checker = (x + z) % 2;
                let tint = gain - fade + checker as f32 * 0.011;
                surface.quad(
                    [a, b, c, d],
                    Color::srgb(0.17 + tint, 0.24 + tint, 0.26 + tint),
                );
                // Seal adjacent height samples with walls. The underlying
                // simulation and its voxel geometry stay untouched.
                for (edge, neighbor) in [
                    (
                        [d, c],
                        (x + 1 < self.size).then(|| self.floor_mm[z * self.size + x + 1]),
                    ),
                    (
                        [b, c],
                        (z + 1 < self.size).then(|| self.floor_mm[(z + 1) * self.size + x]),
                    ),
                ] {
                    if let Some(other) = neighbor {
                        if other != here {
                            surface.wall(edge, other as f32 * 0.001 - 0.009);
                        }
                    } else {
                        surface.wall(edge, y - 0.12);
                    }
                }
                if x == 0 {
                    surface.wall([a, b], y - 0.12);
                }
                if z == 0 {
                    surface.wall([a, d], y - 0.12);
                }
            }
        }
        surface.mesh()
    }
}

#[derive(Default)]
struct Surface {
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
}

impl Surface {
    fn quad(&mut self, corners: [[f32; 3]; 4], color: Color) {
        let ink = color.to_linear().to_f32_array();
        for i in [0, 1, 2, 0, 2, 3] {
            self.positions.push(corners[i]);
            self.colors.push(ink);
        }
    }

    fn wall(&mut self, [a, b]: [[f32; 3]; 2], y: f32) {
        let other = |[x, _, z]: [f32; 3]| [x, y, z];
        self.quad([a, b, other(b), other(a)], Color::srgb(0.092, 0.14, 0.16));
    }

    fn mesh(self) -> Mesh {
        let normals = vec![[0., 1., 0.]; self.positions.len()];
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::all())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
    }
}

#[derive(Component)]
struct Tile {
    side: usize,
    current: Option<(Patch, Handle<Mesh>)>,
    retired: Option<Handle<Mesh>>,
}

pub(super) fn spawn(world: &mut World) {
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            unlit: true,
            cull_mode: None,
            ..default()
        });
    for side in 0..2 {
        world.spawn((
            Tile {
                side,
                current: None,
                retired: None,
            },
            MeshMaterial3d(material.clone()),
            Transform::default(),
            Visibility::Hidden,
            if side == 0 {
                RenderLayers::from_layers(&[VIEW_LAYERS[0], VIEW_LAYERS[OVERLAY]])
            } else {
                RenderLayers::layer(VIEW_LAYERS[1])
            },
            NotShadowCaster,
            NotShadowReceiver,
            NoFrustumCulling,
        ));
    }
}

#[derive(SystemParam)]
pub(crate) struct DisplayTiles<'w, 's> {
    tiles: Query<
        'w,
        's,
        (
            Entity,
            &'static mut Tile,
            &'static mut Transform,
            &'static mut Visibility,
        ),
        (Without<CameraMarker>, Without<Piece>),
    >,
    meshes: ResMut<'w, Assets<Mesh>>,
    commands: Commands<'w, 's>,
}

impl DisplayTiles<'_, '_> {
    pub(super) fn show(&mut self, stage: &Stage, pair: Option<&Pair>) {
        for (entity, mut tile, mut transform, mut visibility) in &mut self.tiles {
            let sample = pair.and_then(|pair| {
                if !stage.terrain || (stage.overlay && tile.side == 1) {
                    return None;
                }
                let patch = pair.attempts[tile.side].at(stage.tick).terrain.as_ref()?;
                patch.valid().then_some((pair, patch))
            });
            let Some((pair, patch)) = sample else {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            };
            let shape_changed = tile.current.as_ref().is_none_or(|(previous, _)| {
                previous.size != patch.size
                    || previous.step_mm != patch.step_mm
                    || previous.floor_mm != patch.floor_mm
            });
            if shape_changed {
                // Meshes change vertex count at height boundaries. Submit a new
                // immutable asset instead of rewriting the active slab entry.
                let next = self.meshes.add(patch.mesh());
                self.commands.entity(entity).insert(Mesh3d(next.clone()));
                let previous = tile.current.replace((patch.clone(), next));
                tile.retired = previous.map(|(_, handle)| handle);
            }
            let [x, z] = patch.origin_mm;
            transform.set_if_neq(Transform::from_translation(
                pair.point([x as f32, 0., z as f32]),
            ));
            visibility.set_if_neq(Visibility::Visible);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn stepped_tiles_keep_sampled_heights_and_seal_height_changes() {
        let mut patch = Patch {
            origin_mm: [300, 600],
            step_mm: 400,
            size: 2,
            floor_mm: vec![700, 1100, 700, 700],
        };
        assert!(patch.valid());
        let mesh = patch.mesh();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing terrain positions")
        };
        assert_eq!(positions.len(), 84); // 4 tops, 8 exterior walls and 2 interior walls
        let [low, high] = [0.691, 1.091];
        assert!(positions[24..].iter().any(|p| (p[1] - low).abs() < 0.001));
        assert!(positions.iter().any(|p| (p[1] - high).abs() < 0.001));
        patch.floor_mm.pop();
        assert!(!patch.valid());
    }
}
