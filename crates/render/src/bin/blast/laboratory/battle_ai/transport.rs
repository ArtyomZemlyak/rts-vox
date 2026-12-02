use super::*;
use bevy::ui::{FocusPolicy, RelativeCursorPosition};

#[derive(Component)]
pub struct Track;

#[derive(Component)]
pub enum Cursor {
    Fill,
    Handle,
    Change(usize),
}

pub(in super::super) fn build(p: &mut ChildSpawnerCommands, f: &TextFont) {
    let font = |size: f32| TextFont {
        font_size: size.into(),
        ..f.clone()
    };
    p.spawn(Node {
        align_items: AlignItems::Center,
        flex_wrap: FlexWrap::Wrap,
        column_gap: px(5),
        row_gap: px(4),
        ..default()
    })
    .with_children(|p| {
        for (name, icon, action) in [
            ("Пуск", "", LabAction::AiPlay),
            ("Тик", "step-forward", LabAction::Step),
            ("До решения", "", LabAction::AiStepDecision),
        ] {
            let id = ui::control(p, &font(14.0), name, icon, action);
            if action == LabAction::AiPlay {
                p.commands().entity(id).insert(Node {
                    min_width: px(103),
                    min_height: px(37),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::bottom(px(2)),
                    ..default()
                });
            }
        }
        p.spawn(Node {
            column_gap: px(2),
            margin: UiRect::horizontal(px(4)),
            ..default()
        })
        .with_children(|p| {
            for (speed, name) in [(250, "0.25×"), (500, "0.5×"), (1000, "1×")] {
                let id = ui::control(p, &font(13.0), name, "", LabAction::TimeScale(speed));
                p.commands().entity(id).insert(Node {
                    min_height: px(34),
                    padding: UiRect::axes(px(7), px(4)),
                    align_items: AlignItems::Center,
                    border: UiRect::bottom(px(2)),
                    ..default()
                });
            }
        });
        ui::control(p, &font(14.0), "Повтор", "undo-2", LabAction::Repeat);
        ui::control(p, &font(14.0), "Сценарии", "", LabAction::Tab(TAB));
    });
    p.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        column_gap: px(6),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    })
    .with_children(|p| {
        label(p, &font(13.0), "", Some(39));
        ui::ai_controls(
            p,
            &font(13.0),
            &[
                ("‹ Раньше", LabAction::AiHistory(-1)),
                ("Позже ›", LabAction::AiHistory(1)),
                ("‹ Смена", LabAction::AiChange(-1)),
                ("Смена ›", LabAction::AiChange(1)),
                ("К последнему", LabAction::AiHistory(0)),
            ],
        );
    });
    p.spawn((
        Button,
        Track,
        RelativeCursorPosition::default(),
        Node {
            width: percent(100),
            height: px(20),
            padding: UiRect::horizontal(px(5)),
            align_items: AlignItems::Center,
            border: UiRect::all(px(1)),
            ..default()
        },
        BackgroundColor(theme::BUTTON),
        BorderColor::all(theme::FRAME),
    ))
    .with_children(|p| {
        p.spawn((
            Node {
                width: percent(100),
                height: px(4),
                ..default()
            },
            BackgroundColor(theme::FRAME),
            FocusPolicy::Pass,
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            p.spawn((
                Cursor::Fill,
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(0),
                    height: px(4),
                    ..default()
                },
                BackgroundColor(theme::FOCUS),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                Cursor::Handle,
                Node {
                    position_type: PositionType::Absolute,
                    width: px(5),
                    height: px(12),
                    top: px(-4),
                    display: Display::None,
                    ..default()
                },
                UiTransform::from_translation(Val2::new(px(-2), px(0))),
                BackgroundColor(theme::FOCUS),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            for index in 0..JOURNAL_LIMIT {
                p.spawn((
                    Cursor::Change(index),
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(-7),
                        width: px(7),
                        height: px(4),
                        display: Display::None,
                        ..default()
                    },
                    UiTransform::from_translation(Val2::new(px(-3), px(0))),
                    BackgroundColor(CHANGE_INK),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            }
        });
    });
}

fn nearest(state: &State, fraction: f32) -> Option<u32> {
    let first = state.journal.front()?.tick();
    let last = state.journal.back()?.tick();
    let wanted = replay::tick_at(first, last, fraction);
    let next = state.journal.partition_point(|entry| entry.tick() < wanted);
    let tick = state.journal[next.min(state.journal.len() - 1)].tick();
    Some(match next.checked_sub(1).map(|i| state.journal[i].tick()) {
        Some(prev) if wanted - prev < tick - wanted => prev,
        _ => tick,
    })
}

#[derive(Default)]
pub struct Drag {
    active: bool,
    tick: Option<u32>,
}

pub fn update(
    mut lab: ResMut<Laboratory>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    tracks: Query<(&Interaction, &RelativeCursorPosition), With<Track>>,
    mut marks: Query<(&Cursor, &mut Node, &mut BackgroundColor)>,
    mut drag: Local<Drag>,
) {
    if !lab.active() || !active(&lab) || lab.ui.tab != DECISIONS || lab.replay.position.is_some() {
        *drag = Drag::default();
        return;
    }
    let input = !lab.ui.help && !lab.browser && !windows.single().is_ok_and(|w| !w.focused);
    if !input || !mouse.pressed(MouseButton::Left) {
        *drag = Drag::default();
    }
    if let Ok((interaction, cursor)) = tracks.single() {
        if input
            && mouse.just_pressed(MouseButton::Left)
            && *interaction == Interaction::Pressed
            && cursor.cursor_over()
        {
            drag.active = true;
        }
        if drag.active {
            if let Some(tick) = cursor
                .normalized
                .and_then(|p| nearest(&lab.battle_ai, p.x + 0.5))
            {
                if drag.tick != Some(tick) {
                    drag.tick = Some(tick);
                    lab.constructor.pending.push(LabAction::AiSeek(tick));
                }
            }
        }
    }
    let state = &lab.battle_ai;
    let at = drag.tick.or_else(|| state.frame().map(|frame| frame.tick));
    let bounds = state.journal.front().zip(state.journal.back());
    let position = |tick: u32| {
        bounds.map_or(0.0, |(first, last)| {
            let (first, last) = (first.tick(), last.tick());
            100.0 * (tick.clamp(first, last) - first) as f32 / (last - first).max(1) as f32
        })
    };
    let pct = at.map_or(0.0, position);
    let actor = state.focused_actor().map(|actor| actor.actor);
    let color = if state.archived() || drag.active {
        panel::theme::AMBER
    } else {
        theme::FOCUS
    };
    for (mark, mut node, mut ink) in &mut marks {
        match mark {
            Cursor::Fill if node.width != percent(pct) => node.width = percent(pct),
            Cursor::Handle => {
                let display = if at.is_some() {
                    Display::Flex
                } else {
                    Display::None
                };
                if node.display != display {
                    node.display = display;
                }
                if node.left != percent(pct) {
                    node.left = percent(pct);
                }
            }
            Cursor::Change(index) => {
                let frame = state
                    .journal
                    .get(*index)
                    .filter(|frame| state.marks_change(frame, actor));
                let display = if frame.is_some() {
                    Display::Flex
                } else {
                    Display::None
                };
                if node.display != display {
                    node.display = display;
                }
                if let Some(frame) = frame {
                    let left = percent(position(frame.tick()));
                    if node.left != left {
                        node.left = left;
                    }
                }
                continue;
            }
            _ => {}
        }
        ink.set_if_neq(BackgroundColor(color));
    }
}
