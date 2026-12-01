use super::*;
use bevy::text::Justify;

// The trace includes the four best costs plus a retained target when needed.
const ROWS: usize = 5;
const COST_WIDTH: f32 = 39.0;
const MODEL_WIDTH: f32 = 38.0;

#[derive(Component)]
pub struct Row(pub usize);

#[derive(Component)]
pub struct TargetList;

#[derive(Component)]
pub enum Readout {
    Title,
    Name(usize),
    Cost(usize),
    Model(usize),
    Details,
}

fn cell(p: &mut ChildSpawnerCommands, font: &TextFont, value: &str, width: Option<f32>) -> Entity {
    let (node, text) = width.map_or_else(
        || {
            (
                Node {
                    flex_grow: 1.0,
                    min_width: px(0),
                    ..default()
                },
                TextLayout::default(),
            )
        },
        |width| {
            (
                Node {
                    width: px(width),
                    flex_shrink: 0.0,
                    ..default()
                },
                TextLayout::no_wrap().with_justify(Justify::Right),
            )
        },
    );
    p.spawn((
        node,
        Text::new(value),
        font.clone(),
        text,
        TextColor(theme::TEXT),
        Pickable::IGNORE,
    ))
    .id()
}

pub(in super::super) fn build(p: &mut ChildSpawnerCommands, font: &TextFont) {
    p.spawn((
        TargetList,
        Node {
            display: Display::None,
            width: percent(100),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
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
            padding: UiRect::horizontal(px(5)),
            column_gap: px(4),
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|p| {
            for (title, width) in [
                ("Цель", None),
                ("Итог", Some(COST_WIDTH)),
                ("ML", Some(MODEL_WIDTH)),
            ] {
                let id = cell(p, font, title, width);
                p.commands().entity(id).insert(TextColor(theme::MUTED));
            }
        });
        for index in 0..ROWS {
            p.spawn((
                Row(index),
                LabAction::AiCandidate(usize::MAX),
                Button,
                Node {
                    min_height: px(24),
                    display: Display::None,
                    padding: UiRect::horizontal(px(4)),
                    align_items: AlignItems::Center,
                    column_gap: px(4),
                    border: UiRect::left(px(1)),
                    ..default()
                },
                BackgroundColor(theme::BUTTON),
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|p| {
                for (kind, width) in [
                    (Readout::Name(index), None),
                    (Readout::Cost(index), Some(COST_WIDTH)),
                    (Readout::Model(index), Some(MODEL_WIDTH)),
                ] {
                    let id = cell(p, font, "", width);
                    p.commands().entity(id).insert(kind);
                }
            });
        }
        p.spawn((
            Readout::Details,
            Text::default(),
            font.clone(),
            TextColor(INSPECTED),
        ));
    });
}

fn comparison(sim: &BlastRange, actor: &ActorTrace, candidate: &TargetScore) -> String {
    let status = match sight(sim, actor.actor, candidate) {
        _ if !candidate.in_reach => "Вне дальности",
        "открыт" => "Прямая видимость",
        "дуга" => "Выстрел по дуге",
        "закрыт" => "За укрытием",
        _ => "В дальности",
    };
    let Some(chosen) = actor
        .candidates
        .iter()
        .find(|c| Some(c.target) == actor.ranked_target)
    else {
        return status.to_owned();
    };
    if candidate.target == chosen.target {
        return format!("Цель ИИ · {status}");
    }
    let delta = candidate.cost - chosen.cost;
    match delta.cmp(&0) {
        std::cmp::Ordering::Greater => format!("{status} · хуже на {delta}"),
        std::cmp::Ordering::Less => format!("{status} · лучше на {}", delta.abs()),
        std::cmp::Ordering::Equal => format!("{status} · равная оценка"),
    }
}

pub fn sync(
    lab: Res<Laboratory>,
    scene: Res<Scene>,
    mut lists: Query<&mut Node, (With<TargetList>, Without<Row>)>,
    mut rows: Query<(&Row, &mut LabAction, &mut Node), Without<TargetList>>,
    mut cells: Query<(&Readout, &mut Text, &mut TextColor)>,
) {
    if !lab.active() || !active(&lab) || lab.ui.tab != DECISIONS {
        return;
    }
    let state = &lab.battle_ai;
    let actor = lab
        .replay
        .position
        .is_none()
        .then(|| state.focused_actor())
        .flatten();
    let candidates = actor.map_or(&[][..], |a| &a.candidates[..]);
    let selected = actor.and_then(|a| state.inspected_target(a));
    let inspected = actor.zip(selected).and_then(|(actor, id)| {
        candidates
            .iter()
            .find(|c| c.target == id)
            .map(|c| (actor, c))
    });
    let chosen = actor.and_then(|a| a.ranked_target);
    for mut node in &mut lists {
        let display = if candidates.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (Row(index), mut action, mut node) in &mut rows {
        let candidate = candidates.get(*index);
        let display = if candidate.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        action.set_if_neq(LabAction::AiCandidate(
            candidate.map_or(usize::MAX, |c| c.target),
        ));
    }
    for (cell, mut text, mut color) in &mut cells {
        let (value, ink) = match *cell {
            Readout::Title => {
                if let Some((actor, candidate)) = inspected {
                    (comparison(&scene.sim, actor, candidate), INSPECTED)
                } else {
                    let mut caption = String::from("Ниже итог — выше приоритет");
                    let shown = candidates.len().min(ROWS);
                    if let Some(actor) = actor.filter(|a| a.scored > shown) {
                        let _ = write!(caption, " · {shown} из {}", actor.scored);
                    }
                    (caption, theme::MUTED)
                }
            }
            Readout::Name(i) | Readout::Cost(i) | Readout::Model(i) => {
                let Some(c) = candidates.get(i) else { continue };
                let value = match cell {
                    Readout::Name(_) => {
                        let mark = if chosen == Some(c.target) { "› " } else { "" };
                        format!("{mark}{}", side_unit(&scene.sim, c.target))
                    }
                    Readout::Cost(_) => c.cost.to_string(),
                    _ => c
                        .model
                        .map_or_else(|| "—".into(), |m| format!("{:+}", m.cost_delta)),
                };
                let ink = if selected == Some(c.target) {
                    INSPECTED
                } else if chosen == Some(c.target) {
                    theme::FOCUS
                } else {
                    theme::TEXT
                };
                (value, ink)
            }
            Readout::Details => {
                let value = inspected
                    .and_then(|(_, c)| {
                        c.model.map(|model| {
                            format!(
                                "{} до ML {:+} = {}",
                                c.cost - model.cost_delta,
                                model.cost_delta,
                                c.cost
                            )
                        })
                    })
                    .unwrap_or_default();
                (value, INSPECTED)
            }
        };
        if text.0 != value {
            text.0 = value;
        }
        color.set_if_neq(TextColor(ink));
    }
}
