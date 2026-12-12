use super::*;
use render::look::{finish_srgb, to_linear, Finish};

#[derive(Resource)]
pub(crate) struct BuildingArt {
    door: Handle<Mesh>,
    scanner: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

fn panel(size: Vec3, centre: Vec3, finish: Finish) -> Mesh {
    let mut mesh = Mesh::from(Cuboid::from_size(size)).translated_by(centre);
    let colour = to_linear(finish_srgb(finish, [1.0; 3]));
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![colour; mesh.count_vertices()]);
    mesh
}

fn join(mesh: &mut Mesh, part: Mesh) {
    mesh.merge(&part)
        .expect("building panels share vertex attributes");
}

impl BuildingArt {
    pub(crate) fn new(meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>) -> Self {
        // The factory door faces -X; the louvres fit inside its swept volume.
        let mut door = panel(
            Vec3::new(0.65, 1.0, 1.0),
            Vec3::new(0.175, 0.0, 0.0),
            Finish::Gun,
        );
        for row in 0..4 {
            let y = -0.36 + 0.24 * row as f32;
            join(
                &mut door,
                panel(
                    Vec3::new(0.30, 0.19, 0.86),
                    Vec3::new(-0.29, y, 0.0),
                    Finish::Steel,
                ),
            );
        }
        for z in [-0.37, 0.37] {
            join(
                &mut door,
                panel(
                    Vec3::new(0.16, 0.13, 0.12),
                    Vec3::new(-0.42, 0.36, z),
                    Finish::Ivory,
                ),
            );
        }

        // Fixed yoke and tilted receive tiles turn together on the roof sensor.
        let mut scanner = panel(Vec3::new(5.0, 2.4, 12.0), Vec3::Y, Finish::Gun);
        for z in [-5.0, 5.0] {
            join(
                &mut scanner,
                panel(
                    Vec3::new(2.4, 4.2, 2.0),
                    Vec3::new(0.0, 3.0, z),
                    Finish::Steel,
                ),
            );
        }
        let mut array = panel(Vec3::new(1.8, 6.0, 19.0), Vec3::ZERO, Finish::Ivory);
        for z in [-6.0, 0.0, 6.0] {
            join(
                &mut array,
                panel(
                    Vec3::new(0.75, 4.5, 5.4),
                    Vec3::new(1.1, 0.0, z),
                    Finish::Gun,
                ),
            );
        }
        join(
            &mut scanner,
            array
                .rotated_by(Quat::from_rotation_z(0.24))
                .translated_by(Vec3::Y * 6.5),
        );
        Self {
            door: meshes.add(door),
            scanner: meshes.add(scanner),
            material: materials.add(StandardMaterial {
                metallic: 0.42,
                perceptual_roughness: 0.62,
                ..default()
            }),
        }
    }
}

#[derive(Component)]
pub(crate) enum Fitting {
    Door { unit: usize, side: f32 },
    Scanner { unit: usize },
}

#[derive(Default)]
pub(crate) struct Roster {
    generation: Option<u64>,
    count: usize,
}

fn door_size(kind: RangeUnitKind) -> Option<(f32, f32)> {
    match kind {
        RangeUnitKind::KilFactoryT1 => Some((80.0, 56.0)),
        RangeUnitKind::KilFactoryT2 => Some((96.0, 80.0)),
        RangeUnitKind::KilFactoryT3 => Some((144.0, 112.0)),
        RangeUnitKind::KilFactoryT4 => Some((224.0, 176.0)),
        _ => None,
    }
}

pub(crate) fn animate(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Res<Visual>,
    art: Res<BuildingArt>,
    mut roster: Local<Roster>,
    mut fittings: Query<(Entity, &Fitting, &mut Transform, &mut Visibility)>,
) {
    if roster.generation != Some(scene.generation) || roster.count > scene.sim.units.len() {
        for (entity, ..) in &mut fittings {
            commands.entity(entity).despawn();
        }
        roster.generation = Some(scene.generation);
        roster.count = 0;
    }
    for id in roster.count..scene.sim.units.len() {
        let mut spawn = |mesh: &Handle<Mesh>, part| {
            commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(art.material.clone()),
                Transform::default(),
                Visibility::Hidden,
                part,
            ));
        };
        let unit = &scene.sim.units[id];
        let kind = unit.kind;
        if kind == RangeUnitKind::Base && unit.authored_template().is_none() {
            spawn(&art.scanner, Fitting::Scanner { unit: id });
        } else if door_size(kind).is_some() {
            for side in [-1.0, 1.0] {
                spawn(&art.door, Fitting::Door { unit: id, side });
            }
        }
    }
    roster.count = scene.sim.units.len();
    let tps = sim_core::TICKS_PER_SECOND as u32;
    let period = 12 * tps;
    let phase = ((scene.sim.tick % period) as f32 + fraction(&scene) - 1.0) * std::f32::consts::TAU
        / period as f32;
    for (_, part, mut transform, mut visibility) in &mut fittings {
        let id = match *part {
            Fitting::Door { unit, .. } | Fitting::Scanner { unit } => unit,
        };
        let Some(u) = scene.sim.units.get(id) else {
            *visibility = Visibility::Hidden;
            continue;
        };
        if !u.status.alive {
            *visibility = Visibility::Hidden;
            continue;
        }
        let pose = visible(u, visual.previous.get(id), &scene);
        let rotation = render::realtime::hull_rotation(pose.up, pose.yaw);
        *transform = match *part {
            Fitting::Scanner { .. } => {
                let mount = [40, 54, 40];
                if u.kind != RangeUnitKind::Base
                    || !u.status.sensor
                    || !u.body.vol.get(mount[0], mount[1], mount[2])
                {
                    *visibility = Visibility::Hidden;
                    continue;
                }
                let at = u.world_pos(mount);
                Transform::from_translation(Vec3::from_array(at.map(|v| v as f32)))
                    .with_rotation(rotation * Quat::from_rotation_y(phase))
            }
            Fitting::Door { side, .. } => {
                let Some((width, height)) = door_size(u.kind) else {
                    *visibility = Visibility::Hidden;
                    continue;
                };
                let elapsed = scene
                    .sim
                    .production_exit(id)
                    .map(|(_, tick)| scene.sim.tick.saturating_sub(tick) as f32 / tps as f32)
                    .unwrap_or(f32::INFINITY);
                let open = gate_open(scene.sim.factory_exiting_unit(id).is_some(), elapsed);
                let local = Vec3::new(
                    -312.0,
                    16.0 + height * 0.5,
                    side * width * (0.25 + open * 0.5),
                );
                Transform::from_translation(pose.pos + rotation * local)
                    .with_rotation(rotation)
                    .with_scale(Vec3::new(8.0, height, width * 0.5))
            }
        };
        *visibility = Visibility::Visible;
    }
}
