//! Presentation and normal battle orders for the Amber expedition.
use super::*;
use panel::theme;
use sim_core::blast::{
    battle::{Order, Phase},
    expedition::Loss,
};
use workbench::EditorCamera;

pub const TITLE: &str = "Миссия «Янтарь»";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    Escort,
    Carrier,
    Focus,
    Task,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Ready,
    Assault(usize, usize),
    Approach,
    Deploy,
    Defend,
    Contested { intruder: usize, ordered: bool },
    Return,
    Victory,
    Defeat(Loss),
}

impl Stage {
    fn task(self) -> &'static str {
        match self {
            Self::Ready => "Начать",
            Self::Assault(..) => "Штурм",
            Self::Contested { .. } => "Отбить",
            Self::Approach => "Бурить",
            Self::Deploy | Self::Defend => "Стоп",
            Self::Return => "На базу",
            Self::Victory | Self::Defeat(_) => "Повторить",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Ready | Self::Assault(..) => "1/3   ПРОРЫВ",
            Self::Approach | Self::Deploy => "2/3   К СКВАЖИНЕ",
            Self::Defend => "2/3   БУРЕНИЕ",
            Self::Contested { .. } => "2/3   ВРАГ У СКВАЖИНЫ",
            Self::Return => "3/3   ДОСТАВКА",
            Self::Victory => "ПОБЕДА",
            Self::Defeat(_) => "ПОРАЖЕНИЕ",
        }
    }
    fn hint(self, resumed: bool) -> String {
        match self {
            Self::Ready => "Пробейтесь к жиле, бурите пять минут и верните керн.".into(),
            Self::Assault(_, n) => format!("Осталось турелей — {n}. «Штурм» отправит эскорт к метке.\nЗатем защитите краулер на пять минут и верните керн."),
            Self::Approach if resumed => "Бурение прервано. «Бурить» вернёт краулер к скважине.\nНакопленное время сохраняется.".into(),
            Self::Approach => "Путь открыт. «Бурить» отправит краулер к скважине.\nПодведите эскорт и прикройте его от контратак.".into(),
            Self::Deploy => "Краулер идёт к жиле и развернёт бур сам.\nВыберите «Эскорт» и укажите позицию обороны ПКМ.".into(),
            Self::Defend => "Держите врага за янтарным кольцом.\nОтвод краулера приостановит бурение.".into(),
            Self::Contested { ordered: true, .. } => "«Отбить» отправит эскорт к врагу в кольце.\nПриказ на бурение сохранён. Очистите кольцо.".into(),
            Self::Contested { ordered: false, .. } => "«Отбить» отправит эскорт к врагу в кольце.\nПосле зачистки нажмите «Бурить».".into(),
            Self::Return => "Керн «Янтарь» на борту. Доведите краулер до базы.\n«На базу» отправит его в кольцо приёмки.".into(),
            Self::Victory => "Краулер вернулся. Уникальный керн «Янтарь» доставлен.".into(),
            Self::Defeat(reason) => match reason {
                Loss::Base => "Южная база уничтожена. Принимать керн некому.",
                Loss::Crawler => "Краулер уничтожен. Второго носителя нет.",
                Loss::Drive => "Краулер потерял ход и не может доставить керн.",
                Loss::Tool => "Бур разрушен до завершения отбора керна.",
                Loss::Escort => "Эскорт потерян. Очистить путь к скважине некому.",
                Loss::Sample => "Керн потерян. База принимает только пробу из этой жилы.",
            }.into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Report {
    stage: Stage,
    pub goal: [i32; 2],
    height: i32,
    seconds: u32,
    started: bool,
    waves: usize,
    total_waves: usize,
    next: Option<u32>,
    metres: u32,
}

fn remaining(ticks: u32) -> u32 {
    ticks.div_ceil(modding::clock::HZ)
}
fn clock(seconds: u32) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

pub fn finished(sim: &BlastRange) -> bool {
    matches!(
        sim.battle.phase,
        Phase::Victory | Phase::Defeat | Phase::Draw
    )
}

impl Report {
    pub fn read(sim: &BlastRange) -> Option<Self> {
        let (m, p) = sim.expedition()?;
        let now = sim.expedition_situation()?;
        let stage = match sim.battle.phase {
            Phase::Setup => Stage::Ready,
            Phase::Victory => Stage::Victory,
            Phase::Defeat | Phase::Draw => Stage::Defeat(p.loss.unwrap_or(Loss::Sample)),
            Phase::Fighting if p.ticks == m.ticks() => Stage::Return,
            Phase::Fighting => {
                if let Some(id) = now.next_guard {
                    Stage::Assault(id, now.guards)
                } else if let Some(id) = now.intruder {
                    Stage::Contested {
                        intruder: id,
                        ordered: now.ordered,
                    }
                } else if !now.ordered {
                    Stage::Approach
                } else if !now.cutting {
                    Stage::Deploy
                } else {
                    Stage::Defend
                }
            }
        };
        let at = |id: usize| {
            let [x, _, z] = sim.units[id].at;
            [x, z]
        };
        let goal = match stage {
            Stage::Assault(id, _) | Stage::Contested { intruder: id, .. } => at(id),
            Stage::Return | Stage::Victory => at(m.base),
            _ => m.site,
        };
        let [x, z] = at(m.carrier);
        let metres = ((x - goal[0]) as f32).hypot((z - goal[1]) as f32) / 10.;
        let waves = m
            .waves
            .iter()
            .take_while(|w| w.seconds * modding::clock::HZ <= p.ticks)
            .count();
        let next = m
            .waves
            .get(waves)
            .map(|w| remaining(w.seconds * modding::clock::HZ - p.ticks));
        // Do not drop the guide into the excavated shaft.
        let height = sim_core::blast::motion::floor(&sim.world, goal[0], goal[1])
            .max(sim.layout.as_ref()?.ground_level);
        Some(Self {
            stage,
            goal,
            height,
            seconds: remaining(m.ticks() - p.ticks),
            started: p.ticks > 0,
            waves,
            total_waves: m.waves.len(),
            next,
            metres: metres.round() as u32,
        })
    }

    fn telemetry(self, paused: bool) -> String {
        match self.stage {
            Stage::Victory | Stage::Defeat(_) => "R — повторить     F10 — главное меню".into(),
            Stage::Return if paused => {
                format!("ПАУЗА · До базы {} м · Пробел — продолжить", self.metres)
            }
            Stage::Return => format!("До базы {} м    ·    Груз на борту", self.metres),
            Stage::Defend | Stage::Contested { .. } => {
                if paused {
                    let next = self
                        .next
                        .map(|s| format!(" · через {}", clock(s)))
                        .unwrap_or_default();
                    return format!(
                        "ПАУЗА · Волна {}/{}{next} · Пробел — продолжить",
                        self.waves, self.total_waves
                    );
                }
                let next = self
                    .next
                    .map(|s| format!("    ·    Следующая через {}", clock(s)))
                    .unwrap_or_default();
                format!("Волна {} / {}{next}", self.waves, self.total_waves)
            }
            _ if paused => format!("ПАУЗА · До цели {} м · Пробел — продолжить", self.metres),
            _ => format!("До цели {} м    ·    Пробел — пауза", self.metres),
        }
    }
}

fn focus(scene: &mut Scene, edit: &mut Workshop, point: [i32; 2]) {
    scene.view = 1;
    edit.pan_to_world(
        scene.generation,
        &mut scene.view,
        Vec2::new(point[0] as f32, point[1] as f32),
        scene.sim.gun.at,
        scene.sim.size(),
    );
}

pub fn dispatch(
    command: Dispatch,
    scene: &mut Scene,
    edit: &mut Workshop,
    panel: &mut panel::Panel,
) {
    let Some(report) = Report::read(&scene.sim) else {
        return;
    };
    let Some((m, _)) = scene.sim.expedition() else {
        return;
    };
    let (carrier, dock, face) = (
        m.carrier,
        m.dock,
        m.face(scene.sim.layout.as_ref().unwrap()),
    );
    let escorts: Vec<_> = (0..m.first_guard)
        .filter(|&i| i != carrier && i != m.base && scene.sim.units[i].status.alive)
        .collect();
    panel.clear_ground_modes();
    panel.crawler_mode = panel::CrawlerMode::Move;
    match command {
        Dispatch::Focus => focus(scene, edit, report.goal),
        Dispatch::Escort | Dispatch::Carrier => {
            let ids = if command == Dispatch::Carrier {
                vec![carrier]
            } else {
                escorts
            };
            edit.select_battle_group(&scene.sim, &ids, false);
            if let Some(id) = edit.controlled {
                let [x, _, z] = scene.sim.units[id].at;
                focus(scene, edit, [x, z]);
            } else {
                scene.notice = "В этой группе нет уцелевшей техники.".into();
            }
        }
        Dispatch::Task => {
            let sent = match report.stage {
                Stage::Ready => scene.sim.start_battle().is_ok(),
                Stage::Assault(id, _) | Stage::Contested { intruder: id, .. } => {
                    edit.select_battle_group(&scene.sim, &escorts, false);
                    if escorts.is_empty() {
                        scene.notice = "Эскорта нет. Отведите краулер из зоны обстрела.".into();
                        return;
                    }
                    workbench::issue_battle_group_order(
                        &mut scene.sim,
                        &escorts,
                        Order::Attack(id),
                        None,
                    ) > 0
                }
                Stage::Victory | Stage::Defeat(_) => return,
                stage => {
                    edit.select_battle_unit(&scene.sim, carrier, false);
                    let (order, destination) = match stage {
                        Stage::Approach => (Order::Dig(face), None),
                        Stage::Return => (Order::Move, Some(dock)),
                        _ => (Order::Hold, None),
                    };
                    scene.sim.battle_order(carrier, order, destination)
                }
            };
            if !sent {
                scene.notice =
                    "Приказ не принят. Проверьте ходовую и подведите технику ближе.".into();
            }
        }
    }
}

#[derive(Component)]
pub struct Card;
#[derive(Component)]
pub struct Marker;
#[derive(Component)]
pub enum Label {
    Heading,
    Timer,
    Hint,
    Telemetry,
    Task,
    Beacon,
}

fn line(p: &mut ChildSpawnerCommands, font: &TextFont, role: Label, size: f32, ink: Color) {
    p.spawn((
        role,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(ink),
        Pickable::IGNORE,
    ));
}

pub fn build(commands: &mut Commands, camera: Entity, base: &TextFont) {
    let font = &theme::data_font(base);
    commands
        .spawn((
            Card,
            panel::HitIsland,
            bevy::ui::RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            ZIndex(10),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(108),
                width: px(428),
                padding: UiRect::axes(px(14), px(10)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                ..default()
            },
            BackgroundColor(theme::PANEL_SHEET),
            BorderColor::all(theme::AMBER),
        ))
        .with_children(|p| {
            theme::corners_card(p);
            p.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|p| {
                line(p, font, Label::Heading, 17., theme::AMBER);
                line(p, font, Label::Timer, 20., theme::LAVENDER);
            });
            line(p, font, Label::Hint, 15., theme::TEXT);
            line(p, font, Label::Telemetry, 14., theme::INSTRUMENT);
            p.spawn(Node {
                column_gap: px(6),
                ..default()
            })
            .with_children(|p| {
                for (command, caption) in [
                    (Dispatch::Escort, "Эскорт"),
                    (Dispatch::Carrier, "Краулер"),
                    (Dispatch::Focus, "К цели"),
                    (Dispatch::Task, ""),
                ] {
                    let primary = command == Dispatch::Task;
                    p.spawn((
                        Button,
                        panel::Action::ExpeditionOrder(command),
                        theme::Style::Pixel,
                        Node {
                            height: px(32),
                            flex_grow: 1.,
                            min_width: px(if primary { 108 } else { 80 }),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(theme::BUTTON),
                    ))
                    .with_children(|p| {
                        if primary {
                            line(p, font, Label::Task, 16., theme::AMBER);
                        } else {
                            p.spawn((
                                Text::new(caption),
                                TextFont {
                                    font_size: FontSize::Px(15.),
                                    ..font.clone()
                                },
                                TextColor(theme::CYAN),
                                Pickable::IGNORE,
                            ));
                        }
                    });
                }
            });
        });
    // A constant-screen-size marker remains legible at tactical zoom and at
    // the edge of the current viewport. The ground ring shows the true radius.
    commands
        .spawn((
            Marker,
            UiTargetCamera(camera),
            Pickable::IGNORE,
            GlobalZIndex(-1),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                width: px(118),
                height: px(24),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border: UiRect::bottom(px(2)),
                ..default()
            },
            BorderColor::all(theme::AMBER),
            BackgroundColor(theme::PANEL_SHEET),
        ))
        .with_children(|p| line(p, font, Label::Beacon, 14., theme::AMBER));
}

/// Clamp to the playable part of the screen. A clipped target has an
/// explicit direction so it cannot be mistaken for a nearby ground point.
fn beacon(pos: Vec2, viewport: Vec2) -> (Vec2, &'static str) {
    let raw = pos - Vec2::new(59., 24.);
    let min = Vec2::new(16., 98.);
    let max = (viewport - Vec2::new(134., 200.)).max(min);
    let mut at = raw.clamp(min, max);
    if at.x < 450. && at.y < 274. {
        at.y = 274.0_f32.min(max.y);
    }
    let delta = raw - at;
    let arrow = if delta.length_squared() < 1. {
        ""
    } else if delta.x.abs() > delta.y.abs() {
        if delta.x > 0. {
            "→ "
        } else {
            "← "
        }
    } else if delta.y > 0. {
        "↓ "
    } else {
        "↑ "
    };
    (at, arrow)
}

pub fn refresh(
    snapshot: Res<ui_snapshot::UiSnapshot>,
    lab: Option<Res<laboratory::Laboratory>>,
    pilot: Option<Res<pilot::Pilot>>,
    menu: Option<Res<frontend::Menu>>,
    scale: Res<UiScale>,
    camera: Query<(&Camera, &Transform), With<EditorCamera>>,
    mut card: Query<&mut Node, (With<Card>, Without<Marker>)>,
    mut marker: Query<&mut Node, (With<Marker>, Without<Card>)>,
    mut labels: Query<(&Label, &mut Text, &mut TextColor)>,
) {
    let report = snapshot.expedition.filter(|_| {
        !pilot.as_ref().is_some_and(|p| p.active())
            && !menu.as_ref().is_some_and(|m| m.shown())
            && !lab.as_ref().is_some_and(|l| l.active())
    });
    for mut node in &mut card {
        let display = if report.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    let anchor = report.and_then(|r| {
        if matches!(r.stage, Stage::Defeat(_) | Stage::Victory) {
            return None;
        }
        let (cam, tr) = camera.single().ok()?;
        let viewport = cam.logical_viewport_size()? / scale.0;
        let point = Vec3::new(r.goal[0] as f32, r.height as f32 + 55., r.goal[1] as f32);
        let pos = cam
            .world_to_viewport(&GlobalTransform::from(*tr), point)
            .ok()?
            / scale.0;
        Some(beacon(pos, viewport))
    });
    for mut node in &mut marker {
        if let Some((p, _)) = anchor {
            if node.display != Display::Flex {
                node.display = Display::Flex;
            }
            if node.left != px(p.x) {
                node.left = px(p.x);
            }
            if node.top != px(p.y) {
                node.top = px(p.y);
            }
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
    let Some(r) = report else { return };
    for (role, mut text, mut colour) in &mut labels {
        let next = match role {
            Label::Heading => {
                let ink = if matches!(r.stage, Stage::Contested { .. } | Stage::Defeat(_)) {
                    theme::DANGER_TEXT
                } else {
                    theme::AMBER
                };
                if colour.0 != ink {
                    colour.0 = ink;
                }
                format!("ЯНТАРЬ    /    {}", r.stage.title())
            }
            Label::Timer => clock(r.seconds),
            Label::Hint => r.stage.hint(r.started),
            Label::Telemetry => r.telemetry(snapshot.paused),
            Label::Task => r.stage.task().into(),
            Label::Beacon => format!(
                "{}{}",
                anchor.map_or("", |(_, arrow)| arrow),
                match r.stage {
                    Stage::Assault(..) => "ТУРЕЛЬ",
                    Stage::Contested { .. } => "ВРАГ",
                    Stage::Return => "БАЗА",
                    _ => "СКВАЖИНА",
                }
            ),
        };
        if text.0 != next {
            text.0 = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expedition_beacon_is_visible_inside_the_play_area_at_either_ui_scale() {
        for scale in [1., 2.] {
            let size = (Vec2::new(1920., 1080.) * scale) / scale;
            assert_eq!(beacon(size * 0.5, size).1, "");
            assert_eq!(beacon(Vec2::new(4000., 600.), size).1, "→ ");
            assert_eq!(beacon(Vec2::new(600., -20.), size).1, "↑ ");
            assert!(beacon(Vec2::ZERO, size).0.y >= 274.);
        }
    }

    #[test]
    fn expedition_hud_rounds_up_and_replaces_the_active_order_at_each_gate() {
        assert_eq!(clock(remaining(300 * modding::clock::HZ)), "05:00");
        assert_eq!(clock(remaining(1)), "00:01");
        assert_eq!(clock(remaining(0)), "00:00");
        for (stage, task) in [
            (Stage::Assault(9, 3), "Штурм"),
            (Stage::Approach, "Бурить"),
            (Stage::Defend, "Стоп"),
            (
                Stage::Contested {
                    intruder: 12,
                    ordered: false,
                },
                "Отбить",
            ),
            (Stage::Return, "На базу"),
            (Stage::Victory, "Повторить"),
            (Stage::Defeat(Loss::Drive), "Повторить"),
        ] {
            assert_eq!(stage.task(), task);
            assert!(!stage.hint(true).is_empty());
        }
        let threat = |ordered| Stage::Contested {
            intruder: 12,
            ordered,
        };
        assert!(threat(false).hint(true).contains("«Бурить»"));
        assert!(threat(true).hint(true).contains("сохранён"));
        assert_eq!(threat(true).task(), "Отбить");
    }

    #[test]
    fn expedition_hud_uses_the_published_frame_and_hides_after_a_mode_switch() {
        let mut app = App::new();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        let report = Report {
            stage: Stage::Defend,
            goal: [4440, 4440],
            height: 272,
            seconds: 60,
            started: true,
            waves: 3,
            total_waves: 4,
            next: Some(35),
            metres: 8,
        };
        app.init_resource::<UiScale>()
            .insert_resource(ui_snapshot::UiSnapshot {
                expedition: Some(report),
                paused: true,
                ..default()
            })
            .add_systems(Update, refresh);
        app.update();
        let world = app.world_mut();
        let card = world
            .query_filtered::<Entity, With<Card>>()
            .single(world)
            .unwrap();
        assert_eq!(world.get::<Node>(card).unwrap().display, Display::Flex);
        let mut rows = world.query::<(&Label, &Text)>();
        assert!(rows
            .iter(world)
            .any(|(role, label)| matches!(role, Label::Telemetry)
                && label.0.contains("ПАУЗА")
                && label.0.contains("продолжить")));
        assert!(rows
            .iter(world)
            .any(|(role, label)| matches!(role, Label::Timer) && label.0 == "01:00"));
        world.resource_mut::<ui_snapshot::UiSnapshot>().expedition = None;
        app.update();
        assert_eq!(
            app.world().get::<Node>(card).unwrap().display,
            Display::None
        );
    }
}
