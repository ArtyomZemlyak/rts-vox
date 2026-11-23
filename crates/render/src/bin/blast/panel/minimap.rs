//! A map of actual terrain columns; clicking changes the existing camera pan.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::math::Rot2;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui::FocusPolicy;
#[derive(Component, Default)]
pub struct MiniMap {
    generation: Option<u64>,
    side: u32,
}
#[derive(Component)]
pub struct MiniRoot;
#[derive(Component)]
pub struct Marker(usize);
#[derive(Component)]
pub struct ViewEdge {
    index: usize,
    thickness: f32,
}
const MAP_PIXELS: f32 = 142.0;

fn texture_side(ui_scale: f32) -> u32 {
    (MAP_PIXELS * ui_scale.max(1.0)).round().clamp(142.0, 284.0) as u32
}
pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    commands
        .spawn((
            MiniRoot,
            optical_ui::Rail,
            PanelRoot,
            theme::Style::Pixel,
            bevy::ui::RelativeCursorPosition::default(),
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                bottom: px(16),
                width: px(154),
                height: px(154),
                padding: UiRect::all(px(5)),
                flex_direction: FlexDirection::Column,
                border: UiRect::ZERO,
                ..default()
            },
            BackgroundColor(theme::PANEL),
            BorderColor::all(Color::NONE),
            UiTargetCamera(camera),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 7.0, Color::srgba(0.80, 0.93, 1.0, 0.72));
            p.spawn((
                Button,
                ImageNode::default(),
                MiniMap::default(),
                bevy::ui::RelativeCursorPosition::default(),
                Node {
                    width: px(MAP_PIXELS),
                    height: px(MAP_PIXELS),
                    overflow: Overflow::clip(),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|p| {
                // Two strokes keep the view outline legible over both pale
                // roads and dark woods. They pass clicks through to the map.
                for index in 0..8 {
                    for (thickness, color) in [
                        (3.0, Color::srgba(0.010, 0.026, 0.040, 0.92)),
                        (1.0, theme::CYAN.with_alpha(0.92)),
                    ] {
                        p.spawn((
                            ViewEdge { index, thickness },
                            FocusPolicy::Pass,
                            Pickable::IGNORE,
                            UiTransform::default(),
                            Node {
                                position_type: PositionType::Absolute,
                                display: Display::None,
                                height: px(thickness),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    }
                }
                for i in 0..=modding::range::MAX_RANGE_UNITS + 1 {
                    p.spawn((
                        Marker(i),
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            width: px(4),
                            height: px(4),
                            border: UiRect::ZERO,
                            ..default()
                        },
                        BackgroundColor(theme::CYAN),
                        BorderColor::all(Color::NONE),
                    ));
                }
            });
            // Compass north tick rendered above the map texture (non-interactive).
            p.spawn((
                ZIndex(2),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(69),
                    top: px(7),
                    padding: UiRect::axes(px(4), px(0)),
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.012, 0.028, 0.044, 0.86)),
                BorderColor::all(theme::CYAN.with_alpha(0.55)),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new("N"),
                    TextFont { font_size: FontSize::Px(12.0), ..theme::data_font(font) },
                    TextColor(theme::CYAN),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            });
        });
}

/// Intersect the current orthographic frustum with the range's ground plane.
/// The four resulting corners preserve camera orbit and pitch on the map.
fn ground_footprint(
    transform: &Transform,
    projection: &Projection,
    viewport: Vec2,
    ground: f32,
) -> Option<[Vec2; 4]> {
    let Projection::Orthographic(ortho) = projection else {
        return None;
    };
    let bevy::camera::ScalingMode::FixedVertical { viewport_height } = ortho.scaling_mode else {
        return None;
    };
    if viewport.x <= 0.0 || viewport.y <= 0.0 {
        return None;
    }
    let height = viewport_height * ortho.scale;
    let width = height * viewport.x / viewport.y;
    let right = transform.rotation * Vec3::X;
    let up = transform.rotation * Vec3::Y;
    let forward = transform.rotation * Vec3::NEG_Z;
    if forward.y >= -0.01 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let (x, y) = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)][i];
        let origin = transform.translation + right * (x * width * 0.5) + up * (y * height * 0.5);
        let point = origin + forward * ((ground - origin.y) / forward.y);
        Vec2::new(point.x, point.z)
    }))
}

