use super::{COLORS, CONTACT, CameraMarker, FootPhase, Frame, Pair, Stage, VIEW_LAYERS};
use crate::panel::theme;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::system::SystemParam;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;

const MAX_LEGS: usize = 8;

#[derive(Clone, Copy)]
enum LimbPart {
    Bearing,
    Hip,
    Thigh,
    Knee,
    Shin,
    Ankle,
}

#[derive(Clone, Copy)]
enum Part {
    Chassis,
    Cover,
    Front,
    Limb(usize, LimbPart),
}

#[derive(Component)]
pub(super) struct Piece {
    side: usize,
    part: Part,
}

#[derive(Resource)]
struct Materials {
    body: [Handle<StandardMaterial>; 2],
    cover: [Handle<StandardMaterial>; 2],
    bone: [Handle<StandardMaterial>; 2],
    joint: [Handle<StandardMaterial>; 2],
    dim: [Handle<StandardMaterial>; 2],
    contact: Handle<StandardMaterial>,
    pending: Handle<StandardMaterial>,
    lost: Handle<StandardMaterial>,
}

pub(super) fn spawn(world: &mut World) {
    let mut assets = world.resource_mut::<Assets<StandardMaterial>>();
    let mut material = |base_color| {
        assets.add(StandardMaterial {
            base_color,
            unlit: true,
            cull_mode: None,
            ..default()
        })
    };
    let colors = Materials {
        body: [Color::srgb(0.32, 0.58, 0.68), Color::srgb(0.73, 0.47, 0.29)].map(&mut material),
        cover: [Color::srgb(0.23, 0.39, 0.46), Color::srgb(0.55, 0.34, 0.23)].map(&mut material),
        bone: [Color::srgb(0.40, 0.71, 0.79), Color::srgb(0.86, 0.57, 0.34)].map(&mut material),
        joint: COLORS.map(&mut material),
        dim: [Color::srgb(0.16, 0.26, 0.30), Color::srgb(0.31, 0.23, 0.17)].map(&mut material),
        contact: material(CONTACT),
        pending: material(super::PENDING),
        lost: material(theme::DANGER_TEXT),
    };

    let mut meshes = world.resource_mut::<Assets<Mesh>>();
    let case = [
        Vec2::new(-0.34, -0.5),
        Vec2::new(0.34, -0.5),
        Vec2::new(0.5, -0.34),
        Vec2::new(0.5, 0.31),
        Vec2::new(0.28, 0.5),
        Vec2::new(-0.28, 0.5),
        Vec2::new(-0.5, 0.31),
        Vec2::new(-0.5, -0.34),
    ];
    let round = std::array::from_fn::<_, 8, _>(|index| {
        let a = (index as f32 + 0.5) * std::f32::consts::TAU / 8.;
        Vec2::new(a.cos(), a.sin()) * 0.5
    });
    let chassis = meshes.add(shell(
        &case,
        &[(-0.5, 0.73), (-0.28, 1.), (0.19, 1.), (0.5, 0.74)],
    ));
    let link = meshes.add(shell(
        &round,
        &[(-0.5, 0.72), (-0.34, 1.), (0.28, 0.84), (0.5, 0.66)],
    ));
    let joint = meshes.add(shell(
        &round,
        &[
            (-0.5, 0.25),
            (-0.24, 0.85),
            (0., 1.),
            (0.26, 0.85),
            (0.5, 0.25),
        ],
    ));

    for (side, layer) in VIEW_LAYERS.into_iter().take(2).enumerate() {
        let mut piece = |part, mesh: &Handle<Mesh>| {
            world.spawn((
                Piece { side, part },
                Mesh3d(mesh.clone()),
                MeshMaterial3d(colors.bone[side].clone()),
                RenderLayers::layer(layer),
                Transform::default(),
                Visibility::Hidden,
                NotShadowCaster,
                NotShadowReceiver,
            ));
        };
        piece(Part::Chassis, &chassis);
        piece(Part::Cover, &chassis);
        piece(Part::Front, &chassis);
        for id in 0..MAX_LEGS {
            for (part, mesh) in [
                (LimbPart::Bearing, &link),
                (LimbPart::Hip, &joint),
                (LimbPart::Thigh, &link),
                (LimbPart::Knee, &joint),
                (LimbPart::Shin, &link),
                (LimbPart::Ankle, &joint),
            ] {
                piece(Part::Limb(id, part), mesh);
            }
        }
    }
    world.insert_resource(colors);
}

