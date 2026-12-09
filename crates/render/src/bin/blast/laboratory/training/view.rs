use super::campaign::{ForecastArena, ForecastCheck, Scoring};
use super::comparison::{self, Metric as CompareMetric, Observation};
use super::data::{Activity, CourseSeries, Entry, Generation, Group, Match, Run, Stage, StagePreview};
use super::spatial::{self, Control as Motion};
use super::{Action, NumberField, RunFilter, StopTarget, Tab, Training, CONTACT_CHECK_PROFILE, OPENING_CHECK_PROFILE, REFLECTION_CHECK_PROFILE};
use crate::panel;
use crate::panel::theme;
use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub(super) const BACKGROUND: Color = Color::srgb(0.028, 0.050, 0.066);
const SURFACE: Color = Color::srgb(0.049, 0.077, 0.094);
const CONTROL: Color = Color::srgb(0.074, 0.109, 0.130);
const SELECTED: Color = Color::srgb(0.102, 0.211, 0.245);
const GRID: Color = Color::srgb(0.115, 0.155, 0.180);
const GREEN: Color = Color::srgb(0.55, 0.83, 0.66);
pub(super) const HISTORY_PAGE: usize = 4;
pub(super) const CAMPAIGN_PAGE: usize = 8;
pub(super) const DRAWER_TOP: f32 = 16.;

pub(super) fn match_rows(short: bool, generation: &Generation) -> usize {
    if !short {
        return 9;
    }
    let has_filter = generation.matches.first().is_some_and(|first| {
        generation
            .matches
            .iter()
            .any(|record| record.opponent != first.opponent)
    });
    if has_filter { 3 } else { 4 }
}

pub(super) fn root() -> Node {
    Node {
        position_type: PositionType::Absolute,
        width: percent(100),
        height: percent(100),
        display: Display::None,
        ..default()
    }
}

fn text(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    value: impl Into<String>,
    size: f32,
    color: Color,
) {
    p.spawn((
        Text::new(value),
        TextFont {
            font_size: size.into(),
            ..t.font.clone()
        },
        TextColor(color),
        Pickable::IGNORE,
    ));
}

fn column(gap: f32) -> Node {
    Node {
        flex_direction: FlexDirection::Column,
        row_gap: px(gap),
        min_width: px(0),
        ..default()
    }
}

fn row() -> Node {
    Node {
        align_items: AlignItems::Center,
        column_gap: px(6),
        row_gap: px(4),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    }
}

fn box_node(gap: f32, padding: f32) -> Node {
    Node {
        padding: UiRect::all(px(padding)),
        border: UiRect::bottom(px(1)),
        ..column(gap)
    }
}

fn button(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    label: impl Into<String>,
    action: Action,
    selected: bool,
    enabled: bool,
) {
    let label = label.into();
    let disclosure = matches!(action, Action::Settings(_) | Action::LaunchParameters(_)
        | Action::History(_) | Action::Details(_));
    let choice = matches!(action, Action::Trainer(_) | Action::Reinforcement(_) | Action::Full(_) | Action::UseLoopLab(_)
        | Action::RunFilter(_) | Action::Tab(_) | Action::Course(_) | Action::CourseRecordings(_));
    let playback = matches!(action, Action::BattleLive | Action::BattleWatch(_)
        | Action::BattleSample(_) | Action::CampaignReplay(_) | Action::PlayPlotRecording(..));
    let live = matches!(action, Action::BattleLive);
    let chart_play = matches!(action, Action::PlayPlotRecording(..)) && enabled;
    let destructive = matches!(action, Action::Stop | Action::ConfirmStop(true));
    let ink = if !enabled {
        theme::MUTED
    } else if destructive {
        theme::DANGER_TEXT
    } else if selected || chart_play {
        theme::CYAN
    } else {
        theme::TEXT
    };
    let color = if destructive {
        theme::DANGER.with_alpha(0.13)
    } else if selected || chart_play {
        SELECTED
    } else if choice || matches!(action, Action::Close) {
        Color::NONE
    } else {
        CONTROL
    };
    let border = if destructive { theme::DANGER } else if selected || chart_play { theme::CYAN } else { theme::FRAME };
    let (style, border, ink) = if live {
        live_button_style(enabled)
    } else {
        (
            ButtonColors { normal: color, highlight: if enabled { SELECTED } else { color } },
            BorderColor::all(border),
            TextColor(ink),
        )
    };
    let fill = style.normal;
    let mut e = p.spawn((
        Button,
        action,
        style,
        Node {
            min_height: px(26),
            width: if live { px(166) } else { Val::Auto },
            column_gap: px(3),
            padding: UiRect::axes(px(8), px(3)),
            align_items: AlignItems::Center,
            border: if disclosure || destructive || live || matches!(action, Action::PlayPlotRecording(..)) {
                UiRect::all(px(1))
            } else {
                UiRect::bottom(px(1))
            },
            ..default()
        },
        BackgroundColor(fill),
        border,
    ));
    if !enabled {
        e.insert(bevy::ui::InteractionDisabled);
    }
    if live {
        e.insert(LiveButton);
    }
    e.with_children(|p| {
        if playback {
            super::super::ui::icon(p, "play");
        }
        if matches!(action, Action::Recordings) {
            super::super::ui::icon(p, "file-text");
        }
        if matches!(action, Action::Settings(_)) {
            super::super::ui::icon(p, "plus");
        }
        if live {
            p.spawn((
                LiveCaption,
                Text::new(label),
                TextLayout::no_wrap(),
                TextFont { font_size: 14.0.into(), ..t.font.clone() },
                ink,
                Pickable::IGNORE,
            ));
        } else {
            text(p, t, label, 14., ink.0);
        }
        if disclosure && !matches!(action, Action::Settings(_)) {
            super::super::ui::icon(p, "chevron-down");
        }
    });
}

#[derive(Component)]
pub(crate) struct ButtonColors {
    pub normal: Color,
    pub highlight: Color,
}

fn spacer(p: &mut ChildSpawnerCommands) {
    p.spawn(Node {
        flex_grow: 1.,
        ..default()
    });
}

fn heading(p: &mut ChildSpawnerCommands, t: &Training, label: impl Into<String>) {
    text(p, t, label, 14., theme::LAVENDER);
}

pub(super) fn manifest_stamp(
    path: &std::path::Path,
    manifest: &super::data::Manifest,
) -> String {
    let stamp = &manifest.started_at;
    let formatted = stamp
        .get(..16)
        .map(|stamp| format!("{} UTC", stamp.replace('T', " ")))
        .unwrap_or_else(|| stamp.clone());
    if path.file_name().is_some_and(|name| name == "ml-run") {
        format!("{formatted} · Loop Lab")
    } else {
        formatted
    }
}

pub(super) fn run_stamp(entry: &Entry) -> String {
    manifest_stamp(&entry.path, &entry.manifest)
}

fn trainer_name<'a>(t: &'a Training, id: &'a str) -> &'a str {
    t.trainers
        .iter()
        .find(|trainer| trainer.id == id)
        .map_or(id, |trainer| trainer.name.as_str())
}

fn title(p: &mut ChildSpawnerCommands, t: &Training) {
    p.spawn(row()).with_children(|p| {
        text(p, t, "Обучение", 20., theme::TEXT);
        spacer(p);
        button(p, t, "Закрыть", Action::Close, false, true);
    });
    p.spawn(row()).with_children(|p| {
        let runs = t.runs_visible();
        let metrics = t.details_visible();
        button(p, t, "Прогоны", Action::History(!runs), runs, true);
        let details = if t.tactic_probe_run() {
            "Записи 3D"
        } else if t.reflection_check() {
            "Результаты"
        } else {
            "Метрики"
        };
        button(p, t, details, Action::Details(!metrics), metrics, true);
        spacer(p);
        button(p, t, "Новый запуск", Action::Settings(!t.settings), t.settings, t.configuring());
    });
}

#[derive(Component)]
pub(crate) struct NumberText(pub NumberField);

#[derive(Component)]
pub(crate) struct NumberBorder(pub NumberField);

#[derive(Component)]
pub(crate) struct NumberError(pub NumberField);

#[derive(Component)]
pub(crate) struct SettingsScroll(pub usize);

#[derive(Component)]
pub(crate) struct RunsScroll(pub RunFilter);

#[derive(Component)]
pub(crate) struct DetailsScroll;

#[derive(Component)]
pub(crate) struct DrawerHeight(pub f32);

#[derive(Component)]
pub(crate) enum RunLabel {
    Status,
    Progress,
    Metric,
    Live,
    WalkingLive,
    BattleLive,
}

#[derive(Component)]
pub(crate) struct LiveButton;

#[derive(Component)]
pub(crate) struct LiveCaption;

pub(super) fn live_button_style(enabled: bool) -> (ButtonColors, BorderColor, TextColor) {
    let fill = if enabled { SELECTED } else { CONTROL };
    (
        ButtonColors { normal: fill, highlight: if enabled { SELECTED.with_alpha(0.88) } else { fill } },
        BorderColor::all(if enabled { theme::CYAN } else { theme::FRAME }),
        TextColor(if enabled { theme::TEXT } else { theme::MUTED }),
    )
}

#[derive(Component)]
pub(crate) enum ProgressBar {
    Track,
    Fill,
}

fn number_input(p: &mut ChildSpawnerCommands, t: &Training, field: NumberField) {
    p.spawn((
        Button,
        Action::EditNumber(field),
        NumberBorder(field),
        Node {
            width: px(88),
            height: px(24),
            flex_shrink: 0.,
            padding: UiRect::horizontal(px(7)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
            border: UiRect::bottom(px(1)),
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(theme::PANEL_SHEET),
        BorderColor::all(theme::FRAME),
    ))
    .with_child((
        Text::new(t.number_label(field)),
        TextLayout::no_wrap(),
        TextFont {
            font_size: 14.0.into(),
            ..t.font.clone()
        },
        TextColor(theme::TEXT),
        NumberText(field),
        Pickable::IGNORE,
    ));
}

fn number_error(p: &mut ChildSpawnerCommands, t: &Training, field: NumberField) {
    p.spawn((
        Node {
            display: Display::None,
            ..default()
        },
        NumberError(field),
        Text::default(),
        TextColor(theme::DANGER),
        Pickable::IGNORE,
        TextFont {
            font_size: 12.0.into(),
            ..t.font.clone()
        },
    ));
}

fn button_primary(p: &mut ChildSpawnerCommands, t: &Training, enabled: bool) {
    let (action, label) = if t.reinforcement() {
        (Action::Start, "Начать и смотреть")
    } else if t.use_looplab {
        (Action::LoopLab, "Запустить в LoopLab")
    } else {
        (Action::Start, "Начать обучение")
    };
    let fill = if enabled {
        theme::CYAN
    } else {
        CONTROL
    };
    let mut button = p.spawn((
        Button,
        action,
        ButtonColors {
            normal: fill,
            highlight: if enabled { theme::CYAN.with_alpha(0.82) } else { fill },
        },
        Node {
            align_self: AlignSelf::FlexStart,
            max_width: px(240),
            min_height: px(30),
            align_items: AlignItems::Center,
            padding: UiRect::axes(px(10), px(4)),
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(fill),
        BorderColor::all(if enabled { theme::CYAN } else { theme::FRAME }),
    ));
    if !enabled {
        button.insert(bevy::ui::InteractionDisabled);
    }
    button.with_children(|p| {
        text(
            p,
            t,
            label,
            14.,
            if enabled { BACKGROUND } else { theme::MUTED },
        )
    });
}

fn launch_card(p: &mut ChildSpawnerCommands, t: &Training) {
    text(p, t, "Чему учить", 14., theme::MUTED);
    p.spawn(row()).with_children(|p| {
        for (i, trainer) in t.trainers.iter().enumerate() {
            let name = if trainer.id == "battle" {
                "Бой"
            } else {
                &trainer.name
            };
            button(p, t, name, Action::Trainer(i), t.trainer == i, true);
        }
    });
    let reinforcement = t.reinforcement();
    let trainer = &t.trainers[t.trainer];
    let battle = trainer.id == "battle";
    if battle || trainer.id == "walking" {
        p.spawn(row()).with_children(|p| {
            let evolution = if battle { "Эволюционный отбор" } else { "Примеры и отбор" };
            button(p, t, evolution, Action::Reinforcement(false), !reinforcement, true);
            button(p, t, "С подкреплением", Action::Reinforcement(true), reinforcement, true);
        });
    }
    let description = if reinforcement && battle {
        "Танковые роты 10×10 играют друг против друга. Модель меняет тактику по ходу боя."
    } else if reinforcement {
        "Целые и повреждённые шагоходы учатся добираться до цели на разных трассах."
    } else {
        &trainer.description
    };
    text(p, t, description, 12., theme::MUTED);
    text(p, t, "Объём", 14., theme::MUTED);
    p.spawn(row()).with_children(|p| {
        let (quick, full) = match (reinforcement, battle) {
            (true, true) => ("2 раунда", "4 раунда"),
            (true, false) => ("24 попытки", "96 попыток"),
            _ => ("Быстрый", "Полный"),
        };
        button(p, t, quick, Action::Full(false), !t.full, true);
        button(p, t, full, Action::Full(true), t.full, true);
    });
    if reinforcement {
        let schedule = if battle {
            "В 3D видны бои одного потока обучения. Некоторые бои сохраняются в архив."
        } else {
            "В 3D видна текущая попытка. Некоторые попытки сохраняются в архив."
        };
        text(p, t, schedule, 12., theme::MUTED);
        button_primary(p, t, t.repo.is_some());
        return;
    }
    text(p, t, "Где запустить", 14., theme::MUTED);
    p.spawn(row()).with_children(|p| {
        button(
            p,
            t,
            "Локально",
            Action::UseLoopLab(false),
            !t.use_looplab,
            true,
        );
        button(
            p,
            t,
            "LoopLab",
            Action::UseLoopLab(true),
            t.use_looplab,
            true,
        );
    });
    p.spawn(row()).with_children(|p| {
        button_primary(p, t, t.repo.is_some());
        spacer(p);
        let changed = t.budget.iter().any(Option::is_some) || !t.options.is_empty() || t.motor;
        button(
            p,
            t,
            if changed { "Параметры изменены" } else { "Параметры" },
            Action::LaunchParameters(!t.launch_parameters),
            t.launch_parameters,
            true,
        );
    });
}

fn current_run(p: &mut ChildSpawnerCommands, t: &Training) {
    if t.selected.path.as_os_str().is_empty() {
        let message = if t.looplab.is_some() {
            "Запускаю обучение в LoopLab…"
        } else if t.watched_attempt_stopped() {
            "Остановлен"
        } else if t.watch_campaign.is_some() {
            "Ждём запуск тренера в LoopLab"
        } else {
            "Выберите прогон или начните обучение"
        };
        if let Some(campaign) = t.selected_campaign().filter(|_| t.campaign_visible()) {
            text(p, t, campaign.status, 14., theme::MUTED);
            if t.watch_campaign.as_ref() == Some(&campaign.id)
                && !t.campaign_details.as_ref().is_some_and(|details| details.finished)
            {
                text(p, t, message, 14., theme::MUTED);
            }
            return;
        }
        text(p, t, message, 14., theme::MUTED);
        return;
    }
    let trainer = t.trainer_for(&t.selected);
    let probe = t.tactic_probe_run();
    let reflection = t.reflection_check();
    p.spawn(row()).with_children(|p| {
        if reflection {
            text(p, t, run_profile_label(REFLECTION_CHECK_PROFILE), 16., theme::TEXT);
        } else if probe {
            text(p, t, run_profile_label(super::TACTIC_PROBE_PROFILE), 16., theme::TEXT);
        } else if let Some(trainer) = trainer {
            text(p, t, trainer_name(t, trainer), 16., theme::TEXT);
        }
        run_label(p, t, RunLabel::Status, theme::MUTED);
        if let Some(node) = t.watch_node {
            text(p, t, format!("Узел LoopLab №{} · попытка {}", node.node, node.attempt.saturating_add(1)), 14., theme::MUTED);
        }
    });
    let show_live = !probe && !reflection;
    if !probe {
        p.spawn(row()).with_children(|p| {
            if show_live {
                button(p, t, "Эфир", Action::BattleLive, false,
                    t.live_entry().is_some() || t.contact_can_queue() || t.can_await_broadcast() || t.waiting_for_live());
            }
            button(p, t, "Записи 3D", Action::Recordings, false, true);
        });
    }
    let supports = !reflection && !probe && matches!(trainer, Some("walking" | "navigation"));
    let campaign = !probe && t.watching_selected_campaign();
    if supports || campaign || t.looplab_url.is_some() {
        p.spawn(row()).with_children(|p| {
            if supports {
                button(p, t, "Сравнить опоры", Action::SpatialOpen(None), false, true);
            }
            if campaign {
                button(p, t, "Кампания", Action::Tab(Tab::Campaign), false, true);
            } else if t.looplab_url.is_some() {
                button(p, t, "LoopLab ↗", Action::LoopLabOpen, false, true);
            }
        });
    }
    if show_live {
        run_label(p, t, RunLabel::Live, theme::MUTED);
    }
    run_label(p, t, RunLabel::Progress, theme::MUTED);
    p.spawn((
        ProgressBar::Track,
        Node { display: Display::None, width: percent(100), height: px(2), ..default() },
        BackgroundColor(GRID),
        Pickable::IGNORE,
    ))
    .with_child((
        ProgressBar::Fill,
        Node { width: px(0), height: percent(100), ..default() },
        BackgroundColor(theme::CYAN),
        Pickable::IGNORE,
    ));
    run_label(p, t, RunLabel::Metric, theme::TEXT);
    if show_live {
        run_label(p, t, RunLabel::WalkingLive, theme::CYAN);
        run_label(p, t, RunLabel::BattleLive, theme::CYAN);
    }
}

fn run_label(p: &mut ChildSpawnerCommands, t: &Training, label: RunLabel, color: Color) {
    p.spawn((
        label,
        Text::default(),
        TextFont { font_size: 14.0.into(), ..t.font.clone() },
        TextColor(color),
        Node { display: Display::None, ..default() },
        Pickable::IGNORE,
    ));
}

pub(super) fn stage_preview(t: &Training, id: &str) -> Option<StagePreview> {
    use StagePreview::*;
    if let Some(preview) = t.selected.stages.iter().find(|stage| stage.id == id)
        .and_then(|stage| stage.preview).filter(|preview| !matches!(preview, Unknown))
    {
        return Some(preview);
    }
    let trainer = t.trainer_for(&t.selected);
    let parameters = t.manifest_for(&t.selected).map(|manifest| &manifest.parameters);
    let no_stream = parameters.is_some_and(|parameters| parameters.watch_every == Some(0));
    match id {
        "rl_verify" => Some(CourseChecks),
        "seeded_verify" if parameters.is_some_and(|p| p.algorithm.as_deref() == Some("PPO") && p.decision_ticks.is_some()) => Some(Reports),
        "seeded_verify" => Some(ArenaChecks),
        "verify" if trainer == Some("walking") && parameters.is_some_and(|p| p.engine_courses == Some(true)) => Some(FinalCourseChecks),
        "verify" => Some(Reports),
        "arena" | "nav_cma" if trainer == Some("navigation") => Some(if no_stream { Leaders } else { Recordings }),
        "arena" | "pycma_intact" | "pycma_damaged" | "pycma_joint" if trainer == Some("walking") && no_stream => Some(Leaders),
        "rl_walk" if parameters.is_some_and(|p| p.rl_live_commands == Some(false)) => Some(Recordings),
        "arena" | "league" | "rl_battle" | "rl_walk" | "pycma_intact" | "pycma_damaged" | "pycma_joint" => {
            Some(if no_stream { Disabled } else { Live })
        }
        _ => None,
    }
}

pub(super) fn live_hint(t: &Training, broadcasting: Option<usize>, playable: bool) -> String {
    if t.awaiting_broadcast {
        return "Откроем 3D, как только появятся кадры.".into();
    }
    if t.contact_broadcast() && t.auto_watch {
        if t.selected.active_stage != "seeded_verify" {
            return "Проверочный бой откроется после подбора весов.".into();
        }
        return "Откроем бой, как только появятся кадры.".into();
    }
    if let Some(ordinal) = broadcasting {
        if t.selected.active_stage == "battle_probes" {
            return "В эфире · сравнение тактик на первой арене".into();
        }
        if t.selected.active_stage == "rl_verify" {
            let step = t.selected.live_attempts.get(&ordinal).map_or(0, |attempt| attempt.step);
            return format!("В эфире · проверка трассы {step}");
        }
        if t.selected.active_stage == "seeded_verify" && t.selected.live_battle_verification() {
            let step = t.selected.live_attempts.get(&ordinal).map_or(0, |attempt| attempt.step);
            return format!("В эфире · проверочная пара {step}");
        }
        let label = if t.trainer_for(&t.selected) == Some("battle") { "бой" } else { "попытка" };
        return format!("В эфире · {label} {ordinal}");
    }
    if playable {
        if t.selected.active_stage == "battle_probes" {
            let finished = t.selected.live_attempts.last_key_value().is_some_and(|(_, attempt)| {
                attempt.candidate.as_deref() == Some("probe") && attempt.end_hash.is_some()
            });
            return if finished {
                "Обе записи первой арены готовы. Остальные арены считаются в фоне."
            } else {
                "После контрольного боя покажем пробную тактику."
            }.into();
        }
        if t.contact_broadcast() && !t.contact_can_follow() {
            return "Доступна запись последнего боя.".into();
        }
        if t.rolling_live() {
            return match t.selected.active_stage.as_str() {
                "rl_walk" => "Следующая попытка откроется автоматически.",
                "rl_verify" => "Следующий проверочный проход откроется автоматически.",
                _ => "Следующий бой откроется автоматически.",
            }.into();
        }
        return "Между эфирами доступна последняя запись.".into();
    }
    if matches!(t.external_scoring(), Some(Scoring::Checking(Some(_)))) {
        return "Проверочные записи появятся в «Кампании».".into();
    }
    if t.external_forecast_check().is_some() {
        return "Итог внешней проверки — в «Кампании».".into();
    }
    if t.external_walking_check().is_some() {
        return "Проверочные проходы — в «Кампании».".into();
    }
    if t.selected.status.is_some() || t.watched_attempt_stopped() {
        let preview = stage_preview(t, &t.selected.active_stage);
        if t.selected.status.as_ref().is_some_and(|(status, _)| status == "complete")
            && matches!(preview, Some(StagePreview::Reports))
        {
            return if t.forecast_breadth_training() {
                "Сравнение прогнозов — в «Метрики → Новые арены»."
            } else {
                "Итоги проверки — в «Метрики → Файлы»."
            }.into();
        }
        if t.battle_samples(false).next().is_some() {
            return match preview {
                Some(StagePreview::CourseChecks | StagePreview::FinalCourseChecks) =>
                    "Сравнение и повторы — в «Метрики → Трассы».",
                Some(StagePreview::Live) if t.selected.active_stage == "rl_verify" =>
                    "Сравнение и повторы — в «Метрики → Трассы».",
                Some(StagePreview::Live) if t.selected.active_stage == "seeded_verify" =>
                    "Итоги и повторы — в «Метрики → Новые арены».",
                Some(StagePreview::ArenaChecks) => "Итоги и повторы — в «Метрики → Новые арены».",
                _ => "Готовые попытки — в разделе «Записи 3D».",
            }.into();
        }
        return if t.selected.live_attempts.is_empty() { String::new() } else { "Прямой эфир завершён.".into() };
    }
    if t.selected.activity == Activity::Stale {
        return "Нет новых данных от тренера.".into();
    }
    if t.contact_can_queue() && !t.contact_can_follow() {
        return "Проверочные бои начнутся после подбора весов.".into();
    }
    let id = t.selected.active_stage.as_str();
    let preview = match stage_preview(t, id) {
        Some(StagePreview::Live) if id == "battle_probes" =>
            "На первой арене в эфире будут бой по правилам и пробная тактика.",
        Some(StagePreview::Live) if id == "rl_verify" =>
            "В эфире проходят модель и правила. Результат появится после обоих проходов.",
        Some(StagePreview::Live) if id == "seeded_verify" && t.selected.live_battle_verification() =>
            "В эфире будут оба боя одной пары. График обновится после обоих боёв.",
        Some(StagePreview::Live) if t.forecast_breadth_training() && id == "seeded_verify" =>
            "Эфир боя модели начнётся после выбора приказа.",
        Some(StagePreview::Live) if evolutionary_stage(id) =>
            "В эфир выходят отдельные попытки поколения.",
        Some(StagePreview::Recordings) if evolutionary_stage(id) =>
            "Попытки поколения можно открыть в «Записях 3D» после оценки.",
        Some(StagePreview::Recordings) => "Готовые попытки появятся в «Записи 3D».",
        Some(StagePreview::Leaders) => "По итогам отбора в «Записи 3D» появятся попытки лидеров.",
        Some(StagePreview::Reports) if t.forecast_breadth_training() =>
            "Результаты проверки появляются в «Метрики → Новые арены».",
        Some(StagePreview::Reports) => "Проверка без записи 3D. Итоги появятся в «Файлах».",
        Some(StagePreview::CourseChecks) => "Записи появятся в «Трассах» по мере проверки.",
        Some(StagePreview::FinalCourseChecks) => "Записи появятся в «Трассах» после проверки.",
        Some(StagePreview::ArenaChecks) => "Записи появятся в «Новых аренах» по мере проверки.",
        Some(StagePreview::Disabled) => "Эфир для этого этапа отключён.",
        _ => "",
    };
    if !preview.is_empty() {
        return preview.into();
    }
    match id {
        "prepare" => "На этапе подготовки 3D пока недоступно.",
        "battle_warmup" => "Подбираются начальные веса. Следующий эфир начнётся с самоигрой.",
        "oracle" => "Собираются примеры. Эфира на этом этапе нет.",
        "qat" | "target_pairs" | "maneuver_trials" => "Модель учится на примерах. Эфира на этом этапе нет.",
        "checkpoint" => "Сохраняются веса модели.",
        "" => "3D появится после запуска симуляции.",
        _ if t.selected.live_attempts.is_empty() => "Жду первую 3D-попытку от тренера.",
        _ => "Жду следующую 3D-попытку от тренера.",
    }.into()
}

pub(super) fn active_stage_title(t: &Training, id: &str) -> String {
    let Some(parameters) = t.manifest_for(&t.selected).map(|manifest| &manifest.parameters) else {
        return stage_name(id).to_owned();
    };
    match (id, parameters.decision_ticks) {
        ("rl_battle", Some(interval)) => {
            let algorithm = parameters.algorithm.as_deref().map_or_else(String::new, |name| format!("{name} · "));
            format!("{algorithm}Выбор тактики каждые {interval} тиков")
        }
        _ => training_stage_name(t, id).to_owned(),
    }
}

pub(super) fn training_stage_name<'a>(t: &Training, id: &'a str) -> &'a str {
    if t.contact_gain_training() || t.forecast_breadth_training() {
        match id {
            "oracle" => return "Сбор примеров",
            "target_pairs" => return "Подбор весов",
            _ => {}
        }
    }
    let method = t.manifest_for(&t.selected).and_then(|manifest| {
        manifest
            .parameters
            .starting_route_policy
            .as_deref()
            .or(manifest.parameters.learning_method.as_deref())
    });
    walking_stage_name(id, method)
}

fn walking_stage_name<'a>(id: &'a str, method: Option<&str>) -> &'a str {
    if id == "rl_walk" && matches!(method, Some("start-route" | "start-route-debris")) {
        "Обучение выбора маршрута"
    } else {
        stage_name(id)
    }
}

