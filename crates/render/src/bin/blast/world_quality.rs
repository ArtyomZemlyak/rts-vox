//! Publish camera-independent rendering choices before extraction, including paused F3.
use super::*;
use render::world_light::Mood;

pub fn publish(
    scene: Res<Scene>,
    models: Res<PolygonModels>,
    mood: Res<Mood>,
    mut gas: ResMut<GasInput>,
) {
    let p = &mut gas.params;
    let modern = *mood != Mood::Legacy;
    p.world_quality.x =
        if modern && models.0 && p.look.y == 0.0 && p.section.truncate().length_squared() < 0.5 {
            1.0
        } else {
            0.0
        };
    p.world_quality.y = water::water_sim_time(&scene);
    p.world_quality.z = if modern { 1.0 } else { 0.0 };
}