fn shell(outline: &[Vec2], rings: &[(f32, f32)]) -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut colors = Vec::new();
    let mut triangle = |a: Vec3, b: Vec3, c: Vec3| {
        let normal = (b - a).cross(c - a).normalize_or_zero();
        // Fixed light in mesh space keeps the instructional rendering independent of the battle lights.
        let key = Vec3::new(-0.55, 0.72, 0.41);
        let value = (0.56 + normal.dot(key) * 0.36).clamp(0.23, 1.);
        positions.extend([a.to_array(), b.to_array(), c.to_array()]);
        normals.extend([normal.to_array(); 3]);
        colors.extend([[value, value, value, 1.]; 3]);
    };
    let point = |index: usize, (y, span): (f32, f32)| {
        let v = outline[index] * span;
        Vec3::new(v.x, y, v.y)
    };
    for (i, j) in (0..outline.len()).zip((0..outline.len()).cycle().skip(1)) {
        for levels in rings.windows(2) {
            let [a, b] = [point(i, levels[0]), point(j, levels[0])];
            let [c, d] = [point(j, levels[1]), point(i, levels[1])];
            triangle(a, d, c);
            triangle(a, c, b);
        }
        let first = rings[0];
        let last = rings[rings.len() - 1];
        triangle(Vec3::Y * first.0, point(i, first), point(j, first));
        triangle(Vec3::Y * last.0, point(j, last), point(i, last));
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::all())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

fn segment(from: Vec3, to: Vec3, thickness: f32) -> Option<Transform> {
    let delta = to - from;
    let length = delta.length();
    if !length.is_finite() || length < 0.001 {
        return None;
    }
    Some(
        Transform::from_translation((from + to) * 0.5)
            .with_rotation(Quat::from_rotation_arc(Vec3::Y, delta / length))
            .with_scale(Vec3::new(thickness, length, thickness)),
    )
}

fn chassis(pair: &Pair, frame: &Frame) -> Transform {
    let heading = Vec3::new(frame.head_rad.cos(), 0., frame.head_rad.sin());
    let up = frame
        .up
        .map(Vec3::from)
        .and_then(|up| up.try_normalize())
        .unwrap_or(Vec3::Y);
    let right = up
        .cross(heading)
        .try_normalize()
        .unwrap_or(Vec3::Y.cross(heading));
    let front = right.cross(up).normalize_or_zero();
    let rotation = Quat::from_mat3(&Mat3::from_cols(right, up, front));
    let centre = pair.point(frame.pelvis_mm().to_array());
    let mut half = Vec3::ZERO;
    for leg in &frame.legs {
        half = half.max((rotation.inverse() * (pair.point(leg.hip_mm) - centre)).abs());
    }
    let dimensions = Vec3::new(
        (half.x * 1.54 + 0.14).max(0.48),
        0.25,
        (half.z * 1.65 + 0.15).max(0.58),
    );
    Transform::from_translation(centre + up * 0.07)
        .with_rotation(rotation)
        .with_scale(dimensions)
}

#[derive(SystemParam)]
pub(crate) struct DisplayRig<'w, 's> {
    pieces: Query<
        'w,
        's,
        (
            &'static Piece,
            &'static mut Transform,
            &'static mut Visibility,
            &'static mut MeshMaterial3d<StandardMaterial>,
        ),
        Without<CameraMarker>,
    >,
    colors: Option<Res<'w, Materials>>,
}

