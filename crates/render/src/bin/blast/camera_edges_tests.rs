//! Exercise the actual framing system, including pan input and HUD placement.
use super::*;
use bevy::camera::{CameraProjection, RenderTargetInfo};

#[test]
fn ridge_clearance_survives_a_reverse_orbit_at_play_zoom() {
    let survey = render::ground_survey::GroundSurvey::decode(std::borrow::Cow::Borrowed(
        include_bytes!("../../../../../data/asset-studio/world/range-ground.bin"),
    )).unwrap();
    // Look back at the headwall from the same sector at different zooms.
    let eye = Vec3::new(4475.493, 2461.881, 12217.176);
    let aim = Vec3::new(4982.344, 296.815, 8744.31);
    let tr = Transform::from_translation(eye).looking_at(aim, Vec3::Y);
    let mut p = Projection::Orthographic(OrthographicProjection {
        far: 30000.,
        ..OrthographicProjection::default_3d()
    });
    let ground = Vec3::new(2580., 617., 9210.);
    for height in [590., 2380., 3030., 3760., 5100., 6700.] {
        let Projection::Orthographic(ortho) = &mut p else { unreachable!() };
        ortho.near = 1.;
        ortho.scaling_mode = bevy::camera::ScalingMode::FixedVertical { viewport_height: height };
        ortho.area = Rect::from_center_size(Vec2::ZERO, height * Vec2::new(16. / 9., 1.));
        let view = tr.compute_affine().inverse().transform_point3(ground);
        let before = ortho.get_clip_from_view().transform_point3(view);
        survey_clip(&tr, &mut p, Some(&survey), 10000, 16. / 9.);
        let Projection::Orthographic(ortho) = &p else { unreachable!() };
        // Query emitted triangles, not the maxima used by the guard.
        let mut margin = f32::INFINITY;
        for i in -48..=48 {
            for j in -27..=27 {
                let v = Vec3::new(i as f32 * height / 54., j as f32 * height / 54., -ortho.near);
                let a = tr.transform_point(v);
                if let Some((y, _)) = survey.exterior_surface(a.x, a.z) {
                    margin = margin.min(a.y - y);
                }
            }
        }
        assert!(margin.is_finite() && margin > 15., "{height} {margin}");
        let after = ortho.get_clip_from_view().transform_point3(view);
        assert!(before.truncate().distance(after.truncate()) < 1.0e-5);
        assert!((0.0..=1.0).contains(&after.z));
    }
    // Returning to the firing range restores the original near distance.
    let range = Transform::from_xyz(5725.439, 961.393, 2706.433)
        .looking_at(Vec3::new(5563.439, 269.393, 3816.433), Vec3::Y);
    let Projection::Orthographic(ortho) = &mut p else { unreachable!() };
    ortho.scaling_mode = bevy::camera::ScalingMode::FixedVertical { viewport_height: 590.256 };
    survey_clip(&range, &mut p, Some(&survey), 10000, 2.4);
    let Projection::Orthographic(ortho) = p else { unreachable!() };
    assert_eq!(ortho.near, 1.);
}

#[test]
fn oblique_pan_clears_the_western_corner_at_tactical_zoom() {
    let survey = world_quality::built_in();
    let eye = Vec3::new(477., 949., 1932.);
    let tr = Transform::from_translation(eye).looking_at(Vec3::new(120., 260., 3258.), Vec3::Y);
    let height = 1577.;
    for aspect in [16. / 9., 2., 2.4] {
        let mut p = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: height },
            far: 30000.,
            ..OrthographicProjection::default_3d()
        });
        survey_clip(&tr, &mut p, Some(survey), 10000, aspect);
        let Projection::Orthographic(ortho) = p else { unreachable!() };
        let mut tested = 0;
        for i in 0..=64 {
            let screen_x = (i as f32 / 64. - 0.5) * height * aspect;
            let at = tr.transform_point(Vec3::new(screen_x, -0.5 * height, -ortho.near));
            if let Some((y, _)) = survey.exterior_surface(at.x, at.z) {
                assert!(at.y - y > 15., "aspect {aspect} at {at:?}, ground {y}");
                tested += 1;
            }
        }
        assert!(tested > 8);
        assert!(ortho.near > -height, "a far peak entered at {aspect}");
    }
}