/// Clip a projected view against the unit square of the tactical map.
/// A four-corner view can yield up to eight edges after clipping.
fn clip_to_map(corners: [Vec2; 4]) -> Vec<Vec2> {
    let mut polygon = corners.to_vec();
    for (axis, limit, greater) in [
        (0, 0.0, true),
        (0, 1.0, false),
        (1, 0.0, true),
        (1, 1.0, false),
    ] {
        if polygon.is_empty() {
            break;
        }
        let mut next = Vec::with_capacity(8);
        let mut previous = *polygon.last().unwrap();
        let mut was_inside = if greater {
            previous[axis] >= limit
        } else {
            previous[axis] <= limit
        };
        for current in polygon.iter().copied() {
            let inside = if greater {
                current[axis] >= limit
            } else {
                current[axis] <= limit
            };
            if inside != was_inside {
                let t = (limit - previous[axis]) / (current[axis] - previous[axis]);
                next.push(previous.lerp(current, t));
            }
            if inside {
                next.push(current);
            }
            previous = current;
            was_inside = inside;
        }
        polygon = next;
    }
    polygon
        .into_iter()
        .map(|p| p.clamp(Vec2::ZERO, Vec2::ONE))
        .collect()
}

pub fn update_view(
    snapshot: Res<super::super::ui_snapshot::UiSnapshot>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &Transform, &Projection), With<GasCamera>>,
    mut edges: Query<(&ViewEdge, &mut Node, &mut UiTransform)>,
    mut previous: Local<Vec<Vec2>>,
) {
    let Some((camera, transform, projection)) = cameras.iter().next() else {
        return;
    };
    let viewport = camera
        .logical_viewport_size()
        .or_else(|| {
            windows
                .single()
                .ok()
                .map(|w| Vec2::new(w.width(), w.height()))
        })
        .unwrap_or(Vec2::new(1600.0, 900.0));
    let Some(view) = &snapshot.view else { return };
    let size = view.size;
    let polygon = ground_footprint(transform, projection, viewport, view.ground_level as f32)
        .map(|corners| {
            clip_to_map(corners.map(|p| Vec2::new(p.x / size[0] as f32, p.y / size[2] as f32)))
        })
        .unwrap_or_default();
    let pixels: Vec<Vec2> = polygon.into_iter().map(|p| p * MAP_PIXELS).collect();
    if pixels.len() == previous.len()
        && pixels
            .iter()
            .zip(previous.iter())
            .all(|(a, b)| a.distance_squared(*b) < 0.04)
    {
        return;
    }
    for (edge, mut node, mut transform) in &mut edges {
        if pixels.len() < 3 || edge.index >= pixels.len() {
            node.display = Display::None;
            continue;
        }
        let start = pixels[edge.index];
        let end = pixels[(edge.index + 1) % pixels.len()];
        let delta = end - start;
        let length = delta.length();
        let middle = (start + end) * 0.5;
        node.display = Display::Flex;
        node.left = px(middle.x - length * 0.5);
        node.top = px(middle.y - edge.thickness * 0.5);
        node.width = px(length);
        transform.rotation = Rot2::radians(delta.y.atan2(delta.x));
    }
    *previous = pixels;
}
fn build_terrain_pixels(sim: &BlastRange, side: u32) -> Vec<u8> {
    let size = sim.size();
    let total = (side * side) as usize;
    if size[0] == 0 || size[1] == 0 || size[2] == 0 || total == 0 {
        return vec![0; total * 4];
    }
    const SOIL: [u8; 3] = [34, 44, 54];
    const TURF: [u8; 3] = [24, 50, 38];
    const FOREST: [u8; 3] = [18, 56, 34];
    const ROCK: [u8; 3] = [48, 58, 68];
    const WATER: [u8; 3] = [10, 48, 92];
    const CONCRETE: [u8; 3] = [68, 82, 94];
    let mut raw_heights = vec![0.0_f32; total];
    let mut surfaces = vec![(SOIL, false); total];
    for gz in 0..side {
        let wz0 = (gz * size[2] / side).min(size[2] - 1);
        let wz1 = (((gz + 1) * size[2] / side).saturating_sub(1)).clamp(wz0, size[2] - 1);
        let wz_mid = (wz0 + wz1) / 2;
        for gx in 0..side {
            let wx0 = (gx * size[0] / side).min(size[0] - 1);
            let wx1 = (((gx + 1) * size[0] / side).saturating_sub(1)).clamp(wx0, size[0] - 1);
            let wx_mid = (wx0 + wx1) / 2;
            let mut has_water = false;
            let mut forest_hits = 0u8;
            let mut turf_hits = 0u8;
            let mut concrete_hits = 0u8;
            let mut rock_hits = 0u8;
            let samples = [(wx0, wz0), (wx1, wz0), (wx0, wz1), (wx1, wz1)];
            for (sx, sz) in samples {
                let c = sim.world.column_ceiling(sx, sz);
                let y = c.saturating_sub(1).min(size[1] - 1);
                let mat = sim_core::blast::material(&sim.world, [sx as i32, y as i32, sz as i32]);
                if mat == modding::water::MATERIAL
                    || (c < size[1] && sim.water.amount([sx, c, sz]) > 0)
                {
                    has_water = true;
                } else if matches!(mat, 4 | 5) {
                    forest_hits += 1;
                } else if mat == 7 {
                    turf_hits += 1;
                } else if matches!(mat, 2 | 3 | 8) {
                    concrete_hits += 1;
                } else if mat == 6 {
                    rock_hits += 1;
                }
            }
            let ceiling = sim.world.column_ceiling(wx_mid, wz_mid);
            let y_top = ceiling.saturating_sub(1).min(size[1] - 1);
            let m = sim_core::blast::material(&sim.world, [wx_mid as i32, y_top as i32, wz_mid as i32]);
            let ground_h = if matches!(m, 4 | 5) {
                sim_core::blast::motion::floor(&sim.world, wx_mid as i32, wz_mid as i32) as f32
            } else {
                ceiling as f32
            };
            let base = if has_water {
                WATER
            } else if concrete_hits >= 2 {
                CONCRETE
            } else if forest_hits >= 2 {
                FOREST
            } else if forest_hits == 1 && turf_hits >= 1 {
                [21, 53, 36]
            } else if turf_hits >= 2 {
                TURF
            } else if rock_hits >= 2 {
                ROCK
            } else if forest_hits == 1 {
                [26, 50, 44]
            } else if turf_hits == 1 {
                [29, 47, 46]
            } else {
                SOIL
            };
            let idx = (gz * side + gx) as usize;
            raw_heights[idx] = ground_h;
            surfaces[idx] = (base, has_water);
        }
    }
    let mut heights = vec![0.0_f32; total];
    for gz in 0..side {
        let z0 = gz.saturating_sub(1);
        let z1 = (gz + 1).min(side - 1);
        for gx in 0..side {
            let x0 = gx.saturating_sub(1);
            let x1 = (gx + 1).min(side - 1);
            let mut sum = 0.0_f32;
            let mut cnt = 0.0_f32;
            for zz in z0..=z1 {
                for xx in x0..=x1 {
                    sum += raw_heights[(zz * side + xx) as usize];
                    cnt += 1.0;
                }
            }
            heights[(gz * side + gx) as usize] = sum / cnt;
        }
    }
    let sun = Vec3::new(-0.5, 0.8, -0.3).normalize();
    let mut pixels = Vec::with_capacity(total * 4);
    for gz in 0..side {
        let z_prev = gz.saturating_sub(1);
        let z_next = (gz + 1).min(side - 1);
        for gx in 0..side {
            let x_prev = gx.saturating_sub(1);
            let x_next = (gx + 1).min(side - 1);
            let idx = (gz * side + gx) as usize;
            let h = heights[idx];
            let (base, is_water) = surfaces[idx];
            let hx_prev = heights[(gz * side + x_prev) as usize];
            let hx_next = heights[(gz * side + x_next) as usize];
            let hz_prev = heights[(z_prev * side + gx) as usize];
            let hz_next = heights[(z_next * side + gx) as usize];
            let normal = Vec3::new(hx_prev - hx_next, 2.0, hz_prev - hz_next).normalize_or_zero();
            let mut l = (0.62 + 0.55 * normal.dot(sun)).clamp(0.35, 1.15);
            if !is_water {
                let band = (h / 8.0).floor() as i32;
                let band_right = (hx_next / 8.0).floor() as i32;
                let band_down = (hz_next / 8.0).floor() as i32;
                if band != band_right || band != band_down {
                    l *= 0.66;
                }
            }
            pixels.extend(base.map(|v| (f32::from(v) * l).round().clamp(0.0, 255.0) as u8));
            pixels.push(255);
        }
    }
    pixels
}

