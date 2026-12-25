//! Reuse Bevy's rendered mesh shadows on the raymarched terrain.
//! The pinned 0.19.1 light layout is mirrored in mesh_shadows.wgsl; array
//! lengths come from the same public constants as the host buffer.
use super::*;
use bevy::light::{
    cascade::Cascade, CascadeShadowConfig, CascadeShadowConfigBuilder, Cascades,
    DirectionalLightShadowMap,
};
use bevy::math::Vec3A;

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

fn viewport_inside_local(
    o: &OrthographicProjection,
    pose: &GlobalTransform,
    origin: Vec3,
    local: Vec3,
    ceil_y: f32,
) -> bool {
    let forward = *pose.forward();
    if forward.y >= -0.05 {
        return false;
    }
    let right = *pose.right();
    let up = *pose.up();
    let eye = pose.translation();
    let min_x = origin.x + 8.0;
    let max_x = origin.x + local.x - 8.0;
    let min_z = origin.z + 8.0;
    let max_z = origin.z + local.z - 8.0;
    for sx in [o.area.min.x, o.area.max.x] {
        for sy in [o.area.min.y, o.area.max.y] {
            let ray = eye + right * sx + up * sy;
            for y in [origin.y, ceil_y] {
                let t = (y - ray.y) / forward.y;
                let p = ray + forward * t;
                if p.x < min_x || p.x > max_x || p.z < min_z || p.z > max_z {
                    return false;
                }
            }
        }
    }
    true
}

