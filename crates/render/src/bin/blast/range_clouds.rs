//! Project the cloud deck onto the range's existing sun. Binding-array
//! support is adapter-specific. The legacy approximation remains active
//! until Bevy actually extracts a texture index for this sun.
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

pub(super) fn synchronize(
    capable: Option<Res<Supported>>,
    gas: Res<GasInput>,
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
        && p.world_quality.z > 1.5
        && p.key_rgb.w > 0.
        && p.sun.y > 0.1
        && matches!(*mood, Mood::Golden | Mood::Dusk);
    for (entity, mut pose, state, other) in &mut suns {
        if !active {
            if let Some(state) = state {
                pose.translation = state.original_translation;
                pose.scale = state.original_scale;
                commands
                    .entity(entity)
                    .remove::<(DirectionalLightTexture, Projection)>();
            }
            continue;
        }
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
        let (centre, scale) = clouds::placement(p.sun.truncate(), p.world_quality.y);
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
    fn only_a_supported_range_sun_projects_and_restores_its_original_placement() {
        let mut app = App::new();
        app.insert_resource(Mood::Golden)
            .init_resource::<Assets<Image>>();
        let mut gas = GasInput::default();
        Mood::Golden.for_site(render::look::scene(), &mut gas.params, true);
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
        app.insert_resource(Mood::Overcast);
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<DirectionalLightTexture>(entity).is_none());
        app.insert_resource(Mood::Dusk);
        app.update();
        assert_eq!(
            app.world()
                .get::<DirectionalLightTexture>(entity)
                .unwrap()
                .image
                .id(),
            image
        );
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .z = 1.;
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&original));
        assert!(app.world().get::<Projection>(entity).is_none());
    }
}
