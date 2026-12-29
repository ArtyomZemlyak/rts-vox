//! Global production publication. Selection never owns the queue or its screen anchor.
use super::*;
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use sim_core::blast::rail::DepotWait;

const DETAIL_DESKTOP_HEADER: usize = usize::MAX - 5;
const DETAIL_COMPACT_HEAD: usize = usize::MAX - 4;
const DETAIL_COMPACT_BAR: usize = usize::MAX - 3;
const DETAIL_DESKTOP_BAR: usize = usize::MAX - 2;
const DETAIL_DESKTOP_BODY: usize = usize::MAX - 1;
const DETAIL_PAGINATION: usize = usize::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub actor: usize,
    pub label: String,
    pub queue: Vec<RangeUnitKind>,
    pub progress: u64,
    work: Option<Work>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Work {
    Production {
        ticks: u32,
        build: u32,
        paid: u64,
        cost: u64,
    },
    Depot {
        ticks: u32,
        build: u32,
        paid: u64,
        cost: u64,
        wait: Option<DepotWait>,
    },
    Construction {
        delivered: u64,
        required: u64,
    },
}
impl Work {
    fn detail(&self) -> String {
        match *self {
            Self::Depot { wait: Some(wait), .. } => match wait {
                DepotWait::ShortTrack { needed_dm, .. } => format!("От депо нужно {}", depot_distance(needed_dm)),
                DepotWait::Occupied => "Освободите путь у депо".into(),
                DepotWait::Coupling { train } => format!("Ждёт сцепки с #{train}"),
            },
            Self::Depot { paid, cost, .. } => format!(
                "Оплачено {} / {} массы",
                economy_display::mass_cost(paid),
                economy_display::mass_cost(cost)
            ),
            Self::Production {
                ticks,
                build,
                paid,
                cost,
            } => format!(
                "Сборка {}% · оплата {}%",
                (u64::from(ticks) * 100 / u64::from(build.max(1))).min(100),
                (paid.saturating_mul(100) / cost.max(1)).min(100)
            ),
            Self::Construction {
                delivered,
                required,
            } => format!(
                "Масса: {} / {}",
                economy_display::mass_cost(delivered),
                economy_display::mass_cost(required)
            ),
        }
    }
    fn eta(&self) -> String {
        match *self {
            Self::Depot { ticks, build, wait, .. } => depot_time(ticks, build, wait),
            Self::Production { ticks, build, paid, cost } => production_time(ticks, build, paid, cost),
            Self::Construction {
                delivered,
                required,
            } => format!(
                "{}/{}",
                economy_display::mass_cost(delivered),
                economy_display::mass_cost(required)
            ),
        }
    }
    fn ready(&self) -> bool {
        matches!(
            *self,
            Self::Production {
                ticks,
                build,
                paid,
                cost
            } if ticks >= build && paid >= cost
        )
    }
}

/// Only funded ticks complete. The last tick waits for a valid bay
/// and commits the remaining matter when the rolling stock can leave.
pub(super) fn depot_time(ticks: u32, build: u32, wait: Option<DepotWait>) -> String {
    if ticks.saturating_add(1) >= build {
        match wait {
            Some(DepotWait::ShortTrack { .. }) => "тесно",
            Some(DepotWait::Occupied) => "занято",
            Some(DepotWait::Coupling { .. }) => "сцепка",
            None => "выдача",
        }.into()
    } else {
        economy_display::seconds_mmss(u64::from(build - ticks), sim_core::TICKS_PER_SECOND as u64)
    }
}

pub(super) fn progress_percent(depot: bool, (ticks, build, paid, cost): (u32, u32, u64, u64)) -> u64 {
    let time = (u64::from(ticks) * 100 / u64::from(build.max(1))).min(100);
    if depot {
        time
    } else {
        time.min(paid.saturating_mul(100) / cost.max(1))
    }
}

pub(super) fn production_time(ticks: u32, build: u32, paid: u64, cost: u64) -> String {
    if ticks < build {
        economy_display::seconds_mmss(u64::from(build - ticks), sim_core::TICKS_PER_SECOND as u64)
    } else if paid < cost {
        "ждёт оплаты".into()
    } else {
        "готово".into()
    }
}

