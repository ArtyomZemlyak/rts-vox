//! Public mineral race. Enemy production, stockpiles and colony internals
//! are not part of the scoreboard. No independent timer or victory latch.
use super::*;
use modding::range_frontier::{Contest, Faction};
use sim_core::blast::{
    battle::Phase,
    frontier::{Progress, Reason},
};

const HEADER: f32 = 24.;
const SCORE: f32 = 20.;
const TRACK: f32 = 2.;
const SUMMARY: f32 = HEADER + 2. * (SCORE + TRACK) + 4.;
const NOTE: f32 = 18.;
const WITH_GOAL: f32 = SUMMARY + NOTE + 8.;
const FULL: f32 = WITH_GOAL + 2. * NOTE;
const GAP: f32 = 8.;

pub(super) fn own_colony(rules: Contest) -> bool {
    rules.player == Faction::Mycelium
}

pub(super) fn column(
    mut viewport: Vec2,
    header: f32,
    top: f32,
    probe: bool,
    inspector: bool,
) -> (Vec2, f32, bool) {
    // Reserve the notice (12 + 88), resource hover breakdown and mining
    // launcher above the radar. On tall screens the probe plot sits above
    // the inspector, not to its right (geo_scan::scope_ui::layout).
    let top = top.max(108.).max(header + 44.);
    if probe && viewport.y >= 840. {
        viewport.y -= 252. + GAP;
    }
    viewport.y -= if probe || inspector { 40. } else { 64. };
    (viewport, top, probe || inspector)
}

// Only material loss on our own finished Bases is observable here.
// Never infer attacker locations or a remaining lifetime from voxel counts.
#[derive(Default)]
pub(super) struct Defense {
    frame: Option<(u64, u32)>,
    prior: Vec<Option<u32>>,
    until: u32,
}

impl Defense {
    pub(super) fn observe(&mut self, scene: &Scene, race: Option<(Contest, Progress)>) -> bool {
        let Some((_, progress)) = race.filter(|(rules, p)| {
            own_colony(*rules) && p.outcome(*rules).is_none()
        }) else {
            self.frame = None;
            self.until = 0;
            self.prior.clear();
            return false;
        };
        let sim = &scene.sim;
        self.observe_units(scene.generation, progress.ticks, sim.units.iter().enumerate().map(|(id, u)| {
            (u.kind == RangeUnitKind::Base && sim.allied(id) && !sim.unit_under_construction(id))
                .then_some(if u.status.alive { u.status.attached } else { 0 })
        }))
    }

    fn observe_units(&mut self, generation: u64, tick: u32, units: impl Iterator<Item = Option<u32>>) -> bool {
        if self.frame == Some((generation, tick)) {
            return tick < self.until;
        }
        if self.frame.is_none_or(|(session, t)| generation != session || tick < t) {
            self.prior.clear();
            self.until = 0;
        }
        self.frame = Some((generation, tick));
        let mut len = 0;
        for (i, size) in units.enumerate() {
            len = i + 1;
            if let Some(last) = self.prior.get_mut(i) {
                if last.zip(size).is_some_and(|(before, now)| now < before) {
                    self.until = tick.saturating_add(4 * modding::clock::HZ);
                }
                *last = size;
            } else {
                self.prior.push(size);
            }
        }
        self.prior.truncate(len);
        tick < self.until
    }
}

// Read only the player's actual opening. A field may start with a single
// Commander or a full expedition. Neither the map name nor a timer tells us
// that a particular tool is present or that an automatic project has started.
fn replicator_action(
    ready: impl Iterator<Item = RangeUnitKind>,
    building_hub: impl FnOnce() -> bool,
) -> Option<&'static str> {
    use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage};
    let mut commander = false;
    let mut hub = false;
    for kind in ready {
        match kind {
            Commander => commander = true,
            Crawler => return Some("Краулер · «Авто» для добычи"),
            GrebenStorage => hub = true,
            _ => {}
        }
    }
    if !commander {
        return None;
    }
    Some(if hub {
        "«Гребень» · «Авто» для роста"
    } else if building_hub() {
        "Защитите стройку «Гребня»"
    } else {
        "Командир · «Авто» для «Гребня»"
    })
}

// Later stages take priority regardless of unit slot order. In particular,
// another hub or an unfinished project cannot hide a working drill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Landing {
    NeedMass,
    Place,
    Site,
    Resume,
    Building,
    LineFull,
    OrderCrawler,
    Queued,
    Making,
    AwaitExit,
    InTransit,
    Unload,
    Ready,
    Assigned,
    DigOrder,
    Cutting,
    Hauling,
}