// Intersect the camera's parallel ray bundle with a conservative world box.
// Each axis gives a necessary depth interval for *any* ray in the viewport.
// This also handles off-centre viewports and horizontal/rolled cameras.
fn slab(o: &OrthographicProjection, pose: &GlobalTransform, gas: &GasParams) -> Option<(f32, f32)> {
    let size = gas.distant_bounds.truncate();
    let local = gas.terrain.truncate();
    if local.y <= 0.0 {
        return None;
    }
    let full = gas.distant.w >= 0.5 && size.min_element() > 0.0;
    let extent = if full { size } else { local };
    let origin = if full {
        Vec3::ZERO
    } else {
        gas.terrain_origin.truncate()
    };
    let local_origin = gas.terrain_origin.truncate();
    let lo = origin - Vec3::splat(16.0);
    let mut hi = origin + extent + Vec3::splat(16.0);
    // The local ceiling includes moving occupancy. Distant columns can exceed
    // it only when viewport rays leave the local window; when the active
    // frustum stays inside the local window, clamp sky headroom tightly.
    let clamp_local_ceil = gas.terrain_origin.w > local_origin.y
        && (!full || viewport_inside_local(o, pose, local_origin, local, gas.terrain_origin.w));
    if clamp_local_ceil {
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
        if forward[axis].abs() < 1e-5 {
            continue;
        }
        let a = (lo[axis] - radius[axis] - eye[axis]) / forward[axis];
        let b = (hi[axis] + radius[axis] - eye[axis]) / forward[axis];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    if far <= near {
        return None;
    }
    let start = (((near - 16.0) / 32.0).floor() * 32.0).max(o.near.max(1.0));
    let end = (((far + 32.0) / 32.0).ceil() * 32.0).min(shadow_distance(o.far));
    (end > start).then_some((start, end))
}

#[cfg_attr(not(test), allow(dead_code))]
fn linear_config(start: f32, end: f32, count: usize) -> CascadeShadowConfig {
    let step = (end - start) / count as f32;
    CascadeShadowConfig {
        minimum_distance: start,
        // Bevy overlaps by a fraction of absolute depth, not slice width.
        overlap_proportion: 0.2 * step / end,
        bounds: (1..=count).map(|i| start + step * i as f32).collect(),
    }
}

#[derive(Clone, Copy)]
struct FocusSlab {
    near: f32,
    local_near: f32,
    far: f32,
}

/// Compute the tight depth interval where active visible ground, units, and
/// structures intersect the orthographic viewport ray bundle. Mirrors `slab`'s
/// `!viewport_inside_local` distant-ceiling logic so elevated distant ridges
/// visible in the viewport are included in `c0_start` / `c0_corners` for Bevy
/// PBR `fetch_directional_shadow`, while anchoring `c0_end` around the local
/// ground band so the viewport center stays inside Cascade 0.
fn viewport_focus_slab(
    o: &OrthographicProjection,
    pose: &GlobalTransform,
    gas: &GasParams,
    start: f32,
    end: f32,
) -> Option<FocusSlab> {
    let forward = *pose.forward();
    if forward.y >= -0.05 {
        return None;
    }
    let size = gas.distant_bounds.truncate();
    let local = gas.terrain.truncate();
    let local_origin = gas.terrain_origin.truncate();
    let local_y0 = local_origin.y;
    let full = gas.distant.w >= 0.5 && size.min_element() > 0.0;
    let local_ceil_y = if gas.terrain_origin.w > local_y0 {
        gas.terrain_origin.w + 8.0
    } else if local.y > 0.0 {
        local_y0 + local.y
    } else {
        return None;
    };
    let clamp_local_ceil = gas.terrain_origin.w > local_y0
        && (!full || viewport_inside_local(o, pose, local_origin, local, gas.terrain_origin.w));
    let ceil_y = if clamp_local_ceil {
        local_ceil_y
    } else if full {
        size.y.max(local_ceil_y - 8.0) + 8.0
    } else if local.y > 0.0 {
        local_y0 + local.y
    } else {
        local_ceil_y
    };
    let base_y0 = if full && !clamp_local_ceil {
        0.0_f32.min(local_y0)
    } else {
        local_y0
    };
    let floor_y = if gas.terrain_wrap.w > 1.0 {
        (gas.terrain_wrap.w - 1.0 - 16.0).clamp(base_y0, ceil_y - 1.0)
    } else {
        base_y0.min(ceil_y - 1.0)
    };
    let local_band_ceil = local_ceil_y.max(floor_y + 1.0);
    let right = *pose.right();
    let up = *pose.up();
    let eye = pose.translation();
    let mut near = f32::INFINITY;
    let mut local_near_raw = f32::INFINITY;
    let mut far = f32::NEG_INFINITY;
    for sx in [o.area.min.x, o.area.max.x] {
        for sy in [o.area.min.y, o.area.max.y] {
            let ray = eye + right * sx + up * sy;
            for y in [floor_y, ceil_y] {
                let d = (y - ray.y) / forward.y;
                near = near.min(d);
                far = far.max(d);
            }
            for y in [floor_y, local_band_ceil] {
                let d = (y - ray.y) / forward.y;
                local_near_raw = local_near_raw.min(d);
            }
        }
    }
    if !near.is_finite() || !far.is_finite() || far <= near {
        return None;
    }
    // Quantise to 16-voxel steps so panning across flat ground stays stable.
    let q_near = ((near - 8.0) / 16.0).floor() * 16.0;
    let q_local_near = ((local_near_raw - 8.0) / 16.0).floor() * 16.0;
    let q_far = ((far + 8.0) / 16.0).ceil() * 16.0;
    let focus_near = q_near.clamp(start, end - 16.0);
    let local_near = q_local_near.clamp(focus_near, end - 16.0);
    let focus_far = q_far.clamp(local_near + 16.0, end);
    Some(FocusSlab {
        near: focus_near,
        local_near,
        far: focus_far,
    })
}

/// Allocate a tight foreground Cascade 0 depth slice around the visible ground
/// while keeping Cascades 1..N covering the full conservative world slab smoothly.
fn ortho_config(
    start: f32,
    end: f32,
    focus: Option<FocusSlab>,
    viewport_diag: f32,
    count: usize,
) -> CascadeShadowConfig {
    if count <= 1 {
        return linear_config(start, end, count);
    }
    let (c0_start, c0_end) = if let Some(f) = focus {
        // Cover the active viewport ground band tightly (capped so distant-only
        // wide views still split smoothly across all cascades), while extending
        // `c0_start` forward to `f.near` whenever elevated distant ridges enter
        // the viewport so Bevy PBR `fetch_directional_shadow` never misses Cascade 0.
        let cap = if viewport_diag > 1.0 {
            (viewport_diag * 0.95).max(64.0)
        } else {
            (end - start) * 0.35
        };
        let ground_span = (f.far - f.local_near)
            .min(cap)
            .max(16.0)
            .min(end - f.local_near);
        let c0_end = (f.local_near + ground_span).min(end);
        let c0_start = f.near.min((c0_end - 16.0).max(start)).max(start);
        (c0_start, c0_end)
    } else {
        let span = end - start;
        let raw = if viewport_diag > 1.0 {
            (viewport_diag * 0.45).clamp(span * 0.14, span * 0.24)
        } else {
            span * 0.20
        };
        let c0_span = ((raw / 16.0).ceil() * 16.0)
            .min(span * 0.25)
            .max(16.0_f32.min(span * 0.25));
        (start, start + c0_span)
    };
    let c0_span = (c0_end - c0_start).max(1.0);
    let mut bounds = Vec::with_capacity(count);
    bounds.push(c0_end);
    let rem = (end - c0_end).max(0.0);
    if rem <= 1e-3 {
        for _ in 1..count {
            bounds.push(end);
        }
    } else if count == 4 {
        bounds.push(c0_end + rem * 0.26);
        bounds.push(c0_end + rem * 0.58);
        bounds.push(end);
    } else {
        let rest = (count - 1) as f32;
        for i in 1..count {
            let t = i as f32 / rest;
            bounds.push(if i + 1 == count {
                end
            } else {
                c0_end + rem * t.powf(1.25)
            });
        }
    }
    let overlap_span = c0_span.min((end - start) * 0.25);
    CascadeShadowConfig {
        minimum_distance: c0_start,
        overlap_proportion: 0.2 * overlap_span / end,
        bounds,
    }
}

fn build_ortho_cascade_box(
    corners: [Vec3A; 8],
    shadow_map_size: f32,
    world_from_light: Mat4,
    light_from_camera: Mat4,
    max_diameter: Option<f32>,
) -> Option<Cascade> {
    let mut min = Vec3A::splat(f32::MAX);
    let mut max = Vec3A::splat(f32::MIN);
    for corner in corners {
        let p = light_from_camera.transform_point3a(corner);
        min = min.min(p);
        max = max.max(p);
    }
    let span_xy = (max.x - min.x).max(max.y - min.y);
    if !span_xy.is_finite() || span_xy <= 1e-3 {
        return None;
    }
    // 4% margin + 16-voxel bucket quantisation keeps diameter invariant during pan.
    let tight_diameter = (((span_xy * 1.04 + 4.0) / 16.0).ceil() * 16.0).max(16.0);
    if max_diameter.is_some_and(|limit| tight_diameter >= limit) {
        return None;
    }
    let texel_size = tight_diameter / shadow_map_size;
    // Extend depth generously along light axis so tall casters outside the
    // tight ground slice still cast crisp shadows without clipping.
    let min_z = min.z - 192.0;
    let max_z = max.z + 192.0;
    let near_plane_center = Vec3A::new(
        (0.5 * (min.x + max.x) / texel_size).floor() * texel_size,
        (0.5 * (min.y + max.y) / texel_size).floor() * texel_size,
        max_z,
    );
    let light_from_world = world_from_light.transpose();
    let cascade_from_world = Mat4::from_cols(
        light_from_world.x_axis,
        light_from_world.y_axis,
        light_from_world.z_axis,
        (-near_plane_center).extend(1.0),
    );
    let world_from_cascade = Mat4::from_cols(
        world_from_light.x_axis,
        world_from_light.y_axis,
        world_from_light.z_axis,
        world_from_light * near_plane_center.extend(1.0),
    );
    let r = (max_z - min_z).recip();
    let clip_from_cascade = Mat4::from_cols(
        Vec4::new(2.0 / tight_diameter, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tight_diameter, 0.0, 0.0),
        Vec4::new(0.0, 0.0, r, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 1.0),
    );
    let clip_from_world = clip_from_cascade * cascade_from_world;
    Some(Cascade {
        world_from_cascade,
        clip_from_cascade,
        clip_from_world,
        texel_size,
    })
}

/// Tighten Ortho Cascade 0's light-space bounding box to the actual projected
/// viewport frustum corners instead of Bevy's conservative 3D body-diagonal
/// bounding sphere, while preserving discrete bucket + texel-snapped stability.
fn tighten_cascade0_box(
    corners: [Vec3A; 8],
    shadow_map_size: f32,
    world_from_light: Mat4,
    light_from_camera: Mat4,
    current_texel_size: f32,
) -> Option<Cascade> {
    build_ortho_cascade_box(
        corners,
        shadow_map_size,
        world_from_light,
        light_from_camera,
        Some(current_texel_size * shadow_map_size * 0.98),
    )
}

/// Expand Ortho Cascade 1's near bound back to the conservative world-slab
/// entry (`<= config.minimum_distance`) so elevated receivers that select
/// Cascade 0 by `far_bound` (`view_depth < bounds[0]`) but miss Cascade 0's
/// tightened XY/Z box fall through cleanly into Cascade 1 instead of going unshadowed.
fn expand_cascade1_near_gap(
    corners: [Vec3A; 8],
    shadow_map_size: f32,
    world_from_light: Mat4,
    light_from_camera: Mat4,
) -> Option<Cascade> {
    build_ortho_cascade_box(
        corners,
        shadow_map_size,
        world_from_light,
        light_from_camera,
        None,
    )
}

pub(super) fn fit(
    cameras: Query<(&Projection, Option<&GlobalTransform>), With<GasCamera>>,
    gas: Option<Res<GasInput>>,
    mut lights: Query<&mut CascadeShadowConfig, With<DirectionalLight>>,
) {
    let mut start = f32::INFINITY;
    let mut end = 0.0_f32;
    let mut viewport_diag = 0.0_f32;
    let mut focus: Option<FocusSlab> = None;
    let mut perspective = false;
    for (projection, pose) in &cameras {
        let (near, far) = match projection {
            Projection::Orthographic(o) => {
                viewport_diag = viewport_diag.max(o.area.size().length());
                if let Some((pose, gas)) = pose.zip(gas.as_deref()) {
                    let bounds = slab(o, pose, &gas.params)
                        .unwrap_or((1.0, shadow_distance(o.far)));
                    if let Some(f) =
                        viewport_focus_slab(o, pose, &gas.params, bounds.0, bounds.1)
                    {
                        focus = Some(match focus {
                            Some(cur) => FocusSlab {
                                near: cur.near.min(f.near),
                                local_near: cur.local_near.min(f.local_near),
                                far: cur.far.max(f.far),
                            },
                            None => f,
                        });
                    }
                    bounds
                } else {
                    (1.0, shadow_distance(o.far))
                }
            }
            Projection::Perspective(p) => {
                perspective = true;
                (1.0, shadow_distance(p.far))
            }
            Projection::Custom(_) => continue,
        };
        start = start.min(near);
        end = end.max(far);
    }
    if end <= start {
        return;
    }
    let sc = crate::look::scene();
    let count = sc.shadow_cascades.min(bevy::pbr::MAX_CASCADES_PER_LIGHT);
    let desired = if perspective {
        CascadeShadowConfigBuilder {
            num_cascades: count,
            minimum_distance: 1.0,
            first_cascade_far_bound: end * sc.shadow_first_frac,
            maximum_distance: end,
            overlap_proportion: 0.2,
        }
        .build()
    } else {
        ortho_config(start, end, focus, viewport_diag, count)
    };
    for mut light in &mut lights {
        if light.bounds == desired.bounds
            && light.minimum_distance == desired.minimum_distance
            && light.overlap_proportion == desired.overlap_proportion
        {
            continue;
        }
        *light = desired.clone();
    }
}

#[inline]
fn cascade_matches(a: &Cascade, b: &Cascade) -> bool {
    a.world_from_cascade == b.world_from_cascade
        && a.clip_from_cascade == b.clip_from_cascade
        && a.clip_from_world == b.clip_from_world
        && a.texel_size == b.texel_size
}

/// Runs right after Bevy's `UpdateDirectionalLightCascades` and before
/// `UpdateLightFrusta` so Cascade 0 gets tight viewport-fitted texel density
/// while Bevy's own frustum culler picks up the updated Cascade 0 bounds.
pub(super) fn tighten_ortho_cascade0(
    shadow_map: Option<Res<DirectionalLightShadowMap>>,
    gas: Option<Res<GasInput>>,
    cameras: Query<(Entity, &GlobalTransform, &Projection, &Camera), With<GasCamera>>,
    mut lights: Query<(
        &GlobalTransform,
        &DirectionalLight,
        &CascadeShadowConfig,
        &mut Cascades,
    )>,
) {
    let map_size = shadow_map.map_or(2048.0, |m| m.size as f32).max(256.0);
    for (light_pose, light, config, mut cascades) in &mut lights {
        if !light.shadow_maps_enabled || config.bounds.len() < 2 {
            continue;
        }
        let world_from_light = Mat4::from_quat(light_pose.rotation());
        let light_from_world = world_from_light.transpose();
        for (view_entity, cam_pose, projection, camera) in &cameras {
            if !camera.is_active {
                continue;
            }
            let Projection::Orthographic(ortho) = projection else {
                continue;
            };
            let Some((cur_c0, cur_c1)) = cascades
                .cascades
                .get(&view_entity)
                .filter(|v| v.len() >= 2)
                .map(|v| (v[0].clone(), v[1].clone()))
            else {
                continue;
            };
            let near0 = config.minimum_distance;
            let far0 = config.bounds[0];
            let corners = projection.get_frustum_corners(-near0, -far0);
            let light_from_camera = light_from_world * cam_pose.to_matrix();
            let next_c0 = tighten_cascade0_box(
                corners,
                map_size,
                world_from_light,
                light_from_camera,
                cur_c0.texel_size,
            )
            .filter(|tight| !cascade_matches(&cur_c0, tight));
            let slab_near = gas
                .as_deref()
                .and_then(|g| slab(ortho, cam_pose, &g.params).map(|(s, _)| s))
                .unwrap_or_else(|| ortho.near.max(1.0))
                .min(near0);
            let far1 = config.bounds[1];
            let next_c1 = (far1 > slab_near)
                .then(|| {
                    let c1_corners = projection.get_frustum_corners(-slab_near, -far1);
                    expand_cascade1_near_gap(
                        c1_corners,
                        map_size,
                        world_from_light,
                        light_from_camera,
                    )
                })
                .flatten()
                .filter(|expanded| !cascade_matches(&cur_c1, expanded));
            if next_c0.is_some() || next_c1.is_some() {
                if let Some(view_cascades) = cascades.cascades.get_mut(&view_entity) {
                    if let Some(c0) = next_c0 {
                        view_cascades[0] = c0;
                    }
                    if let Some(c1) = next_c1 {
                        view_cascades[1] = c1;
                    }
                }
            }
        }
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
            near: 1.0,
            far: 1200.0,
            area: Rect::new(-120.0, -70.0, 120.0, 70.0),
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
        assert_eq!(
            (start, end),
            slab(&o, &pose.with_translation(eye + Vec3::X).into(), &gas).unwrap()
        );
        for x in [-120.0, 120.0] {
            for y in [-70.0, 70.0] {
                let ray = eye + pose.rotation * Vec3::new(x, y, 0.0);
                for h in [0.0, 174.0] {
                    let depth = (h - ray.y) / pose.forward().y;
                    assert!((start..=end).contains(&depth));
                }
            }
        }
        let config = ortho_config(start, end, None, o.area.size().length(), 4);
        assert!(config.overlap_proportion * end <= (end - start) * 0.051);
        assert_eq!(config.bounds[3], end);
        assert!(config.bounds[0] <= start + (end - start) * 0.251);
    }

    #[test]
    fn tight_ortho_cascade0_improves_texel_density_and_stays_pan_stable() {
        let o = OrthographicProjection {
            near: 1.0,
            far: 2400.0,
            area: Rect::new(-64.0, -36.0, 64.0, 36.0),
            ..OrthographicProjection::default_3d()
        };
        let mut gas = GasParams::default();
        gas.terrain = Vec4::new(768.0, 320.0, 768.0, 0.0);
        gas.terrain_origin = Vec4::new(0.0, 0.0, 0.0, 64.0);
        gas.terrain_wrap = Vec4::new(0.0, 0.0, 0.0, 41.0); // ground at y=40
        gas.distant = Vec4::new(160.0, 160.0, 8.0, 1.0);
        gas.distant_bounds = Vec4::new(1280.0, 320.0, 1280.0, 0.0);

        let proj = Projection::Orthographic(o.clone());
        let eye = Vec3::new(350.0, 260.0, 520.0);
        let target = Vec3::new(350.0, 40.0, 350.0);
        let cam_pose = Transform::from_translation(eye).looking_at(target, Vec3::Y);
        let gpose: GlobalTransform = cam_pose.into();
        let (start, end) = slab(&o, &gpose, &gas).unwrap();
        let focus = viewport_focus_slab(&o, &gpose, &gas, start, end).unwrap();
        let config = ortho_config(start, end, Some(focus), o.area.size().length(), 4);
        let target_depth = eye.distance(target);
        // Active battle ground at viewport center must land inside Cascade 0!
        assert!(
            (config.minimum_distance..=config.bounds[0]).contains(&target_depth),
            "target depth {target_depth} not inside cascade 0 [{}..{}]",
            config.minimum_distance,
            config.bounds[0]
        );

        let light_pose = Transform::default()
            .looking_to(Vec3::from(crate::look::sun_dir_at(0.21, -2.60)), Vec3::Y);
        let world_from_light = Mat4::from_quat(light_pose.rotation);
        let light_from_world = world_from_light.transpose();

        // Compare against un-tightened full-world linear cascade (old 1..2400/4 = 600 slab).
        let old_corners = proj.get_frustum_corners(-1.0, -600.0);
        let old_diag = (old_corners[0] - old_corners[6])
            .length_squared()
            .max((old_corners[4] - old_corners[6]).length_squared())
            .sqrt()
            .ceil();
        let map_size = 4096.0;
        let old_texel = old_diag / map_size;

        let corners = proj.get_frustum_corners(-config.minimum_distance, -config.bounds[0]);
        let bevy_c0_diag = (corners[0] - corners[6])
            .length_squared()
            .max((corners[4] - corners[6]).length_squared())
            .sqrt()
            .ceil();
        let bevy_c0_texel = bevy_c0_diag / map_size;

        let light_from_cam = light_from_world * cam_pose.to_matrix();
        let tight = tighten_cascade0_box(
            corners,
            map_size,
            world_from_light,
            light_from_cam,
            bevy_c0_texel,
        );
        let final_texel = tight.as_ref().map_or(bevy_c0_texel, |c| c.texel_size);
        assert!(
            final_texel < old_texel * 0.40,
            "expected >= 2.5x sharper cascade 0: new={final_texel} vs old={old_texel}"
        );
        if let Some(ref tight) = tight {
            for c in corners {
                let world_pt = cam_pose.to_matrix().transform_point3a(c);
                let clip = tight.clip_from_world * world_pt.extend(1.0);
                let ndc = clip.truncate() / clip.w;
                assert!(ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z));
            }
            // Panning must keep texel_size bit-identical (zero popping on pan).
            let panned = cam_pose.with_translation(eye + Vec3::new(13.7, 0.0, -9.3));
            let tight_pan = tighten_cascade0_box(
                corners,
                map_size,
                world_from_light,
                light_from_world * panned.to_matrix(),
                bevy_c0_texel,
            )
            .expect("panned cascade 0");
            assert_eq!(tight.texel_size, tight_pan.texel_size);
        }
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

    #[test]
    fn ortho_cascade0_includes_visible_distant_ridges_for_pbr_and_keeps_cascade1_fallthrough() {
        let shader = include_str!("../mesh_shadows.wgsl");
        assert!(
            shader.contains("if cur.weight<=0.0 {continue;}"),
            "mesh_shadows.wgsl must fall through to cascade i + 1 when outside cascade i box"
        );

        let o = OrthographicProjection {
            near: 1.0,
            far: 2400.0,
            area: Rect::new(-64.0, -36.0, 64.0, 36.0),
            ..OrthographicProjection::default_3d()
        };
        let mut gas = GasParams::default();
        gas.terrain = Vec4::new(768.0, 320.0, 768.0, 0.0);
        gas.terrain_origin = Vec4::new(320.0, 0.0, 320.0, 64.0);
        gas.terrain_wrap = Vec4::new(0.0, 0.0, 0.0, 41.0);
        gas.distant = Vec4::new(160.0, 160.0, 8.0, 1.0);
        gas.distant_bounds = Vec4::new(1600.0, 320.0, 1600.0, 0.0);

        let proj = Projection::Orthographic(o.clone());
        // Ortho camera at standard RTS pitch whose viewport extends past the local window
        // into distant highlands (`!viewport_inside_local`). `viewport_focus_slab` must
        // include the distant ceiling in `c0_start` so Bevy PBR `fetch_directional_shadow`
        // (which selects Cascade 0 solely via `-view_z < bounds[0]` without falling through
        // on `world_to_directional_light_local.w == 0.0`) shadows elevated ridge trees/units,
        // while still keeping the active battle ground center inside Cascade 0.
        let eye = Vec3::new(350.0, 260.0, 520.0);
        let target = Vec3::new(350.0, 40.0, 350.0);
        let cam_pose = Transform::from_translation(eye).looking_at(target, Vec3::Y);
        let gpose: GlobalTransform = cam_pose.into();
        let (start, end) = slab(&o, &gpose, &gas).unwrap();
        let focus = viewport_focus_slab(&o, &gpose, &gas, start, end).unwrap();
        let config = ortho_config(start, end, Some(focus), o.area.size().length(), 4);
        assert_eq!(
            config.minimum_distance, start,
            "c0_start must extend to conservative slab start when viewport leaves local window"
        );
        let target_depth = eye.distance(target);
        assert!(
            (config.minimum_distance..=config.bounds[0]).contains(&target_depth),
            "battle ground center {target_depth} must remain inside cascade 0 [{}..{}]",
            config.minimum_distance,
            config.bounds[0]
        );

        let light_pose = Transform::default()
            .looking_to(Vec3::from(crate::look::sun_dir_at(0.35, 0.35)), Vec3::Y);
        let world_from_light = Mat4::from_quat(light_pose.rotation);
        let light_from_world = world_from_light.transpose();
        let light_from_cam = light_from_world * cam_pose.to_matrix();
        let map_size = 4096.0;

        let c0_corners = proj.get_frustum_corners(-config.minimum_distance, -config.bounds[0]);
        let bevy_c0_diag = (c0_corners[0] - c0_corners[6])
            .length_squared()
            .max((c0_corners[4] - c0_corners[6]).length_squared())
            .sqrt()
            .ceil();
        let c0 = tighten_cascade0_box(
            c0_corners,
            map_size,
            world_from_light,
            light_from_cam,
            bevy_c0_diag / map_size,
        )
        .expect("tightened cascade 0");
        let c1 = expand_cascade1_near_gap(
            proj.get_frustum_corners(-start.min(config.minimum_distance), -config.bounds[1]),
            map_size,
            world_from_light,
            light_from_cam,
        )
        .expect("expanded cascade 1");

        let forward = *gpose.forward();
        let up = *gpose.up();
        let ridge_depth = start + 32.0;
        assert!(ridge_depth < focus.local_near && ridge_depth < config.bounds[0]);
        let ridge_receiver = eye + up * (o.area.max.y * 0.92) + forward * ridge_depth;

        let in_bevy_pbr_cascade = |cascade: &Cascade, world_pt: Vec3| -> bool {
            let clip = cascade.clip_from_world * world_pt.extend(1.0);
            if clip.w <= 0.0 {
                return false;
            }
            let ndc = clip.truncate() / clip.w;
            ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z)
        };
        let fetch_bevy_pbr_shadow = |world_pt: Vec3| -> f32 {
            let view_depth = (world_pt - eye).dot(forward);
            let cascades = [(&c0, config.bounds[0], 0.15_f32), (&c1, config.bounds[1], 0.25_f32)];
            for &(cas, far, vis) in &cascades {
                if view_depth < far {
                    return if in_bevy_pbr_cascade(cas, world_pt) {
                        vis
                    } else {
                        1.0
                    };
                }
            }
            1.0
        };
        assert_eq!(
            fetch_bevy_pbr_shadow(ridge_receiver),
            0.15,
            "Bevy PBR fetch_directional_shadow must shadow elevated ridge meshes in Cascade 0 (never 1.0)"
        );
        assert_eq!(
            fetch_bevy_pbr_shadow(target),
            0.15,
            "Bevy PBR fetch_directional_shadow must shadow viewport ground center in Cascade 0"
        );

        // Also verify `expand_cascade1_near_gap` + `mesh_shadows.wgsl` fallthrough when a
        // receiver lies outside a local-only Cascade 0 box.
        let narrow_c0_corners = proj.get_frustum_corners(-focus.local_near, -config.bounds[0]);
        let narrow_diag = (narrow_c0_corners[0] - narrow_c0_corners[6])
            .length_squared()
            .max((narrow_c0_corners[4] - narrow_c0_corners[6]).length_squared())
            .sqrt()
            .ceil();
        let narrow_c0 = tighten_cascade0_box(
            narrow_c0_corners,
            map_size,
            world_from_light,
            light_from_cam,
            narrow_diag / map_size,
        )
        .expect("narrow cascade 0");
        let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let sample_weight = |cascade: &Cascade, world_pt: Vec3| -> f32 {
            let clip = cascade.clip_from_world * world_pt.extend(1.0);
            if clip.w <= 0.0 {
                return 0.0;
            }
            let ndc = clip.truncate() / clip.w;
            let uv = Vec2::new(ndc.x * 0.5 + 0.5, -ndc.y * 0.5 + 0.5);
            if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0
            {
                return 0.0;
            }
            let border_uv = uv.x.min(1.0 - uv.x).min(uv.y.min(1.0 - uv.y));
            let border_z = ndc.z.min(1.0 - ndc.z);
            smoothstep(0.0, 0.03, border_uv) * smoothstep(0.0, 0.02, border_z)
        };
        assert_eq!(sample_weight(&narrow_c0, ridge_receiver), 0.0);
        assert!(sample_weight(&c1, ridge_receiver) > 0.9);

        // Panning must keep expanded Cascade 1's texel size invariant.
        let panned = cam_pose.with_translation(eye + Vec3::new(11.3, 0.0, -7.9));
        let c1_pan = expand_cascade1_near_gap(
            proj.get_frustum_corners(-start.min(config.minimum_distance), -config.bounds[1]),
            map_size,
            world_from_light,
            light_from_world * panned.to_matrix(),
        )
        .expect("panned expanded cascade 1");
        assert_eq!(c1.texel_size, c1_pan.texel_size);
    }

    #[test]
    fn stale_distant_bounds_ignored_when_distant_inactive() {
        let o = OrthographicProjection {
            near: 1.0,
            far: 4000.0,
            area: Rect::new(-80.0, -45.0, 80.0, 45.0),
            ..OrthographicProjection::default_3d()
        };
        let eye = Vec3::new(192.0, 260.0, 380.0);
        let target = Vec3::new(192.0, 16.0, 192.0);
        let gpose: GlobalTransform = Transform::from_translation(eye)
            .looking_at(target, Vec3::Y)
            .into();

        let mut clean_small = GasParams::default();
        clean_small.terrain = Vec4::new(384.0, 192.0, 384.0, 0.0);
        clean_small.terrain_origin = Vec4::new(0.0, 0.0, 0.0, 48.0);
        clean_small.terrain_wrap = Vec4::new(0.0, 0.0, 0.0, 17.0);

        let mut stale_switch = clean_small;
        stale_switch.distant = Vec4::ZERO;
        stale_switch.distant_bounds = Vec4::new(10000.0, 1280.0, 10000.0, TERRAIN_WORDS as f32);

        let slab_clean = slab(&o, &gpose, &clean_small).unwrap();
        let slab_stale = slab(&o, &gpose, &stale_switch).unwrap();
        assert_eq!(slab_clean, slab_stale, "stale distant_bounds must not inflate ortho slab when distant.w < 0.5");

        let focus_clean = viewport_focus_slab(&o, &gpose, &clean_small, slab_clean.0, slab_clean.1).unwrap();
        let focus_stale = viewport_focus_slab(&o, &gpose, &stale_switch, slab_stale.0, slab_stale.1).unwrap();
        assert_eq!((focus_clean.near, focus_clean.local_near, focus_clean.far), (focus_stale.near, focus_stale.local_near, focus_stale.far));
    }

    #[test]
    fn tighten_ortho_cascade0_does_not_dirty_cascades_on_stationary_frames() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let changed_frames = Arc::new(AtomicUsize::new(0));
        let counter = changed_frames.clone();

        let mut app = App::new();
        app.add_systems(
            Update,
            (
                tighten_ortho_cascade0,
                move |q: Query<(), Changed<Cascades>>| {
                    if !q.is_empty() {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                },
            )
                .chain(),
        );
        let cam_pose =
            Transform::from_xyz(350.0, 260.0, 520.0).looking_at(Vec3::new(350.0, 40.0, 350.0), Vec3::Y);
        let view = app
            .world_mut()
            .spawn((
                GasCamera,
                GlobalTransform::from(cam_pose),
                Projection::Orthographic(OrthographicProjection {
                    near: 1.0,
                    far: 2400.0,
                    area: Rect::new(-64.0, -36.0, 64.0, 36.0),
                    ..OrthographicProjection::default_3d()
                }),
                Camera::default(),
            ))
            .id();
        let mut cascades = Cascades::default();
        let initial_cascade = Cascade {
            world_from_cascade: Mat4::IDENTITY,
            clip_from_cascade: Mat4::IDENTITY,
            clip_from_world: Mat4::IDENTITY,
            texel_size: 2.0,
        };
        cascades
            .cascades
            .insert(view, vec![initial_cascade.clone(), initial_cascade]);
        app.world_mut().spawn((
            GlobalTransform::IDENTITY,
            DirectionalLight {
                shadow_maps_enabled: true,
                ..default()
            },
            CascadeShadowConfigBuilder {
                num_cascades: 4,
                minimum_distance: 1.0,
                first_cascade_far_bound: 300.0,
                maximum_distance: 2400.0,
                overlap_proportion: 0.2,
            }
            .build(),
            cascades,
        ));

        app.update();
        assert_eq!(
            changed_frames.load(Ordering::Relaxed),
            1,
            "first frame must tighten Cascade 0/1 once"
        );
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(
            changed_frames.load(Ordering::Relaxed),
            1,
            "stationary subsequent frames must not mark Cascades as Changed"
        );
    }
}
