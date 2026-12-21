use bevy::prelude::*;

pub fn wind(anchor: Vec3, t: f32, height: f32) -> Quat {
    let phase = anchor.x * 0.027 + anchor.z * 0.041;
    let angle = 0.012 * (1.7 * t + phase).sin() + 0.004 * (4.1 * t + phase).sin();
    let limit = 0.45 / height.max(1.0);
    Quat::from_axis_angle(Vec3::new(0.6, 0.0, -0.8), angle.clamp(-limit, limit))
}

pub fn pine_lod(pixels: f32, previous: usize) -> usize {
    let factor = |i| if previous <= i { 0.85 } else { 1.15 };
    if pixels > 80.0 * factor(0) {
        0
    } else if pixels > 24.0 * factor(1) {
        1
    } else {
        2
    }
}

#[test]
fn world_props_wind_freezes_at_simulation_time_and_lod_has_hysteresis() {
    let anchor = Vec3::new(10., 0., 12.);
    let pose = wind(anchor, 1.25, 36.);
    assert_eq!(pose, wind(anchor, 1.25, 36.));
    assert_ne!(pose, wind(anchor, 1.38, 36.));
    assert!((pose * Vec3::Y * 36. - Vec3::Y * 36.).length() <= 0.451);
    assert_eq!(pine_lod(80., 0), 0);
    assert_eq!(pine_lod(80., 1), 1);
}
