//! Publish camera-independent rendering choices before extraction, including paused F3.
use super::*;
use render::world_light::Mood;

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
    p.world_quality.z = if modern { 1.0 } else { 0.0 };
}
