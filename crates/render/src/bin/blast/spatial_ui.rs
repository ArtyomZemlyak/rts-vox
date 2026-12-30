//! Fixed screen-space selected-unit inspector card and ground selection brackets.
//! Replaces world-floating holographic projections with stable, muscle-memory HUD controls.
use super::*;
use bevy::text::LetterSpacing;
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use panel::{Action, CrawlerMode};
use sim_core::blast::battle::Weapon as BattleWeapon;

#[path = "spatial_ui/chrome.rs"]
mod chrome;
#[path = "spatial_ui/acceptance.rs"]
pub(super) mod acceptance;

const WIDTH: f32 = 332.;
const COMPACT_WIDTH: f32 = 248.;
const DOCK_RIGHT: f32 = 226.;
const PIPS: usize = 16;
const CYAN: Color = panel::theme::CYAN;

#[derive(Resource)]
pub(super) struct State {
    pub enabled: bool,
    pub visible: bool,
    pub rally_mode: bool,
    inspected: Option<(u64, usize)>,
    hovered: Option<Part>,
    hover_seconds: f32,
    preview_recipe: Option<usize>,
    quote_visible: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            enabled: true,
            visible: false,
            rally_mode: false,
            inspected: None,
            hovered: None,
            hover_seconds: 0.,
            preview_recipe: None,
            quote_visible: false,
        }
    }
}
impl State {
    pub(super) fn audit_obstacles(&self) -> &[(Vec2, Vec2)] {
        &[]
    }
    pub fn initial(_catalog: bool, _tools: bool) -> Self {
        Self::default()
    }
    pub fn screen_mode(self, _screen: bool) -> Self {
        self
    }
    pub fn recipe_preview(&self) -> Option<usize> {
        self.preview_recipe
    }
    pub(super) fn reserve_quote(&mut self, visible: bool) {
        self.quote_visible = visible;
    }
    pub fn with_tooltip_preview(mut self, slot: Option<usize>) -> Self {
        self.preview_recipe = slot;
        self
    }
    fn inspect(&mut self, selected: Option<(u64, usize)>) {
        if self.inspected == selected {
            return;
        }
        self.inspected = selected;
        self.rally_mode = false;
        self.hovered = None;
        self.hover_seconds = 0.;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ControlGroup {
    Ammo,
    CrawlerModes,
    Actions,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DeckControl {
    Action(Action),
    Rally,
}

#[derive(Component, Clone, Copy, PartialEq)]
pub(super) enum Part {
    Deck,
    Pip(usize),
    Command(Action),
    Rally,
    Group(ControlGroup),
    Tooltip,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Caption {
    Title,
    Tier,
    Status,
    Integrity,
    Tooltip,
}

#[derive(Component, Clone, Copy, PartialEq)]
pub(super) enum Visual {
    UnitThumb,
    CommandLabel(DeckControl, bool),
    CommandIcon(DeckControl),
}

fn is_factory_kind(kind: RangeUnitKind) -> bool {
    matches!(
        kind,
        RangeUnitKind::KilFactoryT1
            | RangeUnitKind::KilFactoryT2
            | RangeUnitKind::KilFactoryT3
            | RangeUnitKind::KilFactoryT4
    )
}

fn clean_callsign(kind: RangeUnitKind, compact: bool) -> &'static str {
    use RangeUnitKind::*;
    match kind {
        Tank => "ТАНК",
        Strider => "ШАГОХОД",
        Spider => "ПАУК",
        Artillery => if compact { "АРТ" } else { "АРТИЛЛЕРИЯ" },
        TurretT1 => "ТУРЕЛЬ",
        TurretT2 => if compact { "Э-ТУРЕЛЬ" } else { "ЭНЕРГОТУРЕЛЬ" },
        Base => if compact { "БАЗА" } else { "КОМАНДНАЯ БАЗА" },
        ArtilleryT2 => if compact { "КАРТЕЧЬ" } else { "КАРТЕЧНАЯ АРТ" },
        ArtilleryTurretT2 => if compact { "БАШНЯ" } else { "АРТБАШНЯ" },
        ArtilleryTurretT3 => if compact { "ОСАДА" } else { "ОСАДНАЯ БАШНЯ" },
        NuclearSilo => if compact { "ШАХТА" } else { "ЯДЕРНАЯ ШАХТА" },
        PryahaT4 => "ПРЯХА Т4",
        KupelT4 => "КУПЕЛЬ Т4",
        EclipseT1 | AegisVortexT1 | BehemothT3 | NimbusT4 => crate::unit_names::names(kind).short,
        Meridian => "МЕРИДИАН",
        Iris => "ИРИС",
        Fumarole => "ФУМАРОЛА",
        Crawler => "КРАУЛЕР",
        LightningTank => if compact { "Э-ТАНК" } else { "ЭЛЕКТРОТАНК" },
        EidolonTank => "СКАТ",
        Walker04 => if compact { "ШАГ" } else { "ТЯЖЁЛЫЙ ШАГОХОД" },
        RazlomT3 => "РАЗЛОМ",
        GrebenStorage => "ГРЕБЕНЬ",
        KilFactoryT1 | KilFactoryT2 | KilFactoryT3 | KilFactoryT4 => "КИЛЬ",
        SkobaDrone => "СКОБА",
        Commander => if compact { "КОМ" } else { "КОМАНДИР" },
        PowerPlantT1 | PowerPlantT2 | PowerPlantT3 => {
            if compact { "ЭСТ" } else { "ЭЛЕКТРОСТАНЦИЯ" }
        }
        RailLoco => if compact { "ЛОК" } else { "ЛОКОМОТИВ" },
        RailWagon => if compact { "ВАГОН" } else { "РУДНЫЙ ВАГОН" },
        RailDeck => if compact { "ПЛТ" } else { "ПЛАТФОРМА" },
        RailBorer => if compact { "КРОТ" } else { "ТОННЕЛЬНЫЙ БУР" },
        RailLoader => if compact { "ПОРТАЛ" } else { "ПОГРУЗЧИК" },
        RailDepot => if compact { "ДЕПО" } else { "Ж/Д ДЕПО" },
        RailFieldFactory => if compact { "ЦЕХ" } else { "ПОЛЕВОЙ ЦЕХ" },
    }
}

fn inspector_callsign(sim: &BlastRange, id: usize, compact: bool) -> &'static str {
    if let Some(model) = crate::unit_names::custom_picture(sim, id) {
        let title: &'static str = model.title.as_ref();
        if !title.is_empty() {
            return title;
        }
    }
    clean_callsign(sim.units[id].kind, compact)
}

fn line_item_name(kind: RangeUnitKind) -> &'static str {
    use RangeUnitKind::*;
    match kind {
        Tank => "Танк",
        Strider => "Шагоход",
        Spider => "Паук",
        Artillery => "Артиллерия",
        TurretT1 => "Турель",
        TurretT2 => "Энерготурель",
        Base => "База",
        ArtilleryT2 => "Картечь",
        ArtilleryTurretT2 => "Артбашня",
        ArtilleryTurretT3 => "Осадная",
        NuclearSilo => "Шахта",
        PryahaT4 => "Пряха Т4",
        KupelT4 => "Купель Т4",
        EclipseT1 | AegisVortexT1 | BehemothT3 | NimbusT4 => crate::unit_names::names(kind).full,
        Meridian => "Меридиан",
        Iris => "Ирис",
        Fumarole => "Фумарола",
        Crawler => "Краулер",
        LightningTank => "Электротанк",
        EidolonTank => "Скат",
        Walker04 => "Тяж. шагоход",
        RazlomT3 => "Разлом",
        GrebenStorage => "Гребень",
        KilFactoryT1 | KilFactoryT2 | KilFactoryT3 | KilFactoryT4 => "Киль",
        SkobaDrone => "Скоба",
        Commander => "Командир",
        PowerPlantT1 | PowerPlantT2 | PowerPlantT3 => "Энергоузел",
        RailLoco => "Локомотив",
        RailWagon => "Рудный вагон",
        RailDeck => "Платформа",
        RailBorer => "Крот · бур",
        RailLoader => "Погрузчик",
        RailDepot => "Ж/Д Депо",
        RailFieldFactory => "Полевой цех",
    }
}

fn combat_weapon_label(
    kind: RangeUnitKind,
    armed: bool,
    loadout: Option<BattleWeapon>,
    electric_chain: u32,
    compact: bool,
) -> String {
    if !armed {
        return "орудие выбито".into();
    }
    match kind {
        RangeUnitKind::Tank | RangeUnitKind::Artillery => match loadout {
            None => "По цели".into(),
            Some(BattleWeapon::Blast) => "Фугас".into(),
            Some(BattleWeapon::Kinetic) => if compact { "ББ" } else { "Бронебойный" }.into(),
            Some(BattleWeapon::Energy) => "Энергия".into(),
            Some(BattleWeapon::MachineGun) => "Пулемёт".into(),
            Some(BattleWeapon::Annihilation) => "Аннигиляция".into(),
            Some(BattleWeapon::Laser) => "Лазер".into(),
            Some(BattleWeapon::Canister) => "Картечь".into(),
            Some(BattleWeapon::Siege) => "Осадный".into(),
            Some(BattleWeapon::Nuclear) => "Ядерный".into(),
            Some(BattleWeapon::Lightning) => "Электроразряд".into(),
        },
        RangeUnitKind::LightningTank => {
            if electric_chain > 0 {
                format!("Разряд · цепь +{electric_chain}")
            } else {
                "Электроразряд".into()
            }
        }
        RangeUnitKind::EclipseT1 => "Спаренные пушки".into(),
        RangeUnitKind::AegisVortexT1 => "Рельсотрон".into(),
        RangeUnitKind::BehemothT3 => "Осадная пушка".into(),
        RangeUnitKind::NimbusT4 => "Квантовая пушка".into(),
        RangeUnitKind::Meridian => "Импульсный проектор".into(),
        RangeUnitKind::Iris => "Энергетический излучатель".into(),
        RangeUnitKind::Fumarole => "Фугасный проектор".into(),
        RangeUnitKind::EidolonTank => "Лучевое орудие".into(),
        RangeUnitKind::Strider => "Спарка пулемётов".into(),
        RangeUnitKind::Spider => "Импульсный лазер".into(),
        RangeUnitKind::Walker04 => "Тяжёлый лазер".into(),
        RangeUnitKind::RazlomT3 => "Осадное орудие".into(),
        RangeUnitKind::ArtilleryT2 => "Картечь".into(),
        RangeUnitKind::TurretT1 => "Автопушка".into(),
        RangeUnitKind::TurretT2 => "Энерготурель".into(),
        RangeUnitKind::ArtilleryTurretT2 => "Гаубица".into(),
        RangeUnitKind::ArtilleryTurretT3 => "Осадный калибр".into(),
        RangeUnitKind::NuclearSilo => "Ракета готова".into(),
        RangeUnitKind::Commander => "Энергоорудие".into(),
        _ => "Дежурство".into(),
    }
}

fn natural_work_mode(raw: &str, fallback: CrawlerMode, hauling: bool) -> &'static str {
    if hauling {
        return "выгрузка";
    }
    match raw {
        "БУРЕНИЕ" => "бурение",
        "СБОР ОБЛОМКОВ" => "сбор",
        "СТРОИТЕЛЬСТВО" => "стройка",
        "РЕМОНТ" => "ремонт",
        _ => match fallback {
            CrawlerMode::Move => "ход",
            CrawlerMode::Reclaim => "сбор",
            CrawlerMode::Drill => "бурение",
        },
    }
}