impl Landing {
    fn text(self, controlled: Option<RangeUnitKind>) -> &'static str {
        use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage};
        match self {
            Self::Place if controlled != Some(Commander) => "Командир · постройте «Гребень»",
            Self::OrderCrawler if controlled != Some(GrebenStorage) => "Выберите «Гребень» для краулера",
            Self::Ready if controlled != Some(Crawler) => "Выберите краулер · Ctrl+ПКМ над жилой",
            Self::NeedMass => "Командир · нужна масса для «Гребня»",
            Self::Place => "«Гребень» · ЛКМ на месте стройки",
            Self::Site => "«Гребень» · площадка намечена",
            Self::Resume => "Командир · ПКМ по стройке «Гребня»",
            Self::Building => "Защитите стройку «Гребня»",
            Self::LineFull => "Очередь «Гребня» заполнена",
            Self::OrderCrawler => "«Стройка / Техника» · Краулер",
            Self::Queued => "Краулер в очереди",
            Self::Making => "Сборка краулера",
            Self::AwaitExit => "Краулер готов · ждёт выпуска",
            Self::InTransit => "Краулер · дождитесь остановки",
            Self::Unload => "Краулер · ПКМ по «Гребню» для сдачи",
            Self::Ready => "Ctrl+ПКМ по грунту над жилой",
            Self::Assigned => "Краулер закреплён за участком",
            Self::DigOrder => "Краулер · приказ на бурение",
            Self::Cutting => "Краулер · бурение породы",
            Self::Hauling => "Краулер · вывоз груза",
        }
    }

    fn commander(cost: Option<u64>, available: u64) -> Option<Self> {
        match cost {
            None | Some(0) => None,
            Some(price) if available < price => Some(Self::NeedMass),
            _ => Some(Self::Place),
        }
    }

    fn crawler(
        order: sim_core::blast::battle::Order,
        hauling: bool,
        cutting: bool,
        assigned: bool,
        full: bool,
    ) -> Self {
        use sim_core::blast::battle::Order;
        if hauling {
            Self::Hauling
        } else if cutting {
            Self::Cutting
        } else if assigned {
            Self::Assigned
        } else if full {
            Self::Unload
        } else if matches!(order, Order::Dig(_)) {
            Self::DigOrder
        } else if matches!(order, Order::Pilot { .. } | Order::Move) {
            Self::InTransit
        } else {
            Self::Ready
        }
    }

    fn production(progress: Option<(u32, u32, u64, u64)>) -> Self {
        match progress {
            Some((done, total, paid, price))
                if total > 0 && done >= total && price > 0 && paid >= price => Self::AwaitExit,
            Some((done, _, paid, _)) if done > 0 || paid > 0 => Self::Making,
            _ => Self::Queued,
        }
    }
}

fn visitor_action(sim: &sim_core::blast::BlastRange, controlled: Option<usize>) -> Option<&'static str> {
    use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage};
    use sim_core::blast::battle::Order;

    if sim.battle.phase != Phase::Fighting {
        return None;
    }

    let economy = sim.mining()?.data();
    let site = sim.construction_progress_views().find(|s| s.allied && s.kind == GrebenStorage);
    let mut stage = site.as_ref().map(|_| Landing::Site);
    let mut commander = None;
    let mut hub = false;
    let mut full_crawler = false;
    let mut selected = None;
    for (id, unit) in sim.units.iter().enumerate() {
        if !unit.status.alive || !sim.allied(id) {
            continue;
        }
        let Some(order) = sim.battle.actors.get(id).map(|a| a.order) else {
            continue;
        };
        if unit.kind == Commander && sim.commander_tool_tip(id).is_some() {
            if let Some(s) = &site {
                if order == Order::Build(s.id) {
                    stage = stage.max(Some(Landing::Building));
                } else if s.unit.is_some() && sim.can_commander_build(id, s.id) {
                    stage = stage.max(Some(Landing::Resume));
                }
            }
            if Some(id) == controlled {
                selected = Some(Commander);
                commander = Some(id);
            } else {
                commander.get_or_insert(id);
            }
        } else if unit.kind == Crawler
            && economy.digs(Crawler)
            && unit.status.engine
            && unit.crawler_tool_intact()
            && !sim.unit_under_construction(id)
            && !sim.is_rail_bound(id)
        {
            let Some((held, capacity)) = sim.tank_fill(id).filter(|&(_, cap)| cap > 0) else {
                continue;
            };
            let job = Landing::crawler(
                order,
                sim.hauling(id),
                sim.crawler_bore_cutting(id),
                sim.unit_mining_region(id).is_some(),
                held >= capacity,
            );
            if Some(id) == controlled && job == Landing::Ready {
                selected = Some(Crawler);
            }
            if job == Landing::Unload {
                full_crawler = true;
            } else {
                stage = stage.max(Some(job));
            }
        } else if economy.produces(unit.kind, Crawler) && !sim.unit_under_construction(id) {
            hub |= unit.kind == GrebenStorage;
            if sim.production_front(id) == Some(Crawler) {
                stage = stage.max(Some(Landing::production(sim.production_progress(id))));
                continue;
            }
            let queue = sim.production_queue(id).unwrap_or_default();
            if queue.contains(&Crawler) {
                stage = stage.max(Some(Landing::Queued));
            } else if unit.kind == GrebenStorage {
                if economy.production.as_ref().is_some_and(|p| queue.len() >= p.queue as usize) {
                    stage = stage.max(Some(Landing::LineFull));
                } else if sim.production_quote(id, Crawler)
                    .is_some_and(|(cost, ticks, _)| cost > 0 && ticks > 0)
                {
                    if Some(id) == controlled {
                        selected = Some(GrebenStorage);
                    }
                    stage = stage.max(Some(Landing::OrderCrawler));
                }
            }
        }
    }
    if hub && full_crawler {
        stage = stage.max(Some(Landing::Unload));
    }
    if hub && stage.is_none() {
        return None; // no valid crawler quote, do not propose another hub
    }
    stage
        .or_else(|| {
            if !economy.produces(GrebenStorage, Crawler) {
                return None;
            }
            Landing::commander(
                sim.construction_cost(GrebenStorage),
                sim.commander_accessible_matter(commander?),
            )
        })
        .map(|job| job.text(selected))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Frame {
    rules: Contest,
    ore: [u64; 2],
    made: u64,
    seconds: u32,
    paused: bool,
    outcome: Option<(Phase, Reason)>,
    root_lost: bool,
    damaged: bool,
    opening: Option<&'static str>,
}

