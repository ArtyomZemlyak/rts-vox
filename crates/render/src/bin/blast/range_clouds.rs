//! Project the cloud deck onto the range's existing sun. Binding-array
//! support is adapter-specific. Without a projector, Overcast keeps its
//! uniform solar term. Golden and Dusk retain their analytical fallback.
use super::GasInput;
use bevy::{
    light::{DirectionalLightTexture, SunDisk},
    pbr::decal::clustered::clustered_decals_are_usable,
    prelude::*,
    render::renderer::{RenderAdapter, RenderDevice},
};
use render::{gas::clouds, world_light::Mood};

#[derive(Resource)]
pub(super) struct Supported;

pub(super) fn detect(
    mut commands: Commands,
    device: Option<Res<RenderDevice>>,
    adapter: Option<Res<RenderAdapter>>,
) {
    if let (Some(device), Some(adapter)) = (device, adapter) {
        if clustered_decals_are_usable(&device, &adapter) {
            commands.insert_resource(Supported);
        }
    }
}

#[derive(Component)]
pub(super) struct Projection {
    original_translation: Vec3,
    original_scale: Vec3,
}

fn active_pivot(p: &render::gas::GasParams, scene: Option<&super::Scene>) -> Vec3 {
    if p.reference_layout() {
        return clouds::PIVOT;
    }
    let ground_y = if p.terrain_wrap.w > 0. {
        p.terrain_wrap.w - 1.
    } else if let Some(scene) = scene {
        scene.sim.ground_level() as f32
    } else if p.terrain.x > 0. && p.terrain.z > 0. {
        p.terrain_origin.y + sim_core::blast::FLOOR as f32
    } else {
        sim_core::blast::FLOOR as f32
    };
    if p.distant.w >= 0.5 && p.distant_bounds.x > 0. && p.distant_bounds.z > 0. {
        Vec3::new(p.distant_bounds.x * 0.5, ground_y, p.distant_bounds.z * 0.5)
    } else if p.terrain.x > 0. && p.terrain.z > 0. {
        Vec3::new(
            p.terrain_origin.x + p.terrain.x * 0.5,
            ground_y,
            p.terrain_origin.z + p.terrain.z * 0.5,
        )
    } else if let Some(scene) = scene {
        clouds::map_pivot(scene.sim.size(), ground_y)
    } else {
        clouds::map_pivot(modding::range::stock_size(), ground_y)
    }
}

