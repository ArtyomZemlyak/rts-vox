use super::super::{Batch, GasCamera, GasInput, Plant, animate, refresh_plant_budget};
use super::{MAX_PROPS, Pose, Probe, WindRows};
use bevy::prelude::*;

#[test]
fn dense_selection_is_never_truncated_and_empty_pages_drop_ids() {
    let mut list = WindRows::default();
    list.rebuild(16);
    for _ in 0..2 {
        list.include(Entity::PLACEHOLDER);
    }
    assert_eq!(list.sparse().unwrap().len(), 2);
    for _ in 0..2 {
        list.include(Entity::PLACEHOLDER);
        assert!(list.sparse().is_none());
    }
    list.rebuild(MAX_PROPS * 8);
    for _ in 0..=MAX_PROPS / 8 {
        list.include(Entity::PLACEHOLDER);
    }
    assert!(list.sparse().is_none());
    list.rebuild(0);
    assert!(list.sparse().unwrap().is_empty());
}

fn projection(height: f32) -> Projection {
    Projection::Orthographic(OrthographicProjection {
        scaling_mode: bevy::camera::ScalingMode::FixedVertical {
            viewport_height: height,
        },
        ..OrthographicProjection::default_3d()
    })
}

fn spawn_pair(app: &mut App, x: f32, visibility: Visibility) -> [Entity; 2] {
    [false, true].map(|trunk| {
        app.world_mut()
            .spawn((
                Mesh3d::default(),
                Transform::from_xyz(x, 0., 0.),
                visibility,
                Plant {
                    pine: !trunk,
                    trunk,
                    lod: 2,
                    rigid: false,
                    stem: None,
                    fixed_form: None,
                    rest: Quat::from_rotation_y(1.),
                    wind_tick: i32::MIN,
                    base_scale: Vec3::new(12., 28., 12.),
                    crown_gain: 1.,
                },
            ))
            .id()
    })
}

fn fixture() -> (App, Entity, [Entity; 2]) {
    let mut app = App::new();
    let mut batch = Batch::default();
    batch.scattered_forest = true;
    batch.generation = Some(7);
    app.insert_resource(GasInput::default())
        .insert_resource(batch)
        .add_systems(Update, animate);
    let camera = app
        .world_mut()
        .spawn((GasCamera, Transform::IDENTITY, projection(108.)))
        .id();
    for i in 1..=8 {
        spawn_pair(&mut app, i as f32 * 12., Visibility::Hidden);
    }
    let active = spawn_pair(&mut app, 0., Visibility::Inherited);
    (app, camera, active)
}

fn advance(app: &mut App, t: f32) {
    app.world_mut()
        .resource_mut::<GasInput>()
        .params
        .world_quality
        .y = t;
    app.update();
}

fn check_pair(app: &App, pair: [Entity; 2], t: f32) {
    for id in pair {
        let tr = app.world().get::<Transform>(id).unwrap();
        let plant = app.world().get::<Plant>(id).unwrap();
        let expected =
            render::world_props::instances::wind(tr.translation, t, tr.scale.y) * plant.rest;
        assert_eq!(tr.rotation, expected);
        assert_eq!(plant.wind_tick, (30. * t) as i32);
    }
}

#[test]
fn offscreen_wind_survives_pan_and_paused_rebuild_then_stops_below_threshold() {
    let (mut app, camera, pair) = fixture();
    advance(&mut app, 0.);
    check_pair(&app, pair, 0.);
    // Force a rebuild with the same wind tick. Both rows must be retained.
    *app.world_mut().get_mut::<Projection>(camera).unwrap() = projection(120.);
    advance(&mut app, 0.);
    *app.world_mut().get_mut::<Transform>(camera).unwrap() =
        Transform::from_xyz(8800., 10., 5000.).with_rotation(Quat::from_rotation_y(0.6));
    advance(&mut app, 1.);
    check_pair(&app, pair, 1.);
    *app.world_mut().get_mut::<Projection>(camera).unwrap() = projection(2160.);
    advance(&mut app, 2.);
    advance(&mut app, 3.);
    check_pair(&app, pair, 1.);
    *app.world_mut().get_mut::<Projection>(camera).unwrap() = projection(108.);
    advance(&mut app, 3.);
    check_pair(&app, pair, 3.);
}

#[test]
fn transfer_damage_and_map_change_refresh_sparse_rows_with_constant_count() {
    let (mut app, _, mut pair) = fixture();
    advance(&mut app, 0.);
    for id in pair {
        *app.world_mut().get_mut::<Visibility>(id).unwrap() = Visibility::Hidden;
    }
    refresh_plant_budget();
    advance(&mut app, 1.);
    advance(&mut app, 3.);
    check_pair(&app, pair, 0.);
    for id in pair {
        *app.world_mut().get_mut::<Visibility>(id).unwrap() = Visibility::Inherited;
    }
    refresh_plant_budget();
    advance(&mut app, 3.);
    check_pair(&app, pair, 3.);
    for switch_map in [false, true] {
        for id in pair {
            app.world_mut().entity_mut(id).despawn();
        }
        pair = spawn_pair(&mut app, 200., Visibility::Inherited);
        if switch_map {
            app.world_mut().resource_mut::<Batch>().generation = Some(8);
        } else {
            app.world_mut().resource_mut::<GasInput>().prop_revision += 1;
        }
        advance(&mut app, 3.);
        check_pair(&app, pair, 3.);
    }
}

#[test]
fn perspective_distance_still_controls_wind_without_zoom() {
    let (mut app, camera, pair) = fixture();
    *app.world_mut().get_mut::<Projection>(camera).unwrap() = Projection::Perspective(default());
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation
        .z = 20_000.;
    advance(&mut app, 0.);
    advance(&mut app, 1.);
    for id in pair {
        assert_eq!(app.world().get::<Plant>(id).unwrap().wind_tick, i32::MIN);
    }
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation
        .z = 20.;
    advance(&mut app, 1.);
    check_pair(&app, pair, 1.);
}

#[test]
fn operation_estimate_counts_paused_pan_sparse_tick_and_dense_tick() {
    let mut p = Probe::default();
    let a = Pose::of(&Transform::IDENTITY);
    let b = Pose::of(&Transform::from_xyz(1., 0., 0.));
    p.record(a, 100, false, false, None);
    p.record(b, 100, true, true, Some(10));
    p.record(b, 100, true, false, Some(10));
    p.record(b, 100, false, false, Some(10));
    p.record(b, 100, true, false, None);
    assert_eq!((p.rebuilds, p.pans, p.sparse), (2, 1, 1));
    assert_eq!((p.visits, p.previous_visits), (510, 800));
}
