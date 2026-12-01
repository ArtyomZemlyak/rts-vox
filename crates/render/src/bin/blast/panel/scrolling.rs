//! Optical drawer scrollbar. UI geometry only; no world or simulation access.
use super::*;
use bevy::ui::RelativeCursorPosition;

#[derive(Component)]
pub struct Track(pub(super) Entity);
#[derive(Component)]
pub struct Thumb(Entity);
#[derive(Component)]
pub struct Hint;

pub fn build(commands: &mut Commands, parent: Entity, viewport: Entity) {
    commands
        .spawn((
            ChildOf(parent),
            Track(viewport),
            RelativeCursorPosition::default(),
            Node {
                width: px(12),
                flex_shrink: 0.,
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|p| {
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(5),
                    top: px(0),
                    bottom: px(0),
                    width: px(2),
                    ..default()
                },
                BackgroundColor(theme::FRAME.with_alpha(0.3)),
                Pickable::IGNORE,
            ));
            p.spawn((
                Thumb(viewport),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(3),
                    right: px(3),
                    ..default()
                },
                BackgroundColor(theme::INSTRUMENT),
                Pickable::IGNORE,
            ));
        });
}

/// Maximum scroll, thumb height and thumb top, in logical UI pixels.
pub(crate) fn geometry(view: f32, content: f32, track: f32, position: f32) -> (f32, f32, f32) {
    let max = (content - view).max(0.0);
    let thumb = if content > 0.0 {
        (track * view / content).clamp(24.0_f32.min(track), track)
    } else {
        track
    };
    let top = if max > 0.0 {
        position.clamp(0.0, max) / max * (track - thumb)
    } else {
        0.0
    };
    (max, thumb, top)
}

