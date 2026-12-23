//! Explicit temporal mode for native map inspection. History belongs to the
//! render camera only. Recentring the voxel cache is not a camera cut.
use super::{GasCamera, PolygonModels, Scene};
use bevy::{
    anti_alias::{
        contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa,
        taa::TemporalAntiAliasing,
    },
    prelude::*,
};
use render::world_light::Mood;

#[derive(Clone, Copy)]
struct Shot {
    generation: u64,
    mood: Mood,
    models: bool,
    tick: u32,
    eye: Vec3,
    direction: Quat,
    scale: f32,
    orthographic: bool,
    resolution: Option<UVec2>,
}

/// Treat discontinuous repositioning the same for temporal AA and for
/// directional LOD hysteresis. Quaternion signs do not change orientation.
pub(super) fn camera_cut(
    old_eye: Vec3,
    eye: Vec3,
    old_dir: Quat,
    dir: Quat,
    magnification: f32,
) -> bool {
    eye.distance_squared(old_eye) > 160.0 * 160.0
        || dir.dot(old_dir).abs() < 0.991
        || !(0.8..=1.25).contains(&magnification)
}

impl Shot {
    fn discontinuity(self, last: Self) -> bool {
        self.generation != last.generation
            || self.mood != last.mood
            || self.models != last.models
            || self.tick < last.tick
            || self.orthographic != last.orthographic
            || self.resolution != last.resolution
            || camera_cut(
                last.eye,
                self.eye,
                last.direction,
                self.direction,
                self.scale / last.scale,
            )
    }
}

fn install(mut commands: Commands, cameras: Query<Entity, With<GasCamera>>) {
    for entity in &cameras {
        commands.entity(entity).remove::<Smaa>().insert((
            TemporalAntiAliasing::default(),
            ContrastAdaptiveSharpening {
                sharpening_strength: 0.65,
                ..default()
            },
        ));
    }
}

fn reset_on_cut(
    scene: Res<Scene>,
    mood: Res<Mood>,
    models: Res<PolygonModels>,
    mut last: Local<Option<Shot>>,
    mut cameras: Query<(&Transform, &Camera, &mut TemporalAntiAliasing), With<GasCamera>>,
) {
    let Ok((pose, camera, mut taa)) = cameras.single_mut() else {
        return;
    };
    let clip = camera.clip_from_view();
    let shot = Shot {
        generation: scene.generation,
        mood: *mood,
        models: models.0,
        tick: scene.sim.tick,
        eye: pose.translation,
        direction: pose.rotation,
        scale: clip.y_axis.y.abs(),
        orthographic: clip.w_axis.w == 1.,
        resolution: camera.physical_viewport_size(),
    };
    if last.replace(shot).is_none_or(|old| shot.discontinuity(old)) {
        taa.reset = true;
    }
}

pub(super) fn configure(app: &mut App) {
    app.add_systems(PostStartup, install).add_systems(
        PostUpdate,
        reset_on_cut.after(bevy::camera::CameraUpdateSystems),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_cuts_reset_history_but_physical_window_steps_do_not() {
        let first = Shot {
            generation: 1,
            mood: Mood::Golden,
            models: true,
            tick: 20,
            eye: Vec3::new(4150., 570., 3350.),
            direction: Quat::IDENTITY,
            scale: 1.,
            orthographic: false,
            resolution: Some(UVec2::new(1920, 1080)),
        };
        let moved = Shot {
            eye: first.eye + Vec3::X * 8.,
            tick: 21,
            ..first
        };
        assert!(!moved.discontinuity(first));
        assert!(!Shot {
            direction: -first.direction,
            ..first
        }
        .discontinuity(first));
        for cut in [
            Shot {
                eye: first.eye + Vec3::Z * 230.,
                ..first
            },
            Shot {
                generation: 2,
                ..first
            },
            Shot { tick: 0, ..first },
            Shot {
                mood: Mood::Overcast,
                ..first
            },
            Shot {
                models: false,
                ..first
            },
            Shot { scale: 2., ..first },
            Shot {
                resolution: None,
                ..first
            },
            Shot {
                orthographic: true,
                ..first
            },
            Shot {
                direction: Quat::from_rotation_y(1.),
                ..first
            },
        ] {
            assert!(cut.discontinuity(first));
        }
    }
}