impl Frame {
    fn read(rules: Contest, p: Progress, paused: bool) -> Self {
        Self {
            rules,
            ore: [p.player.ore, p.rival.ore],
            made: p.player.fabricated,
            paused,
            seconds: rules
                .ticks()
                .saturating_sub(p.ticks)
                .div_ceil(modding::clock::HZ),
            outcome: p.outcome(rules),
            root_lost: false,
            damaged: false,
            opening: None,
        }
    }

    fn with_opening(mut self, scene: &Scene, controlled: Option<usize>) -> Self {
        let sim = &scene.sim;
        if self.outcome.is_some() || self.ore[0] != 0 || self.seconds <= 60
            || own_colony(self.rules) || sim.battle.autonomous
        {
            return self;
        }
        if self.rules.player == Faction::Aliens {
            self.opening = visitor_action(sim, controlled);
            return self;
        }
        let ready = sim.units.iter().enumerate().filter_map(|(id, unit)| {
            let kind = unit.kind;
            if !unit.status.alive || !sim.allied(id) {
                return None;
            }
            match kind {
                RangeUnitKind::Commander if sim.commander_tool_tip(id).is_some() => Some(kind),
                RangeUnitKind::Crawler
                    if unit.status.engine && !sim.is_rail_bound(id) && !sim.hauling(id)
                        && sim.unit_mining_region(id).is_none() && unit.crawler_tool_intact() => Some(kind),
                RangeUnitKind::GrebenStorage if !sim.unit_under_construction(id) => Some(kind),
                _ => None,
            }
        });
        self.opening = replicator_action(ready, || {
            sim.construction_progress_views().any(|s| s.allied && s.kind == RangeUnitKind::GrebenStorage)
        });
        self
    }

    fn with_root_loss(mut self, lost: bool) -> Self {
        self.root_lost = lost && own_colony(self.rules) && self.outcome.is_none();
        self
    }

    fn with_damage(mut self, damaged: bool) -> Self {
        self.damaged = damaged && own_colony(self.rules) && self.outcome.is_none();
        self
    }

    fn amount(self, side: usize) -> String {
        let ore = self.ore[side];
        let quota = self.rules.quota(side == 0);
        let count = mass(ore);
        let goal = mass(quota);
        // Bank display rounds large totals. Don't imply victory a tick early.
        let less = if ore < quota && count == goal {
            "<"
        } else {
            ""
        };
        format!("{less}{count} / {goal}")
    }

    fn tenths(self, side: usize) -> u32 {
        let quota = self.rules.quota(side == 0);
        (u128::from(self.ore[side].min(quota)) * 1000 / u128::from(quota)) as u32
    }

    fn share(self, side: usize) -> String {
        let n = self.tenths(side);
        match n {
            0 if self.ore[side] > 0 => "<0,1%".into(),
            _ if n % 10 == 0 => format!("{}%", n / 10),
            _ => format!("{},{}%", n / 10, n % 10),
        }
    }

