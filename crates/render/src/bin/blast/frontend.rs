//! Application navigation. Modes keep using their existing scene/control paths.
use super::*;
use bevy::camera::RenderTarget;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::ui::FocusPolicy;
use bevy::window::{CursorGrabMode, CursorOptions};
use panel::theme;
use modding::range_frontier::Faction;
pub(super) use super::battle_maps::faction_arg;
#[path = "frontend_skin.rs"]
mod skin;
pub use skin::sync as skin_sync;
pub(super) use skin::{readability, ReadableInk};

/// Bevy's atmosphere probes need an active 3D view to allocate their shared
/// GPU uniforms. A tiny offscreen target keeps those resources valid while
/// the menu covers the window, without drawing a full-resolution world.
#[derive(Resource, Default)]
pub struct MenuTarget {
    image: Handle<Image>,
    pub(super) original: Option<RenderTarget>,
}
pub fn setup_menu_target(commands: &mut Commands, images: &mut Assets<Image>) {
    let image = images.add(Image::new_target_texture(
        32,
        32,
        bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    commands.insert_resource(MenuTarget {
        image,
        original: None,
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    Session,
    Home,
    BattleRoom,
    Settings,
    Help,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    Frontier(Faction, Faction),
    Contacts,
    Growth(u8),
    Skirmish,
    Survey,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Destination {
    Range,
    Trial(Trial),
    Rail,
    Battle,
    CommanderBattle,
    CommanderSpectate,
    Expedition,
    SandboxMap,
    Laboratory,
    Spectate,
}
impl Trial {
    pub(super) fn layout(self) -> Result<(&'static str, RangeLayout), String> {
        // These are complete authored worlds, not sectors of the current range.
        let (title, source) = match self {
            Trial::Frontier(player, rival) => {
                let (_, map) = battle_maps::mineral_field(player, rival)?;
                return Ok((mineral_title(player), map));
            }
            Trial::Contacts => ("Колония · 3 контакта", include_str!("../../../../../data/range-mycelium.ron")),
            Trial::Skirmish => ("Колония · бой 3 × 3", include_str!("../../../../../data/range-mycelium-skirmish.ron")),
            Trial::Growth(_) => ("Рост колонии · Alt+2 ветвь · Alt+3 руда", include_str!("../../../../../data/range-mycelium-branches.ron")),
            Trial::Survey => ("Рудничный узел · Геосканер [H]", include_str!("../../../../../data/range-ore-junction.ron")),
        };
        let mut layout = super::playable_layout(source)?;
        if let Trial::Growth(count) = self {
            layout = modding::range_colony::ore_prefix(layout, usize::from(count))?;
        }
        Ok((title, layout))
    }
}

pub(super) fn mineral_title(player: Faction) -> &'static str {
    match player {
        Faction::Terrans => "Борьба за жилы · Земляне",
        Faction::Cybers => "Борьба за жилы · Киберы",
        Faction::Aliens => "Борьба за жилы · Пришельцы",
        Faction::Mycelium => "Борьба за жилы · Грибница",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HomeList {
    #[default]
    Main,
    Trials,
    Factions,
    Rivals(Faction),
}

impl Destination {
    fn command(self) -> panel::Action {
        match self {
            Self::Range => panel::Action::RangeMode,
            Self::Trial(trial) => panel::Action::Trial(trial),
            Self::Rail => panel::Action::Skirmish(28),
            Self::Battle => panel::Action::BattleWorld,
            Self::CommanderBattle => panel::Action::BattleCommanders,
            Self::CommanderSpectate => panel::Action::BattleCommandersAuto,
            Self::Expedition => panel::Action::Expedition,
            Self::SandboxMap => panel::Action::SandboxMap,
            Self::Laboratory => panel::Action::Laboratory,
            Self::Spectate => panel::Action::BattleWorldAuto,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BattleSetup {
    pub second_start: bool,
    map: usize,
    pub player_stock: u64,
    pub enemy_stock: u64,
    pub player_doctrine: modding::range_economy::AiDoctrine,
    pub doctrine: modding::range_economy::AiDoctrine,
    pub spectator: bool,
    pub sandbox: bool,
}
impl Default for BattleSetup {
    fn default() -> Self {
        Self {
            second_start: false,
            map: 0,
            player_stock: modding::range_economy::Balance::stock().initial_matter,
            enemy_stock: modding::range_economy::Balance::stock().initial_matter,
            player_doctrine: modding::range_economy::AiDoctrine::Adaptive,
            doctrine: modding::range_economy::AiDoctrine::Adaptive,
            spectator: false,
            sandbox: false,
        }
    }
}
impl BattleSetup {
    pub fn field(&self) -> &'static battle_maps::Field {
        &battle_maps::FIELDS[self.map]
    }
    fn step_map(&mut self, forward: bool) {
        let n = battle_maps::FIELDS.len();
        self.map = (self.map + if forward { 1 } else { n - 1 }) % n;
    }
    fn step_mode(&mut self, forward: bool) {
        let next = match (self.spectator, self.sandbox, forward) {
            (false, false, true) | (false, true, false) => (true, false),
            (true, false, true) | (false, false, false) => (false, true),
            _ => (false, false),
        };
        (self.spectator, self.sandbox) = next;
    }
}

pub(super) fn step_mood(current: render::world_light::Mood, forward: bool) -> render::world_light::Mood {
    use render::world_light::Mood;
    const CYCLE: [Mood; 3] = [Mood::Golden, Mood::Dusk, Mood::Overcast];
    match CYCLE.iter().position(|&m| m == current) {
        Some(i) => CYCLE[(i + if forward { 1 } else { CYCLE.len() - 1 }) % CYCLE.len()],
        None if forward => CYCLE[0],
        None => *CYCLE.last().unwrap(),
    }
}
pub(super) fn mood_label(mood: render::world_light::Mood) -> &'static str {
    use render::world_light::Mood;
    match mood {
        Mood::Golden => "ДЕНЬ",
        Mood::Dusk => "ЗАКАТ",
        Mood::Overcast => "ОБЛАЧНО",
        Mood::Legacy => "КЛАССИКА",
    }
}

const STOCK_STEPS: [u64; 5] = [
    50_000_000,
    100_000_000,
    150_000_000,
    225_000_000,
    300_000_000,
];
fn step_stock(value: u64, forward: bool) -> u64 {
    match STOCK_STEPS.iter().position(|&v| v == value) {
        Some(i) if forward => STOCK_STEPS[(i + 1) % STOCK_STEPS.len()],
        Some(i) => STOCK_STEPS[(i + STOCK_STEPS.len() - 1) % STOCK_STEPS.len()],
        None if forward => STOCK_STEPS[0],
        None => *STOCK_STEPS.last().unwrap(),
    }
}

pub(super) fn doctrine_label(doctrine: modding::range_economy::AiDoctrine) -> &'static str {
    use modding::range_economy::AiDoctrine;
    match doctrine {
        AiDoctrine::Adaptive => "АДАПТИВНАЯ",
        AiDoctrine::Blitz => "БЛИЦ-НАТИСК",
        AiDoctrine::Industrial => "ГРЕБЕНЬ-БУМ",
        AiDoctrine::TechSurge => "ТЕХНОРЫВОК",
        AiDoctrine::Fortress => "ОСАДНЫЙ РУБЕЖ",
    }
}

pub(super) fn doctrine_summary(doctrine: modding::range_economy::AiDoctrine) -> &'static str {
    use modding::range_economy::AiDoctrine;
    match doctrine {
        AiDoctrine::Adaptive => {
            "Баланс фронта и макро: заводы Т1–Т4, склад «Гребень», оборона и прииск богатых жил."
        }
        AiDoctrine::Blitz => {
            "Два завода Т1 до постройки базы, ранний поток быстрых рейдеров «Меридиан» и прессинг."
        }
        AiDoctrine::Industrial => {
            "Ранний склад «Гребень», рой из 8 дронов «Скоба», 4–5 буровиков и 3–4 параллельных завода."
        }
        AiDoctrine::TechSurge => {
            "Ускоренный выход в Т2–Т4: реакторы, «Страйдеры», «Бегемоты», мобильная «Пряха» и «Нимбус»."
        }
        AiDoctrine::Fortress => {
            "Эшелонированные турели Т1–Т3, тяжёлая артиллерия, тигель «Купель» и утилизация обломков."
        }
    }
}
#[derive(Resource)]
pub struct Menu {
    page: Page,
    has_session: bool,
    paused_before: bool,
    scale_before: f32,
    pending: Option<Destination>,
    launching: Option<(u64, bool)>,
    panel_command: Option<panel::Action>,
    lab_command: Option<laboratory::LabAction>,
    notice: String,
    battle_setup: BattleSetup,
    list: HomeList,
    focus: usize,
}
impl Menu {
    pub fn new(open: bool) -> Self {
        Self {
            page: if open { Page::Home } else { Page::Session },
            has_session: !open,
            paused_before: false,
            scale_before: 1.0,
            pending: None,
            launching: None,
            panel_command: None,
            lab_command: None,
            notice: String::new(),
            battle_setup: BattleSetup::default(),
            list: HomeList::Main,
            focus: if open { 1 } else { 0 },
        }
    }
    fn items(&self) -> &'static [(Action, &'static str, &'static str)] {
        match self.list {
            HomeList::Main => &skin::ITEMS,
            HomeList::Trials => &skin::TRIALS,
            HomeList::Factions => &skin::FACTIONS,
            HomeList::Rivals(player) => skin::rivals(player),
        }
    }
    fn show_list(&mut self, list: HomeList) {
        self.list = list;
        self.focus = 0;
        self.notice.clear();
    }
    pub(super) fn signal_key(&self) -> u8 {
        self.page as u8
    }
    pub fn shown(&self) -> bool {
        self.page != Page::Session
    }
    /// Direct page entry for native captures; controls use the normal menu state.
    pub fn with_capture_page(mut self, page: Option<&str>) -> Self {
        if let Some(page) = page {
            self = Self::new(true);
            self.page = match page {
                "home" => Page::Home,
                "trials" => {
                    self.show_list(HomeList::Trials);
                    Page::Home
                }
                "factions" => {
                    self.show_list(HomeList::Factions);
                    Page::Home
                }
                "rivals" => {
                    self.show_list(HomeList::Rivals(Faction::Mycelium));
                    Page::Home
                }
                "room" => Page::BattleRoom,
                "help" => Page::Help,
                "settings" => Page::Settings,
                _ => panic!("invalid --menu-page"),
            };
        }
        self
    }
    pub fn settings(&self) -> bool {
        self.page == Page::Settings
    }
    pub fn panel_command(&self) -> Option<panel::Action> {
        self.panel_command
    }
    pub fn battle_setup(&self) -> BattleSetup {
        self.battle_setup
    }
    pub fn lab_command(&self) -> Option<laboratory::LabAction> {
        self.lab_command
    }
    fn open(&mut self, scene: &mut Scene, scale: f32) {
        if !self.shown() {
            self.paused_before = scene.paused;
            self.scale_before = scale;
        }
        self.page = Page::Home;
        self.list = HomeList::Main;
        self.focus = usize::from(!self.has_session);
        self.notice.clear();
        scene.paused = true;
        scene.acc = 0.0;
    }
    fn resume(&mut self, scene: &mut Scene, scale: &mut UiScale) {
        if !self.has_session {
            return;
        }
        self.page = Page::Session;
        self.list = HomeList::Main;
        scene.paused = self.paused_before;
        scene.acc = 0.0;
        scene.skip_delta = true;
        scale.0 = self.scale_before;
    }
}

pub fn requested(args: &[String]) -> bool {
    if args.iter().any(|a| a == "--main-menu" || a == "--menu-page") {
        return true;
    }
    !args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--skip-menu"
                | "--studio"
                | "--capture"
                | "--shots"
                | "--profile"
                | "--record"
                | "--load"
                | "--laboratory"
                | "--settings"
                | "--edit"
                | "--battle"
                | "--battle-eight"
                | "--world-battle"
                | "--commander-battle"
                | "--frontier"
                | "--expedition"
                | "--skirmish"
                | "--drive-demo"
                | "--move"
                | "--attack-unit"
        )
    })
}
pub fn in_session(menu: Option<Res<Menu>>) -> bool {
    menu.is_none_or(|m| !m.shown())
}
pub fn can_scroll(menu: Option<Res<Menu>>) -> bool {
    menu.is_none_or(|m| !m.shown() || matches!(m.page, Page::Settings | Page::Help | Page::BattleRoom))
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Factions,
    Rivals(Faction),
    Menu,
    Resume,
    Trials,
    Start(Destination),
    StartPreparedBattle,
    RoomPosition,
    RoomMap,
    RoomBack(u8),
    RoomPlayerStock,
    RoomEnemyStock,
    RoomPlayerDoctrine,
    RoomDoctrine,
    RoomSpectator,
    RoomLook,
    Settings,
    Help,
    Back,
    Exit,
}
impl Action {
    fn is_room_option(self) -> bool {
        matches!(
            self,
            Self::RoomMap
                | Self::RoomBack(_)
                | Self::RoomPosition
                | Self::RoomPlayerStock
                | Self::RoomEnemyStock
                | Self::RoomPlayerDoctrine
                | Self::RoomDoctrine
                | Self::RoomSpectator
                | Self::RoomLook
        )
    }
}
#[derive(Component)]
pub(super) struct Root;
#[derive(Component)]
pub(super) struct Part(Page);
#[derive(Component)]
pub(super) struct Resume;
#[derive(Component)]
pub(super) struct Notice;
#[derive(Component)]
pub(super) struct RoomValue(u8);
#[derive(Component)]
pub(super) enum ResponsivePage { Radar, RadarFace, Spawn(bool), Side, OptionRow, Columns, HelpColumns }
#[derive(Component)]
pub(super) struct RoomSpawnDot(bool);
#[derive(Component)]
pub(super) struct RoomSpawnTag(bool);

/// Runs before any game input. Commands remain readable by all existing mode
/// handlers for this frame, then clear before the next frame's dispatch.
#[allow(clippy::too_many_arguments)]
pub fn input(
    mut menu: ResMut<Menu>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut knobs: ResMut<knobs::Overrides>,
    mut lab: ResMut<laboratory::Laboratory>,
    mut pilot: ResMut<pilot::Pilot>,
    mut scale: ResMut<UiScale>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut motion: ResMut<AccumulatedMouseMotion>,
    buttons: Query<(&Action, &Interaction), Changed<Interaction>>,
    all_buttons: Query<(&Action, &Interaction)>,
    mut cursors: Query<&mut CursorOptions>,
    mut exit: MessageWriter<AppExit>,
    (catalog, mut mood, rail_planner, mut mining, mut geo, mut panel, mut spatial): (
        Option<Res<construction::Catalog>>,
        Option<ResMut<render::world_light::Mood>>,
        Option<Res<rail::RailPlanner>>,
        Option<ResMut<mining_regions::ToolState>>,
        Option<ResMut<geo_scan::GeoScanState>>,
        Option<ResMut<panel::Panel>>,
        Option<ResMut<spatial_ui::State>>,
    ),
) {
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    if ctrl && keys.just_pressed(KeyCode::KeyQ) {
        exit.write(AppExit::Success);
        return;
    }
    menu.panel_command = None;
    menu.lab_command = None;
    if let Some((generation, had_session)) = menu.launching {
        if edit.pending.is_none() && !lab.open_pending {
            menu.launching = None;
            if scene.generation == generation {
                menu.has_session = had_session;
                menu.open(&mut scene, scale.0);
                menu.notice = if scene.notice.is_empty() {
                    "Не удалось открыть режим. Выберите другой режим или повторите запуск.".into()
                } else {
                    scene.notice.clone()
                };
            }
        }
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let mut room_forward = !shift;
    let mut action = buttons
        .iter()
        .find_map(|(a, i)| (*i == Interaction::Pressed).then_some(*a));
    if action.is_none() && menu.page == Page::BattleRoom {
        if mouse.just_pressed(MouseButton::Right) {
            if let Some(a) = all_buttons.iter().find_map(|(a, i)| {
                (a.is_room_option() && matches!(*i, Interaction::Hovered | Interaction::Pressed))
                    .then_some(*a)
            }) {
                action = Some(a);
                room_forward = false;
            }
        } else if keys.just_pressed(KeyCode::ArrowLeft) || keys.just_pressed(KeyCode::ArrowRight) {
            action = Some(Action::RoomMap);
            room_forward = keys.just_pressed(KeyCode::ArrowRight);
        } else if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
            action = Some(Action::StartPreparedBattle);
        }
    }
    if menu.page == Page::Home {
        for (action, interaction) in &buttons {
            if *interaction == Interaction::Hovered {
                if let Some(index) = menu.items().iter().position(|(a, _, _)| a == action) {
                    if index > 0 || menu.list != HomeList::Main || menu.has_session {
                        menu.focus = index;
                    }
                }
            }
        }
        let direction = if keys.just_pressed(KeyCode::ArrowDown) {
            1
        } else if keys.just_pressed(KeyCode::ArrowUp) {
            -1
        } else {
            0
        };
        if direction != 0 {
            menu.focus = if menu.list != HomeList::Main {
                (menu.focus as i32 + direction).rem_euclid(menu.items().len() as i32) as usize
            } else {
                skin::step_focus(menu.focus, direction, menu.has_session)
            };
        }
        if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
            action = Some(menu.items()[menu.focus].0);
        }
    }
    if keys.just_pressed(KeyCode::F10) {
        action = match menu.page {
            Page::Session => Some(Action::Menu),
            Page::Settings | Page::Help | Page::BattleRoom => Some(Action::Back),
            Page::Home => menu.has_session.then_some(Action::Resume),
        };
    }
    if keys.just_pressed(KeyCode::Escape) && action.is_none() {
        action = match menu.page {
            Page::Home if menu.list != HomeList::Main => Some(Action::Back),
            Page::Home => menu.has_session.then_some(Action::Resume),
            Page::Settings if knobs.editing.is_some() => None,
            Page::Settings | Page::Help | Page::BattleRoom => Some(Action::Back),
            Page::Session if knobs.open => {
                knobs.open = false;
                keys.reset(KeyCode::Escape);
                None
            }
            Page::Session if catalog.as_ref().is_some_and(|c| c.placing()) || rail_planner.as_ref().is_some_and(|r| r.active) => None,
            Page::Session if pilot.active() || lab.escape_cancels_edit() => None,
            // The menu sees Escape before scene tools. Consume it here when
            // cancelling a target, including frames where world input skips.
            Page::Session if !lab.active() && !edit.editing && scene.sim.battle_mode() => {
                keys.clear_just_pressed(KeyCode::Escape);
                // Do not turn a cancelled placement into a selection or order.
                mouse.reset(MouseButton::Left);
                mouse.reset(MouseButton::Right);
                if let Some(tool) = mining.as_deref_mut().filter(|t| t.active_tool) {
                    tool.cancel_tool();
                    scene.notice = "Разметка участка отменена".into();
                    None
                } else if let Some(beacon) = geo.as_deref_mut().filter(|g| g.placing_beacon) {
                    beacon.cancel_placing();
                    scene.notice = "Сброс сейсмомаяка отменён".into();
                    None
                } else if let Some(p) = panel.as_deref_mut().filter(|p| {
                    p.ground_move || p.ground_patrol || p.ground_fire || p.electric_support_target
                }) {
                    p.clear_ground_modes();
                    p.electric_support_target = false;
                    scene.notice.clear();
                    None
                } else if let Some(sp) = spatial.as_deref_mut().filter(|s| s.rally_mode) {
                    sp.rally_mode = false;
                    scene.notice = "Выбор точки сбора отменён".into();
                    None
                } else if edit.rmb_drag_start.is_some() {
                    edit.clear_rmb_drag();
                    None
                } else if edit.controlled.is_some() || !edit.selected_units.is_empty() {
                    edit.controlled = None;
                    edit.selected_units.clear();
                    edit.selected = None;
                    None
                } else {
                    Some(Action::Menu)
                }
            }
            Page::Session => {
                keys.clear_just_pressed(KeyCode::Escape);
                Some(Action::Menu)
            }
        };
    }
    if let Some(action) = action {
        match action {
            Action::Menu => {
                if lab.open_pending {
                    lab.open_pending = false;
                    if let Some((_, had_session)) = menu.launching.take() {
                        menu.has_session = had_session;
                    }
                }
                menu.open(&mut scene, scale.0);
                knobs.open = false;
                knobs.editing = None;
            }
            Action::Resume => {
                knobs.open = false;
                knobs.editing = None;
                menu.resume(&mut scene, &mut scale);
            }
            Action::Trials => menu.show_list(HomeList::Trials),
            Action::Factions => menu.show_list(HomeList::Factions),
            Action::Rivals(player) => menu.show_list(HomeList::Rivals(player)),
            Action::Start(destination) => {
                if destination == Destination::Battle {
                    menu.page = Page::BattleRoom;
                } else {
                    menu.pending = Some(destination);
                }
                menu.notice.clear();
            }
            Action::StartPreparedBattle => {
                menu.pending = Some(if menu.battle_setup.sandbox {
                    Destination::SandboxMap
                } else if menu.battle_setup.spectator {
                    Destination::CommanderSpectate
                } else {
                    Destination::CommanderBattle
                });
                menu.notice.clear();
            }
            Action::RoomBack(field) => match field {
                0 => menu.battle_setup.second_start = !menu.battle_setup.second_start,
                1 => menu.battle_setup.player_stock = step_stock(menu.battle_setup.player_stock, false),
                2 => menu.battle_setup.enemy_stock = step_stock(menu.battle_setup.enemy_stock, false),
                4 => menu.battle_setup.step_map(false),
                6 => {
                    if let Some(m) = mood.as_deref_mut() {
                        *m = step_mood(*m, false);
                    }
                }
                8 => menu.battle_setup.doctrine = menu.battle_setup.doctrine.step(false),
                10 => {
                    menu.battle_setup.player_doctrine =
                        menu.battle_setup.player_doctrine.step(false)
                }
                _ => menu.battle_setup.step_mode(false),
            },
            Action::RoomMap => menu.battle_setup.step_map(room_forward),
            Action::RoomPosition => {
                menu.battle_setup.second_start = !menu.battle_setup.second_start;
            }
            Action::RoomPlayerStock => {
                menu.battle_setup.player_stock =
                    step_stock(menu.battle_setup.player_stock, room_forward);
            }
            Action::RoomEnemyStock => {
                menu.battle_setup.enemy_stock =
                    step_stock(menu.battle_setup.enemy_stock, room_forward);
            }
            Action::RoomPlayerDoctrine => {
                menu.battle_setup.player_doctrine =
                    menu.battle_setup.player_doctrine.step(room_forward);
            }
            Action::RoomDoctrine => {
                menu.battle_setup.doctrine = menu.battle_setup.doctrine.step(room_forward);
            }
            Action::RoomSpectator => {
                menu.battle_setup.step_mode(room_forward);
            }
            Action::RoomLook => {
                if let Some(m) = mood.as_deref_mut() {
                    *m = step_mood(*m, room_forward);
                }
            }
            Action::Settings => {
                menu.page = Page::Settings;
                knobs.open = false;
                knobs.group = knobs::Group::ALL
                    .iter()
                    .position(|g| *g == knobs::Group::Interface)
                    .unwrap();
                menu.panel_command = Some(panel::Action::Settings);
            }
            Action::Help => menu.page = Page::Help,
            Action::Back => {
                menu.page = Page::Home;
                let target = match menu.list {
                    HomeList::Main => None,
                    HomeList::Trials => Some((HomeList::Main, Action::Trials)),
                    HomeList::Factions => Some((HomeList::Main, Action::Factions)),
                    HomeList::Rivals(player) => Some((HomeList::Factions, Action::Rivals(player))),
                };
                if let Some((list, focus)) = target {
                    menu.show_list(list);
                    menu.focus = menu.items().iter().position(|item| item.0 == focus).unwrap();
                }
                knobs.open = false;
                knobs.editing = None;
            }
            Action::Exit => {
                exit.write(AppExit::Success);
            }
        }
        keys.reset_all();
        mouse.reset_all();
        motion.delta = Vec2::ZERO;
    }
    if let Some(destination) = menu.pending {
        knobs.open = false;
        if lab.active() && destination != Destination::Laboratory {
            // Restore the suspended range before asking its normal control
            // path to create another mode; never interpret lab geometry as RTS.
            menu.lab_command = Some(laboratory::LabAction::Back);
        } else if lab.active() {
            menu.pending = None;
            menu.resume(&mut scene, &mut scale);
        } else {
            pilot.leave(&mut scene);
            scene.view = 1;
            menu.pending = None;
            lab.open_pending = destination == Destination::Laboratory;
            menu.launching = Some((scene.generation, menu.has_session));
            menu.panel_command = Some(destination.command());
            menu.page = Page::Session;
            menu.list = HomeList::Main;
            menu.has_session = true;
            scene.paused = menu.paused_before;
            scene.acc = 0.0;
            scene.skip_delta = true;
            scale.0 = menu.scale_before;
        }
        keys.reset_all();
        mouse.reset_all();
        motion.delta = Vec2::ZERO;
    }
    if menu.shown() {
        scene.paused = true;
        scene.acc = 0.0;
        for mut cursor in &mut cursors {
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
        }
    }
}