pub(super) fn hovered_enemy_from_pick(
    sim: &BlastRange,
    picked: Option<([i32; 3], Option<workbench::Selection>)>,
) -> Option<usize> {
    let (_, Some(workbench::Selection::Unit(id))) = picked? else {
        return None;
    };
    sim.units
        .get(id)
        .filter(|u| u.status.alive && !sim.allied(id))
        .map(|_| id)
}

#[derive(Default)]
pub(super) struct HoveredEnemyCache {
    key: Option<(u64, u32, i32, i32)>,
    unit: Option<usize>,
}

pub fn input(
    state: Option<ResMut<State>>,
    scene: Option<ResMut<Scene>>,
    mut panel: Option<ResMut<panel::Panel>>,
    edit: Option<ResMut<Workshop>>,
    mut mouse: Option<ResMut<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &Transform), With<workbench::EditorCamera>>,
    roots: Query<&RelativeCursorPosition, With<panel::PanelRoot>>,
    buttons: Query<(&Part, &Interaction), Changed<Interaction>>,
) {
    let (Some(mut state), Some(mut scene), Some(mut edit)) = (state, scene, edit) else {
        return;
    };
    let base = panel::colony::guide::selected(&scene, &edit);
    if buttons
        .iter()
        .any(|(part, interaction)| *part == Part::Rally && *interaction == Interaction::Pressed)
    {
        if let Some(id) = base {
            state.rally_mode = false;
            let Some(panel) = panel.as_deref_mut() else { return; };
            if scene.sim.local_colony_marker(id).is_some() && panel.colony_aim.is_none() {
                panel::colony::guide::clear(panel, &mut scene, id);
            } else {
                panel::colony::guide::toggle(panel, &mut scene, &mut edit, id);
            }
            return;
        }
        if !edit.battle_selected_ids(&scene.sim).iter().any(|&i|is_factory_kind(scene.sim.units[i].kind)) {
            state.rally_mode = false;
            return;
        }
        state.rally_mode = !state.rally_mode;
        if state.rally_mode {
            if let Some(ref mut p) = panel {
                p.ground_fire = false;
                p.electric_support_target = false;
            }
            scene.notice = "Точка сбора: укажите позицию на карте ЛКМ или ПКМ".into();
        } else {
            scene.notice = "Режим точки сбора отменён".into();
        }
        return;
    }

    if !state.rally_mode {
        return;
    }
    if keys.as_ref().is_some_and(|k| k.just_pressed(KeyCode::Escape)) {
        state.rally_mode = false;
        return;
    }
    let factories: Vec<_> = edit
        .battle_selected_ids(&scene.sim)
        .into_iter()
        .filter(|&id| is_factory_kind(scene.sim.units[id].kind))
        .collect();
    if factories.is_empty() {
        state.rally_mode = false;
        return;
    }
    if roots.iter().any(|r| r.cursor_over()) {
        return;
    }
    let Some(ref mut mouse) = mouse else {
        return;
    };
    if mouse.just_pressed(MouseButton::Right) {
        // Let `workbench::input` issue the standard RMB factory rally on this frame and exit mode.
        state.rally_mode = false;
        return;
    }
    if mouse.just_pressed(MouseButton::Left) {
        if let (Ok(window), Ok((camera, transform))) = (windows.single(), cameras.single()) {
            if let Some(cursor) = window.cursor_position() {
                if let Ok(ray) =
                    camera.viewport_to_world(&GlobalTransform::from(*transform), cursor)
                {
                    if let Some((hit, _)) = workbench::pick(&scene.sim, ray) {
                        let accepted = factories
                            .iter()
                            .filter(|&&id| scene.sim.set_factory_rally(id, [hit[0], hit[2]]))
                            .count();
                        scene.notice = if accepted > 0 {
                            format!("Точка сбора установлена для заводов: {accepted}")
                        } else {
                            "Точку сбора нельзя установить здесь".into()
                        };
                        state.rally_mode = false;
                        mouse.reset(MouseButton::Left);
                    }
                }
            }
        }
    }
}

pub fn build(
    commands: &mut Commands,
    camera: Entity,
    font: &TextFont,
    fonts: &mut Assets<Font>,
    images: &mut Assets<Image>,
) {
    chrome::build(commands, camera, font, fonts, images);
}

pub(super) fn hologram_thumbnail(image: Image) -> Image {
    chrome::hologram_thumbnail(image)
}

pub(super) fn render_unit_icons(
    kind: RangeUnitKind,
    templates: &workbench::ghost::Templates,
) -> Option<(Image, Image)> {
    chrome::render_unit_icons(kind, templates)
}

pub(super) fn dock_anchor(viewport: Vec2) -> (Val, Val, Val, Val, f32) {
    if !construction::is_compact_dock(viewport) {
        (px(186.), Val::Auto, Val::Auto, px(64.), 228.)
    } else {
        (Val::Auto, px(16.), Val::Auto, px(114.), COMPACT_WIDTH)
    }
}

fn tooltip_anchor(viewport: Vec2, deck_height: f32) -> (Val, Val, Val, Val, f32) {
    if !construction::is_compact_dock(viewport) {
        (
            px(186.),
            Val::Auto,
            Val::Auto,
            px(64. + deck_height + 8.),
            228.,
        )
    } else {
        (
            Val::Auto,
            px(16.),
            Val::Auto,
            px(114. + deck_height + 6.),
            COMPACT_WIDTH,
        )
    }
}

/// Cache local occupied bounds once per template/scene, never scan voxels per frame.
#[derive(Default)]
pub(super) struct BoundsCache(
    std::collections::BTreeMap<(u64, usize, u16, u16, u16), Vec<([i32; 3], [i32; 3])>>,
);
fn occupied_bounds(body: &voxel::unit::UnitBody) -> ([i32; 3], [i32; 3]) {
    let mut lo = [i32::MAX; 3];
    let mut hi = [0; 3];
    for z in 0..usize::from(body.vol.nz) {
        for x in 0..usize::from(body.vol.nx) {
            for y in 0..usize::from(body.vol.ny) {
                if body.vol.get(x, y, z) {
                    for (a, v) in [x, y, z].into_iter().enumerate() {
                        lo[a] = lo[a].min(v as i32);
                        hi[a] = hi[a].max(v as i32 + 1);
                    }
                }
            }
        }
    }
    if lo[0] == i32::MAX {
        ([0; 3], [1; 3])
    } else {
        (lo, hi)
    }
}

fn world_hull_footprint(
    u: &sim_core::blast::RangeUnit,
    boxes: &[([i32; 3], [i32; 3])],
) -> Option<(Vec3, Vec3)> {
    let mut world_lo = Vec3::splat(f32::INFINITY);
    let mut world_hi = Vec3::splat(f32::NEG_INFINITY);
    for (index, (lo, hi)) in boxes.iter().enumerate() {
        if index > 0 && u.seg_gone.get(index - 1).copied().unwrap_or(false) {
            continue;
        }
        let frame = if index == 0 {
            &u.pose
        } else {
            u.seg_frames.get(index - 1)?
        };
        for k in 0..8 {
            let local = std::array::from_fn(|a| {
                fx::Fx::from_int(if k & (1 << a) == 0 { lo[a] } else { hi[a] })
            });
            let point = frame.world(local);
            let p = Vec3::new(
                point.x.to_f64_lossy() as f32,
                point.y.to_f64_lossy() as f32,
                point.z.to_f64_lossy() as f32,
            );
            world_lo = world_lo.min(p);
            world_hi = world_hi.max(p);
        }
    }
    (world_lo.is_finite() && world_hi.is_finite()).then_some((
        Vec3::new(
            (world_lo.x + world_hi.x) * 0.5,
            world_lo.y,
            (world_lo.z + world_hi.z) * 0.5,
        ),
        world_hi - world_lo,
    ))
}