#[test]
fn section_pass_preserves_framing_clearance_at_the_western_headwall() {
    // The 280 m forest view after the capture camera clears its aim plane.
    // The near bottom corner still intersects rock unless survey_clip runs
    // and its result survives the following laboratory system.
    let tr = Transform::from_xyz(3192.6, 1655.26, 6205.147)
        .looking_at(Vec3::new(2908.041, 439.738, 8154.902), Vec3::Y);
    let mut gas = GasInput::default();
    gas.ground_survey = Some(world_quality::built_in().clone());
    gas.params.section = Vec4::X;
    let mut app = App::new();
    app.init_gizmo_group::<DefaultGizmoConfigGroup>()
        .insert_resource(gas)
        .add_systems(
            Update,
            (
                |gas: Res<GasInput>, mut cameras: Query<(&Transform, &mut Projection), With<GasCamera>>| {
                    for (pose, mut p) in &mut cameras {
                        survey_clip(pose, &mut p, gas.ground_survey.as_deref(), 10000, 16. / 9.);
                    }
                },
                laboratory::section_camera,
            )
                .chain(),
        );
    let id = app.world_mut().spawn((
        GasCamera,
        tr,
        Projection::Orthographic(OrthographicProjection {
            near: 1.,
            far: 20000.,
            scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: 2800. },
            ..OrthographicProjection::default_3d()
        }),
    )).id();
    app.world_mut().run_schedule(Update);
    let Projection::Orthographic(p) = app.world().get::<Projection>(id).unwrap() else {
        panic!("lost orthographic camera")
    };
    assert!(p.near < -400., "near plane cuts the western cliffs: {}", p.near);
    assert_eq!(app.world().resource::<GasInput>().params.section, Vec4::ZERO);
}

#[test]
fn survey_overview_keeps_the_far_side_of_the_valley() {
    // At 31.7 degrees pitch the far end of this survey falls beyond
    // the original 2 km witness plane even at the middle of the frame.
    let eye = Vec3::new(7826., 11647., -10145.);
    let tr = Transform::from_translation(eye)
        .looking_at(Vec3::new(5109., 39., 8475.), Vec3::Y);
    let height = 18670.;
    let mut p = Projection::Orthographic(OrthographicProjection {
        scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: height },
        far: 20000.,
        ..OrthographicProjection::default_3d()
    });
    let far_corner = |depth: f32| {
        tr.transform_point(Vec3::new(0., height * 0.5, -depth))
    };
    assert!(far_corner(20000.).y > 8000.);
    landscape_clip(&tr, &mut p, Some([272, 8009]), 10000);
    let Projection::Orthographic(ortho) = &p else { unreachable!() };
    assert!(far_corner(ortho.far).y < 272.);
    assert!(ortho.far < 40000.);
}

#[test]
fn overview_keeps_both_foreground_corners_above_the_outer_ridge() {
    for (eye, aim, height) in [
        (Vec3::new(6528.,5929.,-5471.),Vec3::new(5057.,-354.,4607.),9850.),
        (Vec3::new(4813.,5050.,5231.),Vec3::new(4813.,275.,5001.),12500.),
    ] {
        let tr = Transform::from_translation(eye).looking_at(aim, Vec3::Y);
        let mut p = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: height },
            far: 30000.,
            ..OrthographicProjection::default_3d()
        });
        landscape_clip(&tr,&mut p,Some([272,8009]),10000);
        let Projection::Orthographic(ortho) = &mut p else { unreachable!() };
        for x in [-1.,1.] {
            let at = tr.transform_point(Vec3::new(x*height*8./9., -0.5*height, -ortho.near));
            assert!(at.y > 8009., "corner at {at:?}");
        }
        // A map change and a return to the tank both remove the extension.
        landscape_clip(&tr,&mut p,None,10000);
        let Projection::Orthographic(ortho) = &mut p else { unreachable!() };
        assert_eq!(ortho.near,1.);
        ortho.scaling_mode = bevy::camera::ScalingMode::FixedVertical { viewport_height: 590. };
        landscape_clip(&tr,&mut p,Some([272,8009]),10000);
        let Projection::Orthographic(ortho) = &p else { unreachable!() };
        assert_eq!(ortho.near,1.);
    }
}