fn text(p: &mut ChildSpawnerCommands, font: &TextFont, value: &str, size: f32, color: Color) {
    p.spawn((
        skin::ReadableInk(size),
        Text::new(value),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(color),
        Pickable::IGNORE,
    ));
}
fn text_normal(p: &mut ChildSpawnerCommands, font: &TextFont, value: &str, size: f32, color: Color) {
    p.spawn((
        skin::ReadableInk(size),
        Text::new(value),
        TextFont {
            font_size: FontSize::Px(size),
            weight: FontWeight::NORMAL,
            ..font.clone()
        },
        TextColor(color),
        Pickable::IGNORE,
    ));
}
fn button_styled(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    label: &str,
    action: Action,
    style: panel::theme::Style,
) -> Entity {
    let palette = style.palette();
    let primary = action == Action::StartPreparedBattle;
    let mut node = p.spawn((
        Button,
        action,
        style,
        ui_motion::Target::panel(ui_motion::Role::Button),
        Node {
            min_height: px(44),
            padding: UiRect::axes(px(18), px(9)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(if primary { palette.active } else { palette.button }),
        BorderColor::all(if primary { panel::theme::CYAN } else { Color::NONE }),
    ));
    node.with_children(|p| {
        if primary {
            panel::theme::corners(p);
        }
        p.spawn((
            skin::ReadableInk(16.),
            Text::new(label),
            TextFont {
                font_size: FontSize::Px(16.0),
                ..font.clone()
            },
            bevy::text::LetterSpacing::Px(if primary { 2.0 } else { 0.8 }),
            TextColor(if primary { Color::WHITE } else { palette.text }),
            Pickable::IGNORE,
        ));
    });
    node.id()
}
pub fn entry(p: &mut ChildSpawnerCommands, font: &TextFont) {
    entry_styled(p, font, panel::theme::Style::Pixel);
}
pub fn entry_styled(p: &mut ChildSpawnerCommands, font: &TextFont, style: panel::theme::Style) {
    let is_service = style == panel::theme::Style::Service;
    let id = button_styled(p, font, "Меню", Action::Menu, style);
    p.commands().entity(id).insert(Node {
        min_height: px(if is_service { 34.0 } else { 30.0 }),
        padding: UiRect::axes(px(if is_service { 10.0 } else { 9.0 }), px(4.0)),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        border: UiRect::bottom(px(2.0)),
        ..default()
    });
}

fn keycap_badge(p: &mut ChildSpawnerCommands, pixel: &TextFont, key: &str, accent: bool) {
    p.spawn((
        Node {
            padding: UiRect::axes(px(7), px(2)),
            min_height: px(22),
            border: UiRect::all(px(1)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(if accent {
            Color::srgba(0.02, 0.11, 0.16, 0.72)
        } else {
            Color::srgba(0.02, 0.06, 0.09, 0.65)
        }),
        BorderColor::all(if accent {
            panel::theme::CYAN.with_alpha(0.62)
        } else {
            panel::theme::FRAME
        }),
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((
            skin::ReadableInk(12.),
            Text::new(key),
            TextFont {
                font_size: FontSize::Px(12.),
                ..pixel.clone()
            },
            bevy::text::LetterSpacing::Px(1.0),
            TextColor(if accent {
                panel::theme::CYAN
            } else {
                panel::theme::MUTED
            }),
            Pickable::IGNORE,
        ));
    });
}

fn back_button(p: &mut ChildSpawnerCommands, font: &TextFont, pixel: &TextFont) {
    let palette = panel::theme::Style::Pixel.palette();
    p.spawn((
        Button,
        Action::Back,
        panel::theme::Style::Pixel,
        ui_motion::Target::panel(ui_motion::Role::Button),
        Node {
            min_height: px(44),
            padding: UiRect::axes(px(16), px(8)),
            column_gap: px(10),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(palette.button),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        keycap_badge(p, pixel, "ESC", false);
        p.spawn((
            skin::ReadableInk(15.),
            Text::new("ГЛАВНОЕ МЕНЮ"),
            TextFont {
                font_size: FontSize::Px(15.0),
                ..font.clone()
            },
            bevy::text::LetterSpacing::Px(1.6),
            TextColor(palette.text),
            Pickable::IGNORE,
        ));
    });
}

fn start_battle_button(p: &mut ChildSpawnerCommands, font: &TextFont, pixel: &TextFont) {
    let palette = panel::theme::Style::Pixel.palette();
    p.spawn((
        Button,
        Action::StartPreparedBattle,
        panel::theme::Style::Pixel,
        ui_motion::Target::panel(ui_motion::Role::Button),
        Node {
            min_width: px(300),
            min_height: px(48),
            padding: UiRect::axes(px(18), px(9)),
            column_gap: px(12),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(palette.active),
        BorderColor::all(panel::theme::CYAN),
    ))
    .with_children(|p| {
        panel::theme::corners(p);
        p.spawn((
            RoomValue(7),
            skin::ReadableInk(16.),
            Text::new("НАЧАТЬ БОЙ"),
            TextLayout::no_wrap(),
            TextFont {
                font_size: FontSize::Px(16.0),
                weight: FontWeight::NORMAL,
                ..font.clone()
            },
            bevy::text::LetterSpacing::Px(2.2),
            TextColor(Color::WHITE),
            Pickable::IGNORE,
        ));
        keycap_badge(p, pixel, "ENTER", true);
    });
}

fn room_arrow(p: &mut ChildSpawnerCommands, pixel: &TextFont, action: Action, previous: bool) {
    p.spawn((
        Button, action, panel::theme::Style::Pixel,
        ui_motion::Target::panel(ui_motion::Role::Button),
        Node {
            width: px(32), height: px(32), flex_shrink: 0.,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)), ..default()
        },
        BackgroundColor(theme::BUTTON), BorderColor::all(Color::NONE),
    )).with_children(|p| text(p, pixel, if previous { "‹" } else { "›" }, 20., theme::TEXT));
}

fn room_option_row(
    p: &mut ChildSpawnerCommands, font: &TextFont, pixel: &TextFont,
    kicker: &str, initial: &str, action: Action, field: u8,
) {
    p.spawn((ResponsivePage::OptionRow,Node { width:percent(100),min_height:px(48),column_gap:px(8),align_items:AlignItems::Center,
        justify_content:JustifyContent::SpaceBetween,padding:UiRect::vertical(px(6)),border:UiRect::bottom(px(1)),..default() },
        BorderColor::all(theme::FRAME),BackgroundColor(Color::NONE)))
    .with_children(|p| {
        text_normal(p,font,kicker,13.,theme::MUTED);
        p.spawn(Node { align_items:AlignItems::Center,column_gap:px(8),..default() }).with_children(|p| {
            for previous in [true,false] {
                if !previous {
                    p.spawn((RoomValue(field),skin::ReadableInk(16.),Text::new(initial),
                        TextFont{font_size:FontSize::Px(16.),..font.clone()},TextColor(theme::TEXT),
                        Node{min_width:px(100),justify_content:JustifyContent::Center,..default()},TextLayout::no_wrap(),Pickable::IGNORE));
                }
                room_arrow(p, pixel, if previous { Action::RoomBack(field) } else { action }, previous);
            }
        });
    });
}

fn content() -> Node {
    Node {
        width: percent(100),
        max_width: px(1240),
        flex_direction: FlexDirection::Column,
        row_gap: px(16),
        padding: UiRect::all(px(28)),
        border: UiRect::all(px(1)),
        ..default()
    }
}

fn page_title(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    index: &str,
    title: &str,
    style: panel::theme::Style,
) {
    let palette = style.palette();
    panel::theme::corners_for(p, style);
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            width: percent(100),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((
            skin::ReadableInk(13.),
            Text::new(index),
            TextFont {
                font_size: FontSize::Px(13.),
                ..font.clone()
            },
            bevy::text::LetterSpacing::Px(2.4),
            TextColor(panel::theme::LAVENDER),
            Pickable::IGNORE,
        ));
        p.spawn((
            skin::ReadableInk(34.),
            Text::new(title),
            TextFont {
                font_size: FontSize::Px(34.),
                ..font.clone()
            },
            bevy::text::LetterSpacing::Px(3.6),
            TextColor(palette.text),
            Pickable::IGNORE,
        ));
        p.spawn((
            Node {
                width: percent(100),
                height: px(1),
                margin: UiRect::top(px(4)),
                ..default()
            },
            BackgroundColor(palette.frame),
            Pickable::IGNORE,
        ));
    });
}

fn side_card(p: &mut ChildSpawnerCommands, font: &TextFont, pixel: &TextFont, enemy: bool) {
    p.spawn((
        ResponsivePage::Side,
        Node {
            flex_grow: 1.,
            flex_basis: px(0),
            padding: UiRect::all(px(20)),
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            border: UiRect::left(px(2)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.020, 0.042, 0.064, 0.46)),
        BorderColor::all(if enemy {
            panel::theme::DANGER.with_alpha(0.78)
        } else {
            panel::theme::CYAN.with_alpha(0.78)
        }),
    ))
    .with_children(|p| {
        panel::theme::corners_card(p);
        p.spawn((
            skin::ReadableInk(13.),
            Text::new(if enemy {
                "02 / КОНТУР УГРОЗЫ"
            } else {
                "01 / ВАША СТОРОНА"
            }),
            TextFont {
                font_size: FontSize::Px(13.),
                ..pixel.clone()
            },
            bevy::text::LetterSpacing::Px(1.8),
            TextColor(if enemy {
                panel::theme::DANGER
            } else {
                panel::theme::CYAN
            }),
            Pickable::IGNORE,
        ));
        text(
            p,
            font,
            if enemy { "АВТОНОМНЫЙ ИИ" } else { "КОМАНДИР" },
            22.,
            panel::theme::TEXT,
        );
        if enemy {
            room_option_row(p, font, pixel, "МАССА", "1 500", Action::RoomEnemyStock, 2);
            room_option_row(p, font, pixel, "ОСВЕЩЕНИЕ", "ДЕНЬ", Action::RoomLook, 6);
            room_option_row(
                p,
                font,
                pixel,
                "ДОКТРИНА",
                doctrine_label(modding::range_economy::AiDoctrine::Adaptive),
                Action::RoomDoctrine,
                8,
            );
            p.spawn((
                Node {
                    width: percent(100),
                    padding: UiRect::axes(px(12), px(6)),
                    border: UiRect::left(px(2)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.16, 0.04, 0.05, 0.36)),
                BorderColor::all(panel::theme::DANGER.with_alpha(0.72)),
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    RoomValue(9),
                    skin::ReadableInk(14.),
                    Text::new(doctrine_summary(modding::range_economy::AiDoctrine::Adaptive)),
                    TextFont {
                        font_size: FontSize::Px(14.),
                        weight: FontWeight::NORMAL,
                        ..font.clone()
                    },
                    TextColor(panel::theme::TEXT.with_alpha(0.86)),
                    Pickable::IGNORE,
                ));
            });
        } else {
            room_option_row(
                p,
                font,
                pixel,
                "ПОЗИЦИЯ",
                "СЕВЕРО-ЗАПАД",
                Action::RoomPosition,
                0,
            );
            room_option_row(p, font, pixel, "МАССА", "1 500", Action::RoomPlayerStock, 1);
            room_option_row(p, font, pixel, "УПРАВЛЕНИЕ", "ИГРОК", Action::RoomSpectator, 3);
            room_option_row(
                p,
                font,
                pixel,
                "ДОКТРИНА ИИ 1",
                doctrine_label(modding::range_economy::AiDoctrine::Adaptive),
                Action::RoomPlayerDoctrine,
                10,
            );
            p.spawn((
                Node {
                    width: percent(100),
                    padding: UiRect::axes(px(12), px(6)),
                    border: UiRect::left(px(2)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.12, 0.16, 0.34)),
                BorderColor::all(panel::theme::CYAN.with_alpha(0.72)),
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    RoomValue(11),
                    skin::ReadableInk(14.),
                    Text::new(doctrine_summary(modding::range_economy::AiDoctrine::Adaptive)),
                    TextFont {
                        font_size: FontSize::Px(14.),
                        weight: FontWeight::NORMAL,
                        ..font.clone()
                    },
                    TextColor(panel::theme::TEXT.with_alpha(0.86)),
                    Pickable::IGNORE,
                ));
            });
        }
    });
}