pub(super) fn stage_progress(t: &Training, stage: &Stage) -> Option<String> {
    if stage.total == 0 {
        return None;
    }
    let done = stage.progress.min(stage.total);
    if t.contact_gain_training() {
        match stage.id.as_str() {
            "oracle" => return Some(format!("Арен {done} из {}", stage.total)),
            "target_pairs" => return Some(format!("Вариантов {done} из {}", stage.total)),
            _ => {}
        }
    }
    let unit = match stage.id.as_str() {
        "rl_walk" => "Попыток",
        "rl_battle" => "Раундов",
        "rl_verify" => "Пар проходов",
        "battle_probes" => "Арен проверено",
        "seeded_verify" if t.selected.live_battle_verification() => "Пар боёв",
        id if evolutionary_stage(id) => "Поколений",
        _ => return Some(format!("{done}/{}", stage.total)),
    };
    Some(format!("{unit} {done} из {}", stage.total))
}

fn stop_controls(p: &mut ChildSpawnerCommands, t: &Training) {
    if let Some(target) = &t.confirm_stop {
        let label = match target {
            StopTarget::Local(_) => "Остановить обучение?".into(),
            StopTarget::LoopLab { attempt, .. } => format!(
                "Остановить узел №{} · попытка {}?", attempt.node, attempt.attempt.saturating_add(1),
            ),
        };
        p.spawn(row()).with_children(|p| {
            text(p, t, label, 14., theme::AMBER);
            button(p, t, "Остановить", Action::Stop, false, true);
            button(p, t, "Продолжить", Action::ConfirmStop(false), false, true);
        });
    } else if t.stop_target().is_some() {
        p.spawn(row()).with_children(|p| {
            button(p, t, "Стоп", Action::ConfirmStop(true), false, true);
        });
    }
}

fn run_profile_label(profile: &str) -> &'static str {
    match profile {
        super::TACTIC_PROBE_PROFILE => "Пробные бои",
        REFLECTION_CHECK_PROFILE => "Зеркальные трассы",
        "full" => "Полный",
        "self-play" => "Самоигра",
        OPENING_CHECK_PROFILE => "Проверка модели",
        CONTACT_CHECK_PROFILE => "Проверка приказа",
        _ => "Быстрый",
    }
}

fn history(p: &mut ChildSpawnerCommands, t: &Training) {
    p.spawn((
        box_node(8., 12.),
        BackgroundColor(SURFACE),
        BorderColor::all(GRID),
    ))
    .with_children(|p| {
        p.spawn(row()).with_children(|p| {
            heading(p, t, "Локальные");
            spacer(p);
            if t.local_runs().count() > HISTORY_PAGE {
                button(
                    p,
                    t,
                    "‹",
                    Action::HistoryPage(-1),
                    false,
                    t.history_page > 0,
                );
                button(
                    p,
                    t,
                    "›",
                    Action::HistoryPage(1),
                    false,
                    (t.history_page + 1) * HISTORY_PAGE < t.local_runs().count(),
                );
            }
        });
        if t.local_runs().next().is_none() {
            text(
                p,
                t,
                "Здесь появятся запуски из лаборатории и CLI.",
                14.,
                theme::MUTED,
            );
        }
        for (i, entry) in t
            .local_runs()
            .skip(t.history_page * HISTORY_PAGE)
            .take(HISTORY_PAGE)
        {
            let stamp = run_stamp(entry);
            let date = stamp.get(5..16).unwrap_or(&stamp);
            let (title, mode) = if entry.manifest.profile == REFLECTION_CHECK_PROFILE {
                (run_profile_label(REFLECTION_CHECK_PROFILE), "Проверка правил")
            } else {
                (trainer_name(t, &entry.manifest.trainer), run_profile_label(&entry.manifest.profile))
            };
            let pin = if t.pinned.as_ref().is_some_and(|run| run.path == entry.path) {
                " · B"
            } else {
                ""
            };
            button(
                p,
                t,
                format!("{title}{pin}\n{date} · {mode}"),
                Action::Browse(i),
                t.selected.path == entry.path,
                true,
            );
        }
    });
}

pub(super) fn stage_name(stage: &str) -> &str {
    match stage {
        "prepare" => "Подготовка",
        "battle_probes" => "Пробные бои",
        "battle_warmup" => "Начальное обучение",
        "oracle" => "Примеры",
        "qat" => "Обучение на примерах",
        "target_pairs" => "Обучение выбора цели",
        "maneuver_trials" => "Обучение манёвров",
        "checkpoint" => "Сохранение модели",
        "arena" => "Начальная оценка",
        "mirror_check" => "Проверка обходов",
        "rl_walk" => "Обучение с подкреплением",
        "rl_battle" => "Самоигра с подкреплением",
        "rl_verify" => "Проверка на новых трассах",
        "nav_cma" => "Эволюционный отбор маршрутов",
        "league" => "Эволюционный отбор в боях",
        "pycma_intact" => "Эволюционный отбор шагов",
        "pycma_damaged" => "Эволюционный отбор при повреждениях",
        "pycma_joint" => "Совместный эволюционный отбор",
        "verify" => "Проверка",
        "seeded_verify" => "Проверка на новых аренах",
        "calibration" => "Смена соперников",
        _ => stage,
    }
}

pub(super) fn attempt_context(
    stage: &str, step: u32, split: Option<&str>, score: Option<f64>, walking: bool,
    variant: Option<[usize; 2]>,
) -> String {
    let mut context = match split {
        Some("HOLDOUT") => "Проверка на новых трассах",
        Some("MOBILITY_CHECK") => "Проверка подвижности",
        _ => stage_name(stage),
    }.to_owned();
    if step > 0 && matches!(stage, "pycma_intact" | "pycma_damaged" | "pycma_joint" | "nav_cma" | "league") {
        context.push_str(&format!(" · поколение {step}"));
    } else if step > 0 && stage == "rl_battle" {
        context.push_str(&format!(" · раунд {step}"));
    } else if step > 0 && stage == "rl_walk" {
        context.push_str(&format!(" · попытка {step}"));
    } else if step > 0 && stage == "rl_verify" {
        context.push_str(&format!(" · трасса {step}"));
    }
    if let Some([index, total]) = variant.filter(|[index, total]| *index > 0 && index <= total) {
        context.push_str(&format!(" · вариант {index} из {total}"));
    }
    if let Some(score) = score {
        if !context.is_empty() {
            context.push_str(" · ");
        }
        let label = if matches!(stage, "rl_walk" | "rl_verify") {
            "Награда за проход"
        } else if walking {
            "Балл трассы"
        } else {
            "Итоговый балл"
        };
        let digits = if walking { 3 } else { 1 };
        context.push_str(&format!("{label} {score:.digits$}"));
    }
    context
}

pub(super) fn attempt_label(label: &str, score: Option<f64>, walking: bool) -> String {
    let Some(score) = score else { return label.to_owned() };
    if walking {
        return label.strip_suffix(&format!(" · {score:.3}")).unwrap_or(label).to_owned();
    }
    label.replace(&format!(" · очки {score:+.1} · "), " · ")
}

fn metric_name(metric: &str) -> &str {
    match metric {
        "loss" => "Ошибка обучения",
        "motor_loss" => "Ошибка шагов",
        "limp_hull_loss" => "Ошибка баланса корпуса",
        "limp_leg_loss" => "Ошибка компенсации ног",
        "foot_loss" => "Ошибка постановки лапы",
        "reward" => "Награда за проход",
        "recovery_branches" => "Проверено вариантов",
        "battle_reward" => "Средняя награда за бой",
        "battle_score" => "Средний балл за бой",
        "finish_rate" => "Финиши модели, %",
        "baseline_finish_rate" => "Финиши по правилам, %",
        "population_best" => "Лучший в поколении",
        "population_mean" => "Средний в поколении",
        "population_min" => "Худший в поколении",
        "champion" => "Лидер отбора",
        "selection_score" => "Балл для отбора",
        "holdout" => "Незнакомые сценарии",
        "win_rate" => "Доля побед с учётом ничьих",
        "train_win_rate" => "Очки на знакомых аренах, %",
        "holdout_win_rate" => "Очки на новых аренах, %",
        "mean_score" => "Средний балл лидера",
        "league_score" => "Балл в лиге",
        "score" => "Балл симуляции",
        "baseline" => "Базовый контроллер",
        "warmstart" => "Модель после QAT",
        "final_score" => "Итоговая модель",
        "baseline_holdout" => "База · новые сценарии",
        "final_holdout" => "Итог · новые сценарии",
        "anchor_penalty" => "Штраф за отклонение",
        "train_score" => "Знакомые арены · балл",
        "holdout_score" => "Новые арены · балл",
        "samples" => "Собрано примеров",
        "motor_samples" => "Примеры движения",
        "limp_samples" => "Примеры компенсации",
        "foot_samples" => "Примеры опоры",
        "tactic_comparisons" => "Сравнения тактик",
        "decision_samples" => "Примеры для обучения",
        "improved_outcomes" => "Исход лучше",
        "worsened_outcomes" => "Исход хуже",
        "base_score" => "База",
        "ml_score" => "Обученная модель",
        "delta_score" => "Разница",
        "v4_score" => "Балл V4",
        "v5_score" => "Балл V5",
        "v4_reach" => "Прибыли V4",
        "v5_reach" => "Прибыли V5",
        _ => metric,
    }
}

fn chart_metric_name<'a>(t: &Training, stage: &Stage, metric: &'a str) -> &'a str {
    if stage.id == "seeded_verify" && t.forecast_breadth_training() {
        return match metric {
            "holdout_win_rate" | "final_score" => "Очки модели, %",
            "baseline" => "Очки до двух вариантов, %",
            "forecast_ticks" => "Тики прогноза модели",
            "baseline_forecast_ticks" => "Тики прогноза до двух",
            _ => metric_name(metric),
        };
    }
    match (stage.id.as_str(), metric) {
        (id, "champion") if evolutionary_stage(id) => "Текущий лидер отбора",
        ("rl_walk", "finish_rate") => "Финиши на обучении, %",
        ("target_pairs", "loss") if t.contact_gain_training() => "Ошибка на отложенных примерах",
        ("battle_warmup", "loss") => "Средняя потеря от выбора тактики",
        ("target_pairs", "holdout") if t.contact_gain_training() => "Очки по отложенным наборам, %",
        _ => metric_name(metric),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartUnit {
    Scalar,
    Count,
    Percent,
    Fraction,
}

impl ChartUnit {
    fn for_metric(t: &Training, stage: &Stage, metric: &str) -> Self {
        if stage.id == "seeded_verify" && t.forecast_breadth_training() {
            match metric {
                "holdout_win_rate" | "final_score" | "baseline" => return Self::Fraction,
                "forecast_ticks" | "baseline_forecast_ticks" => return Self::Count,
                _ => {}
            }
        }
        if metric == "samples" || metric.ends_with("_samples")
            || matches!(metric, "tactic_comparisons" | "improved_outcomes" | "worsened_outcomes") {
            return Self::Count;
        }
        if (stage.id == "target_pairs" && metric == "holdout" && t.contact_gain_training())
            || (matches!(stage.id.as_str(), "rl_battle" | "seeded_verify") && metric.contains("win_rate"))
        {
            return Self::Fraction;
        }
        if metric.contains("win_rate") || metric.ends_with("finish_rate") {
            Self::Percent
        } else {
            Self::Scalar
        }
    }

    fn percent_max(self) -> Option<f64> {
        match self {
            Self::Fraction => Some(1.),
            Self::Percent => Some(100.),
            _ => None,
        }
    }

    fn value(self, value: f64, axis: bool) -> String {
        if let Some(max) = self.percent_max() {
            let percent = value * (100. / max);
            return if axis { format!("{percent:.0}%") } else { format!("{percent:.1}%") };
        }
        if self == Self::Count {
            format!("{value:.0}")
        } else {
            short_number(value)
        }
    }

    fn change(self, value: f64) -> String {
        match self.percent_max() {
            Some(max) => format!("{:+.1} п.п.", value * (100. / max)),
            None if self == Self::Count => format!("{value:+.0}"),
            None => format!("{value:+.2}"),
        }
    }
}

fn finish_count(step: u32, rate: f64) -> Option<u32> {
    let count = f64::from(step) * rate / 100.;
    let rounded = count.round();
    (step > 0 && (0.0..=100.0).contains(&rate) && (count - rounded).abs() < 0.0001)
        .then_some(rounded as u32)
}

fn paired_finish_caption(stage: &Stage) -> Option<String> {
    let &(step, model) = stage.series.get("finish_rate")?.last()?;
    let &(other, rules) = stage.series.get("baseline_finish_rate")?.last()?;
    if step != other {
        return None;
    }
    Some(format!("Финиши · модель {}/{step} · правила {}/{step}",
        finish_count(step, model)?, finish_count(step, rules)?))
}

fn course_comparison_caption(run: &Run) -> Option<String> {
    let comparison = run.course_comparison.as_ref()?;
    let [rules, model, reference] = comparison.finishes();
    let count = comparison.courses.len();
    Some(format!("Правила {rules}/{count} · модель {model}/{count} · {} {reference}/{count}",
        comparison.reference))
}

pub(super) fn evaluation_progress(run: &Run) -> Option<String> {
    if run.status.is_some() {
        return None;
    }
    if run.active_stage == "battle_probes" {
        let stage = run.stages.iter().find(|stage| stage.id == "battle_probes")?;
        return Some(format!("Арен проверено {} из {}", stage.progress.min(stage.total), stage.total));
    }
    if run.active_stage == "seeded_verify" && run.live_battle_verification() {
        let stage = run.stages.iter().find(|stage| stage.id == "seeded_verify")?;
        return Some(format!("Пар боёв {} из {}", stage.progress.min(stage.total), stage.total));
    }
    let (step, generation) = run.active_generation()?;
    let count = generation.matches.len();
    let progress = if let Some(total) = generation.planned_matches.filter(|&total| count < total) {
        if run.active_stage == "rl_battle" && ppo_run(run) {
            format!("Завершено боёв {count} из {total}")
        } else {
            format!("Бои {count} из {total}")
        }
    } else if matches!(run.active_stage.as_str(), "pycma_intact" | "pycma_damaged" | "pycma_joint" | "nav_cma")
        && generation.candidates.len() < generation.expected
    {
        format!("Вариантов на проверке · {}", generation.expected)
    } else {
        return None;
    };
    if step == 0 {
        return Some(progress);
    }
    let total = run.stages.iter().find(|stage| stage.id == run.active_stage).map_or(0, |stage| stage.total);
    let unit = if run.active_stage == "rl_battle" { "Раунд" } else { "Поколение" };
    let round = if total > 0 { format!("{unit} {step} из {total}") } else { format!("{unit} {step}") };
    Some(format!("{round} · {progress}"))
}

pub(super) fn latest_metric(run: &Run) -> String {
    if run.active_stage == "rl_verify" {
        if let Some(summary) = course_comparison_caption(run) {
            return summary;
        }
    }
    if let Some(progress) = evaluation_progress(run) {
        if run.active_stage == "rl_battle" && ppo_run(run) {
            return match ppo_result(run) {
                Some(result) => format!("{progress} · {result}"),
                None => progress,
            };
        }
        let last = run.active_generation().and_then(|(_, generation)| generation.matches.last())
            .filter(|result| !result.details.as_ref().is_some_and(|detail| detail.failed));
        return match last {
            Some(result) => format!("{progress} · Балл за последний бой {:+.1}", result.score),
            None => progress,
        };
    }
    if run.status.is_none() && matches!(run.active_stage.as_str(), "arena" | "league") {
        if let Some((_, generation)) = run.active_generation() {
            if generation.expected == 0 || generation.candidates.len() < generation.expected {
                if let Some(last) = generation.matches.last()
                    .filter(|result| !result.details.as_ref().is_some_and(|detail| detail.failed))
                {
                    return format!(
                        "Сыграно боёв {} · Балл последнего {:+.1}",
                        generation.matches.len(), last.score
                    );
                }
            }
        }
    }
    let active = run.stages.iter().find(|stage| stage.id == run.active_stage);
    let method = run.manifest.as_ref().and_then(|manifest| manifest.parameters.learning_method.as_deref());
    let previous = run.stages.iter().rev()
        .filter(|_| run.status.is_some() || run.active_stage.is_empty());
    active.into_iter().chain(previous).find_map(|stage| {
        if stage.id == "rl_verify" {
            return paired_finish_caption(stage);
        }
        ["champion", "population_best", "mean_score", "final_score", "warmstart", "baseline",
            "holdout", "loss", "score", "reward", "finish_rate", "battle_score", "battle_reward"]
            .into_iter()
            .find_map(|metric| {
                let &(step, value) = stage.series.get(metric)?.last()?;
                let unit = if evolutionary_stage(&stage.id) { "поколение" } else { "шаг" };
                Some(format!("{} · {} {:.3} · {unit} {step}",
                    walking_stage_name(&stage.id, method), metric_name(metric), value))
            })
    }).unwrap_or_else(|| {
        if run.status.is_none() && run.active_stage == "rl_verify" {
            "Жду первую пару проверочных проходов".into()
        } else if run.status.is_none() && !run.active_stage.is_empty() && run.active_stage != "rl_walk" {
            format!("{} · Жду первый замер", stage_name(&run.active_stage))
        } else {
            String::new()
        }
    })
}

pub(super) fn card_metric(t: &Training) -> Option<String> {
    if let Some(scoring) = t.external_scoring() {
        return match scoring {
            Scoring::Checking(_) | Scoring::Publishing => Some("Итог появится после проверки.".into()),
            Scoring::Evaluated(Some(points)) => Some(format!(
                "Матчевые очки · модель {:.1}% · правила {:.1}%",
                f64::from(points.candidate_bps) / 100.,
                f64::from(points.rules_bps) / 100.,
            )),
            Scoring::Evaluated(None) => t.external_forecast_check()
                .map(|check| format!("Оценка LoopLab {}", check.score))
                .or_else(|| t.external_walking_check().map(walking_check_caption)),
            Scoring::Failed => None,
        };
    }
    let run = &t.selected;
    if run.active_stage == "rl_verify" {
        return course_comparison_caption(run)
            .or_else(|| run.stages.iter().find(|stage| stage.id == "rl_verify")
                .and_then(paired_finish_caption))
            .or_else(|| run.status.is_none().then(|| "Модель и правила проходят первую трассу".into()));
    }
    if run.active_stage == "battle_probes" {
        let stage = run.stages.iter().find(|stage| stage.id == "battle_probes")?;
        let number = |name| stage.series.get(name).and_then(|points| points.last()).map(|(_, value)| *value);
        let (comparisons, examples) = (number("tactic_comparisons")?, number("decision_samples")?);
        return Some(format!("Сравнений {comparisons:.0} · примеров для обучения {examples:.0}"));
    }
    if run.active_stage == "seeded_verify" && run.live_battle_verification() {
        let stage = run.stages.iter().find(|stage| stage.id == "seeded_verify")?;
        let points = stage.series.get("holdout_win_rate").and_then(|points| points.last())
            .zip(stage.series.get("baseline_win_rate").and_then(|points| points.last()));
        return points.map(|((_, model), (_, rules))| {
            format!("Матчевые очки · модель {:.1}% · правила {:.1}%", model * 100., rules * 100.)
        }).or_else(|| run.status.is_none().then(|| "Жду итог первой пары боёв".into()));
    }
    if run.status.is_some() || run.active_stage.is_empty() {
        return None;
    }
    if run.active_stage == "rl_battle" && ppo_run(run) {
        return ppo_result(run);
    }
    if t.forecast_breadth_training() && run.active_stage == "seeded_verify" {
        let stage = run.stages.iter().find(|stage| stage.id == "seeded_verify")?;
        let points = stage.series.get("holdout_win_rate").and_then(|points| points.last())
            .zip(stage.series.get("baseline").and_then(|points| points.last()));
        return Some(points.map(|((_, model), (_, fixed))| {
            format!("Очки на проверке · модель {:.1}% · до двух {:.1}%", model * 100., fixed * 100.)
        }).unwrap_or_else(|| "Очки появятся после первого проверочного боя.".into()));
    }
    if let Some((_, generation)) = run.active_generation() {
        if let Some(last) = generation.matches.iter().rev()
            .find(|result| !result.details.as_ref().is_some_and(|detail| detail.failed))
        {
            return Some(format!("Балл за последний бой {:+.1}", last.score));
        }
    }
    let stage = run.stages.iter().find(|stage| stage.id == run.active_stage)?;
    if stage.id == "oracle" {
        return stage.series.get("samples").and_then(|points| points.last())
            .map(|&(_, value)| format!("Собрано примеров {value:.0}"));
    }
    if stage.id == "target_pairs" && t.forecast_breadth_training() {
        return Some("Подбираем веса по собранным боям.".into());
    }
    if stage.id == "target_pairs" && t.contact_gain_training() {
        return Some(stage.series.get("holdout").and_then(|points| points.last())
            .map(|&(_, value)| format!("Очки по отложенным наборам {:.1}%", value * 100.))
            .unwrap_or_else(|| "Оценка появится после проверки первого варианта весов.".into()));
    }
    for metric in ["champion", "population_best", "mean_score", "holdout", "loss", "score", "baseline", "reward", "finish_rate", "battle_score", "battle_reward"] {
        if let Some((step, value)) = stage.series.get(metric).and_then(|points| points.last()) {
            if stage.id == "rl_walk" && metric == "reward" {
                return Some(format!("Итог попытки {step} · награда {value:+.3}"));
            }
            return Some(format!("{} {value:.3}", metric_name(metric)));
        }
    }
    if let Some((path, ..)) = run.artifacts.last()
        .filter(|(_, _, stage, _, kind)| stage == &run.active_stage && kind == "walking-attempt")
    {
        if let Some(score) = run.attempts.get(path).and_then(|attempt| attempt.score) {
            return Some(format!("Балл за последний проход {score:.3}"));
        }
    }
    let walking = matches!(t.trainer_for(run), Some("walking" | "navigation"));
    Some(match run.active_stage.as_str() {
        "prepare" | "oracle" => return None,
        "arena" | "verify" if walking => "Балл появится после оценки трассы.",
        "nav_cma" | "pycma_intact" | "pycma_damaged" | "pycma_joint" =>
            "График обновится после оценки первого поколения.",
        "seeded_verify" if matches!(stage_preview(t, &stage.id), Some(StagePreview::Reports)) =>
            "Сводка появится после всех проверочных боёв.",
        "arena" | "league" | "seeded_verify" | "rl_battle" => "Балл появится после первого боя.",
        "qat" | "target_pairs" | "maneuver_trials" => "Ошибка обучения появится после первой эпохи.",
        "rl_walk" if run.active_walking_attempt().is_some() => return None,
        "rl_walk" => "Итог появится после первой попытки.",
        _ => "Метрики появятся после первого замера.",
    }.to_owned())
}

fn arena_name(id: &str) -> &str {
    match id {
        "Allied" => "Синие",
        "Enemy" => "Красные",
        "skirmish_ridge_cover_3v3" => "Гребень с укрытием · 3×3",
        "skirmish_shield_kite_3v3" => "Бой на дистанции под щитами · 3×3",
        "skirmish_walkers_pillars_3v3" => "Ходоки среди колонн · 3×3",
        "skirmish_brawl_shields_3v3" => "Ближний бой под щитами · 3×3",
        "holdout_canyon_ambush_4v4" => "Засада в каньоне · 4×4",
        "holdout_spider_mix_3v3" => "Пауки, танки и страйдеры · 3×3",
        "intact_strider_hill_course" => "Холм страйдера",
        "boulders" => "Каменистая трасса",
        "canyon" => "Извилистый каньон",
        "side-slope" => "Поперечный склон",
        "traffic_bridge_2v2_striders" => "Узкий мост · 2×2",
        _ if id.starts_with("generated_tanks10_") => "Танки 10×10 · близкий бой",
        _ if id.starts_with("approach_tanks10_") => "Танки 10×10 · бой с подходом",
        _ if id.starts_with("approach_open_") => "Открытое поле · бой с подходом",
        _ if id.starts_with("approach_ridge_") => "Гребень · бой с подходом",
        _ if id.starts_with("approach_shield_") => "Под щитами · бой с подходом",
        _ if id.starts_with("approach_crossing_") => "Переправа · бой с подходом",
        _ if id.starts_with("approach_spider_") => "Пауки и рельеф · бой с подходом",
        _ if id.starts_with("generated_open") => "Открытое поле",
        _ if id.starts_with("generated_ridge") => "Гребень",
        _ if id.starts_with("generated_shield") => "Под щитами",
        _ if id.starts_with("generated_crossing") => "Переправа",
        _ if id.starts_with("generated_spider") => "Пауки и рельеф",
        _ => id,
    }
}

pub(crate) fn clean_watch_label(label: &str) -> String {
    label
        .split(" · ")
        .map(|part| arena_name(part.trim()))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn scoring_progress(t: &Training, scoring: Scoring) -> String {
    match scoring {
        Scoring::Checking(Some(pairs)) if t.trainer_for(&t.selected) == Some("walking") =>
            format!("Новые трассы · проверено пар {} из {}", pairs.done, pairs.total),
        Scoring::Checking(Some(pairs)) => format!("Новые арены · проверено пар {} из {}", pairs.done, pairs.total),
        Scoring::Checking(None) => "LoopLab оценивает кандидата".into(),
        Scoring::Publishing => "LoopLab готовит итог проверки".into(),
        Scoring::Evaluated(Some(points)) => format!("Новые арены · проверено пар {}", points.pairs),
        Scoring::Evaluated(None) => t.external_forecast_check()
            .map(|check| format!("Новые арены · проверено боёв {}", check.matches))
            .or_else(|| t.external_walking_check().map(|check| format!("Новые трассы · проверено пар {}", check.cases)))
            .unwrap_or_else(|| "Итог проверки доступен в LoopLab".into()),
        Scoring::Failed => "Подробности проверки в LoopLab".into(),
    }
}

fn walking_check_caption(check: &super::campaign::WalkingCheck) -> String {
    format!("Финиши · модель {}/{} · правила {}/{}", check.model, check.cases, check.rules, check.cases)
}

pub(super) fn status(t: &Training) -> (&str, Color) {
    if t.watched_attempt_stopped() {
        return ("Остановлен", theme::AMBER);
    }
    if let Some(scoring) = t.external_scoring() {
        return match scoring {
            Scoring::Checking(_) | Scoring::Publishing => ("Проверка модели", theme::CYAN),
            Scoring::Evaluated(_) => ("Модель проверена", GREEN),
            Scoring::Failed => ("Ошибка проверки", theme::DANGER_TEXT),
        };
    }
    let local = t
        .child
        .as_ref()
        .is_some_and(|child| child.path == t.selected.path);
    match t
        .selected
        .status
        .as_ref()
        .map(|(status, _)| status.as_str())
    {
        Some("complete") => ("Завершён", GREEN),
        Some("failed") => ("Ошибка", theme::DANGER_TEXT),
        Some("cancelled") => ("Остановлен", theme::AMBER),
        Some(other) => (other, theme::TEXT),
        None if t.selected.path.as_os_str().is_empty() => ("Выберите модель", theme::MUTED),
        None if t.stopping && local => ("Остановка…", theme::AMBER),
        None if !local && !t.selected.caught_up => ("Читаю журнал", theme::CYAN),
        None if t.child_exits.contains_key(&t.selected.path) => ("Тренер завершился", theme::AMBER),
        None if t.selected.activity == Activity::Recent && t.selected.active_stage == "battle_probes" =>
            ("Идут пробные бои", theme::CYAN),
        None if t.selected.activity == Activity::Recent && t.selected.active_stage == "seeded_verify"
            && t.selected.live_battle_verification() => ("Идёт проверка", theme::CYAN),
        None if (local || t.watch_node.is_some()) && t.selected.activity != Activity::Stale => {
            ("Обучается", theme::CYAN)
        }
        None if t.selected.activity == Activity::Recent && t.manifest_for(&t.selected)
            .is_some_and(|manifest| manifest.parameters.rl_live_commands == Some(true)) =>
        {
            ("Идёт прогон", theme::CYAN)
        }
        None => match t.selected.activity {
            Activity::Recent => ("Недавнее обновление", theme::CYAN),
            Activity::Stale => ("Нет связи с тренером", theme::AMBER),
            Activity::Unknown => ("Нет отметки о завершении", theme::MUTED),
        },
    }
}

fn timeline(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    let stage = t
        .selected
        .stages
        .iter()
        .find(|stage| stage.id == t.selected.active_stage);
    if let Some(stage) = stage {
        let (label, color) = status(t);
        let evaluation = evaluation_progress(&t.selected);
        let external_check = t.external_forecast_check().filter(|_| t.tab == Tab::Campaign);
        let progress = if let Some(check) = external_check {
            format!("  ·  {} боёв", check.matches)
        } else if stage.total > 0 && evaluation.is_none() {
            format!("  ·  {} / {}", stage.progress, stage.total)
        } else {
            String::new()
        };
        let description = if external_check.is_some() {
            "Внешняя проверка"
        } else if stage.id == "seeded_verify" && t.watching_selected_campaign() && t.forecast_breadth_training() {
            "Предварительная проверка"
        } else if short && !t.reflection_check() {
            stage_name(&stage.id)
        } else {
            &stage.label
        };
        p.spawn(row()).with_children(|p| {
            text(p, t, label, 14., color);
            text(
                p,
                t,
                format!("·  {description}{progress}"),
                14.,
                theme::MUTED,
            );
        });
        if let Some(evaluation) = evaluation {
            text(p, t, evaluation, 14., theme::CYAN);
        }
        if stage.total > 0 {
            p.spawn((
                Node {
                    width: percent(100),
                    height: px(3),
                    ..default()
                },
                BackgroundColor(GRID),
            ))
            .with_children(|p| {
                p.spawn((
                    Node {
                        width: percent(
                            100. * stage.progress.min(stage.total) as f32 / stage.total as f32,
                        ),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            });
        }
    } else {
        let (label, color) = status(t);
        text(p, t, label, 14., color);
    }
}

pub(super) fn draw_main(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    scroll: f32,
) {
    let runs = t.runs_visible();
    let setup = !runs && t.configuring() && t.settings;
    let height = 79.;
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(DRAWER_TOP),
            left: px(16),
            width: px(392.),
            max_height: Val::Vh(height),
            ..column(6.)
        },
        DrawerHeight(height),
        panel::LayoutOnly,
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((
            Node { flex_shrink: 0., ..box_node(5., 10.) },
            BackgroundColor(theme::PANEL_GLASS),
            BorderColor::all(theme::FRAME),
            panel::HitIsland,
        ))
        .with_children(|p| {
            title(p, t);
            current_run(p, t);
            stop_controls(p, t);
            if !t.notice.is_empty()
                && !t.number_error.as_ref().is_some_and(|(_, error)| error == &t.notice)
            {
                text(p, t, &t.notice, 14., theme::MUTED);
            }
        });
        if setup {
            p.spawn((
                Node { flex_shrink: 0., ..box_node(6., 10.) },
                BackgroundColor(SURFACE),
                BorderColor::all(theme::FRAME),
                panel::HitIsland,
            )).with_children(|p| launch_card(p, t));
        }
        let settings = setup && t.launch_parameters && !t.reinforcement();
        if !runs && !settings {
            return;
        }
        let mut island = p.spawn((
            Node {
                min_height: px(0),
                overflow: Overflow::scroll_y(),
                ..box_node(6., 10.)
            },
            BackgroundColor(theme::PANEL_SHEET),
            BorderColor::all(theme::FRAME),
            panel::HitIsland,
            panel::ScrollPanel,
            ScrollPosition(Vec2::new(0., scroll)),
            bevy::ui::RelativeCursorPosition::default(),
        ));
        if settings {
            island.insert(SettingsScroll(t.trainer));
        } else {
            island.insert(RunsScroll(t.run_filter));
        }
        island.with_children(|p| {
            if runs {
                p.spawn(row()).with_children(|p| {
                    for (label, filter) in [
                        ("Все", RunFilter::All),
                        ("Локальные", RunFilter::Local),
                        ("LoopLab", RunFilter::LoopLab),
                    ] {
                        button(p, t, label, Action::RunFilter(filter), filter == t.run_filter, true);
                    }
                });
                if t.run_filter != RunFilter::LoopLab {
                    history(p, t);
                }
                if t.run_filter != RunFilter::Local {
                    campaign_list(p, t);
                }
            } else {
                if t.budget.iter().any(Option::is_some) || !t.options.is_empty() || t.motor {
                    button(p, t, "Восстановить пресет", Action::ResetBudget, false, true);
                }
                core_budget_row(p, t, 1);
                core_budget_row(p, t, 2);
                for index in t.basic_parameters() {
                    parameter_row(p, t, index);
                }
                budget(p, t);
            }
        });
    });

}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailsKind {
    Campaign,
    EmptyRun,
    Run,
}

impl DetailsKind {
    fn visible(t: &Training) -> Option<Self> {
        if t.details_visible() {
            Some(if !t.selected.path.as_os_str().is_empty() {
                Self::Run
            } else if t.watching_selected_campaign() && t.campaign_visible() {
                Self::Campaign
            } else {
                Self::EmptyRun
            })
        } else if t.campaign_visible() {
            Some(Self::Campaign)
        } else {
            None
        }
    }

    fn draw(self, p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
        match self {
            Self::Campaign => campaign_details(p, t, false),
            Self::EmptyRun => empty_workspace(p, t),
            Self::Run => workspace_tab_content(p, t, short),
        }
    }
}

pub(super) struct DetailsPane {
    kind: DetailsKind,
    overview: Option<Entity>,
    tabs: Option<Entity>,
    tab: Tab,
    courses_tab: bool,
    unseen_tab: bool,
    run: std::path::PathBuf,
    campaign: Option<String>,
    content: Entity,
}

impl DetailsPane {
    pub(super) fn refresh(&mut self, commands: &mut Commands, t: &Training) -> bool {
        if DetailsKind::visible(t) != Some(self.kind) {
            return false;
        }
        if let Some(overview) = self.overview {
            commands
                .entity(overview)
                .despawn_related::<Children>()
                .with_children(|p| workspace_overview(p, t, false));
        }
        let changed_tab = self.tab != t.tab;
        let campaign = if self.kind == DetailsKind::Campaign { t.campaign_id.as_deref() } else { None };
        if changed_tab || self.run != t.selected.path || self.campaign.as_deref() != campaign {
            self.run.clone_from(&t.selected.path);
            self.campaign = campaign.map(str::to_owned);
            commands.entity(self.content).insert(ScrollPosition::default());
        }
        let courses_tab = show_courses_tab(t);
        let unseen_tab = show_unseen_tab(t);
        if changed_tab || self.courses_tab != courses_tab || self.unseen_tab != unseen_tab {
            self.tab = t.tab;
            self.courses_tab = courses_tab;
            self.unseen_tab = unseen_tab;
            if let Some(tabs) = self.tabs {
                commands.entity(tabs).despawn_related::<Children>()
                    .with_children(|p| workspace_tabs(p, t));
            }
        }
        commands
            .entity(self.content)
            .despawn_related::<Children>()
            .with_children(|p| self.kind.draw(p, t, false));
        true
    }
}

pub(super) fn draw_details(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    scroll: f32,
) -> Option<DetailsPane> {
    let kind = DetailsKind::visible(t)?;
    let height = 79.;
    let mut pane = None;
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(DRAWER_TOP),
            right: px(16),
            width: px(560.),
            max_height: Val::Vh(height),
            ..box_node(8., 12.)
        },
        DrawerHeight(height),
        BackgroundColor(theme::PANEL_SHEET),
        BorderColor::all(theme::FRAME),
        panel::HitIsland,
    ))
    .with_children(|p| {
        let (overview, tabs) = if kind == DetailsKind::Run {
            let overview = p.spawn(column(8.))
                .with_children(|p| workspace_overview(p, t, false))
                .id();
            let tabs = p.spawn(column(4.))
                .with_children(|p| workspace_tabs(p, t))
                .id();
            (Some(overview), Some(tabs))
        } else {
            (None, None)
        };
        let content = p.spawn((
            Node { min_height: px(0), overflow: Overflow::scroll_y(), ..column(8.) },
            panel::ScrollPanel,
            DetailsScroll,
            ScrollPosition(Vec2::new(0., scroll)),
            bevy::ui::RelativeCursorPosition::default(),
        ))
            .with_children(|p| kind.draw(p, t, false))
            .id();
        let campaign = if kind == DetailsKind::Campaign { t.campaign_id.clone() } else { None };
        pane = Some(DetailsPane {
            kind, overview, tabs, tab: t.tab, courses_tab: show_courses_tab(t),
            unseen_tab: show_unseen_tab(t),
            run: t.selected.path.clone(), campaign, content,
        });
    });
    pane
}

