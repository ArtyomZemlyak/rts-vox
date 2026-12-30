//! Optical command deck: one baked backdrop, shared shell chrome, live native controls, no world work.
use super::*;
use panel::theme as tokens;
use bevy::asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::text::LetterSpacing;

const INK: Color = tokens::TEXT;
const DIM: Color = tokens::MUTED;
const FRAME: Color = tokens::OPTICAL.frame;
const LIGHT: Color = tokens::CYAN;
const NOTICE_INK: Color = tokens::AMBER;
const CLEAR: Color = Color::srgba(0.0, 0.0, 0.0, 0.0);

pub(super) const ITEMS: [(Action, &str, &str); 11] = [
    (Action::Resume, "ПРОДОЛЖИТЬ", "Вернуться к текущей сессии. Мир ждёт вашего приказа."),
    (Action::Start(Destination::Battle), "СХВАТКА", "Настройте сражение и начните бой с командиром."),
    (Action::Start(Destination::Range), "ПОЛИГОН", "Техника, оружие и готовые боевые испытания. Свободное управление."),
    (Action::Factions, "БОРЬБА ЗА ЖИЛЫ", "Выполните квоту руды или уничтожьте цель врага — командира или базу грибницы."),
    (Action::Start(Destination::Expedition), "МИССИЯ «ЯНТАРЬ»", "Прорвите оборону. Защитите краулер на пять минут бурения и верните редкий керн на базу."),
    (Action::Start(Destination::Laboratory), "ЛАБОРАТОРИЯ", "Материалы, физика и разрушения. Собирайте и записывайте свои эксперименты."),
    (Action::Settings, "НАСТРОЙКИ", "Интерфейс, эффекты отображения и параметры стенда симуляции."),
    (Action::Help, "КАК ИГРАТЬ", "Клавиши командования, производства, камеры и режимов."),
    (Action::Start(Destination::Spectate), "НАБЛЮДАТЬ / ИИ × ИИ", "Наблюдайте за боем двух армий под управлением ИИ."),
    (Action::Trials, "КОЛОНИЯ И ИСПЫТАНИЯ", "Рост мицелия, бой 3 × 3, железная дорога и геосканер."),
    (Action::Exit, "ВЫХОД", "Завершить работу и выйти из игры."),
];

type MenuEntry = (Action, &'static str, &'static str);
use Faction::{Aliens, Cybers, Mycelium, Terrans};

pub(super) const FACTIONS: [MenuEntry; 5] = [
    (Action::Rivals(Terrans), "ЗЕМЛЯНЕ", "Краулеры добывают руду. Гребни направляют часть сырья на строительство соседних узлов."),
    (Action::Rivals(Cybers), "КИБЕРЫ", "Автономные станции быстрее расширяют сеть. Защищайте энергоснабжение и пути дронов."),
    (Action::Rivals(Aliens), "ПРИШЕЛЬЦЫ", "Фабрикаторы питаются энергией подпространства. Отправьте краулер за редкой рудой."),
    (Action::Rivals(Mycelium), "ГРИБНИЦА", "Защитите базу. Квоту пополняет руда, доставленная в корень. Захватывайте вражескую технику."),
    (Action::Back, "НАЗАД", "Вернуться в главное меню."),
];

const fn duel(a: Faction, b: Faction) -> MenuEntry {
    let label = match b {
        Terrans => "ЗЕМЛЯНЕ",
        Cybers => "КИБЕРЫ",
        Aliens => "ПРИШЕЛЬЦЫ",
        Mycelium => "ГРИБНИЦА",
    };
    let location = if matches!(a, Mycelium) {
        "Живые жилы. Защитите базу. Доставьте квоту или уничтожьте командира врага."
    } else if matches!(b, Mycelium) {
        "Живые жилы. Защитите командира. Выполните квоту или уничтожьте базу грибницы."
    } else {
        "Полигон v2. Защитите командира. Выполните квоту или уничтожьте командира врага."
    };
    (Action::Start(Destination::Trial(Trial::Frontier(a, b))), label, location)
}
const BACK: MenuEntry = (Action::Back, "НАЗАД", "Сменить фракцию.");
const HUMAN_RIVALS: [MenuEntry; 4] = [duel(Terrans, Mycelium), duel(Terrans, Cybers), duel(Terrans, Aliens), BACK];
const CYBER_RIVALS: [MenuEntry; 4] = [duel(Cybers, Mycelium), duel(Cybers, Terrans), duel(Cybers, Aliens), BACK];
const ALIEN_RIVALS: [MenuEntry; 4] = [duel(Aliens, Mycelium), duel(Aliens, Terrans), duel(Aliens, Cybers), BACK];
const LOCAL_RIVALS: [MenuEntry; 4] = [duel(Mycelium, Terrans), duel(Mycelium, Cybers), duel(Mycelium, Aliens), BACK];

