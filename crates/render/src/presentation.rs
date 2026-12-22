//! Bevy adapter for the established `look` palette and camera effects.
//! Voxel ray passes can participate by publishing depth and normal prepasses.
use crate::{look, occlusion::Occlusion};
use bevy::anti_alias::{contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa};
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::{Atmosphere, AtmosphereEnvironmentMapLight, CascadeShadowConfigBuilder, SunDisk};
use bevy::pbr::{
    AtmosphereSettings, ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel,
};
use bevy::post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter};
use bevy::post_process::dof::{DepthOfField, DepthOfFieldMode};
use bevy::post_process::effect_stack::Vignette;
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};

fn rgb(c: [f32; 3]) -> Color {
    Color::srgb(c[0], c[1], c[2])
}
fn section(s: look::Section) -> ColorGradingSection {
    ColorGradingSection {
        saturation: s.saturation,
        contrast: s.contrast,
        gamma: s.gamma,
        gain: s.gain,
        lift: s.lift,
    }
}
/// Перевод набора `look` в компонент Bevy.
///
/// Публичный, потому что стенды строят свой грейд поверх общей камеры:
/// без него они собирали компонент литералом и молча теряли поля, которых
/// в литерале не оказалось (ADR-268).
pub fn grading(g: look::Grade) -> ColorGrading {
    ColorGrading {
        global: ColorGradingGlobal {
            exposure: g.exposure,
            temperature: g.temperature,
            tint: g.tint,
            hue: 0.0,
            post_saturation: g.post_saturation,
            midtones_range: g.midtones_range.0..g.midtones_range.1,
        },
        shadows: section(g.shadows),
        midtones: section(g.midtones),
        highlights: section(g.highlights),
    }
}
pub fn camera(commands: &mut Commands, entity: Entity, focus: f32) {
    let sc = look::scene();
    let g = sc.grade;
    let v = sc.vignette;
    let o = sc.occlusion;
    let tone = match sc.tonemap {
        look::Tonemap::Aces => Tonemapping::AcesFitted,
        look::Tonemap::AgX => Tonemapping::AgX,
        look::Tonemap::Tony => Tonemapping::TonyMcMapface,
        look::Tonemap::Filmic => Tonemapping::BlenderFilmic,
    };
    commands.entity(entity).insert((
        tone,
        Exposure { ev100: sc.ev100 },
        grading(g),
        Bloom {
            intensity: sc.bloom,
            low_frequency_boost: 0.24,
            low_frequency_boost_curvature: 0.65,
            prefilter: BloomPrefilter {
                threshold: if sc.tonemap == look::Tonemap::AgX { 1.75 } else { 1.80 },
                threshold_softness: 0.10,
            },
            composite_mode: BloomCompositeMode::EnergyConserving,
            ..Bloom::NATURAL
        },
        DepthPrepass,
        NormalPrepass,
        Occlusion {
            radius: o.radius,
            strength: o.strength,
            bias: o.bias,
            power: o.power,
        },
        Vignette {
            intensity: v.intensity,
            radius: v.radius,
            smoothness: v.smoothness,
            roundness: v.roundness,
            color: rgb(v.srgb),
            ..default()
        },
        AtmosphereSettings {
            aerial_view_lut_max_distance: sc.haze_range_m,
            ..default()
        },
        AtmosphereEnvironmentMapLight {
            intensity: sc.sky_ibl,
            size: UVec2::splat(sc.sky_ibl_size),
            ..default()
        },
    ));
    // play also uses this adapter, without GasPlugin. Initialize its
    // perspective camera once, and let blast track later pilot transitions.
    if sc.ssao && !o.on() {
        commands.entity(entity).queue(move |mut camera: EntityWorldMut| {
            if matches!(camera.get::<Projection>(), Some(Projection::Perspective(_))) {
                camera.insert(perspective_ssao(sc.ssao_thickness));
            }
        });
    }
    if sc.smaa {
        commands.entity(entity).insert((Smaa::default(), ContrastAdaptiveSharpening {
            enabled: true,
            sharpening_strength: 0.10,
            denoise: true,
        }));
    }
    if sc.dof_f_stops > 0.0 {
        commands.entity(entity).insert(DepthOfField {
            mode: DepthOfFieldMode::Gaussian,
            focal_distance: focus,
            aperture_f_stops: sc.dof_f_stops,
            max_depth: 1000.0,
            ..default()
        });
    }
}
pub fn daylight(commands: &mut Commands, mediums: &mut Assets<ScatteringMedium>, ground: f32) {
    daylight_scaled(
        commands,
        mediums,
        ground,
        look::scene().haze_metres_per_voxel,
        1280.0,
    );
}