fn campaign_title(item: &super::campaign::Campaign) -> String {
    let task = match item.goal.split_once(" в rts-vox через измеренные эксперименты.") {
        Some(("Улучшить battle", _)) => "Боевой ИИ",
        Some(("Улучшить walking", _)) => "Шаги и опора",
        Some(("Улучшить navigation", _)) => "Навигация",
        _ => {
            let first = item.goal.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(&item.id);
            let ending = if first.chars().nth(84).is_some() { "…" } else { "" };
            let title: String = first.chars().take(84).collect();
            return format!("{title}{ending}");
        }
    };
    let suffix = item.id.rsplit('-').next().unwrap_or_default();
    format!("{task} · {suffix}")
}

fn campaign_list(p: &mut ChildSpawnerCommands, t: &Training) {
    p.spawn((
        box_node(6., 8.),
        BackgroundColor(SURFACE),
        BorderColor::all(theme::FRAME),
    ))
    .with_children(|p| {
        heading(p, t, "Кампании Loop Lab");
        if t.campaigns.len() > CAMPAIGN_PAGE {
            p.spawn(row()).with_children(|p| {
                button(
                    p,
                    t,
                    "‹",
                    Action::CampaignPage(-1),
                    false,
                    t.campaign_page > 0,
                );
                text(
                    p,
                    t,
                    format!(
                        "{} / {}",
                        t.campaign_page + 1,
                        t.campaigns.len().div_ceil(CAMPAIGN_PAGE)
                    ),
                    14.,
                    theme::MUTED,
                );
                button(
                    p,
                    t,
                    "›",
                    Action::CampaignPage(1),
                    false,
                    (t.campaign_page + 1) * CAMPAIGN_PAGE < t.campaigns.len(),
                );
            });
        }
        for (i, item) in t
            .campaigns
            .iter()
            .enumerate()
            .skip(t.campaign_page * CAMPAIGN_PAGE)
            .take(CAMPAIGN_PAGE)
        {
            button(
                p,
                t,
                format!("{}\n{}", campaign_title(item), item.status),
                Action::CampaignSelect(i),
                t.campaign_id.as_ref() == Some(&item.id),
                true,
            );
        }
    });
}

fn campaign_details(p: &mut ChildSpawnerCommands, t: &Training, in_run: bool) {
    if let Some(error) = &t.campaigns_error {
        text(
            p,
            t,
            format!("Не удалось прочитать папку кампаний. {error}"),
            14.,
            theme::MUTED,
        );
    }
    let Some(item) = t.selected_campaign() else {
        heading(p, t, "Нет доступных кампаний");
        text(
            p,
            t,
            "Укажите папку запусков Loop Lab в RTS_LOOPLAB_RUNS.",
            14.,
            theme::MUTED,
        );
        return;
    };
    let report_title = t.campaign_details.as_ref()
        .and_then(|details| details.report.as_ref())
        .map(|report| report.headline.as_str())
        .filter(|title| !title.is_empty());
    heading(p, t, report_title.map_or_else(|| campaign_title(item), str::to_owned));
    let url = t.campaign_url(&item.id).is_some();
    p.spawn(row()).with_children(|p| {
        button(p, t, "Папка кампании", Action::CampaignFolder, false, true);
        button(
            p,
            t,
            "Открыть в LoopLab ↗",
            Action::CampaignOpen,
            false,
            url,
        );
    });
    if !url {
        text(
            p,
            t,
            "Адрес LoopLab для браузера не настроен.",
            12.,
            theme::MUTED,
        );
    }
    if !in_run && t.watch_node.is_some() {
        let recent: Vec<_> = t.battle_samples(false).collect();
        if !recent.is_empty() {
            heading(p, t, "Попытки обучения");
        }
        for &index in recent.iter().rev().take(3) {
            button(
                p,
                t,
                &t.selected.artifacts[index].1,
                Action::BattleSample(index),
                false,
                true,
            );
        }
    }
    let Some(details) = &t.campaign_details else {
        text(p, t, "Читаю журнал кампании…", 14., theme::MUTED);
        return;
    };
    if details.loading {
        text(p, t, "Читаю журнал кампании…", 14., theme::MUTED);
        return;
    }
    if let Some(status) = details.last_event {
        text(p, t, status, 14., theme::LAVENDER);
    }
    if let Some(report) = &details.report {
        heading(p, t, "Результат");
        let verdict = if report.verdict.is_empty() {
            &report.summary
        } else {
            &report.verdict
        };
        if !verdict.is_empty() {
            text(p, t, verdict.as_str(), 14., theme::TEXT);
        }
    } else if details.finished && details.forecast_check.is_none() && details.walking_check.is_none() {
        text(p, t, "Кампания завершилась без опубликованного отчёта.", 14., theme::MUTED);
    } else if details.forecast_check.is_none() && details.walking_check.is_none() {
        text(p, t, "Здесь появится отчёт кампании.", 14., theme::MUTED);
    }
    if let Some(check) = &details.forecast_check {
        campaign_forecast_check(p, t, check);
    }
    if let Some(check) = &details.walking_check {
        heading(p, t, "Проверка на новых трассах");
        text(p, t, walking_check_caption(check), 14., theme::TEXT);
    }
    if !details.replays.is_empty() {
        heading(p, t, if details.replays.iter().any(|replay| replay.walking.is_some()) {
            "Записи проверки"
        } else {
            "Бои проверки"
        });
        let ready = t.visible_replay_page().is_some();
        if details.replay_page > 0 || details.more_replays {
            p.spawn(row()).with_children(|p| {
                button(
                    p,
                    t,
                    "‹ Назад",
                    Action::CampaignReplayPage(-1),
                    false,
                    ready && details.replay_page > 0,
                );
                text(
                    p,
                    t,
                    format!("Страница {}", t.campaign_replay_page + 1),
                    14.,
                    theme::MUTED,
                );
                button(
                    p,
                    t,
                    "Дальше ›",
                    Action::CampaignReplayPage(1),
                    false,
                    ready && details.more_replays,
                );
            });
        }
        p.spawn(row()).with_children(|p| {
            let mut rows = details
                .replays
                .iter()
                .skip(details.replay_page * super::campaign::REPLAYS_PER_PAGE)
                .take(super::campaign::REPLAYS_PER_PAGE)
                .enumerate()
                .peekable();
            while let Some((i, replay)) = rows.next() {
                if let Some((other_index, other)) = rows.peek().copied()
                    .filter(|(_, other)| replay.is_counterpart(other))
                {
                    use super::campaign::ReplayRole;
                    rows.next();
                    let context = if let Some(walking) = &replay.walking {
                        format!("№{} · {}", replay.node, walking.title)
                    } else if let Some(pair) = &replay.comparison {
                        format!("№{} · {} · {}", replay.node, pair.title,
                                arena_name(replay.side.as_deref().unwrap_or_default()))
                    } else {
                        replay.label.clone()
                    };
                    p.spawn(Node { width: percent(100), row_gap: px(3),
                                   flex_direction: FlexDirection::Column, ..default() })
                        .with_children(|p| {
                            text(p, t, &context, 13., theme::MUTED);
                            p.spawn(row()).with_children(|p| {
                                for (index, entry) in [(i, replay), (other_index, other)] {
                                    let name = match entry.role() {
                                        Some(ReplayRole::Candidate) => "Модель",
                                        Some(ReplayRole::Rules) => "Правила",
                                        None => entry.label.as_str(),
                                    };
                                    let label = entry.score_label.as_ref().map_or_else(
                                        || name.to_owned(), |score| format!("{name} · {score}"));
                                    button(p, t, &label, Action::CampaignReplay(index),
                                           false, ready && t.replay_load.is_none());
                                }
                            });
                        });
                    continue;
                }
                button(
                    p,
                    t,
                    clean_watch_label(&replay.label),
                    Action::CampaignReplay(i),
                    false,
                    ready && t.replay_load.is_none(),
                );
            }
        });
    }
}

fn campaign_forecast_check(p: &mut ChildSpawnerCommands, t: &Training, check: &ForecastCheck) {
    heading(p, t, format!("Отбор модели · узел №{} · попытка {}",
                         check.attempt.node, check.attempt.attempt.saturating_add(1)));
    text(p, t, "Модель / правило по уверенности", 13., theme::MUTED);
    p.spawn((box_node(3., 6.), BackgroundColor(BACKGROUND))).with_children(|p| {
        let mut table_row = |cells: [&str; 4], color| {
            p.spawn(Node { flex_wrap: FlexWrap::NoWrap, ..row() }).with_children(|p| {
                for (width, title) in [126., 45., 104., 162.].into_iter().zip(cells) {
                    p.spawn(Node { width: px(width), ..default() })
                        .with_children(|p| text(p, t, title, 13., color));
                }
            });
        };
        table_row(["Тип арены", "Бои", "Очки", "Тики прогноза"], theme::MUTED);
        for (&arena, result) in &check.by_family {
            let arena = match arena {
                ForecastArena::Tanks10 => "Танки 10×10",
                ForecastArena::Ridge => "Гряда",
                ForecastArena::Crossing => "Перекрёсток",
                ForecastArena::Open => "Открытое поле",
                ForecastArena::Shield => "Щиты",
                ForecastArena::Spider => "Пауки",
            };
            let cases = result.cases.to_string();
            let points = format!("{} / {}", format_half_points(result.model.half_points()),
                                 format_half_points(result.confidence.half_points()));
            let ticks = format!("{} / {}", result.model.ticks, result.confidence.ticks);
            table_row([arena, &cases, &points, &ticks], theme::TEXT);
        }
    });
    text(p, t, format!("Оценка LoopLab {} · очки и тики в слабейшем семействе", check.score),
         13., theme::MUTED);
}

pub(super) fn motion_view(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    let stage = &t.spatial;
    let action = Action::Spatial;
    p.spawn(Node {
        width: percent(100),
        ..column(if short { 5. } else { 8. })
    })
    .with_children(|p| {
        p.spawn(row()).with_children(|p| {
            text(p, t, "Сравнение опор", 20., theme::TEXT);
            if t.spatial_follow {
                text(p, t, t.watch_phase(), 14., theme::CYAN);
            } else {
                text(
                    p,
                    t,
                    "Контрольный прогон · модель и эталон",
                    14.,
                    theme::MUTED,
                );
            }
            spacer(p);
            button(p, t, "К прогонам · Esc", action(Motion::Close), false, true);
        });
        p.spawn(row()).with_children(|p| {
            for (i, name) in spatial::SCENARIOS.into_iter().enumerate() {
                button(
                    p,
                    t,
                    name,
                    action(Motion::Course(i)),
                    stage.course == i,
                    !stage.running,
                );
            }
            spacer(p);
            for (i, name) in spatial::WALKERS.into_iter().enumerate() {
                button(
                    p,
                    t,
                    name,
                    action(Motion::Walker(i)),
                    stage.walker == i,
                    !stage.running,
                );
            }
            button(
                p,
                t,
                "Повторить прогон",
                action(Motion::Run),
                false,
                !stage.running,
            );
            button(
                p,
                t,
                "Новые версии",
                Action::SpatialFollow(!t.spatial_follow),
                t.spatial_follow,
                t.spatial_follow || t.can_follow_motion(),
            );
        });
        p.spawn(row()).with_children(|p| {
            for (i, label) in ["Скелет", "Маршрут", "Опоры", "Цели шага", "Следы лап"]
                .into_iter()
                .enumerate()
            {
                button(p, t, label, action(Motion::Layer(i)), stage.layers[i], true);
            }
            button(
                p,
                t,
                "Рельеф",
                action(Motion::Terrain),
                stage.terrain && stage.has_terrain(),
                stage.has_terrain(),
            );
            if stage.overlay {
                button(
                    p,
                    t,
                    "Стрелка смещения",
                    action(Motion::Displacement),
                    stage.displacement,
                    true,
                );
            } else {
                for (volume, label) in [(true, "Объём"), (false, "Линии")] {
                    button(
                        p,
                        t,
                        label,
                        action(Motion::Volume(volume)),
                        stage.volume == volume,
                        stage.layers[0],
                    );
                }
            }
            button(
                p,
                t,
                if stage.close_up {
                    "Весь ходок"
                } else {
                    "Крупный план"
                },
                action(Motion::CloseUp),
                stage.close_up,
                stage.focus_foot.is_some() && stage.ready(),
            );
            spacer(p);
            for (overlay, label) in [(false, "Рядом"), (true, "Наложение")] {
                button(
                    p,
                    t,
                    label,
                    action(Motion::Overlay(overlay)),
                    stage.overlay == overlay,
                    true,
                );
            }
            for (i, label) in ["¾", "Сбоку", "Сверху"].into_iter().enumerate() {
                button(p, t, label, action(Motion::View(i)), false, true);
            }
        });
        if let Some(cameras) = stage.cameras {
            p.spawn(Node {
                width: percent(100),
                flex_grow: 1.,
                flex_basis: px(0),
                min_height: px(125),
                column_gap: px(7),
                ..default()
            })
            .with_children(|p| {
                if stage.overlay {
                    motion_pane(p, t, cameras[spatial::OVERLAY], spatial::OVERLAY, short);
                } else {
                    for (side, camera) in cameras.into_iter().take(2).enumerate() {
                        motion_pane(p, t, camera, side, short);
                    }
                }
            });
        }
        if !stage.message.is_empty() {
            text(
                p,
                t,
                &stage.message,
                14.,
                if stage.running {
                    theme::MUTED
                } else {
                    theme::AMBER
                },
            );
        }
        if let Some((first, last)) = stage.bounds() {
            p.spawn(Node {
                column_gap: px(7),
                ..default()
            })
            .with_children(|p| {
                for (side, ink) in spatial::COLORS.into_iter().enumerate() {
                    p.spawn((
                        Node {
                            flex_grow: 1.,
                            flex_basis: px(0),
                            ..box_node(2., 6.)
                        },
                        BackgroundColor(SURFACE),
                        BorderColor::all(GRID),
                    ))
                    .with_children(|p| {
                        let title = if side == 0 { "A" } else { "B" };
                        p.spawn(row()).with_children(|p| {
                            text(p, t, format!("{title} · {}", stage.labels[side]), 14., ink);
                            if t.spatial_versions[side].is_some()
                                || t.adjacent_motion_version(side, 1).is_some()
                            {
                                for (delta, label) in [(-1, "‹ Итерация"), (1, "Итерация ›")]
                                {
                                    button(
                                        p,
                                        t,
                                        label,
                                        Action::MotionVersion(side, delta),
                                        false,
                                        t.adjacent_motion_version(side, delta).is_some(),
                                    );
                                }
                            }
                        });
                        p.spawn((
                            Text::default(),
                            TextFont {
                                font_size: 12.0.into(),
                                ..t.font.clone()
                            },
                            TextColor(theme::TEXT),
                            spatial::LiveText::Attempt(side),
                            Pickable::IGNORE,
                        ));
                        p.spawn(row()).with_children(|p| {
                            for id in stage.legs(side) {
                                motion_foot(p, t, side, id);
                            }
                        });
                    });
                }
            });
            let deltas = stage.foot_deltas();
            let peak = deltas.iter().map(|&(_, delta)| delta).fold(0., f32::max);
            p.spawn(row()).with_children(|p| {
                p.spawn((
                    Text::default(),
                    TextFont {
                        font_size: 13.0.into(),
                        ..t.font.clone()
                    },
                    TextColor(spatial::DELTA),
                    spatial::LiveText::Delta,
                    Pickable::IGNORE,
                ));
                if !deltas.is_empty() {
                    spacer(p);
                    text(
                        p,
                        t,
                        format!("Пик по всем лапам {peak:.0} мм"),
                        12.,
                        theme::MUTED,
                    );
                    text(p, t, "События A", 12., spatial::COLORS[0]);
                    text(p, t, "События B", 12., spatial::COLORS[1]);
                }
            });
            p.spawn((
                Button,
                spatial::Timeline,
                bevy::ui::RelativeCursorPosition::default(),
                Node {
                    width: percent(100),
                    height: px(if short { 28 } else { 40 }),
                    flex_shrink: 0.,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(SURFACE),
            ))
            .with_children(|p| {
                let fraction = |tick| 100. * (tick - first) as f32 / (last - first).max(1) as f32;
                mark(p, 0., 69., percent(100), px(1), GRID);
                let width = (90. / (last - first + 1) as f32).clamp(0.22, 4.);
                if peak >= 0.5 {
                    for &(tick, delta) in deltas {
                        if delta >= 0.5 {
                            let height = (61. * delta / peak).max(2.);
                            mark(
                                p,
                                fraction(tick).min(100. - width),
                                69. - height,
                                percent(width),
                                percent(height),
                                spatial::DELTA.with_alpha(0.69),
                            );
                        }
                    }
                }
                for (side, color) in spatial::COLORS.into_iter().enumerate() {
                    for event in stage.events_for(side) {
                        mark(
                            p,
                            fraction(event).min(99.8),
                            74. + side as f32 * 14.,
                            px(2),
                            percent(8),
                            color.with_alpha(0.8),
                        );
                    }
                }
                if let Some(difference) = stage.difference() {
                    mark(
                        p,
                        fraction(difference).min(99.8),
                        5.,
                        px(2),
                        percent(90),
                        spatial::DELTA,
                    );
                }
                if stage.history {
                    for index in 0..spatial::HISTORY_COUNT {
                        p.spawn((
                            spatial::TimelineCursor::Previous(index),
                            Node {
                                position_type: PositionType::Absolute,
                                top: px(1),
                                height: px(7),
                                width: px(3),
                                display: Display::None,
                                ..default()
                            },
                            BackgroundColor(spatial::HISTORY_MARK),
                            Pickable::IGNORE,
                        ));
                    }
                }
                p.spawn((
                    spatial::TimelineCursor::Current,
                    Node {
                        position_type: PositionType::Absolute,
                        left: percent(fraction(stage.tick).min(99.8)),
                        top: px(1),
                        width: px(2),
                        height: percent(96),
                        ..default()
                    },
                    BackgroundColor(theme::CYAN),
                    Pickable::IGNORE,
                ));
            });
        }
        p.spawn(row()).with_children(|p| {
            let ready = stage.ready();
            button(
                p,
                t,
                "Пуск / пауза",
                action(Motion::Play),
                stage.playing,
                ready,
            );
            for speed in [1, 2, 4] {
                button(p, t, format!("{speed}×"), action(Motion::Speed(speed)), stage.speed == speed, ready);
            }
            button(p, t, "‹ Тик", action(Motion::Step(-1)), false, ready);
            button(p, t, "Тик ›", action(Motion::Step(1)), false, ready);
            button(
                p,
                t,
                "‹ Событие",
                action(Motion::Event(-1)),
                false,
                !stage.events().is_empty(),
            );
            button(
                p,
                t,
                "Событие ›",
                action(Motion::Event(1)),
                false,
                !stage.events().is_empty(),
            );
            if let Some(tick) = stage.difference() {
                button(
                    p,
                    t,
                    format!("К расхождению · {tick}"),
                    action(Motion::Difference),
                    false,
                    true,
                );
            }
            button(
                p,
                t,
                "История поз",
                action(Motion::History),
                stage.history,
                ready,
            );
            p.spawn((
                Text::default(),
                TextFont {
                    font_size: 13.0.into(),
                    ..t.font.clone()
                },
                TextColor(theme::CYAN),
                spatial::LiveText::Time,
                Pickable::IGNORE,
            ));
            spacer(p);
            if !short {
                text(p, t, "ПКМ — обзор · колесо — масштаб", 12., theme::MUTED);
            }
        });
        p.spawn(row()).with_children(|p| {
            text(p, t, "Зелёный — опора", 12., spatial::CONTACT);
            text(p, t, "Жёлтый — проверка опоры", 12., spatial::PENDING);
            text(
                p,
                t,
                "Красный — риск или потеря опоры",
                12.,
                theme::DANGER_TEXT,
            );
            text(p, t, "Яркая дуга — фаза переноса", 12., theme::MUTED);
            if stage.overlay && stage.displacement {
                text(
                    p,
                    t,
                    "Стрелка — смещение лапы из A в B",
                    12.,
                    spatial::DELTA,
                );
            }
            if stage.history {
                text(
                    p,
                    t,
                    "Зелёные отметки на шкале — прошлые позы",
                    12.,
                    spatial::HISTORY_MARK,
                );
            }
            text(
                p,
                t,
                "Нажмите лапу под сценой, чтобы выделить",
                12.,
                theme::MUTED,
            );
        });
    });
}

fn motion_pane(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    camera: Entity,
    slot: usize,
    short: bool,
) {
    let stage = &t.spatial;
    let overlay = slot == spatial::OVERLAY;
    let sides = if overlay { 0..2 } else { slot..slot + 1 };
    p.spawn((
        Node {
            flex_grow: 1.,
            flex_basis: px(0),
            min_width: px(0),
            border: UiRect::bottom(px(1)),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(GRID),
        bevy::ui::widget::ViewportNode::new(camera),
        spatial::Viewport(slot),
        bevy::ui::RelativeCursorPosition::default(),
    ))
    .with_children(|p| {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(9),
                top: px(8),
                min_height: px(23),
                align_items: AlignItems::Center,
                column_gap: px(7),
                padding: UiRect::axes(px(6), px(2)),
                ..default()
            },
            BackgroundColor(SURFACE.with_alpha(0.92)),
            bevy::ui::FocusPolicy::Pass,
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            for side in sides.clone() {
                text(p, t, ["A", "B"][side], 14., spatial::COLORS[side]);
            }
            if stage.close_up {
                if let Some(id) = stage.focus_foot {
                    text(
                        p,
                        t,
                        format!("Лапа {} · крупный план", id + 1),
                        12.,
                        theme::MUTED,
                    );
                }
            } else if overlay {
                if stage.layers[0] {
                    text(
                        p,
                        t,
                        "A сплошной · B штриховой · общие кости двухцветные",
                        12.,
                        theme::MUTED,
                    );
                }
            } else {
                text(
                    p,
                    t,
                    ["Проверяемая попытка", "Эталон"][slot],
                    12.,
                    theme::MUTED,
                );
            }
        });
        if stage.ready() {
            if stage.history {
                let ink = if overlay {
                    spatial::HISTORY_MARK
                } else {
                    spatial::COLORS[slot]
                };
                for index in 0..spatial::HISTORY_COUNT {
                    p.spawn((
                        spatial::HistoryTag { slot, index },
                        Node {
                            position_type: PositionType::Absolute,
                            display: Display::None,
                            min_height: px(17),
                            padding: UiRect::horizontal(px(4)),
                            border: UiRect::left(px(1)),
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BorderColor::all(ink.with_alpha(0.62)),
                        BackgroundColor(SURFACE.with_alpha(0.88)),
                        bevy::ui::FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            Text::default(),
                            TextFont {
                                font_size: 12.0.into(),
                                ..t.font.clone()
                            },
                            TextLayout::no_wrap(),
                            TextColor(ink),
                            Pickable::IGNORE,
                            spatial::LiveText::HistoryTime(index),
                        ));
                    });
                }
            }
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    right: px(9),
                    bottom: px(8),
                    align_items: AlignItems::End,
                    padding: UiRect::all(px(5)),
                    ..column(2.)
                },
                BackgroundColor(SURFACE.with_alpha(0.92)),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Text::default(),
                    TextFont {
                        font_size: 12.0.into(),
                        ..t.font.clone()
                    },
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    spatial::LiveText::Scale,
                    Pickable::IGNORE,
                ));
                p.spawn((
                    spatial::ScaleBar(slot),
                    Node {
                        height: px(6),
                        border: UiRect {
                            left: px(1),
                            right: px(1),
                            bottom: px(1),
                            ..default()
                        },
                        ..default()
                    },
                    BorderColor::all(theme::TEXT),
                    Pickable::IGNORE,
                ));
            });
            if stage.close_up {
                p.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(9),
                        bottom: px(8),
                        padding: UiRect::axes(px(5), px(3)),
                        ..column(2.)
                    },
                    BackgroundColor(SURFACE.with_alpha(0.92)),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    for side in sides {
                        p.spawn(row()).with_children(|p| {
                            if overlay {
                                text(p, t, ["A", "B"][side], 12., spatial::COLORS[side]);
                            }
                            p.spawn((
                                Text::default(),
                                TextFont {
                                    font_size: 12.0.into(),
                                    ..t.font.clone()
                                },
                                TextColor(theme::TEXT),
                                spatial::LiveText::FootDetail(side),
                                Pickable::IGNORE,
                            ));
                        });
                    }
                });
            } else if !short && stage.terrain && stage.has_terrain() {
                p.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: px(9),
                        top: px(8),
                        min_height: px(23),
                        align_items: AlignItems::Center,
                        padding: UiRect::horizontal(px(5)),
                        ..default()
                    },
                    BackgroundColor(SURFACE.with_alpha(0.92)),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    text(
                        p,
                        t,
                        if overlay {
                            "Рельеф A"
                        } else {
                            "Рельеф"
                        },
                        12.,
                        theme::MUTED,
                    );
                });
            }
        }
    });
}