fn framing_camera(app: &mut App) -> Entity {
    app.init_resource::<pilot::Pilot>()
        .init_resource::<fire::Effects>()
        .init_resource::<camera_impulse::ImpulseState>()
        .init_resource::<moving::Visual>()
        .init_resource::<streaming::Streaming>()
        .init_resource::<profile::Profile>()
        .init_resource::<Time<Real>>()
        .add_systems(Update, framing.after(panel::actions));
    app.world_mut()
        .spawn((
            GasCamera,
            Camera::default(),
            Transform::default(),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ))
        .id()
}

fn app() -> (App, Entity) {
    let mut app = panel::hud::tests::app();
    {
        let mut edit = app.world_mut().resource_mut::<Workshop>();
        edit.zone = edit
            .layout
            .as_ref()
            .unwrap()
            .zones
            .iter()
            .position(|z| z.min[0] > 8000 && z.min[1] > 8000)
            .unwrap();
    }
    let entity = framing_camera(&mut app);
    (app, entity)
}

fn viewport(app: &mut App, entity: Entity, size: UVec2) {
    app.world_mut()
        .get_mut::<Camera>(entity)
        .unwrap()
        .computed
        .target_info = Some(RenderTargetInfo {
        physical_size: size,
        scale_factor: 1.0,
    });
}

fn project(app: &App, entity: Entity, viewport: UVec2, point: Vec3) -> Vec2 {
    let world = app.world();
    let transform = world.get::<Transform>(entity).unwrap();
    let Projection::Orthographic(p) = world.get::<Projection>(entity).unwrap() else {
        panic!("orthographic view")
    };
    let bevy::camera::ScalingMode::FixedVertical {
        viewport_height: height,
    } = p.scaling_mode
    else {
        panic!("fixed height")
    };
    let half = Vec2::new(height * viewport.x as f32 / viewport.y as f32, height) * 0.5;
    let p = OrthographicProjection {
        area: Rect::from_corners(-half, half),
        ..p.clone()
    };
    let mut camera = Camera::default();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: viewport,
        scale_factor: 1.0,
    });
    camera.computed.clip_from_view = p.get_clip_from_view();
    camera
        .world_to_viewport(&GlobalTransform::from(*transform), point)
        .unwrap()
}

