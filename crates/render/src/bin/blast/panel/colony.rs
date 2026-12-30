//! Colony instrument for the RTS camera. Read the completed tick only.
//! These rows never send orders or infer a capture from an animation.
use super::*;
use sim_core::blast::colony::{AttackKind, ColonyView, ContactView};

#[path = "colony/guide.rs"]
pub mod guide;
#[path = "colony/dock.rs"]
pub mod dock;
#[path = "colony/frontier.rs"]
pub mod frontier;

const ROWS: usize = 3;
const WIDTH: f32 = 304.;
const TITLE: f32 = 32.;
const BODY: f32 = 92.;
const LINKS: f32 = 22.;
const ROW: f32 = 24.;

/// A live observation near the order, not a claim that the marker
/// created a particular branch. Coordinates are horizontal decimetres.
#[derive(Debug, Default, PartialEq, Eq)]
struct AtMarker {
    nearest_sq: Option<u64>,
    growing: bool,
    exploring: bool,
    flowing: bool,
}

impl AtMarker {
    const NEAR_SQ: u64 = 50 * 50;

    fn observe(&mut self, [x, z]: [i32; 2], node: &sim_core::blast::mycelium::Node) {
        let at = node.at;
        let d = u64::from(x.abs_diff(at[0])).pow(2) + u64::from(z.abs_diff(at[2])).pow(2);
        self.nearest_sq = Some(self.nearest_sq.map_or(d, |best| best.min(d)));
        if d <= Self::NEAR_SQ {
            self.growing |= node.front;
            // A scout strand can persist after its active tip has moved on.
            self.exploring |= node.front && node.scout;
            self.flowing |= node.flow;
        }
    }