    fn title(self) -> (String, Color) {
        let Some((phase, reason)) = self.outcome else {
            if self.damaged {
                let warning = if self.paused { "УРОН БАЗЕ  ·  ПАУЗА" } else { "БАЗА ПОВРЕЖДЕНА" };
                return (warning.into(), theme::DANGER_TEXT);
            }
            if self.root_lost {
                let warning = if self.paused { "КОРЕНЬ ПОГИБ  ·  ПАУЗА" } else { "КОРЕНЬ ПОГИБ" };
                return (warning.into(), theme::DANGER_TEXT);
            }
            let name = if self.paused {
                "МИНЕРАЛЫ  ·  ПАУЗА"
            } else {
                "МИНЕРАЛЫ"
            };
            return (name.into(), theme::TEXT);
        };
        let (result, ink) = match phase {
            Phase::Victory => ("ПОБЕДА", theme::CYAN),
            Phase::Defeat => ("ПОРАЖЕНИЕ", theme::DANGER_TEXT),
            Phase::Draw => ("НИЧЬЯ", theme::LAVENDER),
            Phase::Setup | Phase::Fighting => return ("МИНЕРАЛЫ".into(), theme::TEXT),
        };
        let by = match reason {
            Reason::Headquarters if phase == Phase::Draw => "ОБЕ ЦЕЛИ",
            Reason::Headquarters
                if self.rules.faction(phase == Phase::Defeat) == Faction::Mycelium =>
            {
                "БАЗА"
            }
            Reason::Headquarters => "КОМАНДИР",
            Reason::Extraction => "КВОТА",
            Reason::Time => "ВРЕМЯ",
        };
        (format!("{result}  ·  {by}"), ink)
    }

    fn objective(self) -> &'static str {
        if let Some((phase, reason)) = self.outcome {
            return match (reason, phase) {
                (Reason::Time, Phase::Draw) => "Обе стороны выполнили одинаковую долю",
                (Reason::Time, Phase::Victory) => "Ваша доля квоты выше",
                (Reason::Time, _) => "У соперника выше доля квоты",
                (Reason::Extraction, Phase::Draw) => "Квоты выполнены одновременно",
                (Reason::Extraction, Phase::Victory) => "Вы первыми выполнили квоту",
                (Reason::Extraction, _) => "Соперник первым выполнил квоту",
                (Reason::Headquarters, Phase::Draw) => "Обе стороны потеряли главную цель",
                (Reason::Headquarters, _) => match self.rules.faction(phase == Phase::Defeat) {
                    Faction::Mycelium => "База грибницы уничтожена",
                    _ => "Командир уничтожен",
                },
            };
        }
        if self.root_lost {
            return "Корень погиб. Уничтожьте командира";
        }
        match self.rules.rival {
            Faction::Mycelium => "Добудьте квоту или уничтожьте базу",
            _ if own_colony(self.rules) => "Доставьте квоту или уничтожьте командира",
            _ => "Выполните квоту или уничтожьте командира",
        }
    }

    fn hint(self) -> String {
        if self.outcome.is_some() {
            return format!("Доля квоты   ·   Вы {}   ·   Враг {}", self.share(0), self.share(1));
        }
        if self.root_lost {
            return "Доставленная руда остаётся в зачёте".into();
        }
        match self.rules.player {
            Faction::Terrans | Faction::Cybers if self.opening.is_some() => {
                "Ручной приказ отменяет «Авто»".into()
            }
            Faction::Terrans | Faction::Cybers => {
                let industry = self.rules.industry(true).unwrap();
                format!(
                    "На рост сети до {}% притока",
                    industry.growth_percent
                )
            }
            Faction::Aliens if self.made == 0 => "Синтез «Гребня» вне квоты".into(),
            Faction::Aliens => format!("Синтез +{} вне квоты", mass(self.made)),
            Faction::Mycelium if self.damaged => "Потеря последней базы — поражение".into(),
            Faction::Mycelium => "Защитите базу. Зачёт груза у корня".into(),
        }
    }
}

#[derive(Component)]
enum Part {
    Card,
    Goal,
    Notes,
    Bar(usize),
}

#[derive(Component, Copy, Clone)]
enum Label {
    Title,
    Timer,
    Side(usize),
    Amount(usize),
    Share(usize),
    Goal,
    Limit,
    Hint,
}

