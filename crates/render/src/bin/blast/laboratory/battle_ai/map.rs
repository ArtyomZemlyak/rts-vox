use super::*;
use bevy::ui::FocusPolicy;

const INK: Color = Color::srgb(0.035, 0.065, 0.085);

#[derive(Component)]
pub struct Layer(TextFont);

#[derive(Component)]
pub struct Stroke;

#[derive(Component)]
pub struct Marker;

pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    let font = TextFont {
        font_size: 13.0.into(),
        ..font.clone()
    };
    commands
        .spawn((
            Layer(font.clone()),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                display: Display::None,
                ..default()
            },
            UiTargetCamera(camera),
            ZIndex(74),
            FocusPolicy::Pass,
            Pickable::IGNORE,
        ))
        .with_child((
            super::Label(40),
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(82),
                padding: UiRect::axes(px(9), px(5)),
                ..default()
            },
            Text::default(),
            font,
            TextColor(Color::WHITE),
            BackgroundColor(INK.with_alpha(0.94)),
            ZIndex(2),
            FocusPolicy::Pass,
            Pickable::IGNORE,
        ));
}

pub(super) fn unit_point(sim: &BlastRange, id: usize) -> Option<Vec3> {
    let unit = sim.units.get(id)?;
    let base = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
    let height = unit.body.vol.ny as f32 * unit.body.mm as f32 / voxel::unit::WORLD_MM as f32;
    Some(base + Vec3::Y * (height + 7.0))
}

fn sampled_point(frame: &LoggedFrame, sim: &BlastRange, id: usize, frozen: bool) -> Option<Vec3> {
    if frozen {
        frame.units.get(&id).copied()
    } else {
        sim.units.get(id).filter(|u| u.status.alive)?;
        unit_point(sim, id)
    }
}

pub(in super::super) fn pick_actor(
    state: &mut State,
    sim: &BlastRange,
    camera: &Camera,
    transform: &GlobalTransform,
    cursor: Vec2,
) {
    let Some(index) = state.frame_index() else {
        return;
    };
    let frame = &state.journal[index];
    let frozen = state.archived() || state.terminal.is_some();
    let actor = frame
        .decision
        .allied
        .actors
        .iter()
        .map(|a| (0, a))
        .chain(frame.decision.enemy.actors.iter().map(|a| (1, a)))
        .filter_map(|(side, actor)| {
            let point = sampled_point(frame, sim, actor.actor, frozen)? - Vec3::Y * 12.0;
            let pixel = camera.world_to_viewport(transform, point).ok()?;
            let distance = cursor.distance_squared(pixel);
            (distance <= 32.0_f32.powi(2)).then_some((side, actor.actor, distance))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2));
    if let Some((side, actor, _)) = actor {
        state.open_actor(side, actor);
    }
}

struct Segment {
    from: Vec2,
    to: Vec2,
    ink: Color,
    width: f32,
}

struct Tag {
    point: Vec2,
    name: String,
    ink: Color,
    width: f32,
}

#[derive(Default)]
pub struct Drawing {
    lines: Vec<Segment>,
    tags: Vec<Tag>,
    tag_bounds: Vec<(f32, f32, f32)>,
    strokes: Vec<Entity>,
    markers: Vec<Entity>,
}

#[derive(Clone, Copy)]
enum Mode {
    Overview { label_units: bool },
    Focus(Option<usize>),
}

impl Drawing {
    fn arrow(&mut self, from: Vec2, to: Vec2, ink: Color) {
        let dir = (to - from).normalize_or_zero();
        let distance = from.distance(to);
        if distance < 4.0 {
            return;
        }
        let gap = (distance * 0.15).min(9.0);
        let tail = from + dir * gap;
        let tip = to - dir * gap;
        let head = (distance * 0.35).min(15.0);
        let base = tip - dir * head;
        let wing = dir.perp() * (head * 0.55);
        let shape = [(tail, tip), (base + wing, tip), (base - wing, tip)];
        for (ink, width) in [(INK, 8.0), (ink, 4.0)] {
            self.lines.extend(shape.map(|(from, to)| Segment {
                from,
                to,
                ink,
                width,
            }));
        }
    }

    fn alternative(&mut self, from: Vec2, to: Vec2, inspected: bool) {
        let dir = (to - from).normalize_or_zero();
        let len = from.distance(to);
        let (ink, width) = if inspected {
            (INSPECTED, 3.5)
        } else {
            (Color::srgb(0.82, 0.9, 0.93), 1.8)
        };
        let step = (len / 24.0).max(16.0);
        let count = ((len - 24.0) / step).ceil().clamp(0.0, 24.0) as usize;
        for start in 0..count {
            let from = from + dir * (13.0 + start as f32 * step);
            let to = from + dir * 7.0;
            self.lines.push(Segment {
                from,
                to,
                ink: INK,
                width: width + 2.0,
            });
            self.lines.push(Segment {
                from,
                to,
                ink,
                width,
            });
        }
    }

