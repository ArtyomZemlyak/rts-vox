//! Projection shared by the engine's ray passes and Bevy's raster camera.
//! Never treat a toroidal window shift as camera motion.
use super::*;
use bevy::core_pipeline::prepass::{PreviousViewData, MOTION_VECTOR_PREPASS_FORMAT};
use bevy::render::camera::TemporalJitter;

/// Bevy 0.19 applies an orthographic offset to the Z column, so the offset
/// in physical pixels is multiplied by view depth / frustum extent. Put
/// the low-discrepancy pattern back in pixel units on the play surface.
/// Don't change the stable clip matrix or create false object velocities.
fn phase_scale(clip: Mat4, height: f32, downward: f32) -> Vec2 {
    if clip.w_axis.w != 1. || downward <= 0.01 || height <= 0. {
        return Vec2::ONE;
    }
    let depth = height / downward;
    let size = 2. * Vec2::new(clip.x_axis.x, clip.y_axis.y).abs().recip();
    // At low angles distant cliffs sample more widely than nearby leaves.
    // Bound the offset if a free camera passes close to the ground plane.
    (size / depth).min(Vec2::splat(1.75))
}

pub(super) fn stabilise_jitter(
    input: Res<GasInput>,
    mut views: Query<
        (&ExtractedView, &mut TemporalJitter),
        (
            With<GasCamera>,
            With<bevy::anti_alias::taa::TemporalAntiAliasing>,
        ),
    >,
) {
    let plane = (input.params.terrain_wrap.w - 1.).max(0.);
    for (view, mut jitter) in &mut views {
        let camera = &view.world_from_view;
        jitter.offset *= phase_scale(
            view.clip_from_view,
            camera.translation().y - plane,
            -camera.forward().y,
        );
    }
}

pub(crate) fn sampled_projection(view: &ExtractedView, jitter: Option<&TemporalJitter>) -> Mat4 {
    let mut projection = view.clip_from_view;
    if let Some(jitter) = jitter {
        let size = view.viewport.zw().max(UVec2::ONE).as_vec2();
        jitter.jitter_projection(&mut projection, size);
    }
    projection
}

/// Both matrices start from current *sampled* clip space and land on the
/// two *unjittered* sensor planes. Cancel the large world-space translations
/// once per view at double precision, not in every pixel of a distant ridge.
pub(super) fn reprojection(
    stable: Mat4,
    sampled: Mat4,
    view: Mat4,
    previous: Option<&PreviousViewData>,
) -> (Mat4, Mat4) {
    let inv = sampled.as_dmat4().inverse();
    let now = (stable.as_dmat4() * inv).as_mat4();
    let Some(prev) = previous else {
        return (now, now);
    };
    if prev.view_from_world == view && prev.clip_from_view == stable {
        return (now, now);
    }
    let from_view = prev.view_from_world.as_dmat4() * view.as_dmat4().inverse();
    (
        now,
        (prev.clip_from_view.as_dmat4() * from_view * inv).as_mat4(),
    )
}

/// Only a camera with a velocity attachment pays for the extra output.
pub(super) fn motion_pipeline(
    cache: &PipelineCache,
    base: CachedRenderPipelineId,
) -> CachedRenderPipelineId {
    let mut descriptor = cache.get_render_pipeline_descriptor(base).clone();
    descriptor.label = Some("voxel world normals and motion".into());
    let fs = descriptor
        .fragment
        .as_mut()
        .expect("terrain prepass fragment");
    fs.entry_point = Some("motion_fragment".into());
    fs.targets.push(Some(ColorTargetState {
        format: MOTION_VECTOR_PREPASS_FORMAT,
        blend: None,
        write_mask: ColorWrites::RED | ColorWrites::GREEN,
    }));
    cache.queue_render_pipeline(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn previous(projection: Mat4, view: Mat4) -> PreviousViewData {
        PreviousViewData {
            view_from_world: view,
            clip_from_view: projection,
            clip_from_world: projection * view,
            world_from_clip: (projection * view).inverse(),
            view_from_clip: projection.inverse(),
        }
    }

    fn uv(p: Vec4) -> Vec2 {
        p.xy() / p.w * Vec2::new(0.5, -0.5) + Vec2::splat(0.5)
    }

    #[test]
    fn ortho_jitter_at_the_play_plane_matches_perspective_in_pixels() {
        let size = Vec2::new(1920., 1080.);
        let sample = Vec2::new(0.375, -0.278);
        for depth in [950., 2375., 12400.] {
            let clip = Mat4::orthographic_rh(-600., 600., -337.5, 337.5, 20000., 0.);
            let mut projection = clip;
            let point = Vec4::new(112., -43., -depth, 1.);
            let jitter = TemporalJitter {
                offset: sample * phase_scale(clip, depth * 0.35, 0.35),
            };
            jitter.jitter_projection(&mut projection, size);
            let shift = (uv(projection * point) - uv(clip * point)) * size;
            assert!((shift + sample).length() < 0.0003, "{shift:?}");
        }
        let perspective = Mat4::perspective_infinite_reverse_rh(0.69, 1.875, 0.15);
        assert_eq!(phase_scale(perspective, 300., 0.35), Vec2::ONE);
    }

    #[test]
    fn pan_and_zoom_exclude_jitter_on_both_projection_types() {
        for ortho in [false, true] {
            let lens = |s: f32| {
                if ortho {
                    Mat4::orthographic_rh(-600. * s, 600. * s, -320. * s, 320. * s, 20000., 0.1)
                } else {
                    Mat4::perspective_infinite_reverse_rh(0.69 * s, 1.875, 0.15)
                }
            };
            let stable = lens(1.);
            let mut sampled = stable;
            TemporalJitter {
                offset: Vec2::new(-0.41, 0.32),
            }
            .jitter_projection(&mut sampled, Vec2::new(3840., 2160.));
            // Include the translation of a map in decimetres and a vertical pan.
            let view = Mat4::from_translation(Vec3::new(-8998., -593., -9000.));
            let static_view = previous(stable, view);
            let world = Vec4::new(9024., 589., 8628., 1.);
            let clip = sampled * (view * world);
            for p in [None, Some(&static_view)] {
                let (a, b) = reprojection(stable, sampled, view, p);
                assert_eq!(a, b);
                assert!((uv(a * clip) - uv(stable * (view * world))).length() < 1e-6);
            }
            let old = previous(
                lens(1.05),
                Mat4::from_translation(Vec3::new(-9000., -598., -9008.)),
            );
            let (now, before) = reprojection(stable, sampled, view, Some(&old));
            let speed = uv(now * clip) - uv(before * clip);
            let reference = uv(stable * (view * world))
                - uv(old.clip_from_view * (old.view_from_world * world));
            assert!((speed - reference).length() < 1e-6);
            assert!(speed.x > 0. && speed.y < 0., "{speed:?}");
        }
    }
}