fn motion_foot(p: &mut ChildSpawnerCommands, t: &Training, side: usize, id: usize) {
    let selected = t.spatial.focus_foot == Some(id);
    let fill = if selected { SELECTED } else { CONTROL };
    p.spawn((
        Button,
        Action::Spatial(Motion::FocusFoot(id)),
        ButtonColors {
            normal: fill,
            highlight: SELECTED,
        },
        Node {
            min_height: px(21),
            width: px(99),
            flex_shrink: 0.,
            padding: UiRect::horizontal(px(6)),
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(1)),
            ..default()
        },
        BackgroundColor(fill),
        BorderColor::all(if selected {
            spatial::COLORS[side]
        } else {
            GRID
        }),
    ))
    .with_children(|p| {
        p.spawn((
            Text::default(),
            TextFont {
                font_size: 12.0.into(),
                ..t.font.clone()
            },
            TextColor(theme::TEXT),
            TextLayout::no_wrap(),
            spatial::LiveText::Foot(side, id),
            Pickable::IGNORE,
        ));
    });
}

fn empty_workspace(p: &mut ChildSpawnerCommands, t: &Training) {
    text(p, t, "Метрики", 20., theme::TEXT);
    if t.repo.is_none() {
        text(
            p,
            t,
            "Точка запуска scripts/ml-lab.py недоступна. Укажите папку проекта через RTS_ML_REPO.",
            14.,
            theme::AMBER,
        );
    }
    text(p, t, "Здесь появятся результаты выбранного прогона.", 14., theme::MUTED);
}

fn workspace_overview(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    p.spawn(row()).with_children(|p| {
        let label = if t.reflection_check() {
            run_profile_label(REFLECTION_CHECK_PROFILE)
        } else if t.tactic_probe_run() {
            run_profile_label(super::TACTIC_PROBE_PROFILE)
        } else {
            t.trainer_for(&t.selected).map(|trainer| trainer_name(t, trainer)).unwrap_or("Прогон обучения")
        };
        text(p, t, label, 20., theme::TEXT);
        if let Some(manifest) = t.manifest_for(&t.selected) {
            text(
                p,
                t,
                manifest_stamp(&t.selected.path, manifest),
                12.,
                theme::MUTED,
            );
        }
        spacer(p);
        let folder = if t.watching_selected_campaign() { "Папка прогона" } else { "Папка" };
        button(p, t, folder, Action::Folder, false, true);
    });
    timeline(p, t, short);
    if let Some(error) = &t.selected.error {
        text(p, t, error, 14., theme::AMBER);
    }
    if let Some((status, message)) = &t.selected.status {
        if status == "failed" || status == "cancelled" {
            text(p, t, message, 14., theme::AMBER);
        }
    }
    if t.selected.status.is_none() && t.selected.caught_up {
        if let Some(exit) = t.child_exits.get(&t.selected.path) {
            text(
                p,
                t,
                format!("Python завершился до записи результата ({exit})."),
                14.,
                theme::AMBER,
            );
        }
    }
}

fn show_courses_tab(t: &Training) -> bool {
    t.trainer_for(&t.selected) == Some("walking") || !t.selected.courses.is_empty()
}

fn show_unseen_tab(t: &Training) -> bool {
    t.trainer_for(&t.selected) == Some("battle") || t.selected.stages.iter().any(|stage| stage.id == "seeded_verify")
}

fn workspace_tabs(p: &mut ChildSpawnerCommands, t: &Training) {
    if t.reflection_check() {
        p.spawn(row()).with_children(|p| {
            button(p, t, "Результаты", Action::Tab(Tab::Curves), t.tab != Tab::Reports, true);
            button(p, t, "Файлы", Action::Tab(Tab::Reports), t.tab == Tab::Reports, true);
        });
        return;
    }
    if t.tactic_probe_run() {
        let files = t.tab == Tab::Reports;
        p.spawn(row()).with_children(|p| {
            button(p, t, "Записи 3D", Action::Tab(Tab::Attempts), !files, true);
            button(p, t, "Файлы", Action::Tab(Tab::Reports), files, true);
        });
        return;
    }
    let attempts_open = matches!(t.tab, Tab::Attempts | Tab::Population | Tab::Matches | Tab::Comparison);
    p.spawn(row()).with_children(|p| {
        button(p, t, "Графики", Action::Tab(Tab::Curves), t.tab == Tab::Curves, true);
        if show_courses_tab(t) {
            button(p, t, "Трассы", Action::Tab(Tab::Courses), t.tab == Tab::Courses, true);
        }
        button(p, t, "Попытки", Action::Tab(Tab::Attempts), attempts_open, true);
        if show_unseen_tab(t) {
            button(p, t, "Новые арены", Action::Tab(Tab::Unseen), t.tab == Tab::Unseen, true);
        }
        button(p, t, "Файлы", Action::Tab(Tab::Reports), t.tab == Tab::Reports, true);
        if t.watching_selected_campaign() {
            button(p, t, "Кампания", Action::Tab(Tab::Campaign), t.tab == Tab::Campaign, true);
        }
    });
    if attempts_open {
        p.spawn(row()).with_children(|p| {
            for (tab, label) in [
                (Tab::Attempts, "Записи"),
                (Tab::Population, "Кандидаты"),
                (Tab::Matches, "Матчи"),
                (Tab::Comparison, "Сравнить A/B"),
            ] {
                button(p, t, label, Action::Tab(tab), t.tab == tab, true);
            }
        });
    }
}

fn workspace_tab_content(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    if t.reflection_check() && t.tab != Tab::Reports {
        reflection_results(p, t);
        return;
    }
    if t.tactic_probe_run() && t.tab != Tab::Reports {
        attempts(p, t);
        return;
    }
    match t.tab {
        Tab::Curves => curves(p, t, short),
        Tab::Courses => course_progress(p, t),
        Tab::Unseen => unseen_battles(p, t),
        Tab::Population => table(p, t, false, short),
        Tab::Matches => table(p, t, true, short),
        Tab::Comparison => compare(p, t, short),
        Tab::Attempts => attempts(p, t),
        Tab::Reports => reports(p, t, short),
        Tab::Campaign => campaign_details(p, t, true),
    }
}

const REFLECTION_AXES: [(&str, &str); 2] = [("original", "Исходная"), ("reflected", "Зеркальная")];
const REFLECTION_MOVES: [(&str, &str); 2] = [("left", "Обход влево"), ("right", "Обход вправо")];

struct ReflectionTotals {
    pairs: u32,
    finishes: [[u32; 3]; 2],
    model: Option<[u32; 2]>,
}

fn reflection_totals(run: &Run) -> Option<ReflectionTotals> {
    let stage = run.stages.iter().find(|stage| stage.id == "mirror_check" && stage.total > 0)?;
    let count = |key| {
        let &(step, value) = stage.series.get(key)?.last()?;
        (step == stage.total && value.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(&value))
            .then_some(value as u32)
    };
    let pairs = count("pairs")?;
    let finishes = [
        [count("original_rules")?, count("original_left")?, count("original_right")?],
        [count("reflected_rules")?, count("reflected_left")?, count("reflected_right")?],
    ];
    let model = count("original_model").zip(count("reflected_model"))
        .filter(|&(original, reflected)| original <= pairs && reflected <= pairs)
        .map(|(original, reflected)| [original, reflected]);
    (pairs > 0 && finishes.iter().flatten().all(|&value| value <= pairs))
        .then_some(ReflectionTotals { pairs, finishes, model })
}

#[derive(Default)]
struct ReflectionCase<'a> {
    title: &'a str,
    cells: [[Option<(usize, bool)>; 2]; 2],
    copies: [[usize; 2]; 2],
}

fn reflection_cases(t: &Training) -> BTreeMap<usize, ReflectionCase<'_>> {
    let mut cases = BTreeMap::<_, ReflectionCase<'_>>::new();
    for index in t.battle_samples(false) {
        let artifact = &t.selected.artifacts[index];
        if artifact.2 != "mirror_check" || artifact.4 != "walking-attempt" {
            continue;
        }
        let Some(attempt) = t.selected.attempts.get(&artifact.0) else { continue };
        let (Some(course), Some(title), Some(side), Some(action)) =
            (attempt.course, attempt.arena.as_deref(), attempt.side.as_deref(), attempt.candidate.as_deref())
        else { continue };
        let (Some(row), Some(column)) = (
            REFLECTION_AXES.iter().position(|&(id, _)| id == side),
            REFLECTION_MOVES.iter().position(|&(id, _)| id == action),
        ) else { continue };
        let case = cases.entry(course).or_insert_with(|| ReflectionCase { title, ..default() });
        case.copies[row][column] += 1;
        case.cells[row][column] = match (case.copies[row][column], attempt.outcome) {
            (1, Some(outcome @ (0 | 1))) if case.title == title => Some((index, outcome == 1)),
            _ => None,
        };
    }
    cases
}

fn reflection_results(p: &mut ChildSpawnerCommands, t: &Training) {
    if let Some(ReflectionTotals { pairs, finishes, model }) = reflection_totals(&t.selected) {
        heading(p, t, "Дошли до цели");
        text(p, t, format!("{pairs} условий в исходной и зеркальной версиях"), 13., theme::MUTED);
        for (index, ((_, title), [rules, left, right])) in REFLECTION_AXES.into_iter().zip(finishes).enumerate() {
            let mut line = format!("{title} · правила {rules} · влево {left} · вправо {right}");
            if let Some(model) = model {
                line.push_str(&format!(" · модель {}", model[index]));
            }
            text(p, t, line, 14., theme::TEXT);
        }
    }
    let cases = reflection_cases(t);
    if cases.is_empty() {
        attempts(p, t);
        return;
    }
    heading(p, t, "Попытки в 3D");
    text(p, t, "Выберите проход. В 3D кнопка «Опоры» показывает контакты и цели шагов.", 13., theme::MUTED);
    let rows = 2;
    let page = t.page.min(cases.len().saturating_sub(1) / rows);
    for case in cases.values().skip(page * rows).take(rows) {
        p.spawn((box_node(4., 7.), BackgroundColor(BACKGROUND))).with_children(|p| {
            text(p, t, case.title, 15., theme::TEXT);
            for ((_, orientation), results) in REFLECTION_AXES.into_iter().zip(case.cells) {
                p.spawn(row()).with_children(|p| {
                    p.spawn(Node { width: px(100), ..default() }).with_children(|p| {
                        text(p, t, orientation, 14., theme::TEXT);
                    });
                    for ((_, movement), result) in REFLECTION_MOVES.into_iter().zip(results) {
                        p.spawn(Node { width: px(196), ..column(0.) }).with_children(|p| {
                            if let Some((index, arrived)) = result {
                                let outcome = if arrived { "финиш" } else { "без финиша" };
                                button(p, t, format!("{movement} · {outcome}"), Action::BattleSample(index), false, t.replay_load.is_none());
                            } else {
                                text(p, t, format!("{movement} · без записи"), 13., theme::MUTED);
                            }
                        });
                    }
                });
            }
        });
    }
    if cases.len() > rows {
        paging_at(p, t, cases.len(), rows, page);
    }
}

struct UnseenResults<'a, const N: usize> {
    results: [Option<&'a Match>; N],
    counts: [usize; N],
}

type UnseenCases<'a, const N: usize> = BTreeMap<(&'a str, &'a str), UnseenResults<'a, N>>;

fn unseen_cases<'a, const N: usize>(generation: &'a Generation, roles: [&str; N]) -> UnseenCases<'a, N> {
    let mut cases = UnseenCases::new();
    for record in generation.matches.iter().filter(|record| record.split == "HOLDOUT_UNSEEN" && record.opponent == "Rules") {
        let Some(column) = roles.iter().position(|role| *role == record.id) else { continue };
        let case = cases.entry((record.arena.as_str(), record.side.as_str())).or_insert_with(|| UnseenResults {
            results: [None; N],
            counts: [0; N],
        });
        case.counts[column] += 1;
        case.results[column] = (case.counts[column] == 1 && record.score.is_finite()
            && (-1..=1).contains(&record.outcome)
            && !record.details.as_ref().is_some_and(|detail| detail.failed)).then_some(record);
    }
    cases
}

fn unseen_pairs<'a>(generation: &'a Generation, reference: &str) -> UnseenCases<'a, 2> {
    unseen_cases(generation, [reference, "candidate"])
}

pub(super) fn unseen_case_name(arena: &str, side: &str) -> String {
    let mut parts = arena.rsplitn(3, '_');
    let setup = parts.next().and_then(|part| part.parse::<u16>().ok());
    let seed = parts.next().and_then(|part| part.parse::<u64>().ok());
    if let (Some(seed), Some(setup), Some(_)) = (seed, setup, parts.next()) {
        format!("{} · {seed}/{} · {}", arena_name(arena), u32::from(setup) + 1, arena_name(side))
    } else {
        format!("{} · {}", arena_name(arena), arena_name(side))
    }
}

fn unseen_pair_caption(generation: &Generation, complete: usize) -> String {
    // Older PPO journals put the number of fights in generation.expected.
    let expected = generation.planned_matches
        .filter(|&fights| fights > 0 && fights % 2 == 0)
        .map_or(generation.expected, |fights| fights / 2);
    if expected > 0 && expected >= complete {
        format!("Одинаковые условия · {complete} из {expected} пар")
    } else {
        format!("Проверено пар · {complete}")
    }
}

fn unseen_battles(p: &mut ChildSpawnerCommands, t: &Training) {
    let Some(generation) = t.selected.generations.get(&("seeded_verify".into(), 0)) else {
        let status = if t.selected.status.is_none() {
            "После отбора модели здесь появится сравнение на новых аренах."
        } else {
            "В журнале этого прогона нет парной проверки на новых аренах."
        };
        text(p, t, status, 14., theme::MUTED);
        return;
    };
    if t.forecast_breadth_training() {
        unseen_forecasts(p, t, generation);
        return;
    }
    let reference = t.unseen_reference();
    let contact = t.contact_check();
    let roles = [reference, ("candidate", if contact { "С заменой приказа" } else { "Обученная модель" })];
    let pairs = unseen_pairs(generation, reference.0);
    let mut summary = [[0usize; 3]; 2];
    let mut scores = [0.; 2];
    let mut relative = [0usize; 3];
    let mut complete = 0;
    for pair in pairs.values() {
        if let [Some(a), Some(b)] = pair.results {
            complete += 1;
            relative[(1 + (a.outcome - b.outcome).signum()) as usize] += 1;
            for (column, result) in [a, b].into_iter().enumerate() {
                summary[column][(1 - result.outcome) as usize] += 1;
                scores[column] += result.score;
            }
        }
    }
    heading(p, t, unseen_pair_caption(generation, complete));
    let description = if contact {
        "Две записи одного боя сразу после решения. Соперник и момент сравнения совпадают."
    } else {
        "Бой против одних и тех же правил за обе стороны. Арены взяты из отдельного набора."
    };
    text(p, t, description, 13., theme::MUTED);
    if complete > 0 {
        for (column, (_, label)) in roles.into_iter().enumerate() {
            let [wins, draws, losses] = summary[column];
            let mean = scores[column] / complete as f64;
            text(p, t, format!("{label} · победы {wins} · ничьи {draws} · поражения {losses} · средний балл {mean:+.1}"),
                 14., [theme::TEXT, theme::CYAN][column]);
        }
        let [better, tied, worse] = relative;
        let outcome_label = if contact { "Исходы с заменой" } else { "Исходы модели" };
        text(p, t, format!("{outcome_label} · лучше {better} · такие же {tied} · хуже {worse}"),
             13., theme::MUTED);
    }
    let rows = 4;
    let offset = t.page.min(pairs.len().saturating_sub(1) / rows) * rows;
    for ((arena, side), pair) in pairs.iter().skip(offset).take(rows) {
        p.spawn((box_node(3., 6.), BackgroundColor(BACKGROUND))).with_children(|p| {
            p.spawn(row()).with_children(|p| {
                text(p, t, unseen_case_name(arena, side), 14., theme::TEXT);
                if let [Some(baseline), Some(candidate)] = pair.results {
                    use std::cmp::Ordering;
                    let (result, color) = match candidate.outcome.cmp(&baseline.outcome) {
                        Ordering::Greater => ("Исход лучше", theme::CYAN),
                        Ordering::Equal => ("Исход такой же", theme::MUTED),
                        Ordering::Less => ("Исход хуже", theme::DANGER_TEXT),
                    };
                    spacer(p);
                    text(p, t, result, 13., color);
                }
            });
            p.spawn(row()).with_children(|p| {
                for (column, (role, title)) in roles.into_iter().enumerate() {
                    p.spawn(Node { flex_basis: px(0.), flex_grow: 1., min_width: px(0.), ..row() })
                        .with_children(|p| {
                            let Some(record) = pair.results[column] else {
                                let status = if t.selected.status.is_none() && pair.counts[column] == 0 { "жду результат" } else { "нет замера" };
                                text(p, t, format!("{title} · {status}"), 13., theme::MUTED);
                                return;
                            };
                            let (outcome, color) = match_outcome(record);
                            let title = match role {
                                "rules" => "Правила",
                                "stock" if contact => "Без смены",
                                "stock" => "Текущая",
                                "candidate" if contact => "С заменой",
                                _ => "Обученная",
                            };
                            text(p, t, format!("{title} · {outcome} {:+.1}", record.score), 13., color);
                            if let Some(index) = t.unseen_replay(role, arena, side) {
                                spacer(p);
                                button(p, t, "3D", Action::BattleSample(index), false, true);
                            }
                        });
                }
            });
        });
    }
    paging(p, t, pairs.len(), rows);
}

pub(super) const FORECAST_MODES: [(&str, &str); 4] = [
    ("stock", "До двух"),
    ("wide", "До четырёх"),
    ("confidence", "По уверенности"),
    ("candidate", "Модель"),
];

#[derive(Clone, Copy)]
struct ForecastTotal {
    half_points: usize,
    ticks: Option<u64>,
}

fn format_half_points(half_points: u64) -> String {
    if half_points % 2 == 0 {
        (half_points / 2).to_string()
    } else {
        format!("{},5", half_points / 2)
    }
}

fn forecast_totals(cases: &UnseenCases<'_, 4>) -> (usize, [ForecastTotal; 4]) {
    let mut totals = [ForecastTotal { half_points: 0, ticks: Some(0) }; 4];
    let mut complete = 0;
    for case in cases.values() {
        let [Some(a), Some(b), Some(c), Some(d)] = case.results else { continue };
        complete += 1;
        for (total, record) in totals.iter_mut().zip([a, b, c, d]) {
            total.half_points += (record.outcome + 1) as usize;
            total.ticks = total.ticks.zip(record.forecast)
                .map(|(ticks, forecast)| ticks + u64::from(forecast.ticks));
        }
    }
    (complete, totals)
}

fn unseen_forecasts(p: &mut ChildSpawnerCommands, t: &Training, generation: &Generation) {
    let cases = unseen_cases(generation, FORECAST_MODES.map(|(role, _)| role));
    let (complete, totals) = forecast_totals(&cases);
    heading(p, t, "Режимы прогноза в одинаковых боях");
    if complete == 0 {
        let status = if t.selected.status.is_none() {
            "Сравнение появится, когда все четыре режима завершат первый бой."
        } else {
            "В журнале нет боя с результатами всех четырёх режимов."
        };
        text(p, t, status, 13., theme::MUTED);
    } else {
        text(p, t, format!("{complete} сценариев с четырьмя результатами · победа 1, ничья ½"),
            13., theme::MUTED);
        p.spawn((box_node(2., 6.), BackgroundColor(BACKGROUND))).with_children(|p| {
            for (index, ((_, label), total)) in FORECAST_MODES.into_iter().zip(totals).enumerate() {
                let points = format_half_points(total.half_points as u64);
                let ticks = total.ticks.map_or_else(|| "—".into(), |ticks| ticks.to_string());
                let color = if index == 3 { theme::CYAN } else { theme::TEXT };
                p.spawn(row()).with_children(|p| {
                    for (width, caption) in [(150., label.to_owned()), (96., format!("{points} очк.")),
                                             (130., format!("{ticks} тиков прогноза"))] {
                        p.spawn(Node { width: px(width), ..default() })
                            .with_children(|p| text(p, t, caption, 13., color));
                    }
                });
            }
        });
    }
    let rows = 3;
    let offset = t.page.min(cases.len().saturating_sub(1) / rows) * rows;
    for ((arena, side), case) in cases.iter().skip(offset).take(rows) {
        p.spawn((box_node(3., 6.), BackgroundColor(BACKGROUND))).with_children(|p| {
            text(p, t, unseen_case_name(arena, side), 14., theme::TEXT);
            p.spawn(Node { flex_wrap: FlexWrap::NoWrap, align_items: AlignItems::Start, ..row() }).with_children(|p| {
                for (index, (role, title)) in FORECAST_MODES.into_iter().enumerate() {
                    p.spawn(Node { flex_basis: px(0.), flex_grow: 1., ..column(2.) })
                        .with_children(|p| {
                            text(p, t, title, 13., if role == "candidate" { theme::CYAN } else { theme::MUTED });
                            let Some(record) = case.results[index] else {
                                let status = if t.selected.status.is_none() && case.counts[index] == 0 {
                                    "Жду результат"
                                } else {
                                    "Нет замера"
                                };
                                text(p, t, status, 13., theme::MUTED);
                                return;
                            };
                            let (outcome, color) = match_outcome(record);
                            text(p, t, outcome, 13., color);
                            if let Some(work) = record.forecast {
                                text(p, t, format!("Веток {} · тиков {}", work.branches, work.ticks), 12., theme::MUTED);
                            }
                            if let Some(index) = t.unseen_replay(role, arena, side) {
                                button(p, t, "Запись 3D", Action::BattleSample(index), false, t.replay_load.is_none());
                            }
                        });
                }
            });
        });
    }
    paging(p, t, cases.len(), rows);
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CourseSet {
    Training,
    Holdout,
    Mobility,
}

impl CourseSet {
    fn title(self) -> &'static str {
        match self {
            Self::Training => "Тренировочные",
            Self::Holdout => "Незнакомые",
            Self::Mobility => "Проверка подвижности",
        }
    }
}

