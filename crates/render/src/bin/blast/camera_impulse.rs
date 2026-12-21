//! Absolute, simulation-aged camera displacement. Never feed back into aim or UI.
use super::*;
use fire::timeline::{Kind, Timeline};
fn sample(events: &Timeline, now: f32, eye: Vec3, pilot: bool, paused: bool) -> Vec2 {
    if paused {
        return Vec2::ZERO;
    }
    let mut sum = Vec2::ZERO;
    for e in events
        .events
        .iter()
        .rev()
        .take_while(|e| now - e.born < 0.52)
    {
        let strength = match e.kind {
            Kind::Blast | Kind::Wreck => 1.0,
            Kind::Muzzle => 0.54,
            Kind::Metal => 0.26,
            _ => continue,
        };
        let age = (now - e.born).max(0.0);
        let falloff = (1.0 - eye.distance(e.at) / if pilot { 230.0 } else { 680.0 }).max(0.0);
        let phase = (e.seed & 255) as f32 * 0.02454;
        let gain = strength * falloff * falloff * (-10.5 * age).exp() * (1.0 - age / 0.52);
        sum += Vec2::new((age * 86.0 + phase).sin() * 0.68, (age * 69.0).cos()) * gain;
    }
    sum.clamp_length_max(1.0)
}
pub(super) fn apply(scene: &Scene, fx: &fire::Effects, tr: &mut Transform, pilot: bool) {
    let delta = sample(
        &fx.timeline,
        water::water_sim_time(scene),
        tr.translation,
        pilot,
        scene.paused,
    );
    if pilot {
        tr.rotation *=
            Quat::from_rotation_x(delta.y * 0.0038) * Quat::from_rotation_y(delta.x * 0.0026);
    } else {
        tr.translation += tr.rotation * delta.extend(0.0) * 0.78;
    }
}
#[test]
fn camera_impulse_damps_and_is_silent_on_pause() {
    let mut t = Timeline::default();
    for i in 0..40 {
        t.push(Kind::Blast, i, Vec3::ZERO, Vec3::Y, 10.0, 0.0);
    }
    let at = |age, paused| sample(&t, age, Vec3::ZERO, true, paused).length();
    assert!(at(0.0, false) > 0.0 && at(0.0, false) <= 1.00001);
    assert!(at(0.45, false) < 0.1);
    assert_eq!(at(0.0, true), 0.0);
    assert_eq!(at(0.55, false), 0.0);
}