pub(super) fn synchronize(
    capable: Option<Res<Supported>>,
    gas: Res<GasInput>,
    scene: Option<Res<super::Scene>>,
    mood: Res<Mood>,
    mut commands: Commands,
    mut suns: Query<
        (
            Entity,
            &mut Transform,
            Option<&Projection>,
            Option<&DirectionalLightTexture>,
        ),
        With<SunDisk>,
    >,
    mut images: ResMut<Assets<Image>>,
    mut cookie: Local<Option<Handle<Image>>>,
) {
    let p = &gas.params;
    let active = capable.is_some()
        && p.world_quality.x > 0.5
        && p.key_rgb.w > 0.
        && p.sun.y > 0.1
        && matches!(*mood, Mood::Golden | Mood::Dusk | Mood::Overcast);
    let pivot = active.then(|| active_pivot(p, scene.as_deref()));
    for (entity, mut pose, state, other) in &mut suns {
        let Some(pivot) = pivot else {
            if let Some(state) = state {
                pose.translation = state.original_translation;
                pose.scale = state.original_scale;
                commands
                    .entity(entity)
                    .remove::<(DirectionalLightTexture, Projection)>();
            }
            continue;
        };
        if state.is_none() {
            if other.is_some() {
                continue;
            }
            let image = cookie.get_or_insert_with(|| images.add(clouds::cookie()));
            commands.entity(entity).insert((
                Projection {
                    original_translation: pose.translation,
                    original_scale: pose.scale,
                },
                DirectionalLightTexture {
                    image: image.clone(),
                    tiled: true,
                },
            ));
        }
        let (centre, scale) = clouds::placement_at(pivot, p.sun.truncate(), p.world_quality.y);
        if pose.translation != centre || pose.scale != scale {
            pose.translation = centre;
            pose.scale = scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_modern_suns_project_across_pg_and_non_pg_maps_and_restore_placement() {
        let mut app = App::new();
        app.insert_resource(Mood::Golden)
            .init_resource::<Assets<Image>>();
        let mut gas = GasInput::default();
        Mood::Golden.for_site(render::look::scene(), &mut gas.params, true);
        gas.params.world_quality.x = 1.;
        gas.params.world_quality.z = 2.;
        app.insert_resource(gas).add_systems(Update, synchronize);
        let sun = || SunDisk {
            angular_size: 0.01,
            intensity: 1.,
        };
        let original = Transform::from_xyz(8., 3., 5.)
            .with_scale(Vec3::splat(1.5))
            .looking_to(-Vec3::X, Vec3::Y);
        let entity = app.world_mut().spawn((sun(), original)).id();
        let other = app
            .world_mut()
            .spawn((
                sun(),
                original,
                DirectionalLightTexture {
                    image: default(),
                    tiled: false,
                },
            ))
            .id();
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_none());
        app.insert_resource(Supported);
        app.update();
        let live = *app.world().get::<Transform>(entity).unwrap();
        assert_eq!(live.translation, clouds::PIVOT);
        assert_eq!(live.rotation, original.rotation);
        let image = app
            .world()
            .get::<DirectionalLightTexture>(entity)
            .unwrap()
            .image
            .id();
        assert_eq!(app.world().get::<Transform>(other), Some(&original));
        assert!(
            !app.world()
                .get::<DirectionalLightTexture>(other)
                .unwrap()
                .tiled
        );
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&live));
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .y = 2.;
        app.update();
        assert_eq!(
            app.world().get::<Transform>(entity).unwrap().translation - live.translation,
            Vec3::new(42., 0., 24.)
        );

        // Non-PG modern map (`world_quality.x = 1., world_quality.z = 1.`) centres on `[size[0]*0.5, ground_y, size[2]*0.5]`.
        let alpine = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../data/range-alpine-pass.ron"
        ))
        .unwrap();
        let sim =
            sim_core::blast::BlastRange::with_layout(super::super::config(false, false), alpine)
                .unwrap();
        app.insert_resource(super::super::Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            Mood::Golden.for_site(render::look::scene(), &mut g.params, false);
            g.params.world_quality.x = 1.;
            g.params.world_quality.y = 0.;
            g.params.world_quality.z = 1.;
        }
        app.update();
        assert_eq!(
            app.world().get::<Transform>(entity).unwrap().translation,
            Vec3::new(5000., 272., 5000.)
        );
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_some());

        app.insert_resource(Mood::Overcast);
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            Mood::Overcast.for_site(render::look::scene(), &mut g.params, false);
            g.params.world_quality.x = 1.;
        }
        app.update();
        let deck = app.world().get::<DirectionalLightTexture>(entity).unwrap();
        assert!(deck.tiled);
        assert_eq!(deck.image.id(), image);
        assert!(app.world().get::<Projection>(entity).is_some());
        assert_eq!(app.world().get::<Transform>(other), Some(&original));
        // Diagnostic/section views relinquish the exact original pose.
        app.world_mut().resource_mut::<GasInput>().params.world_quality.x = 0.;
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_none());
        app.world_mut().resource_mut::<GasInput>().params.world_quality.x = 1.;
        app.world_mut().remove_resource::<Supported>();
        app.update();
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_none());
        app.insert_resource(Supported);
        app.update();
        assert_eq!(app.world().get::<DirectionalLightTexture>(entity).unwrap().image.id(), image);
        app.insert_resource(Mood::Legacy);
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_none());
        app.insert_resource(Mood::Dusk);
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            Mood::Dusk.for_site(render::look::scene(), &mut g.params, false);
            g.params.world_quality.x = 1.;
            g.params.world_quality.y = 1.;
            g.params.world_quality.z = 1.;
        }
        app.update();
        assert_eq!(
            app.world()
                .get::<DirectionalLightTexture>(entity)
                .unwrap()
                .image
                .id(),
            image
        );
        assert_eq!(
            app.world().get::<Transform>(entity).unwrap().translation,
            Vec3::new(5021., 272., 5012.)
        );
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.;
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<Projection>(entity).is_none());
    }

    #[test]
    fn active_pivot_ignores_inactive_distant_bounds_and_keeps_pack_datum_coherent() {
        let mut p = render::gas::GasParams::default();
        p.world_quality = Vec4::new(1., 0., 1., 0.);
        p.terrain_wrap.w = 273.;
        p.distant = Vec4::new(625., 625., 16., 1.);
        p.distant_bounds = Vec4::new(10_000., 1024., 10_000., 1.);
        p.terrain = Vec4::new(1280., 256., 1280., 0.);
        p.terrain_origin = Vec4::new(1600., 160., 2400., 400.);
        assert_eq!(active_pivot(&p, None), Vec3::new(5000., 272., 5000.));

        // Switching to a <= 1280 map sets `distant.w = 0` and local terrain `[640, 192, 640]`.
        // Even if `distant_bounds` were non-zero, gating on `distant.w >= 0.5` anchors at `(320, 16, 320)`.
        p.distant = Vec4::ZERO;
        p.terrain_wrap.w = 17.;
        p.terrain = Vec4::new(640., 192., 640., 0.);
        p.terrain_origin = Vec4::ZERO;
        assert_eq!(active_pivot(&p, None), Vec3::new(320., 16., 320.));
        p.distant_bounds = Vec4::ZERO;
        assert_eq!(active_pivot(&p, None), Vec3::new(320., 16., 320.));

        // `--pack` studio mode sets `terrain_wrap.w = -1.0` on stock 640x192x640 range (`ground_level = 16`).
        p.terrain_wrap.w = -1.;
        assert_eq!(active_pivot(&p, None), Vec3::new(320., 16., 320.));

        let cover = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../data/range-cover.ron"
        ))
        .unwrap();
        let sim =
            sim_core::blast::BlastRange::with_layout(super::super::config(false, false), cover)
                .unwrap();
        let scene = super::super::Scene {
            sim,
            generation: 2,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        assert_eq!(active_pivot(&p, Some(&scene)), Vec3::new(320., 16., 320.));
    }
}
