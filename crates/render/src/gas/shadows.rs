//! Reuse Bevy's rendered mesh shadows on the raymarched terrain.
//! The pinned 0.19.1 light layout is mirrored in mesh_shadows.wgsl; array
//! lengths come from the same public constants as the host buffer.
use super::*;
use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder};

pub(crate) fn source(text: &str) -> String {
    text.replace("$CASCADES", &bevy::pbr::MAX_CASCADES_PER_LIGHT.to_string())
        .replace(
            "$DIRECTIONAL",
            &bevy::pbr::MAX_DIRECTIONAL_LIGHTS.to_string(),
        )
        .replace("$RECT", &bevy::pbr::MAX_RECT_LIGHTS.to_string())
}

fn shadow_distance(far: f32) -> f32 {
    // Quantise the coverage, not the camera. Avoid changing cascade splits
    // for tiny camera movements; never round the visible far plane down.
    (far.max(650.0) / 64.0).ceil() * 64.0
}

// Intersect the camera's parallel ray bundle with a conservative world box.
// Each axis gives a necessary depth interval for *any* ray in the viewport.
// This also handles off-centre viewports and horizontal/rolled cameras.
fn slab(o: &OrthographicProjection, pose: &GlobalTransform, gas: &GasParams) -> Option<(f32, f32)> {
    let size = gas.distant_bounds.truncate();
    let local = gas.terrain.truncate();
    if local.y <= 0.0 { return None; }
    let full = size.min_element() > 0.0;
    let extent = if full { size } else { local };
    let origin = if full { Vec3::ZERO } else { gas.terrain_origin.truncate() };
    let lo = origin - Vec3::splat(16.0);
    let mut hi = origin + extent + Vec3::splat(16.0);
    // The local ceiling includes moving occupancy. Distant columns can
    // exceed it, so retain the entire map height when they participate.
    if gas.distant.w < 0.5 && gas.terrain_origin.w > origin.y {
        hi.y = hi.y.min(gas.terrain_origin.w);
    }
    hi.y += 64.0;
    let centre = o.area.center();
    let half = o.area.half_size();
    let right = *pose.right();
    let up = *pose.up();
    let forward = *pose.forward();
    let eye = pose.translation() + right * centre.x + up * centre.y;
    let radius = right.abs() * half.x + up.abs() * half.y;
    let mut near = o.near.max(1.0);
    let mut far = o.far;
    for axis in 0..3 {
        if forward[axis].abs() < 1e-5 { continue; }
        let a = (lo[axis] - radius[axis] - eye[axis]) / forward[axis];
        let b = (hi[axis] + radius[axis] - eye[axis]) / forward[axis];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    if far <= near { return None; }
    let start = (((near - 16.0) / 32.0).floor() * 32.0).max(o.near.max(1.0));
    let end = (((far + 32.0) / 32.0).ceil() * 32.0).min(shadow_distance(o.far));
    (end > start).then_some((start, end))
}

fn linear_config(start: f32, end: f32, count: usize) -> CascadeShadowConfig {
    let step = (end - start) / count as f32;
    CascadeShadowConfig {
        minimum_distance: start,
        // Bevy overlaps by a fraction of absolute depth, not slice width.
        overlap_proportion: 0.2 * step / end,
        bounds: (1..=count).map(|i| start + step * i as f32).collect(),
    }
}

pub(super) fn fit(
    cameras: Query<(&Projection, Option<&GlobalTransform>), With<GasCamera>>,
    gas: Option<Res<GasInput>>,
    mut lights: Query<&mut CascadeShadowConfig, With<DirectionalLight>>,
) {
    let mut start = f32::INFINITY;
    let mut end = 0.0_f32;
    let mut perspective = false;
    for (projection, pose) in &cameras {
        let (near, far) = match projection {
            Projection::Orthographic(o) => pose.zip(gas.as_deref())
                .and_then(|(pose, gas)| slab(o, pose, &gas.params))
                .unwrap_or((1.0, shadow_distance(o.far))),
            Projection::Perspective(p) => {
                perspective = true;
                (1.0, shadow_distance(p.far))
            }
            Projection::Custom(_) => continue,
        };
        start = start.min(near);
        end = end.max(far);
    }
    if end <= start { return; }
    let sc = crate::look::scene();
    let count = sc.shadow_cascades.min(bevy::pbr::MAX_CASCADES_PER_LIGHT);
    for mut light in &mut lights {
        let overlap = if perspective { 0.2 } else { 0.2 * ((end - start) / count as f32) / end };
        if light.bounds.len() == count && light.bounds.last() == Some(&end)
            && light.minimum_distance == start && light.overlap_proportion == overlap {
            continue;
        }
        *light = if perspective {
            CascadeShadowConfigBuilder {
                num_cascades: count,
                minimum_distance: 1.0,
                first_cascade_far_bound: end * sc.shadow_first_frac,
                maximum_distance: end,
                overlap_proportion: 0.2,
            }.build()
        } else {
            linear_config(start, end, count)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cascades_cover_close_and_map_scale_far_planes_without_growing_maps() {
        for far in [100.0, 650.0, 1200.0, 6500.0, 24000.0] {
            let cover = shadow_distance(far);
            assert!(cover >= far && cover >= 650.0);
            assert!(cover - far.max(650.0) < 64.0);
        }
        assert_eq!(shadow_distance(1201.0), shadow_distance(1202.0));
    }
    #[test]
    fn light_uniform_matches_the_pinned_bevy_layout_and_public_array_sizes() {
        assert_eq!(bevy::pbr::GpuLights::min_size().get(), 4576);
        let text = source(include_str!("../mesh_shadows.wgsl"));
        assert!(!text.contains('$'));
        assert!(text.contains("array<MeshCascade, 4>"));
        assert!(text.contains("array<MeshDirectionalLight, 10>"));
        assert!(text.contains("array<MeshRectLight, 8>"));
    }
    #[test]
    fn slab_contains_visible_ground_and_limits_absolute_overlap() {
        let o = OrthographicProjection {
            near: 1.0, far: 1200.0, area: Rect::new(-120.0, -70.0, 120.0, 70.0),
            ..OrthographicProjection::default_3d()
        };
        let mut gas = GasParams::default();
        gas.terrain = Vec4::new(768.0, 320.0, 768.0, 0.0);
        gas.terrain_origin.w = 110.0;
        let eye = Vec3::new(350.0, 400.0, 600.0);
        let target = Vec3::new(350.0, 80.0, 350.0);
        let pose = Transform::from_translation(eye).looking_at(target, Vec3::Y);
        let (start, end) = slab(&o, &pose.into(), &gas).unwrap();
        assert!(start > 1.0 && end < o.far && (start..end).contains(&eye.distance(target)));
        assert_eq!((start, end), slab(&o, &pose.with_translation(eye + Vec3::X).into(), &gas).unwrap());
        for x in [-120.0, 120.0] {
            for y in [-70.0, 70.0] {
                let ray = eye + pose.rotation * Vec3::new(x, y, 0.0);
                for h in [0.0, 174.0] {
                    let depth = (h - ray.y) / pose.forward().y;
                    assert!((start..=end).contains(&depth));
                }
            }
        }
        let config = linear_config(start, end, 4);
        assert!(config.overlap_proportion * end <= (end-start) * 0.051);
        assert_eq!(config.bounds[3], end);
    }

    #[test]
    fn live_zoom_updates_shadow_coverage_with_the_same_number_of_cascades() {
        let mut app = App::new();
        app.add_systems(Update, fit);
        let camera = app
            .world_mut()
            .spawn((
                GasCamera,
                Projection::Orthographic(OrthographicProjection {
                    far: 1200.0,
                    ..OrthographicProjection::default_3d()
                }),
            ))
            .id();
        let sun = app
            .world_mut()
            .spawn((
                DirectionalLight::default(),
                CascadeShadowConfigBuilder {
                    maximum_distance: 650.0,
                    ..default()
                }
                .build(),
            ))
            .id();
        for far in [1200.0, 16000.0, 1400.0] {
            if let Projection::Orthographic(p) =
                &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
            {
                p.far = far;
            }
            app.update();
            let light = app.world().get::<CascadeShadowConfig>(sun).unwrap();
            assert_eq!(light.bounds.len(), crate::look::scene().shadow_cascades);
            assert!(*light.bounds.last().unwrap() >= far);
        }
    }
}