fn draw_hull_brackets(
    giz: &mut Gizmos,
    base: Vec3,
    size: Vec3,
    outer_color: Color,
    inner_color: Color,
) {
    let y = base.y + 0.6;
    let extent = Vec2::new(size.x, size.z) * 0.54;
    let leg = extent.min_element() * 0.32;
    let inner_extent = extent * 0.90;
    let inner_leg = leg * 0.75;
    for x in [-1., 1.] {
        for z in [-1., 1.] {
            let c = Vec3::new(base.x + x * extent.x, y, base.z + z * extent.y);
            giz.line(c, c - Vec3::X * x * leg, outer_color);
            giz.line(c, c - Vec3::Z * z * leg, outer_color);
            let ic = Vec3::new(base.x + x * inner_extent.x, y, base.z + z * inner_extent.y);
            giz.line(ic, ic - Vec3::X * x * inner_leg, inner_color);
            giz.line(ic, ic - Vec3::Z * z * inner_leg, inner_color);
        }
    }
}

fn command_visible(action: Action, kind: RangeUnitKind, armed: bool, fighting: bool) -> bool {
    match action {
        Action::Own | Action::Ranges => true,
        Action::FirstPerson => !matches!(
            kind,
            RangeUnitKind::Base
                | RangeUnitKind::GrebenStorage
                | RangeUnitKind::PowerPlantT1
                | RangeUnitKind::PowerPlantT2
                | RangeUnitKind::PowerPlantT3
                | RangeUnitKind::KilFactoryT1
                | RangeUnitKind::KilFactoryT2
                | RangeUnitKind::KilFactoryT3
                | RangeUnitKind::KilFactoryT4
                | RangeUnitKind::NuclearSilo
                | RangeUnitKind::RailDepot
                | RangeUnitKind::RailLoader
                | RangeUnitKind::RailFieldFactory
        ),
        Action::CrawlerMode(_)
        | Action::MiningRegionTool
        | Action::CrawlerUnload
        | Action::UpgradeCrawler => {
            kind == RangeUnitKind::Crawler
        }
        Action::ElectricSupport => kind == RangeUnitKind::LightningTank,
        Action::NuclearLaunch => kind == RangeUnitKind::NuclearSilo && fighting && armed,
        Action::UpgradeKil => matches!(
            kind,
            RangeUnitKind::KilFactoryT1 | RangeUnitKind::KilFactoryT2 | RangeUnitKind::KilFactoryT3
        ),
        Action::Fire | Action::AutoAttack => {
            armed && kind != RangeUnitKind::NuclearSilo && fighting
        }
        Action::BattleWeapon(_) => matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Artillery),
        _ => false,
    }
}

fn group_visible(group: ControlGroup, kind: RangeUnitKind, armed: bool, fighting: bool) -> bool {
    match group {
        ControlGroup::Ammo => matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Artillery),
        ControlGroup::CrawlerModes => kind == RangeUnitKind::Crawler,
        ControlGroup::Actions => {
            is_factory_kind(kind)
                || kind == RangeUnitKind::Crawler
                || kind == RangeUnitKind::LightningTank
                || (kind == RangeUnitKind::NuclearSilo && fighting && armed)
        }
    }
}

fn control_active(
    ctrl: DeckControl,
    panel: &panel::Panel,
    state: &State,
    loadout: Option<BattleWeapon>,
    has_loadout_choice: bool,
) -> bool {
    match ctrl {
        DeckControl::Rally => state.rally_mode,
        DeckControl::Action(a) => {
            matches!(a, Action::CrawlerMode(m) if m == panel.crawler_mode)
                || matches!(a, Action::Ranges if panel.ranges)
                || matches!(a, Action::ElectricSupport if panel.electric_support_target)
                || matches!(a, Action::NuclearLaunch if panel.ground_fire)
                || (has_loadout_choice && matches!(a, Action::BattleWeapon(w) if w == loadout))
        }
    }
}

fn command_hint(action: Action) -> &'static str {
    match action {
        Action::Own => "К юниту · переместить камеру к выбранному объекту.",
        Action::Ranges => "Радиусы · показать дальность оружия и рабочую область.",
        Action::FirstPerson => "1-е лицо · перейти к прямому управлению юнитом [V].",
        Action::CrawlerMode(CrawlerMode::Move) => {
            "Ехать · ПКМ по карте задаёт маршрут краулера."
        }
        Action::CrawlerMode(CrawlerMode::Reclaim) => {
            "Сбор · ПКМ по останкам для сбора обломков."
        }
        Action::CrawlerMode(CrawlerMode::Drill) => {
            "Бурить · ПКМ по грунту задаёт место добычи."
        }
        Action::MiningRegionTool => {
            "Участок [G] · протяните прямоугольник ЛКМ для автономной карьерной добычи пластов."
        }
        Action::CrawlerUnload => "Разгрузка · отправить краулер в доступное гнездо склада.",
        Action::ElectricSupport => "Саппорт · усилить разряд союзного электротанка.",
        Action::NuclearLaunch => "Пуск · выберите точку ядерного удара.",
        Action::UpgradeKil => "Улучшить завод · перейти к следующему тиру производства.",
        Action::UpgradeCrawler => "Дроны · установить строительный модуль краулера.",
        Action::BattleWeapon(None) => {
            "По цели · автоматически подбирать боеприпас под тип цели."
        }
        Action::BattleWeapon(Some(BattleWeapon::Blast)) => {
            "Фугас · осколочно-фугасный боеприпас."
        }
        Action::BattleWeapon(Some(BattleWeapon::Kinetic)) => {
            "ББ · бронебойное кинетическое пробитие корпуса."
        }
        Action::BattleWeapon(Some(BattleWeapon::Energy)) => {
            "Энергия · тепловое поражение плотной брони и щитов."
        }
        _ => "",
    }
}

fn part_hint(part: Part) -> &'static str {
    match part {
        Part::Command(a) => command_hint(a),
        Part::Rally => "Сбор · задать точку выхода техники завода (ЛКМ или ПКМ по земле).",
        _ => "",
    }
}

fn unit_boxes<'a>(
    bounds: &'a mut BoundsCache,
    generation: u64,
    u: &sim_core::blast::RangeUnit,
) -> &'a [([i32; 3], [i32; 3])] {
    bounds
        .0
        .entry((
            generation,
            u.kind.index(),
            u16::from(u.body.vol.nx),
            u16::from(u.body.vol.nz),
            u.body.mm,
        ))
        .or_insert_with(|| {
            std::iter::once(&u.body)
                .chain(u.body.segments.iter().map(|s| &s.body))
                .map(occupied_bounds)
                .collect()
        })
}