struct CourseChoice<'a> {
    label: &'a str,
    set: CourseSet,
}

impl<'a> CourseChoice<'a> {
    fn terrain_and_variant(&self) -> (&'a str, &'a str) {
        if self.set != CourseSet::Mobility {
            if let Some((terrain, variant)) = self.label.split_once(" · ") {
                if !terrain.is_empty() && !variant.is_empty() {
                    return (terrain, variant);
                }
            }
        }
        ("", self.label)
    }
}

fn course_picker(
    p: &mut ChildSpawnerCommands, t: &Training, choices: &BTreeMap<usize, CourseChoice<'_>>,
    recordings: &BTreeSet<usize>, selected_id: usize, recordings_only: bool,
) {
    let visible = |id: usize| !recordings_only || recordings.contains(&id);
    if choices.keys().any(|id| !recordings.contains(id)) {
        if let Some(&first_recorded) = choices.keys().find(|id| recordings.contains(*id)) {
            p.spawn(row()).with_children(|p| {
                button(p, t, "Все трассы", Action::CourseRecordings(None), !recordings_only, true);
                let recorded_id = if recordings.contains(&selected_id) { selected_id } else { first_recorded };
                button(p, t, "С записями 3D", Action::CourseRecordings(Some(recorded_id)), recordings_only, true);
            });
        }
    }

    let set = choices[&selected_id].set;
    let terrain = choices[&selected_id].terrain_and_variant().0;
    let mut sets = BTreeMap::new();
    let mut terrains = BTreeMap::<&str, Vec<(usize, &str)>>::new();
    for (&id, choice) in choices.iter().filter(|(id, _)| visible(**id)) {
        sets.entry(choice.set).or_insert(id);
        if choice.set == set {
            let (terrain, label) = choice.terrain_and_variant();
            terrains.entry(terrain).or_default().push((id, label));
        }
    }
    if sets.len() > 1 {
        p.spawn(row()).with_children(|p| {
            for (category, first) in sets {
                button(p, t, category.title(), Action::Course(first), category == set, true);
            }
        });
    }
    if terrains.len() > 1 {
        let groups: Vec<_> = terrains.iter().map(|(&name, entries)| (name, entries[0].0)).collect();
        let selected = groups.iter().position(|(name, _)| *name == terrain).unwrap_or_default();
        let range = course_page_range(selected, groups.len(), 8);
        p.spawn(row()).with_children(|p| {
            text(p, t, "Местность", 13., theme::MUTED);
            for &(name, first) in &groups[range.clone()] {
                let title = if name.is_empty() { "Другие" } else { name };
                button(p, t, title, Action::Course(first), name == terrain, true);
            }
        });
        course_pager(p, t, groups.iter().map(|&(_, id)| id), range, 8);
    }
    let variants = &terrains[terrain];
    let selected = variants.iter().position(|(id, _)| *id == selected_id).unwrap_or_default();
    let range = course_page_range(selected, variants.len(), 6);
    p.spawn(row()).with_children(|p| {
        for &(id, label) in &variants[range.clone()] {
            let label = if recordings.contains(&id) { format!("{label} · 3D") } else { label.to_owned() };
            button(p, t, label, Action::Course(id), id == selected_id, true);
        }
    });
    course_pager(p, t, variants.iter().map(|&(id, _)| id), range, 6);
}

fn course_page_range(selected: usize, count: usize, size: usize) -> Range<usize> {
    let start = selected / size * size;
    start..(start + size).min(count)
}

fn course_pager(
    p: &mut ChildSpawnerCommands, t: &Training, ids: impl ExactSizeIterator<Item = usize> + Clone,
    range: Range<usize>, size: usize,
) {
    let pages = ids.len().div_ceil(size);
    if pages < 2 {
        return;
    }
    let previous = ids.clone().nth(range.start.saturating_sub(size));
    let next = ids.clone().nth(range.end);
    let selected = ids.clone().nth(range.start).unwrap_or_default();
    p.spawn(row()).with_children(|p| {
        button(p, t, "‹", Action::Course(previous.unwrap_or(selected)), false, range.start > 0);
        text(p, t, format!("{} / {pages}", range.start / size + 1), 12., theme::MUTED);
        button(p, t, "›", Action::Course(next.unwrap_or(selected)), false, next.is_some());
    });
}

fn course_progress(p: &mut ChildSpawnerCommands, t: &Training) {
    let courses = &t.selected.courses;
    let mut choices: BTreeMap<_, _> = courses.iter().map(|(&id, course)| (id, CourseChoice {
        label: course.label.trim_start_matches("Проверка · "),
        set: if course.holdout { CourseSet::Holdout } else { CourseSet::Training },
    })).collect();
    let mut recordings = BTreeSet::new();
    for index in t.battle_samples(false) {
        let artifact = &t.selected.artifacts[index];
        let Some(attempt) = t.selected.attempts.get(&artifact.0) else { continue };
        let Some(id) = attempt.course else { continue };
        match artifact.4.as_str() {
            "walking-attempt" | "walking-check" => {
                recordings.insert(id);
            }
            _ => continue,
        }
        if attempt.split.as_deref() == Some("MOBILITY_CHECK") && attempt.candidate.as_deref() == Some("rules") {
            if let Some((_, label)) = artifact.1.split_once(" · ") {
                choices.insert(id, CourseChoice { label, set: CourseSet::Mobility });
            }
        }
    }
    let recordings_only = t.course_recordings_only && choices.keys().any(|id| recordings.contains(id));
    let selected = choices.iter().filter(|(id, _)| !recordings_only || recordings.contains(id));
    let Some((&course_id, course_choice)) = selected.clone().find(|(id, _)| t.course.as_ref() == Some(id))
        .or_else(|| selected.clone().find(|(_, choice)| choice.set != CourseSet::Mobility))
        .or_else(|| selected.into_iter().next()) else {
        let configured = t.manifest_for(&t.selected).and_then(|manifest| manifest.parameters.engine_courses);
        let message = match configured {
            Some(false) => "Чтобы видеть баллы по трассам, включите «Зачётные трассы в 3D» перед запуском.",
            _ if t.selected.status.is_some() => "В журнале этого прогона нет баллов по трассам.",
            _ => "Первые баллы по трассам появятся после замера стартовой модели.",
        };
        text(p, t, message, 14., theme::MUTED);
        return;
    };
    if let Some(comparison) = &t.selected.course_comparison {
        let count = comparison.courses.len();
        let [rules, model, reference] = comparison.finishes();
        p.spawn((box_node(5., 8.), BackgroundColor(SURFACE))).with_children(|p| {
            heading(p, t, "Дошли до цели");
            text(p, t, "Одинаковые трассы и стартовые условия", 13., theme::MUTED);
            p.spawn(row()).with_children(|p| {
                for (title, finishes) in [
                    ("Обычные правила", rules),
                    ("Обученная модель", model),
                    (comparison.reference.as_str(), reference),
                ] {
                    p.spawn((Node { flex_basis: px(0.), flex_grow: 1., ..box_node(2., 7.) }, BackgroundColor(BACKGROUND)))
                        .with_children(|p| {
                            text(p, t, title, 13., theme::TEXT);
                            text(p, t, format!("{finishes}/{count}"), 20., theme::CYAN);
                        });
                }
            });
        });
    }
    course_picker(p, t, &choices, &recordings, course_id, recordings_only);
    if let Some(comparison) = &t.selected.course_comparison {
        if let Some(case) = comparison.courses.get(&course_id) {
            compared_course(p, t, course_id, course_choice.label, &comparison.reference, case);
            return;
        }
    }
    if course_choice.set == CourseSet::Mobility {
        p.spawn((box_node(8., 10.), BackgroundColor(SURFACE), BorderColor::all(theme::FRAME)))
            .with_children(|p| {
                text(p, t, course_choice.label, 17., theme::TEXT);
                text(p, t, "Для перестановки опор нужны хотя бы две ноги. У Ходка осталась одна.", 14., theme::MUTED);
                let rules = t.course_check(course_id, "rules");
                let candidate = t.course_check(course_id, "candidate");
                course_checks(p, t, rules, candidate, None);
                if candidate.is_none() && t.selected.status.is_none() {
                    text(p, t, "Жду вторую запись проверки.", 13., theme::MUTED);
                }
                text(p, t, "Итоговый балл модели считают по зачётным трассам.", 13., theme::MUTED);
            });
        return;
    }
    let course = &courses[&course_id];
    let rules = t.course_check(course_id, "rules");
    let candidate = t.course_check(course_id, "candidate");
    let start_recording = t.course_check(course_id, "start");
    let has_check_recording = rules.is_some() || candidate.is_some() || start_recording.is_some();
    let follow_recording = recordings_only && !has_check_recording;
    let (&step, point) = t.course_point.and_then(|step| course.points.get_key_value(&step))
        .or_else(|| follow_recording.then(|| course.points.iter().rev()
            .find(|(_, point)| t.course_replay(course_id, &point.weights).is_some())).flatten())
        .or_else(|| course.points.last_key_value())
        .expect("course has a point");
    let reinforcement = t.selected.stages.iter().any(|stage| matches!(stage.id.as_str(), "rl_walk" | "rl_verify"));
    let start = course.points.get(&0);
    let span = courses.values().filter_map(|course| course.points.last_key_value())
        .map(|(&step, point)| if point.is_final { step.saturating_sub(1) } else { step })
        .max().unwrap_or_default();
    p.spawn((box_node(8., 10.), BackgroundColor(SURFACE), BorderColor::all(theme::FRAME)))
        .with_children(|p| {
            text(p, t, course_choice.label, 17., theme::TEXT);
            if has_check_recording {
                heading(p, t, if start_recording.is_some() { "Сравнение проходов" } else { "Итоговая проверка" });
                course_checks(p, t, rules, candidate, start_recording);
                heading(p, t, if reinforcement { "Награда за проход" } else { "Баллы по поколениям" });
            }
            let caption = if point.is_final {
                "Итог".to_owned()
            } else if step == 0 {
                if reinforcement { "Обычные правила" } else { "Старт эволюции" }.to_owned()
            } else {
                format!("Поколение {step}")
            };
            p.spawn(row()).with_children(|p| {
                text(p, t, format!("{caption} · {:.3} балла", point.score), 15., theme::CYAN);
                if step != 0 {
                    if let Some(start) = start {
                        let delta = point.score - start.score;
                        let difference = if reinforcement {
                            if delta.abs() < 0.0005 {
                                "Как по правилам".to_owned()
                            } else {
                                format!("{delta:+.3} к правилам")
                            }
                        } else if delta.abs() < 0.0005 {
                            "Как на старте".to_owned()
                        } else {
                            format!("{delta:+.3} от старта")
                        };
                        text(p, t, difference, 13., theme::TEXT);
                    }
                }
            });
            course_plot(p, t, course_id, course, span, step);
            let previous = course.points.range(..step).next_back().map(|(&step, _)| step);
            let next = course.points.range((std::ops::Bound::Excluded(step), std::ops::Bound::Unbounded))
                .next().map(|(&step, _)| step);
            p.spawn(row()).with_children(|p| {
                button(p, t, "Предыдущий замер", Action::CoursePoint(previous), false, previous.is_some());
                button(p, t, "Следующий замер", Action::CoursePoint(next), false, next.is_some());
                let latest = if follow_recording { "Последняя запись" } else { "Последний" };
                button(p, t, latest, Action::CoursePoint(None), t.course_point.is_none(), t.course_point.is_some());
                spacer(p);
                if (!point.is_final || !has_check_recording) && (step != 0 || start_recording.is_none()) {
                    if let Some(index) = t.course_replay(course_id, &point.weights) {
                        button(p, t, "Смотреть в 3D", Action::BattleSample(index), false, true);
                    } else {
                        text(p, t, "Для этого замера нет записи 3D", 13., theme::MUTED);
                    }
                }
            });
            let explanation = if reinforcement {
                "Обычные правила и модель проверены на одной трассе."
            } else if course.holdout {
                "Эти трассы проверяют перенос на новые препятствия. Точки есть только в поколениях с замером."
            } else {
                "Баллы модели, которую выбрало обучение. Выше — лучше."
            };
            text(p, t, explanation, 13., theme::MUTED);
        });
}

fn compared_course(p: &mut ChildSpawnerCommands, t: &Training, course: usize, title: &str,
                   reference: &str, comparison: &super::data::ComparedCourse) {
    p.spawn((box_node(6., 10.), BackgroundColor(SURFACE), BorderColor::all(theme::FRAME)))
        .with_children(|p| {
            text(p, t, title, 17., theme::TEXT);
            p.spawn(row()).with_children(|p| {
                for ((role, name), outcome) in [
                    ("rules", "Обычные правила"), ("candidate", "Обученная модель"), ("reference", reference),
                ].into_iter().zip(comparison.outcomes()) {
                    p.spawn((Node { flex_basis: px(0.), flex_grow: 1., ..box_node(4., 7.) }, BackgroundColor(BACKGROUND)))
                        .with_children(|p| {
                            text(p, t, name, 13., theme::TEXT);
                            let (caption, color) = if outcome.arrived { ("Финиш", GREEN) } else { ("Без финиша", theme::AMBER) };
                            text(p, t, caption, 14., color);
                            text(p, t, format!("{:+.2} балла", outcome.score), 12., theme::MUTED);
                            if let Some((index, _)) = t.course_check(course, role)
                                .filter(|(_, attempt)| attempt.split.as_deref() == Some("HOLDOUT")
                                    && attempt.outcome == Some(i8::from(outcome.arrived))
                                    && attempt.score == Some(outcome.score))
                            {
                                button(p, t, "Смотреть 3D", Action::BattleSample(index), false, t.replay_load.is_none());
                            } else {
                                p.spawn(Node { min_height: px(26), align_items: AlignItems::Center, ..default() })
                                    .with_children(|p| text(p, t, "Без записи 3D", 12., theme::MUTED));
                            }
                        });
                }
            });
        });
}

fn course_checks(p: &mut ChildSpawnerCommands, t: &Training,
                 rules: Option<(usize, &super::data::AttemptMetadata)>,
                 candidate: Option<(usize, &super::data::AttemptMetadata)>,
                 start: Option<(usize, &super::data::AttemptMetadata)>) {
    p.spawn(row()).with_children(|p| {
        let rules = rules.map(|(index, meta)| (index, meta, "Обычные правила"));
        let comparisons = if start.is_some() {
            [candidate.map(|(index, meta)| (index, meta, "Итоговая модель")), rules]
        } else {
            [rules, candidate.map(|(index, meta)| (index, meta, "Обученная модель"))]
        };
        for (index, attempt, title) in start.map(|(index, attempt)| (index, attempt, "Начало отбора"))
            .into_iter().chain(comparisons.into_iter().flatten())
        {
            p.spawn((Node { flex_basis: px(0.), flex_grow: 1., ..box_node(4., 7.) }, BackgroundColor(BACKGROUND)))
                .with_children(|p| {
                    text(p, t, title, 14., theme::TEXT);
                    p.spawn(row()).with_children(|p| {
                        if let Some(score) = attempt.score {
                            let (outcome, color) = if attempt.outcome == Some(1) {
                                ("Финиш", GREEN)
                            } else {
                                ("Без финиша", theme::AMBER)
                            };
                            let result = if attempt.split.as_deref() == Some("MOBILITY_CHECK") {
                                outcome.to_owned()
                            } else {
                                format!("{outcome} · {score:.1}")
                            };
                            text(p, t, result, 13., color);
                        }
                        spacer(p);
                        button(p, t, "3D", Action::BattleSample(index), false, true);
                    });
                });
        }
    });
}

fn course_plot(p: &mut ChildSpawnerCommands, t: &Training, id: usize, course: &CourseSeries, span: u32, selected: u32) {
    let (lo, hi) = course.points.values().map(|point| point.score)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), score| (lo.min(score), hi.max(score)));
    let padding = (0.12 * (hi - lo)).max(1.);
    let position = |step, score: f64| {
        let y = 8. + 80. * ((hi + padding - score) / (hi - lo + 2. * padding)) as f32;
        Vec2::new(course_x(step, span), y)
    };
    p.spawn(row()).with_children(|p| {
        p.spawn(Node { height: px(112), width: px(50), justify_content: JustifyContent::SpaceBetween, ..column(0.) })
            .with_children(|p| {
                text(p, t, format!("{:.1}", hi + padding), 12., theme::MUTED);
                text(p, t, format!("{:.1}", lo - padding), 12., theme::MUTED);
            });
        p.spawn((Node { flex_grow: 1., height: px(112), ..default() }, BackgroundColor(BACKGROUND)))
            .with_children(|p| {
                for y in [8., 48., 88.] {
                    mark(p, 0., y, percent(100.), px(1.), GRID);
                }
                let mut previous: Option<(u32, Vec2)> = None;
                let stride = course.points.len().div_ceil(96);
                let mut steps = Vec::new();
                for (index, (&step, point)) in course.points.iter().enumerate() {
                    if index % stride != 0 && step != selected && index + 1 != course.points.len() {
                        continue;
                    }
                    steps.push(step);
                    let pos = position(step, point.score);
                    if let Some((before, from)) = previous {
                        if !point.is_final && step == before + 1 {
                            segment(p, from, pos, theme::CYAN);
                        }
                    }
                    let ink = if point.is_final { GREEN } else { theme::CYAN };
                    if step == selected {
                        mark(p, pos.x, 0., px(1.), percent(100.), theme::AMBER);
                    }
                    let size = if stride > 1 { 3. } else { 5. };
                    mark(p, pos.x, pos.y, px(size), px(size), ink);
                    previous = Some((step, pos));
                }
                plot_target(p, Plot { target: PlotTarget::Course(id), span, steps });
            });
    });
    p.spawn(row()).with_children(|p| {
        text(p, t, "Старт", 12., theme::MUTED);
        spacer(p);
        if span > 0 {
            text(p, t, format!("Поколения 1–{span}"), 12., theme::MUTED);
            spacer(p);
        }
        if course.points.values().any(|point| point.is_final) {
            text(p, t, "Итог", 12., GREEN);
        }
    });
}

fn attempts(p: &mut ChildSpawnerCommands, t: &Training) {
    let has_probes = (t.tactic_probe_run() || t.selected.stages.iter().any(|stage| stage.id == "battle_probes"))
        && tactic_probes(p, t);
    if t.tactic_probe_run() && has_probes {
        return;
    }
    let episodes: Vec<_> = t
        .battle_samples(false)
        .chain(t.battle_samples(true))
        .filter(|&index| !has_probes || t.selected.artifacts[index].2 != "battle_probes")
        .collect();
    if episodes.is_empty() {
        text(p, t, "Записи попыток ещё не появились", 14., theme::MUTED);
        return;
    }
    let rows = 8;
    let page = t.page.min(episodes.len().saturating_sub(1) / rows);
    for &index in episodes.iter().rev().skip(page * rows).take(rows) {
        let artifact = &t.selected.artifacts[index];
        let metadata = t.selected.attempts.get(&artifact.0);
        let walking = matches!(artifact.4.as_str(), "walking-attempt" | "walking-check");
        let label = attempt_label(&artifact.1, metadata.and_then(|m| m.score), walking);
        p.spawn(row()).with_children(|p| {
            button(p, t, clean_watch_label(&label), Action::BattleSample(index), false, true);
            if let Some(attempt) = metadata {
                if let Some(candidate) = &attempt.candidate {
                    if artifact.4 != "walking-check" && !artifact.1.contains(candidate) {
                        text(p, t, candidate, 12., theme::MUTED);
                    }
                }
                if attempt.split.as_deref() == Some("MOBILITY_CHECK") {
                    text(p, t, "Проверка подвижности", 12., theme::MUTED);
                } else if let Some(score) = attempt.score {
                    let digits = if walking { 3 } else { 1 };
                    text(p, t, format!("{score:.digits$}"), 12., theme::MUTED);
                }
                if let Some(weights) = attempt.weights.as_deref().and_then(|value| value.strip_prefix("sha256:")) {
                    if let Some(prefix) = weights.get(..8) {
                        text(p, t, format!("версия {prefix}"), 12., theme::MUTED);
                    }
                }
            }
        });
    }
    paging_at(p, t, episodes.len(), rows, page);
}

fn tactic_probes(p: &mut ChildSpawnerCommands, t: &Training) -> bool {
    let pairs = t.battle_samples(false).filter_map(|index| {
        let probe = t.battle_sample(index, false)?;
        if probe.rules_control {
            return None;
        }
        Some((index, t.probe_counterpart(&probe)?))
    }).collect::<Vec<_>>();
    if pairs.is_empty() {
        return false;
    }
    for (probe, rules) in pairs {
        heading(p, t, &t.selected.artifacts[probe].1);
        p.spawn(row()).with_children(|p| {
            for (index, role) in [(rules, "Правила"), (probe, "Проба")] {
                let metadata = &t.selected.attempts[&t.selected.artifacts[index].0];
                let outcome = match metadata.outcome {
                    Some(1) => "победа",
                    Some(0) => "ничья",
                    Some(-1) => "поражение",
                    _ => "",
                };
                let mut label = if outcome.is_empty() { role.to_owned() } else { format!("{role} · {outcome}") };
                if let Some(score) = metadata.score {
                    label.push_str(&format!(" · {score:+.1}"));
                }
                button(p, t, &label, Action::BattleSample(index), false, t.replay_load.is_none());
            }
        });
    }
    true
}