pub(super) fn lines_noun(n: usize) -> &'static str {
    let rem100 = n % 100;
    let rem10 = n % 10;
    if (11..=14).contains(&rem100) {
        "ЛИНИЙ"
    } else if rem10 == 1 {
        "ЛИНИЯ"
    } else if (2..=4).contains(&rem10) {
        "ЛИНИИ"
    } else {
        "ЛИНИЙ"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Future {
    kind: RangeUnitKind,
    count: usize,
}
fn upcoming(queue: &[RangeUnitKind]) -> (Vec<Future>, usize) {
    if queue.len() < 2 {
        return (Vec::new(), 0);
    }
    let mut groups: Vec<Future> = Vec::with_capacity(2);
    let mut remaining = 0;
    for &kind in queue.iter().skip(1) {
        if remaining > 0 {
            remaining += 1;
            continue;
        }
        if let Some(last) = groups.last_mut().filter(|g| g.kind == kind) {
            last.count += 1;
        } else if groups.len() < 2 {
            groups.push(Future { kind, count: 1 });
        } else {
            remaining = 1;
        }
    }
    (groups, remaining)
}

#[derive(Component)]
pub struct FutureSlot(usize);
#[derive(Component)]
pub struct HeadThumb;
#[derive(Component)]
pub struct CompactThumb;
#[derive(Component)]
pub struct FutureThumb(usize);
#[derive(Component)]
pub(crate) struct ThumbNode;
#[derive(Component)]
pub(crate) struct DisclosureChevron;

pub(super) fn collect(sim: &BlastRange) -> Vec<Line> {
    // Lightweight active-site publication has no assigned-drone census or voxel reads.
    let sites: BTreeMap<_, _> = sim
        .construction_progress_views()
        .filter(|s| s.allied)
        .map(|s| (s.id, s))
        .collect();
    let building_units: std::collections::BTreeSet<_> =
        sites.values().filter_map(|s| s.unit).collect();
    let mut lines: Vec<_> = sim
        .production_lines()
        .into_iter()
        .filter_map(|actor| {
            let u = sim.units.get(actor)?;
            if !u.status.alive || !sim.allied(actor) || building_units.contains(&actor) {
                return None;
            }
            let queue = sim.production_queue(actor).unwrap_or_default();
            let current = sim.production_progress(actor);
            let depot = u.kind == RangeUnitKind::RailDepot;
            let progress = current.map_or(0, |p| progress_percent(depot, p));
            let work = current.map(|(ticks, build, paid, cost)| {
                if depot {
                    Work::Depot { ticks, build, paid, cost, wait: sim.rail_depot_wait(actor) }
                } else {
                    Work::Production { ticks, build, paid, cost }
                }
            });
            Some(Line {
                actor,
                label: format!("{} {:02}", name(u.kind), actor + 1),
                queue,
                progress,
                work,
            })
        })
        .collect();
    let mut represented = std::collections::BTreeSet::new();
    if !sites.is_empty() {
        for (actor, u) in sim.units.iter().enumerate().filter(|(i, u)| {
            u.status.alive
                && sim.allied(*i)
                && matches!(u.kind, RangeUnitKind::Commander | RangeUnitKind::SkobaDrone)
        }) {
            let plans: Vec<_> = sim
                .order_queue(actor)
                .into_iter()
                .filter_map(|p| match p.order {
                    sim_core::blast::battle::Order::Build(id) => sites.get(&id),
                    _ => None,
                })
                .filter(|s| represented.insert(s.id))
                .collect();
            if let Some(first) = plans.first() {
                lines.push(Line {
                    actor,
                    label: format!("План · {} {:02}", name(u.kind), actor + 1),
                    queue: plans.iter().map(|s| s.kind).collect(),
                    progress: (first.delivered.saturating_mul(100) / first.required.max(1))
                        .min(100),
                    work: Some(Work::Construction {
                        delivered: first.delivered,
                        required: first.required,
                    }),
                });
            }
        }
        for site in sites.values().filter(|s| !represented.contains(&s.id)) {
            lines.push(Line {
                actor: site.unit.unwrap_or(usize::MAX),
                label: format!("Стройка {:02}", site.id + 1),
                queue: vec![site.kind],
                progress: (site.delivered.saturating_mul(100) / site.required.max(1)).min(100),
                work: Some(Work::Construction {
                    delivered: site.delivered,
                    required: site.required,
                }),
            });
        }
    }
    lines.sort_by(|a, b| a.actor.cmp(&b.actor).then(a.label.cmp(&b.label)));
    lines
}

#[derive(Resource, Default)]
pub struct State {
    pub expanded: bool,
    user_toggled: bool,
    drawer_expanded: bool,
    compact_collapsed_gen: Option<u64>,
    revision: u64,
    page: usize,
    shown_generation: Option<u64>,
    shown_head_actor: Option<usize>,
    shown_actors: Vec<usize>,
    lines: Vec<Line>,
}
#[derive(Component)]
pub struct Root;

pub(crate) fn panel_width(viewport: Vec2) -> f32 {
    (viewport.x * 0.28).clamp(256., 360.)
}

impl State {
    pub fn motion_revision(&self) -> u64 {
        self.revision
    }
    pub fn motion_snapshot(
        &self,
    ) -> impl Iterator<Item = (usize, Option<usize>, usize, u64)> + '_ {
        self.lines
            .iter()
            .filter(|l| l.actor != usize::MAX)
            .map(|l| {
                (
                    l.actor,
                    l.queue.first().map(|k| k.index()),
                    l.queue.len(),
                    l.progress,
                )
            })
    }
    pub fn initial(expanded: bool) -> Self {
        Self {
            expanded,
            user_toggled: expanded,
            ..default()
        }
    }
}
#[derive(Component)]
pub struct Detail(usize);
#[derive(Component, Clone, Copy)]
pub enum Caption {
    Header,
    CompactLine,
    Producer,
    Summary,
    Eta,
    Next,
    Upcoming(usize),
    Detail(usize),
    Page,
}
#[derive(Component)]
pub struct Meter(usize);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Toggle,
    Page(i32),
    Select(usize),
    HeadActor,
    ChipActor(usize),
}

fn label(p: &mut ChildSpawnerCommands, f: &TextFont, caption: Caption, color: Color) {
    let base = if matches!(caption, Caption::Header | Caption::Summary | Caption::CompactLine) {
        f.clone()
    } else {
        theme::data_font(f)
    };
    let size = if matches!(caption, Caption::Summary) {
        16.0
    } else if matches!(caption, Caption::CompactLine | Caption::Detail(_)) {
        13.0
    } else if matches!(
        caption,
        Caption::Header
            | Caption::Producer
            | Caption::Next
            | Caption::Upcoming(_)
            | Caption::Eta
    ) {
        12.5
    } else {
        14.0
    };
    let mut e = p.spawn((
        caption,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(size),
            ..base
        },
        TextColor(color),
        Pickable::IGNORE,
    ));
    if matches!(caption, Caption::Header) {
        e.insert((bevy::text::LetterSpacing::Px(1.2), TextLayout::no_wrap()));
    } else if matches!(
        caption,
        Caption::CompactLine | Caption::Summary | Caption::Upcoming(_) | Caption::Eta
    ) {
        e.insert(TextLayout::no_wrap());
    }
    let id = e.id();
    if matches!(caption, Caption::Next | Caption::Producer) {
        p.commands()
            .entity(id)
            .insert((Detail(DETAIL_DESKTOP_BODY), Node::default()));
    }
}

