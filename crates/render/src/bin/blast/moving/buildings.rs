use super::*;
#[path = "industry.rs"]
pub(crate) mod industry;
use render::look::{finish_srgb, to_linear, Finish};

#[derive(Resource)]
pub(crate) struct BuildingArt {
    industry: industry::Art,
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
        // Telescoping shutters retract into the jambs. Even a wide T4
        // opening must stay inside the common construction footprint.
        let mut door = panel(Vec3::new(0.52, 1.0, 1.0), Vec3::ZERO, Finish::Gun);
        for row in 0..8 {
            let y = -0.4375 + 0.125 * row as f32;
            join(
                &mut door,
                panel(
                    Vec3::new(0.22, 0.104, 0.94),
                    Vec3::new(-0.33, y, 0.0),
                    if row == 1 {
                        Finish::Enamel
                    } else {
                        Finish::Slate
                    },
                ),
            );
        }
        for z in [-0.42, 0.42] {
            join(
                &mut door,
                panel(
                    Vec3::new(0.2, 0.97, 0.07),
                    Vec3::new(-0.48, 0.0, z),
                    Finish::Steel,
                ),
            );
            join(
                &mut door,
                panel(
                    Vec3::new(0.16, 0.2, 0.075),
                    Vec3::new(-0.54, 0.23, z),
                    Finish::Display,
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
            industry: industry::Art::new(meshes, materials),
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
    Industry { unit: usize, part: industry::Part },
}

#[derive(Default)]
pub(crate) struct Roster {
    industry: industry::State,
    generation: Option<u64>,
    count: usize,
    shutters: std::collections::BTreeMap<usize, Shutter>,
}

#[derive(Default)]
struct Shutter {
    sampled: Option<u32>,
    fraction: f32,
}

impl Shutter {
    fn sample(&mut self, tick: u32, tps: u32, active: bool, launch: Option<u32>) {
        let elapsed = launch
            .map(|t| tick.saturating_sub(t) as f32 / tps as f32)
            .unwrap_or(f32::INFINITY);
        self.fraction = match self.sampled.filter(|&old| old <= tick) {
            // On restore or rewind reconstruct from the authoritative state.
            None if active => gate_open(true, elapsed),
            None => 0.,
            Some(old) => {
                // Reverse from the current span. A new launch cue should
                // never close a door that is already partly open.
                let delta = (tick - old) as f32 / tps as f32;
                let travel = gate_open(true, delta);
                if active {
                    let opening = gate_open(true, elapsed);
                    (self.fraction + travel.min(opening)).min(1.)
                } else {
                    (self.fraction - travel).max(0.)
                }
            }
        };
        self.sampled = Some(tick);
    }
}

fn door_size(kind: RangeUnitKind) -> Option<(f32, f32)> {
    let (width, height) = sim_core::blast::economy::produce::kil_plan(kind)?.opening();
    Some((width as f32, height as f32))
}

pub(crate) fn animate(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Res<Visual>,
    art: Res<BuildingArt>,
    mut roster: Local<Roster>,
    mut dust: Option<ResMut<fire::Effects>>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut fittings: Query<(Entity, &Fitting, &mut Transform, &mut Visibility)>,
) {
    let diagnostic =
        geometry.is_some_and(|g| !g.0) || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);
    if roster.generation != Some(scene.generation) || roster.count > scene.sim.units.len() {
        for (entity, ..) in &mut fittings {
            commands.entity(entity).despawn();
        }
        roster.generation = Some(scene.generation);
        roster.count = 0;
        roster.shutters.clear();
        roster.industry = default();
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
        if kind == RangeUnitKind::GrebenStorage && scene.sim.allied(id) {
            if let Some(faction) = scene.sim.faction(true) {
                roster.industry.register(id);
                art.industry
                    .spawn(&mut commands, &art.material, id, faction);
            }
        } else if kind == RangeUnitKind::Base && unit.authored_template().is_none() {
            spawn(&art.scanner, Fitting::Scanner { unit: id });
        } else if door_size(kind).is_some() && unit.authored_template().is_none() {
            for side in [-1.0, 1.0] {
                spawn(&art.door, Fitting::Door { unit: id, side });
            }
        }
    }
    roster
        .industry
        .update(&scene, diagnostic, dust.as_deref_mut());
    roster.count = scene.sim.units.len();
    let tps = sim_core::TICKS_PER_SECOND as u32;
    let period = 12 * tps;
    let phase = ((scene.sim.tick % period) as f32 + fraction(&scene) - 1.0) * std::f32::consts::TAU
        / period as f32;
    for (_, part, mut transform, mut visibility) in &mut fittings {
        let id = match *part {
            Fitting::Door { unit, .. }
            | Fitting::Scanner { unit }
            | Fitting::Industry { unit, .. } => unit,
        };
        let Some(u) = scene.sim.units.get(id) else {
            *visibility = Visibility::Hidden;
            continue;
        };
        if !u.status.alive {
            *visibility = Visibility::Hidden;
            continue;
        }
        *transform = match *part {
            Fitting::Industry { part, .. } => {
                let Some(pose) = roster.industry.pose(&scene, &visual, id, part, diagnostic) else {
                    *visibility = Visibility::Hidden;
                    continue;
                };
                pose
            }
            Fitting::Scanner { .. } => {
                let mount = [40, 54, 40];
                if u.kind != RangeUnitKind::Base
                    || u.authored_template().is_some()
                    || !u.status.sensor
                    || !u.body.vol.try_get(mount[0], mount[1], mount[2])
                {
                    *visibility = Visibility::Hidden;
                    continue;
                }
                let pose = visible(u, visual.previous.get(id), &scene);
                let rotation = render::realtime::hull_rotation(pose.up, pose.yaw);
                let at = u.world_pos(mount);
                Transform::from_translation(Vec3::from_array(at.map(|v| v as f32)))
                    .with_rotation(rotation * Quat::from_rotation_y(phase))
            }
            Fitting::Door { side, .. } => {
                let Some((width, height)) = door_size(u.kind) else {
                    *visibility = Visibility::Hidden;
                    continue;
                };
                if u.authored_template().is_some() {
                    *visibility = Visibility::Hidden;
                    continue;
                }
                let shutter = roster.shutters.entry(id).or_default();
                if shutter.sampled != Some(scene.sim.tick) {
                    shutter.sample(
                        scene.sim.tick,
                        tps,
                        scene.sim.factory_gate_active(id),
                        scene.sim.production_exit(id).map(|(_, tick)| tick),
                    );
                }
                let open = shutter.fraction;
                use voxel::unit::kil::{CELL, DOOR, HALF_LENGTH, WIDTH};
                let mount = if side < 0.0 { WIDTH / 2 - 1 } else { WIDTH / 2 };
                if open >= 0.999 || !u.body.vol.try_get(DOOR, height as usize / CELL, mount) {
                    *visibility = Visibility::Hidden;
                    continue;
                }
                let span = width * 0.5 * (1.0 - open);
                let local = Vec3::new(
                    (DOOR * CELL) as f32 - HALF_LENGTH as f32,
                    height * 0.5,
                    side * (width - span) * 0.5,
                );
                let pose = visible(u, visual.previous.get(id), &scene);
                let rotation = render::realtime::hull_rotation(pose.up, pose.yaw);
                Transform::from_translation(pose.pos + rotation * local)
                    .with_rotation(rotation)
                    .with_scale(Vec3::new(CELL as f32, height, span))
            }
        };
        *visibility = Visibility::Visible;
    }
}

#[test]
fn factory_shutter_follows_occupancy_after_restore_and_ignores_outside_spawns() {
    let mut shutter = Shutter::default();
    shutter.sample(30, 20, false, Some(30));
    assert_eq!(shutter.fraction, 0.);
    shutter.sample(100, 20, true, None);
    assert_eq!(shutter.fraction, 1.);
    shutter.sample(101, 20, false, None);
    assert!(shutter.fraction > 0. && shutter.fraction < 1.);
    let closing = shutter.fraction;
    shutter.sample(102, 20, true, Some(102));
    assert_eq!(shutter.fraction, closing);
    shutter.sample(103, 20, true, Some(102));
    assert!(shutter.fraction > closing);
    shutter.sample(107, 20, true, Some(102));
    assert_eq!(shutter.fraction, 1.);
    shutter.sample(112, 20, false, None);
    assert_eq!(shutter.fraction, 0.);
    shutter.sample(50, 20, true, None);
    assert_eq!(shutter.fraction, 1.);
    shutter.sample(40, 20, false, None);
    assert_eq!(shutter.fraction, 0.);
}