pub(super) fn rivals(faction: Faction) -> &'static [MenuEntry] {
    match faction {
        Terrans => &HUMAN_RIVALS,
        Cybers => &CYBER_RIVALS,
        Aliens => &ALIEN_RIVALS,
        Mycelium => &LOCAL_RIVALS,
    }
}

pub(super) const TRIALS: [(Action, &str, &str); 9] = [
    (Action::Start(Destination::Trial(Trial::Contacts)), "КОЛОНИЯ · 3 КОНТАКТА", "Наблюдайте за ростом сети и захватом машин. Ракурсы — Alt+1/2/3."),
    (Action::Start(Destination::Trial(Trial::Skirmish)), "КОЛОНИЯ · БОЙ 3 × 3", "Удержите рубеж у жилы под огнём батареи. Ракурсы — Alt+1/2/3."),
    (Action::Start(Destination::Trial(Trial::Growth(10))), "РОСТ · 10 ЖИЛ", "Найдите развилку подальше от корня. Alt+2 приближает ветвь, Alt+3 — жилу."),
    (Action::Start(Destination::Trial(Trial::Growth(3))), "РОСТ · 3 ЖИЛЫ", "Проследите, как три участка снабжают один корень. Пробел ставит рост на паузу."),
    (Action::Start(Destination::Trial(Trial::Growth(1))), "РОСТ · 1 ЖИЛА", "Посмотрите, как колония находит руду. Alt+3 приближает место добычи."),
    (Action::Start(Destination::Rail), "ЖЕЛЕЗНАЯ ДОРОГА", "Выберите состав и задайте маршрут правой кнопкой. J открывает строительство путей."),
    (Action::Start(Destination::Trial(Trial::Survey)), "ГЕОСКАНЕР", "На Рудничном узле нажмите H и поставьте сейсмомаяк левой кнопкой мыши."),
    (Action::Start(Destination::Range), "ПОЛИГОН", "Вернуться к свободному управлению на полигоне."),
    (Action::Back, "НАЗАД", "Вернуться в главное меню."),
];

#[derive(Component)]
pub(crate) struct SectorCaption;

pub(super) fn step_focus(index: usize, direction: i32, session: bool) -> usize {
    let first = usize::from(!session);
    let count = ITEMS.len() - first;
    first + ((index.max(first) - first) as i32 + direction).rem_euclid(count as i32) as usize
}