fn sector_radar_card(p: &mut ChildSpawnerCommands, font: &TextFont, pixel: &TextFont, atlas: Handle<Image>) {
    p.spawn((
        ResponsivePage::Radar,
        Node {
            width: px(268),
            flex_shrink: 0.,
            padding: UiRect::all(px(16)),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            row_gap: px(10),
            border: UiRect::ZERO,
            ..default()
        },
        BackgroundColor(Color::srgba(0.016, 0.036, 0.054, 0.56)),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        panel::theme::corners_card(p);
        p.spawn(Node {
            width: percent(100),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|p| {
            p.spawn((
                skin::ReadableInk(13.),
                RoomValue(5),
                Text::new("КАРТА"),
                TextFont {
                    font_size: FontSize::Px(13.),
                    ..pixel.clone()
                },
                bevy::text::LetterSpacing::Px(1.5),
                TextColor(panel::theme::LAVENDER),
                Pickable::IGNORE,
            ));
            p.spawn((
                skin::ReadableInk(12.),
                Text::new("1×1 КМ"),
                TextFont {
                    font_size: FontSize::Px(12.),
                    ..pixel.clone()
                },
                TextColor(panel::theme::MUTED),
                Pickable::IGNORE,
            ));
        });
        p.spawn((
            ResponsivePage::RadarFace,
            ImageNode { image: atlas, rect: Some(skin::preview_rect(0)), ..default() },
            Node {
                width: px(220),
                height: px(220),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border: UiRect::all(px(1)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.010, 0.028, 0.042, 0.92)),
            BorderColor::all(panel::theme::CYAN.with_alpha(0.34)),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            for size in [184., 126., 62.] {
                p.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: percent(size / 220. * 100.),
                        height: percent(size / 220. * 100.),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    BorderColor::all(panel::theme::CYAN.with_alpha(if size > 140. {
                        0.24
                    } else {
                        0.14
                    })),
                    Pickable::IGNORE,
                ));
            }
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: px(1),
                    ..default()
                },
                BackgroundColor(panel::theme::CYAN.with_alpha(0.18)),
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: px(1),
                    height: percent(100),
                    ..default()
                },
                BackgroundColor(panel::theme::CYAN.with_alpha(0.18)),
                Pickable::IGNORE,
            ));
            // Static compass sector markers at opposite corners for immediate orientation.
            for (label_str, right, bottom) in [
                ("СЗ", false, false),
                ("СВ", true, false),
                ("ЮЗ", false, true),
                ("ЮВ", true, true),
            ] {
                p.spawn((
                    skin::ReadableInk(12.),
                    Text::new(label_str),
                    TextFont {
                        font_size: FontSize::Px(12.),
                        ..pixel.clone()
                    },
                    TextColor(panel::theme::MUTED.with_alpha(0.65)),
                    Node {
                        position_type: PositionType::Absolute,
                        left: if right { Val::Auto } else { px(6) },
                        right: if right { px(6) } else { Val::Auto },
                        top: if bottom { Val::Auto } else { px(4) },
                        bottom: if bottom { px(4) } else { Val::Auto },
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
            }
            for second in [false, true] {
                p.spawn((
                    ResponsivePage::Spawn(second),
                    Node {
                        position_type: PositionType::Absolute,
                        flex_direction: if second { FlexDirection::RowReverse } else { FlexDirection::Row },
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        padding: UiRect::axes(px(7), px(3)),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.05, 0.08, 0.90)),
                    BorderColor::all(panel::theme::FRAME),
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        RoomSpawnDot(second),
                        Node {
                            width: px(7),
                            height: px(7),
                            ..default()
                        },
                        BackgroundColor(if second {
                            panel::theme::DANGER
                        } else {
                            panel::theme::CYAN
                        }),
                        Pickable::IGNORE,
                    ));
                    p.spawn((
                        RoomSpawnTag(second),
                        skin::ReadableInk(12.),
                        Text::new(if second { "ИИ" } else { "ВЫ" }),
                        TextFont {
                            font_size: FontSize::Px(12.),
                            ..pixel.clone()
                        },
                        TextColor(panel::theme::TEXT),
                        Pickable::IGNORE,
                    ));
                });
            }
        });
        p.spawn(Node {
            width: percent(100), align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween, ..default()
        }).with_children(|p| {
            room_arrow(p, pixel, Action::RoomBack(4), true);
            p.spawn((
                RoomValue(4), skin::ReadableInk(17.), Text::new(battle_maps::FIELDS[0].name),
                TextFont { font_size: FontSize::Px(17.), ..font.clone() },
                TextLayout::no_wrap(), TextColor(theme::TEXT), Pickable::IGNORE,
            ));
            room_arrow(p, pixel, Action::RoomMap, false);
        });
        p.spawn((
            RoomValue(12),
            skin::ReadableInk(11.),
            Text::new(battle_maps::field_strata_summary(battle_maps::FIELDS[0].name)),
            TextFont {
                font_size: FontSize::Px(11.),
                ..pixel.clone()
            },
            bevy::text::LetterSpacing::Px(0.8),
            TextLayout::no_wrap(),
            TextColor(panel::theme::CYAN.with_alpha(0.80)),
            Pickable::IGNORE,
        ));
    });
}

fn help_section_card(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    pixel: &TextFont,
    accent: Color,
    kicker: &str,
    title: &str,
    rows: &[(&str, &str)],
) {
    p.spawn((
        Node {
            width: percent(100),
            padding: UiRect::all(px(16)),
            row_gap: px(12),
            flex_direction: FlexDirection::Column,
            border: UiRect::top(px(1)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(accent.with_alpha(0.30)),
    ))
    .with_children(|p| {
        p.spawn((
            Node {
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                margin: UiRect::bottom(px(4)),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            text_normal(p, font, title, 18., theme::TEXT);
            p.spawn((
                skin::ReadableInk(12.),
                Text::new(kicker),
                TextFont {
                    font_size: FontSize::Px(12.),
                    ..pixel.clone()
                },
                bevy::text::LetterSpacing::Px(1.6),
                TextColor(accent),
                Pickable::IGNORE,
            ));
        });
        for &(keys, desc) in rows {
            p.spawn((
                Node {
                    width: percent(100),
                    column_gap: px(14),
                    align_items: AlignItems::Center,
                    min_height: px(32),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Node {
                        width: px(148),
                        flex_shrink: 0.,
                        padding: UiRect::axes(px(8), px(2)),
                        min_height: px(24),
                        border: UiRect::all(px(1)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.07, 0.11, 0.68)),
                    BorderColor::all(theme::FRAME),
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        skin::ReadableInk(13.),
                        Text::new(keys),
                        TextFont {
                            font_size: FontSize::Px(13.),
                            ..pixel.clone()
                        },
                        bevy::text::LetterSpacing::Px(0.8),
                        TextColor(theme::INSTRUMENT),
                        Pickable::IGNORE,
                    ));
                });
                text_normal(p, font, desc, 15., theme::TEXT);
            });
        }
    });
}