fn compare(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    if let Some(source) = &t.comparison.source {
        compare_match(p, t, source);
        return;
    }
    let a = t
        .manifest_for(&t.selected)
        .map(|manifest| (t.selected.path.as_path(), manifest));
    let b = t
        .pinned
        .as_ref()
        .filter(|run| run.path != t.selected.path)
        .and_then(|run| {
            t.manifest_for(run)
                .map(|manifest| (run.path.as_path(), manifest))
        });
    let eligible = a.zip(b).filter(|(a, b)| a.1.trainer == b.1.trainer);
    p.spawn(row()).with_children(|p| {
        heading(p, t, "Проверочные сценарии");
        spacer(p);
        if eligible.is_none() {
            let pinned = t.pinned.as_ref().is_some_and(|run| run.path == t.selected.path);
            button(
                p,
                t,
                if pinned { "Снять B" } else { "Сохранить прогон как B" },
                Action::Pin,
                pinned,
                a.is_some(),
            );
        }
        button(
            p,
            t,
            if t.comparison.picker {
                "К сравнению"
            } else {
                "Выбрать B"
            },
            Action::ComparePicker(!t.comparison.picker),
            t.comparison.picker,
            eligible.is_some(),
        );
        if eligible.is_some() && !t.comparison.picker {
            button(p, t, "Поменять A и B", Action::CompareSwap, false, true);
        }
    });
    if t.comparison.picker || eligible.is_none() {
        compare_picker(p, t, a, short);
        return;
    }
    let ((a_path, a_manifest), (b_path, b_manifest)) = eligible.unwrap();
    p.spawn(row()).with_children(|p| {
        for (role, path, manifest, color) in [
            ("A", a_path, a_manifest, theme::CYAN),
            ("B", b_path, b_manifest, theme::AMBER),
        ] {
            let stamp = manifest
                .started_at
                .get(..19)
                .map(|value| format!("{} UTC", value.replace('T', " ")))
                .unwrap_or_else(|| manifest_stamp(path, manifest));
            text(p, t, format!("{role} · {stamp}"), 14., color);
        }
    });
    let same_worker = a_manifest
        .worker_sha256
        .as_ref()
        .is_some_and(|hash| b_manifest.worker_sha256.as_ref() == Some(hash));
    if !same_worker {
        text(
            p,
            t,
            if a_manifest.worker_sha256.is_some() && b_manifest.worker_sha256.is_some() {
                "Версии симулятора различаются и могут влиять на разницу."
            } else {
                "Версия симулятора известна лишь для части прогонов."
            },
            12.,
            theme::AMBER,
        );
    }
    if a_manifest.base_sha256 != b_manifest.base_sha256 {
        text(
            p,
            t,
            "Прогоны начинались с разных исходных весов.",
            12.,
            theme::AMBER,
        );
    }
    if !t.selected.caught_up || t.comparison_reference().is_some_and(|run| !run.caught_up) {
        text(p, t, "Читаю журналы обоих прогонов.", 14., theme::MUTED);
        return;
    }
    let Some(cases) = t.paired_cases() else {
        return;
    };
    if cases.is_empty() {
        text(
            p,
            t,
            "Данные появятся, когда тренеры опубликуют проверочные сценарии.",
            14.,
            theme::MUTED,
        );
        return;
    }
    if let Some(side) = &t.comparison.focus_side {
        p.spawn(row()).with_children(|p| {
            button(p, t, "Все сравнения", Action::CompareAllCases, false, true);
        });
        if let Some((key, case)) = t.comparison.detail.as_ref().and_then(|key| cases.get_key_value(key)) {
            compare_detail(p, t, key, case, CompareMetric::Score, same_worker, Some(side));
        } else {
            text(p, t, "Проверочный матч больше не доступен", 14., theme::MUTED);
        }
        return;
    }
    let splits = comparison::splits(&cases);
    let scope = t.comparison.scope.selected(&splits);
    let metric = t.comparison.metric;
    p.spawn(row()).with_children(|p| {
        button(
            p,
            t,
            "Все наборы",
            Action::CompareSplit(None),
            scope.is_none(),
            true,
        );
        for (i, split) in splits.iter().enumerate() {
            button(
                p,
                t,
                split_name(split),
                Action::CompareSplit(Some(i)),
                scope == Some(*split),
                true,
            );
        }
        spacer(p);
        button(
            p,
            t,
            "Балл",
            Action::CompareMetric(CompareMetric::Score),
            metric == CompareMetric::Score,
            true,
        );
        let extra = match a_manifest.trainer.as_str() {
            "battle" => Some(("Исходы, %", CompareMetric::Outcomes)),
            "navigation" => Some(("Прибытие", CompareMetric::Arrivals)),
            _ => None,
        };
        if let Some((label, extra)) = extra {
            button(
                p,
                t,
                label,
                Action::CompareMetric(extra),
                metric == extra,
                true,
            );
        }
    });
    let entries = comparison::rows(&cases, scope, metric, false);
    let summary = comparison::summarize(entries.iter().map(|(_, case, _)| *case), metric);
    let available = entries
        .iter()
        .map(|(_, case, _)| case.sides.len())
        .sum::<usize>();
    let incomplete = available - summary.count;
    p.spawn(row()).with_children(|p| {
        text(
            p,
            t,
            format!("Общие замеры {} из {available}", summary.count),
            14.,
            theme::TEXT,
        );
        if let (Some([a, b]), Some(delta)) = (summary.means(), summary.delta()) {
            text(
                p,
                t,
                format!("Среднее A {}", short_number(a)),
                14.,
                theme::CYAN,
            );
            text(p, t, format!("B {}", short_number(b)), 14., theme::AMBER);
            text(
                p,
                t,
                delta_label(delta, metric),
                14.,
                delta_color(delta, same_worker),
            );
        }
        if incomplete > 0 || t.comparison.incomplete_only {
            spacer(p);
            button(
                p,
                t,
                format!("Неполные пары · {incomplete}"),
                Action::CompareIncomplete(!t.comparison.incomplete_only),
                t.comparison.incomplete_only,
                true,
            );
        }
    });
    if metric == CompareMetric::Outcomes {
        text(
            p,
            t,
            "Победа 100%, ничья 50%, поражение 0%.",
            12.,
            theme::MUTED,
        );
    }
    let ordered_max = entries
        .iter()
        .filter_map(|(_, _, value)| value.delta().map(f64::abs))
        .fold(0., f64::max);
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|(_, case, summary)| {
            !t.comparison.incomplete_only || summary.count < case.sides.len()
        })
        .collect();
    if entries.is_empty() {
        text(
            p,
            t,
            "Все замеры в этом наборе сопоставлены.",
            14.,
            theme::MUTED,
        );
        return;
    }
    let rows = if short { 3 } else { 7 };
    let focused = t
        .comparison
        .detail
        .as_ref()
        .and_then(|detail| entries.iter().position(|(key, ..)| *key == detail));
    let page = focused
        .map_or(t.page, |index| index / rows)
        .min(entries.len().saturating_sub(1) / rows);
    let offset = page * rows;
    p.spawn(Node {
        padding: UiRect::horizontal(px(8)),
        column_gap: px(8),
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|p| {
        compare_title(p, t, "Сценарий", false, theme::MUTED);
        compare_cell(p, t, "Общие", 50., theme::MUTED);
        compare_cell(p, t, "A", 58., theme::CYAN);
        compare_cell(p, t, "B", 58., theme::AMBER);
        compare_cell(p, t, "A − B", 66., theme::MUTED);
        compare_cell(p, t, "", 65., theme::MUTED);
    });
    for (i, (key, case, value)) in entries.iter().enumerate().skip(offset).take(rows) {
        p.spawn((
            Node {
                padding: UiRect::all(px(7)),
                column_gap: px(8),
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|p| {
            let title = arena_name(&key.scenario);
            let title = if scope.is_none() {
                format!("{title} · {}", split_name(&key.split))
            } else {
                title.to_owned()
            };
            let title = if key.opponent.is_empty() || key.opponent == "Rules" {
                title
            } else {
                format!("{title} · {}", key.opponent)
            };
            compare_title(
                p,
                t,
                title,
                t.comparison.detail.as_ref() == Some(*key),
                theme::TEXT,
            );
            compare_cell(
                p,
                t,
                format!("{}/{}", value.count, case.sides.len()),
                50.,
                theme::MUTED,
            );
            let [a, b] = value
                .means()
                .map(|values| values.map(short_number))
                .unwrap_or_else(|| ["—".into(), "—".into()]);
            compare_cell(p, t, a, 58., theme::CYAN);
            compare_cell(p, t, b, 58., theme::AMBER);
            compare_delta(p, t, value.delta(), metric, ordered_max, same_worker);
            button(
                p,
                t,
                "Разбор",
                Action::CompareCase(i),
                t.comparison.detail.as_ref() == Some(*key),
                true,
            );
        });
    }
    if entries.len() > rows {
        paging_at(p, t, entries.len(), rows, page);
    }
    if let Some(index) = focused {
        let (key, case, _) = &entries[index];
        compare_detail(p, t, key, case, metric, same_worker, None);
    }
}

fn compare_picker(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    a: Option<(&std::path::Path, &super::data::Manifest)>,
    short: bool,
) {
    let Some((a_path, a_manifest)) = a else {
        text(
            p,
            t,
            "Откройте A из истории прогонов, чтобы выбрать эталон B.",
            14.,
            theme::MUTED,
        );
        return;
    };
    let items: Vec<_> = t
        .history
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.path != a_path && entry.manifest.trainer == a_manifest.trainer)
        .collect();
    if items.is_empty() {
        text(
            p,
            t,
            "Для сравнения нужен ещё один прогон этого тренера.",
            14.,
            theme::MUTED,
        );
        return;
    }
    text(
        p,
        t,
        format!("Эталон B для «{}»", trainer_name(t, &a_manifest.trainer)),
        14.,
        theme::TEXT,
    );
    let page_size = if short { 5 } else { 9 };
    let offset = t
        .comparison
        .picker_page
        .min(items.len().saturating_sub(1) / page_size)
        * page_size;
    for &(i, item) in items.iter().skip(offset).take(page_size) {
        p.spawn(row()).with_children(|p| {
            let profile = run_profile_label(&item.manifest.profile);
            button(
                p,
                t,
                format!("{} · {profile}", run_stamp(item)),
                Action::CompareChoose(i),
                t.pinned.as_ref().is_some_and(|run| run.path == item.path),
                true,
            );
            text(
                p,
                t,
                item.path.file_name().unwrap_or_default().to_string_lossy(),
                12.,
                theme::MUTED,
            );
        });
    }
    if items.len() > page_size {
        paging_at(p, t, items.len(), page_size, t.comparison.picker_page);
    }
}

fn split_name(id: &str) -> &str {
    match id {
        "HOLDOUT" | "HOLDOUT_UNSEEN" => "Новые сценарии",
        "TRAIN" => "Знакомые сценарии",
        "train_intact" => "Шаги без повреждений",
        "train_damaged" => "Шаги с повреждениями",
        "TRAFFIC" => "Трафик",
        "EYES" => "Обход препятствий",
        "" => "Без набора",
        _ => id,
    }
}

fn compare_title(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    label: impl Into<String>,
    focused: bool,
    color: Color,
) {
    p.spawn(Node {
        flex_basis: px(0),
        flex_grow: 1.,
        min_width: px(0),
        ..default()
    })
    .with_children(|p| {
        text(p, t, label, 14., if focused { theme::CYAN } else { color });
    });
}

fn compare_cell(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    label: impl Into<String>,
    width: f32,
    color: Color,
) {
    p.spawn(Node {
        width: px(width),
        flex_shrink: 0.,
        ..default()
    })
    .with_children(|p| text(p, t, label, 14., color));
}

fn delta_color(delta: f64, same_worker: bool) -> Color {
    if delta.abs() < 0.005 {
        theme::MUTED
    } else if !same_worker {
        theme::AMBER
    } else if delta > 0. {
        GREEN
    } else {
        theme::DANGER_TEXT
    }
}

fn delta_label(delta: f64, metric: CompareMetric) -> String {
    let delta = if delta.abs() < 0.005 { 0. } else { delta };
    let unit = if metric == CompareMetric::Outcomes {
        " п.п."
    } else {
        ""
    };
    format!("{delta:+.2}{unit}")
}

fn compare_delta(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    delta: Option<f64>,
    metric: CompareMetric,
    maximum: f64,
    same_worker: bool,
) {
    p.spawn(Node {
        width: px(66),
        flex_shrink: 0.,
        ..column(2.)
    })
    .with_children(|p| {
        let Some(delta) = delta else {
            text(p, t, "—", 14., theme::MUTED);
            return;
        };
        let color = delta_color(delta, same_worker);
        text(p, t, delta_label(delta, metric), 14., color);
        let extent = if maximum > 0. {
            (50. * delta.abs() / maximum) as f32
        } else {
            0.
        };
        p.spawn((
            Node {
                height: px(3),
                ..default()
            },
            BackgroundColor(GRID),
        ))
        .with_children(|p| {
            mark(
                p,
                if delta < 0. { 50. - extent } else { 50. },
                0.,
                percent(extent),
                px(3),
                color,
            );
        });
    });
}

fn compare_detail(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    key: &comparison::CaseKey,
    case: &comparison::Case,
    metric: CompareMetric,
    same_worker: bool,
    focus_side: Option<&str>,
) {
    p.spawn((
        box_node(3., 7.),
        BackgroundColor(BACKGROUND),
        BorderColor::all(GRID),
    ))
    .with_children(|p| {
        heading(p, t, arena_name(&key.scenario));
        if focus_side.is_some() {
            text(p, t, format!("{} · против {}", split_name(&key.split), opponent_name(&key.opponent)), 14., theme::MUTED);
        }
        for (index, (side, pair)) in case.sides.iter().enumerate() {
            if focus_side.is_some_and(|focus| focus != side) {
                continue;
            }
            p.spawn(row()).with_children(|p| {
                let label = match side.as_str() {
                    "Allied" => "Сторона карты A",
                    "Enemy" => "Сторона карты B",
                    "" => "Сценарий",
                    other => other,
                };
                text(p, t, label, 14., theme::MUTED);
                for (column, (role, value, color)) in [
                    ("Прогон A", pair[0], theme::CYAN),
                    ("Прогон B", pair[1], theme::AMBER),
                ]
                .into_iter()
                .enumerate()
                {
                    let description = match value {
                        Observation::Missing => {
                            let run = if column == 0 {
                                Some(&t.selected)
                            } else {
                                t.comparison_reference()
                            };
                            if run.is_some_and(|run| {
                                run.status.is_none() && run.activity == Activity::Recent
                            }) {
                                "Ожидается замер".to_owned()
                            } else {
                                "Нет замера".to_owned()
                            }
                        }
                        Observation::Incomplete => "Неполная запись".to_owned(),
                        Observation::Ambiguous => "Повторные записи".to_owned(),
                        Observation::Failed(_) => "Сбой симуляции".to_owned(),
                        Observation::Measured(sample, _) => {
                            let outcome = match sample.outcome {
                                Some(1) => " · победа",
                                Some(0) => " · ничья",
                                Some(-1) => " · поражение",
                                _ => "",
                            };
                            let arrivals = sample
                                .arrivals
                                .map(|n| format!(" · прибыло {n:.0}"))
                                .unwrap_or_default();
                            format!("{}{outcome}{arrivals}", short_number(sample.score))
                        }
                    };
                    text(p, t, format!("{role} {description}"), 14., color);
                    if value.source().is_some() {
                        button(
                            p,
                            t,
                            if column == 0 {
                                "Матч A"
                            } else {
                                "Матч B"
                            },
                            Action::CompareMatch(index, column),
                            false,
                            true,
                        );
                    }
                }
                if let [Some(a), Some(b)] = pair.map(|observation| observation.value(metric)) {
                    text(
                        p,
                        t,
                        format!("A − B {}", delta_label(a - b, metric)),
                        14.,
                        delta_color(a - b, same_worker),
                    );
                }
            });
        }
    });
}

fn compare_match(p: &mut ChildSpawnerCommands, t: &Training, source: &comparison::Source) {
    let role = if source.column == 0 { "A" } else { "B" };
    p.spawn(row()).with_children(|p| {
        heading(p, t, format!("Исходный матч · прогон {role}"));
        spacer(p);
        button(
            p,
            t,
            "К сравнению · Esc",
            Action::CloseCompareMatch,
            false,
            true,
        );
    });
    let cases = t.paired_cases();
    let record = cases
        .as_ref()
        .zip(t.comparison.detail.as_ref())
        .and_then(|(cases, key)| {
            let run = if source.column == 0 {
                &t.selected
            } else {
                t.comparison_reference()?
            };
            cases
                .get(key)?
                .sides
                .get(&source.side)?
                .get(source.column)?
                .source()?
                .record(run)
        });
    let Some(record) = record else {
        text(
            p,
            t,
            "Запись изменилась при обновлении журнала. Выберите матч заново в таблице.",
            14.,
            theme::MUTED,
        );
        return;
    };
    let side = match record.side.as_str() {
        "Allied" => "A",
        "Enemy" => "B",
        other => other,
    };
    p.spawn(row()).with_children(|p| {
        text(
            p,
            t,
            format!(
                "{} · сторона карты {side} · {}",
                arena_name(&record.arena),
                split_name(&record.split)
            ),
            14.,
            theme::TEXT,
        );
        let (outcome, color) = match_outcome(record);
        text(
            p,
            t,
            format!("{outcome} · балл {:+.2}", record.score),
            14.,
            color,
        );
    });
    if let Some(detail) = &record.details {
        match_report(p, t, record, detail);
    }
}

fn budget(p: &mut ChildSpawnerCommands, t: &Training) {
    for group in Group::ORDER {
        let mut limits = t.advanced_budget(group).peekable();
        let mut parameters = t.advanced_parameters(group).peekable();
        if limits.peek().is_none() && parameters.peek().is_none() {
            continue;
        }
        let label = match group {
            Group::Examples => "Обучение на примерах",
            Group::Selection => "Отбор",
            Group::Arenas => "Арены",
            Group::System => "Система",
        };
        heading(p, t, label);
        for index in limits {
            core_budget_row(p, t, index);
        }
        for index in parameters {
            parameter_row(p, t, index);
        }
        if group == Group::System && t.trainers[t.trainer].id == "navigation" {
            button(
                p,
                t,
                "Обучать модель шага",
                Action::Motor(!t.motor),
                t.motor,
                true,
            );
        }
    }
}

fn core_budget_row(p: &mut ChildSpawnerCommands, t: &Training, i: usize) {
    let profile = t.budget_default();
    let multi_phase = profile.generations.len() > 1;
    let (title, detail) = [
        ("Эпохи QAT", "Обучение на примерах перед проверкой в Rust."),
        ("Поколения", if multi_phase { "Шаги / повреждения / совместный отбор. Ручное значение применяется к каждому этапу." } else { "Сколько раз создать и оценить новое поколение кандидатов." }),
        ("Кандидаты", "Число вариантов на поколение. Больше вариантов — дольше проверка."),
        ("Потоки CPU", "Число потоков PyTorch и симулятора для одного прогона."),
    ][i];
    p.spawn((
        box_node(3., 8.),
        BackgroundColor(BACKGROUND),
        BorderColor::all(GRID),
    ))
    .with_children(|p| {
        p.spawn(row()).with_children(|p| {
            heading(p, t, title);
            spacer(p);
            let field = NumberField::Budget(i);
            number_input(p, t, field);
        });
        number_error(p, t, NumberField::Budget(i));
        text(p, t, detail, 12., theme::MUTED);
    });
}

fn parameter_row(p: &mut ChildSpawnerCommands, t: &Training, index: usize) {
    let parameter = &t.trainers[t.trainer].options[index];
    let changed = t.options.contains_key(&parameter.id);
    let title = if changed {
        format!("{} · изменено", parameter.label)
    } else {
        parameter.label.clone()
    };
    p.spawn((box_node(3., 8.), BackgroundColor(BACKGROUND), BorderColor::all(GRID))).with_children(|p| {
        p.spawn(row()).with_children(|p| {
            heading(p, t, title);
            spacer(p);
            if parameter.kind == "boolean" {
                let selected = t.parameter_value(index) == Some(super::data::Value::Bool(true));
                button(
                    p,
                    t,
                    t.parameter_display(index),
                    Action::Option(index, 1),
                    selected,
                    true,
                );
            } else if matches!(parameter.kind.as_str(), "integer" | "number") {
                let field = NumberField::Parameter(index);
                number_input(p, t, field);
            } else if parameter.kind == "choice" {
                let (minus, plus) = t.parameter_can_adjust(index);
                button(p, t, "−", Action::Option(index, -1), false, minus);
                text(p, t, t.parameter_display(index), 16., theme::CYAN);
                button(p, t, "+", Action::Option(index, 1), false, plus);
            } else {
                text(p, t, t.parameter_display(index), 14., theme::MUTED);
            }
        });
        if matches!(parameter.kind.as_str(), "integer" | "number") {
            number_error(p, t, NumberField::Parameter(index));
        }
        text(p, t, &parameter.description, 12., theme::MUTED);
    });
}

fn metric_order(name: &str) -> u8 {
    match name {
        "loss" => 0,
        "champion" => 1,
        "population_best" => 2,
        "population_mean" => 3,
        "population_min" => 4,
        "holdout" => 5,
        "win_rate" => 6,
        _ => 7,
    }
}

pub(super) fn metric_names(stage: &Stage) -> Vec<&String> {
    let mut names: Vec<_> = stage.series.keys().collect();
    if stage.id == "rl_verify" && stage.series.contains_key("finish_rate") {
        names.retain(|name| name.as_str() != "baseline_finish_rate");
    }
    if stage.id == "seeded_verify" && stage.series.contains_key("holdout_win_rate") {
        names.retain(|name| name.as_str() != "baseline_win_rate");
    }
    names.sort_by_key(|name| match (stage.id.as_str(), name.as_str()) {
        ("rl_walk", "reward") | ("rl_verify", "finish_rate") | ("rl_battle", "battle_reward")
        | ("seeded_verify", "holdout_win_rate") | ("battle_probes", "tactic_comparisons") => 0,
        _ => metric_order(name),
    });
    names
}

pub(super) fn plot_stage(t: &Training) -> Option<usize> {
    let stages = &t.selected.stages;
    let active = stages
        .iter()
        .position(|stage| stage.id == t.selected.active_stage);
    t.stage
        .or_else(|| active.filter(|_| t.selected.status.is_none()))
        .or_else(|| {
            stages
                .iter()
                .rposition(|stage| stage.series.values().any(|series| series.len() > 1))
        })
        .or_else(|| stages.iter().rposition(|stage| !stage.series.is_empty()))
        .or(active)
}

pub(super) fn adjacent_plot_step(t: &Training, direction: i8) -> Option<(usize, u32)> {
    let stage_index = plot_stage(t)?;
    let stage = &t.selected.stages[stage_index];
    let names = metric_names(stage);
    let points = stage.series.get(*names.get(selected_metric(t, &names))?)?;
    let step = t
        .chart_step
        .or_else(|| points.iter().map(|point| point.0).max())?;
    let next = if direction < 0 {
        points
            .iter()
            .map(|point| point.0)
            .filter(|value| *value < step)
            .max()
    } else {
        points
            .iter()
            .map(|point| point.0)
            .filter(|value| *value > step)
            .min()
    }?;
    Some((stage_index, next))
}

fn selected_metric(t: &Training, names: &[&String]) -> usize {
    names
        .iter()
        .position(|name| t.metric.as_ref() == Some(*name))
        .unwrap_or(0)
}

pub(super) fn walking_live_metric(run: &Run) -> Option<String> {
    let attempt = run.active_walking_attempt()?;
    let suffix = if attempt.broadcast { "" } else { " · без эфира" };
    let heading = if run.active_stage == "rl_verify" { "Проверка · трасса" } else { "Тренер · попытка" };
    let mut line = format!("{heading} {}{suffix}\n{}\nТик {} · до цели {:.0} вокс.",
        attempt.ordinal, attempt.label, attempt.progress.elapsed, attempt.progress.remaining);
    if let Some(reward) = attempt.reward.filter(|reward| reward.is_finite()) {
        line.push_str(&format!(" · Награда {reward:+.3}"));
    }
    Some(line)
}

pub(super) fn battle_live_metric(run: &Run) -> Option<String> {
    let attempt = run.active_battle_attempt()?;
    let ppo = ppo_run(run) && run.active_stage == "rl_battle";
    let verification = run.active_stage == "seeded_verify" && run.live_battle_verification();
    let probe = run.active_stage == "battle_probes";
    let suffix = if attempt.broadcast { "" } else { " · без эфира" };
    let stats = attempt.progress;
    let heading = if ppo {
        format!("Раунд {} · бой {}{suffix} · тик {}", attempt.step, attempt.ordinal, attempt.tick)
    } else if verification {
        format!("Проверочная пара {} · тренер на тике {}", attempt.step, attempt.tick)
    } else if probe {
        format!("Пробный бой · тренер на тике {}", attempt.tick)
    } else {
        format!("Тренер · бой {}{suffix} · тик {}", attempt.ordinal, attempt.tick)
    };
    let mut reading = heading;
    if ppo || verification || probe || !attempt.broadcast {
        reading.push_str(&format!("\n{}", attempt.label));
        if let Some(opponent) = attempt.opponent {
            reading.push_str(&format!("\nСоперник · {opponent}"));
        }
    }
    reading.push_str(&format!(
        "\nСиние   {} в строю · {} с орудием · урон {:.0}%\nКрасные   {} в строю · {} с орудием · урон {:.0}%",
        stats.alive[0], stats.armed[0], stats.damage[0] * 100.0,
        stats.alive[1], stats.armed[1], stats.damage[1] * 100.0,
    ));
    if ppo {
        reading.push_str("\nНаграда в конце боя · +1 победа · 0 ничья · −1 поражение");
    }
    Some(reading)
}

fn ppo_run(run: &Run) -> bool {
    run.manifest.as_ref().is_some_and(|manifest| manifest.parameters.algorithm.as_deref() == Some("PPO"))
}

fn ppo_result(run: &Run) -> Option<String> {
    let round = run.stages.iter().find(|stage| stage.id == "rl_battle")
        .and_then(|stage| stage.series.get("battle_reward")).and_then(|points| points.last());
    if let Some((step, generation)) = run.active_generation()
        .filter(|(step, _)| round.is_none_or(|(finished, _)| step > finished))
    {
        if let Some(result) = generation.matches.iter().rev()
            .find(|result| !result.details.as_ref().is_some_and(|details| details.failed))
        {
            let outcome = match result.outcome {
                1 => "победа",
                0 => "ничья",
                -1 => "поражение",
                _ => return None,
            };
            return Some(format!("Последний бой раунда {step} · {outcome} · награда {:+}", result.outcome));
        }
    }
    round.map(|&(step, value)| format!("Итог раунда {step} · средняя награда {value:+.2}"))
}

fn graph_wait_hint(t: &Training, stage: &Stage) -> &'static str {
    if t.selected.status.is_some() || t.selected.active_stage != stage.id {
        return "Для этого этапа нет данных графика.";
    }
    match stage.id.as_str() {
        "prepare" => "Ход подготовки виден над графиком.",
        "battle_probes" => "Сравнения и примеры появятся после первой арены.",
        "battle_warmup" => "Ошибка появится после оценки начальных весов.",
        "oracle" => "Число примеров появится после их сбора.",
        "target_pairs" if t.forecast_breadth_training() => "После подбора весов начнётся проверка на новых аренах.",
        "target_pairs" if t.contact_gain_training() => "График обновится после проверки первого варианта весов.",
        "qat" | "target_pairs" | "maneuver_trials" => "Ошибка обучения появится после первой эпохи.",
        "league" | "nav_cma" | "pycma_intact" | "pycma_damaged" | "pycma_joint" =>
            "График обновится после оценки первого поколения.",
        "rl_verify" => "График появится после первых попыток модели и правил на одной трассе.",
        "rl_walk" => "График обновится после первого прохода.",
        "rl_battle" if t.manifest_for(&t.selected).is_some_and(|run| {
            !run.parameters.tactics.is_empty() && run.parameters.algorithm.as_deref() != Some("PPO")
        }) => "График результатов пополняется после каждого боя.",
        "rl_battle" => "График результатов пополняется после каждого раунда.",
        "seeded_verify" if t.selected.live_battle_verification() =>
            "График появится после первых боёв модели и правил на одной арене.",
        "seeded_verify" if matches!(stage_preview(t, &stage.id), Some(StagePreview::Reports)) =>
            "Сводные баллы и отчёт появятся после всех проверочных боёв.",
        "seeded_verify" => "Результаты появятся в «Новых аренах».",
        "verify" if matches!(stage_preview(t, &stage.id), Some(StagePreview::FinalCourseChecks)) =>
            "Сравнение появится в «Трассах» после проверки.",
        _ => "Здесь появятся значения, как только тренер закончит первый замер.",
    }
}

fn curves(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    let stages = &t.selected.stages;
    let focus = plot_stage(t);
    p.spawn(row()).with_children(|p| {
        if t.stage.is_some() {
            button(p, t, "Следить", Action::Latest, false, true);
        }
        for (i, stage) in stages.iter().enumerate() {
            button(
                p,
                t,
                training_stage_name(t, &stage.id),
                Action::Stage(i),
                focus == Some(i),
                true,
            );
        }
    });
    let Some(stage) = focus.and_then(|index| stages.get(index)) else {
        text(p, t, "Ожидаем первый этап…", 14., theme::MUTED);
        return;
    };
    if !short {
        text(p, t, &stage.label, 14., theme::TEXT);
    }
    let names = metric_names(stage);
    if names.is_empty() {
        text(p, t, graph_wait_hint(t, stage), 14., theme::MUTED);
        return;
    }
    let index = selected_metric(t, &names);
    if names.len() > 1 || stage.id != "rl_verify" {
        p.spawn(row()).with_children(|p| {
            for (i, name) in names.iter().enumerate() {
                let label = chart_metric_name(t, stage, name);
                button(p, t, label, Action::Metric(i), i == index, true);
            }
        });
    }
    let metric = names[index];
    let primary = &stage.series[metric];
    let comparison = t
        .pinned
        .as_ref()
        .filter(|run| run.path != t.selected.path)
        .filter(|run| {
            t.trainer_for(run)
                .zip(t.trainer_for(&t.selected))
                .is_none_or(|(a, b)| a == b)
        });
    let pinned_reference = comparison
        .and_then(|run| run.stages.iter().find(|other| other.id == stage.id))
        .and_then(|stage| stage.series.get(metric))
        .map(Vec::as_slice);
    let paired_reference = match (stage.id.as_str(), metric.as_str(), pinned_reference) {
        ("rl_verify", "finish_rate", None) => stage.series.get("baseline_finish_rate"),
        ("seeded_verify", "holdout_win_rate", None) => stage.series.get("baseline_win_rate"),
        _ => None,
    }.map(Vec::as_slice);
    let reference = pinned_reference.or(paired_reference);
    let league_changes: Vec<_> = t
        .selected
        .leagues
        .iter()
        .filter(|(id, _, _)| *id == stage.id)
        .map(|(_, step, _)| *step)
        .collect();
    let reference_changes: Vec<_> = comparison
        .filter(|_| pinned_reference.is_some())
        .into_iter()
        .flat_map(|run| &run.leagues)
        .filter(|(id, _, _)| *id == stage.id)
        .map(|(_, step, _)| *step)
        .collect();
    let band = if metric == "population_mean" {
        stage
            .series
            .get("population_min")
            .zip(stage.series.get("population_best"))
            .map(|(lo, hi)| (lo.as_slice(), hi.as_slice()))
    } else {
        None
    };
    chart(
        p,
        t,
        focus.unwrap(),
        stage,
        metric,
        primary,
        reference,
        paired_reference.is_some(),
        band,
        &league_changes,
        &reference_changes,
        short,
    );
    if !league_changes.is_empty() || !reference_changes.is_empty() {
        text(
            p,
            t,
            if league_changes.is_empty() {
                "Разрыв кривой B отмечает смену соперников."
            } else if pinned_reference.is_none() {
                "Янтарная линия отмечает смену соперников. Баллы до и после оцениваются в разных составах лиги."
            } else {
                "Янтарная линия отмечает смену соперников A. Разрывы кривых разделяют составы лиги."
            },
            12.,
            theme::AMBER,
        );
    }
    if pinned_reference.is_none()
        && t.pinned
            .as_ref()
            .is_some_and(|run| run.path != t.selected.path)
    {
        text(
            p,
            t,
            "Для B пока нет этой метрики на том же этапе и у того же тренера.",
            12.,
            theme::MUTED,
        );
    }
}

#[derive(Component)]
pub(crate) struct Plot {
    pub target: PlotTarget,
    span: u32,
    steps: Vec<u32>,
}

#[derive(Clone, Copy)]
pub(crate) enum PlotTarget {
    Stage(usize),
    Course(usize),
}

fn course_x(step: u32, span: u32) -> f32 {
    if step > span { 96. } else { 4. + 78. * step as f32 / span.max(1) as f32 }
}

impl Plot {
    pub(super) fn nearest(&self, x: f32) -> Option<u32> {
        if matches!(self.target, PlotTarget::Course(_)) {
            let x = x.clamp(0., 1.) * 100.;
            return self.steps.iter().copied().min_by(|&a, &b| {
                (course_x(a, self.span) - x).abs().total_cmp(&(course_x(b, self.span) - x).abs())
            });
        }
        let step = f64::from(x.clamp(0., 1.)) * f64::from(self.span) / 0.99;
        let i = self.steps.partition_point(|&value| f64::from(value) < step);
        [
            i.checked_sub(1).and_then(|i| self.steps.get(i)),
            self.steps.get(i),
        ]
        .into_iter()
        .flatten()
        .copied()
        .min_by(|a, b| {
            (f64::from(*a) - step)
                .abs()
                .total_cmp(&(f64::from(*b) - step).abs())
        })
    }
}