pub(super) struct DeckAssets {
    font: TextFont,
    pub(super) pixel: TextFont,
    pub(super) badge: TextFont,
    pub(super) maps: Handle<Image>,
    background: Handle<Image>,
    cross: Handle<Image>,
    arrow: Handle<Image>,
}
impl DeckAssets {
    pub(super) fn new(fonts: &mut Assets<Font>, images: &mut Assets<Image>) -> Self {
        let faces = tokens::Fonts::load(fonts);
        let background = images.add(Image::new(
            Extent3d { width: 1672, height: 941, depth_or_array_layers: 1 },
            TextureDimension::D2,
            include_bytes!("../../../../../data/ui/menu/perimeter.rgba").to_vec(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        ));
        let side = battle_maps::SIDE as u32;
        let maps = images.add(Image::new(
            Extent3d { width: side, height: side * battle_maps::FIELDS.len() as u32, depth_or_array_layers: 1 },
            TextureDimension::D2,
            include_bytes!("../../../../../data/ui/menu/battle-maps.rgba").to_vec(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        ));
        let icon = |bytes: &[u8]| {
            Image::new(
                Extent3d { width: 40, height: 40, depth_or_array_layers: 1 },
                TextureDimension::D2,
                bytes.to_vec(),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::RENDER_WORLD,
            )
        };
        let cross = images.add(icon(include_bytes!("../../../../../data/ui/icons/plus.rgba")));
        let arrow = images.add(icon(include_bytes!("../../../../../data/ui/icons/chevron-right.rgba")));
        Self {
            font: faces.optical,
            pixel: tokens::data_font(&faces.pixel),
            badge: faces.data,
            background,
            maps,
            cross,
            arrow,
        }
    }
}

#[derive(Component)]
pub struct Backdrop;
#[derive(Component)]
pub struct CrtBand;
#[derive(Component)]
pub struct SyncPulse;
#[derive(Component)]
pub struct ShellPart;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum SkinNode {
    BackdropFrame,
    BackdropImage,
    CrtBand,
    ShellHeader,
    ShellDivider,
    ShellFrame,
    ShellFooter,
}
#[derive(Component)]
pub struct ShellBrand;
#[derive(Component)]
pub struct ShellCrumb;
#[derive(Component)]
pub struct ShellSubhead;
#[derive(Component)]
pub struct ShellHint;
#[derive(Component)]
pub struct HomeRow(usize);
#[derive(Component)]
pub struct HomeLabel(usize);
#[derive(Component)]
pub struct HomeMarker(usize);
#[derive(Component)]
pub struct Description;
#[derive(Component)]
pub struct HomeArrow(usize);
#[derive(Component)]
pub(crate) struct ReadableInk(pub f32);

pub(super) fn preview_rect(index: usize) -> Rect {
    let edge = battle_maps::SIDE as f32;
    Rect::new(0., edge * index as f32, edge, edge * (index + 1) as f32)
}

pub fn readability(
    menu: Res<Menu>,
    scale: Res<UiScale>,
    mut fonts: Query<(&ReadableInk, &mut TextFont)>,
    windows: Query<&Window>,
    mut blocks: Query<(&super::ResponsivePage, &mut Node, Option<&mut ImageNode>)>,
    mut active: Local<bool>,
) {
    let shown = menu.shown();
    if !shown && !*active {
        return;
    }
    let compact=windows.single().is_ok_and(|w| w.width()/scale.0<1400. || w.height()/scale.0<760.);
    let floor = if shown { 12.0 / scale.0.max(0.1) } else { 0.0 };
    for (ReadableInk(base), mut font) in &mut fonts {
        let size = if compact && *base == 34. {28_f32.max(floor)} else {base.max(floor)};
        if font.font_size != FontSize::Px(size) {
            font.font_size = FontSize::Px(size);
        }
    }
    for (kind,mut node, image) in &mut blocks {
        let mut next=node.clone();
        next.flex_shrink=0.;
        match kind {
            super::ResponsivePage::Radar=>{next.width=px(if compact {232.}else{268.});next.padding=UiRect::all(px(if compact {8.}else{16.}));next.row_gap=px(if compact {6.}else{10.});},
            super::ResponsivePage::RadarFace => {
                let size = px(if compact { 142. } else { 220. });
                next.width = size;
                next.height = size;
                if let Some(mut img) = image {
                    let rect = Some(preview_rect(menu.battle_setup.map));
                    if img.rect != rect { img.rect = rect; }
                }
            }
            super::ResponsivePage::Spawn(second) => {
                let [x,z] = menu.battle_setup.field().starts[usize::from(*second)];
                let side = if compact { 140. } else { 218. };
                // Place the dot at the actual spawn, with its label towards the centre.
                let offset = px(side * (if *second { 10000-x } else { x }) as f32 / 10000. - 11.5);
                next.left = if *second {Val::Auto} else {offset};
                next.right = if *second {offset} else {Val::Auto};
                next.top = px(side * z as f32 / 10000. - 11.);
            }
            super::ResponsivePage::Side=>{next.padding=UiRect::all(px(if compact {8.}else{20.}));next.row_gap=px(if compact {6.}else{10.});},
            super::ResponsivePage::OptionRow=>{next.min_height=px(if compact {40.}else{48.});next.padding=UiRect::vertical(px(if compact {4.}else{6.}));},
            super::ResponsivePage::Columns=>{next.column_gap=px(if compact {10.}else{18.});},
            super::ResponsivePage::HelpColumns=>{next.flex_direction=if compact {FlexDirection::Column}else{FlexDirection::Row};next.row_gap=px(14);},
        }
        if *node!=next{*node=next;}
    }
    *active = shown;
}

fn label(
    p: &mut ChildSpawnerCommands,
    f: &TextFont,
    value: &str,
    size: f32,
    spacing: f32,
    color: Color,
) -> Entity {
    p.spawn((
        ReadableInk(size),
        Text::new(value),
        TextFont { font_size: FontSize::Px(size), ..f.clone() },
        LetterSpacing::Px(spacing),
        TextColor(color),
        Pickable::IGNORE,
    ))
    .id()
}
fn positioned(left: f32, top: f32) -> Node {
    Node { position_type: PositionType::Absolute, left: px(left), top: px(top), ..default() }
}

pub(super) fn backdrop(p: &mut ChildSpawnerCommands, assets: &DeckAssets) {
    p.spawn((
        SkinNode::BackdropFrame,
        Node {
            position_type: PositionType::Absolute,
            left: px(42),
            right: px(42),
            top: px(170),
            bottom: px(70),
            overflow: Overflow::clip(),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((
            Backdrop,
            SkinNode::BackdropImage,
            ImageNode {
                image: assets.background.clone(),
                color: Color::srgb(0.68, 0.78, 0.82),
                ..default()
            },
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
            Pickable::IGNORE,
        ));
        p.spawn((
            SyncPulse,
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                width: px(260),
                top: px(8),
                height: px(tokens::HAIRLINE),
                ..default()
            },
            BackgroundColor(tokens::CYAN.with_alpha(0.0)),
            Pickable::IGNORE,
        ));
        // Local event insert; no constant scan/noise filter over the menu artwork.
        p.spawn((
            CrtBand,
            SkinNode::CrtBand,
            optical_ui::Finish::crt(),
            Node {
                position_type: PositionType::Absolute,
                right: px(16),
                top: px(16),
                width: px(360),
                height: px(48),
                ..default()
            },
            BackgroundColor(CLEAR),
            Pickable::IGNORE,
        ));
    });
}

/// Shared optical shell visible across all fullscreen frontend pages (`Home`, `BattleRoom`, `Help`, `Settings`).
pub(super) fn shell(p: &mut ChildSpawnerCommands, a: &DeckAssets) {
    let f = &a.font;
    // Outer framed viewport with 24px corner brackets, crosshairs, and vertical ruler ticks.
    p.spawn((
        ShellPart,
        SkinNode::ShellFrame,
        Node {
            position_type: PositionType::Absolute,
            left: px(42),
            right: px(42),
            top: px(170),
            bottom: px(70),
            border: UiRect::all(px(1)),
            ..default()
        },
        BorderColor::all(FRAME),
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        for (right, bottom) in [(false, false), (true, false), (false, true), (true, true)] {
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: if right { Val::Auto } else { px(-1.) },
                    right: if right { px(-1.) } else { Val::Auto },
                    top: if bottom { Val::Auto } else { px(-1.) },
                    bottom: if bottom { px(-1.) } else { Val::Auto },
                    width: px(24),
                    height: px(24),
                    border: UiRect {
                        left: px(if right { 0. } else { 2. }),
                        right: px(if right { 2. } else { 0. }),
                        top: px(if bottom { 0. } else { 2. }),
                        bottom: px(if bottom { 2. } else { 0. }),
                    },
                    ..default()
                },
                BorderColor::all(Color::srgba(0.48, 0.73, 0.77, 0.7)),
                Pickable::IGNORE,
            ));
            p.spawn((
                ImageNode {
                    image: a.cross.clone(),
                    color: Color::srgba(0.73, 0.84, 0.85, 0.6),
                    ..default()
                },
                Node {
                    position_type: PositionType::Absolute,
                    left: if right { Val::Auto } else { px(26.) },
                    right: if right { px(26.) } else { Val::Auto },
                    top: if bottom { Val::Auto } else { px(24.) },
                    bottom: if bottom { px(24.) } else { Val::Auto },
                    width: px(16),
                    height: px(16),
                    ..default()
                },
                Pickable::IGNORE,
            ));
        }
        for i in 0..14 {
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(49),
                    top: px(117. + i as f32 * 36.),
                    width: px(if i % 3 == 0 { 9. } else { 4. }),
                    height: px(1),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.43, 0.64, 0.69, 0.45)),
                Pickable::IGNORE,
            ));
        }
    });

    // Top-left brand masthead + section breadcrumbs.
    p.spawn((
        ShellPart,
        SkinNode::ShellHeader,
        Node {
            position_type: PositionType::Absolute,
            left: px(78),
            top: px(14),
            align_items: AlignItems::Center,
            column_gap: px(36),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        let brand = label(
            p,
            &TextFont { weight: FontWeight::EXTRA_LIGHT, ..f.clone() },
            "ПЕРИМЕТР",
            92.,
            24.,
            INK,
        );
        p.commands().entity(brand).insert(ShellBrand);
        p.spawn((
            SkinNode::ShellDivider,
            Node { height: px(86), width: px(1), ..default() },
            BackgroundColor(FRAME),
            Pickable::IGNORE,
        ));
        p.spawn((
            Node { flex_direction: FlexDirection::Column, row_gap: px(7), ..default() },
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            let crumb = label(p, f, "ГЛАВНОЕ МЕНЮ", 14., 3.0, tokens::LAVENDER);
            p.commands().entity(crumb).insert(ShellCrumb);
            let sub = label(p, f, "КОМАНДНЫЙ ПУНКТ", 28., 6.0, INK);
            p.commands().entity(sub).insert(ShellSubhead);
        });
    });

    // Shared bottom navigation & optical contour footer.
    p.spawn((
        ShellPart,
        SkinNode::ShellFooter,
        Node {
            position_type: PositionType::Absolute,
            left: px(80),
            bottom: px(23),
            right: px(80),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        let hint = label(p, f, "", 12., 1.5, DIM);
        p.commands().entity(hint).insert(ShellHint);
        label(p, f, "ПЕРИМЕТР  ·  ТАКТИЧЕСКОЕ КОМАНДОВАНИЕ", 12., 2.4, DIM);
    });
}

fn row(p: &mut ChildSpawnerCommands, a: &DeckAssets, index: usize, primary: bool) {
    let (action, name, _) = ITEMS[index];
    p.spawn((
        Button,
        action,
        HomeRow(index),
        ui_motion::Target::tab(7),
        Node {
            width: px(if primary { 560. } else { 420. }),
            height: px(if primary { 52. } else { 34. }),
            align_items: AlignItems::Center,
            padding: UiRect { left: px(48.), right: px(22.), ..default() },
            ..default()
        },
        BackgroundColor(CLEAR),
        BackgroundGradient::default(),
    ))
    .with_children(|p| {
        p.spawn((
            HomeMarker(index),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(6),
                bottom: px(6),
                width: px(3),
                ..default()
            },
            BackgroundColor(CLEAR),
            Pickable::IGNORE,
        ));
        p.spawn((
            HomeArrow(index),
            ImageNode { image: a.arrow.clone(), color: CLEAR, ..default() },
            Node {
                position_type: PositionType::Absolute,
                left: px(if primary { 15. } else { 17. }),
                width: px(if primary { 16. } else { 13. }),
                height: px(if primary { 16. } else { 13. }),
                ..default()
            },
            Pickable::IGNORE,
        ));
        let e = label(
            p,
            &TextFont { weight: FontWeight::NORMAL, ..a.font.clone() },
            name,
            if primary { 30. } else { 17. },
            if primary { 4.0 } else { 2.2 },
            INK,
        );
        p.commands().entity(e).insert(HomeLabel(index));
    });
}