pub fn build(
    commands: &mut Commands,
    camera: Entity,
    font: &TextFont,
    fonts: &mut Assets<Font>,
    images: &mut Assets<Image>,
) {
    let assets = skin::DeckAssets::new(fonts, images);
    commands
        .spawn((
            Root,
            GlobalZIndex(100),
            FocusPolicy::Block,
            UiTargetCamera(camera),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                bottom: px(0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexStart,
                padding: UiRect {
                    top: px(206),
                    bottom: px(96),
                    left: px(84),
                    right: px(84),
                },
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgb(0.014, 0.026, 0.042)),
        ))
        .with_children(|root| {
            skin::backdrop(root, &assets);
            skin::shell(root, &assets);
            skin::home(root, &assets, font);

            // Page 02: Battle Room
            root.spawn((
                Part(Page::BattleRoom),
                panel::ScrollPanel,ScrollPosition::default(),bevy::ui::RelativeCursorPosition::default(),
                ui_motion::Target::panel(ui_motion::Role::Panel),
                panel::theme::Style::Pixel,
                content(),
                BackgroundColor(panel::theme::PANEL_MODAL),
                BorderColor::all(panel::theme::FRAME),
            ))
            .with_children(|p| {
                page_title(
                    p,
                    font,
                    "02 / ПОДГОТОВКА ОПЕРАЦИИ",
                    "НАСТРОЙКА СРАЖЕНИЯ",
                    panel::theme::Style::Pixel,
                );
                p.spawn((ResponsivePage::Columns,Node {
                    width: percent(100),
                    column_gap: px(18),
                    align_items: AlignItems::Stretch,
                    ..default()
                }))
                .with_children(|p| {
                    side_card(p, font, &assets.pixel, false);
                    sector_radar_card(p, font, &assets.pixel, assets.maps.clone());
                    side_card(p, font, &assets.pixel, true);
                });
                text(
                    p,
                    font,
                    "Меняйте карту стрелками влево и вправо. Каждая сторона начинает с одним командиром.",
                    14.0,
                    panel::theme::MUTED,
                );
                p.spawn(Node {
                    width: percent(100),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(px(10)),
                    border: UiRect::top(px(1)),
                    ..default()
                })
                .insert(BorderColor::all(panel::theme::FRAME))
                .with_children(|p| {
                    back_button(p, font, &assets.badge);
                    start_battle_button(p, font, &assets.badge);
                });
            });

            // Page 03: Help (Structured two-column keycap reference)
            root.spawn((
                Part(Page::Help),
                panel::ScrollPanel,ScrollPosition::default(),bevy::ui::RelativeCursorPosition::default(),
                ui_motion::Target::panel(ui_motion::Role::Panel),
                panel::theme::Style::Pixel,
                Node { max_width: px(1640), row_gap: px(12), ..content() },
                BackgroundColor(theme::PANEL_MODAL),
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|p| {
                page_title(
                    p,
                    font,
                    "03 / СПРАВОЧНИК ОПЕРАТОРА",
                    "КАК ИГРАТЬ",
                    panel::theme::Style::Pixel,
                );
                p.spawn(Node{width:percent(100),column_gap:px(12),flex_wrap:FlexWrap::Wrap,row_gap:px(8),..default()}).with_children(|p| {
                    for (number,title,description) in [("01","ВЫБРАТЬ","ЛКМ по машине · рамка для отряда"),("02","ПРИКАЗАТЬ","ПКМ по земле · Shift для очереди"),("03","ПОСТРОИТЬ","Выберите завод и нажмите карточку")] {
                        p.spawn((Node{flex_grow:1.,flex_basis:px(220),padding:UiRect::all(px(12)),row_gap:px(4),flex_direction:FlexDirection::Column,border:UiRect::left(px(2)),..default()},BackgroundColor(theme::BUTTON),BorderColor::all(theme::CYAN.with_alpha(0.5))))
                            .with_children(|p|{text_normal(p,font,&format!("{number} / {title}"),18.,theme::TEXT);text_normal(p,font,description,14.,theme::MUTED);});
                    }
                });
                p.spawn((ResponsivePage::HelpColumns,Node {
                    width: percent(100),
                    column_gap: px(20),
                    align_items: AlignItems::Stretch,
                    ..default()
                }))
                .with_children(|p| {
                    p.spawn(Node {
                        flex_grow: 1.,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(14),
                        ..default()
                    })
                    .with_children(|p| {
                        help_section_card(
                            p,
                            font,
                            &assets.pixel,
                            theme::CYAN,
                            "01 / ТАКТИКА",
                            "КОМАНДОВАНИЕ",
                            &[
                                ("ЛКМ / РАМКА", "Выберите машину кликом или обведите отряд"),
                                ("ПКМ / SHIFT+ПКМ", "Земля — ход · враг — атака · Shift — очередь"),
                                ("ГРИБНИЦА", "База · M и ЛКМ по радару · S снимает метку"),
                                ("CTRL+1..9 / 1..9", "Сохранить выделение в группу и вызвать отряд"),
                                ("M / F / S / P", "Техника · M ход · F атака · S стоп · P патруль"),
                                ("D / I", "D — автоогонь · I — сводка при закрытом каталоге"),
                            ],
                        );
                        help_section_card(
                            p,
                            font,
                            &assets.pixel,
                            theme::CYAN,
                            "04 / ЖЕЛЕЗНЫЕ ДОРОГИ",
                            "ПОЕЗДА И МАГИСТРАЛИ",
                            &[
                                ("J · 2 ЛКМ · ENTER", "В плане пути [ ] ширина · C тоннель · R ремонт · Del снос · X переезд"),
                                ("ПКМ / SHIFT+ПКМ", "Рейс / остановка · T — стрелка в плане J или без каталога"),
                                ("M · U · L · B", "Монтаж / снятие с платформы · режим ж/д погрузчика · бур «Крот»"),
                                ("K / SHIFT+K · SHIFT+[/]", "Сцепить с вагоном сзади / отцепить · длина платформы в депо"),
                            ],
                        );
                    });
                    p.spawn(Node {
                        flex_grow: 1.,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(14),
                        ..default()
                    })
                    .with_children(|p| {
                        help_section_card(
                            p,
                            font,
                            &assets.pixel,
                            theme::LAVENDER,
                            "02 / ЭКОНОМИКА",
                            "ПРОИЗВОДСТВО И БАЗА",
                            &[
                                ("КАРТОЧКА", "Выберите завод и нажмите клавишу на карточке"),
                                ("SHIFT + КЛИК", "Пакетное добавление ×5 единиц в очередь сборки"),
                                ("T1 – T4", "Фильтр технологических уровней и апгрейд завода"),
                            ],
                        );
                        help_section_card(
                            p,
                            font,
                            &assets.pixel,
                            theme::LAVENDER,
                            "03 / ОБЗОР",
                            "КАМЕРА И РЕЖИМЫ",
                            &[
                                ("КОЛЕСО / СКМ", "Масштаб до стратегической карты и поворот камеры"),
                                ("V", "Прямое управление выбранной машиной от 1-го лица"),
                                ("F10 / ESC", "Главное меню на паузе; отмена или возврат назад"),
                            ],
                        );
                    });
                });
                p.spawn(Node {
                    width: percent(100),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(px(10)),
                    border: UiRect::top(px(1)),
                    ..default()
                })
                .insert(BorderColor::all(theme::FRAME))
                .with_children(|p| {
                    back_button(p, font, &assets.badge);
                });
            });

            // Page 04: Settings (Unified shell card hosting SettingsRoot + standard card footer)
            root.spawn((
                Part(Page::Settings),
                ui_motion::Target::panel(ui_motion::Role::Panel),
                panel::theme::Style::Pixel,
                Node {
                    width: percent(100),
                    max_width: px(1120),
                    flex_grow: 1.0,
                    max_height: px(768),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::all(px(28)),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BackgroundColor(panel::theme::PANEL_MODAL),
                BorderColor::all(panel::theme::FRAME),
            ))
            .with_children(|p| {
                page_title(
                    p,
                    font,
                    "04 / КОНФИГУРАЦИЯ СИСТЕМ",
                    "НАСТРОЙКИ",
                    panel::theme::Style::Pixel,
                );
                p.spawn((Node { flex_grow: 1.0, ..default() }, Pickable::IGNORE));
                p.spawn(Node {
                    width: percent(100),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(px(10)),
                    border: UiRect::top(px(1)),
                    ..default()
                })
                .insert(BorderColor::all(panel::theme::FRAME))
                .with_children(|p| {
                    back_button(p, font, &assets.badge);
                    text(
                        p,
                        font,
                        "Настройки игры",
                        13.0,
                        panel::theme::MUTED,
                    );
                });
            });
        });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync(
    menu: Res<Menu>,
    scene: Res<Scene>,
    mut scale: ResMut<UiScale>,
    mut windows: Query<&mut Window>,
    mut root: Query<
        &mut Node,
        (
            With<Root>,
            Without<Part>,
            Without<skin::ShellPart>,
            Without<Resume>,
            Without<knobs::SettingsRoot>,
        ),
    >,
    mut parts: Query<
        (&Part, &mut Node),
        (
            Without<Root>,
            Without<skin::ShellPart>,
            Without<Resume>,
            Without<knobs::SettingsRoot>,
        ),
    >,
    mut shell: Query<
        &mut Node,
        (
            With<skin::ShellPart>,
            Without<Root>,
            Without<Part>,
            Without<Resume>,
            Without<knobs::SettingsRoot>,
        ),
    >,
    mut resume: Query<
        &mut Node,
        (
            With<Resume>,
            Without<Root>,
            Without<Part>,
            Without<skin::ShellPart>,
            Without<knobs::SettingsRoot>,
        ),
    >,
    mut settings: Query<
        (
            &mut Node,
            &mut GlobalZIndex,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<knobs::SettingsRoot>,
            Without<Root>,
            Without<Part>,
            Without<skin::ShellPart>,
            Without<Resume>,
            Without<Button>,
            Without<RoomSpawnDot>,
        ),
    >,
    mut buttons: Query<
        (
            &Action,
            &Interaction,
            &mut BackgroundColor,
            Option<&panel::theme::Style>,
            Option<&mut BorderColor>,
        ),
        (
            With<Button>,
            Without<skin::HomeRow>,
            Without<RoomSpawnDot>,
            Without<knobs::SettingsRoot>,
        ),
    >,
    mut notice: Query<&mut Text, (With<Notice>, Without<RoomValue>, Without<RoomSpawnTag>)>,
    mut room_values: Query<(&RoomValue, &mut Text), (Without<Notice>, Without<RoomSpawnTag>)>,
    mut spawn_dots: Query<
        (&RoomSpawnDot, &mut BackgroundColor),
        (Without<Button>, Without<knobs::SettingsRoot>),
    >,
    mut spawn_tags: Query<
        (&RoomSpawnTag, &mut Text, &mut TextColor),
        (Without<Notice>, Without<RoomValue>),
    >,
    (mut cameras, mut cursors, mut menu_target, mood): (
        Query<(&mut Camera, Option<&GasCamera>, &mut RenderTarget), With<Camera3d>>,
        Query<&mut CursorOptions>,
        ResMut<MenuTarget>,
        Option<Res<render::world_light::Mood>>,
    ),
) {
    let size = windows
        .single()
        .map_or(Vec2::new(1920.0, 1080.0), |w| Vec2::new(w.width(), w.height()));
    if menu.shown() {
        let mut next = (size.x / 1920.0).min(size.y / 1080.0).clamp(0.45, 2.0);
        // Dense editable rows keep their native text and input sizes. The
        // settings panel scrolls inside the viewport instead of halving labels.
        if matches!(menu.page, Page::Settings | Page::Help | Page::BattleRoom) {
            next = next.max(1.0);
        }
        if scale.0 != next {
            scale.0 = next;
        }
        for mut cursor in &mut cursors {
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
        }
        if let Ok(mut window) = windows.single_mut() {
            if window.title != "RTS VOX / Главное меню" {
                window.title = "RTS VOX / Главное меню".into();
            }
        }
    }
    let viewport = size / scale.0.max(0.1);
    let compact = menu.shown() && viewport.y < 760.0;

    for mut n in &mut root {
        let display = if menu.shown() {
            Display::Flex
        } else {
            Display::None
        };
        let padding = if compact {
            UiRect {
                top: px(72),
                bottom: px(42),
                left: px(32),
                right: px(32),
            }
        } else {
            UiRect {
                top: px(206),
                bottom: px(96),
                left: px(84),
                right: px(84),
            }
        };
        if n.display != display || n.padding != padding {
            n.display = display;
            n.padding = padding;
        }
    }
    for mut n in &mut shell {
        let display = if menu.shown() {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != display {
            n.display = display;
        }
    }
    for (part, mut n) in &mut parts {
        let mut next = n.clone();
        next.display = if part.0 == menu.page {
            Display::Flex
        } else {
            Display::None
        };
        if matches!(part.0, Page::Settings | Page::Help | Page::BattleRoom) {
            next.padding = UiRect::all(px(if compact { 16.0 } else { 28.0 }));
            next.max_height = px(if compact { (viewport.y - 114.).max(280.) } else { 768.0 });
            next.overflow = Overflow::scroll_y();
            next.row_gap = px(if compact { 8. } else { 16. });
        }
        n.set_if_neq(next);
    }
    for mut n in &mut resume {
        let display = if menu.has_session {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != display {
            n.display = display;
        }
    }
    for (mut camera, gas, mut target) in &mut cameras {
        if gas.is_some() {
            if !camera.is_active {
                camera.is_active = true;
            }
            if menu.shown() && scene.out.is_none() {
                if menu_target.original.is_none() {
                    menu_target.original = Some(target.clone());
                    *target = RenderTarget::Image(menu_target.image.clone().into());
                }
            } else if let Some(original) = menu_target.original.take() {
                *target = original;
            }
        } else if menu.shown() && camera.is_active {
            camera.is_active = false;
        }
    }
    for (mut n, mut z, mut bg, mut border) in &mut settings {
        let mut next = n.clone();
        if menu.settings() {
            let card_w = (viewport.x - if compact { 64.0 } else { 168.0 }).clamp(300.0, 1120.0);
            let inner_w = (card_w - if compact { 32.0 } else { 56.0 }).max(268.0);
            next.left = px((viewport.x - inner_w) * 0.5);
            next.width = px(inner_w);
            next.top = px(if compact { 148.0 } else { 314.0 });
            next.bottom = px(if compact { 116.0 } else { 204.0 });
            next.max_height = Val::Auto;
            next.padding = UiRect::axes(px(4.0), px(2.0));
            next.border = UiRect::ZERO;
            bg.set_if_neq(BackgroundColor(Color::NONE));
            border.set_if_neq(BorderColor::all(Color::NONE));
            z.set_if_neq(GlobalZIndex(200));
        } else {
            next.left = px(16);
            next.width = px(468);
            next.top = px(74);
            next.bottom = px(196);
            next.max_height = Val::Auto;
            next.padding = UiRect::all(px(14));
            next.border = UiRect::all(px(1));
            bg.set_if_neq(BackgroundColor(panel::theme::PANEL_MODAL));
            border.set_if_neq(BorderColor::all(panel::theme::FRAME));
            z.set_if_neq(GlobalZIndex(50));
        }
        n.set_if_neq(next);
    }
    for (action, interaction, mut background, style, border) in &mut buttons {
        let style = style.copied().unwrap_or(panel::theme::Style::Pixel);
        let active = matches!(*action, Action::Resume | Action::StartPreparedBattle);
        background.0 = if matches!(*action, Action::Menu)
            && style != panel::theme::Style::Service
            && !active
            && *interaction == Interaction::None
        {
            Color::NONE
        } else {
            style.button(*interaction, active)
        };
        if let Some(mut border) = border {
            *border = BorderColor::all(if action.is_room_option() {
                if *interaction != Interaction::None {
                    panel::theme::CYAN.with_alpha(0.90)
                } else {
                    panel::theme::CYAN.with_alpha(0.34)
                }
            } else {
                style.interactive_border(*interaction, active)
            });
        }
    }
    for mut t in &mut notice {
        if t.0 != menu.notice {
            t.0.clone_from(&menu.notice);
        }
    }
    for (field, mut text) in &mut room_values {
        let value = match field.0 {
            0 => menu.battle_setup.field().direction(menu.battle_setup.second_start).into(),
            4 => menu.battle_setup.field().name.into(),
            5 => format!("КАРТА  {:02} / {:02}", menu.battle_setup.map + 1, battle_maps::FIELDS.len()),
            1 => economy_display::mass(menu.battle_setup.player_stock),
            2 => economy_display::mass(menu.battle_setup.enemy_stock),
            6 => mood_label(mood.as_deref().copied().unwrap_or_default()).into(),
            7 => if menu.battle_setup.sandbox {
                "ОТКРЫТЬ ПЕСОЧНИЦУ"
            } else {
                "НАЧАТЬ БОЙ"
            }
            .into(),
            8 => doctrine_label(menu.battle_setup.doctrine).into(),
            9 => doctrine_summary(menu.battle_setup.doctrine).into(),
            10 => if menu.battle_setup.spectator {
                doctrine_label(menu.battle_setup.player_doctrine).into()
            } else {
                format!("{} · В ИИ×ИИ", doctrine_label(menu.battle_setup.player_doctrine))
            },
            11 => if menu.battle_setup.spectator {
                doctrine_summary(menu.battle_setup.player_doctrine).into()
            } else if menu.battle_setup.sandbox {
                "Свободное размещение всех 35 корпусов и зданий без лимита ресурсов.".into()
            } else {
                "Прямое командование базой и участками добычи [G]. Переключите в «ИИ × ИИ» для дуэли доктрин.".into()
            },
            12 => battle_maps::field_strata_summary(menu.battle_setup.field().name).into(),
            _ => if menu.battle_setup.sandbox {
                "ПЕСОЧНИЦА"
            } else if menu.battle_setup.spectator {
                "ИИ × ИИ"
            } else {
                "ИГРОК"
            }
            .into(),
        };
        text.set_if_neq(Text::new(value));
    }
    for (dot, mut color) in &mut spawn_dots {
        let player_here = dot.0 == menu.battle_setup.second_start;
        color.0 = if player_here {
            panel::theme::CYAN
        } else {
            panel::theme::DANGER
        };
    }
    for (tag, mut text, mut color) in &mut spawn_tags {
        let player_here = tag.0 == menu.battle_setup.second_start;
        let role = if menu.battle_setup.sandbox {
            if player_here { "БАЗА" } else { "БАЗА 2" }
        } else if player_here {
            if menu.battle_setup.spectator {
                "ИИ 1"
            } else {
                "ВЫ"
            }
        } else {
            "ИИ"
        };
        text.set_if_neq(Text::new(role));
        color.0 = if player_here {
            panel::theme::CYAN
        } else {
            panel::theme::DANGER
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(open: bool) -> App {
        let mut layout = modding::laboratory::Definition::stock().layout;
        layout.size = [128, 128, 128];
        layout.ground_level = 16;
        layout.clear_min = [1, 1];
        layout.clear_max = [127, 127];
        layout.gun = [32, 24, 64];
        layout.gun_point = true;
        layout.target = [84, 16, 64];
        layout.blocks.clear();
        layout.units.clear();
        layout.unit_yaws.clear();
        layout.zones.clear();
        layout.course = None;
        let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        let mut app = panel::hud::tests::app_with_scene(sim, Workshop::new(Some(layout), false));
        app.insert_resource(Menu::new(open))
            .init_resource::<MenuTarget>()
            .insert_resource(laboratory::Laboratory::new(false))
            .insert_resource(knobs::Overrides::new(false, true))
            .init_resource::<pilot::Pilot>()
            .insert_resource(profile::Profile::new(None, 1.0))
            .init_resource::<streaming::Streaming>()
            .init_resource::<moving::Visual>()
            .init_resource::<fire::Effects>()
            .init_resource::<UiScale>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<GlobalAmbientLight>()
            .add_message::<AppExit>()
            .add_systems(Update, input.before(panel::actions))
            .add_systems(Update, laboratory::actions.after(panel::actions))
            .add_systems(Update, knobs::actions.after(laboratory::actions));
        app
    }
    fn click(app: &mut App, action: Action) {
        let e = app.world_mut().spawn((action, Interaction::Pressed)).id();
        app.update();
        app.world_mut().despawn(e);
    }
    fn rebuild(app: &mut App) {
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .unwrap();
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim = BlastRange::with_layout(config, layout).unwrap();
        scene.generation += 1;
        drop(scene);
        app.update();
    }
    #[test]
    fn normal_launcher_opens_menu_and_automation_keeps_direct_entry() {
        let args = |v: &[&str]| v.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert!(requested(&args(&[
            "blast.exe",
            "--drive",
            "--range",
            "data/range-km.ron"
        ])));
        for flag in [
            "--laboratory",
            "--settings",
            "--shots",
            "--profile",
            "--skip-menu",
            "--studio",
            "--skirmish",
            "--expedition",
            "--load",
        ] {
            assert!(!requested(&args(&["blast.exe", flag])), "{flag}");
            assert!(requested(&args(&["blast.exe", flag, "--main-menu"])));
        }
    }
    #[test]
    fn escape_cancels_one_session_tool_without_click_through_and_f10_still_pauses() {
        use bevy::ecs::system::RunSystemOnce;
        use KeyCode::{Escape, F10};
        use MouseButton::{Left, Middle, Right};
        let mut app = app(false);
        let w = app.world_mut();
        w.init_resource::<mining_regions::ToolState>();
        w.init_resource::<geo_scan::GeoScanState>();
        w.init_resource::<rail::RailPlanner>();
        w.resource_mut::<Scene>().sim.layout.as_mut().unwrap().battle = true;
        w.resource_mut::<Scene>().paused = false;
        let press = |world: &mut World, keys: &[KeyCode]| {
            let mut input_keys = world.resource_mut::<ButtonInput<KeyCode>>();
            input_keys.reset_all();
            for &key in keys {
                input_keys.press(key);
            }
            world.run_system_once(input).unwrap();
        };

        // Settings consume Escape. Rail owns the next press until disarmed.
        w.resource_mut::<mining_regions::ToolState>().active_tool = true;
        w.resource_mut::<mining_regions::ToolState>().drag_anchor = Some([4, 8]);
        w.resource_mut::<rail::RailPlanner>().active = true;
        w.resource_mut::<knobs::Overrides>().open = true;
        press(w, &[Escape]);
        assert!(!w.resource::<knobs::Overrides>().open);
        assert!(!w.resource::<ButtonInput<KeyCode>>().just_pressed(Escape));
        press(w, &[Escape]);
        assert!(w.resource::<ButtonInput<KeyCode>>().just_pressed(Escape));
        assert!(w.resource::<mining_regions::ToolState>().active_tool);
        w.resource_mut::<rail::RailPlanner>().active = false;

        for button in [Left, Middle, Right] {
            w.resource_mut::<ButtonInput<MouseButton>>().press(button);
        }
        w.resource_mut::<ButtonInput<MouseButton>>().release(Right);
        press(w, &[Escape]);
        let tool = w.resource::<mining_regions::ToolState>();
        assert!(!tool.active_tool && tool.drag_anchor.is_none());
        assert!(!w.resource::<Menu>().shown());
        assert!(!w.resource::<ButtonInput<KeyCode>>().just_pressed(Escape));
        let mouse = w.resource::<ButtonInput<MouseButton>>();
        for button in [Left, Right] {
            assert!(!mouse.pressed(button) && !mouse.just_pressed(button) && !mouse.just_released(button));
        }
        assert!(mouse.pressed(Middle));
        w.resource_mut::<ButtonInput<MouseButton>>().press(Left);
        press(w, &[]);
        assert!(w.resource::<ButtonInput<MouseButton>>().just_pressed(Left));

        w.resource_mut::<geo_scan::GeoScanState>().placing_beacon = true;
        w.resource_mut::<geo_scan::GeoScanState>().hover_xz = Some([6, 7]);
        press(w, &[Escape, F10]);
        assert!(w.resource::<Menu>().shown() && w.resource::<Scene>().paused);
        press(w, &[F10]);
        assert!(!w.resource::<Menu>().shown() && !w.resource::<Scene>().paused);
        assert!(w.resource::<geo_scan::GeoScanState>().placing_beacon);
        press(w, &[Escape]);
        let geo = w.resource::<geo_scan::GeoScanState>();
        assert!(!geo.placing_beacon && geo.hover_xz.is_none());

        for patrol in [false, true] {
            w.resource_mut::<panel::Panel>().ground_move = !patrol;
            w.resource_mut::<panel::Panel>().ground_patrol = patrol;
            press(w, &[Escape]);
            let panel = w.resource::<panel::Panel>();
            assert!(!panel.ground_move && !panel.ground_patrol);
        }
        w.resource_mut::<panel::Panel>().ground_fire = true;
        press(w, &[Escape]);
        assert!(!w.resource::<panel::Panel>().ground_fire && !w.resource::<Menu>().shown());
        w.resource_mut::<panel::Panel>().electric_support_target = true;
        press(w, &[Escape]);
        assert!(
            !w.resource::<panel::Panel>().electric_support_target
                && !w.resource::<Menu>().shown()
        );
        {
            let mut edit = w.resource_mut::<Workshop>();
            edit.controlled = Some(0);
            edit.selected_units = vec![0];
            edit.selected = Some(workbench::Selection::Unit(0));
        }
        press(w, &[Escape]);
        {
            let edit = w.resource::<Workshop>();
            assert!(
                edit.controlled.is_none()
                    && edit.selected_units.is_empty()
                    && edit.selected.is_none()
            );
        }
        assert!(!w.resource::<Menu>().shown());
        w.resource_mut::<Workshop>().rmb_drag_start = Some((Vec2::ZERO, [6, 7, 8]));
        w.resource_mut::<ButtonInput<MouseButton>>().press(Right);
        press(w, &[Escape]);
        assert!(w.resource::<Workshop>().rmb_drag_start.is_none());
        assert!(!w.resource::<ButtonInput<MouseButton>>().pressed(Right));
        assert!(!w.resource::<Menu>().shown());
        press(w, &[Escape]);
        assert!(w.resource::<Menu>().shown() && w.resource::<Scene>().paused);
        press(w, &[Escape]);
        assert!(!w.resource::<Menu>().shown() && !w.resource::<Scene>().paused);
    }
    #[test]
    fn menu_preserves_pause_scale_and_clears_held_game_input() {
        let mut app = app(false);
        app.world_mut().resource_mut::<Scene>().paused = false;
        app.world_mut().resource_mut::<UiScale>().0 = 1.4;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        click(&mut app, Action::Menu);
        assert!(app.world().resource::<Menu>().shown());
        assert_eq!(app.world().resource::<Menu>().scale_before, 1.4);
        assert!(app.world().resource::<Scene>().paused);
        assert!(!app
            .world()
            .resource::<ButtonInput<MouseButton>>()
            .pressed(MouseButton::Left));
        assert!(!app
            .world()
            .resource::<ButtonInput<KeyCode>>()
            .pressed(KeyCode::KeyW));
        app.world_mut().resource_mut::<UiScale>().0 = 0.7;
        click(&mut app, Action::Resume);
        assert!(!app.world().resource::<Menu>().shown());
        assert!(!app.world().resource::<Scene>().paused);
        assert_eq!(app.world().resource::<UiScale>().0, 1.0); // The RTS HUD owns its regular scale.
        app.world_mut().resource_mut::<Scene>().paused = true;
        click(&mut app, Action::Menu);
        click(&mut app, Action::Resume);
        assert!(app.world().resource::<Scene>().paused);
    }
    #[test]
    fn menu_text_floor_restores_shared_buttons_when_returning_to_session() {
        let mut app = App::new();
        app.insert_resource(Menu::new(true))
            .insert_resource(UiScale(0.5))
            .add_systems(Update, skin::readability);
        let button = app
            .world_mut()
            .spawn((
                skin::ReadableInk(16.),
                TextFont {
                    font_size: FontSize::Px(16.),
                    ..default()
                },
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<TextFont>(button).unwrap().font_size,
            FontSize::Px(24.)
        );
        app.world_mut().resource_mut::<Menu>().page = Page::Session;
        app.world_mut().resource_mut::<UiScale>().0 = 1.;
        app.update();
        assert_eq!(
            app.world().get::<TextFont>(button).unwrap().font_size,
            FontSize::Px(16.)
        );
        app.update();
        assert_eq!(
            app.world().get::<TextFont>(button).unwrap().font_size,
            FontSize::Px(16.)
        );
        app.world_mut().resource_mut::<Menu>().page = Page::Home;
        app.world_mut().resource_mut::<UiScale>().0 = 2.;
        app.update();
        assert_eq!(
            app.world().get::<TextFont>(button).unwrap().font_size,
            FontSize::Px(16.)
        );
    }
    #[test]
    fn menu_blocks_game_actions_and_f10_returns_from_secondary_pages() {
        let mut app = app(true);
        let e = app
            .world_mut()
            .spawn((panel::Action::BattleWorld, Interaction::Pressed))
            .id();
        app.update();
        assert!(app.world().resource::<Workshop>().pending.is_none());
        app.world_mut().despawn(e);
        click(&mut app, Action::Settings);
        assert!(app.world().resource::<Menu>().settings());
        assert!(app.world().resource::<knobs::Overrides>().open);
        assert_eq!(
            knobs::Group::ALL[app.world().resource::<knobs::Overrides>().group],
            knobs::Group::Interface
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F10);
        app.update();
        assert_eq!(app.world().resource::<Menu>().page, Page::Home);
        click(&mut app, Action::Help);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F10);
        app.update();
        assert_eq!(app.world().resource::<Menu>().page, Page::Home);
        assert!(app.world().resource::<Scene>().paused);
    }
    #[test]
    fn battle_room_cycles_maps_and_starts_the_selected_terrain_with_swapped_sides() {
        let mut app = app(true);
        app.add_systems(PostUpdate, (sync, readability).chain());
        let title = app.world_mut().spawn((RoomValue(4), Text::default())).id();
        let position = app.world_mut().spawn((RoomValue(0), Text::default())).id();
        let preview = app.world_mut().spawn((ResponsivePage::RadarFace, ImageNode::default(), Node::default())).id();
        click(&mut app, Action::Start(Destination::Battle));
        click(&mut app, Action::RoomBack(4));
        assert_eq!(app.world().resource::<Menu>().battle_setup().map, battle_maps::FIELDS.len()-1);
        click(&mut app, Action::RoomMap);
        assert_eq!(app.world().resource::<Menu>().battle_setup().map, 0);
        let key = |app: &mut App, code| {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(code);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        };
        key(&mut app, KeyCode::ArrowRight);
        key(&mut app, KeyCode::ArrowLeft);
        assert_eq!(app.world().resource::<Menu>().battle_setup().map, 0);
        key(&mut app, KeyCode::ArrowRight);
        click(&mut app, Action::RoomPosition);
        click(&mut app, Action::RoomSpectator);
        click(&mut app, Action::RoomEnemyStock);
        let selected = app.world().resource::<Menu>().battle_setup();
        assert_eq!(app.world().get::<Text>(title).unwrap().0, "Каменец");
        assert_eq!(app.world().get::<Text>(position).unwrap().0, "ВОСТОК");
        assert_eq!(app.world().get::<ImageNode>(preview).unwrap().rect, Some(skin::preview_rect(1)));
        assert!(app.world().resource::<Workshop>().pending.is_none());
        click(&mut app, Action::Back);
        click(&mut app, Action::Start(Destination::Battle));
        assert_eq!(app.world().resource::<Menu>().battle_setup(), selected);
        key(&mut app, KeyCode::Enter);
        let edit = app.world().resource::<Workshop>();
        let (_,layout) = edit.pending.as_ref().unwrap();
        assert_eq!(layout.ground_level, 256);
        assert_eq!(layout.heightfield.as_ref().unwrap().size,[1250,1250]);
        assert_eq!(layout.units[0].at, [7520,256,5360]);
        assert_eq!(layout.units[1].at, [2480,256,4640]);
        assert_eq!(layout.ready.as_ref().unwrap().enemy_commander_stock,Some(selected.enemy_stock));
        assert!(app.world().resource::<panel::Panel>().battle_auto);
    }

    #[test]
    fn battle_room_back_arrows_share_option_styling() {
        let mut app = app(true);
        app.add_systems(PostUpdate, sync);
        let [back, next] = [Action::RoomBack(4), Action::RoomMap].map(|action| {
            app.world_mut().spawn((
                Button, action, Interaction::None,
                BackgroundColor::default(), BorderColor::all(Color::NONE),
            )).id()
        });
        click(&mut app, Action::Start(Destination::Battle));
        let rest = BorderColor::all(panel::theme::CYAN.with_alpha(0.34));
        assert_eq!(*app.world().get::<BorderColor>(back).unwrap(), rest);
        assert_eq!(*app.world().get::<BorderColor>(next).unwrap(), rest);

        *app.world_mut().get_mut::<Interaction>(back).unwrap() = Interaction::Hovered;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset_all();
        assert_eq!(
            *app.world().get::<BorderColor>(back).unwrap(),
            BorderColor::all(panel::theme::CYAN.with_alpha(0.90))
        );
        assert_eq!(
            app.world().resource::<Menu>().battle_setup().map,
            battle_maps::FIELDS.len() - 1
        );
    }

    #[test]
    fn battle_room_returns_to_range_and_spectate_on_their_own_map() {
        let mut app = app(true);
        let range = battle_maps::FIELDS[0].layout().unwrap();
        app.insert_resource(Workshop::new(Some(range.clone()), false));
        // Acknowledge the queued layout without allocating a kilometre simulation.
        let transition = |app: &mut App| {
            let (_, layout) = app.world_mut().resource_mut::<Workshop>().pending.take().unwrap();
            app.world_mut().resource_mut::<Scene>().generation += 1;
            app.update();
            assert!(!app.world().resource::<Menu>().shown());
            click(app, Action::Menu);
            layout
        };
        for destination in [Destination::Range, Destination::Spectate] {
            click(&mut app, Action::Start(Destination::Battle));
            if app.world().resource::<Menu>().battle_setup().map == 0 {
                click(&mut app, Action::RoomMap);
            }
            click(&mut app, Action::StartPreparedBattle);
            let kamenets = transition(&mut app);
            assert_eq!(kamenets.ground_level, 256);
            assert!(kamenets.heightfield.is_some());

            click(&mut app, Action::Start(destination));
            let next = transition(&mut app);
            assert_eq!(next.ground_level, range.ground_level);
            assert!(next.heightfield.is_none());
            assert_eq!(next.battle, destination == Destination::Spectate);
            if next.battle {
                assert_eq!(next.units.len(), 64);
            } else {
                assert_eq!(next, range);
            }
        }
    }

    #[test]
    fn battle_room_leaves_studio_before_switching_to_stock_scenarios() {
        let cfg = config(false, false);
        let mut studio_edit = Workshop::new(None, false);
        studio_edit.new_studio(false, cfg).unwrap();
        assert!(studio_edit.studio.active);
        studio_edit
            .commander_battle_with_setup(cfg, BattleSetup { map: 1, ..default() }, true)
            .unwrap();
        assert!(!studio_edit.studio.active);
        studio_edit.skirmish(0, cfg).unwrap();
        assert_eq!(studio_edit.layout.as_ref().unwrap().ground_level, 80);
        studio_edit.battle_preset(cfg).unwrap();
        assert_eq!(studio_edit.layout.as_ref().unwrap().ground_level, 80);
    }

    #[test]
    fn battle_room_catalogue_preserves_map_levels_and_validates_both_starts() {
        let mut edit = Workshop::new(None, false);
        let mut previews = std::collections::BTreeSet::new();
        let atlas = include_bytes!("../../../../../data/ui/menu/battle-maps.rgba");
        let tile = battle_maps::SIDE.pow(2)*4;
        assert_eq!(atlas.len(),battle_maps::FIELDS.len()*tile);
        for (map,field) in battle_maps::FIELDS.iter().enumerate() {
            assert!(previews.insert(&atlas[map*tile..(map+1)*tile]));
            for second_start in [false,true] {
                let setup = BattleSetup {map,second_start,..default()};
                edit.commander_battle_with_setup(config(false,false),setup,true).unwrap();
                let (_,layout) = edit.pending.take().unwrap();
                assert_eq!(layout.units.len(),2);
                assert_eq!([layout.size[0],layout.size[2]],[10000;2]);
                let [x,z] = field.starts[usize::from(second_start)];
                assert_eq!(layout.units[0].at,[x,layout.ground_level,z]);
                assert!(layout.units[0].allied && !layout.units[1].allied);
                assert_eq!(layout.ground_level,field.layout().unwrap().ground_level);
            }
        }
    }

    #[test]
    fn expedition_menu_uses_the_prepared_survey_and_resets_sandbox_state() {
        let mut app = app(true);
        let mut panel = app.world_mut().resource_mut::<panel::Panel>();
        panel.free_placement = true;
        panel.battle_auto = true;
        drop(panel);
        assert!(skin::ITEMS.iter().any(|item| item.0 == Action::Start(Destination::Expedition)));
        click(&mut app, Action::Start(Destination::Expedition));
        let panel = app.world().resource::<panel::Panel>();
        assert!(panel.battle_launch && !panel.sandbox && !panel.battle_auto && !panel.free_placement);
        let edit = app.world().resource::<Workshop>();
        let map = &edit.pending.as_ref().unwrap().1;
        assert!(world_bindings::proving_ground(map));
        assert_eq!(edit.controlled, Some(map.expedition.as_ref().unwrap().carrier));
        assert!(!edit.editing && !edit.studio.active);
        assert!(!requested(&["blast.exe".into(), "--expedition".into()]));
    }

    #[test]
    fn battle_room_proving_ground_v2_sandbox_preserves_survey_and_cycles_lighting() {
        let mut app = app(true);
        app.insert_resource(render::world_light::Mood::Golden);
        app.add_systems(PostUpdate, sync);
        let mode_text = app.world_mut().spawn((RoomValue(3), Text::default())).id();
        let look_text = app.world_mut().spawn((RoomValue(6), Text::default())).id();
        let start_text = app.world_mut().spawn((RoomValue(7), Text::default())).id();

        let pg2_index = battle_maps::FIELDS
            .iter()
            .position(|f| f.name == "Полигон v2")
            .expect("Proving Ground v2 must be in battle_maps::FIELDS");
        let raw_pg2 =
            RangeLayout::from_ron(include_str!("../../../../../data/range-proving-ground-v2.ron"))
                .unwrap();

        click(&mut app, Action::Start(Destination::Battle));
        // Step back once from map 0 to reach the last entry (Полигон v2)
        click(&mut app, Action::RoomBack(4));
        assert_eq!(app.world().resource::<Menu>().battle_setup().map, pg2_index);

        // Mode cycles: ИГРОК -> ИИ × ИИ -> ПЕСОЧНИЦА
        assert_eq!(app.world().get::<Text>(mode_text).unwrap().0, "ИГРОК");
        assert_eq!(app.world().get::<Text>(start_text).unwrap().0, "НАЧАТЬ БОЙ");
        click(&mut app, Action::RoomSpectator);
        assert_eq!(app.world().get::<Text>(mode_text).unwrap().0, "ИИ × ИИ");
        click(&mut app, Action::RoomSpectator);
        assert_eq!(app.world().get::<Text>(mode_text).unwrap().0, "ПЕСОЧНИЦА");
        assert_eq!(app.world().get::<Text>(start_text).unwrap().0, "ОТКРЫТЬ ПЕСОЧНИЦУ");

        // Lighting cycles: ДЕНЬ -> ЗАКАТ -> ОБЛАЧНО -> ДЕНЬ (and Legacy -> ДЕНЬ / ОБЛАЧНО)
        assert_eq!(step_mood(render::world_light::Mood::Legacy, true), render::world_light::Mood::Golden);
        assert_eq!(step_mood(render::world_light::Mood::Legacy, false), render::world_light::Mood::Overcast);
        assert_eq!(app.world().get::<Text>(look_text).unwrap().0, "ДЕНЬ");
        click(&mut app, Action::RoomLook);
        assert_eq!(*app.world().resource::<render::world_light::Mood>(), render::world_light::Mood::Dusk);
        assert_eq!(app.world().get::<Text>(look_text).unwrap().0, "ЗАКАТ");
        click(&mut app, Action::RoomLook);
        assert_eq!(*app.world().resource::<render::world_light::Mood>(), render::world_light::Mood::Overcast);
        assert_eq!(app.world().get::<Text>(look_text).unwrap().0, "ОБЛАЧНО");
        click(&mut app, Action::RoomBack(6));
        assert_eq!(*app.world().resource::<render::world_light::Mood>(), render::world_light::Mood::Dusk);

        // Launch sandbox on Полигон v2 and verify terrain_key + proving_ground + free_placement
        click(&mut app, Action::StartPreparedBattle);
        let panel = app.world().resource::<panel::Panel>();
        assert!(panel.sandbox && panel.free_placement && panel.free_launch && panel.sandbox_placement);
        let (_, layout) = app.world().resource::<Workshop>().pending.as_ref().unwrap();
        assert!(layout.idle_enemies && layout.endless_battle);
        assert_eq!(
            modding::ground_survey::terrain_key(layout),
            modding::ground_survey::terrain_key(&raw_pg2),
            "Proving Ground v2 from menu must keep the exact range-ground.bin survey key"
        );
        assert!(
            world_bindings::proving_ground(layout),
            "Proving Ground v2 from menu must keep the proving-ground-v2 world kit match"
        );
    }

    #[test]
    fn battle_room_launches_both_commander_modes() {
        let mut app = app(true);
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        app.insert_resource(Workshop::new(Some(layout), false));
        for destination in [Destination::CommanderBattle, Destination::CommanderSpectate] {
            click(&mut app, Action::Start(Destination::Battle));
            assert_eq!(app.world().resource::<Menu>().page, Page::BattleRoom);
            click(&mut app, Action::Start(destination));
            assert!(app.world().resource::<Workshop>().pending.is_some());
            rebuild(&mut app);
            let sim = &app.world().resource::<Scene>().sim;
            assert_eq!(sim.battle.phase, sim_core::blast::battle::Phase::Fighting);
            assert_eq!(
                sim.battle.autonomous,
                destination == Destination::CommanderSpectate
            );
            assert_eq!(sim.units.len(), 2);
            assert!(sim.units.iter().all(|u| u.kind == RangeUnitKind::Commander));
            assert_eq!(
                sim.tank_held(0),
                Some(modding::range_economy::Balance::stock().initial_matter)
            );
            assert_eq!(
                sim.tank_held(1),
                Some(modding::range_economy::Balance::stock().initial_matter)
            );
            click(&mut app, Action::Menu);
        }
    }

    #[test]
    fn battle_room_settings_reach_the_commander_battle_without_starting_early() {
        let mut app = app(true);
        click(&mut app, Action::Start(Destination::Battle));
        assert_eq!(app.world().resource::<Menu>().page, Page::BattleRoom);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        click(&mut app, Action::RoomPosition);
        click(&mut app, Action::RoomPlayerStock);
        click(&mut app, Action::RoomEnemyStock);
        click(&mut app, Action::RoomEnemyStock);
        let chosen = app.world().resource::<Menu>().battle_setup();
        assert_ne!(chosen.player_stock, BattleSetup::default().player_stock);
        assert_ne!(chosen.enemy_stock, BattleSetup::default().enemy_stock);

        // Shift+LMB and RMB cycle backward through stock options.
        click(&mut app, Action::RoomBack(1));
        assert_eq!(step_stock(app.world().resource::<Menu>().battle_setup().player_stock, true), chosen.player_stock);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        click(&mut app, Action::RoomPlayerStock);
        let after_two = chosen.enemy_stock;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        click(&mut app, Action::RoomEnemyStock);
        let after_shift_back = app.world().resource::<Menu>().battle_setup().enemy_stock;
        assert_ne!(after_shift_back, after_two);
        assert_eq!(step_stock(after_shift_back, true), after_two);

        let hover_row = app
            .world_mut()
            .spawn((Action::RoomPlayerStock, Interaction::Hovered))
            .id();
        let before_rmb = app.world().resource::<Menu>().battle_setup().player_stock;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut().despawn(hover_row);
        let after_rmb = app.world().resource::<Menu>().battle_setup().player_stock;
        assert_eq!(step_stock(after_rmb, true), before_rmb);
        click(&mut app, Action::RoomPlayerStock);
        click(&mut app, Action::RoomEnemyStock);
        click(&mut app, Action::RoomDoctrine);
        click(&mut app, Action::RoomDoctrine);
        click(&mut app, Action::RoomBack(8));
        assert_eq!(
            app.world().resource::<Menu>().battle_setup().doctrine,
            modding::range_economy::AiDoctrine::Blitz
        );
        click(&mut app, Action::RoomPlayerDoctrine);
        click(&mut app, Action::RoomPlayerDoctrine);
        click(&mut app, Action::RoomPlayerDoctrine);
        assert_eq!(
            app.world().resource::<Menu>().battle_setup().player_doctrine,
            modding::range_economy::AiDoctrine::TechSurge
        );

        let chosen = app.world().resource::<Menu>().battle_setup();
        click(&mut app, Action::StartPreparedBattle);
        let edit = app.world().resource::<Workshop>();
        let (_, layout) = edit
            .pending
            .as_ref()
            .expect("battle is prepared only after Start");
        assert_eq!(layout.units.len(), 2);
        assert!(layout.units.iter().all(|u| u.kind == RangeUnitKind::Commander));
        assert!(layout.units[0].allied && !layout.units[1].allied);
        assert!(layout.units[0].at[0] > layout.units[1].at[0]);
        assert_eq!(
            layout
                .economy
                .as_ref()
                .unwrap()
                .kind(RangeUnitKind::Commander)
                .unwrap()
                .dig_edits_per_tick,
            modding::range_economy::RangeEconomy::stock()
                .kind(RangeUnitKind::Commander)
                .unwrap()
                .dig_edits_per_tick
        );
        let ai_cfg = layout
            .economy
            .as_ref()
            .unwrap()
            .balance
            .as_ref()
            .unwrap()
            .ai
            .as_ref()
            .unwrap();
        assert_eq!(ai_cfg.doctrine, chosen.doctrine);
        assert_eq!(ai_cfg.allied_doctrine, None);
        let asym = battle_maps::prepare_with_doctrines(
            chosen.field().layout().unwrap(),
            Some(chosen.field()),
            false,
            [chosen.player_stock, chosen.enemy_stock],
            Some(chosen.player_doctrine),
            chosen.doctrine,
        )
        .unwrap();
        let asym_ai = asym
            .economy
            .as_ref()
            .unwrap()
            .balance
            .as_ref()
            .unwrap()
            .ai
            .as_ref()
            .unwrap();
        assert_eq!(asym_ai.doctrine_for(true), chosen.player_doctrine);
        assert_eq!(asym_ai.doctrine_for(false), chosen.doctrine);
        let ready = layout.ready.as_ref().unwrap();
        assert_eq!(ready.commander_stock, chosen.player_stock);
        assert_eq!(ready.enemy_commander_stock, Some(chosen.enemy_stock));
    }

    #[test]
    fn battle_button_displays_room_instead_of_starting_the_match() {
        let mut app = app(true);
        app.add_systems(PostUpdate, sync);
        let home = app.world_mut().spawn((Part(Page::Home), Node::default())).id();
        let room = app
            .world_mut()
            .spawn((Part(Page::BattleRoom), Node::default()))
            .id();
        app.update();
        click(&mut app, Action::Start(Destination::Battle));
        assert_eq!(app.world().get::<Node>(home).unwrap().display, Display::None);
        assert_eq!(app.world().get::<Node>(room).unwrap().display, Display::Flex);
        assert!(app.world().resource::<Workshop>().pending.is_none());
    }
    #[test]
    fn frontier_menu_offers_all_ordered_pairs_and_back_preserves_the_player() {
        use Faction::*;
        let mut app = app(true);
        for (word, player) in [
            ("terrans", Terrans), ("cybers", Cybers),
            ("aliens", Aliens), ("mycelium", Mycelium),
        ] {
            assert_eq!(faction_arg(word), Some(player));
            click(&mut app, Action::Factions);
            click(&mut app, Action::Rivals(player));
            let menu = app.world().resource::<Menu>();
            assert_eq!(menu.list, HomeList::Rivals(player));
            assert_eq!(menu.items().len(), 4);
            assert!(menu.items().last().unwrap().0 == Action::Back);
            for rival in [Terrans, Cybers, Aliens, Mycelium] {
                let trial = Trial::Frontier(player, rival);
                let count = menu.items().iter().filter(|item| {
                    item.0 == Action::Start(Destination::Trial(trial))
                }).count();
                assert_eq!(count, usize::from(player != rival));
                if player == rival { continue; }
                let (title, map) = trial.layout().expect("valid mineral contest");
                let rules = map.frontier.unwrap();
                assert_eq!((rules.player, rules.rival), (player, rival));
                assert_eq!(title, mineral_title(player));
                assert_eq!(map.colony.map(|c| c.allied), match (player, rival) {
                    (Mycelium, _) => Some(true),
                    (_, Mycelium) => Some(false),
                    _ => None,
                });
                assert!(map.battle && !map.endless_battle && map.expedition.is_none());
                map.validate().unwrap();
            }
            click(&mut app, Action::Back);
            let menu = app.world().resource::<Menu>();
            assert_eq!(menu.list, HomeList::Factions);
            assert!(menu.items()[menu.focus].0 == Action::Rivals(player));
            click(&mut app, Action::Back);
            let menu = app.world().resource::<Menu>();
            assert_eq!(menu.list, HomeList::Main);
            assert!(menu.items()[menu.focus].0 == Action::Factions);
        }
        assert!(faction_arg("unknown").is_none());
        assert!(app.world().resource::<Workshop>().pending.is_none());
    }

    #[test]
    fn frontier_menu_launch_resets_the_previous_selection_and_field_camera() {
        use Faction::*;
        for (player, rival) in [(Mycelium, Cybers), (Terrans, Mycelium), (Aliens, Terrans)] {
            let mut app = app(true);
            click(&mut app, Action::Factions);
            click(&mut app, Action::Rivals(player));
            {
                let mut edit = app.world_mut().resource_mut::<Workshop>();
                edit.zone = 2;
                edit.pan = Vec2::splat(44.);
                edit.selected_units = vec![999];
            }
            click(&mut app, Action::Start(Destination::Trial(Trial::Frontier(player, rival))));
            let hud = app.world().resource::<panel::Panel>();
            assert!(!hud.sandbox && hud.battle_launch && !hud.demo);
            let edit = app.world().resource::<Workshop>();
            let map = edit.layout.as_ref().unwrap();
            assert_eq!(edit.pan, Vec2::ZERO);
            assert!(edit.pending.is_some());
            assert_eq!(edit.zone, 0);
            assert_eq!(
                edit.initial_commander_focus.is_some(),
                player != Mycelium,
                "visitor factions must start focused on their own commander, never the rival colony"
            );
            if player == Mycelium {
                assert!(edit.selected_units.is_empty() && edit.controlled.is_none());
            } else {
                let id = edit.controlled.unwrap();
                assert!(map.units[id].allied);
                assert_eq!(map.units[id].kind, player.objective_unit());
                assert_eq!(edit.selected_units, [id]);
            }
        }
    }

    #[test]
    fn field_trials_keep_the_range_shortcut_and_wrap_without_a_session() {
        let mut app = app(true);
        assert!(skin::ITEMS[2].0 == Action::Start(Destination::Range));
        click(&mut app, Action::Trials);
        let menu = app.world().resource::<Menu>();
        assert!(menu.items()[menu.focus].0 == Action::Start(Destination::Trial(Trial::Contacts)));
        assert!(menu.items().len() <= skin::ITEMS.len());
        for key in [KeyCode::ArrowUp, KeyCode::Enter] {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        }
        let menu = app.world().resource::<Menu>();
        assert!(menu.list == HomeList::Main && menu.items()[menu.focus].0 == Action::Trials);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        assert!(Destination::Rail.command() == panel::Action::Skirmish(28));
    }

    #[test]
    fn colony_growth_trials_keep_the_same_physical_ore_as_the_headless_observer() {
        for count in [1, 3, 10] {
            let mut app = app(true);
            click(&mut app, Action::Trials);
            let index = skin::TRIALS.iter().position(|(action, _, _)| {
                *action == Action::Start(Destination::Trial(Trial::Growth(count)))
            }).unwrap();
            for _ in 0..index {
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ArrowDown);
                app.update();
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            }
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
            app.update();
            let edit = app.world().resource::<Workshop>();
            let (_, layout) = edit.pending.as_ref().expect("growth trial");
            let map = modding::range::RangeLayout::from_ron(include_str!(
                "../../../../../data/range-mycelium-branches.ron"
            )).unwrap();
            let selected = modding::range_colony::ore_prefix(map, usize::from(count)).unwrap();
            let expected = super::super::playable_layout(&selected.to_ron().unwrap()).unwrap();
            assert!(layout == &expected);
            let source = super::super::LayoutSource::File {
                path: format!("{}/../../data/range-mycelium-branches.ron", env!("CARGO_MANIFEST_DIR")),
                ore_blocks: Some(usize::from(count)),
            };
            assert!(source.read().unwrap() == expected);
            let replay = app.world().resource::<Scene>().layout_file.as_ref().unwrap();
            assert!(replay.read().unwrap() == expected);
            assert_eq!(layout.blocks.len(), usize::from(count));
            assert!(colony_camera::available(layout) && layout.idle_enemies);
            assert!(app.world().resource::<panel::Panel>().battle_launch);
        }
    }

    #[test]
    fn colony_trials_commit_authored_maps_and_clear_the_previous_camera() {
        for trial in [Trial::Contacts, Trial::Skirmish] {
            let mut app = app(true);
            click(&mut app, Action::Trials);
            if trial == Trial::Skirmish {
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ArrowDown);
                app.update();
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            }
            app.world_mut().resource_mut::<Workshop>().zone = 2;
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
            app.update();
            let edit = app.world().resource::<Workshop>();
            let (_, layout) = edit.pending.as_ref().expect("queued map");
            assert!(colony_camera::available(layout));
            assert_eq!(layout.idle_enemies, trial == Trial::Contacts);
            let name = if trial == Trial::Contacts {
                "range-mycelium.ron"
            } else {
                "range-mycelium-skirmish.ron"
            };
            let path = format!("{}/../../data/{name}", env!("CARGO_MANIFEST_DIR"));
            let cli = super::super::read_layout(Some(&path)).unwrap().unwrap();
            assert_eq!(layout.ground_level, cli.ground_level, "{name}");
            assert!(layout == &cli, "pending world differs from --scene {name}");
            assert!(edit.layout.as_ref() == Some(&cli));
            assert_eq!(edit.zone, 0);
            assert!(!edit.editing && edit.selected_units.is_empty());
            assert!(app.world().resource::<panel::Panel>().battle_launch);
        }
    }

    #[test]
    fn optical_menu_keyboard_skips_unavailable_resume_and_opens_the_room() {
        let mut app = app(true);
        assert_eq!(app.world().resource::<Menu>().focus, 1);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowUp);
        app.update();
        assert_eq!(app.world().resource::<Menu>().focus, skin::ITEMS.len() - 1);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowDown);
        app.update();
        assert_eq!(app.world().resource::<Menu>().focus, 1);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);
        app.update();
        assert_eq!(app.world().resource::<Menu>().page, Page::BattleRoom);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        assert_eq!(skin::step_focus(0, -1, true), skin::ITEMS.len() - 1);
        assert_eq!(skin::step_focus(skin::ITEMS.len() - 1, 1, true), 0);
    }
    #[test]
    fn optical_menu_capture_pages_use_the_normal_page_state() {
        for (name, page) in [
            ("home", Page::Home),
            ("trials", Page::Home),
            ("factions", Page::Home),
            ("rivals", Page::Home),
            ("room", Page::BattleRoom),
            ("help", Page::Help),
            ("settings", Page::Settings),
        ] {
            let menu = Menu::new(false).with_capture_page(Some(name));
            assert!(menu.shown());
            assert_eq!(menu.page, page);
            assert!(!menu.has_session);
            assert_eq!(menu.list == HomeList::Trials, name == "trials");
            assert_eq!(menu.list == HomeList::Factions, name == "factions");
            assert_eq!(menu.list == HomeList::Rivals(Faction::Mycelium), name == "rivals");
            if menu.list == HomeList::Trials {
                assert_eq!(menu.focus, 0);
                assert!(menu.items()[menu.focus].0 == Action::Start(Destination::Trial(Trial::Contacts)));
            }
            assert!(requested(&[
                "--shots".into(),
                "--menu-page".into(),
                name.into()
            ]));
        }
        assert!(!Menu::new(false).with_capture_page(None).shown());
    }
    #[test]
    fn optical_menu_builds_native_controls_and_keeps_background_as_one_image() {
        let mut app = app(true);
        app.init_resource::<Time>();
        let mut fonts = Assets::<Font>::default();
        let mut images = Assets::<Image>::default();
        let camera = app.world_mut().spawn(Camera2d).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
            &mut fonts,
            &mut images,
        );
        app.world_mut().flush();
        app.add_systems(PostUpdate, (sync, skin_sync).chain());
        app.update();
        let world = app.world_mut();
        assert_eq!(
            world
                .query_filtered::<Entity, With<skin::HomeRow>>()
                .iter(world)
                .count(),
            skin::ITEMS.len()
        );
        assert_eq!(
            world
                .query_filtered::<Entity, With<skin::Backdrop>>()
                .iter(world)
                .count(),
            1
        );
        // Unavailable Resume row is hidden on Home when there is no active session.
        let resume_row_display = world
            .query::<(&Action, &Node, &skin::HomeRow)>()
            .iter(world)
            .find(|(a, _, _)| **a == Action::Resume)
            .unwrap()
            .1
            .display;
        assert_eq!(resume_row_display, Display::None);

        let labels: Vec<_> = world.query::<&Text>().iter(world).map(|t| t.0.clone()).collect();
        assert!(labels.iter().any(|t| t == "ПЕРИМЕТР"));
        assert!(labels.iter().any(|t| t == "ЛАБОРАТОРИЯ"));
        assert!(labels.iter().any(|t| t == "МИССИЯ «ЯНТАРЬ»"));
        assert!(labels
            .iter()
            .any(|t| t.contains("СТРЕЛКИ — ВЫБОР") && t.contains("ENTER — ОТКРЫТЬ")));
        assert!(!labels.iter().any(|t| t.contains("ФИКСИРОВАННЫЙ ШАГ 30 ГЦ")));
        assert!(!labels.iter().any(|t| t.contains("КАЛИБРОВКА КАНАЛОВ")));
        assert_eq!(images.len(), 4); // One shared atlas for every skirmish map.
        assert_eq!(fonts.len(), 3); // Embedded display, instrument and raster families; no runtime download.

        let lab = world
            .query::<(Entity, &Action)>()
            .iter(world)
            .find(|(_, a)| **a == Action::Start(Destination::Laboratory))
            .unwrap()
            .0;
        *world.get_mut::<Interaction>(lab).unwrap() = Interaction::Hovered;
        app.update();
        let lab_focus = skin::ITEMS.iter().position(|item| item.0 == Action::Start(Destination::Laboratory)).unwrap();
        assert_eq!(app.world().resource::<Menu>().focus, lab_focus);
        let resume = app
            .world_mut()
            .query::<(Entity, &Action)>()
            .iter(app.world())
            .find(|(_, a)| **a == Action::Resume)
            .unwrap()
            .0;
        *app.world_mut().get_mut::<Interaction>(resume).unwrap() = Interaction::Hovered;
        app.update();
        assert_eq!(
            app.world().resource::<Menu>().focus,
            lab_focus,
            "disabled resume must not steal focus"
        );
        *app.world_mut().get_mut::<Interaction>(resume).unwrap() = Interaction::None;
        click(&mut app, Action::Trials);
        assert!(*app.world().get::<Action>(resume).unwrap() == Action::Start(Destination::Trial(Trial::Contacts)));
        assert_eq!(app.world().get::<Node>(resume).unwrap().display, Display::Flex);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        assert!(*app.world().get::<Action>(resume).unwrap() == Action::Resume);
        assert_eq!(app.world().get::<Node>(resume).unwrap().display, Display::None);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        let help = app
            .world_mut()
            .query::<(Entity, &Action)>()
            .iter(app.world())
            .find(|(_, a)| **a == Action::Help)
            .unwrap()
            .0;
        *app.world_mut().get_mut::<Interaction>(help).unwrap() = Interaction::Pressed;
        app.update();
        assert_eq!(
            app.world().resource::<Menu>().page,
            Page::Help,
            "secondary group remains a live control"
        );

        // ShellPart remains visible across Home, BattleRoom, Help, Settings, and hides in Session.
        for page in [Page::Home, Page::BattleRoom, Page::Help, Page::Settings] {
            app.world_mut().resource_mut::<Menu>().page = page;
            app.update();
            let world = app.world_mut();
            assert!(
                world
                    .query_filtered::<&Node, With<skin::ShellPart>>()
                    .iter(world)
                    .all(|n| n.display == Display::Flex),
                "ShellPart must be visible on {page:?}"
            );
        }
        app.world_mut().resource_mut::<Menu>().page = Page::Session;
        app.update();
        let world = app.world_mut();
        assert!(world
            .query_filtered::<&Node, With<skin::ShellPart>>()
            .iter(world)
            .all(|n| n.display == Display::None));
    }
    #[test]
    fn entry_styled_uses_service_ink_for_laboratory_and_pixel_ink_for_hud() {
        let mut app = App::new();
        app.world_mut().commands().spawn(Node::default()).with_children(|p| {
            entry_styled(p, &TextFont::default(), panel::theme::Style::Service);
        });
        app.world_mut().flush();
        let color = app
            .world_mut()
            .query::<&TextColor>()
            .single(app.world())
            .unwrap()
            .0;
        assert_eq!(color, panel::theme::SERVICE.text);
    }
    #[test]
    fn room_spectator_setting_starts_ai_against_ai() {
        let mut app = app(true);
        click(&mut app, Action::Start(Destination::Battle));
        click(&mut app, Action::RoomSpectator);
        click(&mut app, Action::StartPreparedBattle);
        assert!(app.world().resource::<panel::Panel>().battle_auto);
        assert!(app.world().resource::<Workshop>().pending.is_some());
    }

    #[test]
    fn main_menu_launches_real_battle_spectator_and_range_paths() {
        let mut app = app(true);
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        app.insert_resource(Workshop::new(Some(layout), false));
        for destination in [
            Destination::Battle,
            Destination::Spectate,
            Destination::Range,
        ] {
            click(&mut app, Action::Start(destination));
            if destination == Destination::Battle {
                assert_eq!(app.world().resource::<Menu>().page, Page::BattleRoom);
                assert!(app.world().resource::<Workshop>().pending.is_none());
                click(&mut app, Action::StartPreparedBattle);
            }
            assert!(!app.world().resource::<Menu>().shown());
            assert!(app.world().resource::<Workshop>().pending.is_some());
            rebuild(&mut app);
            assert!(app.world().resource::<Menu>().launching.is_none());
            let sim = &app.world().resource::<Scene>().sim;
            if destination != Destination::Range {
                assert_eq!(sim.battle.phase, sim_core::blast::battle::Phase::Fighting);
                assert_eq!(sim.battle.autonomous, destination == Destination::Spectate);
            }
            click(&mut app, Action::Menu);
        }
    }
    #[test]
    fn laboratory_can_resume_and_restore_range_before_switching_modes() {
        let mut app = app(true);
        click(&mut app, Action::Start(Destination::Laboratory));
        assert!(app.world().resource::<laboratory::Laboratory>().active());
        app.update();
        let hash = app.world().resource::<Scene>().sim.state_hash();
        click(&mut app, Action::Menu);
        click(&mut app, Action::Start(Destination::Laboratory));
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
        click(&mut app, Action::Menu);
        click(&mut app, Action::Start(Destination::Range));
        assert!(!app.world().resource::<laboratory::Laboratory>().active());
        assert!(app.world().resource::<Menu>().shown());
        app.update();
        assert!(app.world().resource::<Workshop>().pending.is_some());
        rebuild(&mut app);
        assert!(!app.world().resource::<Menu>().shown());
    }
    #[test]
    fn failed_scene_transition_restores_menu_with_error() {
        let mut app = app(true);
        click(&mut app, Action::Start(Destination::Range));
        app.world_mut().resource_mut::<Workshop>().pending = None;
        app.world_mut().resource_mut::<Scene>().notice = "Test load error".into();
        app.update();
        assert!(app.world().resource::<Menu>().shown());
        assert!(!app.world().resource::<Menu>().has_session);
        assert_eq!(app.world().resource::<Menu>().notice, "Test load error");
    }

    #[test]
    fn menu_uses_offscreen_world_view_releases_cursor_and_restores_window_at_4k() {
        let mut app = app(false);
        app.add_systems(PostUpdate, sync);
        let root = app.world_mut().spawn((Root, Node::default())).id();
        let camera = app.world_mut().spawn((Camera3d::default(), GasCamera)).id();
        let overlay = app.world_mut().spawn(Camera3d::default()).id();
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: bevy::window::WindowResolution::new(3840, 2160)
                        .with_scale_factor_override(1.0),
                    ..default()
                },
                CursorOptions {
                    grab_mode: CursorGrabMode::Locked,
                    visible: false,
                    ..default()
                },
            ))
            .id();
        click(&mut app, Action::Menu);
        assert_eq!(
            app.world().get::<Node>(root).unwrap().display,
            Display::Flex
        );
        assert!(app.world().get::<Camera>(camera).unwrap().is_active);
        assert!(matches!(
            app.world().get::<RenderTarget>(camera),
            Some(RenderTarget::Image(_))
        ));
        assert!(!app.world().get::<Camera>(overlay).unwrap().is_active);
        assert_eq!(
            app.world().get::<CursorOptions>(window).unwrap().grab_mode,
            CursorGrabMode::None
        );
        assert!(app.world().get::<CursorOptions>(window).unwrap().visible);
        assert_eq!(app.world().resource::<UiScale>().0, 2.0);
        click(&mut app, Action::Resume);
        assert_eq!(
            app.world().get::<Node>(root).unwrap().display,
            Display::None
        );
        assert!(app.world().get::<Camera>(camera).unwrap().is_active);
        assert!(matches!(
            app.world().get::<RenderTarget>(camera),
            Some(RenderTarget::Window(_))
        ));
        assert_eq!(app.world().resource::<UiScale>().0, 2.0);
    }

    #[test]
    fn laboratory_open_and_back_preserves_checkout_drained_gas_and_effects() {
        let mut app = app(true);
        // Keep `gas.ready == false` initially to exercise Menu -> Laboratory launch
        // during shader warmup while `sim_worker` is active.
        app.world_mut()
            .resource_mut::<GasInput>()
            .ready
            .store(false, std::sync::atomic::Ordering::Relaxed);
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.params.origin.w = 5.0;
            gas.params.charge = Vec4::new(1.0, 1.0, 6.4, 0.0);
        }
        // Spawn a live `SimWorkerClient` on a standalone range scene advanced to 1 tick
        // before its flying shell impacts, then launch that impact tick as lookahead right
        // before opening the Laboratory!
        let (worker_copy, pre_impact_tick) = {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let mut cfg = scene.sim.config;
            cfg.charge_ticks = 0;
            cfg.motion = modding::explosion::ProjectileMotion::Ballistic;
            let mut layout = modding::range::RangeLayout::from_ron(include_str!(
                "../../../../../data/range-cover.ron"
            ))
            .unwrap();
            layout.battle = false;
            layout.size = [640, 192, 640];
            layout.blocks.clear();
            layout.shields.clear();
            layout.course = None;
            layout.clear_min = [64, 64];
            layout.clear_max = [600, 600];
            layout.units.clear();
            layout.gun_point = false;
            layout.gun = [180, 20, 200];
            layout.target = [220, 16, 200];
            let mut base = BlastRange::with_layout(cfg, layout).unwrap();
            base.set_physics_workers(1);
            base.set_navigation_workers(1);
            for _ in 0..64 {
                let mut peek = base.fork_for_worker().unwrap();
                peek.step();
                if peek.impact.is_some() {
                    break;
                }
                base.step();
            }
            assert!(base.impact.is_none());
            let tick_before = base.tick;
            let copy = base.fork_for_worker().unwrap();
            scene.sim = base;
            scene.sim.set_replica_mode(true);
            scene.sim.enable_client_outbox(true);
            scene.realtime = true;
            scene.acc = 0.10;
            scene.frame = 3;
            (copy, tick_before)
        };
        let mut client = super::super::sim_worker::SimWorkerClient::spawn(worker_copy, 0);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            client.ensure_lookahead(&mut scene.sim, profile::StepTraceMode::None);
        }
        app.insert_resource(client);

        // Request Laboratory from the Home menu while `gas.ready` is still `false`.
        // First verify that if `Action::Menu` and a HUD `panel::Action::Laboratory` press
        // arrive while cancelling back to Home during warmup, the HUD press cannot override
        // menu cancellation or latch while the menu is visible.
        click(&mut app, Action::Start(Destination::Laboratory));
        assert!(app.world().resource::<laboratory::Laboratory>().open_pending);
        let cancel_menu = app.world_mut().spawn((Action::Menu, Interaction::Pressed)).id();
        let stray_hud = app
            .world_mut()
            .spawn((panel::Action::Laboratory, Interaction::Pressed))
            .id();
        app.update();
        app.world_mut().despawn(cancel_menu);
        app.world_mut().despawn(stray_hud);
        assert_eq!(app.world().resource::<Menu>().page, Page::Home);
        assert!(!app.world().resource::<laboratory::Laboratory>().open_pending);
        assert!(app.world().resource::<Menu>().launching.is_none());

        // Now request Laboratory from the Home menu again while `gas.ready` is still `false`.
        // Across multiple shader-warmup frames, the request must be retained instead of
        // being dropped or misclassified as a failed launch!
        click(&mut app, Action::Start(Destination::Laboratory));
        for _ in 0..3 {
            assert!(!app.world().resource::<laboratory::Laboratory>().active());
            assert!(app.world().resource::<laboratory::Laboratory>().open_pending);
            assert_eq!(app.world().resource::<Menu>().page, Page::Session);
            assert!(app.world().resource::<Menu>().launching.is_some());
            assert!(app.world().resource::<Menu>().notice.is_empty());
            app.update();
        }

        // Now complete shader warmup (`gas.ready = true`): `laboratory::actions` processes
        // the retained request, drains the in-flight detonation tick via `enter_exclusive_full`,
        // suspends the emitted explosion gas + impact `fire::Effects`, and clears Lab's gas
        // and fire effects; the next frame retires `menu.launching` cleanly with no error notice.
        app.world_mut()
            .resource_mut::<GasInput>()
            .ready
            .store(true, std::sync::atomic::Ordering::Relaxed);
        app.update();
        app.update();
        assert!(app.world().resource::<laboratory::Laboratory>().active());
        assert!(!app.world().resource::<laboratory::Laboratory>().open_pending);
        assert!(app.world().resource::<Menu>().launching.is_none());
        assert!(app.world().resource::<Menu>().notice.is_empty());
        assert_eq!(
            app.world()
                .resource::<GasInput>()
                .atmosphere
                .active_region_count(),
            0,
            "Laboratory session starts with a clean atmosphere"
        );
        assert_eq!(
            app.world().resource::<fire::Effects>().replay_counts().0,
            0,
            "Laboratory session clears suspended range fire effects while active"
        );

        // Emit a temporary plume inside the Laboratory to advance `serial` on GPU slot 0.
        let lab_region_id = {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            let mut p = gas.params;
            p.control.z = 1.0;
            p.source = Vec4::new(380.0, 25.0, 345.0, 18.0);
            let window = gas.window;
            gas.atmosphere.emit_at(p, 9);
            gas.atmosphere.advance(9, &[], window, &[]);
            gas.atmosphere.active_region_ids()[0]
        };

        // Return from the Laboratory (`LabAction::Back`): the range scene's drained tick,
        // `scene.frame`, checkout-drained impact `fire::Effects`, AND checkout-drained
        // explosion gas must all be restored!
        let back_e = app
            .world_mut()
            .spawn((laboratory::LabAction::Back, Interaction::Pressed))
            .id();
        app.update();
        app.world_mut().despawn(back_e);
        assert!(!app.world().resource::<laboratory::Laboratory>().active());
        assert_eq!(app.world().resource::<Scene>().sim.tick, pre_impact_tick + 1);
        assert!(app.world().resource::<Scene>().sim.impact.is_some());
        assert_eq!(app.world().resource::<Scene>().frame, 4);
        assert!(
            app.world().resource::<fire::Effects>().replay_counts().0 > 0,
            "returning from Laboratory must restore the checkout-drained impact fire effects"
        );
        let restored_ids = app
            .world()
            .resource::<GasInput>()
            .atmosphere
            .active_region_ids();
        assert_eq!(
            restored_ids.len(),
            1,
            "returning from Laboratory must restore the checkout-drained explosion gas plume"
        );
        assert!(
            restored_ids[0] > lab_region_id,
            "restored gas region must receive a strictly newer monotonic ID than Lab's region"
        );
    }
}