fn plot_target(p: &mut ChildSpawnerCommands, plot: Plot) {
    p.spawn((
        Button,
        plot,
        bevy::ui::RelativeCursorPosition::default(),
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            ..default()
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::{candidate_recordings, card_metric, chart_metric_name, forecast_totals, latest_metric,
        metric_names, plot_recordings, reflection_cases, reflection_totals, stage_progress,
        training_stage_name, unseen_case_name, unseen_cases, unseen_pair_caption, unseen_pairs,
        Action, ChartUnit, Plot, PlotTarget, Run, TextFont, Training, FORECAST_MODES};

    #[test]
    fn walking_comparison_counts_only_registered_courses_once() {
        let mut t = Training::new(TextFont::default());
        for line in [
            r#"{"type":"stage","stage":"rl_verify","label":"Проверка","total":2}"#,
            r#"{"type":"course_progress","step":0,"is_final":false,"weights":"rules","courses":[{"id":7,"label":"Брод","holdout":true,"score":2.5},{"id":9,"label":"Террасы","holdout":true,"score":-1.0}]}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        let mut event = serde_json::json!({
            "type": "course_comparison", "reference": "Короткие пробы",
            "courses": [
                { "id": 7, "rules": {"arrived": true,"score": 2.5},
                  "candidate": {"arrived": false,"score": -1.4}, "reference": {"arrived": true,"score": 2.6} },
                { "id": 9, "rules": {"arrived": false,"score": -1.0},
                  "candidate": {"arrived": true,"score": 2.1}, "reference": {"arrived": true,"score": 2.2} }
            ],
        });
        t.selected.add(serde_json::from_value(event.clone()).unwrap());
        let totals = "Правила 1/2 · модель 1/2 · Короткие пробы 2/2";
        assert_eq!(card_metric(&t).as_deref(), Some(totals));
        assert_eq!(latest_metric(&t.selected), totals);
        assert_eq!(t.selected.course_comparison.as_ref().unwrap().courses[&7].outcomes()
            .map(|outcome| outcome.arrived), [true, false, true]);
        for invalid_id in [7, 42] {
            event["courses"][1]["id"] = invalid_id.into();
            event["reference"] = "Испорченная запись".into();
            t.selected.add(serde_json::from_value(event.clone()).unwrap());
            assert_eq!(card_metric(&t).as_deref(), Some(totals));
        }
    }

    #[test]
    fn reflected_passes_keep_outcomes_and_replays_on_their_own_side() {
        let mut t = Training::new(TextFont::default());
        for line in [
            r#"{"type":"stage","stage":"mirror_check","label":"Проверка","total":2}"#,
            r#"{"type":"metric","stage":"mirror_check","step":2,"values":{"pairs":42,"original_rules":5,"original_left":19,"original_right":2,"reflected_rules":18,"reflected_left":21,"reflected_right":16,"original_model":5,"reflected_model":18}}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        let totals = reflection_totals(&t.selected).unwrap();
        assert_eq!(totals.pairs, 42);
        assert_eq!(totals.finishes, [[5, 19, 2], [18, 21, 16]]);
        assert_eq!(totals.model, Some([5, 18]));
        let add_attempt = |t: &mut Training, stem: &str, side: &str, action: &str, outcome: i8| {
            t.selected.add(serde_json::from_value(serde_json::json!({
                "type": "attempt", "stage": "mirror_check", "generation": 0, "kind": "walking-attempt",
                "tape": format!("attempts/{stem}.rtsr"), "label": "Косогор", "course": 1,
                "arena": "Косогор", "side": side, "candidate": action, "outcome": outcome,
                "sha256": "a".repeat(64)
            })).unwrap());
        };
        add_attempt(&mut t, "right-b", "reflected", "right", 1);
        add_attempt(&mut t, "right-a", "original", "right", 0);
        add_attempt(&mut t, "left-a", "original", "left", 1);
        assert_eq!(reflection_cases(&t)[&1].cells, [
            [Some((2, true)), Some((1, false))],
            [None, Some((0, true))],
        ]);
        add_attempt(&mut t, "duplicate", "reflected", "right", 0);
        assert_eq!(reflection_cases(&t)[&1].cells[1][1], None);
        t.selected.add(serde_json::from_str(
            r#"{"type":"metric","stage":"mirror_check","step":2,"values":{"reflected_right":43}}"#,
        ).unwrap());
        assert!(reflection_totals(&t.selected).is_none());
    }

    #[test]
    fn collection_counts_and_verification_percentages_keep_their_units() {
        let mut t = Training::new(TextFont::default());
        t.selected.manifest = Some(serde_json::from_str(concat!(
            r#"{"schema":1,"trainer":"battle","profile":"contact-check","started_at":"","seed":1,"threads":1,"python":"test","#,
            r#""parameters":{"algorithm":"supervised-contact-gain","watch_seeds":[2]}}"#,
        )).unwrap());
        for line in [
            r#"{"type":"stage","stage":"oracle","label":"Сбор","total":36}"#,
            r#"{"type":"metric","stage":"oracle","step":8,"values":{"samples":32}}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        let stage = &t.selected.stages[0];
        assert_eq!(stage_progress(&t, stage).as_deref(), Some("Арен 8 из 36"));
        assert_eq!(card_metric(&t).as_deref(), Some("Собрано примеров 32"));
        assert_eq!(chart_metric_name(&t, stage, "samples"), "Собрано примеров");
        assert_eq!(ChartUnit::for_metric(&t, stage, "samples").value(32., false), "32");

        for line in [
            r#"{"type":"stage","stage":"target_pairs","label":"Подбор","total":3}"#,
            r#"{"type":"metric","stage":"target_pairs","step":1,"values":{"holdout":0.5694}}"#,
            r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":4,"preview":"live"}"#,
            r#"{"type":"metric","stage":"seeded_verify","step":2,"values":{"baseline":0,"holdout_win_rate":0.5}}"#,
            r#"{"type":"stage","stage":"league","label":"Лига","total":8}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        let unit = ChartUnit::for_metric(&t, &t.selected.stages[1], "holdout");
        assert_eq!(unit.value(0.5694, false), "56.9%");
        assert_eq!(training_stage_name(&t, "target_pairs"), "Подбор весов");
        let stage = &t.selected.stages[2];
        assert_eq!(metric_names(stage)[0].as_str(), "holdout_win_rate");
        let unit = ChartUnit::for_metric(&t, stage, "holdout_win_rate");
        assert_eq!(unit.percent_max(), Some(1.));
        assert_eq!(unit.value(0.5, false), "50.0%");
        assert_eq!(ChartUnit::for_metric(&t, &t.selected.stages[3], "win_rate").value(0.5, false), "0.5%");
    }
    #[test]
    fn unseen_comparison_pairs_the_selected_reference_and_same_side() {
        let mut run = Run::default();
        for line in [
            r#"{"type":"match","stage":"seeded_verify","step":0,"split":"HOLDOUT_UNSEEN","arena":"a","side":"Allied","id":"stock","opponent":"Rules","outcome":-1,"score":-1}"#,
            r#"{"type":"match","stage":"seeded_verify","step":0,"split":"HOLDOUT_UNSEEN","arena":"a","side":"Allied","id":"rules","opponent":"Rules","outcome":0,"score":0}"#,
            r#"{"type":"match","stage":"seeded_verify","step":0,"split":"HOLDOUT_UNSEEN","arena":"a","side":"Allied","id":"candidate","opponent":"Rules","outcome":1,"score":1}"#,
            r#"{"type":"match","stage":"seeded_verify","step":0,"split":"HOLDOUT_UNSEEN","arena":"a","side":"Enemy","id":"rules","opponent":"Rules","outcome":1,"score":1}"#,
        ] {
            run.add(serde_json::from_str(line).unwrap());
        }
        let generation = &run.generations[&("seeded_verify".into(), 0)];
        let rules = unseen_pairs(generation, "rules");
        assert_eq!(rules[&("a", "Allied")].results.map(|row| row.map(|row| row.outcome)), [Some(0), Some(1)]);
        assert!(rules[&("a", "Enemy")].results[1].is_none());
        let stock = unseen_pairs(generation, "stock");
        assert_eq!(stock[&("a", "Allied")].results[0].unwrap().outcome, -1);
        assert_ne!(unseen_case_name("generated_tanks10_73161_00", "Allied"),
                   unseen_case_name("generated_tanks10_73161_01", "Allied"));
    }

    #[test]
    fn unseen_forecast_totals_count_only_cases_with_four_valid_results() {
        let mut run = Run::default();
        for (arena, number_of_modes) in [("complete", 4), ("partial", 3), ("duplicate", 5)] {
            for index in 0..number_of_modes {
                let role = FORECAST_MODES[index % 4].0;
                let (outcome, forecast) = match role {
                    "stock" => (-1, r#","forecast":{"ticks":718,"branches":2}"#),
                    "wide" => (0, r#","forecast":{"ticks":1196,"branches":4}"#),
                    "confidence" => (1, r#","forecast":{"ticks":1200,"branches":5}"#),
                    _ => (1, ""),
                };
                let line = format!(
                    r#"{{"type":"match","stage":"seeded_verify","step":0,"split":"HOLDOUT_UNSEEN","arena":"{arena}","side":"Allied","id":"{role}","opponent":"Rules","outcome":{outcome},"score":0{forecast}}}"#
                );
                run.add(serde_json::from_str(&line).unwrap());
            }
        }
        let generation = &run.generations[&("seeded_verify".into(), 0)];
        let cases = unseen_cases(generation, FORECAST_MODES.map(|(role, _)| role));
        let (complete, totals) = forecast_totals(&cases);
        assert_eq!(complete, 1);
        assert_eq!(totals.map(|total| total.half_points), [0, 1, 2, 2]);
        assert_eq!(totals.map(|total| total.ticks), [Some(718), Some(1196), None, None]);
    }

    #[test]
    fn breadth_verification_labels_points_and_forecast_ticks() {
        let mut t = Training::new(TextFont::default());
        t.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"battle","profile":"quick","started_at":"","seed":1,"threads":1,"python":"test","parameters":{"algorithm":"learned-contact-breadth","watch_seeds":[3]}}"#,
        ).unwrap());
        for line in [
            r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":8,"preview":"live"}"#,
            r#"{"type":"metric","stage":"seeded_verify","step":2,"values":{"baseline":0.25,"holdout_win_rate":0.5,"forecast_ticks":1196}}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        let stage = &t.selected.stages[0];
        assert_eq!(chart_metric_name(&t, stage, "forecast_ticks"), "Тики прогноза модели");
        assert_eq!(ChartUnit::for_metric(&t, stage, "baseline").value(0.25, false), "25.0%");
        assert_eq!(ChartUnit::for_metric(&t, stage, "forecast_ticks").value(1196., false), "1196");
        assert_eq!(card_metric(&t).as_deref(), Some("Очки на проверке · модель 50.0% · до двух 25.0%"));
    }

    #[test]
    fn unseen_comparison_counts_pairs_when_a_legacy_ppo_plan_counts_fights() {
        let mut run = Run::default();
        for line in [
            r#"{"type":"generation","stage":"seeded_verify","step":0,"count":96,"objective":"score"}"#,
            r#"{"type":"match_plan","stage":"seeded_verify","step":0,"count":96}"#,
        ] {
            run.add(serde_json::from_str(line).unwrap());
        }
        let generation = run.generations.get_mut(&("seeded_verify".into(), 0)).unwrap();
        assert_eq!(unseen_pair_caption(generation, 1), "Одинаковые условия · 1 из 48 пар");
        assert_eq!(unseen_pair_caption(generation, 48), "Одинаковые условия · 48 из 48 пар");
        generation.expected = 48;
        assert_eq!(unseen_pair_caption(generation, 48), "Одинаковые условия · 48 из 48 пар");
        generation.planned_matches = None;
        assert_eq!(unseen_pair_caption(generation, 48), "Одинаковые условия · 48 из 48 пар");
        generation.expected = 0;
        assert_eq!(unseen_pair_caption(generation, 48), "Проверено пар · 48");
    }

    #[test]
    fn training_plot_selects_recorded_steps_on_sparse_series() {
        let plot = Plot {
            target: PlotTarget::Stage(0),
            span: 20,
            steps: vec![2, 7, 19],
        };
        assert_eq!(plot.nearest(0.0), Some(2));
        assert_eq!(plot.nearest(0.35), Some(7));
        assert_eq!(plot.nearest(1.0), Some(19));
    }

    #[test]
    fn battle_chart_links_retained_fights_by_round_and_pins_the_point_when_opening() {
        let mut t = Training::new(TextFont::default());
        for line in [
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000001.rtsr","label":"First","stage":"rl_battle","step":1}"#,
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000003.rtsr","label":"Pruned","stage":"rl_battle","step":2}"#,
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000006.rtsr","label":"Older fight","stage":"rl_battle","step":4}"#,
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000007.rtsr","label":"Latest fight","stage":"rl_battle","step":4}"#,
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000010.rtsr","label":"Wrong stage","stage":"seeded_verify","step":4}"#,
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000012.rtsr","label":"No measurement","stage":"rl_battle","step":5}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        t.selected.attempt_floor = Some(5);
        let points = [(1, 0.), (2, 0.), (3, 0.), (4, 0.)];
        let recordings = plot_recordings(&t, "rl_battle", &points).unwrap();
        assert_eq!(recordings.into_iter().collect::<Vec<_>>(), vec![(1, 0), (4, 3)]);
        t.action(Action::PlotPoint(0, 1)).unwrap();
        assert!(t.pending_replay.is_none());
        assert_eq!(t.chart_step, Some(1));
        t.action(Action::PlayPlotRecording(0, 4, 3)).unwrap();
        assert_eq!((t.stage, t.chart_step), (Some(0), Some(4)));
        assert!(matches!(t.pending_replay, Some(super::super::ReplaySource::Battle(sample))
            if sample.path == std::path::Path::new("attempt-00000007.rtsr") && !sample.follow));
    }

    #[test]
    fn evolution_links_exact_generation_and_candidate_and_prefers_a_rated_leader_over_a_demo() {
        let mut t = Training::new(TextFont::default());
        for line in [
            r#"{"type":"stage","stage":"league","label":"Лига","total":3}"#,
            r#"{"type":"generation","stage":"league","step":1,"count":2,"objective":"score"}"#,
            r#"{"type":"candidate","stage":"league","step":1,"id":"first","rank":1,"score":15}"#,
            r#"{"type":"candidate","stage":"league","step":1,"id":"second","rank":2,"score":10}"#,
            r#"{"type":"attempt","tape":"attempt-00000001.rtsr","label":"First","stage":"league","generation":1,"kind":"battle-attempt","ordinal":1,"candidate":"first","sha256":"old"}"#,
            r#"{"type":"attempt","tape":"attempt-00000003.rtsr","label":"Pruned","stage":"league","generation":1,"kind":"battle-attempt","ordinal":3,"candidate":"first","sha256":"old"}"#,
            r#"{"type":"attempt","tape":"attempt-00000006.rtsr","label":"Second","stage":"league","generation":1,"kind":"battle-attempt","ordinal":6,"candidate":"second","sha256":"old"}"#,
            r#"{"type":"attempt","tape":"attempt-00000007.rtsr","label":"Different stage","stage":"seeded_verify","generation":1,"kind":"battle-attempt","ordinal":7,"candidate":"first","sha256":"old"}"#,
            r#"{"type":"attempt","tape":"attempt-00000008.rtsr","label":"Different generation","stage":"league","generation":2,"kind":"battle-attempt","ordinal":8,"candidate":"first","sha256":"old"}"#,
            r#"{"type":"artifact","path":"leader-demo.rtsr","label":"Preview","stage":"league","step":1,"kind":"battle-preview"}"#,
        ] {
            t.selected.add(serde_json::from_str(line).unwrap());
        }
        t.selected.attempt_floor = Some(5);
        let series = [(1, 15.), (2, 20.)];
        let recordings = plot_recordings(&t, "league", &series).unwrap();
        assert_eq!(recordings.into_iter().collect::<Vec<_>>(), vec![(1, 0), (2, 4)]);
        let candidates = candidate_recordings(&t, "league", 1);
        assert_eq!(candidates["first"], [0]);
        assert_eq!(candidates["second"], [2]);

        t.action(Action::InspectGeneration(super::Tab::Population, 0, 1)).unwrap();
        t.action(Action::CandidateRecordings(1)).unwrap();
        assert_eq!(t.candidate.as_deref(), Some("second"));
        assert_eq!(t.generation, Some(("league".into(), 1)));
        assert!(t.tab == super::Tab::Population);
        assert!(t.pending_replay.is_none());
        t.action(Action::CandidateRecordings(1)).unwrap();
        assert!(t.candidate.is_none());
    }

    #[test]
    fn course_plot_selects_actual_points_with_the_separate_final_column() {
        let plot = Plot {
            target: PlotTarget::Course(7),
            span: 20,
            steps: vec![0, 5, 20, 21],
        };
        assert_eq!(plot.nearest(0.04), Some(0));
        assert_eq!(plot.nearest(0.24), Some(5));
        assert_eq!(plot.nearest(0.82), Some(20));
        assert_eq!(plot.nearest(0.96), Some(21));
    }
}

fn mark(p: &mut ChildSpawnerCommands, x: f32, y: f32, width: Val, height: Val, color: Color) {
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: percent(x),
            top: percent(y),
            width,
            height,
            ..default()
        },
        BackgroundColor(color),
        Pickable::IGNORE,
    ));
}

#[derive(Component)]
pub(crate) struct Segment {
    pub delta: Vec2,
}

fn segment(p: &mut ChildSpawnerCommands, from: Vec2, to: Vec2, color: Color) {
    let mid = (from + to) * 0.5;
    p.spawn((
        Segment { delta: to - from },
        Node {
            position_type: PositionType::Absolute,
            left: percent(mid.x),
            top: percent(mid.y),
            width: px(1),
            height: px(2),
            ..default()
        },
        UiTransform {
            scale: Vec2::ZERO,
            ..default()
        },
        BackgroundColor(color),
        Pickable::IGNORE,
    ));
}

fn short_number(value: f64) -> String {
    if value.abs() >= 1000. {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

fn metrics_line(values: &super::data::Values, league: bool) -> String {
    values
        .iter()
        .map(|(key, value)| {
            if league && key == "win_rate" {
                format!("Матчевые очки {value:.1}%")
            } else {
                format!("{} {}", metric_name(key), short_number(*value))
            }
        })
        .collect::<Vec<_>>()
        .join("  ·  ")
}

fn evolutionary_stage(stage: &str) -> bool {
    matches!(stage, "league" | "nav_cma") || stage.starts_with("pycma_")
}

fn evolution_recording_priority(t: &Training, index: usize) -> u8 {
    let artifact = &t.selected.artifacts[index];
    if artifact.4 == "battle-preview" {
        return 0;
    }
    if artifact.4 == "battle-league" {
        return 3;
    }
    let metadata = t.selected.attempts.get(&artifact.0);
    if metadata.is_some_and(|attempt| attempt.split.as_deref() == Some("MOBILITY_CHECK")) {
        return 1;
    }
    let leader = metadata.is_some_and(|attempt| attempt.leader
        || attempt.candidate.as_deref().is_some_and(|id| {
            t.selected.generations.get(&(artifact.2.clone(), artifact.3)).is_some_and(|generation| {
                generation.candidates.iter().any(|candidate| candidate.id == id && candidate.rank == 1)
            })
        }));
    if leader { 4 } else { 2 }
}

fn plot_recordings(
    t: &Training,
    stage: &str,
    points: &[(u32, f64)],
) -> Option<BTreeMap<u32, usize>> {
    let kinds: &[&str] = match stage {
        "league" => &["battle-attempt", "battle-league", "battle-preview"],
        "rl_battle" => &["battle-attempt"],
        id if id == "rl_walk" || evolutionary_stage(id) => &["walking-attempt"],
        _ => return None,
    };
    let evolution = evolutionary_stage(stage);
    let steps: BTreeSet<_> = points.iter().map(|point| point.0).collect();
    let mut recordings: BTreeMap<u32, (u8, usize)> = BTreeMap::new();
    for index in t.battle_samples(false).chain(t.battle_samples(true)) {
        let artifact = &t.selected.artifacts[index];
        if artifact.2 == stage && kinds.contains(&artifact.4.as_str()) && steps.contains(&artifact.3) {
            let priority = if evolution { evolution_recording_priority(t, index) } else { 0 };
            let selected = recordings.entry(artifact.3).or_insert((priority, index));
            *selected = (*selected).max((priority, index));
        }
    }
    Some(recordings.into_iter().map(|(step, (_, index))| (step, index)).collect())
}

pub(super) fn capture_plot_point(t: &Training, step: u32, play: bool) -> Option<Action> {
    let stage_index = plot_stage(t)?;
    let stage = &t.selected.stages[stage_index];
    let names = metric_names(stage);
    let primary = stage.series.get(*names.get(selected_metric(t, &names))?)?;
    if play {
        let index = *plot_recordings(t, &stage.id, primary)?.get(&step)?;
        Some(Action::PlayPlotRecording(stage_index, step, index))
    } else {
        primary.iter().any(|point| point.0 == step).then_some(Action::PlotPoint(stage_index, step))
    }
}

fn plot_recording_controls(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    stage_index: usize,
    selected_step: u32,
    recordings: &BTreeMap<u32, usize>,
    stage: &str,
) {
    use std::ops::Bound::{Excluded, Unbounded};

    let previous = recordings.range(..selected_step).next_back().map(|(&step, _)| step);
    let next = recordings.range((Excluded(selected_step), Unbounded)).next().map(|(&step, _)| step);
    let index = recordings.get(&selected_step).copied();
    p.spawn(row()).with_children(|p| {
        button(p, t, "‹ К записи", Action::PlotPoint(stage_index, previous.unwrap_or(selected_step)),
            false, previous.is_some());
        button(p, t, "Смотреть 3D", Action::PlayPlotRecording(stage_index, selected_step, index.unwrap_or_default()),
            false, index.is_some());
        button(p, t, "К записи ›", Action::PlotPoint(stage_index, next.unwrap_or(selected_step)),
            false, next.is_some());
        let caption = match index {
            None => "У этой точки нет записи".into(),
            Some(index) if stage == "rl_battle" => {
                let path = &t.selected.artifacts[index].0;
                let ordinal = t.selected.attempts.get(path).and_then(|attempt| attempt.ordinal)
                    .or_else(|| super::attempt_ordinal(path));
                ordinal.map_or_else(|| "Один бой из раунда".into(), |ordinal| format!("Бой №{ordinal}"))
            }
            Some(index) if evolutionary_stage(stage) => {
                let artifact = &t.selected.artifacts[index];
                let attempt = t.selected.attempts.get(&artifact.0);
                let label = match artifact.4.as_str() {
                    "battle-preview" => "Показ лидера",
                    "battle-league" => "Зачётный бой лиги",
                    "battle-attempt" => "Бой кандидата",
                    _ if attempt.is_some_and(|attempt| attempt.split.as_deref() == Some("MOBILITY_CHECK")) =>
                        "Контрольный проход",
                    _ => "Проход кандидата",
                };
                attempt.and_then(|attempt| attempt.ordinal)
                    .map_or_else(|| label.into(), |ordinal| format!("{label} · запись №{ordinal}"))
            }
            Some(_) => "Запись этой попытки".into(),
        };
        text(p, t, caption, 12., theme::MUTED);
    });
}

#[allow(clippy::too_many_arguments)]
fn chart(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    stage_index: usize,
    stage: &Stage,
    metric: &str,
    primary: &[(u32, f64)],
    reference: Option<&[(u32, f64)]>,
    paired_comparison: bool,
    band: Option<(&[(u32, f64)], &[(u32, f64)])>,
    league_changes: &[u32],
    reference_changes: &[u32],
    short: bool,
) {
    let series = primary.iter().chain(reference.unwrap_or_default());
    let unit = ChartUnit::for_metric(t, stage, metric);
    let contact_fit = t.contact_gain_training();
    let use_stage_total = evolutionary_stage(&stage.id) || matches!(stage.id.as_str(), "rl_walk" | "rl_verify")
        || contact_fit && matches!(stage.id.as_str(), "oracle" | "target_pairs" | "seeded_verify");
    let span = series
        .clone()
        .map(|(step, _)| *step)
        .max()
        .unwrap_or(1)
        .max(t.chart_step.unwrap_or_default())
        .max(if use_stage_total { stage.total } else { 0 })
        .max(1);
    let mut limits = series
        .chain(band.into_iter().flat_map(|(lo, hi)| lo.iter().chain(hi)))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, v)| {
            (lo.min(*v), hi.max(*v))
        });
    if let Some(max) = unit.percent_max() {
        limits = (0., max);
    } else {
        let padding = ((limits.1 - limits.0) * 0.09).max(0.015);
        limits = (limits.0 - padding, limits.1 + padding);
        if unit == ChartUnit::Count {
            limits = (0., (limits.1.ceil()).max(1.));
        } else if metric.contains("loss") {
            limits.0 = limits.0.max(0.);
        }
    }
    let x = |step| 99. * step as f32 / span as f32;
    let y = |value: f64| {
        (((limits.1 - value) / (limits.1 - limits.0).max(0.001) * 98.) as f32).clamp(0., 98.)
    };
    let latest_step = primary
        .iter()
        .map(|(step, _)| *step)
        .max()
        .unwrap_or_default();
    let selected_step = t.chart_step.unwrap_or(latest_step);
    let recordings = plot_recordings(t, &stage.id, primary);
    let paired_finish_rates = paired_comparison && stage.id == "rl_verify";
    let names = if paired_comparison {
        ["Модель", "Обычные правила"]
    } else if reference.is_some() {
        ["A", "B"]
    } else {
        ["", ""]
    };
    p.spawn(row()).with_children(|p| {
        for (data, name, ink, boundaries) in [
            (primary, names[0], theme::CYAN, league_changes),
            (
                reference.unwrap_or_default(),
                names[1],
                theme::AMBER,
                reference_changes,
            ),
        ] {
            if let Some(&(step, last)) = data.last() {
                let first = data.first().unwrap().1;
                let change = if paired_finish_rates {
                    finish_count(step, last).map_or_else(|| unit.value(last, false),
                        |count| format!("{count}/{step}"))
                } else if paired_comparison {
                    unit.value(last, false)
                } else if name.is_empty() || data.len() == 1 {
                    if unit == ChartUnit::Count {
                        format!("Собрано {}", unit.value(last, false))
                    } else {
                        format!("Последнее значение {}", unit.value(last, false))
                    }
                } else if !boundaries.is_empty() {
                    format!(
                        "Первый {}  ·  последний {}",
                        unit.value(first, false),
                        unit.value(last, false)
                    )
                } else {
                    format!(
                        "{}  /  {}   Δ {}",
                        unit.value(first, false),
                        unit.value(last, false),
                        unit.change(last - first)
                    )
                };
                let legend = if name.is_empty() { change } else { format!("{name} · {change}") };
                text(p, t, legend, 14., ink);
            }
        }
        spacer(p);
        let note = if stage.id == "battle_probes" && metric != "decision_samples" {
            "Варианты сравниваются с обычными правилами"
        } else if unit == ChartUnit::Count {
            "Примеры для подбора весов"
        } else if contact_fit && stage.id == "target_pairs" && metric == "holdout" {
            "Очки на учебных картах, отложенных при подборе"
        } else if metric.contains("loss") {
            "Меньше — точнее на примерах"
        } else if band.is_some() {
            "Полоса — от худшего до лучшего кандидата"
        } else if evolutionary_stage(&stage.id) && metric == "champion" {
            "Балл лидера после оценки поколения"
        } else if metric.contains("win_rate") {
            "Ничья считается половиной победы"
        } else if paired_finish_rates && reference == Some(primary) {
            "Доли финишей совпадают"
        } else if paired_finish_rates {
            "Доли финишей на одних и тех же трассах"
        } else if stage.id == "rl_walk" && metric == "reward" {
            "Продвижение и финиш повышают награду, время снижает"
        } else if metric.ends_with("finish_rate") {
            "Доля завершённых маршрутов"
        } else {
            "Баллы текущего этапа"
        };
        text(p, t, note, 12., theme::MUTED);
    });
    p.spawn(Node {
        flex_grow: 1.,
        flex_basis: px(if short { 80 } else { 130 }),
        min_height: px(66),
        max_height: px(if short { 236 } else { 380 }),
        column_gap: px(8),
        ..default()
    })
    .with_children(|p| {
        p.spawn(Node {
            width: px(58),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::FlexEnd,
            ..column(0.)
        })
        .with_children(|p| {
            for value in [limits.1, (limits.1 + limits.0) * 0.5, limits.0] {
                text(
                    p,
                    t,
                    unit.value(value, true),
                    12.,
                    theme::MUTED,
                );
            }
        });
        p.spawn((
            Node {
                flex_grow: 1.,
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|p| {
            for n in 0..=4 {
                mark(p, 0., n as f32 * 24.5, percent(100), px(1), GRID);
                mark(p, n as f32 * 24.75, 0., px(1), percent(100), GRID);
            }
            if let Some((lo, hi)) = band {
                let skip = lo.len().div_ceil(60).max(1);
                for ((step, min), (_, max)) in lo.iter().zip(hi).step_by(skip) {
                    mark(
                        p,
                        x(*step),
                        y(*max),
                        px(4),
                        percent((y(*min) - y(*max)).max(0.)),
                        SELECTED,
                    );
                }
            }
            for step in league_changes {
                mark(
                    p,
                    x(*step),
                    0.,
                    px(1),
                    percent(98),
                    theme::AMBER.with_alpha(0.35),
                );
            }
            mark(
                p,
                x(selected_step),
                0.,
                px(1),
                percent(100),
                theme::CYAN.with_alpha(0.54),
            );
            for (points, ink, boundaries) in [
                (
                    reference.unwrap_or_default(),
                    theme::AMBER,
                    reference_changes,
                ),
                (primary, theme::CYAN, league_changes),
            ] {
                let bucket_size = points.len().div_ceil(72).max(1);
                let mut previous = None;
                for bucket in points.chunks(bucket_size) {
                    let &(step, value) = bucket.last().unwrap();
                    let point = Vec2::new(x(step), y(value));
                    if let Some((previous_step, previous_point)) = previous {
                        if !boundaries
                            .iter()
                            .any(|boundary| previous_step <= *boundary && *boundary < step)
                        {
                            segment(p, previous_point, point, ink);
                        }
                    }
                    previous = Some((step, point));
                    if bucket.len() > 1 {
                        let (top, bottom) = bucket.iter().fold(
                            (f32::INFINITY, f32::NEG_INFINITY),
                            |(top, bottom), (_, v)| (top.min(y(*v)), bottom.max(y(*v))),
                        );
                        mark(
                            p,
                            x(step),
                            top,
                            px(2),
                            percent(bottom - top),
                            ink.with_alpha(0.43),
                        );
                    }
                    mark(p, x(step), y(value), px(4), px(4), ink);
                }
                if let Some((_, value)) =
                    points.iter().rev().find(|(step, _)| *step == selected_step)
                {
                    mark(p, x(selected_step), y(*value), px(6), px(6), ink);
                }
            }
            let mut steps: Vec<_> = primary.iter().map(|(step, _)| *step).collect();
            steps.sort_unstable();
            steps.dedup();
            plot_target(p, Plot { target: PlotTarget::Stage(stage_index), span, steps });
        });
    });
    p.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::left(px(66)),
        ..row()
    })
    .with_children(|p| {
        text(p, t, "0", 12., theme::MUTED);
        text(
            p,
            t,
            match stage.id.as_str() {
                "oracle" if contact_fit => "Проверено арен",
                "target_pairs" if contact_fit => "Вариант весов",
                "seeded_verify" if contact_fit => "Сыграно боёв",
                "seeded_verify" if t.selected.live_battle_verification() => "Проверено пар",
                "qat" => "Эпоха",
                "league" | "nav_cma" => "Поколение",
                "rl_walk" => "Попытка",
                "rl_battle" => "Раунд",
                "battle_probes" => "Проверено арен",
                "battle_warmup" => "Подбор весов",
                "rl_verify" => "Проверено трасс",
                id if id.starts_with("pycma") => "Поколение",
                _ => "Замер",
            },
            12.,
            theme::MUTED,
        );
        text(p, t, span.to_string(), 12., theme::MUTED);
    });
    let key = (stage.id.clone(), selected_step);
    p.spawn((
        Node {
            padding: UiRect::axes(px(8), px(5)),
            ..row()
        },
        BackgroundColor(BACKGROUND),
    ))
    .with_children(|p| {
        let step_unit = match stage.id.as_str() {
            "oracle" if contact_fit => "Арена",
            "target_pairs" if contact_fit => "Вариант весов",
            "seeded_verify" if contact_fit => "Бой",
            "seeded_verify" if t.selected.live_battle_verification() => "Пара боёв",
            "qat" => "Эпоха",
            "rl_walk" => "Попытка",
            "rl_battle" => "Раунд",
            "battle_probes" => "Арена",
            "rl_verify" => "Трасса",
            id if id != "verify" && t.selected.generations.contains_key(&key) => "Поколение",
            _ => "Замер",
        };
        let step_label = if stage.id == "battle_warmup" {
            if selected_step == 0 { "До подбора".into() } else { "После подбора".into() }
        } else {
            format!("{step_unit} {selected_step}")
        };
        text(p, t, step_label, 14., theme::CYAN);
        if primary.len() > 1 {
            button(
                p,
                t,
                "‹",
                Action::StepPlot(-1),
                false,
                primary.iter().any(|(step, _)| *step < selected_step),
            );
            button(
                p,
                t,
                "›",
                Action::StepPlot(1),
                false,
                primary.iter().any(|(step, _)| *step > selected_step),
            );
        }
        for (points, name, ink) in [
            (primary, names[0], theme::TEXT),
            (reference.unwrap_or_default(), names[1], theme::AMBER),
        ] {
            if let Some((_, value)) = points.iter().rev().find(|(step, _)| *step == selected_step) {
                if paired_finish_rates && t.chart_step.is_none() {
                    continue;
                }
                let value = if paired_finish_rates {
                    finish_count(selected_step, *value).map_or_else(|| unit.value(*value, false),
                        |count| format!("{count}/{selected_step}"))
                } else {
                    unit.value(*value, false)
                };
                text(
                    p,
                    t,
                    if name.is_empty() { value } else { format!("{name} · {value}") },
                    14.,
                    ink,
                );
            }
        }
        spacer(p);
        if let Some(generation) = t.selected.generations.get(&key) {
            if generation.expected > 0 || !generation.candidates.is_empty() {
                button(
                    p,
                    t,
                    "Кандидаты",
                    Action::InspectGeneration(Tab::Population, stage_index, selected_step),
                    true,
                    true,
                );
            }
            if !generation.matches.is_empty() {
                button(
                    p,
                    t,
                    "Матчи",
                    Action::InspectGeneration(Tab::Matches, stage_index, selected_step),
                    false,
                    true,
                );
            }
        }
        if t.chart_step.is_some() {
            let latest = match stage.id.as_str() {
                "rl_walk" => "Последняя попытка",
                "rl_verify" => "Последняя трасса",
                id if evolutionary_stage(id) => "Последнее поколение",
                _ => "Последний замер",
            };
            button(p, t, latest, Action::FollowPlot, false, true);
        } else {
            text(
                p,
                t,
                "Клик по графику или клавиши со стрелками",
                12.,
                theme::MUTED,
            );
        }
    });
    if stage.id == "rl_verify" {
        if let Some(course) = selected_step.checked_sub(1).map(|index| index as usize) {
            let model = t.course_check(course, "candidate");
            let rules = t.course_check(course, "rules");
            if model.is_some() || rules.is_some() {
                p.spawn(row()).with_children(|p| {
                    if let Some((index, _)) = model {
                        button(p, t, "Смотреть модель", Action::BattleSample(index), false, true);
                    }
                    if let Some((index, _)) = rules {
                        button(p, t, "Смотреть правила", Action::BattleSample(index), false, true);
                    }
                });
            }
        }
    } else if let Some(recordings) = recordings.as_ref() {
        plot_recording_controls(p, t, stage_index, selected_step, recordings, &stage.id);
    }
}

pub(super) fn generation_keys(t: &Training) -> Vec<&(String, u32)> {
    let mut result: Vec<_> = t
        .selected
        .generations
        .iter()
        .filter(|((stage, _), generation)| {
            if stage == "seeded_verify" {
                return false;
            }
            if t.tab == Tab::Matches {
                !generation.matches.is_empty()
            } else {
                generation.expected > 0 || !generation.candidates.is_empty()
            }
        })
        .map(|(key, _)| key)
        .collect();
    result.sort_by_key(|(stage, step)| {
        (
            t.selected
                .stages
                .iter()
                .position(|s| s.id == *stage)
                .unwrap_or(usize::MAX),
            *step,
        )
    });
    result
}

pub(super) fn generation(t: &Training) -> Option<(&(String, u32), &Generation)> {
    let keys = generation_keys(t);
    let key = t
        .generation
        .as_ref()
        .filter(|key| keys.contains(key))
        .or_else(|| keys.last().copied())?;
    t.selected.generations.get_key_value(key)
}

fn paging(p: &mut ChildSpawnerCommands, t: &Training, total: usize, rows: usize) {
    paging_at(p, t, total, rows, t.page);
}

fn paging_at(p: &mut ChildSpawnerCommands, t: &Training, total: usize, rows: usize, page: usize) {
    let pages = total.div_ceil(rows).max(1);
    let current = page.min(pages - 1);
    p.spawn(row()).with_children(|p| {
        if pages > 10 {
            button(p, t, "Первая", Action::Page(0), false, current > 0);
            button(
                p,
                t,
                "−10",
                Action::Page(current.saturating_sub(10)),
                false,
                current >= 10,
            );
        }
        button(
            p,
            t,
            "‹",
            Action::Page(current.saturating_sub(1)),
            false,
            current > 0,
        );
        text(
            p,
            t,
            format!("{} / {pages}  ·  {total} записей", current + 1),
            12.,
            theme::MUTED,
        );
        button(
            p,
            t,
            "›",
            Action::Page(current + 1),
            false,
            current + 1 < pages,
        );
        if pages > 10 {
            button(
                p,
                t,
                "+10",
                Action::Page(current + 10),
                false,
                current + 10 < pages,
            );
            button(
                p,
                t,
                "Последняя",
                Action::Page(pages - 1),
                false,
                current + 1 < pages,
            );
        }
    });
}

#[derive(Default)]
pub(super) struct MatchResults {
    counts: [usize; 3],
    score: f64,
    failed: usize,
}

impl MatchResults {
    fn add(&mut self, record: &super::data::Match) {
        self.counts[(1 - record.outcome.clamp(-1, 1)) as usize] += 1;
        self.score += record.score;
        self.failed += usize::from(record.details.as_ref().is_some_and(|detail| detail.failed));
    }

    fn mean(&self) -> f64 {
        self.score / self.counts.iter().sum::<usize>().max(1) as f64
    }
}

pub(super) fn opponent_results<'a>(
    generation: &'a Generation,
    candidate: Option<&str>,
) -> BTreeMap<&'a str, MatchResults> {
    let mut results: BTreeMap<_, MatchResults> = BTreeMap::new();
    for record in generation
        .matches
        .iter()
        .filter(|record| candidate.is_none_or(|id| record.id == id))
    {
        results
            .entry(record.opponent.as_str())
            .or_default()
            .add(record);
    }
    results
}

fn opponent_name(id: &str) -> &str {
    if id == "Rules" { "Правила" } else { id }
}

fn match_report(
    p: &mut ChildSpawnerCommands,
    t: &Training,
    record: &super::data::Match,
    detail: &super::data::MatchDetail,
) {
    p.spawn((box_node(4., 7.), BackgroundColor(BACKGROUND), BorderColor::all(GRID))).with_children(|p| {
        text(p, t, format!("{} · {} против {}", arena_name(&record.arena), record.id, opponent_name(&record.opponent)), 14., theme::CYAN);
        if detail.failed {
            text(p, t, format!("Симуляция завершилась с ошибкой. В отбор пошёл штраф {:+.1}.", record.score), 14., theme::DANGER_TEXT);
            return;
        }
        let [alive, rival_alive] = detail.alive;
        let [damage, rival_damage] = detail.damage.map(|value| value * 100.);
        let armed = detail.armed.map(|[a, b]| format!("  ·  Вооружены {a} / {b}")).unwrap_or_default();
        text(p, t, format!("Кандидат / соперник   ·   Выжили {alive} / {rival_alive}{armed}   ·   Получили урон {damage:.0}% / {rival_damage:.0}%"), 14., theme::TEXT);
        if let Some([survival, weapons, damage, outcome]) = detail.score_parts {
            text(p, t, format!("Баллы   ·   Выжившие {survival:+.1}   ·   Оружие {weapons:+.1}   ·   Урон {damage:+.1}   ·   Исход {outcome:+.1}   =   {:+.1}", record.score), 14., theme::LAVENDER);
        }
    });
}

fn match_outcome(record: &super::data::Match) -> (&'static str, Color) {
    match (
        record.outcome,
        record.details.as_ref().is_some_and(|detail| detail.failed),
    ) {
        (_, true) => ("Сбой", theme::DANGER_TEXT),
        (1, false) => ("Победа", GREEN),
        (0, false) => ("Ничья", theme::MUTED),
        (-1, false) => ("Поражение", theme::DANGER_TEXT),
        _ => ("Исход неизвестен", theme::MUTED),
    }
}

fn candidate_recordings<'a>(
    t: &'a Training,
    stage: &str,
    step: u32,
) -> BTreeMap<&'a str, Vec<usize>> {
    let mut recordings: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    if evolutionary_stage(stage) {
        for index in t.battle_samples(false).rev() {
            let artifact = &t.selected.artifacts[index];
            if artifact.2 == stage && artifact.3 == step
                && matches!(artifact.4.as_str(), "battle-attempt" | "walking-attempt")
            {
                if let Some(id) = t.selected.attempts.get(&artifact.0).and_then(|attempt| attempt.candidate.as_deref()) {
                    recordings.entry(id).or_default().push(index);
                }
            }
        }
    }
    recordings
}