    fn actor(
        &mut self,
        frame: &LoggedFrame,
        sim: &BlastRange,
        actor: &ActorTrace,
        ink: Color,
        frozen: bool,
        mode: Mode,
        project: impl Fn(Vec3) -> Option<Vec2>,
    ) {
        let order = actor.accepted_order();
        let attacked = match order {
            Some(AiOrder::Attack(id)) => Some(id),
            _ => None,
        };
        let alive = |id: usize| sim.units.get(id).is_some_and(|u| u.status.alive);
        let focused = matches!(mode, Mode::Focus(_));
        let inspected = match mode {
            Mode::Focus(target) => target,
            Mode::Overview { .. } => None,
        };
        let frozen = frozen
            || !alive(actor.actor)
            || attacked.is_some_and(|id| !alive(id))
            || inspected.is_some_and(|id| !alive(id));
        let point = |id| sampled_point(frame, sim, id, frozen).and_then(&project);
        let Some(from) = point(actor.actor) else {
            return;
        };
        let target = attacked.and_then(point);
        let waypoint = frame
            .waypoints
            .get(&actor.actor)
            .copied()
            .and_then(&project);
        if focused {
            for choice in &actor.candidates {
                if Some(choice.target) != attacked {
                    if let Some(to) = point(choice.target) {
                        let inspected = inspected == Some(choice.target);
                        self.alternative(from, to, inspected);
                    }
                }
            }
        }
        if let Some(to) = target {
            let lane = if focused {
                Vec2::ZERO
            } else {
                (to - from).normalize_or_zero().perp() * 5.0
            };
            self.arrow(from + lane, to + lane, ink);
        } else if let Some(to) = waypoint {
            self.arrow(from, to, panel::theme::AMBER);
        }
        if focused {
            self.tags.push(Tag {
                point: from,
                name: format!("Кто · {}", side_unit(sim, actor.actor)),
                ink,
                width: 142.0,
            });
            if let Some((id, point)) = attacked.zip(target) {
                self.tags.push(Tag {
                    point,
                    name: format!("Цель · {}", side_unit(sim, id)),
                    ink: if inspected == Some(id) {
                        INSPECTED
                    } else {
                        COLORS[usize::from(!sim.allied(id))]
                    },
                    width: 145.0,
                });
            } else if let Some(point) = waypoint {
                self.tags.push(Tag {
                    point,
                    name: "Точка манёвра".into(),
                    ink: panel::theme::AMBER,
                    width: 108.0,
                });
            }
            if let Some(id) = inspected.filter(|id| Some(*id) != attacked) {
                if let Some(point) = point(id) {
                    self.tags.push(Tag {
                        point,
                        name: format!("Вариант · {}", side_unit(sim, id)),
                        ink: INSPECTED,
                        width: 155.0,
                    });
                }
            }
        }
        if matches!(mode, Mode::Overview { label_units: true }) {
            self.tags.push(Tag {
                point: from,
                name: target_id(Some(actor.actor)),
                ink,
                width: 32.0,
            });
        }
    }
}