impl DisplayRig<'_, '_> {
    pub(super) fn show(&mut self, stage: &Stage, pair: Option<&Pair>) {
        let Some(colors) = self.colors.as_ref() else {
            return;
        };
        let poses = pair
            .filter(|_| stage.volume && stage.layers[0] && !stage.overlay)
            .map(|pair| (pair, pair.frames(stage.tick)));
        let chassis = poses.map(|(pair, frames)| frames.map(|frame| chassis(pair, frame)));
        for (piece, mut transform, mut visibility, mut material) in &mut self.pieces {
            let pose = poses.zip(chassis).and_then(|((pair, frames), bodies)| {
                let side = piece.side;
                let body = bodies[side];
                let mut ink = &colors.bone[side];
                let local = match piece.part {
                    Part::Chassis | Part::Cover | Part::Front if stage.close_up => return None,
                    Part::Chassis => {
                        ink = &colors.body[side];
                        body
                    }
                    Part::Cover => {
                        ink = &colors.cover[side];
                        Transform {
                            translation: body.translation
                                + body.rotation * Vec3::new(0., 0.135, body.scale.z * -0.06),
                            scale: body.scale * Vec3::new(0.68, 0.13, 0.60),
                            ..body
                        }
                    }
                    Part::Front => {
                        ink = &colors.joint[side];
                        Transform {
                            translation: body.translation
                                + body.rotation * Vec3::new(0., 0.036, body.scale.z * 0.48),
                            scale: body.scale * Vec3::new(0.68, 0.35, 0.09),
                            ..body
                        }
                    }
                    Part::Limb(id, part) => {
                        let leg = frames[side].leg(id)?;
                        let [hip, knee, ankle] =
                            [leg.hip_mm, leg.knee_mm, leg.ankle_mm].map(|mm| pair.point(mm));
                        if leg.severed != 0 {
                            if !matches!(part, LimbPart::Hip | LimbPart::Bearing) {
                                return None;
                            }
                            ink = &colors.lost;
                        } else if matches!(part, LimbPart::Hip | LimbPart::Knee | LimbPart::Ankle) {
                            ink = &colors.joint[side];
                        }
                        if matches!(part, LimbPart::Ankle) {
                            if matches!(leg.phase(), FootPhase::Contact) {
                                ink = &colors.contact;
                            }
                            if matches!(leg.phase(), FootPhase::Pending) {
                                ink = &colors.pending;
                            }
                        }
                        if stage.focus_foot.is_some_and(|focus| focus != id) {
                            ink = &colors.dim[side];
                        }
                        let upper = (0.16 * hip.distance(knee)).clamp(0.12, 0.28);
                        let lower = (0.13 * knee.distance(ankle)).clamp(0.085, 0.21);
                        let joint = |at, size| {
                            Transform::from_translation(at).with_scale(Vec3::splat(size))
                        };
                        match part {
                            LimbPart::Bearing => {
                                if stage.close_up {
                                    return None;
                                }
                                let offset = body.rotation.inverse() * (hip - body.translation);
                                let inner = body.scale * Vec3::new(0.36, 0.30, 0.36);
                                let mount =
                                    body.translation + body.rotation * offset.clamp(-inner, inner);
                                segment(mount, hip, upper * 0.92)?
                            }
                            LimbPart::Hip => joint(hip, upper * 1.35),
                            LimbPart::Thigh => segment(hip, knee, upper)?,
                            LimbPart::Knee => joint(knee, upper * 1.24),
                            LimbPart::Shin => segment(knee, ankle, lower)?,
                            LimbPart::Ankle => joint(ankle, lower * 1.45),
                        }
                    }
                };
                Some((local, ink))
            });
            let Some((local, ink)) = pose else {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            };
            transform.set_if_neq(local);
            if material.0 != *ink {
                material.0 = ink.clone();
            }
            visibility.set_if_neq(Visibility::Visible);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_follow_both_recorded_joint_centres() {
        let a = Vec3::new(1., 2., 3.);
        let b = Vec3::new(-0.42, 0.78, 1.35);
        let transform = segment(a, b, 0.14).unwrap();
        assert!(transform.transform_point(-0.5 * Vec3::Y).distance(a) < 0.0001);
        assert!(transform.transform_point(0.5 * Vec3::Y).distance(b) < 0.0001);
        assert!(segment(a, a, 0.14).is_none());
    }
}
