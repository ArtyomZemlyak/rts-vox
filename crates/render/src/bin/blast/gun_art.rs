//! Player chassis presentation, rebuilt when the chosen template or F3 model mode changes.
use super::*;
use render::model::pbr_cut::Surface;

#[derive(Resource)]
pub struct Chassis {
    pub kind: RangeUnitKind,
    pub polygonal: bool,
}

impl Chassis {
    pub fn new(kind: RangeUnitKind, polygonal: bool) -> Self {
        Self { kind, polygonal }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    finishes: &[Handle<StandardMaterial>; look::FINISHES],
    scene: &Scene,
    polygonal: bool,
    mut pbr: Option<(&mut model_atlas::PbrMaterialBank, &mut Assets<Image>, &mut Assets<StandardMaterial>)>,
    atlas_clean: Option<&Handle<StandardMaterial>>,
) {
    let body = &scene.sim.gun.body;
    let tint = [0.16, 0.25, 0.34];
    let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let frames = render::model::segment_frames(body, 1.0 / voxel::unit::WORLD_MM as f32);
    let bound_pack = polygonal
        .then(|| {
            scene
                .sim
                .gun
                .authored_template()
                .and_then(render::model::polygon::bound)
        })
        .flatten();
    let mut add_body = |b: &voxel::unit::UnitBody,
                        centre: [f32; 3],
                        pos: Vec3,
                        rot: Quat,
                        rows: (usize, usize),
                        turret: bool,
                        segment: Option<usize>| {
        if rows.0 >= rows.1 {
            return;
        }
        let kind = scene.sim.gun.kind;
        let scale = b.mm as f32 / voxel::unit::WORLD_MM as f32;
        let base = Transform::from_translation(
            Vec3::new(GUN[0] as f32, GUN[1] as f32, GUN[2] as f32) + pos,
        )
        .with_rotation(rot);

        // Render the player gun/tank with its real VXM2 PBR pack from `fleet.vpak`
        // whenever `PolygonModels(true)` is enabled, falling back to voxel meshes on F3/Classic.
        if let Some(pack) = bound_pack {
            let present = |[x, y, z]: [u8; 3]| {
                (rows.0..rows.1).contains(&usize::from(y))
                    && b.vol.get(x as usize, y as usize, z as usize)
            };
            if pack.is_pbr() {
                let pbr_meshes: Vec<_> = pack
                    .pbr_surfaces(segment, centre, tint, present, |_| 0.0, None)
                    .collect();
                if !pbr_meshes.is_empty() {
                    for (surface, mut pbuf) in pbr_meshes {
                        for p in &mut pbuf.pos {
                            *p = p.map(|v| v * scale);
                        }
                        let mut model = model_atlas::into_pbr_mesh(pbuf);
                        model.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        let mat = match surface {
                            Surface::Finish(f) => finishes[f.min(finishes.len() - 1)].clone(),
                            other => pbr
                                .as_mut()
                                .and_then(|(bank, images, materials)| {
                                    bank.surface_at(
                                        other,
                                        model_atlas::PbrState::Powered,
                                        None,
                                        images,
                                        materials,
                                    )
                                })
                                .unwrap_or_else(|| finishes[look::Finish::Plate as usize].clone()),
                        };
                        commands.spawn((
                            Mesh3d(meshes.add(model)),
                            MeshMaterial3d(mat),
                            base,
                            Gun {
                                base,
                                turret,
                                segment,
                            },
                        ));
                    }
                    return;
                }
            } else {
                let mut bufs = std::array::from_fn(|_| MeshBuf::default());
                let view = render::model::polygon::View::select(true, atlas_clean.is_some());
                pack.draw(segment, centre, tint, &mut bufs, present, |_| 0.0, view);
                if let Some(clean_atlas) = atlas_clean {
                    let mut combined = model_atlas::buffer(bufs.iter());
                    if !combined.idx.is_empty() {
                        for p in &mut combined.pos {
                            *p = p.map(|v| v * scale);
                        }
                        let mut model = mesh(&combined);
                        model.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        commands.spawn((
                            Mesh3d(meshes.add(model)),
                            MeshMaterial3d(clean_atlas.clone()),
                            base,
                            Gun {
                                base,
                                turret,
                                segment,
                            },
                        ));
                        return;
                    }
                }
            }
        }

        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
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
        "gun: {} mm voxels, scale {scale}, {} segments, polygonal={}",
        body.mm,
        body.segments.len(),
        bound_pack.is_some(),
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
        RangeUnitKind::RailLoco | RangeUnitKind::RailWagon | RangeUnitKind::RailDeck => 6.0,
        RangeUnitKind::RailBorer => 8.0,
        RangeUnitKind::RailLoader | RangeUnitKind::RailDepot | RangeUnitKind::RailFieldFactory => 16.0,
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
#[allow(clippy::too_many_arguments)]
pub fn refresh(
    mut commands: Commands,
    scene: Res<Scene>,
    models: Res<PolygonModels>,
    witness: Res<WitnessArt>,
    art: Res<Art>,
    atlas: Option<Res<model_atlas::Atlas>>,
    mut pbr: model_atlas::PbrAccess,
    mut meshes: ResMut<Assets<Mesh>>,
    mut chassis: ResMut<Chassis>,
    old: Query<Entity, With<Gun>>,
) {
    if chassis.kind == scene.sim.gun.kind && chassis.polygonal == models.0 {
        return;
    }
    for e in &old {
        commands.entity(e).despawn();
    }
    let pbr_tuple = match (
        pbr.bank.as_deref_mut(),
        pbr.images.as_deref_mut(),
        pbr.materials.as_deref_mut(),
    ) {
        (Some(bank), Some(images), Some(materials)) => Some((bank, images, materials)),
        _ => None,
    };
    spawn(
        &mut commands,
        &mut meshes,
        &witness.materials,
        &scene,
        models.0,
        pbr_tuple,
        atlas.as_deref().map(|a| &a.clean),
    );
    emitters(&mut commands, &scene, &art.cube, &art.coil);
    chassis.kind = scene.sim.gun.kind;
    chassis.polygonal = models.0;
}