/// The game uses physical metres; compact showcase scenes keep their art scale.
pub fn daylight_scaled(
    commands: &mut Commands,
    mediums: &mut Assets<ScatteringMedium>,
    ground: f32,
    metres: f32,
    shadow_range: f32,
) {
    let sc = look::scene();
    let k = 1.0 / metres;
    let mut earth = Atmosphere::earth(mediums.add(ScatteringMedium::earth(256, 256)));
    // Sunlit-earth bounce albedo lifts the lower IBL hemisphere so dark metallic hulls,
    // tracks, wheel wells, and shadowed facades keep crisp form instead of crushing to black.
    earth.ground_albedo = Vec3::new(0.22, 0.20, 0.17);
    let atmo = commands.spawn(earth).id();
    commands.entity(atmo).insert(GlobalTransform::from(
        Transform::from_scale(Vec3::splat(k)).with_translation(Vec3::new(
            0.0,
            ground - 6_360_000.0 * k,
            0.0,
        )),
    ));
    commands.spawn((
        DirectionalLight {
            color: rgb(sc.sun_srgb),
            illuminance: sc.sun_lux,
            shadow_maps_enabled: true,
            shadow_depth_bias: 0.04,
            shadow_normal_bias: 0.9,
            ..default()
        },
        SunDisk {
            angular_size: sc.sun_disk_size,
            intensity: sc.sun_disk_intensity,
        },
        Transform::default().looking_to(Vec3::from(look::sun_dir()), Vec3::Y),
        CascadeShadowConfigBuilder {
            num_cascades: 4,
            minimum_distance: 1.0,
            first_cascade_far_bound: 100.0,
            maximum_distance: shadow_range,
            overlap_proportion: 0.2,
        }
        .build(),
    ));
}

fn perspective_ssao(thickness: f32) -> ScreenSpaceAmbientOcclusion {
    ScreenSpaceAmbientOcclusion {
        quality_level: ScreenSpaceAmbientOcclusionQualityLevel::High,
        constant_object_thickness: thickness,
    }
}

// Run after the final camera override. The gas and contact passes own their
// prepasses independently of the perspective-only Bevy SSAO component.
pub(crate) fn sync_ssao(
    mut commands: Commands,
    cameras: Query<(Entity, &Projection, Has<ScreenSpaceAmbientOcclusion>, Option<&Occlusion>), With<crate::gas::GasCamera>>,
) {
    let sc = look::scene();
    for (entity, projection, active, contact) in &cameras {
        let custom = contact.is_some_and(|o| o.radius > 0.0 && o.strength > 0.0);
        let enabled = sc.ssao && !custom && matches!(projection, Projection::Perspective(_));
        if enabled && !active {
            commands.entity(entity).insert(perspective_ssao(sc.ssao_thickness));
        } else if active && !enabled {
            commands.entity(entity).remove::<ScreenSpaceAmbientOcclusion>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pilot_round_trip_keeps_contact_and_prepasses() {
        let mut app = App::new();
        app.add_systems(Update, sync_ssao);
        let id = app.world_mut().spawn(crate::gas::GasCamera).id();
        camera(&mut app.world_mut().commands(), id, 100.0);
        app.world_mut().flush();
        for pilot in [false, true, false] {
            let projection = if pilot {
                Projection::Perspective(default())
            } else {
                Projection::Orthographic(OrthographicProjection::default_3d())
            };
            app.world_mut().entity_mut(id).insert(projection);
            app.update();
            let e = app.world().entity(id);
            assert_eq!(e.contains::<ScreenSpaceAmbientOcclusion>(), pilot && look::scene().ssao && !look::scene().occlusion.on());
            assert!(e.contains::<DepthPrepass>() && e.contains::<NormalPrepass>() && e.contains::<Occlusion>());
            assert_eq!(e.contains::<Smaa>(), look::scene().smaa);
            assert_eq!(e.contains::<ContrastAdaptiveSharpening>(), look::scene().smaa);
            let bloom = e.get::<Bloom>().unwrap();
            assert!(matches!(bloom.composite_mode, BloomCompositeMode::EnergyConserving));
            assert!(bloom.prefilter.threshold * (1.0 - bloom.prefilter.threshold_softness) > 1.55);
            if let Some(cas) = e.get::<ContrastAdaptiveSharpening>() {
                assert!(cas.denoise);
                assert!(cas.sharpening_strength <= 0.12);
            }
        }
    }

    #[test]
    fn daylight_atmosphere_lifts_ground_albedo_above_black_crush() {
        let mut world = World::new();
        world.init_resource::<Assets<ScatteringMedium>>();
        world.resource_scope(|world, mut mediums: Mut<Assets<ScatteringMedium>>| {
            let mut cmds = world.commands();
            daylight_scaled(&mut cmds, &mut mediums, 0.0, 1.0, 1280.0);
        });
        world.flush();
        let mut q = world.query::<&Atmosphere>();
        let atmo = q.single(&world).expect("Atmosphere spawned");
        assert!(
            (atmo.ground_albedo - Vec3::new(0.22, 0.20, 0.17)).length() < 1e-5,
            "unexpected ground_albedo: {:?}",
            atmo.ground_albedo
        );
    }
}