impl Label {
    fn content(self, frame: Frame) -> (String, Color) {
        let side_ink = |i| {
            if i == 0 {
                theme::CYAN
            } else {
                theme::DANGER_TEXT
            }
        };
        match self {
            Self::Title => frame.title(),
            Self::Timer => {
                let prefix = if frame.outcome.is_none() && !frame.paused {
                    "До конца  "
                } else {
                    ""
                };
                (
                    format!(
                        "{prefix}{:02}:{:02}",
                        frame.seconds / 60,
                        frame.seconds % 60
                    ),
                    theme::LAVENDER,
                )
            }
            Self::Side(i) => {
                let name = match frame.rules.faction(i == 0) {
                    Faction::Terrans => "Земляне",
                    Faction::Cybers => "Киберы",
                    Faction::Aliens => "Пришельцы",
                    Faction::Mycelium => "Грибница",
                };
                let who = if i == 0 { "Вы" } else { "Враг" };
                (format!("{who} · {name}"), side_ink(i))
            }
            Self::Amount(i) => (frame.amount(i), theme::TEXT),
            Self::Share(i) => (frame.share(i), side_ink(i)),
            Self::Goal => (
                frame.objective().into(),
                if frame.root_lost { theme::DANGER_TEXT } else { theme::TEXT },
            ),
            Self::Limit => {
                let rule = if frame.outcome.is_none() {
                    frame.opening.unwrap_or("В конце побеждает лидер по доле квоты")
                } else {
                    "Итоговая добыча  /  квота минералов"
                };
                (rule.into(), theme::LAVENDER)
            }
            Self::Hint => (
                frame.hint(),
                if frame.damaged && !frame.root_lost { theme::DANGER_TEXT } else { theme::INSTRUMENT },
            ),
        }
    }
}

fn label(p: &mut ChildSpawnerCommands, font: &TextFont, size: f32, field: Label) {
    p.spawn((
        field,
        Text::new(""),
        TextColor(theme::TEXT),
        TextLayout::no_wrap(),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        Pickable::IGNORE,
    ));
}