pub(super) fn home(p: &mut ChildSpawnerCommands, a: &DeckAssets, fallback: &TextFont) {
    let f = &a.font;
    p.spawn((
        Part(Page::Home),
        tokens::Style::Crt,
        ui_motion::Target::panel(ui_motion::Role::Menu),
        Node {
            position_type: PositionType::Absolute,
            left: px(42),
            right: px(42),
            top: px(170),
            bottom: px(70),
            ..default()
        },
    ))
    .with_children(|p| {
        p.spawn((positioned(78., 24.), Pickable::IGNORE)).with_children(|p| {
            label(p, f, "ГЛАВНОЕ МЕНЮ", 28., 3., INK);
        });
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(110),
                top: px(82),
                padding: UiRect::left(px(32)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                row_gap: px(3),
                ..default()
            },
            BorderColor::all(tokens::CYAN.with_alpha(0.72)),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            label(p, f, "ОПЕРАЦИОННЫЙ РАЙОН", 13., 3.2, tokens::LAVENDER);
            label(p, &TextFont { weight: FontWeight::EXTRA_LIGHT, ..f.clone() }, "С–07", 54., 8., INK);
            let caption = label(p, f, "ЛЕСНОЙ ПОЛИГОН  /  СЕКТОР ДОСТУПЕН", 13., 2.2, DIM);
            p.commands().entity(caption).insert(SectorCaption);
        });
        p.spawn(Node {
            position_type: PositionType::Absolute,
            left: px(112),
            top: px(208),
            flex_direction: FlexDirection::Column,
            row_gap: px(3),
            ..default()
        })
        .with_children(|p| {
            for i in 0..5 {
                row(p, a, i, true);
            }
            p.spawn((
                Node {
                    width: px(360),
                    height: px(1),
                    margin: UiRect { left: px(24), right: px(0), top: px(8), bottom: px(6) },
                    ..default()
                },
                BackgroundColor(FRAME),
                Pickable::IGNORE,
            ));
            for i in 5..ITEMS.len() {
                row(p, a, i, false);
            }
            p.spawn((
                Node {
                    margin: UiRect { left: px(48), top: px(12), ..default() },
                    max_width: px(590),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                let e = label(p, f, "", 16.5, 0.8, DIM);
                p.commands().entity(e).insert(Description);
            });
        });
        p.spawn((
            Notice,
            ReadableInk(15.),
            Text::new(""),
            TextFont { font_size: FontSize::Px(15.), ..fallback.clone() },
            TextColor(NOTICE_INK),
            Node {
                position_type: PositionType::Absolute,
                left: px(160),
                bottom: px(72),
                max_width: px(680),
                ..default()
            },
            Pickable::IGNORE,
        ));

    });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync(
    menu: Res<Menu>,
    scale: Res<UiScale>,
    windows: Query<&Window>,
    mut skin_nodes: Query<(&SkinNode, &mut Node), Without<HomeRow>>,
    mut brand: Query<(&mut ReadableInk, &mut TextFont, &mut LetterSpacing), With<ShellBrand>>,
    mut shell_texts: Query<
        (
            Has<SectorCaption>,
            Has<Description>,
            Has<ShellCrumb>,
            Has<ShellSubhead>,
            Has<ShellHint>,
            &mut Text,
            Option<&mut ReadableInk>,
            Option<&mut TextColor>,
        ),
        (
            Or<(With<SectorCaption>, With<Description>, With<ShellCrumb>, With<ShellSubhead>, With<ShellHint>)>,
            Without<ShellBrand>,
            Without<HomeLabel>,
        ),
    >,
    mut rows: Query<
        (
            &HomeRow,
            &mut Action,
            &Interaction,
            &mut Node,
            &mut BackgroundColor,
            &mut BackgroundGradient,
            &mut ui_motion::Target,
        ),
        (Without<HomeMarker>, Without<SyncPulse>),
    >,
    mut markers: Query<(&HomeMarker, &mut BackgroundColor), (Without<HomeRow>, Without<SyncPulse>)>,
    mut arrows: Query<(&HomeArrow, &mut ImageNode)>,
    mut labels: Query<(&HomeLabel, &mut TextColor, &mut Text), Without<ShellBrand>>,
    time: Res<Time>,
    mut focus: Local<[f32; ITEMS.len()]>,
    mut pulses: Query<&mut BackgroundColor, (With<SyncPulse>, Without<HomeRow>, Without<HomeMarker>)>,
    mut transition: Local<(Option<Page>, bool, f32)>,
    effects: Option<Res<ui_motion::Settings>>,
) {
    if !menu.shown() {
        transition.1 = false;
        return;
    }
    let changed = !transition.1 || transition.0 != Some(menu.page);
    transition.2 = if changed { 0. } else { transition.2 + time.delta_secs().min(0.1) };
    transition.0 = Some(menu.page);
    transition.1 = true;
    let reveal = (1. - transition.2 / tokens::TRANSITION_SECONDS).clamp(0., 1.);
    for mut color in &mut pulses {
        color.0 = tokens::CYAN.with_alpha(reveal * 0.52 * effects.as_ref().map_or(1., |e| e.strength()));
    }

    let viewport = windows
        .single()
        .map_or(Vec2::new(1920., 1080.), |w| Vec2::new(w.width(), w.height()))
        / scale.0;
    let compact = viewport.y < 760.0;
    let is_home = menu.page == Page::Home;

    let frame_h = if compact { 20.0 } else { 42.0 };
    let frame_top = if compact { 62.0 } else { 170.0 };
    let frame_bottom = if compact { 34.0 } else { 70.0 };
    let framed = Vec2::new(
        (viewport.x - frame_h * 2.0).max(1.),
        (viewport.y - frame_top - frame_bottom).max(1.),
    );
    let width = framed.x.max(framed.y * 1672. / 941.);
    let height = width * 941. / 1672.;

    for (kind, mut n) in &mut skin_nodes {
        match kind {
            SkinNode::BackdropFrame | SkinNode::ShellFrame => {
                n.left = px(frame_h);
                n.right = px(frame_h);
                n.top = px(frame_top);
                n.bottom = px(frame_bottom);
            }
            SkinNode::BackdropImage => {
                n.width = px(width);
                n.height = px(height);
                n.left = px((framed.x - width) * 0.5);
                n.top = px((framed.y - height) * 0.5);
            }
            SkinNode::CrtBand => {
                n.top = px(16);
            }
            SkinNode::ShellHeader => {
                n.left = px(if compact { 32.0 } else { 78.0 });
                n.top = px(if compact {
                    10.0
                } else if is_home {
                    14.0
                } else {
                    38.0
                });
                n.column_gap = px(if compact { 18.0 } else if is_home { 36.0 } else { 28.0 });
            }
            SkinNode::ShellDivider => {
                n.height = px(if compact { 32.0 } else if is_home { 86.0 } else { 52.0 });
            }
            SkinNode::ShellFooter => {
                n.left = px(if compact { 32.0 } else { 80.0 });
                n.right = px(if compact { 32.0 } else { 80.0 });
                n.bottom = px(if compact { 10.0 } else { 23.0 });
            }
        }
    }

    let brand_size = if compact {
        32.0
    } else if is_home {
        92.0
    } else {
        60.0
    };
    let brand_spacing = if compact {
        6.0
    } else if is_home {
        24.0
    } else {
        14.0
    };
    for (mut ink, mut font, mut spacing) in &mut brand {
        if ink.0 != brand_size {
            ink.0 = brand_size;
            font.font_size = FontSize::Px(brand_size);
        }
        if *spacing != LetterSpacing::Px(brand_spacing) {
            *spacing = LetterSpacing::Px(brand_spacing);
        }
    }

    let (crumb_str, sub_str, sub_size, sub_color) = match menu.page {
        Page::Home => ("ГЛАВНОЕ МЕНЮ", "КОМАНДНЫЙ ПУНКТ", 28.0, INK),
        Page::BattleRoom => (
            "ГЛАВНОЕ МЕНЮ  /  НАСТРОЙКА СРАЖЕНИЯ",
            "КОМАНДНЫЙ БОЙ  ·  1 НА 1",
            13.0,
            DIM,
        ),
        Page::Help => (
            "ГЛАВНОЕ МЕНЮ  /  СПРАВКА",
            "УПРАВЛЕНИЕ, ПРОИЗВОДСТВО И КАМЕРА",
            13.0,
            DIM,
        ),
        Page::Settings => (
            "ГЛАВНОЕ МЕНЮ  /  НАСТРОЙКИ",
            "ИНТЕРФЕЙС И СТЕНД СИМУЛЯЦИИ",
            13.0,
            DIM,
        ),
        Page::Session => ("", "", 13.0, DIM),
    };
    let sub_size = if compact { 12.0 } else { sub_size };
    let items = menu.items();
    for (caption, is_desc, is_crumb, is_sub, is_hint, mut text, ink, color) in &mut shell_texts {
        if caption {
            let next = match menu.list {
                HomeList::Main => "ЛЕСНОЙ ПОЛИГОН  /  СЕКТОР ДОСТУПЕН",
                HomeList::Trials => "ПОЛЕВЫЕ ИСПЫТАНИЯ  /  ВЫБОР СЦЕНЫ",
                HomeList::Factions => "БОРЬБА ЗА ЖИЛЫ  /  ВАША ФРАКЦИЯ",
                HomeList::Rivals(Terrans) => "ВЫ — ЗЕМЛЯНЕ  /  ВЫБОР СОПЕРНИКА",
                HomeList::Rivals(Cybers) => "ВЫ — КИБЕРЫ  /  ВЫБОР СОПЕРНИКА",
                HomeList::Rivals(Aliens) => "ВЫ — ПРИШЕЛЬЦЫ  /  ВЫБОР СОПЕРНИКА",
                HomeList::Rivals(Mycelium) => "ВЫ — ГРИБНИЦА  /  ВЫБОР СОПЕРНИКА",
            };
            if text.0 != next { text.0 = next.into(); }
        } else if is_desc {
            let next = if menu.notice.is_empty() { items[menu.focus].2 } else { "" };
            if text.0 != next {
                text.0 = next.into();
            }
        } else if is_hint {
            let hint = match menu.page {
                Page::Home if menu.list == HomeList::Factions => "СТРЕЛКИ — ВЫБОР   ·   ENTER — СОПЕРНИК   ·   ESC — НАЗАД",
                Page::Home if menu.list != HomeList::Main => "СТРЕЛКИ — ВЫБОР   ·   ENTER — ЗАПУСК   ·   ESC — НАЗАД",
                Page::Home if menu.has_session => "СТРЕЛКИ — ВЫБОР   ·   ENTER — ОТКРЫТЬ   ·   F10 — В ИГРУ",
                Page::Home => "СТРЕЛКИ — ВЫБОР   ·   ENTER — ОТКРЫТЬ",
                Page::BattleRoom => "ESC — НАЗАД   ·   ENTER — НАЧАТЬ БОЙ",
                Page::Help => "КОЛЕСО — ПРОКРУТКА   ·   ESC — НАЗАД",
                Page::Settings => "ESC — НАЗАД",
                Page::Session => "",
            };
            if text.0 != hint { text.0 = hint.into(); }
        } else if is_crumb {
            if text.0 != crumb_str {
                text.0 = crumb_str.into();
            }
        } else if is_sub {
            if text.0 != sub_str {
                text.0 = sub_str.into();
            }
            if let Some(mut ink) = ink {
                ink.0 = sub_size;
            }
            if let Some(mut color) = color {
                color.0 = sub_color;
            }
        }
    }

    let first_enabled = menu.has_session || menu.list != HomeList::Main;
    for (row, mut action, interaction, mut node, mut color, mut gradient, mut motion) in &mut rows {
        let item = items.get(row.0);
        if let Some(&(next, _, _)) = item {
            if *action != next { *action = next; }
        }
        let visible = item.is_some() && (row.0 > 0 || first_enabled);
        let want_display = if visible { Display::Flex } else { Display::None };
        if node.display != want_display {
            node.display = want_display;
        }
        let selected = row.0 == menu.focus && visible;
        motion.active = Some(selected);
        let old = focus[row.0];
        let target = if selected { 1. } else { 0. };
        let value = old + (target - old) * (time.delta_secs().min(0.1) / tokens::HOVER_SECONDS).min(1.);
        focus[row.0] = if (value - target).abs() < 0.002 { target } else { value };
        color.0 = if selected && *interaction == Interaction::Pressed {
            tokens::CYAN.with_alpha(0.14)
        } else {
            CLEAR
        };
        if focus[row.0] > 0. && (gradient.0.is_empty() || (old - focus[row.0]).abs() > 0.001) {
            *gradient = BackgroundGradient::from(LinearGradient {
                angle: std::f32::consts::FRAC_PI_2,
                stops: vec![
                    ColorStop::percent(tokens::CYAN.with_alpha(0.20 * focus[row.0]), 0.),
                    ColorStop::percent(tokens::CYAN.with_alpha(0.020 * focus[row.0]), 48.),
                    ColorStop::percent(CLEAR, 100.),
                ],
                ..default()
            });
        } else if focus[row.0] == 0. && !gradient.0.is_empty() {
            gradient.0.clear();
        }
    }
    for (marker, mut color) in &mut markers {
        color.0 = if marker.0 == menu.focus && (marker.0 > 0 || first_enabled) {
            LIGHT
        } else {
            CLEAR
        };
    }
    for (arrow, mut image) in &mut arrows {
        image.color = if arrow.0 == menu.focus && (arrow.0 > 0 || first_enabled) {
            LIGHT
        } else {
            CLEAR
        };
    }
    for (label, mut color, mut text) in &mut labels {
        if let Some(&(_, name, _)) = items.get(label.0) {
            if text.0 != name { text.0 = name.into(); }
        }
        color.0 = if label.0 == 0 && !first_enabled {
            Color::srgb(0.25, 0.34, 0.38)
        } else if label.0 == menu.focus {
            Color::WHITE
        } else {
            INK
        };
    }
}

#[test]
fn frontier_descriptions_name_each_sides_real_objective_in_all_twelve_matchups() {
    use modding::range::RangeUnitKind as Kind;
    let mut count = 0;
    for player in [Terrans, Cybers, Aliens, Mycelium] {
        for &(action, _, description) in rivals(player) {
            let Action::Start(Destination::Trial(Trial::Frontier(own, rival))) = action else {
                continue;
            };
            assert_eq!(own, player);
            assert_ne!(own, rival);
            let defend = match own.objective_unit() {
                Kind::Base => "Защитите базу",
                Kind::Commander => "Защитите командира",
                kind => panic!("missing objective description for {kind:?}"),
            };
            let attack = match rival.objective_unit() {
                Kind::Base => "уничтожьте базу грибницы",
                Kind::Commander => "уничтожьте командира врага",
                kind => panic!("missing objective description for {kind:?}"),
            };
            assert!(description.contains(defend) && description.contains(attack));
            assert!(description.contains("квоту"));
            count += 1;
        }
    }
    assert_eq!(count, 12);
}