pub fn update_terrain(
    scene: Res<Scene>,
    scale: Option<Res<UiScale>>,
    mut images: ResMut<Assets<Image>>,
    mut maps: Query<(&mut MiniMap, &mut ImageNode)>,
) {
    let side = texture_side(scale.as_ref().map_or(1.0, |s| s.0));
    for (mut map, mut image) in &mut maps {
        if map.generation != Some(scene.generation) || map.side != side {
            let pixels = build_terrain_pixels(&scene.sim, side);
            let texture = Image::new(
                Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                pixels,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            if map.generation.is_some() && images.contains(&image.image) {
                *images.get_mut(&image.image).unwrap() = texture;
            } else {
                image.image = images.add(texture);
            }
            map.generation = Some(scene.generation);
            map.side = side;
        }
    }
}

pub fn input(
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: Option<ResMut<Panel>>,
    mut mouse: Option<ResMut<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    maps: Query<(&Interaction, &bevy::ui::RelativeCursorPosition), With<MiniMap>>,
    mut dragging: Local<bool>,
) {
    let size = scene.sim.size();
    let lmb_pressed = mouse.as_ref().is_some_and(|m| m.pressed(MouseButton::Left));
    let lmb_just = mouse
        .as_ref()
        .is_some_and(|m| m.just_pressed(MouseButton::Left));
    let rmb_just = mouse
        .as_ref()
        .is_some_and(|m| m.just_pressed(MouseButton::Right));
    let shift = keys
        .as_ref()
        .is_some_and(|k| k.pressed(KeyCode::ShiftLeft) || k.pressed(KeyCode::ShiftRight));
    if !lmb_pressed && !maps.iter().any(|(i, _)| *i == Interaction::Pressed) {
        *dragging = false;
    }
    for (interaction, cursor) in &maps {
        if rmb_just && cursor.cursor_over() {
            if let Some(uv) = cursor.normalized {
                let dest = destination(uv, size);
                let goal = [
                    (dest.x.round() as i32).clamp(0, size[0].saturating_sub(1) as i32),
                    (dest.y.round() as i32).clamp(0, size[2].saturating_sub(1) as i32),
                ];
                workbench::issue_minimap_move_order(
                    &mut scene,
                    &edit,
                    panel.as_deref_mut(),
                    goal,
                    shift,
                );
                if let Some(m) = mouse.as_mut() {
                    m.clear_just_pressed(MouseButton::Right);
                }
            }
            continue;
        }
        let over_press = cursor.cursor_over() && (*interaction == Interaction::Pressed || lmb_just);
        if over_press {
            *dragging = true;
        }
        if over_press || (*dragging && lmb_pressed && cursor.cursor_over()) {
            if let Some(uv) = cursor.normalized {
                let gun_at = scene.sim.gun.at;
                let dest = destination(uv, size);
                edit.pan_to_world(scene.generation, &mut scene.view, dest, gun_at, size);
            }
        }
    }
}

pub fn refresh_markers(
    snapshot: Res<super::super::ui_snapshot::UiSnapshot>,
    edit: Res<Workshop>,
    panel: Res<Panel>,
    mut markers: Query<(
        &Marker,
        &mut Node,
        &mut BackgroundColor,
        Option<&mut BorderColor>,
    )>,
) {
    let Some(view) = &snapshot.view else { return };
    let size = view.size;
    for (Marker(i), mut node, mut color, border) in &mut markers {
        if *i == modding::range::MAX_RANGE_UNITS + 1 {
            let point = panel.mission.as_ref().and_then(MissionRun::waypoint);
            node.display = if point.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            if let Some((p, _)) = point {
                node.width = px(7.0);
                node.height = px(7.0);
                node.margin = UiRect {
                    left: px(-3.5),
                    top: px(-3.5),
                    ..default()
                };
                node.border = UiRect::all(px(1.0));
                node.left = percent(100.0 * p[0] as f32 / size[0] as f32);
                node.top = percent(100.0 * p[1] as f32 / size[2] as f32);
                *color = BackgroundColor(theme::ACCENT);
                if let Some(mut border) = border {
                    *border = BorderColor::all(Color::srgba(0.012, 0.028, 0.044, 0.90));
                }
            }
            continue;
        }

        let unit = if *i == modding::range::MAX_RANGE_UNITS {
            (!view.battle).then_some(&view.gun)
        } else {
            view.units.get(*i)
        };
        node.display = if unit.is_some_and(|u| u.status.alive) {
            Display::Flex
        } else {
            Display::None
        };
        if let Some(u) = unit {
            let selected = edit.selected_units.contains(i)
                || (edit.selected_units.is_empty() && edit.controlled == Some(*i));
            let is_command = matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::Commander);
            let width = if is_command {
                9.0
            } else if u.kind.emplacement() {
                6.0
            } else {
                4.0
            };
            node.width = px(width);
            node.height = px(width);
            node.margin = UiRect {
                left: px(-width * 0.5),
                top: px(-width * 0.5),
                ..default()
            };
            node.left = percent(100.0 * u.position[0].to_f64_lossy() as f32 / size[0] as f32);
            node.top = percent(100.0 * u.position[2].to_f64_lossy() as f32 / size[2] as f32);
            let allied = *i == modding::range::MAX_RANGE_UNITS || u.allied;
            if selected {
                color.0 = Color::WHITE;
                node.border = UiRect::all(px(1.0));
                if let Some(mut border) = border {
                    *border = BorderColor::all(theme::CYAN);
                }
            } else {
                color.0 = if allied { theme::CYAN } else { theme::DANGER };
                if is_command {
                    node.border = UiRect::all(px(1.0));
                    if let Some(mut border) = border {
                        *border = BorderColor::all(Color::srgba(0.012, 0.028, 0.044, 0.92));
                    }
                } else {
                    node.border = UiRect::ZERO;
                    if let Some(mut border) = border {
                        *border = BorderColor::all(Color::NONE);
                    }
                }
            }
        }
    }
}

