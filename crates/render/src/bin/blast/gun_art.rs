//! Player chassis presentation, rebuilt only when the chosen template changes.
use super::*;
#[derive(Resource)]
pub struct Chassis(pub RangeUnitKind);
pub fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    finishes: &[Handle<StandardMaterial>; look::FINISHES],
    scene: &Scene,
) {
    let body = &scene.sim.gun.body;
    let tint = [0.16, 0.25, 0.34];
    let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let frames = render::model::segment_frames(body, 1.0 / voxel::unit::WORLD_MM as f32);
    let mut add_body = |b: &voxel::unit::UnitBody,
                        centre: [f32; 3],
                        pos: Vec3,
                        rot: Quat,
                        rows: (usize, usize),
                        turret: bool,
                        segment: Option<usize>| {
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        let kind = scene.sim.gun.kind;
        let scale = b.mm as f32 / voxel::unit::WORLD_MM as f32;
        if segment.is_some()
            || render::model::tower_mesh(kind, b, turret, tint, &mut bufs, |_| 0.0).is_none()
        {
            render::model::unit_to_mesh(
                b,
                tint,
                rows,
                centre,
                &mut bufs,
                render::model::stock_paint(kind, segment),
                |_| 0.0,
            );
        }
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if scene.sim.gun.kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                witness::siege_steel(buf);
            }
            weather(buf, k);
            for p in &mut buf.pos {
                *p = p.map(|v| v * scale);
            }
            let base = Transform::from_translation(
                Vec3::new(GUN[0] as f32, GUN[1] as f32, GUN[2] as f32) + pos,
            )
            .with_rotation(rot);
            let mut model = mesh(buf);
            model.asset_usage |= RenderAssetUsages::MAIN_WORLD;
            commands.spawn((
                Mesh3d(meshes.add(model)),
                MeshMaterial3d(finishes[k].clone()),
                base,
                Gun {
                    base,
                    turret,
                    segment,
                },
            ));
        }
    };
    add_body(
        body,
        render::model::root_centre(body),
        Vec3::ZERO,
        Quat::IDENTITY,
        (0, body.turret_y as usize),
        false,
        None,
    );
    add_body(
        body,
        render::model::root_centre(body),
        Vec3::ZERO,
        Quat::IDENTITY,
        (body.turret_y as usize, usize::MAX),
        true,
        None,
    );
    for (id, (s, f)) in body.segments.iter().zip(frames).enumerate() {
        add_body(
            &s.body,
            render::model::pivot_centre(&s.attach),
            f.pos,
            f.rot,
            (0, usize::MAX),
            f.turret,
            Some(id),
        );
    }
    println!(
        "gun: {} mm voxels, scale {scale}, {} segments",
        body.mm,
        body.segments.len()
    );
}
/// Build the energy collars from authored weapon paths, so a chassis switch
/// places one pair around each actual barrel instead of the tank's old muzzle.
pub fn emitters(
    commands: &mut Commands,
    scene: &Scene,
    cube: &Handle<Mesh>,
    coil: &Handle<StandardMaterial>,
) {
    let body = &scene.sim.gun.body;
    // The articulated laser arms carry their emitters in the real segment
    // geometry. Root-feed collars would be detached glowing duplicate rails.
    if scene.sim.gun.kind == RangeUnitKind::Walker04 || scene.sim.gun.articulated_siege() { return; }
    let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let centre = render::model::root_centre(body);
    let origin = Vec3::from(GUN.map(|v| v as f32));
    let radius = match scene.sim.gun.kind {
        RangeUnitKind::Meridian => 4.,
        RangeUnitKind::Iris => 5.,
        RangeUnitKind::Fumarole | RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4 => 6.,
        RangeUnitKind::EclipseT1 | RangeUnitKind::AegisVortexT1 => 3.,
        RangeUnitKind::Strider => 2.35,
        RangeUnitKind::Tank | RangeUnitKind::LightningTank | RangeUnitKind::EidolonTank => 3.0,
        RangeUnitKind::Spider => 12.0,
        RangeUnitKind::Walker04 | RangeUnitKind::Commander => 15.0,
        RangeUnitKind::PryahaT4 | RangeUnitKind::KupelT4 => 10.0,
        RangeUnitKind::Crawler => 8.0,
        RangeUnitKind::RazlomT3 => 8.0,
        RangeUnitKind::Artillery => 3.0,
        RangeUnitKind::ArtilleryT2 => 6.0,
        RangeUnitKind::ArtilleryTurretT2 => 6.0,
        RangeUnitKind::ArtilleryTurretT3 => 8.0,
        RangeUnitKind::NuclearSilo => 10.0,
        RangeUnitKind::TurretT1 => 2.1,
        RangeUnitKind::TurretT2 => 3.5,
        RangeUnitKind::Base => 4.0,
        RangeUnitKind::PowerPlantT1 => 8.0,
        RangeUnitKind::PowerPlantT2 => 12.0,
        RangeUnitKind::PowerPlantT3 => 14.0,
        RangeUnitKind::GrebenStorage => 60.0,
        RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::KilFactoryT3
        | RangeUnitKind::KilFactoryT4 => 60.0,
        RangeUnitKind::SkobaDrone => 2.0,
    };
    for (barrel, path) in body.weapon_paths().iter().enumerate() {
        if path.axis != 0 {
            continue;
        }
        let muzzle = Vec3::new(
            (f32::from(path.max[0]) + 1.0 - centre[0]) * scale,
            (f32::from(path.min[1]) + f32::from(path.max[1])) * 0.5 * scale,
            ((f32::from(path.min[2]) + f32::from(path.max[2])) * 0.5 - centre[2]) * scale,
        );
        for x in [-8.0, -3.0] {
            for (offset, size) in [
                (Vec3::new(x, radius, 0.0), Vec3::new(1.3, 0.7, radius * 2.2)),
                (
                    Vec3::new(x, -radius, 0.0),
                    Vec3::new(1.3, 0.7, radius * 2.2),
                ),
                (Vec3::new(x, 0.0, radius), Vec3::new(1.3, radius * 2.2, 0.7)),
                (
                    Vec3::new(x, 0.0, -radius),
                    Vec3::new(1.3, radius * 2.2, 0.7),
                ),
            ] {
                let base = Transform::from_translation(origin + muzzle + offset).with_scale(size);
                commands.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(coil.clone()),
                    base,
                    Emitter(barrel),
                    Gun {
                        base,
                        turret: true,
                        segment: None,
                    },
                ));
            }
        }
    }
}
pub fn refresh(
    mut commands: Commands,
    scene: Res<Scene>,
    witness: Res<WitnessArt>,
    art: Res<Art>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut chassis: ResMut<Chassis>,
    old: Query<Entity, With<Gun>>,
) {
    if chassis.0 == scene.sim.gun.kind {
        return;
    }
    for e in &old {
        commands.entity(e).despawn();
    }
    spawn(&mut commands, &mut meshes, &witness.materials, &scene);
    emitters(&mut commands, &scene, &art.cube, &art.coil);
    chassis.0 = scene.sim.gun.kind;
}
