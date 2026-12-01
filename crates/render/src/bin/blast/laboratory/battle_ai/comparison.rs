use super::*;

// The diagnostic frame records up to twelve actors per side.
const ACTORS: usize = 12;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Unit,
    Comparison,
}

#[derive(Component)]
pub struct Row {
    pub side: usize,
    pub index: usize,
}

#[derive(Component)]
pub enum Readout {
    Title,
    Side(usize),
    Empty(usize),
    Unit(usize, usize),
    Order(usize, usize),
}

pub(in super::super) fn build(p: &mut ChildSpawnerCommands, font: &TextFont) {
    let small = TextFont {
        font_size: 12.0.into(),
        ..font.clone()
    };
    p.spawn((
        Panel::Comparison,
        Node {
            width: percent(100),
            display: Display::None,
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            ..default()
        },
    ))
    .with_children(|p| {
        p.spawn((
            Readout::Title,
            Text::default(),
            font.clone(),
            TextColor(theme::TEXT),
        ));
        p.spawn(Node {
            width: percent(100),
            column_gap: px(6),
            ..default()
        })
        .with_children(|p| {
            for (side, color) in COLORS.into_iter().enumerate() {
                p.spawn(Node {
                    flex_basis: px(0),
                    flex_grow: 1.0,
                    min_width: px(0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    ..default()
                })
                .with_children(|p| {
                    p.spawn((
                        Readout::Side(side),
                        Text::default(),
                        font.clone(),
                        TextColor(color),
                    ));
                    for index in 0..ACTORS {
                        p.spawn((
                            Row { side, index },
                            LabAction::AiActor(side, usize::MAX),
                            Button,
                            Node {
                                display: Display::None,
                                width: percent(100),
                                min_height: px(38),
                                padding: UiRect::axes(px(6), px(3)),
                                flex_direction: FlexDirection::Column,
                                justify_content: JustifyContent::Center,
                                border: UiRect::left(px(2)),
                                ..default()
                            },
                            BackgroundColor(theme::BUTTON),
                            BorderColor::all(color),
                        ))
                        .with_children(|p| {
                            p.spawn((
                                Readout::Unit(side, index),
                                Text::default(),
                                font.clone(),
                                TextColor(theme::TEXT),
                                Pickable::IGNORE,
                            ));
                            p.spawn((
                                Readout::Order(side, index),
                                Text::default(),
                                small.clone(),
                                TextColor(color),
                                Pickable::IGNORE,
                            ));
                        });
                    }
                    p.spawn((
                        Readout::Empty(side),
                        Text::default(),
                        small.clone(),
                        TextColor(theme::MUTED),
                    ));
                });
            }
        });
        p.spawn((
            Text::new("Нажмите на юнит, чтобы открыть разбор"),
            small,
            TextColor(theme::MUTED),
        ));
    });
}

fn order_caption(sim: &BlastRange, actor: &ActorTrace) -> String {
    let external = actor.external.filter(|attempt| attempt.outcome.accepted());
    let reason = external.map_or(actor.reason, |_| Reason::Ranked);
    let outcome = external.map_or(actor.policy_outcome, |attempt| Some(attempt.outcome));
    let mut caption = match actor.accepted_order() {
        Some(AiOrder::Attack(target)) => {
            format!(
                "Атака {} #{}",
                SIDES[usize::from(!sim.allied(target))],
                target + 1
            )
        }
        Some(AiOrder::Move(_)) => match reason {
            Reason::Guard => "Вернуться на пост",
            Reason::Kite => "Держать дистанцию",
            Reason::Flank => "Обойти преграду",
            Reason::Cover => "Уйти в укрытие",
            _ => "Манёвр",
        }
        .into(),
        Some(AiOrder::Auto) => "Автоогонь".into(),
        Some(AiOrder::Hold) => "Держать позицию".into(),
        None => {
            return match outcome {
                Some(Outcome::Rejected) => "Отклонён",
                Some(Outcome::PathFailed) => "Нет маршрута",
                Some(Outcome::Busy) => "Исполнитель занят",
                _ => "Приказа нет",
            }
            .into()
        }
    };
    if outcome == Some(Outcome::Queued) {
        caption.push_str("\nВ очереди");
    }
    caption
}

pub fn sync(
    lab: Res<Laboratory>,
    scene: Res<Scene>,
    mut panels: Query<(&Panel, &mut Node), Without<Row>>,
    mut rows: Query<(&Row, &mut Node, &mut LabAction), Without<Panel>>,
    mut texts: Query<(&Readout, &mut Text)>,
) {
    if !lab.active() || !active(&lab) || lab.ui.tab != DECISIONS {
        return;
    }
    let state = &lab.battle_ai;
    let mode = if state.overview {
        Panel::Comparison
    } else {
        Panel::Unit
    };
    for (&panel, mut node) in &mut panels {
        let display = if panel == mode {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    if mode == Panel::Unit {
        return;
    }
    let entry = state
        .frame_index()
        .filter(|_| lab.replay.position.is_none())
        .and_then(|index| state.journal.get(index));
    let frame = entry.map(|entry| &entry.decision);
    let read_side = |side| frame.map(|f| side_trace(f, side));
    let read_actor = |side, index| read_side(side).and_then(|s| s.actors.get(index));
    for (row, mut node, mut action) in &mut rows {
        let actor = read_actor(row.side, row.index);
        let display = if actor.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        action.set_if_neq(LabAction::AiActor(
            row.side,
            actor.map_or(usize::MAX, |a| a.actor),
        ));
    }
    for (kind, mut text) in &mut texts {
        let value = match *kind {
            Readout::Title => frame.map_or_else(
                || "Сравнение после первого решения".into(),
                |f| format!("Приказы А и Б · тик {}", f.tick),
            ),
            Readout::Side(side) => read_side(side).map_or_else(
                || SIDES[side].into(),
                |data| {
                    let shown = data.actors.len().min(ACTORS);
                    if data.telemetry.decisions > shown {
                        format!("{} · {shown}/{}", SIDES[side], data.telemetry.decisions)
                    } else {
                        format!("{} · приказов {shown}", SIDES[side])
                    }
                },
            ),
            Readout::Empty(side) => match frame {
                Some(f) if side == 0 && !f.allied_autonomous => "Ручное управление".into(),
                Some(f) if side_trace(f, side).actors.is_empty() => "Приказов на тике нет".into(),
                _ => String::new(),
            },
            Readout::Unit(side, index) => read_actor(side, index)
                .map_or_else(String::new, |actor| unit_name(&scene.sim, actor.actor)),
            Readout::Order(side, index) => {
                read_actor(side, index).map_or_else(String::new, |actor| {
                    if let Some(change) = entry.and_then(|entry| entry.change(actor.actor)) {
                        format!("Смена #{} на #{}", change.from + 1, change.to + 1)
                    } else {
                        order_caption(&scene.sim, actor)
                    }
                })
            }
        };
        if text.0 != value {
            text.0 = value;
        }
    }
}