#[allow(clippy::type_complexity)]
pub fn draw(
    mut commands: Commands,
    scene: Res<Scene>,
    lab: Res<Laboratory>,
    scale: Res<UiScale>,
    cameras: Query<(&Camera, &Transform), With<GasCamera>>,
    mut layers: Query<(Entity, &Layer, &mut Node), (Without<Stroke>, Without<Marker>)>,
    mut strokes: Query<
        (&mut Node, &mut UiTransform, &mut BackgroundColor),
        (With<Stroke>, Without<Marker>),
    >,
    mut markers: Query<(&mut Node, &mut Text, &mut BorderColor), (With<Marker>, Without<Stroke>)>,
    mut drawing: Local<Drawing>,
) {
    let Ok((root, layer, mut node)) = layers.single_mut() else {
        return;
    };
    let state = &lab.battle_ai;
    let view = (lab.active()
        && active(&lab)
        && lab.ui.tab == DECISIONS
        && state.overlay
        && lab.replay.position.is_none()
        && !first_person::immersive(&lab))
    .then(|| state.frame_index().zip(cameras.single().ok()))
    .flatten();
    let Some((index, (camera, transform))) = view else {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    };
    if node.display != Display::Flex {
        node.display = Display::Flex;
    }
    let transform = GlobalTransform::from(*transform);
    let viewport = camera.logical_viewport_size().unwrap_or_default() / scale.0;
    let compact = viewport.x < 1400.0 || viewport.y < 780.0;
    let arena_right = viewport.x - if compact { 276.0 } else { 346.0 };
    let sim = &scene.sim;
    let project = |point| {
        camera
            .world_to_viewport(&transform, point)
            .ok()
            .map(|p| p / scale.0)
    };
    let frame = &state.journal[index];
    let frozen = state.archived() || state.terminal.is_some();
    drawing.lines.clear();
    drawing.tags.clear();
    if state.overview {
        let mode = Mode::Overview {
            label_units: frame.decision.allied.actors.len() + frame.decision.enemy.actors.len()
                <= 8,
        };
        for (side, data) in [&frame.decision.allied, &frame.decision.enemy]
            .into_iter()
            .enumerate()
        {
            for actor in &data.actors {
                drawing.actor(frame, sim, actor, COLORS[side], frozen, mode, project);
            }
        }
    } else if let Some(actor) = state.focus(&frame.decision) {
        let mode = Mode::Focus(state.inspected_target(actor));
        drawing.actor(frame, sim, actor, COLORS[state.side], frozen, mode, project);
    }

    let Drawing {
        lines,
        tags,
        tag_bounds: placed_tags,
        strokes: ids,
        markers: tag_ids,
    } = &mut *drawing;
    for (index, line) in lines.iter().enumerate() {
        let delta = line.to - line.from;
        let mid = (line.from + line.to) * 0.5 - Vec2::splat(0.5);
        let transform = UiTransform {
            translation: Val2::new(px(mid.x), px(mid.y)),
            scale: Vec2::new(delta.length().max(0.5), line.width),
            rotation: Rot2::radians(delta.y.atan2(delta.x)),
        };
        if let Some(&id) = ids.get(index) {
            if let Ok((mut node, mut old, mut color)) = strokes.get_mut(id) {
                if node.display != Display::Flex {
                    node.display = Display::Flex;
                }
                old.set_if_neq(transform);
                color.set_if_neq(BackgroundColor(line.ink));
            }
        } else {
            ids.push(
                commands
                    .spawn((
                        Stroke,
                        ChildOf(root),
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(0),
                            top: px(0),
                            width: px(1),
                            height: px(1),
                            ..default()
                        },
                        LayoutConfig {
                            use_rounding: false,
                        },
                        transform,
                        BackgroundColor(line.ink),
                        Pickable::IGNORE,
                        FocusPolicy::Pass,
                    ))
                    .id(),
            );
        }
    }
    for &id in &ids[lines.len()..] {
        if let Ok((mut node, _, _)) = strokes.get_mut(id) {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
    }
    placed_tags.clear();
    for (index, tag) in tags.iter().enumerate() {
        let left = (tag.point.x - tag.width * 0.5).clamp(6.0, (arena_right - tag.width).max(6.0));
        let right = left + tag.width;
        let top = [-29.0, 9.0, -56.0]
            .into_iter()
            .map(|offset| tag.point.y + offset)
            .find(|top| {
                placed_tags
                    .iter()
                    .all(|&(other_left, other_right, other_top)| {
                        other_left >= right
                            || left >= other_right
                            || (other_top - top).abs() >= 24.0
                    })
            })
            .unwrap_or(tag.point.y - 29.0);
        placed_tags.push((left, right, top));
        let rect = Node {
            position_type: PositionType::Absolute,
            left: px(left),
            top: px(top),
            width: px(tag.width),
            min_height: px(22),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        };
        if let Some(&id) = tag_ids.get(index) {
            if let Ok((mut node, mut text, mut border)) = markers.get_mut(id) {
                node.set_if_neq(rect);
                if text.0 != tag.name {
                    text.0.clone_from(&tag.name);
                }
                border.set_if_neq(BorderColor::all(tag.ink));
            }
        } else {
            tag_ids.push(
                commands
                    .spawn((
                        Marker,
                        ChildOf(root),
                        rect,
                        Text::new(&tag.name),
                        layer.0.clone(),
                        TextColor(Color::WHITE),
                        BackgroundColor(INK.with_alpha(0.96)),
                        BorderColor::all(tag.ink),
                        ZIndex(1),
                        Pickable::IGNORE,
                        FocusPolicy::Pass,
                    ))
                    .id(),
            );
        }
    }
    for &id in &tag_ids[tags.len()..] {
        if let Ok((mut node, _, _)) = markers.get_mut(id) {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
    }
}