#[test]
fn camera_edges_reach_all_corners_after_zoom_orbit_and_view_fitting() {
    let (mut app, entity) = app();
    let size = app.world().resource::<Scene>().sim.size();
    for view in [1, 6] {
        app.world_mut().resource_mut::<Scene>().view = view;
        for pixels in [
            UVec2::new(1600, 900),
            UVec2::new(2560, 1080),
            UVec2::new(900, 1200),
        ] {
            viewport(&mut app, entity, pixels);
            let ui = panel::hud::scale(pixels.as_vec2());
            let centre = Vec2::new(
                pixels.x as f32 * 0.5,
                (pixels.y as f32 + (72.0 - 238.0) * ui) * 0.5,
            );
            for zoom in [0.3, 1.0, 3.0] {
                for orbit in [0.0, 1.2, 3.8] {
                    for pitch in [-0.4, 0.4] {
                        for signs in [
                            Vec2::ONE,
                            -Vec2::ONE,
                            Vec2::new(-1.0, 1.0),
                            Vec2::new(1.0, -1.0),
                        ] {
                            {
                                let mut edit = app.world_mut().resource_mut::<Workshop>();
                                edit.zoom = zoom;
                                edit.orbit = orbit;
                                edit.pitch = pitch;
                                edit.pan = Vec2::ZERO;
                                edit.pan_by(signs * 50000.0);
                            }
                            app.update();
                            let p = Vec3::new(
                                if signs.x > 0.0 { size[0] as f32 } else { 0.0 },
                                34.0,
                                if signs.y > 0.0 { size[2] as f32 } else { 0.0 },
                            );
                            let pixel = project(&app, entity, pixels, p);
                            assert!(pixel.distance(centre) < 1.0,
                                "edge not centred: view={view} pixels={pixels} zoom={zoom} orbit={orbit} pitch={pitch} signs={signs} pixel={pixel} centre={centre}");
                            // Zoom again at the boundary, without another
                            // drag to repair its focus. Both zoom directions
                            // must preserve the point the player was viewing.
                            app.world_mut().resource_mut::<Workshop>().zoom =
                                if zoom < 1.0 { 3.0 } else { 0.3 };
                            app.update();
                            let pixel = project(&app, entity, pixels, p);
                            assert!(pixel.distance(centre) < 1.0,
                                "zoom lost edge: view={view} signs={signs} pixel={pixel} centre={centre}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn camera_edges_reverse_immediately_after_repeated_outward_drags() {
    let (mut app, entity) = app();
    let pixels = UVec2::new(1600, 900);
    viewport(&mut app, entity, pixels);
    app.world_mut().resource_mut::<Scene>().view = 6;
    for _ in 0..8 {
        app.world_mut()
            .resource_mut::<Workshop>()
            .pan_by(Vec2::splat(50000.0));
        app.update();
    }
    let at_edge = app.world().resource::<Workshop>().pan;
    app.world_mut()
        .resource_mut::<Workshop>()
        .pan_by(Vec2::splat(-12.0));
    app.update();
    assert!(
        (app.world().resource::<Workshop>().pan - (at_edge - Vec2::splat(12.0))).length() < 0.01
    );
    let size = app.world().resource::<Scene>().sim.size();
    let pixel = project(
        &app,
        entity,
        pixels,
        Vec3::new(size[0] as f32 - 12.0, 34.0, size[2] as f32 - 12.0),
    );
    assert!(pixel.distance(Vec2::new(800.0, 367.0)) < 1.0);
}

#[test]
fn battle_wheel_zooms_close_and_preserves_cursor_focus_at_4k() {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    let (mut app, entity) = app();
    app.init_resource::<ButtonInput<MouseButton>>()
        .add_message::<MouseWheel>()
        .add_systems(Update, workbench::input.before(framing));
    let pixels = UVec2::new(3840, 2160);
    viewport(&mut app, entity, pixels);
    app.world_mut().entity_mut(entity).insert(GlobalTransform::default());
    let cursor = Vec2::new(2180.0, 1050.0);
    let mut window = Window { resolution: (3840, 2160).into(), focused: true, ..default() };
    window.set_cursor_position(Some(cursor));
    let window_id = app.world_mut().spawn(window).id();
    app.update();
    fn sync(app: &mut App, id: Entity, pixels: UVec2) {
        let t = *app.world().get::<Transform>(id).unwrap();
        let Projection::Orthographic(p) = app.world().get::<Projection>(id).unwrap() else { panic!("projection") };
        let bevy::camera::ScalingMode::FixedVertical { viewport_height: height } = p.scaling_mode else { panic!("height") };
        let half = Vec2::new(height * pixels.x as f32 / pixels.y as f32, height) * 0.5;
        let clip = OrthographicProjection { area: Rect::from_corners(-half, half), ..p.clone() }.get_clip_from_view();
        *app.world_mut().get_mut::<GlobalTransform>(id).unwrap() = GlobalTransform::from(t);
        app.world_mut().get_mut::<Camera>(id).unwrap().computed.clip_from_view = clip;
    }
    sync(&mut app, entity, pixels);
    let camera = app.world().get::<Camera>(entity).unwrap();
    let gt = app.world().get::<GlobalTransform>(entity).unwrap();
    let ray = camera.viewport_to_world(gt, cursor).unwrap();
    let y = app.world().resource::<Scene>().sim.ground_level() as f32;
    let point = ray.origin + *ray.direction * ((y - ray.origin.y) / ray.direction.y);
    let before = camera.world_to_viewport(gt, point).unwrap();
    for amount in [2.0, 24.0] {
        app.world_mut().write_message(MouseWheel { unit: MouseScrollUnit::Line,
            x: 0.0, y: amount, window: window_id, phase: bevy::input::touch::TouchPhase::Moved });
        app.update();
        sync(&mut app, entity, pixels);
        let after = app.world().get::<Camera>(entity).unwrap().world_to_viewport(
            app.world().get::<GlobalTransform>(entity).unwrap(), point).unwrap();
        assert!(before.distance(after) < 20.0, "zoom moved focus {before:?} to {after:?}");
    }
    assert!(app.world().resource::<Workshop>().zoom < 0.02);
    let Projection::Orthographic(p) = app.world().get::<Projection>(entity).unwrap() else { panic!("projection") };
    let bevy::camera::ScalingMode::FixedVertical { viewport_height } = p.scaling_mode else { panic!("height") };
    assert!(viewport_height < 100.0, "close battle view remains too wide: {viewport_height}");
}

#[test]
fn battle_camera_reaches_low_angle_and_stays_outside_terrain_and_units() {
    use modding::range::{RangeBlock, RangeUnitDef, RangeUnitKind};
    let offset = orbit_offset_mode(Vec3::new(-155.0, 420.0, 320.0), 0.0, -1.5, false, true);
    let angle = offset.y.atan2(Vec2::new(offset.x, offset.z).length()).to_degrees();
    assert!((2.9..=3.1).contains(&angle), "minimum angle: {angle}");
    let editor = orbit_offset_mode(Vec3::new(-155.0, 420.0, 320.0), 0.0, -1.5, true, true);
    assert!((editor.y.atan2(Vec2::new(editor.x, editor.z).length()).to_degrees() - 5.0).abs() < 0.1);
    let mut layout = modding::laboratory::Definition::stock().layout;
    layout.battle = true;
    layout.size = [640, 192, 640];
    layout.clear_min = [1, 1]; layout.clear_max = [639, 639];
    layout.gun = [32, 24, 64]; layout.gun_point = true; layout.target = [90, 16, 64];
    layout.blocks = vec![RangeBlock { min: [100, 16, 100], max: [160, 96, 160], material: 1 }];
    layout.units = vec![RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [320, 16, 320], weapon: None }];
    let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
    sim.set_physics_workers(1); sim.set_navigation_workers(1);
    let inside = Vec3::new(130.0, 30.0, 130.0);
    let cleared = battle_camera_clearance(&sim, inside);
    assert!(cleared.y >= sim_core::blast::motion::floor(&sim.world, 130, 130) as f32 + 3.0);
    let free = Vec3::new(130.0, 150.0, 130.0);
    assert_eq!(battle_camera_clearance(&sim, free), free);
    let u = &sim.units[0];
    let (lo, hi) = u.bounds();
    let solid = (lo[1].max(20)..hi[1]).find_map(|y| (lo[0]..hi[0]).find_map(|x|
        (lo[2]..hi[2]).find_map(|z| u.solid([x,y,z]).then_some([x,y,z])))).expect("tank has voxels");
    let eye = Vec3::new(solid[0] as f32 + 0.1, solid[1] as f32 + 0.1, solid[2] as f32 + 0.1);
    let cleared = battle_camera_clearance(&sim, eye);
    assert!(cleared.y >= hi[1] as f32 + 3.0, "camera remains inside the tank: {solid:?}, {cleared:?}");
}

#[test]
fn commander_start_centres_camera_on_allied_spawn_once() {
    use modding::range::{RangeBlock, RangeUnitDef, RangeUnitKind};
    let mut layout = modding::laboratory::Definition::stock().layout;
    layout.battle = true; layout.size = [640, 192, 640];
    layout.clear_min = [1, 1]; layout.clear_max = [639, 639];
    layout.gun = [32, 24, 64]; layout.gun_point = true; layout.target = [90, 16, 64];
    layout.blocks = vec![RangeBlock { min: [0,0,0], max: [640,16,640], material: 1 }];
    layout.units = vec![RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [440,16,400], weapon: None },
        RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [120,16,120], weapon: None }];
    let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    let mut workshop = Workshop::new(Some(layout.clone()), false);
    workshop.initial_commander_focus = Some(layout.units[0].at);
    let mut app = panel::hud::tests::app_with_scene(sim, workshop);
    let entity = framing_camera(&mut app);
    let pixels = UVec2::new(3840, 2160);
    viewport(&mut app, entity, pixels);
    app.update();
    let ui = panel::hud::scale(pixels.as_vec2());
    let centre = Vec2::new(pixels.x as f32 * 0.5, (pixels.y as f32 + (72.0 - 238.0) * ui) * 0.5);
    let commander = Vec3::new(440.0, 34.0, 400.0);
    let pixel = project(&app, entity, pixels, commander);
    assert!(pixel.distance(centre) < 2.0, "commander start not centred: {pixel:?} vs {centre:?}");
    assert!(app.world().resource::<Workshop>().initial_commander_focus.is_none());
    let pan = app.world().resource::<Workshop>().pan;
    app.world_mut().resource_mut::<Workshop>().pan_by(Vec2::new(-40.0, 0.0));
    app.update();
    assert_ne!(app.world().resource::<Workshop>().pan, pan, "camera must not keep snapping back");
}
