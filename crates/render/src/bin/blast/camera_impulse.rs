//! Absolute, simulation-aged camera displacement. Never feed back into aim or UI.
use super::*;
use fire::timeline::{Kind, Timeline};

#[derive(Resource, Default, Clone, Copy)]
pub(super) struct ImpulseState {
    pub unshaken: Option<(Entity, Transform)>,
    pub focus: Vec3,
    pub ortho_height: f32,
    pub pilot: bool,
    pub active: bool,
}

fn sample(events: &Timeline, now: f32, focus: Vec3, pilot: bool, paused: bool) -> Vec2 {
    if paused {
        return Vec2::ZERO;
    }
    let mut sum = Vec2::ZERO;
    let radius = if pilot { 230.0 } else { 520.0 };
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
        let falloff = (1.0 - focus.distance(e.at) / radius).max(0.0);
        let mut h = e.seed ^ 0x9e37_79b9;
        h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
        h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
        h ^= h >> 16;
        let phase_x = (h & 255) as f32 * 0.024543693;
        let phase_y = ((h >> 8) & 255) as f32 * 0.024543693;
        let gain = strength * falloff * falloff * (-9.5 * age).exp() * (1.0 - age / 0.52);
        sum += Vec2::new(
            (age * 38.0 + phase_x).sin() * 0.68,
            (age * 33.5 + phase_y).cos(),
        ) * gain;
    }
    sum.clamp_length_max(1.0)
}

fn apply_delta(delta: Vec2, tr: &mut Transform, pilot: bool, ortho_height: f32) {
    if delta == Vec2::ZERO {
        return;
    }
    if pilot {
        // Translational cockpit jolt + subtle horizon roll keep the forward
        // barrel/aim axis invariant so distant reticles never diverge.
        tr.translation += tr.rotation * Vec3::new(delta.x * 0.16, delta.y * 0.22, 0.0);
        tr.rotation *= Quat::from_rotation_z(-delta.x * 0.0042);
    } else {
        let scale = (ortho_height / 220.0).clamp(0.40, 3.2);
        tr.translation += tr.rotation * delta.extend(0.0) * (0.82 * scale);
    }
}

/// Restore the unshaken camera pose at the start of the next frame before any
/// input picking (`viewport_to_world`), HUD projection, or billboard pass runs.
pub(super) fn restore(
    mut state: ResMut<ImpulseState>,
    mut cameras: Query<(&mut Transform, &mut GlobalTransform), With<GasCamera>>,
) {
    if let Some((entity, saved)) = state.unshaken.take() {
        if let Ok((mut tr, mut gtr)) = cameras.get_mut(entity) {
            *tr = saved;
            *gtr = GlobalTransform::from(saved);
        }
    }
}

/// Apply display-only camera impulse in `PostUpdate` right before transform
/// propagation so `Update` picking, aim, and UI always observe the clean pose.
pub(super) fn post_apply(
    scene: Res<Scene>,
    fx: Res<fire::Effects>,
    mut state: ResMut<ImpulseState>,
    mut cameras: Query<(Entity, &mut Transform), With<GasCamera>>,
) {
    if !state.active {
        return;
    }
    let Some((entity, mut tr)) = cameras.iter_mut().next() else {
        return;
    };
    let delta = sample(
        &fx.timeline,
        water::water_sim_time(&scene),
        state.focus,
        state.pilot,
        scene.paused,
    );
    if delta != Vec2::ZERO {
        state.unshaken = Some((entity, *tr));
        apply_delta(delta, &mut tr, state.pilot, state.ortho_height);
    }
}

#[test]
fn camera_impulse_damps_and_is_silent_on_pause() {
    let mut t = Timeline::default();
    for i in 0..40 {
        t.push(Kind::Blast, i * 257, Vec3::ZERO, Vec3::Y, 10.0, 0.0);
    }
    let at = |age, paused| sample(&t, age, Vec3::ZERO, true, paused).length();
    assert!(at(0.0, false) > 0.0 && at(0.0, false) <= 1.00001);
    assert!(at(0.45, false) < 0.1);
    assert_eq!(at(0.0, true), 0.0);
    assert_eq!(at(0.55, false), 0.0);
}

#[test]
fn ortho_impulse_measures_from_focus_preserves_pilot_forward_and_randomized_y_phase() {
    let mut t_a = Timeline::default();
    let mut t_b = Timeline::default();
    let focus = Vec3::new(320.0, 20.0, 320.0);
    t_a.push(Kind::Blast, 0x0105, focus + Vec3::X * 24.0, Vec3::Y, 12.0, 0.0);
    t_b.push(Kind::Blast, 0x5705, focus + Vec3::X * 24.0, Vec3::Y, 12.0, 0.0);
    // Ortho camera eye may sit 3000u away, but distance is measured from battlefield focus.
    let d_a = sample(&t_a, 0.03, focus, false, false);
    let d_b = sample(&t_b, 0.03, focus, false, false);
    assert!(d_a.length() > 0.25, "ortho blast near focus must produce shake");
    assert!((d_a.y - d_b.y).abs() > 0.02, "Y impulse phase must vary across seeds");

    let base = Transform::from_xyz(100.0, 30.0, 100.0).looking_at(focus, Vec3::Y);
    let mut pilot_tr = base;
    apply_delta(d_a, &mut pilot_tr, true, 220.0);
    let forward_before = base.rotation * -Vec3::Z;
    let forward_after = pilot_tr.rotation * -Vec3::Z;
    assert!(
        forward_before.dot(forward_after) > 0.99999,
        "pilot cockpit jolt/roll must preserve forward aim axis"
    );
}