    fn caption(&self) -> Option<(String, Color)> {
        let d = self.nearest_sq?;
        if d > Self::NEAR_SQ {
            // Round up so we never announce arrival outside the neighbourhood.
            let metres = (d - 1).isqrt() / 10 + 1;
            return Some((format!("До метки {metres} м"), theme::INSTRUMENT));
        }
        if self.exploring {
            let label = if self.flowing { "Разведка и поток" } else { "Разведка у метки" };
            return Some((label.into(), theme::CYAN));
        }
        let (text, ink) = match (self.growing, self.flowing) {
            (true, true) => ("Метка · рост и поток", theme::CYAN),
            (true, false) => ("Рост у метки", theme::CYAN),
            (false, true) => ("Поток у метки", theme::TEXT),
            (false, false) => ("Сеть у метки", theme::INSTRUMENT),
        };
        Some((text.into(), ink))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Readout {
    marker: AtMarker,
    root_dead: bool,
    nodes: usize,
    isolated: usize,
    tips: usize,
    forks: usize,
    growth: usize,
    collectors: usize,
    flowing: bool,
    transit: u64,
    delivered: u64,
    lost: u64,
}

impl Readout {
    fn read(view: &ColonyView, parents: &mut Vec<u8>, marker: Option<[i32; 2]>) -> Self {
        let tree = colony_camera::branching(view, parents);
        let mut out = Self {
            root_dead: view.nodes.first().is_some_and(|n| !n.live),
            tips: tree.tips,
            forks: tree.forks,
            ..Self::default()
        };
        for n in &view.nodes {
            if !n.live {
                continue;
            }
            if !n.connected {
                out.isolated += 1;
                continue;
            }
            if let Some(point) = marker {
                out.marker.observe(point, n);
            }
            out.nodes += 1;
            out.growth += n.front as usize;
            out.collectors += n.source as usize;
            out.flowing |= n.flow;
        }
        out.transit = view
            .cargo
            .iter()
            .fold(0u64, |sum, c| sum.saturating_add(c.2));
        out.delivered = view.delivered;
        out.lost = view
            .mined
            .saturating_sub(view.delivered)
            .saturating_sub(out.transit);
        out
    }

    fn disconnected(&self) -> (String, Color) {
        let ink = if self.isolated == 0 { theme::INSTRUMENT } else { theme::AMBER };
        (format!("Без связи  {}", self.isolated), ink)
    }

    fn phase(&self, links_visible: bool) -> (String, Color) {
        if self.root_dead {
            ("Корень погиб".into(), theme::DANGER_TEXT)
        } else if self.nodes == 0 {
            ("Нет связи".into(), theme::AMBER)
        } else if self.isolated > 0 && !links_visible {
            self.disconnected()
        } else if let Some(local) = self.marker.caption() {
            local
        } else if self.growth > 0 && self.collectors > 0 && links_visible {
            ("Рост и сбор".into(), theme::CYAN)
        } else if self.growth > 0 {
            (format!("Рост {}", self.growth), theme::CYAN)
        } else if self.flowing {
            ("Доставка".into(), theme::CYAN)
        } else if self.collectors != 0 {
            ("Добыча".into(), theme::INSTRUMENT)
        } else {
            ("Поиск".into(), theme::INSTRUMENT)
        }
    }
}

fn mass(raw: u64) -> String {
    // The bank unit is 100 000 raw. The generic counter rounds a 420-unit
    // shipment to <0,01. Keep all significant fractional digits here.
    match raw {
        0 => "0".into(),
        1..=99_999 => format!("0,{raw:05}").trim_end_matches('0').to_owned(),
        100_000..=999_999_999_999 => economy_display::mass(raw),
        1_000_000_000_000..=99_999_999_999_999 => format!("{} млн", raw / 100_000_000_000),
        100_000_000_000_000..=99_999_999_999_999_999 => {
            format!("{} млрд", raw / 100_000_000_000_000)
        }
        _ => format!("{} трлн", raw / 100_000_000_000_000_000),
    }
}

fn status(c: &ContactView) -> &'static str {
    // The cutoffs are the intervals emitted by Strand::view. Reaching the
    // core only begins the lock. 'captured' confirms the change of side.
    match c.kind {
        _ if c.captured => "Под контролем",
        AttackKind::Bind => "Оплетание",
        AttackKind::Seize if c.progress >= 49_152 => "Захват ядра",
        AttackKind::Seize if c.progress >= 16_384 => "Пробой к ядру",
        AttackKind::Bore if c.progress >= 16_384 => "Бурение брони",
        AttackKind::Seize => "Охват для захвата",
        AttackKind::Bore => "Охват для бурения",
    }
}

fn progress(c: &ContactView) -> u32 {
    // A capture in progress must not round up to 100%.
    let value = u32::from(c.progress) * 100 / u32::from(u16::MAX);
    if c.kind == AttackKind::Seize && !c.captured {
        value.min(99)
    } else {
        value
    }
}

fn page(view: &ColonyView, selected: Option<usize>, capacity: usize) -> ([Option<&ContactView>; ROWS], String) {
    let count = view.attacks.len();
    let mut rows = [None; ROWS];
    let mut title = format!("КОНТАКТЫ   {count}");
    let pinned = selected.and_then(|id| view.attacks.iter().find(|a| a.unit == id));
    if let Some(c) = pinned {
        rows[0] = Some(c);
    }
    let start = usize::from(pinned.is_some());
    let available = capacity.clamp(1, ROWS);
    let slots = available - start;
    if slots == 0 {
        return (rows, title);
    }
    let pages = (count - start).div_ceil(slots).max(1);
    let current = (view.tick as usize / (sim_core::TICKS_PER_SECOND as usize * 4)) % pages;
    if pages > 1 {
        title.push_str(&format!("      {}/{}", current + 1, pages));
    }
    let others = view.attacks.iter().filter(|a| Some(a.unit) != selected);
    for (slot, c) in rows[start..available].iter_mut().zip(others.skip(current * slots)) {
        *slot = Some(c);
    }
    (rows, title)
}

#[derive(Component, Copy, Clone)]
pub enum Slot {
    Card,
    Details,
    Links,
    Loss,
    Row(usize),
    Bar(usize),
}

#[derive(Component, Copy, Clone)]
pub enum Field {
    Phase,
    Toggle,
    Tree,
    Connected,
    Disconnected,
    Cargo,
    CreditTitle,
    Credited,
    Lost,
    Contacts,
    Cameras,
    Id(usize),
    Mode(usize),
    Percent(usize),
}

#[derive(Component)]
pub struct Fold;

fn line(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    size: f32,
    ink: Color,
    caption: &str,
    field: Option<Field>,
) {
    let mut item = p.spawn((
        Text::new(caption),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(ink),
        Pickable::IGNORE,
    ));
    if let Some(field) = field {
        item.insert(field);
    }
}

fn horizontal(height: f32) -> Node {
    Node {
        height: px(height),
        width: percent(100),
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        ..default()
    }
}

pub fn build(commands: &mut Commands, camera: Entity, base: &TextFont) {
    let f = &theme::data_font(base);
    dock::build(commands, camera, f);
    frontier::build(commands, camera, base, f);
    commands
        .spawn((
            Slot::Card,
            HitIsland,
            bevy::ui::RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            ZIndex(10),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(88),
                width: px(WIDTH),
                padding: UiRect::horizontal(px(12)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS.with_alpha(0.88)),
            BorderColor::all(theme::CYAN),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 4., theme::INSTRUMENT.with_alpha(0.18));
            p.spawn((Button, Fold, horizontal(TITLE)))
                .with_children(|p| {
                    line(p, f, 16., theme::TEXT, "МИЦЕЛИЙ", None);
                    line(p, f, 14., theme::CYAN, "", Some(Field::Phase));
                    line(p, f, 12., theme::INSTRUMENT, "", Some(Field::Toggle));
                });
            p.spawn((
                Slot::Details,
                Node {
                    flex_direction: FlexDirection::Column,
                    border: UiRect::top(px(1)),
                    padding: UiRect::bottom(px(7)),
                    ..default()
                },
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|p| {
                p.spawn((Slot::Links, horizontal(LINKS))).with_children(|p| {
                    line(p, f, 14., theme::INSTRUMENT, "", Some(Field::Connected));
                    line(p, f, 14., theme::INSTRUMENT, "", Some(Field::Disconnected));
                });
                p.spawn(horizontal(24.)).with_children(|p| {
                    line(p, f, 14., theme::INSTRUMENT, "", Some(Field::Tree));
                });
                p.spawn(horizontal(40.)).with_children(|p| {
                    for (title, field, ink) in [
                        ("В ПУТИ", Field::Cargo, theme::CYAN),
                        ("ДОСТАВЛЕНО", Field::Credited, theme::TEXT),
                        ("ПОТЕРИ", Field::Lost, theme::AMBER),
                    ] {
                        let mut cell = p.spawn(Node {
                            width: percent(33),
                            flex_direction: FlexDirection::Column,
                            ..default()
                        });
                        if matches!(field, Field::Lost) {
                            cell.insert(Slot::Loss);
                        }
                        cell.with_children(|p| {
                            let heading =
                                matches!(field, Field::Credited).then_some(Field::CreditTitle);
                            line(p, f, 12., theme::INSTRUMENT, title, heading);
                            line(p, f, 16., ink, "", Some(field));
                        });
                    }
                });
                p.spawn(horizontal(20.)).with_children(|p| {
                    line(p, f, 12., theme::LAVENDER, "", Some(Field::Contacts));
                    line(p, f, 12., theme::INSTRUMENT, "", Some(Field::Cameras));
                });
                for i in 0..ROWS {
                    p.spawn((Slot::Row(i), horizontal(ROW))).with_children(|p| {
                        line(p, f, 14., theme::INSTRUMENT, "", Some(Field::Id(i)));
                        p.spawn(Node {
                            width: px(130),
                            ..default()
                        })
                        .with_children(|p| {
                            line(p, f, 14., theme::TEXT, "", Some(Field::Mode(i)));
                        });
                        p.spawn((
                            Node {
                                width: px(52),
                                height: px(2),
                                ..default()
                            },
                            BackgroundColor(theme::FRAME),
                        ))
                        .with_children(|p| {
                            p.spawn((
                                Slot::Bar(i),
                                Node {
                                    height: percent(100),
                                    width: percent(0),
                                    ..default()
                                },
                                BackgroundColor(theme::CYAN),
                            ));
                        });
                        line(p, f, 14., theme::INSTRUMENT, "", Some(Field::Percent(i)));
                    });
                }
            });
        });
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Frame {
    marker: Option<[i32; 2]>,
    quota: Option<u64>,
    generation: u64,
    tick: u32,
    selected: Option<usize>,
    compact: bool,
    rows: usize,
    links: bool,
    folded: bool,
    interaction: Interaction,
}

#[derive(Default)]
pub struct State {
    last: Option<Frame>,
    generation: u64,
    folded: bool,
    parents: Vec<u8>,
    defense: frontier::Defense,
}

fn free_height(viewport: Vec2, top: f32, scanning: bool) -> f32 {
    // Reserve the bottom dock, including its lifted position during a scan.
    let reserve = if scanning { 232. + 252. + 12. } else { 232. };
    viewport.y - top - reserve
}

fn geometry(viewport: Vec2, top: f32, scanning: bool, count: usize) -> Option<bool> {
    let free = free_height(viewport, top, scanning);
    if free < TITLE || viewport.x < WIDTH + 32. {
        return None;
    }
    // A third contact must not fold the entire instrument on a 720p screen.
    Some(free < TITLE + BODY + ROW * count.min(1) as f32)
}

fn contact_rows(free: f32) -> usize {
    (((free - TITLE - BODY).max(0.) / ROW) as usize).min(ROWS)
}

fn display(node: &mut Mut<Node>, visible: bool) {
    let next = if visible {
        Display::Flex
    } else {
        Display::None
    };
    if node.display != next {
        node.display = next;
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh(
    scene: Res<Scene>,
    edit: Res<Workshop>,
    snapshot: Option<Res<super::super::ui_snapshot::UiSnapshot>>,
    (lab, pilot, menu, settings, geo, mining): (
        Option<Res<laboratory::Laboratory>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<frontend::Menu>>,
        Option<Res<knobs::Overrides>>,
        Option<Res<geo_scan::GeoScanState>>,
        Option<Res<mining_regions::ToolState>>,
    ),
    windows: Query<&Window>,
    scale: Res<UiScale>,
    header: Query<&ComputedNode, With<hud::HeaderIsland>>,
    expedition: Query<&ComputedNode, With<expedition::Card>>,
    button: Query<Ref<Interaction>, With<Fold>>,
    nodes: Query<(&Slot, &mut Node)>,
    text: Query<(&Field, &mut Text, &mut TextColor)>,
    mut state: Local<State>,
    mut score: frontier::Instrument,
) {
    let visible = !edit.editing
        && !lab.is_some_and(|v| v.active())
        && !pilot.is_some_and(|v| v.active())
        && !menu.is_some_and(|v| v.shown())
        && !settings.is_some_and(|v| v.open);
    let race = scene.sim.frontier();
    let damaged = state.defense.observe(&scene, race);
    let contest = race.filter(|_| visible);
    let view = scene
        .sim
        .colony_view()
        .filter(|_| visible && contest.is_none_or(|(rules, _)| frontier::own_colony(rules)));
    let mut viewport = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920., 1080.), |w| w.size() / scale.0.max(0.01));
    let height = |n: &ComputedNode| n.size().y * n.inverse_scale_factor();
    let header_height = header.iter().map(height).fold(0., f32::max);
    let mut top = (20. + header_height).max(88.);
    let task = expedition.iter().map(height).fold(0., f32::max);
    if task > 0. {
        top = top.max(108. + task + 8.);
    }
    let mut scanning = geo
        .as_ref()
        .is_some_and(|s| !s.placing_beacon && s.selected().is_some());
    if contest.is_some() {
        let inspector = geo.is_some_and(|s| s.placing_beacon)
            || mining.is_some_and(|m| m.active_tool || m.selected_region.is_some());
        (viewport, top, scanning) =
            frontier::column(viewport, header_height, top, scanning, inspector);
    }
    let score_state = contest.map(|(rules, p)| (rules, p, scene.sim.local_colony_root_lost(), damaged));
    top = score.refresh(score_state, viewport, top, scanning, scene.paused);
    let (interaction, pressed) = button
        .iter()
        .next()
        .map_or((Interaction::None, false), |hit| {
            (*hit, hit.is_changed() && *hit == Interaction::Pressed)
        });
    // Use the same owner-only marker published for the radar. It can
    // change while paused, so include it in the frame key independently
    // of the simulation tick or the currently selected vehicle.
    use sim_core::blast::battle::Phase;
    let marker = contest
        .filter(|(rules, _)| frontier::own_colony(*rules))
        .filter(|_| matches!(scene.sim.battle.phase, Phase::Setup | Phase::Fighting))
        .and_then(|_| snapshot.as_ref()?.survey.dots[guide::DOTS - 1]);
    draw(
        view,
        Screen {
            marker,
            quota: contest.map(|(rules, _)| rules.quota(true)),
            viewport,
            top,
            scanning,
            interaction,
            pressed,
            generation: scene.generation,
            selected: edit.controlled,
            cameras: scene
                .sim
                .layout
                .as_ref()
                .is_some_and(colony_camera::available),
            growth: scene
                .sim
                .layout
                .as_ref()
                .is_some_and(colony_camera::harvest_only),
        },
        nodes,
        text,
        state,
    );
}

struct Screen {
    marker: Option<[i32; 2]>,
    quota: Option<u64>,
    cameras: bool,
    growth: bool,
    viewport: Vec2,
    top: f32,
    scanning: bool,
    interaction: Interaction,
    pressed: bool,
    generation: u64,
    selected: Option<usize>,
}

fn draw(
    view: Option<&ColonyView>,
    screen: Screen,
    mut nodes: Query<(&Slot, &mut Node)>,
    mut text: Query<(&Field, &mut Text, &mut TextColor)>,
    mut state: Local<State>,
) {
    let Screen {
        marker,
        quota,
        cameras,
        growth,
        viewport,
        top,
        scanning,
        interaction,
        pressed,
        generation,
        selected,
    } = screen;
    if state.generation != generation {
        state.generation = generation;
        state.folded = false;
    }
    let room = view.and_then(|v| geometry(viewport, top, scanning, v.attacks.len()));
    let Some(view) = view.filter(|_| room.is_some()) else {
        if state.last.take().is_some() {
            for (slot, mut node) in &mut nodes {
                if matches!(slot, Slot::Card | Slot::Row(_)) {
                    display(&mut node, false);
                }
            }
            for (field, mut label, _) in &mut text {
                if matches!(field, Field::Id(_) | Field::Mode(_) | Field::Percent(_)) {
                    label.0.clear();
                }
            }
        }
        return;
    };
    if room == Some(false) && pressed {
        state.folded = !state.folded;
    }
    let free = free_height(viewport, top, scanning);
    let capacity = contact_rows(free);
    let frame = Frame {
        marker,
        quota,
        generation,
        tick: view.tick,
        selected,
        compact: room == Some(true),
        rows: capacity,
        // On short screens keep the contacts and move warnings into
        // the title instead of consuming another row or folding the card.
        links: room == Some(false) && !state.folded && free >= TITLE + BODY + LINKS + ROW * view.attacks.len().min(capacity) as f32,
        folded: state.folded || room == Some(true),
        interaction,
    };
    for (slot, mut node) in &mut nodes {
        if matches!(slot, Slot::Card) {
            display(&mut node, true);
            if node.top != px(top) {
                node.top = px(top);
            }
        }
    }
    if state.last == Some(frame) {
        return;
    }
    state.last = Some(frame);
    let data = Readout::read(view, &mut state.parents, frame.marker);
    let (rows, title) = page(view, frame.selected, frame.rows);
    for (slot, mut node) in &mut nodes {
        match *slot {
            Slot::Card => {}
            Slot::Details => display(&mut node, !frame.folded),
            Slot::Links => display(&mut node, frame.links),
            Slot::Loss => display(&mut node, data.lost != 0),
            Slot::Row(i) => display(&mut node, rows[i].is_some()),
            Slot::Bar(i) => {
                let width = percent(rows[i].map_or(0., |c| 100. * f32::from(c.progress) / 65535.));
                if node.width != width {
                    node.width = width;
                }
            }
        }
    }
    for (field, mut label, mut ink) in &mut text {
        let (next, color) = match *field {
            Field::Phase => data.phase(frame.links),
            Field::Toggle => {
                let caption = if frame.compact && growth {
                    format!("Узлы {}", data.nodes)
                } else if frame.compact {
                    format!("Целей {}", view.attacks.len())
                } else if frame.folded && growth {
                    "Развернуть".into()
                } else if frame.folded {
                    format!("Открыть · {}", view.attacks.len())
                } else {
                    "Свернуть".into()
                };
                let hover = !frame.compact && interaction != Interaction::None;
                (
                    caption,
                    if hover {
                        theme::CYAN
                    } else {
                        theme::INSTRUMENT
                    },
                )
            }
            _ if frame.folded => continue,
            Field::Connected => (format!("Узлы в сети  {}", data.nodes), theme::INSTRUMENT),
            Field::Disconnected => data.disconnected(),
            Field::Tree if frame.links => (
                format!("Концы  {}     Рост  {}     Сбор  {}", data.tips, data.growth, data.collectors),
                theme::INSTRUMENT,
            ),
            Field::Tree => (
                format!(
                    "Узлы  {}     Концы  {}     Сбор  {}",
                    data.nodes, data.tips, data.collectors
                ),
                theme::INSTRUMENT,
            ),
            Field::Cargo => (mass(data.transit), theme::CYAN),
            Field::CreditTitle => (
                if quota.is_some() {
                    "ДО КВОТЫ"
                } else {
                    "ДОСТАВЛЕНО"
                }
                .into(),
                theme::INSTRUMENT,
            ),
            Field::Credited => (
                mass(quota.map_or(data.delivered, |q| q.saturating_sub(data.delivered))),
                theme::TEXT,
            ),
            Field::Lost => (mass(data.lost), theme::AMBER),
            Field::Contacts if growth => (format!("РАЗВИЛКИ   {}", data.forks), theme::LAVENDER),
            Field::Contacts => (title.clone(), theme::LAVENDER),
            Field::Cameras if data.root_dead && quota.is_some() =>
                ("Сбор остановлен".into(), theme::DANGER_TEXT),
            Field::Cameras if quota.is_some() => (guide::minerals(view), theme::LAVENDER),
            Field::Cameras => (
                if !cameras {
                    String::new()
                } else if growth {
                    "Alt+1/2/3   Обзор · Ветвь · Руда".into()
                } else {
                    "Alt+1/2/3   Обзор · Техника · Руда".into()
                },
                theme::INSTRUMENT,
            ),
            Field::Id(i) | Field::Mode(i) | Field::Percent(i) => {
                let Some(c) = rows[i] else {
                    if !label.0.is_empty() {
                        label.0.clear();
                    }
                    continue;
                };
                match *field {
                    Field::Id(_) => (
                        format!("{:02}", c.unit + 1),
                        if frame.selected == Some(c.unit) {
                            theme::CYAN
                        } else {
                            theme::INSTRUMENT
                        },
                    ),
                    Field::Mode(_) => (
                        status(c).into(),
                        if c.captured { theme::CYAN } else { theme::TEXT },
                    ),
                    _ => (format!("{}%", progress(c)), theme::INSTRUMENT),
                }
            }
        };
        if label.0 != next {
            label.0 = next;
        }
        if ink.0 != color {
            ink.0 = color;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::mycelium::{Config, Network};

    fn view() -> ColonyView {
        ColonyView {
            root: [10, 10, 10],
            nodes: Vec::new(),
            sources: Vec::new(),
            cargo: vec![([9, 10, 10], 17, 120), ([8, 10, 10], 18, 300)],
            mined: 1000,
            delivered: 520,
            tick: 4,
            attacks: Vec::new(),
        }
    }

    fn contact(unit: usize) -> ContactView {
        ContactView {
            unit,
            anchor: [10, 10, 10],
            kind: AttackKind::Seize,
            progress: 0,
            captured: false,
            surface: vec![[10, 11, 10]],
            bore: Vec::new(),
        }
    }

    #[test]
    fn shipment_precision_and_bank_units() {
        assert_eq!(mass(0), "0");
        assert_eq!(mass(1), "0,00001");
        assert_eq!(mass(420), "0,0042");
        assert_eq!(mass(20_000), "0,2");
        assert_eq!(mass(99_999), "0,99999");
        assert_eq!(mass(100_000), "1");
        assert_eq!(mass(123_400_000), "1 234");
        assert_eq!(mass(u64::MAX), "184 трлн");
        let r = Readout::read(&view(), &mut vec![], None);
        assert_eq!((r.transit, r.delivered, r.lost), (420, 520, 60));
    }

    #[test]
    fn live_tips_exclude_root_internal_nodes_and_disconnected_stumps() {
        let mut v = view();
        let network = Network::new(
            v.root,
            Config {
                max_nodes: 32,
                search_budget: 32,
                growth_budget: 8,
                packet_limit: 4,
                hops_per_tick: 1,
                reinforcement: 2,
                decay: 1,
            },
        )
        .unwrap();
        let mut scratch = vec![];
        v.nodes = network.nodes().to_vec();
        assert_eq!(Readout::read(&v, &mut scratch, None).tips, 0);
        for i in [0, 1, 1, 1, 1] {
            let mut n = v.nodes[0].clone();
            n.parent = Some(i);
            v.nodes.push(n);
        }
        v.nodes[2].front = true;
        v.nodes[3].source = true;
        v.nodes[4].connected = false;
        v.nodes[5].live = false;
        let r = Readout::read(&v, &mut scratch, None);
        assert_eq!(
            (r.nodes, r.tips, r.growth, r.collectors, r.isolated),
            (4, 2, 1, 1, 1)
        );
        assert_eq!(r.forks, 1);
        // One severed live node can recover. The dead stump is not
        // counted, and a partial outage must not erase the current task.
        assert_eq!(r.phase(true).0, "Рост и сбор");
        assert_eq!(r.disconnected(), ("Без связи  1".into(), theme::AMBER));
        assert_eq!(r.phase(false), r.disconnected());
        v.nodes[4].live = false;
        let recovered = Readout::read(&v, &mut scratch, None);
        assert_eq!(recovered.isolated, 0);
        assert_eq!(recovered.phase(false).0, "Рост 1");
        v.nodes[0].live = false;
        let root_lost = Readout::read(&v, &mut scratch, None);
        assert_eq!(root_lost.phase(false).0, "Корень погиб");
        assert_eq!(root_lost.phase(true).0, "Корень погиб");
        v.nodes[0].live = true;
        v.nodes.truncate(2);
        assert_eq!(Readout::read(&v, &mut scratch, None).tips, 1);
    }

    #[test]
    fn lock_and_completed_binding_never_fabricate_a_capture() {
        let mut c = contact(0);
        assert_eq!(status(&c), "Охват для захвата");
        c.progress = 16_384;
        assert_eq!(status(&c), "Пробой к ядру");
        c.progress = 49_152;
        assert_eq!(status(&c), "Захват ядра");
        c.progress = u16::MAX;
        assert_eq!(progress(&c), 99);
        c.captured = true;
        assert_eq!((status(&c), progress(&c)), ("Под контролем", 100));
        c.captured = false;
        c.kind = AttackKind::Bind;
        assert_eq!((status(&c), progress(&c)), ("Оплетание", 100));
        c.kind = AttackKind::Bore;
        assert_eq!(status(&c), "Бурение брони");
    }

    #[test]
    fn selection_is_pinned_during_rotation_without_duplicate_ids() {
        let mut v = view();
        v.attacks = (0..5).map(contact).collect();
        let ids = |v: &ColonyView| page(v, Some(3), ROWS).0.map(|c| c.map(|c| c.unit));
        assert_eq!(ids(&v), [Some(3), Some(0), Some(1)]);
        v.tick += 4 * sim_core::TICKS_PER_SECOND as u32;
        assert_eq!(ids(&v), [Some(3), Some(2), Some(4)]);
    }

    #[test]
    fn colony_frontier_keeps_contacts_visible_at_720p_even_during_capture() {
        let mut v = view();
        v.attacks = (0..3).map(contact).collect();
        v.tick = 0;
        let ids = |v: &ColonyView, capacity| {
            page(v, Some(2), capacity).0.map(|c| c.map(|c| c.unit))
        };
        assert_eq!(ids(&v, 2), [Some(2), Some(0), None]);
        v.tick = 4 * sim_core::TICKS_PER_SECOND as u32;
        assert_eq!(ids(&v, 2), [Some(2), Some(1), None]);
        assert_eq!(ids(&v, 1), [Some(2), None, None]);
        assert_eq!(page(&v, None, 1).0[0].unwrap().unit, 1);
    }

    #[test]
    fn instrument_clears_dock_or_collapses_while_scanning() {
        for size in [
            Vec2::new(960., 540.),
            Vec2::new(1280., 720.),
            Vec2::new(3840., 2160.),
        ] {
            assert_eq!(
                geometry(size / hud::scale(size), 108., false, 3),
                Some(false)
            );
        }
        assert_eq!(geometry(Vec2::new(1280., 720.), 108., true, 3), Some(true));
        assert_eq!(geometry(Vec2::new(960., 540.), 108., true, 3), None);
        assert_eq!(
            geometry(Vec2::new(1920., 1080.), 108., true, 3),
            Some(false)
        );
    }

    #[derive(Resource)]
    struct Source(Option<ColonyView>, u64, bool);

    #[derive(Resource)]
    struct Mark([i32; 2]);

    fn publish(
        source: Res<Source>,
        mark: Option<Res<Mark>>,
        nodes: Query<(&Slot, &mut Node)>,
        text: Query<(&Field, &mut Text, &mut TextColor)>,
        state: Local<State>,
    ) {
        draw(
            source.0.as_ref(),
            Screen {
                marker: mark.map(|m| m.0),
                quota: None,
                viewport: Vec2::new(1280., 720.),
                top: 108.,
                scanning: false,
                interaction: Interaction::None,
                pressed: source.2,
                generation: source.1,
                selected: None,
                cameras: false,
                growth: false,
            },
            nodes,
            text,
            state,
        );
    }

    fn check(app: &mut App, card: bool, body: bool, ids: &[&str]) {
        app.update();
        let world = app.world_mut();
        let mut rows = 0;
        let mut root = false;
        let mut expanded = false;
        for (slot, node) in world.query::<(&Slot, &Node)>().iter(world) {
            match slot {
                Slot::Card => root = node.display == Display::Flex,
                Slot::Details => expanded = node.display == Display::Flex,
                Slot::Row(_) if node.display == Display::Flex => rows += 1,
                _ => {}
            }
        }
        assert_eq!((root, root && expanded, rows), (card, body, ids.len()));
        let mut labels = Vec::new();
        for (field, label) in world.query::<(&Field, &Text)>().iter(world) {
            if matches!(field, Field::Id(_)) && !label.0.is_empty() {
                labels.push(label.0.as_str());
            }
        }
        labels.sort();
        assert_eq!(labels.as_slice(), ids);
    }

    fn marked_view() -> ColonyView {
        let mut v = view();
        let network = Network::new(
            v.root,
            Config {
                max_nodes: 32,
                search_budget: 32,
                growth_budget: 8,
                packet_limit: 4,
                hops_per_tick: 1,
                reinforcement: 2,
                decay: 1,
            },
        )
        .unwrap();
        v.nodes = network.nodes().to_vec();
        v.nodes[0].front = false;
        v
    }

    #[test]
    fn colony_marker_distinguishes_front_traffic_and_quiet_tissue() {
        let mut v = marked_view();
        let point = [110, 10];
        let observe = |v: &ColonyView| Readout::read(v, &mut vec![], Some(point));
        let mut tip = v.nodes[0].clone();
        tip.at = [80, 10, 50]; // 3-4-5 m from the mark, at the inclusive boundary.
        tip.parent = Some(0);
        v.nodes.push(tip.clone());
        assert_eq!(observe(&v).phase(true).0, "Сеть у метки");
        v.nodes[1].front = true;
        assert_eq!(observe(&v).phase(true).0, "Рост у метки");
        tip.at = [109, 10, 10];
        tip.flow = true;
        v.nodes.push(tip);
        assert_eq!(observe(&v).phase(true).0, "Метка · рост и поток");
        v.nodes[1].live = false;
        assert_eq!(observe(&v).phase(true).0, "Поток у метки");
        v.nodes[2].connected = false;
        assert_eq!(observe(&v).phase(true).0, "До метки 10 м");
        assert_eq!(observe(&v).phase(false), observe(&v).disconnected());
        v.nodes[0].live = false;
        assert_eq!(observe(&v).phase(true).0, "Корень погиб");
    }

    #[test]
    fn colony_marker_reports_only_a_live_connected_scout_front_near_the_mark() {
        let mut v = marked_view();
        let observe = |v: &ColonyView| Readout::read(v, &mut vec![], Some([110, 10])).phase(true).0;
        let mut tip = v.nodes[0].clone();
        tip.at = [59, 10, 10];
        tip.parent = Some(0);
        tip.front = true;
        tip.scout = true;
        v.nodes.push(tip);
        assert_eq!(observe(&v), "До метки 6 м");
        v.nodes[1].at[0] += 1;
        assert_eq!(observe(&v), "Разведка у метки");
        v.nodes[1].front = false;
        assert_eq!(observe(&v), "Сеть у метки");
        v.nodes[1].front = true;
        let mut cargo = v.nodes[0].clone();
        cargo.at = [111, 10, 10];
        cargo.parent = Some(0);
        cargo.flow = true;
        v.nodes.push(cargo);
        assert_eq!(observe(&v), "Разведка и поток");
        v.nodes[1].connected = false;
        assert_eq!(observe(&v), "Поток у метки");
        v.nodes[1].connected = true;
        v.nodes[1].live = false;
        assert_eq!(observe(&v), "Поток у метки");
        v.nodes[0].live = false;
        assert_eq!(observe(&v), "Корень погиб");
    }

    #[test]
    fn colony_marker_refreshes_while_paused_and_clears_without_a_tick() {
        let mut app = App::new();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(&mut app.world_mut().commands(), camera, &TextFont::default());
        app.world_mut().flush();
        let v = marked_view();
        let ordinary = Readout::read(&v, &mut vec![], None).phase(true).0;
        app.insert_resource(Source(Some(v), 1, false))
            .add_systems(Update, publish);
        let phase = |app: &mut App| {
            app.update();
            let world = app.world_mut();
            world.query::<(&Field, &Text)>().iter(world)
                .find(|(f, _)| matches!(f, Field::Phase))
                .unwrap().1.0.clone()
        };
        assert_eq!(phase(&mut app), ordinary);
        app.insert_resource(Mark([61, 10]));
        assert_eq!(phase(&mut app), "До метки 6 м");
        app.insert_resource(Mark([60, 10]));
        assert_eq!(phase(&mut app), "Сеть у метки");
        app.world_mut().remove_resource::<Mark>();
        assert_eq!(phase(&mut app), ordinary);
    }

    #[test]
    fn switching_maps_at_the_same_tick_clears_native_rows_and_resets_fold() {
        let mut app = App::new();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        let mut first = view();
        first.attacks = vec![contact(1), contact(2), contact(3)];
        app.insert_resource(Source(Some(first), 1, false))
            .add_systems(Update, publish);
        check(&mut app, true, true, &["02", "03", "04"]);
        app.world_mut().resource_mut::<Source>().2 = true;
        check(&mut app, true, false, &["02", "03", "04"]);
        app.insert_resource(Source(None, 2, false));
        check(&mut app, false, false, &[]);
        app.insert_resource(Source(Some(view()), 3, false));
        check(&mut app, true, true, &[]);
        let mut other = view();
        other.attacks.push(contact(0));
        app.insert_resource(Source(Some(other), 4, false));
        check(&mut app, true, true, &["01"]);
        app.insert_resource(Source(Some(view()), 5, false));
        check(&mut app, true, true, &[]);
    }
}