fn candidate_recording_list(p: &mut ChildSpawnerCommands, t: &Training, recordings: &[usize]) {
    let rows = 4;
    let pages = recordings.len().div_ceil(rows).max(1);
    let page = t.candidate_recording_page.min(pages - 1);
    p.spawn((box_node(4., 7.), BackgroundColor(SURFACE), BorderColor::all(GRID))).with_children(|p| {
        for &index in recordings.iter().skip(page * rows).take(rows) {
            let artifact = &t.selected.artifacts[index];
            p.spawn(Node { flex_wrap: FlexWrap::NoWrap, ..row() }).with_children(|p| {
                button(p, t, "3D", Action::BattleSample(index), false, true);
                text(p, t, clean_watch_label(&artifact.1), 13., theme::TEXT);
            });
        }
        if pages > 1 {
            p.spawn(row()).with_children(|p| {
                button(p, t, "‹", Action::CandidateRecordingPage(page.saturating_sub(1)), false, page > 0);
                text(p, t, format!("{} из {pages}", page + 1), 12., theme::MUTED);
                button(p, t, "›", Action::CandidateRecordingPage(page + 1), false, page + 1 < pages);
            });
        }
    });
}

fn table(p: &mut ChildSpawnerCommands, t: &Training, matches: bool, short: bool) {
    let Some((key, generation)) = generation(t) else {
        let message = if matches {
            "Матчи появляются по мере оценки кандидатов боевой лиги. Результаты ходьбы и навигации по картам находятся в «Проверке»."
        } else {
            "Кандидаты появятся на этапе отбора CMA-ES, когда симулятор оценит первое поколение."
        };
        text(p, t, message, 14., theme::MUTED);
        return;
    };
    let keys = generation_keys(t);
    let current = keys.iter().position(|k| *k == key).unwrap_or(0);
    let rows = if matches {
        match_rows(short, generation)
    } else if short {
        6
    } else {
        11
    };
    p.spawn(row()).with_children(|p| {
        button(
            p,
            t,
            "‹",
            Action::Generation(current.saturating_sub(1)),
            false,
            current > 0,
        );
        let unit = if key.0 == "verify" {
            if key.1 == 1 {
                "знакомые арены".into()
            } else {
                "новые арены".into()
            }
        } else if key.1 == 0 {
            "модель после QAT".into()
        } else {
            format!("поколение {}", key.1)
        };
        heading(p, t, format!("{} · {unit}", stage_name(&key.0)));
        button(
            p,
            t,
            "›",
            Action::Generation(current + 1),
            false,
            current + 1 < keys.len(),
        );
        button(
            p,
            t,
            "Последнее",
            Action::Latest,
            t.generation.is_none(),
            true,
        );
        let has_chart = t
            .selected
            .stages
            .iter()
            .any(|stage| stage.id == key.0 && !stage.series.is_empty());
        button(p, t, "На графике", Action::ShowChart, false, has_chart);
        if !matches && !generation.matches.is_empty() {
            let stage = t.selected.stages.iter().position(|stage| stage.id == key.0);
            if let Some(stage) = stage {
                button(
                    p,
                    t,
                    "Матчи поколения",
                    Action::InspectGeneration(Tab::Matches, stage, key.1),
                    false,
                    true,
                );
            }
        }
    });
    if matches {
        let filter = t.candidate.as_deref();
        let matched: Vec<_> = generation
            .matches
            .iter()
            .enumerate()
            .filter(|(_, m)| filter.is_none_or(|name| name == m.id))
            .filter(|(_, m)| t.opponent.as_ref().is_none_or(|name| *name == m.opponent))
            .collect();
        if let Some(filter) = filter {
            p.spawn(row()).with_children(|p| {
                let rank = generation
                    .candidates
                    .iter()
                    .find(|candidate| candidate.id == filter)
                    .map(|candidate| format!("#{} · ", candidate.rank))
                    .unwrap_or_default();
                text(p, t, format!("{rank}Кандидат {filter}"), 14., theme::CYAN);
                button(p, t, "К рейтингу", Action::BackToCandidates, false, true);
                button(p, t, "Все матчи поколения", Action::AllMatches, false, true);
            });
        }
        let results = opponent_results(generation, filter);
        if results.len() > 1 {
            let selected_opponent = t
                .opponent
                .as_ref()
                .and_then(|id| results.keys().position(|name| *name == id));
            let start = selected_opponent.unwrap_or(0) / 3 * 3;
            p.spawn(row()).with_children(|p| {
                button(
                    p,
                    t,
                    "Все соперники",
                    Action::Opponent(None),
                    selected_opponent.is_none(),
                    true,
                );
                if start > 0 {
                    button(p, t, "‹", Action::Opponent(Some(start - 1)), false, true);
                }
                for (i, (opponent, stats)) in results.iter().enumerate().skip(start).take(3) {
                    let [wins, draws, losses] = stats.counts;
                    button(
                        p,
                        t,
                        format!(
                            "{} · побед {wins}/{}",
                            opponent_name(opponent),
                            wins + draws + losses
                        ),
                        Action::Opponent(Some(i)),
                        selected_opponent == Some(i),
                        true,
                    );
                }
                if start + 3 < results.len() {
                    button(p, t, "›", Action::Opponent(Some(start + 3)), false, true);
                }
            });
        }
        let mut score = MatchResults::default();
        for (_, record) in &matched {
            score.add(record);
        }
        let [wins, draws, losses] = score.counts;
        let errors = if score.failed == 0 {
            String::new()
        } else {
            format!("  ·  Сбоев со штрафом {}", score.failed)
        };
        text(
            p,
            t,
            format!(
                "Победы {wins}  ·  Ничьи {draws}  ·  Поражения {losses}  ·  Средний балл {:+.1}{errors}",
                score.mean()
            ),
            14.,
            theme::TEXT,
        );
        let offset = t.page.min(matched.len().saturating_sub(1) / rows) * rows;
        for &(index, m) in matched.iter().skip(offset).take(rows) {
            let (outcome, color) = match_outcome(m);
            let side = if m.side == "Allied" {
                "A"
            } else if m.side == "Enemy" {
                "B"
            } else {
                &m.side
            };
            p.spawn((
                Node {
                    padding: UiRect::axes(px(7), px(3)),
                    ..row()
                },
                BackgroundColor(BACKGROUND),
            ))
            .with_children(|p| {
                text(p, t, &m.id, 14., theme::CYAN);
                let opponent = opponent_name(&m.opponent);
                text(
                    p,
                    t,
                    format!(
                        "против {opponent} · {} · сторона {side}",
                        arena_name(&m.arena)
                    ),
                    14.,
                    theme::TEXT,
                );
                if m.split == "HOLDOUT" {
                    text(p, t, "Новая арена", 12., theme::AMBER);
                }
                spacer(p);
                text(p, t, format!("{outcome}   {:+.1}", m.score), 14., color);
                if key.0 == "verify" {
                    button(p, t, "A/B", Action::CompareVerifiedMatch(key.1, index), false, true);
                }
                if m.details.is_some() {
                    button(
                        p,
                        t,
                        "Разбор",
                        Action::MatchDetail(index),
                        t.match_detail == Some(index),
                        true,
                    );
                }
            });
        }
        paging(p, t, matched.len(), rows);
        if let Some((record, detail)) = t
            .match_detail
            .and_then(|i| generation.matches.get(i))
            .and_then(|record| record.details.as_ref().map(|detail| (record, detail)))
        {
            match_report(p, t, record, detail);
        }
    } else {
        let effective = if generation.expected == 0 {
            generation.candidates.len()
        } else {
            generation.expected
        };
        let label = if generation.objective == "score" {
            "Рейтинг по баллу отбора"
        } else {
            "Балл в симуляции"
        };
        text(
            p,
            t,
            format!(
                "{label} · Оценено {} из {effective}",
                generation.candidates.len()
            ),
            14.,
            theme::MUTED,
        );
        let offset = t
            .page
            .min(generation.candidates.len().saturating_sub(1) / rows)
            * rows;
        let matched_ids: std::collections::BTreeSet<_> = generation
            .matches
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        let candidate_recordings = candidate_recordings(t, &key.0, key.1);
        for (i, c) in generation
            .candidates
            .iter()
            .enumerate()
            .skip(offset)
            .take(rows)
        {
            let recordings = candidate_recordings.get(c.id.as_str());
            let expanded = t.candidate.as_deref() == Some(c.id.as_str());
            p.spawn((
                Node {
                    padding: UiRect::axes(px(7), px(3)),
                    ..row()
                },
                BackgroundColor(BACKGROUND),
            ))
            .with_children(|p| {
                text(
                    p,
                    t,
                    format!("#{:02}    {}", c.rank, c.id),
                    14.,
                    if c.rank == 1 {
                        theme::CYAN
                    } else {
                        theme::TEXT
                    },
                );
                let score_label = if generation.objective == "score" { "Отбор" } else { "Балл" };
                text(
                    p,
                    t,
                    format!("{score_label} {}", short_number(c.score)),
                    14.,
                    theme::TEXT,
                );
                text(p, t, metrics_line(&c.values, key.0 == "league"), 12., theme::MUTED);
                if let Some(parent) = &c.parent {
                    text(p, t, format!("От {parent}"), 12., theme::LAVENDER);
                }
                spacer(p);
                if matched_ids.contains(c.id.as_str()) {
                    button(p, t, "Матчи", Action::Candidate(i), false, true);
                }
                if let Some(recordings) = recordings {
                    button(p, t, format!("Записи ({})", recordings.len()),
                        Action::CandidateRecordings(i), expanded, true);
                }
            });
            if let Some(recordings) = recordings.filter(|_| expanded) {
                candidate_recording_list(p, t, recordings);
            }
        }
        paging(p, t, generation.candidates.len(), rows);
    }
}

fn reports(p: &mut ChildSpawnerCommands, t: &Training, short: bool) {
    let run = &t.selected;
    if let Some(m) = t.manifest_for(run) {
        let versions = m
            .packages
            .iter()
            .map(|(key, value)| format!("{key} {value}"))
            .collect::<Vec<_>>()
            .join("  ·  ");
        text(
            p,
            t,
            format!(
                "Seed {}  ·  CPU {}  ·  Python {}  ·  {versions}",
                m.seed, m.threads, m.python
            ),
            12.,
            theme::MUTED,
        );
        if !short {
            let hash = |hash: &Option<String>| {
                hash.as_ref()
                    .map(|hash| hash.chars().take(12).collect::<String>())
                    .unwrap_or_default()
            };
            text(
                p,
                t,
                format!(
                    "Симулятор {}   ·   Базовые веса {}",
                    hash(&m.worker_sha256),
                    hash(&m.base_sha256)
                ),
                12.,
                theme::MUTED,
            );
        }
    }
    for (_, passed, message) in run.gates.iter().rev().take(1) {
        text(
            p,
            t,
            if *passed {
                "Критерии для допуска модели пройдены"
            } else {
                "Критерии для допуска модели не пройдены"
            },
            14.,
            if *passed { GREEN } else { theme::AMBER },
        );
        if !*passed {
            text(
                p,
                t,
                message.chars().take(180).collect::<String>(),
                12.,
                theme::MUTED,
            );
        }
    }
    let artifacts = run.artifacts.len();
    let evaluations = run.evaluations.len();
    let rows = if short { 4 } else { 6 };
    let offset = t
        .page
        .min((artifacts + evaluations).saturating_sub(1) / rows)
        * rows;
    let start_artifacts = offset.min(artifacts);
    let end_artifacts = (offset + rows).min(artifacts);
    for index in start_artifacts..end_artifacts {
        let i = artifacts - 1 - index;
        let (path, label, stage, step, kind) = &run.artifacts[i];
        p.spawn(row()).with_children(|p| {
            button(
                p,
                t,
                path.to_string_lossy(),
                Action::Open(i),
                kind == "checkpoint",
                true,
            );
            let preview = match t.trainer_for(run) {
                Some("walking" | "navigation") => {
                    Some(("Прогнать в 3D", Action::SpatialOpen(Some(i))))
                }
                Some("battle") => Some(("3D бой", Action::BattleOpen(Some(i)))),
                _ => None,
            };
            if kind == "checkpoint" {
                if let Some((label, action)) = preview {
                    button(p, t, label, action, false, true);
                }
            } else if super::is_attempt_kind(kind)
                || matches!(kind.as_str(), "battle-preview" | "battle-league")
            {
                button(
                    p,
                    t,
                    "Смотреть запись",
                    Action::BattleSample(i),
                    false,
                    true,
                );
            }
            let step = if *step > 0 {
                format!(" · {} {step}", stage_name(stage))
            } else {
                String::new()
            };
            text(p, t, format!("{label}{step}"), 14., theme::MUTED);
        });
    }
    for (_, _, id, split, values) in run
        .evaluations
        .iter()
        .skip(offset.saturating_sub(artifacts))
        .take(rows - (end_artifacts - start_artifacts))
    {
        p.spawn(row()).with_children(|p| {
            text(p, t, format!("{id}  ·  {split}"), 14., theme::CYAN);
            text(p, t, metrics_line(values, false), 14., theme::TEXT);
        });
    }
    if artifacts + evaluations > rows {
        paging(p, t, artifacts + evaluations, rows);
    }
    if artifacts == 0 && evaluations == 0 {
        text(
            p,
            t,
            "Чекпоинты и проверочные отчёты появятся по мере обучения.",
            14.,
            theme::MUTED,
        );
    }
    p.spawn(row()).with_children(|p| {
        heading(p, t, "Журнал тренера");
        button(
            p,
            t,
            "Открыть trainer.log",
            Action::Log,
            false,
            !run.log.is_empty(),
        );
    });
    for line in run
        .log
        .iter()
        .skip(run.log.len().saturating_sub(if short { 4 } else { 8 }))
    {
        text(p, t, line, 12., theme::MUTED);
    }
}