pub(super) fn build(commands: &mut Commands, camera: Entity, base: &TextFont, data: &TextFont) {
    commands
        .spawn((
            Part::Card,
            HitIsland,
            bevy::ui::RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            ZIndex(10),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                left: px(16),
                width: px(WIDTH),
                padding: UiRect::horizontal(px(12)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS.with_alpha(0.88)),
            BorderColor::all(theme::LAVENDER),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 4., theme::INSTRUMENT.with_alpha(0.18));
            p.spawn(horizontal(HEADER)).with_children(|p| {
                label(p, data, 16., Label::Title);
                label(p, data, 16., Label::Timer);
            });
            for (i, color) in [theme::CYAN, theme::DANGER].into_iter().enumerate() {
                p.spawn(horizontal(SCORE)).with_children(|p| {
                    label(p, data, 14., Label::Side(i));
                    label(p, data, 14., Label::Amount(i));
                    label(p, data, 14., Label::Share(i));
                });
                p.spawn((
                    horizontal(TRACK),
                    BackgroundColor(theme::INSTRUMENT.with_alpha(0.20)),
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        Part::Bar(i),
                        Node {
                            width: percent(0),
                            height: percent(100),
                            ..default()
                        },
                        BackgroundColor(color),
                        Pickable::IGNORE,
                    ));
                });
            }
            p.spawn((
                Part::Goal,
                Node {
                    margin: UiRect::top(px(6)),
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
            ))
            .with_children(|p| {
                p.spawn(horizontal(NOTE))
                    .with_children(|p| label(p, base, 14., Label::Goal));
                p.spawn((Part::Notes, horizontal(NOTE)))
                    .with_children(|p| label(p, base, 14., Label::Limit));
                p.spawn((Part::Notes, horizontal(NOTE)))
                    .with_children(|p| label(p, data, 14., Label::Hint));
            });
        });
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct Instrument<'w, 's> {
    scene: Option<Res<'w, Scene>>,
    workshop: Option<Res<'w, Workshop>>,
    nodes: Query<'w, 's, (&'static Part, &'static mut Node), Without<Slot>>,
    labels:
        Query<'w, 's, (&'static Label, &'static mut Text, &'static mut TextColor), Without<Field>>,
    last: Local<'s, Option<Frame>>,
}

// Leave space for the colony toggle even if all its contact rows must fold.
fn layout(viewport: Vec2, top: f32, scanning: bool, colony: bool) -> Option<f32> {
    let free = free_height(viewport, top, scanning);
    if viewport.x < WIDTH + 32. || free < SUMMARY {
        return None;
    }
    let toggle = if colony { GAP + TITLE } else { 0. };
    // Give the objective priority over the
    // faction hint and tiebreak details. Preserve the colony toggle.
    Some(if free >= FULL + toggle {
        FULL
    } else if free >= WITH_GOAL + toggle {
        WITH_GOAL
    } else {
        SUMMARY
    })
}

impl Instrument<'_, '_> {
    pub(super) fn refresh(
        &mut self,
        contest: Option<(Contest, Progress, bool, bool)>,
        viewport: Vec2,
        top: f32,
        scanning: bool,
        paused: bool,
    ) -> f32 {
        let active = contest.and_then(|(rules, p, root_lost, damaged)| {
            let height = layout(viewport, top, scanning, own_colony(rules))?;
            let mut frame = Frame::read(rules, p, paused).with_root_loss(root_lost).with_damage(damaged);
            if let Some(scene) = self.scene.as_deref().filter(|_| height == FULL) {
                frame = frame.with_opening(scene, self.workshop.as_deref().and_then(|w| w.controlled));
            }
            Some((frame, height))
        });
        let Some((frame, height)) = active else {
            if self.last.take().is_some() {
                for (part, mut node) in &mut self.nodes {
                    if matches!(part, Part::Card) {
                        display(&mut node, false);
                    }
                }
            }
            return top;
        };
        let changed = *self.last != Some(frame);
        for (part, mut node) in &mut self.nodes {
            match *part {
                Part::Card => {
                    display(&mut node, true);
                    if node.top != px(top) {
                        node.top = px(top);
                    }
                    if node.height != px(height) {
                        node.height = px(height);
                    }
                }
                Part::Goal => display(&mut node, height >= WITH_GOAL),
                Part::Notes => display(&mut node, height == FULL),
                Part::Bar(i) if changed => {
                    let w = percent(frame.tenths(i) as f32 / 10.);
                    if node.width != w {
                        node.width = w;
                    }
                }
                Part::Bar(_) => {}
            }
        }
        if changed {
            *self.last = Some(frame);
            for (field, mut text, mut ink) in &mut self.labels {
                let (next, color) = field.content(frame);
                if text.0 != next {
                    text.0 = next;
                }
                if ink.0 != color {
                    ink.0 = color;
                }
            }
        }
        top + height + GAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Contest {
        Contest {
            player: Faction::Aliens,
            rival: Faction::Mycelium,
            machine_quota: 400_000_000,
            colony_quota: 960_000,
            seconds: 120,
            ..Contest::stock()
        }
    }

    #[test]
    fn frontier_first_action_follows_available_machines_and_construction() {
        use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage};
        let prompt = |units: &[RangeUnitKind], building| {
            replicator_action(units.iter().copied(), || building).unwrap()
        };
        assert!(prompt(&[Commander], false).contains("«Авто»"));
        assert!(prompt(&[Commander], true).contains("стройку"));
        let hub = prompt(&[Commander, GrebenStorage], false);
        let drill = prompt(&[Commander, GrebenStorage, Crawler], false);
        assert!(hub.contains("«Гребень»") && hub.contains("«Авто»"));
        assert!(drill.contains("Краулер") && drill.contains("«Авто»"));
    }

    #[test]
    fn frontier_alien_landing_requires_a_quote_and_respects_the_real_queue() {
        use super::Landing::*;
        assert_eq!(Landing::commander(None, 100), None);
        assert_eq!(Landing::commander(Some(0), 100), None);
        assert_eq!(Landing::commander(Some(100), 99), Some(NeedMass));
        assert_eq!(Landing::commander(Some(100), 100), Some(Place));
        use modding::range::RangeUnitKind::{Commander, GrebenStorage};
        assert!(Place.text(None).contains("Командир · постройте"));
        let place = Place.text(Some(Commander));
        assert!(place.contains("Гребень") && place.contains("ЛКМ"));
        assert!(Resume.text(Some(Commander)).contains("ПКМ"));
        assert!(OrderCrawler.text(Some(Commander)).contains("Гребень"));
        assert!(OrderCrawler.text(Some(GrebenStorage)).contains("Техника"));
        assert_eq!(Landing::production(None), Queued);
        assert_eq!(Landing::production(Some((0, 240, 0, 100))), Queued);
        assert_eq!(Landing::production(Some((239, 240, 100, 100))), Making);
        assert_eq!(Landing::production(Some((240, 240, 99, 100))), Making);
        assert_eq!(Landing::production(Some((240, 240, 100, 100))), AwaitExit);
        assert_eq!(OrderCrawler.max(LineFull), OrderCrawler);
        assert_eq!(Queued.max(OrderCrawler), Queued);
        assert_eq!(Site.max(Building).max(Place), Building);
        assert_eq!(AwaitExit.max(Ready), Ready);
    }

    #[test]
    fn frontier_alien_landing_does_not_redirect_a_working_crawler() {
        use sim_core::blast::battle::Order;
        use super::Landing::*;
        let dig = Order::Dig([50, 8, 100]);
        let state = Landing::crawler;
        assert_eq!(state(Order::Auto, false, false, false, false), Ready);
        assert!(Ready.text(Some(RangeUnitKind::Commander)).contains("Выберите краулер"));
        assert!(Ready.text(Some(RangeUnitKind::Crawler)).contains("Ctrl+ПКМ по грунту"));
        assert_eq!(state(Order::Move, false, false, false, false), InTransit);
        assert_eq!(state(dig, false, false, false, false), DigOrder);
        assert_eq!(state(dig, false, true, false, false), Cutting);
        assert_eq!(state(dig, false, false, true, false), Assigned);
        assert_eq!(state(dig, true, false, true, true), Hauling);
        assert_eq!(state(Order::Hold, false, false, false, true), Unload);
        for stage in [Assigned, DigOrder, Cutting, Hauling] {
            assert_eq!(Ready.max(stage), stage);
            assert_eq!(stage.max(Ready), stage);
            assert!(!stage.text(Some(RangeUnitKind::Crawler)).contains("Ctrl+ПКМ"));
        }
    }

    #[test]
    fn frontier_public_score_is_ore_only_and_each_quota_is_independent() {
        let rules = game();
        let mut p = Progress::default();
        p.player.ore = rules.machine_quota / 4;
        p.rival.ore = rules.colony_quota / 2;
        p.player.fabricated = 500_000_000;
        let f = Frame::read(rules, p, false);
        assert_eq!(f.amount(0), "1 000 / 4 000");
        assert_eq!(f.amount(1), "4,8 / 9,6");
        assert_eq!((f.tenths(0), f.tenths(1)), (250, 500));
        assert!(f.hint().contains("+5 000 вне квоты"));
        assert_eq!(f.outcome, None);
        assert!(!own_colony(rules));
        assert!(f.objective().contains("базу"));
        let reversed = Contest {
            player: rules.rival,
            rival: rules.player,
            ..rules
        };
        p.player.fabricated = 0;
        std::mem::swap(&mut p.player, &mut p.rival);
        let own = Frame::read(reversed, p, false);
        p.rival.fabricated = u64::MAX;
        assert!(own == Frame::read(reversed, p, false));
        assert!(own_colony(reversed));
        assert!(own.objective().contains("командира"));
        assert!(own.hint().contains("корня"));
        let lost = own.with_root_loss(true);
        assert!(lost.objective().contains("Корень погиб"));
        assert!(lost.hint().contains("в зачёте"));
        assert_eq!(lost.share(0), own.share(0));
        assert!(f.with_root_loss(true) == f);
        let ended = Frame { outcome: Some((Phase::Defeat, Reason::Time)), ..own };
        assert!(ended.with_root_loss(true) == ended);
        assert_eq!(own.share(0), "50%");
    }

    #[test]
    fn frontier_damage_uses_only_own_attached_mass_and_expires_on_game_time() {
        let mut state = Defense::default();
        let mut read = |session, t, sizes: [Option<u32>; 2]| {
            state.observe_units(session, t, sizes.into_iter())
        };
        assert!(!read(1, 1, [None, Some(100)]));
        assert!(!read(1, 2, [Some(1), Some(101)]));
        assert!(!read(1, 3, [None, Some(101)]));
        assert!(read(1, 4, [None, Some(100)]));
        assert!(read(1, 4, [None, Some(100)])); // paused
        assert!(read(1, 4 + 4 * modding::clock::HZ - 1, [None, Some(100)]));
        assert!(!read(1, 4 + 4 * modding::clock::HZ, [None, Some(100)]));
        assert!(read(1, 100, [None, Some(90)]));
        assert!(!read(2, 100, [None, Some(1)]));
        assert!(read(2, 101, [None, Some(0)]));
        assert!(!read(2, 50, [None, Some(4)]));
    }

    #[test]
    fn frontier_damage_is_visible_when_notes_fold_and_never_masks_the_result() {
        let rules = Contest { player: Faction::Mycelium, rival: Faction::Cybers, ..game() };
        let normal = Frame::read(rules, Progress::default(), false);
        let damaged = normal.with_damage(true);
        assert!(damaged.title().0.contains("БАЗА"));
        assert!(damaged.hint().contains("поражение"));
        assert!(normal.hint().contains("базу"));
        let paused = Frame { paused: true, ..damaged };
        assert!(paused.title().0.contains("ПАУЗА"));
        assert!(paused.with_root_loss(true).objective().contains("Корень погиб"));
        for player in [Faction::Terrans, Faction::Aliens, Faction::Cybers] {
            let f = Frame::read(Contest { player, ..game() }, Progress::default(), false);
            assert!(f == f.with_damage(true));
        }
        let end = Frame { outcome: Some((Phase::Defeat, Reason::Headquarters)), ..normal };
        assert!(end.with_damage(true) == end);
        assert!(end.title().0.contains("ПОРАЖЕНИЕ"));
    }

    #[test]
    fn frontier_countdown_and_result_follow_completed_ticks_even_with_equal_display_values() {
        let rules = game();
        let mut p = Progress::default();
        p.ticks = rules.ticks() - 1;
        p.player.ore = rules.machine_quota - 1;
        p.rival.ore = rules.colony_quota - 1;
        let f = Frame::read(rules, p, true);
        assert!(f.title().0.contains("ПАУЗА"));
        assert_eq!(Label::Timer.content(f).0, "00:01");
        assert_eq!(f.amount(0), "<4 000 / 4 000");
        assert_eq!(f.share(0), "99,9%");
        assert_eq!(f.share(1), "99,9%");
        assert!(f.outcome.is_none());
        p.ticks += 1;
        let end = Frame::read(rules, p, true);
        assert_eq!(Label::Timer.content(end).0, "00:00");
        assert_eq!(end.title().0, "ПОБЕДА  ·  ВРЕМЯ");
        assert!(end.hint().starts_with("Доля квоты"));
        p.rival.ore += 1;
        let loss = Frame::read(rules, p, false);
        assert_eq!(loss.title().0, "ПОРАЖЕНИЕ  ·  КВОТА");
        p.player.ore = u64::MAX;
        let draw = Frame::read(rules, p, false);
        assert_eq!(draw.share(0), "100%");
        assert_eq!(draw.title().0, "НИЧЬЯ  ·  КВОТА");
    }

    #[test]
    fn frontier_keeps_the_objective_before_secondary_notes() {
        for colony in [false, true] {
            let reserved = if colony { GAP + TITLE } else { 0. };
            let fit = |h| layout(Vec2::new(1280., 108. + 232. + h + reserved), 108., false, colony);
            assert_eq!(fit(WITH_GOAL - 1.), Some(SUMMARY));
            assert_eq!(fit(WITH_GOAL), Some(WITH_GOAL));
            assert_eq!(fit(FULL - 1.), Some(WITH_GOAL));
            assert_eq!(fit(FULL), Some(FULL));
        }
    }

    #[test]
    fn frontier_reserves_notice_hover_mining_and_colony_at_native_scales() {
        for size in [
            Vec2::new(1280., 720.),
            Vec2::new(1920., 1080.),
            Vec2::new(3840., 2160.),
        ] {
            let viewport = size / hud::scale(size);
            let (v, top, scan) = column(viewport, 64., 88., false, false);
            assert!(top >= 108.);
            assert_eq!(layout(v, top, scan, true), Some(FULL));
            let next = top + FULL + GAP;
            assert_eq!(geometry(v, next, scan, 0), Some(false));
            assert_eq!(geometry(v, next, scan, ROWS), Some(false));
            let rows = contact_rows(free_height(v, next, scan));
            assert_eq!(rows, if size.x == 1280. { 2 } else { ROWS });
            assert!(next + TITLE + BODY + ROW * rows as f32 <= v.y - 232.);
            let (v, top, scan) = column(viewport, 64., 88., true, true);
            let h = layout(v, top, scan, true).unwrap();
            let dock = if viewport.y >= 840. { 796. } else { 536. };
            assert!(top + h <= viewport.y - dock);
        }
        let (v, t, s) = column(Vec2::new(960., 540.), 64., 88., true, true);
        assert_eq!(layout(v, t, s, true), None);
    }

    #[derive(Resource, Default)]
    struct Source(Option<(Contest, Progress)>);

    fn update(
        source: Res<Source>,
        mut instrument: Instrument,
        _colony_nodes: Query<(&Slot, &mut Node)>,
        _colony_labels: Query<(&Field, &mut Text, &mut TextColor)>,
    ) {
        instrument.refresh(source.0.map(|(c,p)| (c,p,false,false)), Vec2::new(1280., 720.), 108., false, false);
    }

    #[test]
    fn frontier_native_card_rebinds_seats_at_same_tick_and_hides_on_exit() {
        let mut app = App::new();
        let camera = app.world_mut().spawn(Camera2d).id();
        super::super::build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.init_resource::<Source>().add_systems(Update, update);
        let rules = game();
        let mut p = Progress::default();
        p.player.ore = rules.machine_quota / 2;
        app.insert_resource(Source(Some((rules, p))));
        app.update();
        let w = app.world_mut();
        assert!(w
            .query::<(&Part, &Node)>()
            .iter(w)
            .any(|(part, n)| matches!(part, Part::Bar(0)) && n.width == percent(50)));
        let next = Contest {
            player: Faction::Mycelium,
            rival: Faction::Cybers,
            ..rules
        };
        app.insert_resource(Source(Some((next, Progress::default()))));
        app.update();
        let w = app.world_mut();
        assert!(w
            .query::<(&Label, &Text)>()
            .iter(w)
            .any(|(field, t)| matches!(field, Label::Side(0)) && t.0 == "Вы · Грибница"));
        assert!(w
            .query::<(&Part, &Node)>()
            .iter(w)
            .any(|(part, n)| matches!(part, Part::Bar(0)) && n.width == percent(0)));
        app.insert_resource(Source(None));
        app.update();
        let w = app.world_mut();
        assert!(w
            .query::<(&Part, &Node)>()
            .iter(w)
            .any(|(part, n)| matches!(part, Part::Card) && n.display == Display::None));
    }
}