fn format_local_status(
    id: usize,
    loadout: Option<BattleWeapon>,
    scene: &Scene,
    snapshot: &ui_snapshot::UiSnapshot,
    panel: &panel::Panel,
    compact: bool,
) -> String {
    let unit = &scene.sim.units[id];
    let kind = unit.kind;
    if kind == RangeUnitKind::PryahaT4 {
        let [a,b] = scene.sim.pryaha_links(id);
        if a.is_empty() || b.is_empty() {
            return format!("Борта {} · {}  /  нужны союзники в 60 м", a.len(), b.len());
        }
        let power = economy_display::energy(scene.sim.unit_energy_generation(id));
        return format!("Борта {} · {}  /  +{power}", a.len(), b.len());
    }
    if kind == RangeUnitKind::KupelT4 {
        let bells = scene.sim.kupel_bells(id).into_iter().filter(|&b| b).count();
        let targets = scene.sim.kupel_targets(id).len();
        let (scrap, crawlers, feed) = scene.sim.kupel_sources(id);
        let boost = scene.sim.dock_energy_boost_generation(id);
        let boost_str = if boost > 0 {
            format!(" · +{} Э", economy_display::energy(boost))
        } else {
            String::new()
        };
        if bells == 0 {
            return format!("Резонаторы отключены{boost_str}");
        }
        if targets == 0 && scrap == 0 && crawlers == 0 {
            return format!("Колокола {bells}/4 · ожидание · радиус 52 м{boost_str}");
        }
        let feed_note = if targets > 0 && !feed { " · нет массы" } else { "" };
        return format!(
            "Колокола {bells}/4 · целей ремонта {targets} · сырьё {}{feed_note}{boost_str}",
            scrap + crawlers
        );
    }
    let power_suffix = |short: bool| -> String {
        snapshot
            .energy_local
            .get(id)
            .copied()
            .flatten()
            .map(|(have, need)| {
                if short {
                    format!(
                        " · +{} / −{}",
                        economy_display::energy(have),
                        economy_display::energy(need)
                    )
                } else {
                    format!(
                        " · сеть +{} / −{}",
                        economy_display::energy(have),
                        economy_display::energy(need)
                    )
                }
            })
            .unwrap_or_default()
    };

    if is_factory_kind(kind) {
        return if snapshot.unfinished.get(id).copied().unwrap_or(false) {
            "Монтаж корпуса".into()
        } else if let Some(head) = scene.sim.production_front(id) {
            format!("В производстве: {}", line_item_name(head))
        } else {
            "Свободен · ожидает заказа".into()
        };
    }

    if matches!(
        kind,
        RangeUnitKind::PowerPlantT1 | RangeUnitKind::PowerPlantT2 | RangeUnitKind::PowerPlantT3
    ) {
        return snapshot
            .energy_local
            .get(id)
            .copied()
            .flatten()
            .map_or_else(
                || "Генерация в контуре".into(),
                |(have, need)| {
                    format!(
                        "Сеть +{} / −{}",
                        economy_display::energy(have),
                        economy_display::energy(need)
                    )
                },
            );
    }

    if kind.is_rail() {
        if kind != RangeUnitKind::RailFieldFactory {
            if let Some(tid) = scene.sim.consist_of(id) {
                let format_train_line =
                    |lanes: u8,
                     state: sim_core::blast::rail::TrainState,
                     vel_cells_s: f32,
                     mass_tons: u32,
                     braced: bool| {
                        let st_label = match state {
                            sim_core::blast::rail::TrainState::Idle => "Стоянка",
                            sim_core::blast::rail::TrainState::Moving => "В пути",
                            sim_core::blast::rail::TrainState::WaitingSignal => "Ждёт сигнал",
                            sim_core::blast::rail::TrainState::Loading => "Погрузка",
                            sim_core::blast::rail::TrainState::Unloading => "Выгрузка",
                            sim_core::blast::rail::TrainState::Boring => "Бурение",
                            sim_core::blast::rail::TrainState::Bracing => "На опорах",
                            sim_core::blast::rail::TrainState::Derailing
                            | sim_core::blast::rail::TrainState::DerailSettled => "Сход",
                        };
                        let speed_ms = vel_cells_s * 0.1;
                        let mut s = format!(
                            "Состав #{tid} · {lanes} пол. · {st_label} · {speed_ms:.1} м/с · {mass_tons} т"
                        );
                        if braced {
                            s.push_str(" · ОПОРЫ");
                        }
                        s
                    };
                let summary = scene
                    .sim
                    .published_rail
                    .as_ref()
                    .and_then(|pr| pr.trains.iter().find(|t| t.id == tid))
                    .map(|t| {
                        format_train_line(
                            t.lanes,
                            t.state,
                            t.vel_cells_s as f32,
                            t.total_mass_tons,
                            t.brace_ticks > 0,
                        )
                    })
                    .or_else(|| {
                        scene.sim.rails.as_ref().and_then(|r| {
                            r.trains.get(usize::from(tid))?.as_ref().map(|t| {
                                format_train_line(
                                    t.lanes,
                                    t.state,
                                    t.vel.to_f64_lossy() as f32,
                                    t.total_mass_tons,
                                    t.brace_ticks > 0,
                                )
                            })
                        })
                    });
                if let Some(mut line) = summary {
                    // Surface fortified trench/tunnel cover badge (`P2-7`).
                    let cover = scene
                        .sim
                        .rails
                        .as_ref()
                        .and_then(|r| r.unit_in_fortified_corridor(id))
                        .or_else(|| {
                            let pr = scene.sim.published_rail.as_ref()?;
                            let t = pr.trains.iter().find(|t| t.id == tid)?;
                            pr.sections
                                .iter()
                                .find(|s| {
                                    s.edge == t.edge
                                        && t.s_cells >= s.s0_cells
                                        && t.s_cells <= s.s1_cells
                                        && matches!(
                                            s.kind,
                                            sim_core::blast::rail::SectionKind::Trench
                                                | sim_core::blast::rail::SectionKind::Tunnel
                                        )
                                })
                                .map(|s| s.kind)
                        });
                    match cover {
                        Some(sim_core::blast::rail::SectionKind::Trench) => {
                            line.push_str(" · УКРЫТИЕ: ТРАНШЕЯ");
                        }
                        Some(sim_core::blast::rail::SectionKind::Tunnel) => {
                            line.push_str(" · УКРЫТИЕ: ТУННЕЛЬ");
                        }
                        _ => {}
                    }
                    if let Some((held, cap)) = scene.sim.tank_fill(id) {
                        if cap > 0 {
                            line.push_str(&format!(
                                " · Руда {} / {}",
                                economy_display::mass(held),
                                economy_display::mass(cap)
                            ));
                        }
                    }
                    return line;
                }
            }
        }
        return match kind {
            RangeUnitKind::RailDepot => {
                let info = scene
                    .sim
                    .published_rail
                    .as_ref()
                    .and_then(|pr| pr.depots.iter().find(|d| d.unit_id == id).map(|d| (d.lanes, usize::from(d.queued))))
                    .or_else(|| {
                        scene.sim.rails.as_ref().and_then(|r| {
                            r.depots
                                .iter()
                                .find(|d| d.unit_id == id)
                                .map(|d| (d.lanes, d.queue.len()))
                        })
                    });
                match info {
                    Some((lanes, q)) if q > 0 => format!("Ж/Д Депо ({lanes} пут.) · в очереди {q}"),
                    Some((lanes, _)) => format!("Ж/Д Депо ({lanes} пут.) · готово к сборке"),
                    None => "Ж/Д Депо · подведите рельсы для активации".into(),
                }
            }
            RangeUnitKind::RailLoader => {
                let info = scene
                    .sim
                    .published_rail
                    .as_ref()
                    .and_then(|pr| pr.loaders.iter().find(|l| l.unit_id == id).map(|l| (l.mode, l.buffer_iu)))
                    .or_else(|| {
                        scene.sim.rails.as_ref().and_then(|r| {
                            r.loaders.iter().find(|l| l.unit_id == id).map(|l| {
                                (l.mode, scene.sim.matter.economy.ledger.held(l.buffer))
                            })
                        })
                    });
                match info {
                    Some((mode, buf)) => {
                        let m = match mode {
                            sim_core::blast::rail::LoaderMode::LoadToTrain => "Погрузка → состав",
                            sim_core::blast::rail::LoaderMode::UnloadFromTrain => "Выгрузка → склад",
                        };
                        format!(
                            "Погрузчик · {m} · буфер {} · L сменить режим",
                            economy_display::mass(buf)
                        )
                    }
                    None => "Погрузчик · проложите путь рядом".into(),
                }
            }
            RangeUnitKind::RailFieldFactory => {
                let prod_suffix = if let Some((elapsed, total, _, _)) = scene.sim.production_progress(id) {
                    let pct = if total > 0 {
                        (u64::from(elapsed) * 100 / u64::from(total)).min(100)
                    } else {
                        0
                    };
                    let q_len = scene.sim.production_queue(id).map_or(1, |q| q.len());
                    format!(" · сборка {pct}% (очередь {q_len})")
                } else {
                    String::new()
                };
                if scene.sim.is_mounted_on_rail(id) {
                    format!(
                        "Полевой цех на платформе · бортовые вагоны{prod_suffix} · [U] демонтаж"
                    )
                } else {
                    format!(
                        "Полевой цех{prod_suffix} · [M] монтаж на бронеплатформу"
                    )
                }
            }
            _ => "Ж/Д модуль".into(),
        };
    }

    if kind == RangeUnitKind::Base {
        let boost = scene.sim.dock_energy_boost_generation(id);
        let boost_str = if boost > 0 {
            format!(" · энергопласт +{}", economy_display::energy(boost))
        } else {
            String::new()
        };
        return format!("Штаб сектора{}{boost_str}", power_suffix(compact));
    }

    if kind == RangeUnitKind::GrebenStorage {
        let stock = scene
            .sim
            .tank_fill(id)
            .or_else(|| snapshot.base_cargo.get(id).copied().flatten())
            .map_or_else(
                || "0 / 0".into(),
                |(held, cap)| {
                    format!(
                        "{} / {}",
                        economy_display::mass(held),
                        economy_display::mass(cap)
                    )
                },
            );
        let queue = scene.sim.production_queue(id).unwrap_or_default();
        let drone_status = if let Some(&head) = queue.first() {
            let pct = scene
                .sim
                .production_progress(id)
                .map_or(0, |(ticks, build, paid, cost)| {
                    (u64::from(ticks) * 100 / u64::from(build.max(1)))
                        .min(paid.saturating_mul(100) / cost.max(1))
                        .min(100)
                });
            format!("сборка {} {}%", line_item_name(head), pct)
        } else {
            let drones = scene
                .sim
                .units
                .iter()
                .enumerate()
                .filter(|&(i, u)| {
                    u.status.alive && scene.sim.allied(i) && u.kind == RangeUnitKind::SkobaDrone
                })
                .count();
            format!("дроны {drones}")
        };
        let boost = scene.sim.dock_energy_boost_generation(id);
        let boost_str = if boost > 0 {
            format!(" · +{} Э", economy_display::energy(boost))
        } else {
            String::new()
        };
        return if compact {
            format!("{stock} · {drone_status}{boost_str}")
        } else {
            format!("Запас {stock} · {drone_status}{boost_str}")
        };
    }

    if kind == RangeUnitKind::Crawler {
        if let Some((held, cap, hauling, _, _, _, mode)) =
            snapshot.crawler_cargo.get(id).copied().flatten()
        {
            let mode_str = natural_work_mode(mode, panel.crawler_mode, hauling);
            let reg_str = scene
                .sim
                .unit_mining_region(id)
                .map_or_else(String::new, |b| format!(" · уч.#{}", b.region + 1));
            let mix_str = scene.sim.crawler_cargo_preview(id).map_or_else(
                String::new,
                |(mass_iu, e_boost, dom_mat)| {
                    if compact {
                        let e_tag = if e_boost > 0 { "+Э" } else { "" };
                        format!(" (={}{e_tag})", economy_display::mass(mass_iu))
                    } else {
                        let ore_tag = match dom_mat {
                            Some(18) => " жила",
                            Some(17) => " феррит",
                            Some(19) => " энерго",
                            Some(1 | 7 | 10) => " вскрыша",
                            Some(8) => " гравий",
                            _ => "",
                        };
                        let e_tag = if e_boost > 0 { " +Э" } else { "" };
                        format!(" (={}{e_tag}{ore_tag})", economy_display::mass(mass_iu))
                    }
                },
            );
            return if compact {
                format!(
                    "{}/{}{mix_str} · {mode_str}{reg_str}",
                    economy_display::mass(held),
                    economy_display::mass(cap)
                )
            } else if !mix_str.is_empty() {
                format!(
                    "{}/{}{mix_str}",
                    economy_display::mass(held),
                    economy_display::mass(cap)
                )
            } else {
                format!(
                    "Кузов {} / {} · {mode_str}{reg_str}",
                    economy_display::mass(held),
                    economy_display::mass(cap)
                )
            };
        }
    }

    if kind == RangeUnitKind::Commander {
        if let Some((held, cap, hauling, _, _, _, mode)) =
            snapshot.crawler_cargo.get(id).copied().flatten()
        {
            let mode_str = natural_work_mode(mode, CrawlerMode::Move, hauling);
            return format!(
                "Бак {} / {} · {mode_str}",
                economy_display::mass(held),
                economy_display::mass(cap)
            );
        }
    }

    if kind == RangeUnitKind::SkobaDrone {
        let task = match scene.sim.battle.actors.get(id).map(|a| a.order) {
            Some(sim_core::blast::battle::Order::Build(_)) => "строительство",
            Some(sim_core::blast::battle::Order::Repair(_)) => "ремонт",
            Some(sim_core::blast::battle::Order::Reclaim(_)) => "сбор",
            _ => "инженерный дрон",
        };
        return task.into();
    }

    let chain = snapshot.electric_support.get(id).copied().unwrap_or(0);
    let weapon = combat_weapon_label(kind, unit.status.weapon, loadout, chain, compact);
    weapon.to_string()
}