fn destination(cursor: Vec2, size: [u32; 3]) -> Vec2 {
    (cursor + Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::ONE)
        * Vec2::new(size[0] as f32, size[2] as f32)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detached_markers_follow_publication_and_hide_removed_generation_slots() {
        use super::super::super::ui_snapshot::UiSnapshot;
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let view = sim_core::blast::read_model::View::new(&sim, 4);
        let pos = view.units[0].position;
        let size = view.size;
        drop(sim);
        let mut app = App::new();
        app.insert_resource(UiSnapshot {
            view: Some(view),
            ..default()
        })
        .insert_resource(Workshop::new(None, false))
        .insert_resource(Panel::new(false, false))
        .add_systems(Update, refresh_markers);
        let marker = app
            .world_mut()
            .spawn((Marker(0), Node::default(), BackgroundColor::default()))
            .id();
        let waypoint = app
            .world_mut()
            .spawn((
                Marker(modding::range::MAX_RANGE_UNITS + 1),
                Node::default(),
                BackgroundColor::default(),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::None
        );
        app.world_mut().resource_mut::<Panel>().mission = modding::range_skirmish::stock(6)
            .unwrap()
            .mission
            .map(MissionRun::new);
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::Flex
        );
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().left,
            percent(100.0 * 4700.0 / size[0] as f32)
        );
        app.world_mut().resource_mut::<Panel>().mission = None;
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::None
        );
        let node = app.world().get::<Node>(marker).unwrap();
        assert_eq!(node.display, Display::Flex);
        assert_eq!(
            node.left,
            percent(100.0 * pos[0].to_f64_lossy() as f32 / size[0] as f32)
        );
        {
            let mut snapshot = app.world_mut().resource_mut::<UiSnapshot>();
            let view = snapshot.view.as_mut().unwrap();
            view.generation += 1;
            view.units.clear();
        }
        app.update();
        assert_eq!(
            app.world().get::<Node>(marker).unwrap().display,
            Display::None
        );
    }

    #[test]
    fn minimap_cursor_maps_centre_and_corners_to_world() {
        let size = [10000, 192, 8000];
        assert_eq!(destination(Vec2::ZERO, size), Vec2::new(5000.0, 4000.0));
        assert_eq!(destination(Vec2::splat(-0.5), size), Vec2::ZERO);
        assert_eq!(
            destination(Vec2::splat(0.5), size),
            Vec2::new(10000.0, 8000.0)
        );
        assert_eq!(
            destination(Vec2::new(2.0, -1.0), size),
            Vec2::new(10000.0, 0.0)
        );
    }

    #[test]
    fn camera_footprint_follows_orbit_and_clips_to_the_map() {
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: 100.0,
            },
            ..OrthographicProjection::default_3d()
        });
        let transform = Transform::from_xyz(500.0, 400.0, 800.0)
            .looking_at(Vec3::new(500.0, 16.0, 500.0), Vec3::Y);
        let corners =
            ground_footprint(&transform, &projection, Vec2::new(800.0, 600.0), 16.0).unwrap();
        let centre = corners.iter().copied().sum::<Vec2>() / 4.0;
        assert!((centre - Vec2::new(500.0, 500.0)).length() < 0.01);
        let rotated = Transform::from_xyz(800.0, 400.0, 500.0)
            .looking_at(Vec3::new(500.0, 16.0, 500.0), Vec3::Y);
        let rotated_corners =
            ground_footprint(&rotated, &projection, Vec2::new(800.0, 600.0), 16.0).unwrap();
        assert!((corners[0] - rotated_corners[0]).length() > 10.0);

        let clipped = clip_to_map([
            Vec2::new(-1.0, -1.0),
            Vec2::new(2.0, -1.0),
            Vec2::new(2.0, 2.0),
            Vec2::new(-1.0, 2.0),
        ]);
        assert_eq!(clipped.len(), 4);
        assert!(clipped
            .iter()
            .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)));
    }

    #[test]
    fn minimap_texture_scales_with_ui_scale_and_markers_center_by_role_without_yellow() {
        use super::super::super::ui_snapshot::UiSnapshot;
        assert_eq!(texture_side(0.75), 142);
        assert_eq!(texture_side(1.0), 142);
        assert_eq!(texture_side(1.5), 213);
        assert_eq!(texture_side(2.0), 284);
        assert_eq!(texture_side(4.0), 284);

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [900, 16, 900];
        layout.clear_min = [1, 1];
        layout.clear_max = [1023, 1023];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 256, 1024],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 16, 1024],
                material: 1,
            },
        ];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: false,
                at: [340, 16, 260],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [520, 16, 480],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let view = sim_core::blast::read_model::View::new(&sim, 1);
        drop(sim);

        let mut edit = Workshop::new(Some(layout), false);
        edit.selected_units = vec![0];
        edit.controlled = Some(0);
        let mut app = App::new();
        app.insert_resource(UiSnapshot {
            view: Some(view),
            ..default()
        })
        .insert_resource(edit)
        .insert_resource(Panel::new(false, false))
        .add_systems(Update, refresh_markers);
        let m0 = app
            .world_mut()
            .spawn((
                Marker(0),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
            ))
            .id();
        let m1 = app
            .world_mut()
            .spawn((
                Marker(1),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
            ))
            .id();
        let m2 = app
            .world_mut()
            .spawn((
                Marker(2),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
            ))
            .id();
        app.update();

        // Selected mobile Tank: 4x4, centered (-2, -2), WHITE fill + CYAN 1px outline.
        let n0 = app.world().get::<Node>(m0).unwrap();
        assert_eq!((n0.width, n0.height), (px(4.0), px(4.0)));
        assert_eq!((n0.margin.left, n0.margin.top), (px(-2.0), px(-2.0)));
        assert_eq!(app.world().get::<BackgroundColor>(m0).unwrap().0, Color::WHITE);
        assert_eq!(*app.world().get::<BorderColor>(m0).unwrap(), BorderColor::all(theme::CYAN));

        // Enemy building TurretT1: 6x6, centered (-3, -3), DANGER fill.
        let n1 = app.world().get::<Node>(m1).unwrap();
        assert_eq!((n1.width, n1.height), (px(6.0), px(6.0)));
        assert_eq!((n1.margin.left, n1.margin.top), (px(-3.0), px(-3.0)));
        assert_eq!(app.world().get::<BackgroundColor>(m1).unwrap().0, theme::DANGER);

        // Allied Base: 9x9, centered (-4.5, -4.5), CYAN fill + 1px border.
        let n2 = app.world().get::<Node>(m2).unwrap();
        assert_eq!((n2.width, n2.height), (px(9.0), px(9.0)));
        assert_eq!((n2.margin.left, n2.margin.top), (px(-4.5), px(-4.5)));
        assert_eq!(app.world().get::<BackgroundColor>(m2).unwrap().0, theme::CYAN);
        assert_eq!(n2.border.left, px(1.0));
    }

    #[test]
    fn minimap_lmb_preserves_zoom_and_rmb_issues_move_and_queued_orders() {
        use sim_core::blast::battle::Order;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [640, 256, 640];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [560, 16, 560];
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 256, 640],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 16, 640],
                material: 1,
            },
        ];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [540, 16, 540],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        edit.zoom = 0.45;
        edit.selected_units = vec![0];
        edit.controlled = Some(0);
        let mut app = hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, input);
        let map = app
            .world_mut()
            .spawn((
                MiniMap::default(),
                Interaction::Pressed,
                bevy::ui::RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::ZERO),
                },
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().resource::<Workshop>().zoom,
            0.45,
            "minimap LMB must preserve the player's current zoom"
        );

        // RMB issues canonical Move order to map centre (320, 320).
        *app.world_mut().get_mut::<Interaction>(map).unwrap() = Interaction::Hovered;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            Order::Move
        );
        assert_eq!(
            app.world().resource::<Scene>().sim.units[0].motion.destination,
            Some([320, 320])
        );

        // Shift+RMB queues an additional waypoint via Command::QueueOrder.
        app.world_mut()
            .get_mut::<bevy::ui::RelativeCursorPosition>(map)
            .unwrap()
            .normalized = Some(Vec2::new(0.25, 0.25));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        {
            let mut m = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            m.reset_all();
            m.press(MouseButton::Right);
        }
        app.update();
        assert_eq!(
            app.world().resource::<Scene>().sim.order_queue(0).len(),
            2,
            "Shift+RMB on minimap must append a second move waypoint to the active order"
        );
    }
}