pub fn update(
    panel: Res<Panel>,
    menu: Option<Res<frontend::Menu>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    mut areas: Query<(&ComputedNode, &mut ScrollPosition), With<DrawerBody>>,
    mut tracks: Query<
        (
            &Track,
            &ComputedNode,
            &RelativeCursorPosition,
            &mut Visibility,
        ),
        Without<Hint>,
    >,
    mut thumbs: Query<(&Thumb, &mut Node, &mut BackgroundColor)>,
    mut hints: Query<&mut Visibility, (With<Hint>, Without<Track>)>,
    mut drag: Local<Option<(Entity, f32)>>,
    mut context: Local<Option<u8>>,
) {
    let input = panel.drawer != 0
        && frontend::in_session(menu)
        && !windows.single().is_ok_and(|w| !w.focused);
    if !input || !mouse.pressed(MouseButton::Left) || *context != Some(panel.drawer) {
        *drag = None;
    }
    *context = Some(panel.drawer);
    let mut overflowing = false;
    for (Track(viewport), track, cursor, mut visible) in &mut tracks {
        let Ok((node, mut pos)) = areas.get_mut(*viewport) else {
            continue;
        };
        let factor = node.inverse_scale_factor();
        let height = (track.size().y * track.inverse_scale_factor()).max(0.);
        let view = node.size().y * factor;
        let content = node.content_size().y * factor;
        let (max, thumb, top) = geometry(view, content, height, pos.y);
        let show = panel.drawer != 0 && view > 0. && height > 0. && max > 0.5;
        overflowing |= show;
        let next = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visible != next {
            *visible = next;
        }
        if !show {
            *drag = None;
        }
        // A hidden drawer has zero computed size. Preserve its position until it is laid out again.
        if view <= 0. || height <= 0. {
            continue;
        }
        // RelativeCursorPosition is centered: -0.5 at the top, +0.5 at the bottom.
        let y = cursor.normalized.map(|p| (p.y + 0.5) * height);
        if show && input && mouse.just_pressed(MouseButton::Left) && cursor.cursor_over() {
            if let Some(y) = y {
                let grab = if (top..=top + thumb).contains(&y) {
                    y - top
                } else {
                    thumb / 2.
                };
                *drag = Some((*viewport, grab));
            }
        }
        if let Some((target, grab)) = *drag {
            if target == *viewport {
                if let Some(y) = y {
                    let value = if height > thumb {
                        ((y - grab) / (height - thumb)).clamp(0., 1.) * max
                    } else {
                        0.
                    };
                    if pos.y != value {
                        pos.y = value;
                    }
                }
            }
        }
        let value = pos.y.clamp(0., max);
        if pos.y != value {
            pos.y = value;
        }
        let (_, thumb, top) = geometry(view, content, height, pos.y);
        for (Thumb(target), mut style, mut ink) in &mut thumbs {
            if target != viewport {
                continue;
            }
            if style.top != px(top) {
                style.top = px(top);
            }
            if style.height != px(thumb) {
                style.height = px(thumb);
            }
            let next =
                if input && (cursor.cursor_over() || drag.is_some_and(|(e, _)| e == *viewport)) {
                    theme::CYAN
                } else {
                    theme::INSTRUMENT
                };
            if ink.0 != next {
                ink.0 = next;
            }
        }
    }
    // Reserve the strip's height to avoid a layout feedback loop near the fit threshold.
    for mut hint in &mut hints {
        let next = if overflowing {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *hint != next {
            *hint = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_over_the_rail_scrolls_its_viewport_only() {
        use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
        let mut app = App::new();
        app.add_message::<MouseWheel>()
            .add_systems(Update, super::super::scroll);
        let make_area = |app: &mut App| {
            app.world_mut()
                .spawn((
                    ScrollPanel,
                    RelativeCursorPosition::default(),
                    ScrollPosition::default(),
                    ComputedNode {
                        size: Vec2::new(200., 100.),
                        content_size: Vec2::new(200., 400.),
                        inverse_scale_factor: 1.,
                        ..default()
                    },
                ))
                .id()
        };
        let viewport = make_area(&mut app);
        let other = make_area(&mut app);
        let window = app.world_mut().spawn_empty().id();
        app.world_mut().spawn((
            Track(viewport),
            RelativeCursorPosition {
                cursor_over: true,
                normalized: Some(Vec2::ZERO),
            },
        ));
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.,
            y: -1.,
            window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(viewport).unwrap().y, 32.);
        assert_eq!(app.world().get::<ScrollPosition>(other).unwrap().y, 0.);
        {
            let mut node = app.world_mut().get_mut::<ComputedNode>(viewport).unwrap();
            node.size.y = 0.;
            node.content_size.y = 0.;
        }
        app.update();
        assert_eq!(
            app.world().get::<ScrollPosition>(viewport).unwrap().y,
            32.,
            "stale rail hover must not reset a hidden viewport"
        );
    }

    #[test]
    fn drawer_scroll_click_drag_focus_resize_and_fit_work_at_both_scales() {
        for scale in [1., 2.] {
            let mut panel = Panel::new(false, false);
            panel.drawer = 1;
            let mut app = App::new();
            app.insert_resource(panel)
                .insert_resource(ButtonInput::<MouseButton>::default())
                .add_systems(Update, update);
            let window = app
                .world_mut()
                .spawn(Window {
                    focused: true,
                    ..default()
                })
                .id();
            let viewport = app
                .world_mut()
                .spawn((
                    DrawerBody,
                    ComputedNode {
                        size: Vec2::new(200., 100.) * scale,
                        content_size: Vec2::new(200., 400.) * scale,
                        inverse_scale_factor: 1. / scale,
                        ..default()
                    },
                    ScrollPosition::default(),
                ))
                .id();
            let track_node = ComputedNode {
                size: Vec2::new(12., 100.) * scale,
                inverse_scale_factor: 1. / scale,
                ..default()
            };
            // Derive samples through Bevy's real normalization contract, rather than assuming 0..1.
            let center = track_node.normalize_point(default(), Vec2::ZERO);
            let outside = track_node.normalize_point(default(), Vec2::new(0., 100. * scale));
            let top = track_node.normalize_point(default(), Vec2::new(0., -50. * scale));
            let track = app
                .world_mut()
                .spawn((
                    Track(viewport),
                    track_node,
                    RelativeCursorPosition {
                        cursor_over: true,
                        normalized: center,
                    },
                    Visibility::Inherited,
                ))
                .id();
            app.world_mut().spawn((
                Thumb(viewport),
                Node::default(),
                BackgroundColor(theme::INSTRUMENT),
            ));
            let hint = app.world_mut().spawn((Hint, Visibility::Hidden)).id();
            app.update();
            assert_eq!(
                *app.world().get::<Visibility>(hint).unwrap(),
                Visibility::Inherited
            );
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                150.,
                "click centers the thumb in logical pixels"
            );
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .clear_just_pressed(MouseButton::Left);
            app.world_mut()
                .get_mut::<RelativeCursorPosition>(track)
                .unwrap()
                .normalized = outside;
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                300.,
                "drag outside track clamps to the end"
            );
            app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
            app.world_mut()
                .get_mut::<RelativeCursorPosition>(track)
                .unwrap()
                .normalized = top;
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                300.,
                "losing focus cancels the drag"
            );
            app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
            app.world_mut().resource_mut::<Panel>().drawer = 6;
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                300.,
                "held mouse must not resume a drag on another tab"
            );
            {
                let mut node = app.world_mut().get_mut::<ComputedNode>(viewport).unwrap();
                node.size.y = 0.;
                node.content_size.y = 0.;
            }
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                300.,
                "hiding a panel must preserve its place"
            );
            app.world_mut()
                .get_mut::<ComputedNode>(viewport)
                .unwrap()
                .size
                .y = 100. * scale;
            app.world_mut()
                .get_mut::<ComputedNode>(viewport)
                .unwrap()
                .content_size
                .y = 80. * scale;
            app.update();
            assert_eq!(
                app.world().get::<ScrollPosition>(viewport).unwrap().y,
                0.,
                "shorter content clears the stale offset"
            );
            assert_eq!(
                *app.world().get::<Visibility>(track).unwrap(),
                Visibility::Hidden
            );
            assert_eq!(
                *app.world().get::<Visibility>(hint).unwrap(),
                Visibility::Hidden
            );
        }
    }
}