fn control(p: &mut ChildSpawnerCommands, f: &TextFont, value: &str, action: Control) {
    p.spawn((
        Button,
        theme::Style::Pixel,
        action,
        RelativeCursorPosition::default(),
        Node {
            padding: UiRect::axes(px(7), px(2)),
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        p.spawn((
            Text::new(value),
            TextFont {
                font_size: FontSize::Px(13.0),
                ..f.clone()
            },
            TextColor(theme::CYAN),
            Pickable::IGNORE,
        ));
    });
}

fn focus_producer(scene: &mut Scene, edit: &mut Workshop, actor: usize) {
    if !scene
        .sim
        .units
        .get(actor)
        .is_some_and(|u| u.status.alive && scene.sim.allied(actor))
    {
        return;
    }
    edit.select_battle_unit(&scene.sim, actor, false);
    if let Some(u) = scene.sim.units.get(actor) {
        let target = Vec2::new(
            u.motion.pos[0].to_f64_lossy() as f32,
            u.motion.pos[2].to_f64_lossy() as f32,
        );
        let gun_at = scene.sim.gun.at;
        let map_size = scene.sim.size();
        edit.pan_to_world(scene.generation, &mut scene.view, target, gun_at, map_size);
    }
}

fn cancel_producer_order(scene: &mut Scene, actor: usize) -> bool {
    if !scene
        .sim
        .units
        .get(actor)
        .is_some_and(|u| u.status.alive && scene.sim.allied(actor))
    {
        return false;
    }
    if !scene
        .sim
        .production_queue(actor)
        .unwrap_or_default()
        .is_empty()
    {
        if scene.sim.execute_command(Command::Cancel { actor }).accepted() {
            scene.notice = "Последний заказ завода отменён".into();
            return true;
        }
    } else if !scene.sim.order_queue(actor).is_empty()
        && scene
            .sim
            .execute_command(Command::CancelLastOrder { actor })
            .accepted()
    {
        scene.notice = "Последний план стройки отменён".into();
        return true;
    }
    false
}

pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    commands.init_resource::<State>();
    commands
        .spawn((
            Root,
            panel::PanelRoot,
            panel::HitIsland,
            theme::Style::Pixel,
            ui_motion::Target::panel(ui_motion::Role::Panel),
            RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            GlobalZIndex(24),
            Node {
                position_type: PositionType::Absolute,
                right: px(16),
                top: px(12),
                width: px(360),
                padding: UiRect::axes(px(11), px(8)),
                row_gap: px(4),
                flex_direction: FlexDirection::Column,
                border: UiRect::ZERO,
                display: Display::None,
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS),
            BorderColor::all(Color::NONE),
            FocusPolicy::Block,
        ))
        .with_children(|p| {
            theme::corners(p);
            p.spawn((
                Button,
                theme::Style::Pixel,
                Control::Toggle,
                RelativeCursorPosition::default(),
                Node {
                    width: percent(100),
                    min_height: px(20),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                },
                BackgroundColor(Color::NONE),
            ))
            .with_children(|p| {
                p.spawn((
                    Detail(DETAIL_DESKTOP_HEADER),
                    Node {
                        align_items: AlignItems::Center,
                        min_width: px(0),
                        flex_grow: 1.,
                        overflow: Overflow::clip_x(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    label(p, font, Caption::Header, theme::CYAN);
                });
                p.spawn((
                    Detail(DETAIL_COMPACT_HEAD),
                    Node {
                        display: Display::None,
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        min_width: px(0),
                        flex_grow: 1.,
                        overflow: Overflow::clip_x(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        ThumbNode,
                        CompactThumb,
                        ImageNode::default(),
                        Node {
                            width: px(34),
                            height: px(18),
                            flex_shrink: 0.,
                            display: Display::None,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                    label(p, font, Caption::CompactLine, theme::TEXT);
                });
                p.spawn((
                    DisclosureChevron,
                    super::StaticIcon::ChevronDown,
                    ImageNode {
                        color: theme::MUTED,
                        ..default()
                    },
                    UiTransform::default(),
                    Node {
                        width: px(14),
                        height: px(14),
                        flex_shrink: 0.,
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
            });

            // Compact < 1480x780 2px AMBER progress rail along the bottom of the 28..32px strip.
            p.spawn((
                Detail(DETAIL_COMPACT_BAR),
                Node {
                    display: Display::None,
                    height: px(2),
                    width: percent(100),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Meter(0),
                    ui_motion::Progress::default(),
                    Node {
                        height: percent(100),
                        width: percent(0),
                        ..default()
                    },
                    BackgroundColor(theme::AMBER),
                    Pickable::IGNORE,
                ));
            });

            label(p, font, Caption::Producer, theme::MUTED);
            p.spawn((
                Detail(DETAIL_DESKTOP_BODY),
                Node {
                    width: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Button,
                    theme::Style::Pixel,
                    Control::HeadActor,
                    RelativeCursorPosition::default(),
                    Node {
                        width: percent(100),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: px(8),
                        padding: UiRect::axes(px(4), px(2)),
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                ))
                .with_children(|p| {
                    p.spawn((
                        Node {
                            align_items: AlignItems::Center,
                            column_gap: px(8),
                            min_width: px(0),
                            flex_grow: 1.,
                            overflow: Overflow::clip_x(),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            ThumbNode,
                            HeadThumb,
                            ImageNode::default(),
                            Node {
                                width: px(48),
                                height: px(26),
                                flex_shrink: 0.,
                                display: Display::None,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        label(p, font, Caption::Summary, theme::TEXT);
                    });
                    label(p, font, Caption::Eta, theme::AMBER);
                });
            });
            p.spawn((
                Detail(DETAIL_DESKTOP_BAR),
                Node {
                    height: px(4),
                    width: percent(100),
                    border: UiRect::ZERO,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.015, 0.035, 0.055, 0.72)),
                BorderColor::all(Color::NONE),
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Meter(0),
                    ui_motion::Progress::default(),
                    optical_ui::Finish::pixel(4),
                    Node {
                        height: percent(100),
                        width: percent(0),
                        ..default()
                    },
                    BackgroundColor(theme::AMBER),
                    Pickable::IGNORE,
                ));
                for seg in 1..12 {
                    p.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: percent(seg as f32 * (100.0 / 12.0)),
                            top: px(0),
                            bottom: px(0),
                            width: px(1),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.010, 0.022, 0.036, 0.85)),
                        Pickable::IGNORE,
                    ));
                }
            });
            p.spawn((
                Detail(DETAIL_DESKTOP_BODY),
                Node {
                    min_height: px(30),
                    column_gap: px(6),
                    align_items: AlignItems::Center,
                    width: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                label(p, font, Caption::Next, theme::MUTED);
                for slot in 0..2 {
                    p.spawn((
                        Button,
                        theme::Style::Pixel,
                        Control::ChipActor(slot),
                        FutureSlot(slot),
                        RelativeCursorPosition::default(),
                        Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            height: px(30),
                            padding: UiRect::axes(px(6), px(2)),
                            column_gap: px(6),
                            border: UiRect::ZERO,
                            align_items: AlignItems::Center,
                            overflow: Overflow::clip_x(),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.022, 0.046, 0.070, 0.46)),
                        BorderColor::all(Color::NONE),
                    ))
                    .with_children(|p| {
                        theme::corners_card(p);
                        p.spawn((
                            ThumbNode,
                            FutureThumb(slot),
                            ImageNode::default(),
                            Node {
                                width: px(34),
                                height: px(18),
                                flex_shrink: 0.,
                                display: Display::None,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        label(p, font, Caption::Upcoming(slot), theme::TEXT);
                    });
                }
            });
            for i in 0..5 {
                p.spawn((
                    Detail(i),
                    Node {
                        display: Display::None,
                        row_gap: px(4),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(px(6)),
                        border: UiRect::left(px(2)),
                        width: percent(100),
                        ..default()
                    },
                    BackgroundColor(theme::BUTTON),
                    BorderColor::all(theme::FRAME),
                ))
                .with_children(|p| {
                    p.spawn((
                        Button,
                        theme::Style::Pixel,
                        Control::Select(i),
                        RelativeCursorPosition::default(),
                        Node {
                            width: percent(100),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                    ))
                    .with_children(|p| {
                        label(p, font, Caption::Detail(i), theme::TEXT);
                    });
                    p.spawn((
                        Node {
                            height: px(4),
                            width: percent(100),
                            ..default()
                        },
                        BackgroundColor(theme::FRAME),
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            Meter(i),
                            ui_motion::Progress::default(),
                            Node {
                                height: percent(100),
                                width: percent(0),
                                ..default()
                            },
                            BackgroundColor(theme::AMBER),
                            Pickable::IGNORE,
                        ));
                    });
                });
            }
            p.spawn((
                Detail(DETAIL_PAGINATION),
                Node {
                    column_gap: px(8),
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|p| {
                control(p, font, "‹", Control::Page(-1));
                label(p, font, Caption::Page, theme::MUTED);
                control(p, font, "›", Control::Page(1));
            });
        });
    super::queue_ui_icons_init(commands);
}

fn next(queue: &[RangeUnitKind]) -> String {
    if queue.len() < 2 {
        return "далее —".into();
    }
    let names: Vec<_> = queue.iter().skip(1).take(3).map(|&k| name(k)).collect();
    format!(
        "далее: {}{}",
        names.join(" › "),
        if queue.len() > 4 {
            format!(" · +{}", queue.len() - 4)
        } else {
            String::new()
        }
    )
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn refresh(
    mut state: ResMut<State>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    (menu, lab, pilot, hud): (
        Res<frontend::Menu>,
        Res<laboratory::Laboratory>,
        Res<pilot::Pilot>,
        Option<Res<panel::Panel>>,
    ),
    windows: Query<&Window>,
    (time, catalog, scale, mut mouse): (
        Option<Res<Time>>,
        Option<Res<Catalog>>,
        Option<Res<UiScale>>,
        Option<ResMut<ButtonInput<MouseButton>>>,
    ),
    (controls, hover_controls): (
        Query<(&Control, &Interaction), Changed<Interaction>>,
        Query<(&Control, &Interaction, Option<&RelativeCursorPosition>)>,
    ),
    mut roots: Query<
        &mut Node,
        (
            With<Root>,
            Without<Detail>,
            Without<Meter>,
            Without<FutureSlot>,
            Without<ThumbNode>,
        ),
    >,
    mut details: Query<
        (&Detail, &mut Node),
        (
            Without<Root>,
            Without<Meter>,
            Without<FutureSlot>,
            Without<ThumbNode>,
        ),
    >,
    mut meters: Query<
        (&Meter, &mut Node, Option<&mut ui_motion::Progress>),
        (
            Without<Root>,
            Without<Detail>,
            Without<FutureSlot>,
            Without<ThumbNode>,
        ),
    >,
    mut captions: Query<(&Caption, &mut Text)>,
    (mut future_nodes, mut thumbs, mut chevrons): (
        Query<
            (&FutureSlot, &mut Node),
            (
                Without<Root>,
                Without<Detail>,
                Without<Meter>,
                Without<ThumbNode>,
            ),
        >,
        Query<
            (
                Option<&HeadThumb>,
                Option<&CompactThumb>,
                Option<&FutureThumb>,
                &mut Node,
                &mut ImageNode,
            ),
            (
                With<ThumbNode>,
                Without<Root>,
                Without<Detail>,
                Without<Meter>,
                Without<FutureSlot>,
            ),
        >,
        Query<&mut UiTransform, With<DisclosureChevron>>,
    ),
    (mut elapsed, mut caption_key): (Local<f32>, Local<Option<(u64, usize, usize, bool)>>),
    mut last: Local<Option<(u64, u32)>>,
) {
    if menu.shown() || lab.active() {
        for mut node in &mut roots {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
        *last = None;
        state.shown_generation = None;
        state.shown_head_actor = None;
        state.shown_actors.clear();
        return;
    }

    let raw_size = windows
        .single()
        .map_or(Vec2::new(1600., 900.), |w| Vec2::new(w.width(), w.height()));
    let ui_scale = scale.as_ref().map_or(1.0, |s| s.0.max(0.01));
    let viewport = raw_size / ui_scale;
    let narrow = viewport.x < 1480.0 || viewport.y < 780.0;
    let drawer_open = hud.as_ref().is_some_and(|p| p.drawer != 0);
    // One line is already explained next to the selected factory's recipes.
    // Keep its global monitor quiet; disclosure still opens the full live list.
    let single_line = state.lines.iter().filter(|line| !line.queue.is_empty()).count() <= 1;
    let compact_strip = narrow || pilot.active() || drawer_open || single_line;
    if !drawer_open && state.drawer_expanded {
        state.drawer_expanded = false;
    }

    if narrow && !pilot.active()
        && !state.user_toggled
        && state.compact_collapsed_gen != Some(scene.generation)
    {
        state.expanded = false;
        state.compact_collapsed_gen = Some(scene.generation);
    }

    // Handle LMB interactions first against the previous frame's published actor bindings.
    for (control, interaction) in &controls {
        if *interaction != Interaction::Pressed {
            continue;
        }
        match *control {
            Control::Toggle => {
                if drawer_open {
                    state.drawer_expanded = !state.drawer_expanded;
                } else {
                    state.expanded = !state.expanded;
                    state.user_toggled = true;
                }
            }
            Control::Page(delta) => state.page = state.page.saturating_add_signed(delta as isize),
            Control::Select(slot) => {
                // Bind to the row that was displayed, before this frame's queue publication.
                if state.shown_generation == Some(scene.generation) {
                    if let Some(actor) = state.shown_actors.get(slot).copied() {
                        focus_producer(&mut scene, &mut edit, actor);
                    }
                }
            }
            Control::HeadActor | Control::ChipActor(_) => {
                if state.shown_generation == Some(scene.generation) {
                    if let Some(actor) = state.shown_head_actor {
                        focus_producer(&mut scene, &mut edit, actor);
                    }
                }
            }
        }
    }

    let expanded = !pilot.active() && if drawer_open { state.drawer_expanded } else { state.expanded };

    // Handle RMB on interactive queue cards/chips to cancel the producer's last order.
    if mouse
        .as_ref()
        .is_some_and(|m| m.just_pressed(MouseButton::Right))
        && state.shown_generation == Some(scene.generation)
    {
        let mut target_actor = None;
        for (control, interaction, cursor) in &hover_controls {
            let over = cursor.is_some_and(|c| c.cursor_over())
                || *interaction == Interaction::Hovered;
            if !over {
                continue;
            }
            let candidate = match *control {
                Control::Select(slot) if expanded => state.shown_actors.get(slot).copied(),
                Control::HeadActor | Control::ChipActor(_) if !expanded && !compact_strip => {
                    state.shown_head_actor
                }
                Control::Toggle if !expanded && compact_strip => state.shown_head_actor,
                _ => None,
            };
            if candidate.is_some() {
                target_actor = candidate;
                break;
            }
        }
        if let Some(actor) = target_actor {
            if cancel_producer_order(&mut scene, actor) {
                *last = None;
            }
            if let Some(ref mut m) = mouse {
                m.reset(MouseButton::Right);
            }
        }
    }

    let key = (scene.generation, scene.sim.tick);
    *elapsed += time.as_ref().map_or(0.05, |t| t.delta_secs());
    if *last != Some(key) || *elapsed >= 0.05 {
        let lines = collect(&scene.sim);
        if state.lines != lines {
            state.lines = lines;
            state.revision = state.revision.wrapping_add(1);
        }
        *last = Some(key);
        *elapsed = 0.;
    }

    let page_size = if viewport.y < 760. { 2 } else { 5 };
    let active: Vec<_> = state.lines.iter().filter(|l| !l.queue.is_empty()).collect();
    let (future, remaining) = active
        .first()
        .map_or_else(|| (Vec::new(), 0), |l| upcoming(&l.queue));
    let pages = active.len().div_ceil(page_size).max(1);
    let page = state.page.min(pages - 1);
    let compact_one_line = compact_strip && !expanded;
    let visible = !state.lines.is_empty() && !menu.shown() && !lab.active();

    for mut node in &mut roots {
        let display = if visible { Display::Flex } else { Display::None };
        let width = px(panel_width(viewport));
        let padding = if compact_one_line {
            UiRect {
                left: px(8),
                right: px(8),
                top: px(4),
                bottom: px(4),
            }
        } else {
            UiRect::axes(px(11), px(8))
        };
        let row_gap = px(if compact_one_line { 2. } else { 4. });
        if node.display != display {
            node.display = display;
        }
        if node.width != width {
            node.width = width;
        }
        if node.padding != padding {
            node.padding = padding;
        }
        if node.row_gap != row_gap {
            node.row_gap = row_gap;
        }
    }

    let chevron_rot = Rot2::radians(if expanded {
        std::f32::consts::PI
    } else {
        0.0
    });
    for mut transform in &mut chevrons {
        transform.set_if_neq(UiTransform {
            rotation: chevron_rot,
            ..default()
        });
    }

    for (Detail(slot), mut node) in &mut details {
        let shown = match *slot {
            DETAIL_DESKTOP_HEADER => expanded || !compact_strip,
            DETAIL_COMPACT_HEAD => compact_one_line,
            DETAIL_COMPACT_BAR => compact_one_line && !active.is_empty(),
            DETAIL_DESKTOP_BAR => !expanded && !compact_strip && active.len() == 1,
            DETAIL_DESKTOP_BODY => !expanded && !compact_strip,
            DETAIL_PAGINATION => expanded && pages > 1,
            idx => expanded && idx < page_size && page * page_size + idx < active.len(),
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }

    for (Meter(slot), mut node, motion) in &mut meters {
        let goal = if !expanded && *slot == 0 {
            active.first().map_or(0., |l| l.progress as f32)
        } else {
            active
                .get(page * page_size + slot)
                .map_or(0., |l| l.progress as f32)
        };
        if let Some(mut p) = motion {
            if p.goal != goal {
                p.goal = goal;
            }
        } else {
            let width = percent(goal);
            if node.width != width {
                node.width = width;
            }
        }
    }

    for (FutureSlot(slot), mut node) in &mut future_nodes {
        let display = if !expanded && !compact_strip && *slot < future.len() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }

    let head_kind = active.first().and_then(|l| l.queue.first().copied());
    for (head, compact_thumb, future_thumb, mut node, mut image) in &mut thumbs {
        let (kind, want_shown) = if head.is_some() {
            (head_kind, !expanded && !compact_strip)
        } else if compact_thumb.is_some() {
            (head_kind, compact_one_line)
        } else {
            (
                future_thumb.and_then(|f| future.get(f.0).map(|g| g.kind)),
                !expanded && !compact_strip,
            )
        };
        let handle = kind
            .and_then(|k| catalog.as_ref().and_then(|c| c.optical_icon(k)))
            .unwrap_or_default();
        let display = if want_shown && handle != Handle::default() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let settled = if handle == Handle::default() {
            Color::NONE
        } else {
            Color::WHITE
        };
        if image.image != handle || image.color != settled {
            optical_ui::preview_image(&mut image, handle);
        }
    }

    let producer_count = if active.is_empty() {
        state.lines.len()
    } else {
        active.len()
    };
    let total_queued: usize = active.iter().map(|l| l.queue.len()).sum();
    let extra_orders = total_queued.saturating_sub(1);

    let local_queue_visible = !pilot.active() && !drawer_open && active.len() == 1
        && catalog.as_ref().is_some_and(|c| c.context == Context::Factory(active[0].actor));
    let new_key = (state.revision, page, page_size, local_queue_visible);
    if *caption_key != Some(new_key) {
        *caption_key = Some(new_key);
        for (caption, mut text) in &mut captions {
            let value = match *caption {
                Caption::Header => format!("ОБЩАЯ ОЧЕРЕДЬ · {producer_count} {}", lines_noun(producer_count)),
                Caption::CompactLine if local_queue_visible => {
                    format!("Все линии · 1 в работе · в очереди {total_queued}")
                }
                Caption::CompactLine => {
                    if let Some(l) = active.first() {
                        let item = unit_names::names(l.queue[0]).short;
                        let eta = l.work.as_ref().map_or_else(String::new, Work::eta);
                        if extra_orders > 0 {
                            format!("Очередь · {item} {}% · {eta} · +{extra_orders}", l.progress)
                        } else {
                            format!("Очередь · {item} {}% · {eta}", l.progress)
                        }
                    } else {
                        format!(
                            "Очередь · {producer_count} {}",
                            lines_noun(producer_count).to_lowercase()
                        )
                    }
                }
                Caption::Producer => active.first().map_or_else(
                    || format!("Готовы к заказу: {}", state.lines.len()),
                    |l| {
                        if active.len() == 1 {
                            l.label.clone()
                        } else {
                            format!("{} · ещё: {}", l.label, active.len() - 1)
                        }
                    },
                ),
                Caption::Summary => {
                    if active.is_empty() {
                        "Нет активных заказов".into()
                    } else {
                        let l = active[0];
                        if l.work.as_ref().is_some_and(Work::ready) {
                            format!("{} · готово", name(l.queue[0]))
                        } else {
                            format!("{} · {}%", name(l.queue[0]), l.progress)
                        }
                    }
                }
                Caption::Eta => active
                    .first()
                    .and_then(|l| l.work.as_ref())
                    .map_or_else(String::new, Work::eta),
                Caption::Next => {
                    if future.is_empty() {
                        "далее —".into()
                    } else {
                        String::new()
                    }
                }
                Caption::Upcoming(slot) => future.get(slot).map_or(String::new(), |g| {
                    format!(
                        "{}{}{}",
                        name(g.kind),
                        if g.count > 1 {
                            format!(" ×{}", g.count)
                        } else {
                            String::new()
                        },
                        if slot == 1 && remaining > 0 {
                            format!(" · +{remaining}")
                        } else {
                            String::new()
                        }
                    )
                }),
                Caption::Detail(slot) => {
                    active
                        .get(page * page_size + slot)
                        .map_or(String::new(), |l| {
                            format!(
                                "{} · {} · {}%\n{}\n{}",
                                l.label,
                                name(l.queue[0]),
                                l.progress,
                                l.work.as_ref().map_or(String::new(), Work::detail),
                                next(&l.queue)
                            )
                        })
                }
                Caption::Page => format!("{} / {}", page + 1, pages),
            };
            if text.0 != value {
                text.0 = value;
            }
        }
    }

    let head_actor = active
        .first()
        .map(|l| l.actor)
        .filter(|&a| a != usize::MAX);
    let shown_actors = if expanded && visible {
        active
            .iter()
            .skip(page * page_size)
            .take(page_size)
            .map(|l| l.actor)
            .collect()
    } else {
        Vec::new()
    };
    drop(active);
    state.shown_head_actor = visible.then_some(head_actor).flatten();
    state.shown_actors = shown_actors;
    state.shown_generation = visible.then_some(scene.generation);
    state.page = page;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depot_card_tracks_the_actual_host_and_alt_override() {
        use RangeUnitKind::*;
        let mut planner = super::super::super::rail::RailPlanner::default();
        planner.depot_lanes_override = Some(3);
        planner.depot_len_slots = 4;
        let mut parked = [None; modding::rail::MAX_RAIL_LANES as usize];
        parked[0] = Some(2);
        parked[2] = Some(65535);
        for (kind, width, slots, host) in [
            (RailDeck, 3, 4, 65535), (RailLoco, 3, 2, 65535),
            (RailBorer, 1, 2, 2), (RailWagon, 1, 2, 2),
        ] {
            let order = DepotChoice::new(kind, Some(&planner), 3, &parked, false);
            assert_eq!((order.width, order.slots, order.train), (width, slots, Some(host)));
            assert!(order.footer().contains(&format!("#{host}")));
            assert!(order.footer().chars().count() <= 30);
            let alt = DepotChoice::new(kind, Some(&planner), 3, &parked, true);
            assert_eq!(alt.train, None);
            assert!(alt.footer().contains("новый состав"));
        }
        planner.separate_train = true;
        assert_eq!(DepotChoice::new(RailWagon, Some(&planner), 3, &parked, false).train, None);
    }

    #[test]
    fn depot_wait_replaces_the_timer_but_does_not_claim_completion() {
        for (reason, clue) in [
            (DepotWait::ShortTrack { needed_dm: 136, available_dm: 100 }, "13,6 м"),
            (DepotWait::Occupied, "Освободите"),
            (DepotWait::Coupling { train: 17 }, "#17"),
        ] {
            let last = Work::Depot { ticks: 999, build: 1000, paid: 99, cost: 100, wait: Some(reason) };
            assert!(!last.ready() && last.detail().contains(clue));
            assert_ne!(last.eta(), "выдача");
            assert!(last.eta().chars().count() <= 6);
            assert_eq!(depot_time(1, 1000, Some(reason)), depot_time(1, 1000, None));
        }
    }

    #[test]
    fn depot_timer_advances_without_faking_a_store_payment() {
        let half = (36_000, 72_000, 0, 100);
        assert_eq!(progress_percent(true, half), 50);
        assert_eq!(progress_percent(false, half), 0);
        assert_eq!(progress_percent(false, (36_000, 72_000, 39, 100)), 39);
        let last = Work::Depot { ticks: 71_999, build: 72_000, paid: 99, cost: 100, wait: None };
        assert_eq!(last.eta(), "выдача");
        assert!(!last.ready());
        assert!(last.detail().contains(&economy_display::mass_cost(99)));
        let mut planner = super::super::super::rail::RailPlanner::default();
        planner.depot_lanes_override = Some(8);
        planner.depot_len_slots = 4;
        assert_eq!(deck_form(Some(&planner), 3), (3, 4));
        planner.active = true;
        planner.lanes = 1;
        planner.adjust_depot_slots(-2);
        assert_eq!(deck_form(Some(&planner), 3), (1, 2));
        assert_eq!(deck_form(None, 2), (2, 3));
    }

    #[test]
    fn production_clock_distinguishes_build_time_payment_and_completion() {
        let hz = sim_core::TICKS_PER_SECOND as u32;
        assert_eq!(production_time(hz, hz * 3, 0, 10), "00:02");
        assert_eq!(production_time(hz, hz, 9, 10), "ждёт оплаты");
        assert_eq!(production_time(hz, hz, 10, 10), "готово");
    }
    fn advance(app: &mut App) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(60));
        app.update();
    }

    #[test]
    fn russian_line_declension_and_padded_ids_follow_canonical_grammar() {
        assert_eq!(lines_noun(1), "ЛИНИЯ");
        assert_eq!(lines_noun(2), "ЛИНИИ");
        assert_eq!(lines_noun(4), "ЛИНИИ");
        assert_eq!(lines_noun(5), "ЛИНИЙ");
        assert_eq!(lines_noun(11), "ЛИНИЙ");
        assert_eq!(lines_noun(14), "ЛИНИЙ");
        assert_eq!(lines_noun(21), "ЛИНИЯ");
        assert_eq!(lines_noun(23), "ЛИНИИ");

        let (mut sim, _) = super::super::tests::fixture();
        assert!(sim
            .execute_command(Command::Produce {
                actor: 1,
                kind: RangeUnitKind::Tank,
            })
            .accepted());
        let lines = collect(&sim);
        assert!(!lines.is_empty());
        for line in &lines {
            assert!(
                !line.label.contains('#'),
                "legacy #N id forbidden in queue label: {:?}",
                line.label
            );
        }
        assert!(lines.iter().any(|l| l.label.ends_with(" 02")));
    }

    #[test]
    fn upcoming_groups_preserve_order_and_real_completion_advances_the_published_queue() {
        use RangeUnitKind::*;
        let (groups, rest) = upcoming(&[Tank, Tank, Tank, EidolonTank, Artillery, Tank]);
        assert_eq!(
            groups,
            vec![
                Future {
                    kind: Tank,
                    count: 2
                },
                Future {
                    kind: EidolonTank,
                    count: 1
                }
            ]
        );
        assert_eq!(
            rest, 2,
            "the later Tank must not merge across a different order"
        );
        let mut app = super::super::tests::app();
        app.insert_resource(frontend::Menu::new(false))
            .init_resource::<Time>();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.add_systems(PostUpdate, refresh);
        {
            let sim = &mut app.world_mut().resource_mut::<Scene>().sim;
            for kind in [Tank, Tank, EidolonTank, Artillery, Tank] {
                assert!(sim
                    .execute_command(Command::Produce { actor: 1, kind })
                    .accepted());
            }
        }
        advance(&mut app);
        let header = app
            .world_mut()
            .query::<(&Caption, &Text)>()
            .iter(app.world())
            .find_map(|(c, t)| matches!(c, Caption::Header).then_some(t.0.clone()))
            .unwrap();
        assert_eq!(header, "ОБЩАЯ ОЧЕРЕДЬ · 1 ЛИНИЯ");
        let state = app.world().resource::<State>();
        let line = state.lines.iter().find(|l| l.actor == 1).unwrap();
        assert_eq!(line.queue, [Tank, Tank, EidolonTank, Artillery, Tank]);
        assert!(line.work.as_ref().unwrap().detail().contains("оплата"));
        let initial_count = app.world().resource::<Scene>().sim.units.len();
        let required = app
            .world()
            .resource::<Scene>()
            .sim
            .production_progress(1)
            .unwrap()
            .1;
        for _ in 0..required + 400 {
            app.world_mut().resource_mut::<Scene>().sim.step();
            if app
                .world()
                .resource::<Scene>()
                .sim
                .production_exit(1)
                .is_some()
            {
                break;
            }
        }
        let exit = app
            .world()
            .resource::<Scene>()
            .sim
            .production_exit(1)
            .expect("real powered,paid production must finish");
        assert!(exit.0 >= initial_count);
        assert_eq!(app.world().resource::<Scene>().sim.units[exit.0].kind, Tank);
        let hash = app.world().resource::<Scene>().sim.state_hash();
        advance(&mut app);
        let line = app
            .world()
            .resource::<State>()
            .lines
            .iter()
            .find(|l| l.actor == 1)
            .unwrap();
        assert_eq!(line.queue, [Tank, EidolonTank, Artillery, Tank]);
        assert_eq!(
            upcoming(&line.queue).0,
            vec![
                Future {
                    kind: EidolonTank,
                    count: 1
                },
                Future {
                    kind: Artillery,
                    count: 1
                }
            ]
        );
        assert_eq!(
            app.world().resource::<Scene>().sim.state_hash(),
            hash,
            "publishing the advanced queue must remain read-only"
        );
        app.world_mut().resource_mut::<State>().expanded = true;
        advance(&mut app);
        let mut q = app.world_mut().query::<(&Caption, &Text)>();
        assert!(q.iter(app.world()).any(|(c, t)| matches!(c, Caption::Detail(_))
            && t.0.contains("Сборка")
            && t.0.contains("оплата")));
    }

    #[test]
    fn global_queues_survive_selection_disclose_real_lines_and_support_chip_lmb_rmb() {
        let mut app = super::super::tests::app();
        app.insert_resource(frontend::Menu::new(false))
            .init_resource::<Time>();
        app.world_mut().spawn(Window {
            resolution: (960, 540).into(),
            ..default()
        });
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.add_systems(PostUpdate, refresh);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for (actor, kind) in [
                (0, RangeUnitKind::SkobaDrone),
                (1, RangeUnitKind::Tank),
                (1, RangeUnitKind::Tank),
            ] {
                assert!(scene
                    .sim
                    .execute_command(Command::Produce { actor, kind })
                    .accepted());
            }
        }
        advance(&mut app);
        // Compact 960x540 collapses by default into the single-line strip showing "+2".
        assert!(!app.world().resource::<State>().expanded);
        let compact_line = app
            .world_mut()
            .query::<(&Caption, &Text)>()
            .iter(app.world())
            .find_map(|(c, t)| matches!(c, Caption::CompactLine).then_some(t.0.clone()))
            .unwrap();
        assert!(compact_line.contains("+2"), "compact strip got {compact_line:?}");

        let root = app
            .world_mut()
            .query_filtered::<Entity, With<Root>>()
            .single(app.world())
            .unwrap();
        let anchor = app.world().get::<Node>(root).unwrap().clone();
        for selected in [None, Some(1), Some(3), Some(0), None] {
            app.world_mut().resource_mut::<Workshop>().controlled = selected;
            advance(&mut app);
            let state = app.world().resource::<State>();
            assert_eq!(
                state.lines.iter().filter(|l| !l.queue.is_empty()).count(),
                2
            );
            let node = app.world().get::<Node>(root).unwrap();
            assert_eq!(node.display, Display::Flex);
            assert_eq!((node.top, node.right), (anchor.top, anchor.right));
        }
        let toggle = app
            .world_mut()
            .query::<(Entity, &Control)>()
            .iter(app.world())
            .find(|(_, c)| matches!(c, Control::Toggle))
            .unwrap()
            .0;
        *app.world_mut().get_mut::<Interaction>(toggle).unwrap() = Interaction::Pressed;
        advance(&mut app);
        *app.world_mut().get_mut::<Interaction>(toggle).unwrap() = Interaction::None;
        assert!(app.world().resource::<State>().expanded);
        let header = app
            .world_mut()
            .query::<(&Caption, &Text)>()
            .iter(app.world())
            .find_map(|(c, t)| matches!(c, Caption::Header).then_some(t.0.clone()))
            .unwrap();
        assert_eq!(header, "ОБЩАЯ ОЧЕРЕДЬ · 2 ЛИНИИ");
        let lines: Vec<_> = app
            .world_mut()
            .query::<(&Detail, &Node)>()
            .iter(app.world())
            .filter(|(d, n)| d.0 < 5 && n.display == Display::Flex)
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(app
            .world_mut()
            .query::<&Text>()
            .iter(app.world())
            .any(|t| t.0.contains("далее: Танк")));

        // Right-clicking producer row 1 cancels one Tank from factory 1.
        let second = app
            .world_mut()
            .query::<(Entity, &Control)>()
            .iter(app.world())
            .find(|(_, c)| matches!(c, Control::Select(1)))
            .unwrap()
            .0;
        *app.world_mut()
            .get_mut::<RelativeCursorPosition>(second)
            .unwrap() = RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::splat(0.5)),
        };
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        advance(&mut app);
        *app.world_mut()
            .get_mut::<RelativeCursorPosition>(second)
            .unwrap() = RelativeCursorPosition::default();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset_all();
        assert_eq!(
            app.world().resource::<Scene>().sim.production_queue(1),
            Some(vec![RangeUnitKind::Tank])
        );

        let first = app
            .world_mut()
            .query::<(Entity, &Control)>()
            .iter(app.world())
            .find(|(_, c)| matches!(c, Control::Select(0)))
            .unwrap()
            .0;
        *app.world_mut().get_mut::<Interaction>(first).unwrap() = Interaction::Pressed;
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .execute_command(Command::Cancel { actor: 0 })
            .accepted());
        advance(&mut app);
        assert_eq!(
            app.world().resource::<Workshop>().controlled,
            Some(0),
            "a click belongs to the shown producer even when its queue completes in this frame"
        );
        *app.world_mut().get_mut::<Interaction>(first).unwrap() = Interaction::None;
        advance(&mut app);
        app.world_mut().resource_mut::<Workshop>().controlled = None;
        app.world_mut().resource_mut::<Scene>().generation += 1;
        *app.world_mut().get_mut::<Interaction>(first).unwrap() = Interaction::Pressed;
        advance(&mut app);
        assert_eq!(
            app.world().resource::<Workshop>().controlled,
            None,
            "a stale producer binding cannot select in a replacement scene"
        );
        assert_eq!(
            app.world()
                .resource::<State>()
                .lines
                .iter()
                .filter(|l| !l.queue.is_empty())
                .count(),
            1
        );
        assert!(app
            .world()
            .resource::<Scene>()
            .sim
            .matter
            .economy
            .ledger
            .balanced());
    }

    #[test]
    fn transparent_layout_gaps_do_not_block_world_input() {
        let mut app = super::super::tests::app();
        let layout = app
            .world_mut()
            .spawn((
                panel::PanelRoot,
                panel::LayoutOnly,
                RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::splat(0.5)),
                },
            ))
            .id();
        app.update();
        assert!(
            !app.world().resource::<panel::Panel>().blocked,
            "empty layout is world input"
        );
        let island = app
            .world_mut()
            .spawn((
                panel::HitIsland,
                RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::splat(0.5)),
                },
            ))
            .id();
        app.update();
        assert!(
            app.world().resource::<panel::Panel>().blocked,
            "visible island must block orders behind it"
        );
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(island)
            .unwrap()
            .cursor_over = false;
        app.update();
        assert!(!app.world().resource::<panel::Panel>().blocked);
        app.world_mut().despawn(layout);
    }

    #[test]
    fn global_queue_width_tracks_compact_viewport_without_idle_layout_writes() {
        use bevy::ecs::system::{IntoSystem, System};
        IntoSystem::into_system(refresh).initialize(&mut World::new());

        let mut app = super::super::tests::app();
        app.insert_resource(frontend::Menu::new(false))
            .init_resource::<Time>();
        let window = app
            .world_mut()
            .spawn(Window {
                resolution: (960, 540).into(),
                ..default()
            })
            .id();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.add_systems(PostUpdate, refresh);
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .execute_command(Command::Produce {
                actor: 1,
                kind: RangeUnitKind::Tank
            })
            .accepted());
        let root = app
            .world_mut()
            .query_filtered::<Entity, With<Root>>()
            .single(app.world())
            .unwrap();
        let anchor = app.world().get::<Node>(root).unwrap().clone();
        for (width, height) in [(960, 540), (1280, 720), (1920, 1080), (3840, 2160)] {
            app.world_mut().get_mut::<Window>(window).unwrap().resolution = (width, height).into();
            advance(&mut app);
            let node = app.world().get::<Node>(root).unwrap();
            assert_eq!(node.display, Display::Flex);
            assert_eq!(node.width, px((width as f32 * 0.28).clamp(256., 360.)));
            assert_eq!((node.top, node.right), (anchor.top, anchor.right));
            let revision = app.world().resource::<State>().motion_revision();
            let changed = app.world().entity(root).get_ref::<Node>().unwrap().last_changed();
            let child_ticks: Vec<_> = app
                .world_mut()
                .query_filtered::<Entity, Or<(With<Detail>, With<Meter>)>>()
                .iter(app.world())
                .map(|e| (e, app.world().entity(e).get_ref::<Node>().unwrap().last_changed()))
                .collect();
            assert!(!child_ticks.is_empty());
            advance(&mut app);
            assert_eq!(
                app.world()
                    .entity(root)
                    .get_ref::<Node>()
                    .unwrap()
                    .last_changed(),
                changed,
                "a steady queue island must not invalidate layout at {width}x{height}"
            );
            assert_eq!(app.world().resource::<State>().motion_revision(), revision,
                "an unchanged queue must not trigger a new motion snapshot");
            for (child, tick) in child_ticks {
                assert_eq!(
                    app.world()
                        .entity(child)
                        .get_ref::<Node>()
                        .unwrap()
                        .last_changed(),
                    tick,
                    "steady queue child {child:?} invalidated layout at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn global_queue_meter_refresh_preserves_interpolated_width_and_static_fallback() {
        let mut app = super::super::tests::app();
        app.insert_resource(frontend::Menu::new(false))
            .init_resource::<Time>();
        app.world_mut().spawn(Window {
            resolution: (960, 540).into(),
            ..default()
        });
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.add_systems(PostUpdate, refresh);
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .execute_command(Command::Produce {
                actor: 1,
                kind: RangeUnitKind::Tank
            })
            .accepted());
        advance(&mut app);
        let meter = app
            .world_mut()
            .query::<(Entity, &Meter)>()
            .iter(app.world())
            .find(|(_, m)| m.0 == 0)
            .map(|(e, _)| e)
            .unwrap();
        app.world_mut().get_mut::<Node>(meter).unwrap().width = percent(23.);
        app.world_mut()
            .get_mut::<ui_motion::Progress>(meter)
            .unwrap()
            .goal = 77.;
        let tick = app.world().entity(meter).get_ref::<Node>().unwrap().last_changed();
        advance(&mut app);
        assert_eq!(
            app.world().get::<Node>(meter).unwrap().width,
            percent(23.),
            "refresh must leave interpolated width to ui_motion"
        );
        assert_eq!(
            app.world()
                .entity(meter)
                .get_ref::<Node>()
                .unwrap()
                .last_changed(),
            tick
        );
        let goal = app.world().get::<ui_motion::Progress>(meter).unwrap().goal;
        assert_ne!(goal, 77., "refresh must publish the live queue goal");
        app.world_mut().entity_mut(meter).remove::<ui_motion::Progress>();
        app.world_mut().get_mut::<Node>(meter).unwrap().width = percent(35.);
        advance(&mut app);
        assert_eq!(
            app.world().get::<Node>(meter).unwrap().width,
            percent(goal),
            "unanimated meter must still display information"
        );
    }
}
