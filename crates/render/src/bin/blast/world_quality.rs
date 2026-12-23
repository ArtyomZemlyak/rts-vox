//! Publish camera-independent rendering choices before extraction, including paused F3.
use super::*;
use bevy::camera::Exposure;
use bevy::light::{AtmosphereEnvironmentMapLight, SunDisk};
use bevy::render::view::ColorGrading;
use render::world_light::Mood;

/// Apply local lighting on map entry and restore the stock mood on exit,
/// including for sessions started in the menu. Keeping the scene override
/// unchanged avoids leaking the range sun into other labs and previews.
pub fn sync_lighting(
    scene: Res<Scene>,
    mood: Res<Mood>,
    mut gas: ResMut<GasInput>,
    mut last: Local<Option<(u64, Mood, bool)>>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), With<SunDisk>>,
    mut cameras: Query<(&mut Exposure, &mut AtmosphereEnvironmentMapLight, &mut ColorGrading), With<GasCamera>>,
) {
    if last.is_some_and(|(generation, prev, _)| generation == scene.generation && prev == *mood) {
        return;
    }
    let active = *mood != Mood::Legacy && scene.sim.layout.as_ref().is_some_and(world_bindings::proving_ground);
    let was_active = last.is_some_and(|(_, _, enabled)| enabled);
    *last = Some((scene.generation, *mood, active));
    if !active && !was_active {
        return;
    }
    let sc = mood.for_site(look::scene(), &mut gas.params, active);
    for (mut sun, mut pose) in &mut suns {
        sun.color = Color::srgb(sc.sun_srgb[0], sc.sun_srgb[1], sc.sun_srgb[2]);
        sun.illuminance = sc.sun_lux;
        pose.look_to(-gas.params.sun.truncate(), Vec3::Y);
    }
    for (mut exposure, mut sky, mut grade) in &mut cameras {
        exposure.ev100 = sc.ev100;
        sky.intensity = sc.sky_ibl;
        *grade = presentation::grading(sc.grade);
    }
}

pub fn publish(
    scene: Res<Scene>,
    mood: Res<Mood>,
    mut gas: ResMut<GasInput>,
) {
    let p = &mut gas.params;
    let modern = *mood != Mood::Legacy;
    // Decouple F3 unit model mode (`PolygonModels`) from world rendering so
    // switching units to Classic voxels keeps 3D WKM3 props, PBR terrain,
    // optical water, village/combat lights, and heat-haze intact (`NEW-P1-06`).
    p.world_quality.x =
        if modern && p.look.y == 0.0 && p.section.truncate().length_squared() < 0.5 {
            1.0
        } else {
            0.0
        };
    p.world_quality.y = water::water_sim_time(&scene);
    p.world_quality.z = if !modern {
        0.0
    } else if p.world_quality.x > 0.5
        && scene.sim.layout.as_ref().is_some_and(world_bindings::proving_ground)
    {
        2.0
    } else {
        1.0
    };
}