pub fn update(
    (mut state, scene, snapshot): (ResMut<State>, Res<Scene>, Res<ui_snapshot::UiSnapshot>),
    (edit, panel, knobs): (
        Res<Workshop>,
        Res<panel::Panel>,
        Option<Res<knobs::Overrides>>,
    ),
    (catalog, menu, lab, pilot, scale): (
        Res<construction::Catalog>,
        Res<frontend::Menu>,
        Res<laboratory::Laboratory>,
        Res<pilot::Pilot>,
        Res<UiScale>,
    ),
    windows: Query<&Window>,
    cameras: Query<(&Camera, &Transform), With<workbench::EditorCamera>>,
    mut parts: Query<
        (
            &Part,
            &mut Node,
            Option<&mut BackgroundColor>,
            Option<&mut BorderColor>,
            Option<&ComputedNode>,
            Option<&Interaction>,
        ),
        (Without<Visual>, Without<Caption>),
    >,
    mut legacy: Query<
        (
            &mut Node,
            Option<&panel::hud::CommandDeck>,
            Option<&panel::hud::RosterStrip>,
            Option<&construction::CatalogPart>,
        ),
        (
            Or<(
                With<panel::hud::CommandDeck>,
                With<panel::hud::RosterStrip>,
                With<construction::CatalogPart>,
            )>,
            Without<Part>,
            Without<Visual>,
            Without<Caption>,
            Without<construction::production_hud::Root>,
        ),
    >,
    mut texts: Query<(&Caption, &mut Text), (Without<Part>, Without<Visual>)>,
    mut visuals: Query<
        (
            &Visual,
            Option<&mut Node>,
            Option<&mut ImageNode>,
            Option<&mut TextColor>,
            Option<&mut Text>,
        ),
        (
            Without<Part>,
            Without<Caption>,
            Without<panel::hud::CommandDeck>,
            Without<panel::hud::RosterStrip>,
            Without<construction::CatalogPart>,
            Without<construction::production_hud::Root>,
        ),
    >,
    mut giz: Gizmos,
    guides: Option<Res<CaptureGuides>>,
    (mut bounds, mut hover_foe): (Local<BoundsCache>, Local<HoveredEnemyCache>),
    time: Option<Res<Time>>,
) {
    bounds
        .0
        .retain(|(generation, _, _, _, _), _| *generation == scene.generation);
    let window = windows.single().ok();
    let viewport = window.map_or(Vec2::new(1920., 1080.), |w| w.size() / scale.0.max(0.01));
    let compact_dock = construction::is_compact_dock(viewport);
    let drawer_occlusion =
        compact_dock && (panel.drawer != 0 || knobs.as_ref().is_some_and(|k| k.open));

    let in_battle_hud = state.enabled
        && !menu.shown()
        && !lab.active()
        && !pilot.active()
        && !edit.editing
        && !panel.free_placement
        && scene.sim.battle_mode();

    let selected_id = in_battle_hud
        .then(|| {
            edit.controlled.filter(|&id| {
                scene
                    .sim
                    .units
                    .get(id)
                    .is_some_and(|u| u.status.alive && scene.sim.allied(id))
            })
        })
        .flatten();

    state.inspect(selected_id.map(|id| (scene.generation, id)));
    let card_shown = selected_id.is_some() && !drawer_occlusion;
    state.visible = card_shown;
    let base = selected_id.and_then(|_| panel::colony::guide::selected(&scene, &edit));
    let aiming = base.is_some_and(|id| panel.ground_move && panel.colony_aim == Some((scene.generation,id)));
    let marked = base.and_then(|id| scene.sim.local_colony_marker(id)).is_some();

    // Ground selection brackets on the terrain for all selected allied units,
    // plus delicate red brackets on hovered enemy hulls under the cursor.
    if in_battle_hud && CaptureGuides::inspections_visible(guides) {
        let selected_ids = edit.battle_selected_ids(&scene.sim);
        for &sel in &selected_ids {
            let Some(u) = scene.sim.units.get(sel).filter(|u| u.status.alive) else {
                continue;
            };
            let boxes = unit_boxes(&mut bounds, scene.generation, u);
            if let Some((base, size)) = world_hull_footprint(u, boxes) {
                draw_hull_brackets(&mut giz, base, size, CYAN, CYAN.with_alpha(0.55));
            }
        }

        if !panel.blocked {
            if let (Some(cursor), Ok((camera, transform))) =
                (window.and_then(|w| w.cursor_position()), cameras.single())
            {
                let key = (
                    scene.generation,
                    scene.sim.tick,
                    cursor.x.round() as i32,
                    cursor.y.round() as i32,
                );
                if hover_foe.key != Some(key) {
                    hover_foe.key = Some(key);
                    hover_foe.unit = camera
                        .viewport_to_world(&GlobalTransform::from(*transform), cursor)
                        .ok()
                        .and_then(|ray| {
                            hovered_enemy_from_pick(&scene.sim, workbench::pick(&scene.sim, ray))
                        });
                }
                if let Some(enemy_id) = hover_foe.unit {
                    if let Some(foe) = scene
                        .sim
                        .units
                        .get(enemy_id)
                        .filter(|u| u.status.alive && !scene.sim.allied(enemy_id))
                    {
                        let boxes = unit_boxes(&mut bounds, scene.generation, foe);
                        if let Some((base, size)) = world_hull_footprint(foe, boxes) {
                            draw_hull_brackets(
                                &mut giz,
                                base,
                                size,
                                panel::theme::DANGER.with_alpha(0.60),
                                panel::theme::DANGER.with_alpha(0.35),
                            );
                        }
                    }
                }
            } else {
                hover_foe.key = None;
                hover_foe.unit = None;
            }
        }
    }

    // Bottom screen-space catalogue is always the sole recipe surface whenever a builder/factory is selected.
    let hidden_catalog = catalog.is_hidden();
    for (mut node, deck, strip, catalog_part) in &mut legacy {
        if matches!(
            catalog_part,
            Some(construction::CatalogPart::Row | construction::CatalogPart::Filters)
        ) {
            let display = if hidden_catalog {
                Display::None
            } else {
                Display::Flex
            };
            if node.display != display {
                node.display = display;
            }
        }
        if (deck.is_some() || (strip.is_some() && !hidden_catalog)) && node.display != Display::None
        {
            node.display = Display::None;
        }
    }

    let mut interacted_control: Option<(DeckControl, Interaction)> = None;
    let hovered = card_shown
        .then(|| {
            let mut hover_part = None;
            for (part, node, _, _, _, interaction) in parts.iter() {
                if node.display == Display::None {
                    continue;
                }
                let Some(&i) = interaction else { continue };
                if i != Interaction::None {
                    match *part {
                        Part::Command(a) => interacted_control = Some((DeckControl::Action(a), i)),
                        Part::Rally => interacted_control = Some((DeckControl::Rally, i)),
                        _ => {}
                    }
                }
                if i == Interaction::Hovered && hover_part.is_none() {
                    hover_part = Some(*part);
                }
            }
            hover_part
        })
        .flatten();
    if state.hovered == hovered {
        state.hover_seconds += time.as_ref().map_or(0., |t| t.delta_secs().min(0.1));
    } else {
        state.hovered = hovered;
        state.hover_seconds = 0.;
    }
    let tooltip = if state.hover_seconds >= 0.12 {
        hovered
            .map(|part| match part {
                Part::Rally if aiming => "ЛКМ или ПКМ на поле или радаре · Esc отменить выбор.",
                Part::Rally if marked => "Снять метку роста · S. ПКМ по земле переносит метку.",
                Part::Rally if base.is_some() => "Рост · M. Направить боковые ветви. ПКМ на поле или радаре.",
                _ => part_hint(part),
            })
            .filter(|h| !h.is_empty())
            .map(str::to_string)
    } else {
        None
    };

    let deck_height = parts
        .iter()
        .find_map(|(p, _, _, _, n, _)| {
            (*p == Part::Deck)
                .then(|| n.map(|n| n.size().y * n.inverse_scale_factor()))
                .flatten()
        })
        .filter(|h| *h > 30.)
        .unwrap_or(92.);

    let selected_view =
        selected_id.and_then(|id| snapshot.view.as_ref().and_then(|v| v.units.get(id)));
    let integrity = selected_view.map_or(0, |u| {
        u.integrity
            .core
            .mul(fx::Fx::from_int(100))
            .to_int_trunc()
            .clamp(0, 100) as usize
    });
    let loadout = selected_view.and_then(|u| u.loadout).flatten();
    let has_loadout_choice = selected_view
        .is_some_and(|u| matches!(u.kind, RangeUnitKind::Tank | RangeUnitKind::Artillery));
    let fighting = scene.sim.battle.phase == sim_core::blast::battle::Phase::Fighting;

    let (d_left, d_right, d_top, d_bottom, d_width) = dock_anchor(viewport);
    let (t_left, t_right, t_top, t_bottom, t_width) = tooltip_anchor(viewport, deck_height);

    for (part, mut target_node, mut background, border, _, interaction) in &mut parts {
        let mut node = (*target_node).clone();
        match *part {
            Part::Deck => {
                node.display = if card_shown {
                    Display::Flex
                } else {
                    Display::None
                };
                node.left = d_left;
                node.right = d_right;
                node.top = d_top;
                node.bottom = d_bottom;
                node.width = px(d_width);
                node.padding = if compact_dock {
                    UiRect::axes(px(8), px(4))
                } else {
                    UiRect::axes(px(11), px(8))
                };
                node.row_gap = px(if compact_dock { 3. } else { 5. });
            }
            Part::Tooltip => {
                node.display = if card_shown && tooltip.is_some() {
                    Display::Flex
                } else {
                    Display::None
                };
                node.left = t_left;
                node.right = t_right;
                node.top = t_top;
                node.bottom = t_bottom;
                node.width = px(t_width);
            }
            Part::Pip(i) => {
                if card_shown {
                    if let Some(ref mut bg) = background {
                        let filled_color = if integrity <= 25 {
                            panel::theme::DANGER
                        } else if integrity <= 55 {
                            panel::theme::AMBER
                        } else {
                            CYAN
                        };
                        let next = if (i * 100) / PIPS < integrity {
                            filled_color
                        } else {
                            panel::theme::FRAME
                        };
                        if bg.0 != next {
                            bg.0 = next;
                        }
                    }
                }
            }
            Part::Group(group) => {
                let shown = selected_id.filter(|_| card_shown).is_some_and(|id| {
                    let u = &scene.sim.units[id];
                    (group == ControlGroup::Actions && base.is_some())
                        || group_visible(group, u.kind, u.status.weapon, fighting)
                });
                node.display = if shown { Display::Flex } else { Display::None };
            }
            Part::Command(a) => {
                if let Some(id) = selected_id.filter(|_| card_shown) {
                    let unit = &scene.sim.units[id];
                    let shown = command_visible(a, unit.kind, unit.status.weapon, fighting);
                    node.display = if shown { Display::Flex } else { Display::None };
                    let active = control_active(
                        DeckControl::Action(a),
                        &panel,
                        &state,
                        loadout,
                        has_loadout_choice,
                    );
                    let i = interaction.copied().unwrap_or(Interaction::None);
                    if let Some(ref mut b) = background {
                        // Active segments & toggles carry a 2px bottom cyan rail without solid box fill.
                        let next = match i {
                            Interaction::Pressed => panel::theme::PRESSED,
                            Interaction::Hovered => panel::theme::PIXEL.hover,
                            Interaction::None => Color::NONE,
                        };
                        if b.0 != next {
                            b.0 = next;
                        }
                    }
                    if let Some(mut b) = border {
                        let next = BorderColor::all(if active {
                            CYAN
                        } else if i != Interaction::None {
                            CYAN.with_alpha(0.45)
                        } else {
                            Color::NONE
                        });
                        if *b != next {
                            *b = next;
                        }
                    }
                } else {
                    node.display = Display::None;
                }
            }
            Part::Rally => {
                if let Some(id) = selected_id.filter(|_| card_shown) {
                    let shown = base.is_some() || is_factory_kind(scene.sim.units[id].kind);
                    node.display = if shown { Display::Flex } else { Display::None };
                    let active = state.rally_mode || aiming || marked;
                    let i = interaction.copied().unwrap_or(Interaction::None);
                    if let Some(ref mut b) = background {
                        let next = match i {
                            Interaction::Pressed => panel::theme::PRESSED,
                            Interaction::Hovered => panel::theme::PIXEL.hover,
                            Interaction::None if base.is_some() => CYAN.with_alpha(0.16),
                            Interaction::None => Color::NONE,
                        };
                        if b.0 != next {
                            b.0 = next;
                        }
                    }
                    if let Some(mut b) = border {
                        let next = BorderColor::all(if active {
                            CYAN
                        } else if i != Interaction::None {
                            CYAN.with_alpha(0.45)
                        } else {
                            Color::NONE
                        });
                        if *b != next {
                            *b = next;
                        }
                    }
                } else {
                    node.display = Display::None;
                }
            }
        }
        target_node.set_if_neq(node);
    }

    for (caption, mut text) in &mut texts {
        let value = match caption {
            Caption::Tooltip => tooltip.clone().unwrap_or_default(),
            Caption::Title if card_shown && base.is_some() => "ГРИБНИЦА".into(),
            Caption::Title => selected_id.filter(|_| card_shown).map_or_else(String::new, |id| {
                format!(
                    "{} {:02}",
                    inspector_callsign(&scene.sim, id, compact_dock),
                    id + 1
                )
            }),
            Caption::Tier => selected_id.filter(|_| card_shown).map_or_else(String::new, |id| {
                format!("T{}", construction::tier(scene.sim.units[id].kind))
            }),
            Caption::Integrity => {
                if card_shown {
                    format!("{integrity}%")
                } else {
                    String::new()
                }
            }
            Caption::Status if card_shown && aiming => "ЛКМ по карте · Esc отмена".into(),
            Caption::Status if card_shown && marked => "ПКМ перенести · S снять".into(),
            Caption::Status if card_shown && base.is_some() => "Боковые ветви · M или ПКМ".into(),
            Caption::Status => selected_id.filter(|_| card_shown).map_or_else(String::new, |id| {
                format_local_status(
                    id,
                    loadout,
                    &scene,
                    &snapshot,
                    &panel,
                    compact_dock,
                )
            }),
        };
        if text.0 != value {
            text.0 = value;
        }
    }

    let (thumb_w, thumb_h) = if compact_dock {
        (px(40.), px(22.))
    } else {
        (px(40.), px(22.))
    };
    for (visual, node, image, text_color, label) in &mut visuals {
        match *visual {
            Visual::UnitThumb => {
                let handle = selected_id
                    .filter(|_| card_shown)
                    .and_then(|id| catalog.optical_icon(scene.sim.units[id].kind))
                    .unwrap_or_default();
                let next_display = if card_shown && handle != Handle::default() {
                    Display::Flex
                } else {
                    Display::None
                };
                if let Some(mut node) = node {
                    if node.display != next_display
                        || node.width != thumb_w
                        || node.height != thumb_h
                    {
                        node.display = next_display;
                        node.width = thumb_w;
                        node.height = thumb_h;
                    }
                }
                if let Some(mut image) = image {
                    let settled = if handle == Handle::default() {
                        Color::NONE
                    } else {
                        Color::WHITE
                    };
                    if image.image != handle || image.color != settled {
                        optical_ui::preview_image(&mut image, handle);
                    }
                }
            }
            Visual::CommandLabel(ctrl, is_segment) => {
                if !card_shown || selected_id.is_none() {
                    continue;
                }
                if ctrl == DeckControl::Rally {
                    if let Some(mut text) = label {
                        let title = if aiming {
                            "Отмена"
                        } else if marked {
                            "Снять метку"
                        } else if base.is_some() {
                            "Направить рост"
                        } else {
                            "Сбор"
                        };
                        if text.0 != title {
                            text.0 = title.into();
                        }
                    }
                }
                if let Some(mut color) = text_color {
                    let active = control_active(ctrl, &panel, &state, loadout, has_loadout_choice);
                    let hot = active
                        || interacted_control
                            .is_some_and(|(c, i)| c == ctrl && i != Interaction::None);
                    let next = if hot {
                        panel::theme::TEXT
                    } else if is_segment {
                        panel::theme::MUTED
                    } else {
                        panel::theme::TEXT.with_alpha(0.90)
                    };
                    if color.0 != next {
                        color.0 = next;
                    }
                }
            }
            Visual::CommandIcon(ctrl) => {
                if !card_shown || selected_id.is_none() {
                    continue;
                }
                if let Some(mut image) = image {
                    let active = control_active(ctrl, &panel, &state, loadout, has_loadout_choice);
                    let hot = interacted_control
                        .is_some_and(|(c, i)| c == ctrl && i != Interaction::None);
                    let next = if active {
                        CYAN
                    } else if hot {
                        Color::WHITE
                    } else {
                        CYAN.with_alpha(0.84)
                    };
                    if image.color != next {
                        image.color = next;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projector_system_queries_initialize_without_aliasing_the_global_production_root() {
        use bevy::ecs::system::{IntoSystem, System};
        let mut world = World::new();
        let mut update_sys = IntoSystem::into_system(update);
        update_sys.initialize(&mut world);
        let mut input_sys = IntoSystem::into_system(input);
        input_sys.initialize(&mut world);
    }

    #[test]
    fn fixed_inspector_has_no_floating_projection_decor_and_keeps_tooltip_outside_scroll() {
        let mut app = App::new();
        let camera = app.world_mut().spawn_empty().id();
        chrome::build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
            &mut Assets::default(),
            &mut Assets::default(),
        );
        app.world_mut().flush();
        let decks = app
            .world_mut()
            .query::<&Part>()
            .iter(app.world())
            .filter(|p| **p == Part::Deck)
            .count();
        assert_eq!(decks, 1);
        let tip = app
            .world_mut()
            .query::<(Entity, &Part)>()
            .iter(app.world())
            .find_map(|(e, p)| (*p == Part::Tooltip).then_some(e))
            .unwrap();
        assert!(app.world().get::<ChildOf>(tip).is_none());
        assert!(app.world().get::<UiTargetCamera>(tip).is_some());

        // Ensure "Авто" was renamed to "По цели" and no emoji glyphs appear in inspector labels.
        let texts: Vec<String> = app
            .world_mut()
            .query::<&Text>()
            .iter(app.world())
            .map(|t| t.0.clone())
            .collect();
        assert!(texts.iter().any(|t| t == "По цели"));
        assert!(!texts.iter().any(|t| t == "Авто"));
        assert!(texts.iter().any(|t| t == "ЯДРО"));
    }

    #[test]
    fn fixed_dock_anchors_clear_minimap_catalogue_and_commands_across_resolutions() {
        for viewport in [
            Vec2::new(960., 540.),
            Vec2::new(1280., 720.),
            Vec2::new(1600., 900.),
            Vec2::new(1920., 1080.),
        ] {
            let (left, right, top, bottom, width) = dock_anchor(viewport);
            if !construction::is_compact_dock(viewport) {
                let Val::Px(left) = left else { panic!("left anchor") };
                let Val::Px(bottom) = bottom else { panic!("bottom anchor") };
                assert_eq!(right, Val::Auto);
                assert!(left >= 16. + 154. + 16., "status clears radar");
                assert!(left + width + 16. <= construction::catalogue_left(viewport), "status clears central catalogue");
                assert!(bottom >= 16. + 38. + 8., "status clears navigation");
            } else {
                assert_eq!((left, top), (Val::Auto, Val::Auto));
                let Val::Px(right) = right else { panic!("right anchor") };
                let Val::Px(bottom) = bottom else { panic!("bottom anchor") };
                assert!(bottom >= 16. + 86. + 8., "inspector clears command matrix");
                assert!(viewport.x - right - width > 186. + 440., "inspector clears compact catalogue");
            }
        }
    }

    #[test]
    fn hologram_preview_preserves_dark_geometry_and_canvas_coverage() {
        use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
        let source = Image::new(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![
                0, 0, 0, 255, 12, 30, 40, 0, 4, 4, 4, 255, 200, 220, 240, 255,
            ],
            TextureFormat::Rgba8UnormSrgb,
            bevy::asset::RenderAssetUsages::default(),
        );
        let optical = hologram_thumbnail(source.clone());
        let pixels = optical.data.as_ref().unwrap();
        assert_eq!(pixels.chunks_exact(4).filter(|p| p[3] > 0).count(), 3);
        assert!(pixels[3] > 0, "black model geometry must survive");
        assert_eq!(pixels[7], 0, "only the canvas is transparent");
        let legacy = laboratory::visuals::thumbnail_canvas(source);
        let pixels = legacy.data.as_ref().unwrap();
        assert_eq!(&pixels[..4], &[0, 0, 0, 255]);
        assert_eq!(&pixels[4..8], &[20, 29, 37, 255]);
        assert_eq!(&pixels[12..], &[200, 220, 240, 255]);
    }

    #[test]
    fn unit_icons_use_monochrome_cold_steel_and_class_normalized_padding() {
        fn box_mesh(hx: f32, hy: f32, hz: f32) -> render::geom::MeshBuf {
            let mut m = render::geom::MeshBuf::default();
            let corners = [
                [-hx, 0.0, -hz],
                [hx, 0.0, -hz],
                [hx, hy, -hz],
                [-hx, hy, -hz],
                [-hx, 0.0, hz],
                [hx, 0.0, hz],
                [hx, hy, hz],
                [-hx, hy, hz],
            ];
            let faces: [([usize; 4], [f32; 3]); 6] = [
                ([4, 5, 6, 7], [0.0, 0.0, 1.0]),
                ([1, 0, 3, 2], [0.0, 0.0, -1.0]),
                ([5, 1, 2, 6], [1.0, 0.0, 0.0]),
                ([0, 4, 7, 3], [-1.0, 0.0, 0.0]),
                ([3, 7, 6, 2], [0.0, 1.0, 0.0]),
                ([0, 1, 5, 4], [0.0, -1.0, 0.0]),
            ];
            for (quad, n) in faces {
                let base = m.pos.len() as u32;
                for &vi in &quad {
                    m.pos.push(corners[vi]);
                    m.nrm.push(n);
                    m.col.push([1.0; 4]);
                    m.uv.push([0.0; 2]);
                }
                m.idx
                    .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            m
        }

        let tank_mesh = box_mesh(24.0, 14.0, 16.0);
        let walker_mesh = box_mesh(9.0, 38.0, 9.0);
        for (mesh, kind) in [
            (&tank_mesh, RangeUnitKind::Tank),
            (&tank_mesh, RangeUnitKind::EidolonTank),
            (&tank_mesh, RangeUnitKind::Artillery),
            (&walker_mesh, RangeUnitKind::Strider),
            (&tank_mesh, RangeUnitKind::Base),
        ] {
            for (pure_silhouette, w, h) in [(false, 144, 76), (true, 88, 60)] {
                let img = chrome::rasterize_icon(mesh, kind, pure_silhouette, w, h);
                let data = img.data.as_ref().unwrap();
                let mut occupied = 0usize;
                for y in 0..h {
                    for x in 0..w {
                        let p = &data[(y * w + x) * 4..(y * w + x) * 4 + 4];
                        if p[3] > 0 {
                            occupied += 1;
                            assert!(
                                x >= 2 && x + 2 < w && y >= 2 && y + 2 < h,
                                "icon pixel ({x},{y}) violated >=2px canvas margin on {w}x{h}"
                            );
                            assert!(
                                p[0] <= p[2],
                                "baked warm/amber pixel {p:?} forbidden in cold steel icon"
                            );
                            assert!(
                                p[2].saturating_sub(p[0]) <= 42,
                                "baked saturated cyan pixel {p:?} forbidden in monochrome icon"
                            );
                        }
                    }
                }
                assert!(occupied > 100);
            }
        }
    }

    #[test]
    fn fixed_inspector_commands_match_capabilities() {
        assert!(command_visible(
            Action::CrawlerUnload,
            RangeUnitKind::Crawler,
            false,
            true
        ));
        assert!(!command_visible(
            Action::CrawlerUnload,
            RangeUnitKind::Tank,
            true,
            true
        ));
        assert!(!command_visible(
            Action::Fire,
            RangeUnitKind::NuclearSilo,
            true,
            true
        ));
        assert!(!command_visible(
            Action::NuclearLaunch,
            RangeUnitKind::NuclearSilo,
            true,
            false
        ));
        assert!(!command_visible(
            Action::BattleWeapon(None),
            RangeUnitKind::Commander,
            true,
            true
        ));
        assert!(!command_visible(
            Action::FirstPerson,
            RangeUnitKind::KilFactoryT1,
            false,
            true
        ));
        assert!(command_visible(
            Action::FirstPerson,
            RangeUnitKind::Tank,
            true,
            true
        ));
        assert_eq!(
            command_hint(Action::BattleWeapon(None)),
            "По цели · автоматически подбирать боеприпас под тип цели."
        );
    }

    #[test]
    fn hovered_enemy_detection_selects_only_live_foes() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [512, 128, 512];
        layout.gun = [64, 16, 64];
        layout.target = [400, 16, 400];
        layout.clear_min = [1, 1];
        layout.clear_max = [511, 511];
        layout.idle_enemies = true;
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [120, 16, 120],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [360, 16, 360],
                weapon: None,
            },
        ];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 128, 512],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 16, 512],
                material: 1,
            },
        ];
        layout.ready = None;
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.set_navigation_workers(1);
        sim.set_physics_workers(1);
        sim.start_battle().unwrap();
        assert_eq!(
            hovered_enemy_from_pick(&sim, Some(([120, 18, 120], Some(workbench::Selection::Unit(0))))),
            None
        );
        assert_eq!(
            hovered_enemy_from_pick(&sim, Some(([360, 18, 360], Some(workbench::Selection::Unit(1))))),
            Some(1)
        );
        assert_eq!(hovered_enemy_from_pick(&sim, Some(([200, 16, 200], None))), None);
    }

    #[test]
    fn fixed_catalogue_and_unit_inspector_stay_open_when_camera_pans_away() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [1536, 256, 1536];
        layout.gun = [64, 16, 64];
        layout.target = [1400, 16, 1400];
        layout.clear_min = [1, 1];
        layout.clear_max = [1535, 1535];
        layout.idle_enemies = true;
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                allied: true,
                at: [550, 16, 550],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [1400, 16, 1400],
                weapon: None,
            },
        ];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1536, 256, 1536],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1536, 16, 1536],
                material: 1,
            },
        ];
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.ready = None;
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.set_navigation_workers(1);
        sim.set_physics_workers(1);
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.controlled = Some(0);
        edit.selected_units = vec![0];
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<construction::Catalog>()
            .insert_resource(laboratory::Laboratory::new(false))
            .init_resource::<pilot::Pilot>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_systems(Update, (input, construction::input.after(panel::actions)));
        app.world_mut().resource_mut::<panel::Panel>().sandbox = false;
        let camera = app.world_mut().spawn(Camera2d).id();
        let mut fonts = Assets::<Font>::default();
        let mut images = Assets::<Image>::default();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
            &mut fonts,
            &mut images,
        );
        construction::build(&mut app.world_mut().commands(), camera, &TextFont::default());
        app.world_mut().flush();

        let mut gizmo_config = bevy::gizmos::config::GizmoConfigStore::default();
        gizmo_config.insert(
            bevy::gizmos::config::GizmoConfig::default(),
            bevy::gizmos::config::DefaultGizmoConfigGroup,
        );
        app.insert_resource(gizmo_config)
            .insert_resource(images)
            .insert_resource(workbench::ghost::Templates::default())
            .init_resource::<Time>()
            .init_resource::<UiScale>()
            .init_resource::<State>()
            .insert_resource(frontend::Menu::new(false))
            .add_systems(
                PostUpdate,
                (
                    construction::refresh,
                    construction::sync_visibility,
                    construction::tooltip,
                    update,
                )
                    .chain()
                    .after(ui_snapshot::publish),
            );
        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });

        // Notice no 3D EditorCamera is even spawned: the fixed inspector and bottom catalogue
        // must still open reliably regardless of camera frustum!
        for _ in 0..6 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(80));
            app.update();
        }
        assert!(app.world().resource::<State>().visible);
        let deck = app
            .world_mut()
            .query::<(Entity, &Part)>()
            .iter(app.world())
            .find_map(|(e, p)| (*p == Part::Deck).then_some(e))
            .unwrap();
        assert_eq!(app.world().get::<Node>(deck).unwrap().display, Display::Flex);

        // Verify clean header callsign, separate tier badge, and local-only factory status.
        let mut title = String::new();
        let mut tier = String::new();
        let mut status = String::new();
        for (cap, txt) in app.world_mut().query::<(&Caption, &Text)>().iter(app.world()) {
            match cap {
                Caption::Title => title = txt.0.clone(),
                Caption::Tier => tier = txt.0.clone(),
                Caption::Status => status = txt.0.clone(),
                _ => {}
            }
        }
        assert_eq!(title, "КИЛЬ 01");
        assert_eq!(tier, "T1");
        assert_eq!(status, "Свободен · ожидает заказа");
        assert!(!status.contains("М "));

        // Verify factory rally button is visible and toggles rally_mode cleanly.
        let rally_btn = app
            .world_mut()
            .query::<(Entity, &Part)>()
            .iter(app.world())
            .find_map(|(e, p)| (*p == Part::Rally).then_some(e))
            .unwrap();
        assert_eq!(
            app.world().get::<Node>(rally_btn).unwrap().display,
            Display::Flex
        );

        let row = app
            .world_mut()
            .query::<(Entity, &construction::CatalogPart)>()
            .iter(app.world())
            .find_map(|(e, p)| matches!(p, construction::CatalogPart::Row).then_some(e))
            .unwrap();
        assert_eq!(app.world().get::<Node>(row).unwrap().display, Display::Flex);

        let slot0 = app
            .world_mut()
            .query::<(Entity, &construction::Action)>()
            .iter(app.world())
            .find_map(|(e, a)| (*a == construction::Action::Choose(0)).then_some(e))
            .unwrap();
        *app.world_mut().get_mut::<RelativeCursorPosition>(slot0).unwrap() =
            RelativeCursorPosition {
                cursor_over: true,
                normalized: Some(Vec2::splat(0.5)),
            };
        *app.world_mut().get_mut::<Interaction>(slot0).unwrap() = Interaction::Pressed;
        app.update();
        assert!(app.world().resource::<panel::Panel>().blocked);
        assert_eq!(
            app.world().resource::<Scene>().sim.production_queue(0),
            Some(vec![RangeUnitKind::Tank]),
        );
        app.update();
        let active_status = app
            .world_mut()
            .query::<(&Caption, &Text)>()
            .iter(app.world())
            .find_map(|(c, t)| (*c == Caption::Status).then_some(t.0.clone()))
            .unwrap();
        assert_eq!(active_status, "В производстве: Танк");
    }

    #[test]
    fn idle_combat_hud_refresh_does_not_dirty_layout_nodes() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [512, 128, 512];
        layout.gun = [64, 16, 64];
        layout.target = [400, 16, 400];
        layout.clear_min = [1, 1];
        layout.clear_max = [511, 511];
        layout.idle_enemies = true;
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [160, 16, 160],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [380, 16, 380],
                weapon: None,
            },
        ];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 128, 512],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 16, 512],
                material: 1,
            },
        ];
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.ready = None;
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.set_navigation_workers(1);
        sim.set_physics_workers(1);
        sim.start_battle().unwrap();
        let edit = Workshop::new(Some(layout), false);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<construction::Catalog>()
            .insert_resource(laboratory::Laboratory::new(false))
            .init_resource::<pilot::Pilot>()
            .insert_resource(Assets::<Image>::default())
            .insert_resource(workbench::ghost::Templates::default())
            .insert_resource(frontend::Menu::new(false))
            .init_resource::<Time>()
            .init_resource::<UiScale>()
            .init_resource::<State>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ui_snapshot::UiSnapshot>()
            .add_systems(
                PostUpdate,
                (
                    construction::refresh,
                    construction::responsive,
                    construction::sync_visibility,
                    construction::tooltip,
                    update,
                )
                    .chain(),
            );
        app.world_mut()
            .get_resource_or_init::<bevy::gizmos::config::GizmoConfigStore>()
            .insert(
                bevy::gizmos::config::GizmoConfig::default(),
                DefaultGizmoConfigGroup,
            );
        app.world_mut().resource_mut::<panel::Panel>().sandbox = false;
        app.world_mut().spawn(Window {
            resolution: (960, 540).into(),
            ..default()
        });
        let camera = app.world_mut().spawn(Camera2d).id();
        let mut fonts = Assets::<Font>::default();
        let mut images = Assets::<Image>::default();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
            &mut fonts,
            &mut images,
        );
        construction::build(&mut app.world_mut().commands(), camera, &TextFont::default());
        app.world_mut().flush();
        for (width, height, scale) in [(960, 540, 1.), (1920, 1080, 1.), (3840, 2160, 2.)] {
            app.world_mut()
                .query::<&mut Window>()
                .single_mut(app.world_mut())
                .unwrap()
                .resolution = (width, height).into();
            app.world_mut().resource_mut::<UiScale>().0 = scale;
            app.update();
            app.update();
            let mut ticks = Vec::new();
            for e in app
                .world_mut()
                .query_filtered::<Entity, With<Node>>()
                .iter(app.world())
            {
                let entity = app.world().entity(e);
                ticks.push((
                    e,
                    entity.get_ref::<Node>().unwrap().last_changed(),
                    entity.get_ref::<Text>().map(|v| v.last_changed()),
                    entity.get_ref::<ImageNode>().map(|v| v.last_changed()),
                ));
            }
            assert!(ticks.len() >= 40);
            for delta in [50, 0] {
                app.world_mut()
                    .resource_mut::<Time>()
                    .advance_by(std::time::Duration::from_millis(delta));
                app.update();
                for (e, node, text, image) in &ticks {
                    let entity = app.world().entity(*e);
                    assert_eq!(
                        entity.get_ref::<Node>().unwrap().last_changed(),
                        *node,
                        "idle Node at {width}x{height} on {e:?}"
                    );
                    assert_eq!(
                        entity.get_ref::<Text>().map(|v| v.last_changed()),
                        *text,
                        "idle Text on {e:?}"
                    );
                    assert_eq!(
                        entity.get_ref::<ImageNode>().map(|v| v.last_changed()),
                        *image,
                        "idle Image on {e:?}"
                    );
                }
            }
        }
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_bodies_keep_localized_russian_inspector_callsigns() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [512, 128, 512];
        layout.gun = [64, 16, 64];
        layout.target = [400, 16, 400];
        layout.clear_min = [1, 1];
        layout.clear_max = [511, 511];
        layout.idle_enemies = true;
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                allied: true,
                at: [160, 16, 160],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [360, 16, 360],
                weapon: None,
            },
        ];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 128, 512],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [512, 16, 512],
                material: 1,
            },
        ];
        layout.ready = None;
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        for (id, kind) in [(0, RangeUnitKind::KilFactoryT1), (1, RangeUnitKind::Tank)] {
            assert!(sim_core::blast::foundry::registered(kind));
            assert!(crate::unit_names::picture(&sim, id).is_some());
            assert!(crate::unit_names::custom_picture(&sim, id).is_none());
            assert_eq!(
                inspector_callsign(&sim, id, false),
                clean_callsign(kind, false)
            );
            assert_eq!(
                inspector_callsign(&sim, id, true),
                clean_callsign(kind, true)
            );
        }
        assert_eq!(inspector_callsign(&sim, 0, false), "КИЛЬ");
    }
}
