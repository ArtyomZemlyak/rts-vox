//! Docked editor chrome. Fixed reusable card/scene slots avoid rebuilding UI on hover.
use super::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use modding::laboratory::catalog::{Category, Element};

pub struct State {
    pub tab: u8,
    pub editing: Option<(u8, String, bool)>,
    pub edit_error: Option<String>,
    pub event: Option<usize>,
    pub parameter_details: bool,
    pub toolbar_page: i64,
    pub category: u8,
    pub page: usize,
    pub grid: bool,
    pub help: bool,
    scale: Option<f32>,
    pub capture_at: Option<[i32; 3]>,
    ready_frames: u8,
    pub viewport_ready: u8,
    pub scenario_input: usize,
    pub device: usize,
    per_page: usize,
}
impl Default for State {
    fn default() -> Self {
        Self {
            tab: 0,
            editing: None,
            edit_error: None,
            event: None,
            parameter_details: false,
            toolbar_page: 0,
            category: 0,
            page: 0,
            grid: false,
            help: false,
            scale: None,
            capture_at: None,
            ready_frames: 0,
            viewport_ready: 0,
            scenario_input: 0,
            device: 0,
            per_page: 8,
        }
    }
}
#[derive(Component)]
pub struct Inspector(u8);
#[derive(Component)]
pub struct Help;
#[derive(Component)]
pub struct Card(usize);
#[derive(Component)]
pub struct CardImage(usize);
#[derive(Component)]
pub struct CardName(usize);
#[derive(Component)]
pub struct Object(usize);
#[derive(Component)]
pub struct ObjectName(usize);
#[derive(Component)]
pub struct ControlText(LabAction);
#[derive(Component)]
pub struct Icon(&'static str);
// Responsive service islands keep native-size text at small viewports.
#[derive(Component,Clone,Copy)]
pub(crate) struct Dock(pub u8);
pub(crate) const WATCH_DOCK: u8 = 12;
pub(super) const WATCH_BOTTOM: f32 = 10.;

#[derive(Component)]
pub(crate) struct WatchDock;

#[derive(Component)]
pub(crate) struct WatchButton;

#[derive(Component)]
pub(crate) struct AttemptTick(pub usize);

#[derive(Component)]
pub(crate) enum WatchReadout {
    TacticChoices,
    Walker,
    SupportLegend,
}

#[derive(Component)]
pub(crate) struct OptionalWatchAction(pub training::WatchAction);
#[derive(Component)]
pub(crate) struct CompactStrip;
#[derive(Component)]
pub(crate) struct ToolbarTool(usize);
#[derive(Component)]
pub(crate) struct ToolbarPageLabel;
#[derive(Component)]
pub(crate) struct ClearLabel;
#[derive(Component)]
pub(crate) struct LibraryHeader;
#[derive(Component)]
pub(crate) struct CardRow;
#[derive(Component)]
pub(crate) struct InspectorGroup(u8);
#[derive(Component)]
pub(crate) struct GroupChoice(pub u8);

pub(crate) fn inspector_group(tab: u8) -> u8 {
    match tab { 9 | 10 | 24 | 25 => 1, 14 | 16 | 17 | 21 | 30 => 2, 3 | 31 | battle_ai::TAB | battle_ai::DECISIONS => 3, _ => 0 }
}

pub(crate) fn responsive(lab:Res<Laboratory>,windows:Query<&Window>,scale:Res<UiScale>,
    mut clear_label: Query<&mut Text, (With<ClearLabel>, Without<ToolbarPageLabel>)>,
    mut last_page: Local<Option<(usize, usize)>>,
    mut page_labels: Query<&mut Text, With<ToolbarPageLabel>>,
    mut tools: Query<(&ToolbarTool, &mut Node), Without<Dock>>,
    mut nodes:Query<(Entity,&mut Node,Option<&Dock>,Has<LibraryHeader>,Has<CompactStrip>,Has<CardRow>,Option<&Card>,Option<&InspectorGroup>),
        (Without<ToolbarTool>,Or<(With<Dock>,With<LibraryHeader>,With<CompactStrip>,With<CardRow>,With<Card>,With<InspectorGroup>)>)>,
    mut layout_key: Local<Option<(bool, bool, bool, u8, bool, bool)>>,
    mut original:Local<std::collections::BTreeMap<Entity,Node>>) {
    if !lab.active(){ *layout_key = None; return; }let Ok(w)=windows.single()else{return;};
    let compact=w.width()/scale.0<1400. || w.height()/scale.0<780.;
    let tools_per_page = if compact { 1 } else { 3 };
    let tool_count = tools.iter().count();
    let pages = tool_count.saturating_sub(3).div_ceil(tools_per_page).max(1);
    let page = lab.ui.toolbar_page.rem_euclid(pages as i64) as usize;
    if *last_page != Some((page, pages)) {
        *last_page = Some((page, pages));
        for mut label in &mut page_labels {
            let caption = format!("{} / {} ›", page + 1, pages);
            if label.0 != caption { label.0 = caption; }
        }
    }
    for (tool, mut node) in &mut tools {
        let display = if tool.0 < 3 || (tool.0 - 3) / tools_per_page == page { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let empty_scene=lab.constructor.placed.is_empty() && !lab.constructor.creating() && !lab.constructor.can_return();
    let clear = if empty_scene && lab.constructor.experiment.is_none() && lab.constructor.stand
        && lab.constructor.workspace.sources.is_empty() {
        "Убрать стенд"
    } else {
        "Очистить сцену"
    };
    for mut label in &mut clear_label {
        if label.0 != clear { label.0 = clear.into(); }
    }
    let empty_inspector = !compact && empty_scene && lab.ui.tab == 0
        && lab.constructor.mode == constructor::Mode::Select && !lab.tools.live;
    let comparison = battle_ai::active(&lab);
    let decisions = comparison && lab.ui.tab == battle_ai::DECISIONS;
    let key = (compact, empty_scene, empty_inspector, inspector_group(lab.ui.tab), comparison, decisions);
    if *layout_key == Some(key) { return; }
    *layout_key = Some(key);
    for (e,mut node,dock,library,strip,row,card,group) in &mut nodes {
        let base=original.entry(e).or_insert_with(||node.clone());let mut next=base.clone();next.display=node.display;
        if let Some(group) = group { next.display = if group.0 == key.3 { Display::Flex } else { Display::None }; }
        if let Some(Dock(4))=dock {
            if empty_scene {
                next.bottom=Val::Auto;
                next.max_height=px(if compact {184.}else{196.});
            }
        }
        if matches!(dock, Some(Dock(5))) && empty_inspector {
            next.max_height = px(420);
        }
        if matches!(dock, Some(Dock(6))) && decisions {
            next.right = px(354);
        }
        if compact {
            if let Some(Dock(id))=dock {
                next.overflow=Overflow{x:OverflowAxis::Clip,y:OverflowAxis::Scroll};
                match id {
                    0=>{next.width=px(250);next.height=px(60);next.flex_wrap=FlexWrap::Wrap;next.row_gap=px(4);},
                    1=>{next.width=px(if comparison {416.}else{380.});next.height=px(60);},
                    2=>{next.width=px(260);next.height=px(138);next.padding=UiRect::all(px(5));},
                    // Put the tool row directly above the library, across its full width.
                    3=>{next.left=px(12);next.right=px(284);next.bottom=px(178);next.height=px(50);},
                    4=>{
                        next.width=px(200);next.top=px(82);
                        if empty_scene {next.bottom=Val::Auto;next.max_height=px(184.);}
                        else {next.bottom=px(236);}
                    },
                    5=>{next.width=px(260);next.top=px(82);next.bottom=px(152);next.overflow=Overflow::clip();next.row_gap=px(6);
                        if decisions { next.padding=UiRect::axes(px(12),px(8)); }},
                    6=>{next.left=px(274);next.right=px(if decisions {284.}else if comparison {440.}else{404.});next.max_width=Val::Auto;next.height=px(68);next.padding=UiRect::axes(px(8),px(4));},
                    8=>{next.right=px(284);next.height=px(164);next.overflow=Overflow::clip();},
                    9=>{next.overflow=Overflow::clip();},
                    10=>{next.right=px(284);next.overflow=Overflow::clip();},
                    11=>{next.width=px(260);next.overflow=Overflow::clip();},
                    _=>{}
                }
            }
            if library{next.height=px(82);next.overflow=Overflow{x:OverflowAxis::Clip,y:OverflowAxis::Scroll};}
            if strip{next.max_height=px(112);next.overflow=Overflow{x:OverflowAxis::Clip,y:OverflowAxis::Scroll};next.flex_shrink=0.;}
            if row||card.is_some(){next.height=px(76);next.flex_shrink=0.;}
        }
        if *node!=next{*node=next;}
    }
}
#[derive(Resource, Default)]
pub struct Pictures {
    icons: Vec<(&'static str, Handle<Image>)>,
    assets: Vec<(Element, Handle<Image>)>,
    scenarios: Vec<(usize, Handle<Image>)>,
    event_icons: Vec<(&'static str, Handle<Image>)>,
}
const SLOTS: usize = 16;
const CATEGORIES: [&str; 11] = [
    "Все",
    "Блоки",
    "Постройки",
    "Юниты",
    "Природа",
    "Щиты",
    "Мои элементы",
    "Воздействия",
    "Сценарии",
    "Проходимость",
    "Бои ИИ",
];
fn category(e: &Element) -> u8 {
    match e.category {
        Category::Block => 1,
        Category::Structure => 2,
        Category::Unit => 3,
        Category::Vegetation => 4,
        Category::Shield => 5,
        Category::Custom => 6,
    }
}
fn filtered(lab: &Laboratory) -> Vec<usize> {
    if lab.ui.category == 7 {
        return (0..lab.events.len()).collect();
    }
    if matches!(lab.ui.category, 8 | locomotion::CATEGORY_TRAVERSAL | battle_ai::CATEGORY) {
        return lab
            .experiments
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let category = if battle_ai::is_scenario(&e.plan) {
                    battle_ai::CATEGORY
                } else if locomotion::is_traversal_experiment(&e.id) {
                    locomotion::CATEGORY_TRAVERSAL
                } else {
                    8
                };
                lab.ui.category == category
            })
            .map(|(i, _)| i)
            .collect();
    }
    lab.constructor
        .catalog
        .iter()
        .enumerate()
        .filter(|(_, e)| lab.ui.category == 0 || category(e) == lab.ui.category)
        .map(|(i, _)| i)
        .collect()
}
fn font(base: &TextFont, size: f32) -> TextFont {
    TextFont {
        font_size: FontSize::Px(size),
        ..base.clone()
    }
}
fn caption(p: &mut ChildSpawnerCommands, f: &TextFont, text: &str) {
    p.spawn((Text::new(text), font(f, 14.0), TextColor(theme::MUTED)));
}
fn heading(p: &mut ChildSpawnerCommands, f: &TextFont, text: &str) {
    p.spawn((
        Text::new(text.to_uppercase()),
        font(f, 16.0),
        bevy::text::LetterSpacing::Px(1.2),
        TextColor(theme::TEXT),
        Node {
            margin: UiRect::top(px(5)),
            ..default()
        },
    ));
}
pub(super) fn icon(p: &mut ChildSpawnerCommands, name: &'static str) {
    p.spawn((
        Icon(name),
        Pickable::IGNORE,
        ImageNode::default(),
        Node {
            width: px(19),
            height: px(19),
            flex_shrink: 0.0,
            ..default()
        },
    ));
}
// Roles share the optical palette, while primary and destructive actions remain distinct.
pub(super) fn action_ink(action: LabAction) -> Option<Color> {
    match action {
        LabAction::Fire | LabAction::Create | LabAction::AiPlay => Some(panel::theme::CYAN),
        LabAction::AiFocus(side) | LabAction::AiActor(side, _) => Some(battle_ai::COLORS[side]),
        LabAction::AiChange(_) => Some(battle_ai::CHANGE_INK),
        LabAction::Clear => Some(panel::theme::DANGER_TEXT),
        LabAction::Reset => Some(panel::theme::AMBER),
        _ => None,
    }
}

pub(super) fn control(
    p: &mut ChildSpawnerCommands,
    f: &TextFont,
    name: &str,
    image: &'static str,
    a: LabAction,
) -> Entity {
    p.spawn((
        Button,
        a,
        Node {
            min_height: px(37),
            flex_shrink: 0.0,
            padding: UiRect::axes(px(9), px(7)),
            column_gap: px(7),
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(2)),
            border_radius: BorderRadius::ZERO,
            ..default()
        },
        BackgroundColor(theme::BUTTON),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        if !image.is_empty() && !matches!(a, LabAction::Category(_)) { icon(p, image); }
        let mut text = p.spawn((
            ControlText(a),
            Text::new(name),
            f.clone(),
            TextColor(theme::TEXT),
        ));
        if a == LabAction::Clear { text.insert(ClearLabel); }
        if a == LabAction::ToolbarPage(1) { text.insert(ToolbarPageLabel); }
        if a == LabAction::Pause {
            text.insert(parameters::Info::Pause);
        }
        if a == LabAction::AiPlay {
            text.insert(Label(41));
        }
    }).id()
}
fn controls(p: &mut ChildSpawnerCommands, f: &TextFont, items: &[(&str, &'static str, LabAction)]) {
    p.spawn((panel::HitIsland,bevy::ui::RelativeCursorPosition::default(),Node {
        padding:UiRect::all(px(6)),flex_shrink:0.0,
        column_gap: px(6),
        row_gap: px(6),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    }))
    .with_children(|p| {
        for &(name, image, a) in items {
            control(p, f, name, image, a);
        }
    });
}
pub(super) fn ai_controls(p: &mut ChildSpawnerCommands, f: &TextFont, items: &[(&str, LabAction)]) {
    p.spawn(Node { column_gap: px(2), ..default() })
        .with_children(|p| {
            for &(name, action) in items {
                let id = control(p, f, name, "", action);
                p.commands().entity(id).insert(Node {
                    min_height: px(26),
                    min_width: px(24),
                    flex_shrink: 0.0,
                    padding: UiRect::axes(px(3), px(3)),
                    align_items: AlignItems::Center,
                    border: UiRect::bottom(px(2)),
                    ..default()
                });
            }
        });
}
fn inspector_tabs(p: &mut ChildSpawnerCommands, f: &TextFont, items: &[(&str, &'static str, u8)]) {
    p.spawn((
        panel::HitIsland,
        bevy::ui::RelativeCursorPosition::default(),
        Node {
            width: percent(100),
            padding: UiRect::all(px(4)),
            flex_wrap: FlexWrap::Wrap,
            flex_shrink: 0.,
            row_gap: px(2),
            column_gap: px(2),
            ..default()
        },
    ))
    .with_children(|p| {
        for &(name, _image, tab) in items {
            let a = LabAction::Tab(tab);
            p.spawn((
                Button,
                a,
                Node {
                    width: percent(24),
                    min_width: px(0),
                    min_height: px(30),
                    flex_shrink: 0.0,
                    padding: UiRect::axes(px(3), px(4)),
                    column_gap: px(8),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(theme::BUTTON),
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|row| {
                row.spawn((
                    ControlText(a),
                    Text::new(name),
                    font(f, 12.0),
                    TextColor(theme::TEXT),
                    Pickable::IGNORE,
                ));
            });
        }
    });
}
fn panel_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        padding: UiRect::all(px(12)),
        row_gap: px(10),
        flex_direction: FlexDirection::Column,
        border: UiRect::top(px(1)),
        border_radius: BorderRadius::ZERO,
        display: Display::None,
        ..default()
    }
}

fn section(p: &mut ChildSpawnerCommands, id: u8, children: impl FnOnce(&mut ChildSpawnerCommands)) {
    p.spawn((
        Inspector(id),
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            ..default()
        },
    ))
    .with_children(children);
}

fn editing(lab: &Laboratory) -> Option<&Element> {
    let c = &lab.constructor;
    (!matches!(
        c.mode,
        constructor::Mode::Place
            | constructor::Mode::Part
            | constructor::Mode::Drill
            | constructor::Mode::Crawler
            | constructor::Mode::Collector
    ))
    .then(|| c.selected.and_then(|i| c.placed.get(i)).map(|p| &p.element))
    .flatten()
}
fn single_block(lab: &Laboratory) -> bool {
    editing(lab).is_some_and(|e| e.blocks.len() == 1 && e.units.is_empty() && e.shields.is_empty())
}
fn section_visible(lab: &Laboratory, id: u8) -> bool {
    match id {
        0..=3 | 9 | 10 | 14 | 16 | 17 | 21 | 24 | 25 | 30 | 31 | 32 => lab.ui.tab == id,
        battle_ai::TAB | battle_ai::DECISIONS => lab.ui.tab == id && battle_ai::active(lab),
        35 => battle_ai::active(lab),
        36 => lab.ui.tab != battle_ai::DECISIONS,
        38 => battle_ai::active(lab) && lab.ui.tab == battle_ai::DECISIONS,
        4 => lab.constructor.creating(),
        5 => editing(lab).is_some(),
        6 => matches!(
            lab.constructor.mode,
            constructor::Mode::Place | constructor::Mode::Part
        ),
        7 => lab.constructor.mode == constructor::Mode::Part || single_block(lab),
        8 => enabled(lab, LabAction::Split),
        18 => lab.constructor.can_voxel_edit(),
        19 => !lab.constructor.voxel_editing() && !lab.tools.live,
        20 => lab.constructor.voxel_editing(),
        22 => lab.tools.live,
        23 => !lab.constructor.placed.is_empty() || lab.constructor.creating(),
        26 => scenario::has_actor(lab),
        27 => scenario::has_target(lab),
        28 => scenario::has_pilot(lab),
        29 => lab
            .constructor
            .workspace
            .devices
            .get(lab.ui.device)
            .is_some_and(|d| d.collector.is_some()),
        11 => lab.ui.parameter_details,
        12 => lab.ui.editing.is_some(),
        13 => lab.constructor.can_return(),
        _ => false,
    }
}

pub fn build(commands: &mut Commands, camera: Entity, base: &TextFont) {
    commands.init_resource::<Pictures>();
    let f = font(base, 14.0);
    let mut header=panel_node();
    header.left=px(12);header.top=px(10);header.width=px(340);header.height=px(58);
    header.flex_direction=FlexDirection::Row;header.align_items=AlignItems::Center;
    header.justify_content=JustifyContent::SpaceBetween;header.padding=UiRect::axes(px(12),px(8));
    header.column_gap=px(8);
    commands.spawn((root(header,camera),Dock(0),panel::ScrollPanel,ScrollPosition::default())).insert(BackgroundColor(panel::theme::PANEL_GLASS)).with_children(|p| {
        panel::theme::corners(p);
        p.spawn((Node{align_items:AlignItems::Center,column_gap:px(8),..default()},Pickable::IGNORE)).with_children(|p| {
            icon(p,"flask-conical");
            p.spawn((Label(44),Text::new("ЛАБОРАТОРИЯ"),font(&f,16.0),bevy::text::LetterSpacing::Px(1.4),TextColor(panel::theme::LAVENDER),Pickable::IGNORE));
        });
        p.spawn((Node{padding:UiRect::axes(px(8),px(3)),border:UiRect::left(px(1)),align_items:AlignItems::Center,..default()},
            BackgroundColor(theme::BUTTON),BorderColor::all(theme::FRAME),Pickable::IGNORE)).with_children(|p| {
            label(p,&font(&f,12.0),"",Some(14));
        });
    });
    let mut transport=panel_node();
    transport.right=px(12);transport.top=px(10);transport.width=px(440);
    transport.padding=UiRect::all(px(4));
    commands.spawn((root(transport,camera),Dock(1),panel::ScrollPanel,ScrollPosition::default())).insert(BackgroundColor(panel::theme::PANEL_GLASS)).with_children(|p| {
        p.spawn((panel::HitIsland,bevy::ui::RelativeCursorPosition::default(),Node {width:percent(100),column_gap:px(4),align_items:AlignItems::Center,justify_content:JustifyContent::SpaceBetween,..default()})).with_children(|p| {
            for (title,image,action) in [("Пуск · F","play",LabAction::Fire),("Пауза","pause",LabAction::Pause),("Тик","step-forward",LabAction::Step),("До решения","",LabAction::AiStepDecision),("Сброс","undo-2",LabAction::Reset)] {
                let e=control(p,&font(&f,14.),title,image,action);
                let ai_step = action == LabAction::AiStepDecision;
                p.commands().entity(e).insert(Node {display:if ai_step {Display::None}else{Display::Flex},min_height:px(37),flex_shrink:0.,padding:UiRect::axes(px(5),px(5)),column_gap:px(4),align_items:AlignItems::Center,border:UiRect::bottom(px(2)),..default()});
                if ai_step {
                    p.commands().entity(e).insert(Inspector(35));
                }
            }
        });
    });
    let mut auxiliary=panel_node();
    auxiliary.right=px(12);auxiliary.bottom=px(10);auxiliary.width=px(330);
    commands.spawn((root(auxiliary,camera),Dock(2),panel::ScrollPanel,ScrollPosition::default())).with_children(|p| {
        frontend::entry_styled(p,&f,panel::theme::Style::Service);
        p.spawn(Node{width:percent(100),flex_wrap:FlexWrap::Wrap,column_gap:px(3),row_gap:px(3),..default()}).with_children(|p| {
            for (title,image,action) in [("Опыты","flask-conical",LabAction::Experiments),
                ("Стенд","camera",LabAction::StandView),("Сохранить","save",LabAction::SaveScene),
                ("Открыть","folder-open",LabAction::LoadScene),("Помощь","circle-help",LabAction::Help),("Полигон","x",LabAction::Back),
                ("Обучение ML · F9","activity",LabAction::Training)] {
                let id=control(p,&font(&f,12.),title,image,action);
                p.commands().entity(id).insert(Node{width:percent(if action == LabAction::Training {100.} else {32.}),min_height:px(29),padding:UiRect::axes(px(2),px(3)),column_gap:px(3),align_items:AlignItems::Center,border:UiRect::bottom(px(2)),..default()});
            }
        });
    });
    let mut toolbar=panel_node();
    toolbar.left=px(262);toolbar.right=px(354);toolbar.bottom=px(230);
    toolbar.flex_direction=FlexDirection::Row;toolbar.flex_wrap=FlexWrap::Wrap;
    toolbar.border=UiRect::ZERO;toolbar.padding=UiRect::ZERO;
    commands.spawn((root(toolbar,camera),Dock(3),panel::ScrollPanel,ScrollPosition::default())).insert((panel::LayoutOnly,Pickable::IGNORE,BackgroundColor(Color::NONE)))
        .with_children(|p| {
            let actions = [
            ("Выбор · V","mouse-pointer-2",LabAction::Tool(0)),("Пипетка · I","pipette",LabAction::Tool(4)),
            ("Перенос · G","move",LabAction::Tool(1)),("Деталь · B","box",LabAction::AddPart),
            ("Цель · T","crosshair",LabAction::Aim),("−90° · Q","rotate-ccw",LabAction::Turn(-1)),
            ("+90° · E","rotate-cw",LabAction::Turn(1)),("Сетка","grid-3x3",LabAction::Grid),
            ("Разрез · F7","layers",LabAction::Tab(30)),("Ходовая · F8","move",LabAction::Tab(32)),
            ("Темп · [ ]","step-forward",LabAction::TimeScaleStep(0)),("Реплей · запись","circle",LabAction::Tab(31)),
            ("Общий вид · Home","camera",LabAction::Frame),("Живые · F2","hammer",LabAction::LiveTools)];
            p.spawn((panel::HitIsland, bevy::ui::RelativeCursorPosition::default(), BackgroundColor(panel::theme::PANEL_GLASS),
                Node { max_width:percent(100), padding:UiRect::all(px(5)), column_gap:px(4), row_gap:px(4), flex_wrap:FlexWrap::Wrap, ..default() }))
                .with_children(|p| {
                    for (index, (name, image, action)) in actions.into_iter().enumerate() {
                        let id = control(p, &f, name, image, action);
                        p.commands().entity(id).insert(ToolbarTool(index));
                    }
                    control(p, &f, "‹", "", LabAction::ToolbarPage(-1));
                    control(p, &f, "1/1", "", LabAction::ToolbarPage(1));
                });
        });
    let mut left = panel_node();
    left.left = px(12);
    left.top = px(88);
    left.bottom = px(230);
    left.width = px(238);
    commands.spawn((root(left, camera),Dock(4),panel::ScrollPanel,ScrollPosition::default())).with_children(|p| {
        heading(p, &f, "01 / Собрать сцену");
        controls(p, &f, &[("Новый элемент", "plus", LabAction::Create)]);
        p.spawn((
            Inspector(23),
            Node {
                width: percent(100),
                flex_grow: 1.0,
                min_height: px(174),
                flex_direction: FlexDirection::Column,
                row_gap: px(8),
                ..default()
            },
        ))
        .with_children(|p| {
            scrolling::area(p, 0, |p| {
                caption(p, &f, "Объекты выбираются здесь или кликом в сцене.");
                for i in 0..32 {
                    p.spawn((
                        Button,
                        Object(i),
                        LabAction::PickObject(i),
                        Node {
                            min_height: px(35),
                            padding: UiRect::all(px(7)),
                            column_gap: px(8),
                            align_items: AlignItems::Center,
                            display: Display::None,
                            border: UiRect::left(px(2)),
                            border_radius: BorderRadius::ZERO,
                            ..default()
                        },
                        BackgroundColor(theme::BUTTON),
                        BorderColor::all(theme::FRAME),
                    ))
                    .with_children(|p| {
                        icon(p, "box");
                        p.spawn((
                            ObjectName(i),
                            Text::new(""),
                            f.clone(),
                            TextColor(theme::TEXT),
                        ));
                    });
                }
            });
            controls(
                p,
                &f,
                &[
                    ("Копия", "copy", LabAction::Duplicate),
                    ("Удалить", "trash-2", LabAction::Delete),
                ],
            );
        });
        label(p, &f, "", Some(18));
        p.spawn((
            Inspector(4),
            Node {
                column_gap: px(6),
                ..default()
            },
        ))
        .with_children(|p| {
            control(p, &f, "Готово", "save", LabAction::SaveElement);
            control(p, &f, "Отмена", "x", LabAction::CancelCreate);
        });
        controls(p, &f, &[("Очистить сцену", "trash-2", LabAction::Clear)]);
        section(p, 13, |p| {
            control(
                p,
                &f,
                "Вернуть мою сборку",
                "undo-2",
                LabAction::ReturnConstruction,
            );
        });
    });
    let mut right = panel_node();
    right.right = px(12);
    right.top = px(88);
    right.bottom = px(230);
    right.width = px(330);
    commands.spawn((root(right,camera),Dock(5),panel::ScrollPanel,ScrollPosition::default())).with_children(|p| {
        section(p,36,|p|heading(p,&f,"Рабочая область"));
        section(p,19,|p| {
            p.spawn((CompactStrip, Node { width:percent(100), flex_direction:FlexDirection::Column, row_gap:px(4), flex_shrink:0., ..default() })).with_children(|p| {
                p.spawn((Inspector(36), Node { width:percent(100), column_gap:px(2), ..default() })).with_children(|p| {
                    for (group, title, tab) in [(0,"Объект",0),(1,"Опыт",9),(2,"Правка",16),(3,"Итоги",3)] {
                        let id=control(p,&font(&f,12.),title,"",LabAction::Tab(tab));
                        p.commands().entity(id).insert((GroupChoice(group),Node { width:percent(25),min_height:px(32),padding:UiRect::axes(px(4),px(4)),justify_content:JustifyContent::Center,align_items:AlignItems::Center,border:UiRect::bottom(px(2)),..default() }));
                    }
                });
                let groups: [&[(&str,&str,u8)];4]=[
                    &[("Свойства","box",0),("Материал","layers",1),("Оружие","crosshair",2),("Ходовая","move",32)],
                    &[("Сцена","settings-2",9),("Сценарий","file-text",24),("Устройства","hammer",25),("Источники","crosshair",10)],
                    &[("Инструмент","hammer",16),("Пипетка","pipette",14),("Кубики","grid-3x3",17),("Разрез","layers",30)],
                    &[("Результат","file-text",3),("Реплей","circle",31),
                      ("Профили","settings-2",battle_ai::TAB),("Решения","crosshair",battle_ai::DECISIONS)],
                ];
                for (group,items) in groups.into_iter().enumerate() {
                    p.spawn((InspectorGroup(group as u8),Node { width:percent(100),..default() })).with_children(|p|inspector_tabs(p,&f,items));
                }
            });
        });
        section(p,20,|p|{controls(p,&font(&f,12.0),&[("Кубики","grid-3x3",LabAction::Tab(17)),("Материал","layers",LabAction::Tab(1))]);});
        section(p,22,|p|{controls(p,&font(&f,12.0),&[("Инструмент","hammer",LabAction::Tab(21)),("Материал","layers",LabAction::Tab(1)),("Ходовая","move",LabAction::Tab(32))]);});
        scrolling::area(p, 1, |p| {
            for tab in [0,1,2,3,9,10,16,14,17,21,24,25,30,31,32,battle_ai::TAB,battle_ai::DECISIONS] {
                p.spawn((Inspector(tab),Node{width:percent(100),flex_direction:FlexDirection::Column,row_gap:px(if matches!(tab, 10 | 32 | battle_ai::TAB | battle_ai::DECISIONS) {6}else{10}),..default()})).with_children(|p|match tab {
                    battle_ai::DECISIONS => {
                        let small = font(&f, 13.0);
                        p.spawn((battle_ai::comparison::Panel::Unit, Node {
                            width: percent(100), flex_direction: FlexDirection::Column, row_gap: px(6), ..default()
                        })).with_children(|p| {
                        ai_controls(p, &small, &[
                            ("Сторона А", LabAction::AiFocus(0)),
                            ("Сторона Б", LabAction::AiFocus(1)),
                            ("Другой юнит", LabAction::AiNext),
                        ]);
                        p.spawn(Node {
                            width: percent(100), flex_direction: FlexDirection::Column,
                            padding: UiRect::axes(px(8), px(6)), row_gap: px(3),
                            border: UiRect::left(px(2)), ..default()
                        }).insert((BackgroundColor(theme::BUTTON), BorderColor::all(theme::FOCUS))).with_children(|p| {
                            label(p, &font(&f, 16.0), "", Some(38));
                            label(p, &small, "", Some(35));
                        });
                        battle_ai::inspector::build(p, &small);
                        });
                        battle_ai::comparison::build(p, &small);
                    },
                    battle_ai::TAB => {
                        let small = font(&f, 13.0);
                        p.spawn(Node {
                            width: percent(100),
                            display: Display::Grid,
                            grid_template_columns: vec![RepeatedGridTrack::px(1, 18.0), RepeatedGridTrack::flex(3, 1.0)],
                            align_items: AlignItems::Center,
                            column_gap: px(4),
                            row_gap: px(5),
                            ..default()
                        }).with_children(|p| {
                            for (side, title) in ["А", "Б"].into_iter().enumerate() {
                                p.spawn((Text::new(title), small.clone(), TextColor(battle_ai::COLORS[side])));
                                for (setting, text) in ["TargetHead", "Вес ML", "Штраф"].into_iter().enumerate() {
                                    let id = control(p, &small, text, "", LabAction::AiSetting(side, setting as u8));
                                    p.commands().entity(id).insert(Node {
                                        min_height: px(30),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        padding: UiRect::axes(px(2), px(4)),
                                        border: UiRect::bottom(px(2)),
                                        ..default()
                                    });
                                }
                            }
                        });
                        controls(p, &small, &[
                            ("Повтор · F5", "", LabAction::Repeat),
                            ("Обмен А/Б", "", LabAction::AiSwap),
                        ]);
                        label(p, &small, "", Some(34));
                        caption(p, &small, "Без TargetHead действуют правила. Вес ML включает вклад выхода «Атака». Штраф LOS повышает цену закрытой цели в радиусе стрельбы.");
                        label(p, &small, "", Some(36));
                    },
                    32=>{
                        heading(p,&f,"Алгоритм и нейромодули · на лету");
                        controls(p,&font(&f,12.0),&[
                            ("Классика","settings-2",LabAction::LocoMode(0)),
                            ("Гибрид","sparkles",LabAction::LocoMode(1)),
                            ("Полный ML","zap",LabAction::LocoMode(2)),
                        ]);
                        controls(p,&font(&f,12.0),&[
                            ("NavHead 3×5","grid-3x3",LabAction::LocoHead(0)),
                            ("MotorHead","move",LabAction::LocoHead(1)),
                            ("FootholdHead","layers",LabAction::LocoHead(2)),
                            ("LimpHead","shield",LabAction::LocoHead(3)),
                        ]);
                        heading(p,&f,"Скорость времени · [ ] \\");
                        controls(p,&font(&f,12.0),&[
                            ("0.05×","step-forward",LabAction::TimeScale(50)),
                            ("0.1×","step-forward",LabAction::TimeScale(100)),
                            ("0.25×","step-forward",LabAction::TimeScale(250)),
                            ("0.5×","play",LabAction::TimeScale(500)),
                            ("1×","play",LabAction::TimeScale(1000)),
                            ("2×","play",LabAction::TimeScale(2000)),
                            ("4×","play",LabAction::TimeScale(4000)),
                        ]);
                        heading(p,&f,"3D рентген скелета, опоры и ИИ");
                        controls(p,&font(&f,12.0),&[
                            ("Весь рентген","sparkles",LabAction::LocoXray(4)),
                            ("Скелет и IK","move",LabAction::LocoXray(0)),
                            ("Опора и ЦМ","shield",LabAction::LocoXray(1)),
                            ("Сенсоры Nav 3×5","grid-3x3",LabAction::LocoXray(2)),
                            ("Габариты и путь","layers",LabAction::LocoXray(3)),
                        ]);
                        controls(p,&font(&f,12.0),&[
                            ("Сменить юнит","crosshair",LabAction::LocoFocusCycle),
                            ("Следить камерой","camera",LabAction::LocoFollowCamera),
                            ("Трассы снизу","move",LabAction::Category(locomotion::CATEGORY_TRAVERSAL)),
                        ]);
                        heading(p,&f,"Секундомер и анти-тупняк");
                        label(p,&font(&f,12.0),"",Some(31));
                        controls(p,&font(&f,12.0),&[
                            ("Повторить · F5","play",LabAction::Repeat),
                            ("Запомнить A","copy",LabAction::LocoKeepBaseline),
                            ("Отчёт","file-text",LabAction::Save),
                        ]);
                        label(p,&font(&f,12.0),"",Some(32));
                        heading(p,&f,"Решения ML и опора ног");
                        label(p,&font(&f,12.0),"",Some(33));
                        heading(p,&f,"Тонкая настройка весов ИИ и опоры");
                        for (id,name) in [
                            (90,"Вес NavHead (руление/трафик), ‰"),
                            (91,"Мин. скорость уступки Nav, %"),
                            (92,"Макс. угол упреждения Nav, °"),
                            (93,"Вес MotorHead (двуногие), ‰"),
                            (94,"Вес MotorHead (4 ноги), ‰"),
                            (95,"Вес MotorHead (8 ног), ‰"),
                            (96,"Вес FootholdHead (RimTable), ‰"),
                            (97,"Масштаб высоты ступени, %"),
                            (98,"Сдвиг порога опоры стопы, %"),
                            (99,"Сдвиг мин. доли опорных ног, %"),
                        ] {
                            parameters::row(p,&font(&f,12.0),id,name);
                        }
                        controls(p,&font(&f,12.0),&[("Сбросить ИИ к эталону","undo-2",LabAction::LocoResetTuning)]);
                        heading(p,&f,"Шасси на текущей трассе");
                        p.spawn(Node {
                            display:Display::Grid,
                            grid_template_columns:vec![RepeatedGridTrack::flex(2,1.0)],
                            column_gap:px(6),
                            row_gap:px(6),
                            ..default()
                        }).with_children(|p| {
                            for (slot,(_,ru)) in locomotion::CHASSIS_ROSTER.iter().enumerate() {
                                control(p,&font(&f,12.0),ru,"move",LabAction::LocoSwapUnit(slot as u8));
                            }
                        });
                        heading(p,&f,"Проверка хромоты и толчков");
                        controls(p,&font(&f,12.0),&[
                            ("Сломать ногу","hammer",LabAction::LocoDamageLeg),
                            ("Починить ноги","undo-2",LabAction::LocoRepairLegs),
                            ("Толчок влево","chevron-left",LabAction::LocoShove(1)),
                            ("Толчок вправо","chevron-right",LabAction::LocoShove(-1)),
                        ]);
                    },
                    31=>{
                        heading(p,&f,"Реплей опыта");label(p,&f,"",Some(30));
                        controls(p,&f,&[("Воспроизвести","play",LabAction::ReplayPlay),("Продолжить отсюда","move",LabAction::ReplayLeave)]);
                        controls(p,&f,&[("1×","play",LabAction::TimeScale(1000)),("2×","play",LabAction::TimeScale(2000)),("4×","play",LabAction::TimeScale(4000))]);
                        replay::track(p,&f);
                        controls(p,&f,&[("В начало","chevron-left",LabAction::ReplayJump(i32::MIN)),("−10","chevron-left",LabAction::ReplayJump(-10)),("−1","chevron-left",LabAction::ReplayJump(-1))]);
                        controls(p,&f,&[("+1","chevron-right",LabAction::ReplayJump(1)),("+10","chevron-right",LabAction::ReplayJump(10)),("В конец","chevron-right",LabAction::ReplayJump(i32::MAX))]);
                        caption(p,&f,"1. Начните запись и запустите опыт. 2. Остановите запись. 3. Сохраните реплей в файл или перемотайте ползунок ниже.");
                        controls(p,&f,&[("Начать запись","circle",LabAction::ReplayStart),("Остановить запись","square",LabAction::ReplayStop)]);
                        controls(p,&f,&[("Сохранить реплей","save",LabAction::ReplaySave),("Открыть последний","folder-open",LabAction::ReplayOpen)]);
                        controls(p,&f,&[("Предыдущая запись","chevron-left",LabAction::ReplayBrowse(-1)),("Следующая запись","chevron-right",LabAction::ReplayBrowse(1))]);
                        caption(p,&f,"Перетащите ползунок и отпустите, затем нажмите «Воспроизвести». «Продолжить отсюда» выходит из просмотра или отменяет перемотку. Записи находятся в out/material-lab/recordings. Частицы пересчитываются с начала записи; дым последнего взрыва восстанавливается приблизительно и постепенно.");
                    },
                    30=>{
                        heading(p,&f,"Разрез по плоскости");
                        label(p,&f,"",Some(27));
                        controls(p,&f,&[("Вкл / выкл · F7","layers",LabAction::SectionToggle),("К выбранному","crosshair",LabAction::SectionFocus)]);
                        caption(p,&f,"Плоскость остаётся на месте при движении камеры. Стрелка показывает оставляемую сторону. Выберите куб пипеткой и нажмите «К выбранному».");
                        caption(p,&f,"Разрез показывает грунт, воду, юниты, дым и частицы эффектов. Разрез также применяется к отдельным обломкам и падающим цельным кускам.");
                        controls(p,&f,&[("Ось X","move",LabAction::SectionAxis(0)),("Ось Y","move",LabAction::SectionAxis(1)),("Ось Z","move",LabAction::SectionAxis(2)),("Другая сторона","layers",LabAction::SectionSide)]);
                        controls(p,&f,&[("−1 м","chevron-left",LabAction::SectionShift(-10)),("−10 см","chevron-left",LabAction::SectionShift(-1)),("+10 см","chevron-right",LabAction::SectionShift(1)),("+1 м","chevron-right",LabAction::SectionShift(10))]);
                        heading(p,&f,"Карта свойств");
                        label(p,&f,"",Some(28));
                        label(p,&f,"",Some(29));
                        controls(p,&f,&[("Выкл","x",LabAction::Metric(0)),("Нагрев","flame",LabAction::Metric(1)),("Влажность","droplets",LabAction::Metric(2))]);
                        controls(p,&f,&[("Состояние","layers",LabAction::Metric(3)),("Прочность","shield",LabAction::Metric(4)),("Плотность","box",LabAction::Metric(5))]);
                        controls(p,&f,&[("Скорость","move",LabAction::Metric(6)),("Повреждение","crosshair",LabAction::Metric(7))]);
                        controls(p,&f,&[("Горение","flame",LabAction::Metric(8)),("Наполнение","droplets",LabAction::Metric(9)),("Материал","box",LabAction::Metric(10))]);
                        caption(p,&f,"Карта окрашивает весь видимый грунт, воду, юниты и обломки. Разрез показывает оставленную часть и выбранную плоскость. Локальные пробы инспектора не ограничивают общую раскраску. Синий — мало, красный — много; серый — данные недоступны. Нагрев указан в единицах симуляции на объём, не в градусах. Для воды тепловых данных нет. Скорость берётся из реального движения грунта, воды, юнитов и обломков.");
                        caption(p,&f,"Состояние: синий — вода и расплав, жёлтый — сыпучее, серый — связное твёрдое. Вода и юниты не имеют всех свойств грунта.");
                        caption(p,&f,"Обломки окрашиваются по всей видимой сцене, включая неподвижные и объединённые в пакеты. Нагрев доступен для расплава; скорость и свойства материала берутся из самого обломка. Неизвестные свойства показаны серым.");
                        caption(p,&f,"Разрез только скрывает видимую часть сцены: физика и кубики не меняются. Он работает и в режиме живых инструментов.");
                        caption(p,&f,"Разрез юнитов показывает внутренние детали, учитывает повреждения и положение подвижных частей. В режиме карты свойств сечение окрашивается по данным кубиков.");
                    },
                    0=>{
                        label(p,&f,"",Some(9));
                        section(p,5,|p| {
                        caption(p,&f,"Позиция · привязка к сетке");
                        for (axis,name) in [(0,"X"),(1,"Y"),(2,"Z")] {
                            controls(p,&f,&[(&format!("{name} −"),"chevron-left",LabAction::Move(axis,-1)),(&format!("{name} +"),"chevron-right",LabAction::Move(axis,1))]);
                        }
                        controls(p,&f,&[("Перенести мышью","move",LabAction::Tool(1)),("Поворот 90°","rotate-cw",LabAction::Turn(1))]);
                        });
                        section(p,6,|p| {
                        caption(p,&f,"Высота при размещении");
                        controls(p,&f,&[("Ниже · PgDn","chevron-left",LabAction::Elevation(-1)),("Выше · PgUp","chevron-right",LabAction::Elevation(1))]);
                        });
                        section(p,7,|p| {
                        heading(p,&f,"Деталь / конструктор");label(p,&f,"",Some(10));
                        for (axis,name) in [(0,"Ширина"),(1,"Высота"),(2,"Глубина")] {
                            controls(p,&f,&[(&format!("{name} −"),"chevron-left",LabAction::Dimension(axis,-1)),(&format!("{name} +"),"chevron-right",LabAction::Dimension(axis,1))]);
                        }
                        controls(p,&f,&[("Размер — объект","settings-2",LabAction::ApplySize)]);
                        });
                        section(p,18,|p| {controls(p,&f,&[("Кубики 10 см","grid-3x3",LabAction::BeginVoxelEdit),("В библиотеку","save",LabAction::SavePart)]);});
                        section(p,8,|p| {
                        controls(p,&f,&[("Разобрать сборку","layers",LabAction::Split)]);
                        });
                        caption(p,&f,"Для нового блока: выберите материал во вкладке «Материал», затем «Деталь · B». Готовые сборки можно разобрать и редактировать по частям.");
                    },
                    1=>{
                        heading(p,&f,"Материал объекта");label(p,&f,"",Some(23));
                        controls(p,&f,&[("Выбор · V","mouse-pointer-2",LabAction::Tool(0)),("Применить","layers",LabAction::ApplyMaterial)]);
                        heading(p,&f,"Выберите новый материал");label(p,&f,"",Some(0));
                        p.spawn(Node {display:Display::Grid,grid_template_columns:vec![RepeatedGridTrack::flex(2,1.0)],column_gap:px(6),row_gap:px(6),..default()}).with_children(|p| {
                            for material in &Definition::stock().materials {control(p,&font(&f,12.0),if material.id==12 {"Стекло"}else{&material.name},"layers",LabAction::PickMaterial(material.id));}
                        });
                        caption(p,&f,"Палитра не меняет сцену до применения. Новая деталь и кисть используют выбранный материал сразу.");
                        heading(p,&f,"Свойства типа материала · вся сцена");
                        for (id,name) in [(30,"Прочность материала"),(31,"Плотность, ×10 кг/м³"),(32,"Порог оплавления")] { parameters::row(p,&f,id,name); }
                        caption(p,&f,"Эти числа применяются ко всем объектам из выбранного материала. Применение замены материала восстанавливает исходную сцену опыта.");
                        heading(p,&f,"Отдельный испытательный стенд");control(p,&f,"Стенд вкл/выкл","layers",LabAction::Stand);label(p,&f,"",Some(1));
                        controls(p,&f,&[("Форма −","chevron-left",LabAction::Form(-1)),("Форма +","chevron-right",LabAction::Form(1))]);
                        label(p,&f,"",Some(2));controls(p,&f,&[("Толщина","settings-2",LabAction::Thickness),("Прочность стенда ×","shield",LabAction::Strength)]);
                    },
                    2=>{
                        parameters::info(p,&f,parameters::Info::Source);
                        controls(p,&font(&f,12.0),&[("Выстрел","crosshair",LabAction::LocalCharge(false)),("Взрыв в точке","bomb",LabAction::LocalCharge(true))]);
                        parameters::info(p,&font(&f,12.0),parameters::Info::Trigger);
                        controls(p,&f,&[("Источники","crosshair",LabAction::Tab(10)),("Инструменты","hammer",LabAction::Tab(16)),("Пипетка","pipette",LabAction::Tab(14)),("Выбрать цель","crosshair",LabAction::Aim)]);
                        parameters::row(p,&f,0,"Мощность выбранного источника, ×");
                        label(p,&f,"",Some(11));heading(p,&f,"Воздействие");
                        p.spawn(Node { display: Display::Grid, grid_template_columns: vec![RepeatedGridTrack::flex(2,1.0)], column_gap:px(6), row_gap:px(6), ..default() }).with_children(|p| {
                        for (i,name) in ["Фугас","Бронебой","Энергопушка","Лазер","Огнемёт","Удар по опоре","Анипушка","Пулемёт","Ядерный заряд","Осадный снаряд"].iter().enumerate() {
                            control(p,&font(&f,13.0),name,match i{0|9=>"bomb",2|6=>"zap",3=>"sparkles",4=>"flame",5=>"hammer",8=>"radiation",_=>"crosshair"},LabAction::Effect(i as u8));
                        }
                        });
                        label(p,&f,"",Some(3));
                        caption(p,&f,"Нажмите число, введите значение и Enter. Esc отменяет ввод. Настройки относятся только к выбранному источнику.");
                        for (id,name) in [(1,"Энергия"),(2,"Скорость снаряда"),(3,"Гравитация опыта"),(4,"Зарядка, тиков"),(5,"Нагрев клетки"),(6,"Энергия разрушения, Дж"),(7,"Импульс корпуса, ‰"),(8,"Работа волны за тик"),(9,"Правки за тик")] {parameters::row(p,&f,id,name);}
                        control(p,&f,"Расширенные параметры","settings-2",LabAction::ParameterDetails);
                        section(p,11,|p| {
                            for (id,name) in [(40,"Радиус нагрева"),(41,"Радиус источника газа"),(42,"Температура газа, K"),(43,"Топливо газа, ‰"),(44,"Давление газа, ‰"),(45,"Охлаждение, ‰"),(46,"Реакция, ‰"),(47,"Плавучесть дыма, ‰"),(48,"Сопротивление грунта"),(49,"Сопротивление бетона"),(50,"Сопротивление стали"),(51,"Скрепление обломков"),(52,"Полуразмер сетки волны"),(53,"Размер ячейки волны"),(54,"Подготовка ячеек за тик")] {parameters::row(p,&f,id,name);}
                        });
                        controls(p,&f,&[("Сохранить оружие","save",LabAction::SaveWeapon),("Моё −","chevron-left",LabAction::Variant(-1)),("Моё +","chevron-right",LabAction::Variant(1))]);
                    },
                    10=>{
                        heading(p,&f,"Источники оружия");
                        caption(p,&f,"Выбор: список или куб в сцене · F — пуск");
                        parameters::source_list(p,&f);
                        controls(p,&f,&[("Добавить","plus",LabAction::AddSource),("Убрать","trash-2",LabAction::RemoveSource)]);
                        controls(p,&font(&f,12.0),&[("Позиция","move",LabAction::SourcePosition),("К юниту","move",LabAction::BindSource(true)),("Точка","crosshair",LabAction::BindSource(false))]);
                        parameters::info(p,&font(&f,12.0),parameters::Info::Binding);
                        controls(p,&font(&f,12.0),&[("Оружие","settings-2",LabAction::Tab(2)),("Цель","crosshair",LabAction::Aim)]);
                        parameters::row(p,&f,0,"Мощность, ×");
                        parameters::coordinates(p,&f,10,"Свободная точка");
                        parameters::coordinates(p,&f,13,"Цель");
                        caption(p,&f,"Правка XYZ точки снимает привязку к юниту.");
                    },
                    16=>{
                        heading(p,&f,"Инструменты физической лаборатории");
                        controls(p,&f,&[("Живые инструменты · F2","play",LabAction::LiveTools)]);
                        caption(p,&f,"Запустить симуляцию и воздействовать мышью: копать, лить воду, направлять огонь и лазер.");
                        controls(p,&f,&[("Материал","plus",LabAction::Tool(2)),("Удаление","trash-2",LabAction::Tool(3)),("Кубик","layers",LabAction::Tool(4))]);
                        controls(p,&f,&[("Бур","hammer",LabAction::Tool(5)),("Краулер-бур","move",LabAction::Tool(6)),("Сборщик","move",LabAction::Tool(7))]);
                        controls(p,&f,&[("Свободный полёт","camera",LabAction::Flying)]);
                        caption(p,&f,"Полёт: WASD · Z вниз · X вверх · удерживайте ПКМ для обзора. Кисть находится перед камерой. ЛКМ — материал / удаление; выбранный материал — во вкладке «Материал».");
                        label(p,&f,"",Some(22));
                        controls(p,&f,&[("Кисть −","chevron-left",LabAction::BrushSize(-1)),("Кисть +","chevron-right",LabAction::BrushSize(1))]);
                        controls(p,&f,&[("Ближе","chevron-left",LabAction::BrushDistance(-1)),("Дальше","chevron-right",LabAction::BrushDistance(1))]);
                        heading(p,&f,"Размещение");
                        controls(p,&f,&[("К поверхности","move",LabAction::SurfaceSnap),("Пересечения","layers",LabAction::AllowOverlap)]);
                        caption(p,&f,"Активная кнопка подсвечена. Привязка ставит грань к грани: можно собирать башни и приставлять детали сбоку. Пересечения разрешают наложение элементов. Физические столкновения продолжают работать.");
                        caption(p,&f,"Бур идёт вниз, краулер режет породу перед собой и движется по опоре. Q/E поворачивает направление до установки. Пауза / Тик управляют проверкой; добытое остаётся в контейнере устройства.");
                    },
                    24=>{
                        heading(p,&f,"Команды сценария");
                        caption(p,&f,"F запускает весь сценарий. Источники — обычные точки оружия: выберите строку, чтобы изменить позицию, мощность и параметры. Порядок команд — сверху вниз.");
                        scenario::list(p,&font(&f,12.0),0);
                        controls(p,&font(&f,12.0),&[("Выше","chevron-left",LabAction::ScenarioMove(-1)),("Ниже","chevron-right",LabAction::ScenarioMove(1)),("Удалить","trash-2",LabAction::ScenarioRemove),("Источники","crosshair",LabAction::Tab(10))]);
                        label(p,&f,"",Some(26));
                        section(p,26,|p| {parameters::row(p,&f,60,"Участник № (по порядку юнитов)");});
                        section(p,27,|p| {parameters::coordinates(p,&f,61,"Точка / направление команды");
                            controls(p,&font(&f,12.0),&[("Выбрать точку мышью","crosshair",LabAction::Aim)]);});
                        section(p,28,|p| {parameters::row(p,&f,64,"Ход −1…1 · управление");
                            parameters::row(p,&f,65,"Поворот −1…1 · управление");
                            parameters::row(p,&f,66,"Огонь 0/1 · управление");});
                        heading(p,&f,"Добавить команду");
                        controls(p,&font(&f,12.0),&[("Выстрел","crosshair",LabAction::ScenarioAdd(0)),("Заряд","bomb",LabAction::ScenarioAdd(1)),("Движение","move",LabAction::ScenarioAdd(4)),("Копка","hammer",LabAction::ScenarioAdd(5)),("Орудие юнита","crosshair",LabAction::ScenarioAdd(6)),("Управление","settings-2",LabAction::ScenarioAdd(7))]);
                        controls(p,&font(&f,12.0),&[("Ручные приказы","mouse-pointer-2",LabAction::ScenarioAdd(2)),("Начало боя","play",LabAction::ScenarioAdd(3))]);
                        parameters::row(p,&f,23,"Наблюдение, тиков");
                        caption(p,&f,"Движение, копка и оружие юнита требуют команду «Ручные приказы», стрельба в бою — также «Начало боя». У каждой команды свободного оружия используется её источник, у участника — его настоящий ствол. Изменения объектов и команд применяются после сброса к исходной сцене.");
                    },
                    25=>{
                        heading(p,&f,"Устройства сценария");
                        scenario::list(p,&font(&f,12.0),1);
                        controls(p,&font(&f,12.0),&[("Удалить устройство","trash-2",LabAction::RemoveDevice)]);
                        parameters::coordinates(p,&f,70,"Исходная позиция · 10 см");
                        parameters::row(p,&f,73,"Поворот: 0, 1, 2, 3");
                        section(p,29,|p| {heading(p,&f,"Сборщик обломков");
                            parameters::row(p,&f,74,"Вместимость бака");
                            parameters::coordinates(p,&f,75,"Площадка разгрузки");
                            parameters::coordinates(p,&f,78,"Центр зоны сбора");});
                        caption(p,&f,"Геометрия, устройства и физические материалы доступны для редактирования во всех готовых опытах. Песок и вода — обычные блоки сцены; выберите их в составе слева. Новые устройства размещаются во вкладке «Инструменты».");
                        controls(p,&font(&f,12.0),&[("Разместить устройство","hammer",LabAction::Tab(16)),("Сценарий","file-text",LabAction::Tab(24))]);
                    },
                    21=>{
                        heading(p,&f,"Живые инструменты");
                        controls(p,&font(&f,12.0),&[("От первого лица · Tab","camera",LabAction::LiveCapture)]);
                        controls(p,&font(&f,12.0),&[("Готово · Esc","x",LabAction::LiveTools),("Пауза · Space","pause",LabAction::Pause)]);
                        controls(p,&font(&f,12.0),&[("Копатель","hammer",LabAction::LiveTool(0)),("Материал","plus",LabAction::LiveTool(1)),("Вода","layers",LabAction::LiveTool(2)),("Огонь","flame",LabAction::LiveTool(3)),("Лазер","zap",LabAction::LiveTool(4))]);
                        controls(p,&font(&f,12.0),&[("Пулемёт · 6","crosshair",LabAction::LiveTool(5)),("Фугас · 7","flame",LabAction::LiveTool(6)),("Бронебой · 8","crosshair",LabAction::LiveTool(7))]);
                        controls(p,&font(&f,12.0),&[("Точка в воздухе","crosshair",LabAction::LivePoint),("Полёт","camera",LabAction::Flying)]);
                        label(p,&font(&f,12.0),"",Some(25));
                        controls(p,&font(&f,12.0),&[("Кисть −","chevron-left",LabAction::BrushSize(-1)),("Кисть +","chevron-right",LabAction::BrushSize(1)),("Ближе","chevron-left",LabAction::BrushDistance(-1)),("Дальше","chevron-right",LabAction::BrushDistance(1))]);
                        controls(p,&font(&f,12.0),&[("Мощность −","chevron-left",LabAction::LivePower(-1)),("Мощность +","chevron-right",LabAction::LivePower(1))]);
                        controls(p,&font(&f,12.0),&[("Полёт −","chevron-left",LabAction::LiveSpeed(-1)),("Полёт +","chevron-right",LabAction::LiveSpeed(1))]);
                        controls(p,&font(&f,12.0),&[("Мышь −","chevron-left",LabAction::LiveLook(-1)),("Мышь +","chevron-right",LabAction::LiveLook(1)),("FOV −","chevron-left",LabAction::LiveFov(-1)),("FOV +","chevron-right",LabAction::LiveFov(1))]);
                        caption(p,&f,"Tab — полёт от первого лица / панели. 1–8 — инструменты; WASD — движение, Space/Ctrl — высота, Shift — быстрее, Alt — точно, ПКМ — точный обзор. Колесо — дальность, Shift+колесо — скорость; Q/E — кисть, R — точка/поверхность, P — пауза. Удерживайте ЛКМ: воздействие следует за прицелом. Z/X также меняют высоту. «Точка в воздухе» создаёт источник перед камерой; выключено — работа по поверхности. Палитра во вкладке «Материал». Сцена продолжает жить, падать, течь и гореть. Размер куба — 10 см.");
                    },
                    17=>{
                        heading(p,&f,"Редактор детали · 10 см");
                        controls(p,&font(&f,12.0),&[("Готово","save",LabAction::VoxelFinish(true)),("Отмена","x",LabAction::VoxelFinish(false))]);
                        controls(p,&font(&f,12.0),&[("Добавить","plus",LabAction::VoxelTool(0)),("Удалить","trash-2",LabAction::VoxelTool(1)),("Красить","layers",LabAction::VoxelTool(2))]);
                        label(p,&f,"",Some(24));
                        controls(p,&font(&f,12.0),&[("Отменить мазок","undo-2",LabAction::VoxelUndo),("Вернуть","rotate-cw",LabAction::VoxelRedo)]);
                        controls(p,&font(&f,12.0),&[("Деталь целиком · F","camera",LabAction::Frame),("Материал","layers",LabAction::Tab(1))]);
                        controls(p,&font(&f,12.0),&[("В библиотеку","save",LabAction::SavePart)]);
                        caption(p,&f,"Осмотр детали: средняя кнопка мыши — вращение вокруг центра; Shift + средняя — сдвиг; колесо — масштаб; Ctrl + средняя — плавный масштаб. F / Home / Num . — деталь целиком. ЛКМ — мазок по кубикам 10 см, отпускание — применить. ПКМ отменяет незавершённый мазок. Добавление — грань к грани; покраска — только затронутые клетки. Физика на паузе. Esc — готово.");
                    },
                    14=>{
                        heading(p,&f,"Пипетка · куб мира 10 см");
                        controls(p,&font(&f,12.0),&[("Приблизить","camera",LabAction::ProbeFocus),("Снять выбор","x",LabAction::ClearProbe)]);
                        label(p,&f,"",Some(21));
                        caption(p,&f,"I — ЛКМ по поверхности. Золотым светится поверхность выбранного кубика 10 см. Состояние обновляется с симуляцией.");
                        caption(p,&f,"Соседняя клетка · шаг 10 см, включая пустоты и глубину материала");
                        for (a,n) in [(0,"X"),(1,"Y"),(2,"Z")] {controls(p,&f,&[(&format!("{n} −"),"chevron-left",LabAction::ProbeMove(a,-1)),(&format!("{n} +"),"chevron-right",LabAction::ProbeMove(a,1))]);}
                    },
                    9=>{
                        heading(p,&f,"Карта и симуляция");
                        caption(p,&f,"Размеры — в мировых единицах, кратны 16. Ребро куба не меняется. Изменение карты восстанавливает исходную расстановку.");
                        for (id,name) in [(20,"Ширина карты X"),(21,"Высота карты Y"),(22,"Длина карты Z"),(23,"Наблюдение, тиков"),(24,"Шаг привязки"),(25,"Стойкость корпусов")] {parameters::row(p,&f,id,name);}
                        caption(p,&f,"Число меняется кнопками −/+ или вводом с Enter. Неверный размер сохраняет прежнюю карту и объекты.");
                    },
                    _=>{
                        heading(p,&f,"Измерения опыта");label(p,&f,"",Some(4));
                        controls(p,&f,&[("Повторить · F5","play",LabAction::Repeat),("Запомнить A","copy",LabAction::Keep),("Сохранить отчёт","file-text",LabAction::Save)]);
                        label(p,&f,"",Some(5));
                    }
                });
            }
        });
        section(p,12,|p| {
            parameters::info(p,&font(&f,12.0),parameters::Info::Edit);
            controls(p,&font(&f,12.0),&[("Применить · Enter","save",LabAction::ApplyNumber),("Отмена · Esc","x",LabAction::CancelNumber)]);
        });
        section(p,36,|p|caption(p,&f,"Прокрутка: колесо или полоса справа"));
    });
    let mut status = panel_node();
    status.left = px(364);
    status.right = px(354);
    status.top = px(10);
    status.max_width=px(440);
    status.min_height = px(58);
    status.padding = UiRect::all(px(9));
    status.row_gap = px(3);
    commands
        .spawn((root(status, camera),Dock(6),panel::ScrollPanel,ScrollPosition::default()))
        .with_children(|p| {
            section(p,38,|p| label(p, &font(&f, 17.0), "", Some(45)));
            label(p, &f, "", Some(12));
        });
    let mut map_controls = panel_node();
    map_controls.left = px(16);
    map_controls.bottom = px(122);
    map_controls.height = px(36);
    map_controls.padding = UiRect::axes(px(5), px(4));
    commands
        .spawn((root(map_controls, camera), Dock(9), panel::HitIsland))
        .with_children(|p| {
            ai_controls(p, &font(&f, 13.0), &[
                ("Стрелки", LabAction::AiOverlay),
                ("Сравнить А/Б", LabAction::AiOverview),
                ("Сохранить журнал", LabAction::AiSave),
            ]);
        });
    let mut battle_transport = panel_node();
    battle_transport.left = px(12);
    battle_transport.right = px(354);
    battle_transport.bottom = px(10);
    battle_transport.padding = UiRect::axes(px(8), px(6));
    battle_transport.row_gap = px(4);
    commands.spawn((root(battle_transport, camera), Dock(10), panel::HitIsland))
        .with_children(|p| battle_ai::transport::build(p, &f));
    let mut teams = panel_node();
    teams.right = px(12);
    teams.top = px(10);
    teams.width = px(330);
    teams.height = px(60);
    teams.flex_direction = FlexDirection::Row;
    teams.column_gap = px(5);
    teams.padding = UiRect::all(px(6));
    commands.spawn((root(teams, camera), Dock(11))).with_children(|p| {
        for (side, color) in battle_ai::COLORS.into_iter().enumerate() {
            p.spawn((
                Node {
                    flex_basis: px(0), flex_grow: 1.0, min_width: px(0),
                    justify_content: JustifyContent::Center, align_items: AlignItems::Center,
                    border: UiRect::bottom(px(2)), ..default()
                },
                BackgroundColor(color.with_alpha(0.10)), BorderColor::all(color.with_alpha(0.65)),
            )).with_child((Label(42 + side as u8), Text::default(), font(&f, 16.0), TextColor(color)));
        }
    });
    let mut watch = panel_node();
    watch.left = px(16);
    watch.right = px(16);
    watch.bottom = px(WATCH_BOTTOM);
    watch.padding = UiRect::axes(px(10), px(6));
    watch.row_gap = px(3);
    commands
        .spawn((root(watch, camera), Dock(WATCH_DOCK), WatchDock, panel::HitIsland))
        .insert(BackgroundColor(panel::theme::PANEL_SHEET))
        .with_children(|p| {
            use training::{WatchAction::*, WatchCadence::*};
            p.spawn(Node {
                column_gap: px(20),
                row_gap: px(3),
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                ..default()
            }).with_children(|p| {
                label(p, &font(&f, 16.), "", Some(46));
                p.spawn(Node { flex_grow: 1., ..default() });
                for (side, color) in battle_ai::COLORS.into_iter().enumerate() {
                    p.spawn((
                        Label(50 + side as u8),
                        Text::default(),
                        TextLayout::no_wrap(),
                        font(&f, 14.),
                        TextColor(color),
                        Pickable::IGNORE,
                    ));
                }
            });
            p.spawn(Node {
                column_gap: px(12),
                flex_wrap: FlexWrap::Wrap,
                ..default()
            })
            .with_children(|p| {
                label(p, &font(&f, 12.), "", Some(47));
                p.spawn((
                    Node {
                        width: px(440),
                        max_width: percent(100),
                        height: px(17),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    Text::default(),
                    font(&f, 12.),
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Label(48),
                    crate::ui_layout::FixedContentBox,
                ));
            });
            p.spawn(Node { column_gap: px(20), flex_wrap: FlexWrap::Wrap, ..default() })
                .with_children(|p| {
                    label(p, &font(&f, 13.), "", Some(49));
                    label(p, &font(&f, 13.), "", Some(52));
                });
            p.spawn((WatchReadout::Walker, Node {
                display: Display::None,
                column_gap: px(20),
                row_gap: px(3),
                flex_wrap: FlexWrap::Wrap,
                ..default()
            })).with_children(|p| {
                p.spawn((
                    Label(62),
                    Text::default(),
                    font(&f, 14.),
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Node {
                        width: px(390),
                        height: px(19),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    crate::ui_layout::FixedContentBox,
                    Pickable::IGNORE,
                ));
                p.spawn((Label(60), Text::default(), font(&f, 14.), TextColor(panel::theme::CYAN), Pickable::IGNORE));
                label(p, &font(&f, 13.), "", Some(61));
            });
            p.spawn((WatchReadout::SupportLegend, Node {
                display: Display::None,
                column_gap: px(16),
                row_gap: px(3),
                flex_wrap: FlexWrap::Wrap,
                ..default()
            })).with_children(|p| {
                for (caption, ink) in [
                    ("Кольцо · опора", super::locomotion::CONTACT_RING_INK),
                    ("Дуга · перенос", super::locomotion::SWING_ARC_INK),
                    ("Ромб · цель шага", super::locomotion::STEP_GOAL_INK),
                    ("Крест · точка отклонена", super::locomotion::REJECTED_STEP_INK),
                ] {
                    p.spawn((Text::new(caption), font(&f, 13.), TextColor(ink), Pickable::IGNORE));
                }
            });
            p.spawn((WatchReadout::TacticChoices, Node {
                display: Display::None,
                align_items: AlignItems::Center,
                column_gap: px(5),
                row_gap: px(4),
                flex_wrap: FlexWrap::Wrap,
                ..default()
            })).with_children(|p| {
                p.spawn((Label(59), Text::default(), font(&f, 14.), TextColor(theme::MUTED),
                    Pickable::IGNORE));
                for slot in 0..training::battle_review::TACTIC_CHOICE_SLOTS {
                    let action = TacticChoice(slot);
                    p.spawn((
                        Button, WatchButton, OptionalWatchAction(action), LabAction::Watch(action),
                        Node {
                            display: Display::None,
                            min_height: px(27),
                            min_width: px(112),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            padding: UiRect::axes(px(8), px(2)),
                            border: UiRect::bottom(px(1)),
                            ..default()
                        },
                        BackgroundColor(theme::BUTTON),
                        BorderColor::all(theme::FRAME),
                    )).with_child((Label(70 + slot as u8), Text::default(), font(&f, 14.),
                        TextColor(theme::TEXT), Pickable::IGNORE));
                }
            });
            p.spawn(Node {
                height: px(12),
                column_gap: px(2),
                ..default()
            })
            .with_children(|p| {
                for slot in 0..training::ATTEMPT_TICKS {
                    p.spawn((
                        AttemptTick(slot),
                        Button,
                        LabAction::Watch(Tick(slot)),
                        BackgroundColor(Color::NONE),
                        Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            max_width: px(28),
                            display: Display::None,
                            ..default()
                        },
                        BorderColor::all(Color::NONE),
                    ));
                }
            });
            replay::timeline_track(p);
            p.spawn(Node {
                column_gap: px(12),
                row_gap: px(4),
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|p| {
                let groups: &[&[(&str, LabAction)]] = &[
                    &[
                        ("‹", LabAction::Watch(Previous)),
                        ("›", LabAction::Watch(Next)),
                        ("Следить", LabAction::Watch(Follow)),
                    ],
                    &[
                        ("Все", LabAction::Watch(Cadence(All))),
                        ("Каждая 10-я", LabAction::Watch(Cadence(Every(10)))),
                        ("Лучшие", LabAction::Watch(Cadence(Leaders))),
                        ("Лига", LabAction::Watch(Cadence(League))),
                        ("Проверки", LabAction::Watch(Cadence(Checks))),
                    ],
                    &[
                        ("Пауза", LabAction::Pause),
                        ("1×", LabAction::TimeScale(1000)),
                        ("2×", LabAction::TimeScale(2000)),
                        ("4×", LabAction::TimeScale(4000)),
                    ],
                    &[
                        ("Метрики", LabAction::Watch(Metrics)),
                        ("Рентген опор", LabAction::Watch(Supports)),
                        ("Решения", LabAction::Watch(Decisions)),
                        ("Модель / правила", LabAction::Watch(Pair)),
                        ("Общий вид", LabAction::Frame),
                        ("Лаборатория · F9", LabAction::Training),
                    ],
                    &[
                        ("Закрепить камеру", LabAction::Watch(SupportCamera)),
                        ("‹ Кадр", LabAction::Watch(SupportFrame(false))),
                        ("Кадр ›", LabAction::Watch(SupportFrame(true))),
                        ("К событию", LabAction::Watch(SupportEvent)),
                    ],
                    &[
                        ("‹ Нога", LabAction::Watch(SupportLeg(false))),
                        ("Все ноги", LabAction::Watch(SupportAllLegs)),
                        ("Нога ›", LabAction::Watch(SupportLeg(true))),
                    ],
                    &[
                        ("‹ Пред. решение", LabAction::Watch(Decision(false))),
                        ("След. решение ›", LabAction::Watch(Decision(true))),
                    ],
                ];
                for group in groups {
                    p.spawn(Node {
                        column_gap: px(3),
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|p| {
                        for &(title, action) in *group {
                            let mut button = p.spawn((
                                Button,
                                WatchButton,
                                action,
                                Node {
                                    min_height: px(26),
                                    min_width: match action {
                                        LabAction::Watch(SupportCamera) => px(164),
                                        LabAction::Pause => px(112),
                                        _ => Val::Auto,
                                    },
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    padding: UiRect::axes(px(7), px(2)),
                                    border: UiRect::bottom(px(1)),
                                    border_radius: BorderRadius::ZERO,
                                    ..default()
                                },
                                BackgroundColor(theme::BUTTON),
                                BorderColor::all(theme::FRAME),
                            ));
                            if let LabAction::Watch(optional @ (Cadence(_) | Supports | SupportCamera | SupportFrame(_)
                                | SupportEvent | SupportLeg(_) | SupportAllLegs | Decisions | Follow | Decision(_) | Pair)) = action {
                                button.insert(OptionalWatchAction(optional));
                            }
                            button.with_children(|p| {
                                let mut text = p.spawn((
                                    Text::new(title),
                                    font(&f, 14.),
                                    TextColor(theme::TEXT),
                                    Pickable::IGNORE,
                                ));
                                if action == LabAction::Pause {
                                    text.insert(parameters::Info::Pause);
                                } else if action == LabAction::Watch(Pair) {
                                    text.insert(Label(56));
                                } else if action == LabAction::Watch(Metrics) {
                                    text.insert(Label(57));
                                } else if action == LabAction::Watch(SupportCamera) {
                                    text.insert(Label(58));
                                }
                            });
                        }
                    });
                }
            });
        });
    let mut browser = panel_node();
    browser.left = px(12);
    browser.right = px(354);
    browser.bottom = px(10);
    browser.height = px(210);
    browser.justify_content = JustifyContent::FlexEnd;
    browser.padding=UiRect::ZERO;
    browser.border=UiRect::ZERO;
    browser.row_gap = px(8);
    commands.spawn((root(browser, camera),Dock(8),panel::ScrollPanel,ScrollPosition::default())).insert((panel::LayoutOnly,Pickable::IGNORE,BackgroundColor(Color::NONE))).with_children(|p| {
        p.spawn((LibraryHeader,panel::ScrollPanel,ScrollPosition::default(),panel::HitIsland,ui_motion::Target::panel(ui_motion::Role::Service),bevy::ui::RelativeCursorPosition::default(),BackgroundColor(panel::theme::PANEL_GLASS),Node {
            padding:UiRect::all(px(6)),flex_shrink:0.0,flex_wrap:FlexWrap::Wrap,row_gap:px(4),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        }))
        .with_children(|p| {
            p.spawn(Node {
                flex_wrap:FlexWrap::Wrap,row_gap:px(4),
                column_gap: px(7),
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|p| {
                p.spawn((Label(13), Text::new(""), font(&f, 16.),
                    bevy::text::LetterSpacing::Px(1.2), TextColor(theme::FOCUS), Pickable::IGNORE));
                for (i, name) in CATEGORIES.iter().enumerate() {
                    control(
                        p,
                        &f,
                        name,
                        match i {
                            3 | 9 => "move",
                            4 => "tree-pine",
                            5 => "shield",
                            7 => "bomb",
                            8 => "flask-conical",
                            _ => "box",
                        },
                        LabAction::Category(i as u8),
                    );
                }
            });
        });
        p.spawn((CardRow,Node {
            column_gap: px(8),
            height: px(142),
            ..default()
        }))
        .with_children(|p| {
            for i in 0..SLOTS {
                p.spawn((
                    Button,
                    Card(i),
                    panel::HitIsland,
                    bevy::ui::RelativeCursorPosition::default(),
                    LabAction::PickCatalog(0),
                    Node {
                        width: px(145),
                        height: px(142),
                        flex_shrink: 0.0,
                        padding: UiRect::all(px(4)),
                        row_gap: px(4),
                        flex_direction: FlexDirection::Column,
                        border: UiRect::bottom(px(2)),
                        border_radius: BorderRadius::ZERO,
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BackgroundColor(theme::BUTTON),
                    BorderColor::all(theme::FRAME),
                ))
                .with_children(|p| {
                    theme::corners(p);
                    p.spawn((
                        CardImage(i),
                        ImageNode::default(),
                        Node {
                            width: percent(100),
                            height: px(94),
                            ..default()
                        },
                    ));
                    p.spawn((
                        CardName(i),
                        Text::new(""),
                        font(&f, 13.0),
                        TextColor(theme::TEXT),
                    ));
                });
            }
            p.spawn((panel::HitIsland, bevy::ui::RelativeCursorPosition::default(), BackgroundColor(panel::theme::PANEL_GLASS),
                Node { flex_direction: FlexDirection::Column, flex_shrink: 0., row_gap: px(2), ..default() }))
                .with_children(|p| {
                    control(p, &f, "Назад", "chevron-left", LabAction::Page(-1));
                    control(p, &f, "Дальше", "chevron-right", LabAction::Page(1));
                });
            p.spawn((Label(15), Text::new(""), f.clone(), TextColor(theme::TEXT),
                BackgroundColor(theme::PANEL), Pickable::IGNORE,
                Node { max_width:percent(66), align_self:AlignSelf::Center, ..default() }));
        });
    });
    experiments::build(commands, camera, &f);
    let mut help = panel_node();
    help.left = percent(28);
    help.right = percent(28);
    help.top = percent(22);
    help.padding = UiRect::all(px(22));
    commands.spawn((root(help,camera),Help)).with_children(|p| {
        heading(p,&f,"Быстрый старт");
        label(p,&f,"1. Выберите карточку в библиотеке снизу.\n2. Наведите на сцену: зелёный — можно разместить, красный — нельзя.\n3. Q / E или R — поворот на 90°. Page Up / Down — высота.\n4. ЛКМ — поставить; ПКМ / Esc — завершить размещение.\n5. V — выбор, G — перенос выбранного объекта мышью. I — пипетка кубика 10 см.\n6. Ctrl+D — копия, Delete — удалить. Ctrl+S — сохранить сцену.\n7. «Источники»: добавьте точку и поставьте её кнопкой «Позиция».\n8. Для ствола модели выберите юнит слева и нажмите «К юниту».\n9. «Оружие»: настройте выбранный источник и цель (T). F запускает выбранный источник; в готовом сценарии — все его команды по порядку.\n10. «Сцена»: размер карты, шаг сетки и длительность наблюдения.\n11. Выберите объект — «Материал» — материал по имени — «Применить к цели». Для части сборки сначала «Разобрать сборку».\n\nБиблиотека «Воздействия»: выберите взрыв — поставьте в сцене — F. PgUp/PgDn задают высоту. «Сценарии» открывают обвалы, падения, огонь и другие готовые проверки; «Вернуть мою сборку» возвращает вашу сцену.\n\nЧисла: клик — ввод — Enter или «Применить». Esc отменяет; Ctrl+A выделяет всё. При ошибке значение остаётся для исправления. Пробел — пауза, F5 — повторить.\n\nКамера: колёсико — приблизить к курсору; средняя кнопка + мышь — вращение; Shift + средняя кнопка — перемещение; Home — общий вид.\nEsc закрывает подсказку или отменяет инструмент. Кнопка «Полигон» возвращает прежнюю сессию.",None);
        controls(p,&f,&[("Камера","camera",LabAction::Camera),("Понятно · Esc","x",LabAction::Help)]);
    });
}

pub fn selected(lab: &Laboratory, a: LabAction) -> bool {
    match a {
        LabAction::Watch(training::WatchAction::Metrics) => {
            return lab.training_open && lab.training_watch.show_metrics;
        }
        LabAction::Watch(training::WatchAction::Supports) => return lab.training_watch.show_supports,
        LabAction::Watch(training::WatchAction::SupportCamera) => return lab.training_watch.support_camera_locked,
        LabAction::Watch(training::WatchAction::SupportAllLegs) => return lab.training_watch.support_leg.is_none(),
        LabAction::Watch(training::WatchAction::Decisions) => return lab.training_watch.show_decisions,
        LabAction::Watch(training::WatchAction::TacticChoice(slot)) =>
            return training::battle_review::tactic_choices(lab)
                .is_some_and(|choices| choices.current_slot() == Some(slot)),
        _ => {}
    }
    if let LabAction::Watch(training::WatchAction::Cadence(cadence)) = a {
        if lab.training_watch.archived {
            return cadence == training::WatchCadence::Checks;
        }
        return lab.training_watch.cadence == Some(cadence);
    }
    if a == LabAction::Watch(training::WatchAction::Follow) {
        return lab
            .training_sample
            .as_ref()
            .is_some_and(|sample| sample.follow);
    }
    let c = &lab.constructor;
    match a {
        LabAction::ScenarioInput(i) => lab.ui.scenario_input == i,
        LabAction::Device(i) => lab.ui.device == i,
        LabAction::PickEvent(i) => lab.ui.event == Some(i) && c.mode == constructor::Mode::Event,
        LabAction::Experiment(i) => lab
            .experiments
            .get(i)
            .is_some_and(|e| c.experiment.as_ref().is_some_and(|p| p.name == e.plan.name)),
        LabAction::LocalCharge(local) => sources::active(lab).is_some_and(|s| s.detonate == local),
        LabAction::EditNumber(id) => lab.ui.editing.as_ref().is_some_and(|(i, _, _)| *i == id),
        LabAction::SourcePosition => c.mode == constructor::Mode::Source,
        LabAction::Source(i) => c.workspace.selected == i,
        LabAction::BindSource(bind) => {
            sources::active(lab).is_some_and(|s| s.binding.is_some() == bind)
        }
        LabAction::VoxelTool(n) => c.voxel_edit.as_ref().is_some_and(|s| {
            s.tool
                == match n {
                    0 => modding::laboratory::catalog::voxels::Tool::Add,
                    1 => modding::laboratory::catalog::voxels::Tool::Erase,
                    _ => modding::laboratory::catalog::voxels::Tool::Paint,
                }
        }),
        LabAction::Tool(0) => c.mode == constructor::Mode::Select,
        LabAction::Tool(1) => c.mode == constructor::Mode::Move,
        LabAction::Tool(2) => c.mode == constructor::Mode::Brush,
        LabAction::Tool(3) => c.mode == constructor::Mode::Erase,
        LabAction::Tool(4) => c.mode == constructor::Mode::Inspect,
        LabAction::Tool(5) => c.mode == constructor::Mode::Drill,
        LabAction::Tool(6) => c.mode == constructor::Mode::Crawler,
        LabAction::Tool(7) => c.mode == constructor::Mode::Collector,
        LabAction::Flying => lab.tools.flying,
        LabAction::LiveTools => lab.tools.live,
        LabAction::LiveTool(n) => lab.tools.live && lab.tools.live_tool == n,
        LabAction::LivePoint => lab.tools.point,
        LabAction::SurfaceSnap => c.workspace.surface_snap.unwrap_or(true),
        LabAction::AllowOverlap => c.workspace.allow_overlap,
        LabAction::AddPart => c.mode == constructor::Mode::Part,
        LabAction::Aim => c.mode == constructor::Mode::Aim,
        LabAction::PickCatalog(i) => c.choice == i && c.mode == constructor::Mode::Place,
        LabAction::PickObject(i) => c.selected == Some(i),
        LabAction::PickMaterial(id) => c.material(&lab.definition, lab.recipe) == id,
        LabAction::Category(i) => lab.ui.category == i,
        LabAction::Tab(i) => lab.ui.tab == i,
        LabAction::Grid => lab.ui.grid,
        LabAction::SectionToggle => lab.tools.section.enabled,
        LabAction::SectionAxis(axis) => lab.tools.section.axis == axis,
        LabAction::ReplayStart => lab.replay.recording,
        LabAction::Metric(mode) => lab.tools.metric == mode,
        LabAction::Help => lab.ui.help,
        LabAction::ParameterDetails => lab.ui.parameter_details,
        LabAction::Experiments => lab.browser,
        LabAction::Stand => c.stand,
        LabAction::TimeScale(m) => lab.locomotion.time_scale_milli == m,
        LabAction::Watch(training::WatchAction::Follow) => lab.training_sample.as_ref().is_some_and(|sample| sample.follow),
        LabAction::TimeScaleStep(0) => lab.locomotion.time_scale_milli != 1000,
        LabAction::LocoMode(m) => (lab.locomotion.mode as u8) == m,
        LabAction::AiSetting(_, _) | LabAction::AiFocus(_) | LabAction::AiCandidate(_) | LabAction::AiOverlay | LabAction::AiOverview => lab.battle_ai.selected(a),
        LabAction::LocoHead(h) => match h {
            0 => lab.locomotion.head_nav,
            1 => lab.locomotion.head_motor,
            2 => lab.locomotion.head_foothold,
            _ => lab.locomotion.head_limp,
        },
        LabAction::LocoXray(k) => match k {
            0 => lab.locomotion.xray_skeleton,
            1 => lab.locomotion.xray_support,
            2 => lab.locomotion.xray_sensors,
            3 => lab.locomotion.xray_bounds_path,
            _ => lab.locomotion.any_xray(),
        },
        LabAction::LocoFollowCamera => lab.locomotion.follow_camera,
        LabAction::LocoSwapUnit(slot) => locomotion::CHASSIS_ROSTER
            .get(slot as usize)
            .is_some_and(|(kind, _)| {
                c.placed
                    .iter()
                    .find(|p| !p.element.units.is_empty())
                    .and_then(|p| p.element.units.first())
                    .is_some_and(|u| u.kind == *kind)
            }),
        LabAction::Effect(i) => sources::active(lab).map_or(
            c.weapon.is_none()
                && experiments::weapon_label(lab).is_none()
                && i == lab.recipe.effect,
            |s| s.effect == Some(i),
        ),
        _ => false,
    }
}
pub fn text(lab: &Laboratory, kind: u8) -> String {
    let c = &lab.constructor;
    match kind {
        30=>{
            let timing = lab.replay.text(lab.replay.position.unwrap_or(0));
            match &lab.training_sample {
                Some(sample) if sample.league => format!("{}\n{timing}", sample.label),
                Some(sample) => format!("{}\nAllied · модель этапа / Enemy · старт\n{timing}", sample.label),
                None => timing,
            }
        },
        29=>"Весь мир · все юниты и обломки · серый: нет физических данных".into(),
        28=>match lab.tools.metric {0=>"Карта выключена".into(),1=>"Нагрев: синий 0 — красный 1000 ед.; серый — нет данных".into(),2=>"Влажность: синий 0% — красный 100%".into(),3=>"Синий — жидкость · жёлтый — сыпучее · серый — твёрдое".into(),4=>"Прочность: синий 0 — красный 500".into(),5=>"Плотность: синий 0 — красный 10 000 кг/м³".into(),6=>"Скорость: синий 0 — красный 5 м/с".into(),7=>"Деформация: синий 0 — красный 2000 ед.".into(),8=>"Горение: синий 0 — красный 40 тиков; серый — нет данных".into(),9=>"Вода: синий пусто — красный полный куб".into(),_=>"Материал: каждому ID соответствует свой цвет".into()},
        27=>format!("{} · ось {} · сторона {} · точка X {} Y {} Z {}",if lab.tools.section.enabled {"Разрез включён"}else{"Разрез выключен"},["X","Y","Z"][lab.tools.section.axis.min(2) as usize],if lab.tools.section.positive {"+"}else{"−"},lab.tools.section.point()[0],lab.tools.section.point()[1],lab.tools.section.point()[2]),
        26=>format!("Выбрано: {}",scenario::label(lab,lab.ui.scenario_input)),
        12=>{
            if let Some((_,text,_))=&lab.ui.editing {return format!("Ввод: {text} · Enter — применить · Esc — отмена");}
            if c.mode==constructor::Mode::Event {return format!("{} · ЛКМ — поставить · PgUp/PgDn — высота · Esc — отмена · затем F — пуск",lab.ui.event.and_then(|i|lab.events.get(i)).map_or("Воздействие",|e|e.name.as_str()));}
            if c.mode==constructor::Mode::Source {return "Размещение точки оружия: ЛКМ — задать источник · PgUp / PgDn — высота · Esc — отмена".into();}
            if matches!(c.mode,constructor::Mode::Place|constructor::Mode::Part|constructor::Mode::Move) {
                let state=c.hover.and_then(|_|c.preview.as_ref()).map_or("Наведите на испытательную площадку".into(),|p|p.issue.clone().unwrap_or("Можно разместить · ЛКМ".into()));
                let (turns,elevation)=if c.mode==constructor::Mode::Move {c.selected.and_then(|i|c.placed.get(i)).map_or((c.turns,c.elevation),|e|(e.turns,e.at[1]-lab.definition.layout.ground_level))}else{(c.turns,c.elevation)};
                format!("{}  ·  {}°  ·  Y {:+}  ·  Q/E — поворот, PgUp/PgDn — высота, ПКМ — отмена",state,turns as u16*90,elevation)
            } else if c.mode==constructor::Mode::Aim {
                "Выбор цели: нажмите на поверхность или объект · ЛКМ — задать цель · ПКМ / Esc — отмена".into()
            } else if lab.notice.starts_with("Лаборатория готова.")
                && (lab.ui.viewport_ready < 4 || lab.ui.ready_frames < 4) {
                "Подготовка сцены…".into()
            } else {lab.notice.clone()}
        },
        13 => {
            let total = filtered(lab).len();
            let pages = total.div_ceil(lab.ui.per_page.max(1));
            if pages > 1 { format!("БИБЛИОТЕКА  {}/{}", lab.ui.page + 1, pages) }
            else { "БИБЛИОТЕКА".into() }
        },
        15=>if filtered(lab).is_empty(){"Здесь пока пусто. Выберите другую категорию или нажмите «Новый элемент».".into()}else{String::new()},
        18=>if c.creating(){"Создание элемента: добавьте детали и сохраните сборку в «Мои элементы».".into()}else{format!("Объектов: {} · {}",c.placed.len(),if c.stand{"стенд включён"}else{"свободная сцена"})},
        _=>String::new()
    }
}

fn icon_bytes(name: &str) -> &'static [u8] {
    macro_rules! icons {($($n:literal),*)=>{match name {$($n=>include_bytes!(concat!("../../../../../../data/ui/icons/",$n,".rgba")),)*_=>include_bytes!("../../../../../../data/ui/icons/box.rgba")}};}
    icons!(
        "mouse-pointer-2",
        "move",
        "rotate-cw",
        "rotate-ccw",
        "box",
        "plus",
        "trash-2",
        "copy",
        "crosshair",
        "pipette",
        "play",
        "pause",
        "step-forward",
        "undo-2",
        "save",
        "folder-open",
        "flask-conical",
        "grid-3x3",
        "layers",
        "chevron-left",
        "chevron-right",
        "chevron-down",
        "x",
        "circle-help",
        "hammer",
        "tree-pine",
        "shield",
        "settings-2",
        "file-text",
        "camera",
        "search",
        "flame",
        "zap",
        "radiation",
        "sparkles",
        "bomb"
    )
}
fn event_image(
    pictures: &mut Pictures,
    images: &mut Assets<Image>,
    name: &'static str,
) -> Handle<Image> {
    if let Some((_, h)) = pictures.event_icons.iter().find(|(n, _)| *n == name) {
        return h.clone();
    }
    macro_rules! large {($($n:literal),*)=>{match name {$($n=>include_bytes!(concat!("../../../../../../data/ui/icons/large/",$n,".rgba")).as_slice(),)*_=>include_bytes!("../../../../../../data/ui/icons/large/bomb.rgba").as_slice()}};}
    let bytes = large!(
        "bomb",
        "radiation",
        "hammer",
        "zap",
        "flame",
        "sparkles",
        "crosshair",
        "layers"
    );
    let h = images.add(Image::new(
        Extent3d {
            width: 192,
            height: 192,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes.to_vec(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    ));
    pictures.event_icons.push((name, h.clone()));
    h
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync(
    mut commands: Commands,
    mut lab: ResMut<Laboratory>,
    windows: Query<&Window>,
    (mut scale, mut tones): (ResMut<UiScale>, Query<(&ControlText, &mut TextColor)>),
    templates: Option<Res<workbench::ghost::Templates>>,
    pictures: Option<ResMut<Pictures>>,
    mut images: ResMut<Assets<Image>>,
    mut icons: Query<
        (&Icon, &mut ImageNode),
        (Without<CardImage>, Without<Inspector>, Without<Help>),
    >,
    mut cards: Query<
        (&Card, &mut Node, &mut LabAction),
        (Without<Object>, Without<Inspector>, Without<Help>),
    >,
    mut card_images: Query<
        (&CardImage, &mut ImageNode, &mut Node),
        (
            Without<Icon>,
            Without<Card>,
            Without<Object>,
            Without<Inspector>,
            Without<Help>,
        ),
    >,
    mut card_names: Query<(&CardName, &mut Text), Without<ObjectName>>,
    mut objects: Query<
        (&Object, &mut Node),
        (Without<Card>, Without<Inspector>, Without<Help>),
    >,
    mut object_names: Query<(&ObjectName, &mut Text), Without<CardName>>,
    mut tabs: Query<(&Inspector, &mut Node), (Without<Card>, Without<Object>, Without<Help>)>,
    mut help: Query<
        &mut Node,
        (
            With<Help>,
            Without<Card>,
            Without<Object>,
            Without<Inspector>,
        ),
    >,
    (mut buttons, hovers): (
        Query<(Entity, &LabAction, Has<bevy::ui::InteractionDisabled>), Without<Card>>,
        Query<(&Card, &Interaction)>,
    ),
) {
    if !lab.active() {
        if let Some(previous) = lab.ui.scale.take() {
            scale.0 = previous;
        }
        return;
    }
    let Some(mut pictures) = pictures else {
        return;
    };
    if lab.ui.scale.is_none() {
        lab.ui.scale = Some(scale.0);
    }
    if let Ok(window) = windows.single() {
        let value = (window.width() / 1920.0).clamp(1.0, 1.75);
        if scale.0 != value {
            scale.0 = value;
        }
    }
    for (ControlText(action), mut colour) in &mut tones {
        let value = if !enabled(&lab, *action) { theme::MUTED.with_alpha(0.72) }
            else if selected(&lab, *action) && !matches!(action, LabAction::AiFocus(_)) { theme::FOCUS }
            else { action_ink(*action).unwrap_or(theme::TEXT) };
        if colour.0 != value {
            colour.0 = value;
        }
    }
    for (entity, action, disabled) in &mut buttons {
        let is_disabled = !enabled(&lab, *action);
        if is_disabled != disabled {
            if is_disabled {
                commands
                    .entity(entity)
                    .insert(bevy::ui::InteractionDisabled);
            } else {
                commands
                    .entity(entity)
                    .remove::<bevy::ui::InteractionDisabled>();
            }
        }
    }
    for (Icon(name), mut image) in &mut icons {
        let handle = if let Some((_, h)) = pictures.icons.iter().find(|(n, _)| n == name) {
            h.clone()
        } else {
            let h = images.add(Image::new(
                Extent3d {
                    width: 40,
                    height: 40,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                icon_bytes(name).to_vec(),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            ));
            pictures.icons.push((name, h.clone()));
            h
        };
        if image.color != theme::MUTED { image.color = theme::MUTED; }
        if image.image != handle {
            image.image = handle;
        }
    }
    let viewport = windows.single().ok().map(|w| w.size() / scale.0);
    let compact = viewport.is_some_and(|v| v.x < 1400. || v.y < 780.);
    let count = viewport.map_or(8, |v| {
        let right = if compact { 284. } else { 354. };
        // The card rail reserves its last 96 pixels for the two page controls.
        ((v.x - 12. - right - 96.) / 153.) as usize
    }).clamp(1, SLOTS);
    lab.ui.per_page = count;
    let list = filtered(&lab);
    lab.ui.page = lab.ui.page.min(list.len().saturating_sub(1) / count);
    let page = &list[(lab.ui.page * count).min(list.len())..];
    if let Some(i) = hovers
        .iter()
        .find(|(_, interaction)| **interaction == Interaction::Hovered)
        .and_then(|(Card(slot), _)| page.get(*slot))
    {
        let description = match lab.ui.category {
            7 => Some(lab.events[*i].description.clone()),
            8 | 9 | battle_ai::CATEGORY => Some(lab.experiments[*i].plan.description.clone()),
            _ => None,
        };
        if let Some(text) = description {
            if lab.notice != text {
                lab.notice = text;
            }
        }
    }
    // Only one missing asset thumbnail per frame; reuse exact cached template geometry.
    let mut missing = false;
    if let Some(templates) = templates.as_ref().filter(|_| lab.ui.category < 7) {
        if let Some(element) = page
            .iter()
            .take(count)
            .map(|i| &lab.constructor.catalog[*i])
            .find(|e| !pictures.assets.iter().any(|(cached, _)| cached == *e))
        {
            missing = true;
            let h = images.add(visuals::service_thumbnail(element, &templates));
            pictures.assets.push((element.clone(), h));
        }
    }
    if matches!(lab.ui.category, 8 | 9 | battle_ai::CATEGORY) {
        if let Some(templates) = templates.as_ref() {
            if let Some(i) = page
                .iter()
                .take(count)
                .find(|i| !pictures.scenarios.iter().any(|(cached, _)| cached == *i))
            {
                missing = true;
                let e = &lab.experiments[*i];
                let element = Element {
                    id: e.id.clone(),
                    name: e.plan.name.clone(),
                    category: Category::Custom,
                    blocks: e.layout.blocks.clone(),
                    units: e.layout.units.clone(),
                    unit_yaws: e.layout.unit_yaws.clone(),
                    shields: e.layout.shields.clone(),
                };
                let h = if element.blocks.is_empty()
                    && element.units.is_empty()
                    && element.shields.is_empty()
                {
                    event_image(&mut pictures, &mut images, "layers")
                } else {
                    images.add(visuals::service_thumbnail(&element, templates))
                };
                pictures.scenarios.push((*i, h));
            }
        }
    }
    lab.ui.ready_frames = if missing {
        0
    } else {
        lab.ui.ready_frames.saturating_add(1)
    };
    for (Card(slot), mut node, mut action) in &mut cards {
        let i = page.get(*slot).filter(|_| *slot < count).copied();
        display(
            &mut node,
            if i.is_some() {
                Display::Flex
            } else {
                Display::None
            },
        );
        if let Some(i) = i {
            let value = match lab.ui.category {
                7 => LabAction::PickEvent(i),
                8 | 9 | battle_ai::CATEGORY => LabAction::Experiment(i),
                _ => LabAction::PickCatalog(i),
            };
            if *action != value {
                *action = value;
            }
        }
    }
    for (CardImage(slot), mut image, mut node) in &mut card_images {
        let height = px(if compact { 44 } else if matches!(lab.ui.category, 8 | 9 | battle_ai::CATEGORY) { 74 } else { 94 });
        if node.height != height {
            node.height = height;
        }
        let empty = matches!(lab.ui.category, 8 | 9 | battle_ai::CATEGORY)
            && page.get(*slot).is_some_and(|i| {
                let e = &lab.experiments[*i];
                e.layout.blocks.is_empty()
                    && e.layout.units.is_empty()
                    && e.layout.shields.is_empty()
            });
        let width = match lab.ui.category {
            7 => px(94),
            8 | 9 | battle_ai::CATEGORY => px(if empty { 74 } else { 106 }),
            _ => percent(100),
        };
        if node.width != width {
            node.width = width;
        }
        let alignment = if lab.ui.category >= 7 {
            AlignSelf::Center
        } else {
            AlignSelf::Auto
        };
        if node.align_self != alignment {
            node.align_self = alignment;
        }
        let handle = if lab.ui.category == 7 {
            page.get(*slot).map(|i| {
                let name = events::icon(&lab.events[*i].icon);
                event_image(&mut pictures, &mut images, name)
            })
        } else if matches!(lab.ui.category, 8 | 9 | battle_ai::CATEGORY) {
            page.get(*slot).and_then(|i| {
                pictures
                    .scenarios
                    .iter()
                    .find(|(cached, _)| cached == i)
                    .map(|(_, h)| h.clone())
            })
        } else {
            page.get(*slot)
                .and_then(|i| {
                    pictures
                        .assets
                        .iter()
                        .find(|(e, _)| e == &lab.constructor.catalog[*i])
                })
                .map(|(_, h)| h.clone())
        };
        let handle = handle.unwrap_or_default();
        if image.image != handle || image.color != if handle == Handle::default() { Color::NONE } else { Color::WHITE } {
            optical_ui::preview_image(&mut image, handle);
        }
    }
    for (CardName(slot), mut text) in &mut card_names {
        let value = page.get(*slot).map_or("", |i| match lab.ui.category {
            7 => lab.events[*i].name.as_str(),
            8 | 9 | battle_ai::CATEGORY => lab.experiments[*i].plan.name.as_str(),
            _ => lab.constructor.catalog[*i].name.as_str(),
        });
        if text.0 != value {
            **text = value.to_string();
        }
    }
    for (Object(i), mut node) in &mut objects {
        display(
            &mut node,
            if lab.constructor.placed.get(*i).is_some() {
                Display::Flex
            } else {
                Display::None
            },
        );
    }
    for (ObjectName(i), mut text) in &mut object_names {
        let value = lab
            .constructor
            .placed
            .get(*i)
            .map_or(String::new(), |e| format!("{} · {}", i + 1, e.element.name));
        if text.0 != value {
            **text = value;
        }
    }
    for (Inspector(i), mut node) in &mut tabs {
        display(
            &mut node,
            if section_visible(&lab, *i) {
                Display::Flex
            } else {
                Display::None
            },
        );
    }
    for mut node in &mut help {
        display(
            &mut node,
            if lab.ui.help {
                Display::Flex
            } else {
                Display::None
            },
        );
    }
}

pub(super) fn watch_team_text(team: &training::BattleTeam, side: usize, candidate: Option<usize>, selected_role: &str) -> String {
    let name = ["Синие", "Красные"][side];
    let role = match candidate {
        Some(candidate) if candidate == side => format!(" · {selected_role}"),
        Some(_) => " · соперник".into(),
        None => String::new(),
    };
    format!("{name}{role} · {}/{} в строю · {} с орудием · урон {:.0}%",
        team.alive, team.units, team.armed, team.damage() * 100.0)
}

pub(super) fn watch_text(lab: &Laboratory, label: u8) -> String {
    let Some(sample) = &lab.training_sample else { return String::new() };
    let state = &lab.training_watch;
    if label == 47 {
        let detail = if !state.error.is_empty() {
            state.error.clone()
        } else if state.loading {
            format!("{} · Загружаю запись…", state.phase)
        } else if state.waiting {
            format!("{} · Жду следующую запись…", state.phase)
        } else if lab.replay.comparison_pause && !lab.replay.playing {
            "Пауза для сравнения".into()
        } else {
            state.phase.clone()
        };
        let detail = if sample.live() || sample.archived() || !state.live_run || !state.error.is_empty() {
            detail
        } else if sample.follow {
            format!("Следим за новыми записями · {detail}")
        } else {
            format!("Выбрана вручную · {detail}")
        };
        let detail = if sample.context.is_empty() || !state.error.is_empty() {
            detail
        } else {
            format!("{} · {detail}", sample.context)
        };
        return if state.skipped > 0 {
            format!("{detail} · пропущено +{}", state.skipped)
        } else {
            detail
        };
    }
    match label {
        46 if sample.live() => {
            let source = if lab.replay.live_unsealed() { "Прямой эфир" } else { "Запись эфира" };
            format!("{source} · {}", training::clean_watch_label(&sample.label))
        }
        46 if sample.probe.is_some() => format!("{} · {}", if sample.rules_control { "Правила" } else { "Пробный бой" },
                                               training::clean_watch_label(&sample.label)),
        46 if sample.walking && sample.verification => format!("Проверочный проход · {}", training::clean_watch_label(&sample.label)),
        46 if sample.verification => format!("Проверочный бой · {}", training::clean_watch_label(&sample.label)),
        46 if state.current > 0 => format!(
            "{} {} / {} · {}",
            if sample.archived() { "Проверка" } else if sample.league { "Матч лиги" } else { "Учебная запись" },
            state.current,
            state.total,
            training::clean_watch_label(&sample.label)
        ),
        46 => training::clean_watch_label(&sample.label),
        49 if !state.metric.is_empty() => format!("Прогон · {}", state.metric),
        60 if sample.walking && state.error.is_empty() => {
            let elapsed = lab.replay.position.zip(lab.replay.bounds())
                .and_then(|(tick, (start, _))| tick.checked_sub(start));
            let reason = elapsed.and_then(|tick| state.walking_reason(tick));
            match (walking_recovery_action(&lab.replay, sample.walking_goal), reason) {
                (Some(action), Some(reason)) => format!("Команда шагоходу · {action} · {reason}"),
                (Some(action), None) => format!("Команда шагоходу · {action}"),
                (None, Some(reason)) => reason.into(),
                (None, None) => String::new(),
            }
        }
        48 if sample.live() && lab.replay.live_unsealed() => {
            lab.replay.bounds().map_or_else(String::new, |(start, available)| {
                let current = lab.replay.position.unwrap_or(start).saturating_sub(start);
                let mut text = format!("Кадр {current} · тренер на тике {}", available.saturating_sub(start));
                if let Some(reward) = state.live_reward {
                    text.push_str(&format!(" · текущая награда {reward:+.3}"));
                }
                text
            })
        }
        48 => match (lab.replay.target, lab.replay.bounds()) {
            (None, Some((start, end))) if !lab.replay.recording => {
                format!(
                    "Тик {} / {}",
                    lab.replay.position.unwrap_or(start).saturating_sub(start),
                    end.saturating_sub(start)
                )
            }
            _ => lab.replay.text(lab.replay.position.unwrap_or(0)),
        },
        _ => String::new(),
    }
}

fn walking_recovery_action(replay: &super::replay::Replay, goal: Option<[i32; 2]>) -> Option<String> {
    use sim_core::blast::battle::{commands::Command, Order};
    let tape = replay.tape.as_ref()?;
    let tick = replay.position?;
    let before = tape.records.partition_point(|record| record.assigned_tick < tick);
    let record = tape.records[..before].iter().rfind(|record| training::walking_command(record))?;
    let Command::Order { order, destination, .. } = record.command else {
        return None;
    };
    let applied = record.assigned_tick.saturating_sub(tape.start) + 1;
    let action = match order {
        Order::Move => {
            let [x, z] = destination?;
            if goal == Some([x, z]) {
                "Идти к цели".into()
            } else {
                let action = if goal.is_some() { "Обход через" } else { "Идти к точке" };
                format!("{action} [{x}, {z}]")
            }
        }
        Order::Pilot { throttle, turn, .. } => {
            match (throttle, turn) {
                (-1, _) => "Отойти назад",
                (0, -1) => "Повернуть влево на месте",
                (0, 1) => "Повернуть вправо на месте",
                (1, -1) => "Шаг вперёд с поворотом влево",
                (1, 1) => "Шаг вперёд с поворотом вправо",
                _ => return None,
            }.into()
        }
        _ => return None,
    };
    Some(format!("{action} · кадр {applied}"))
}

pub fn capture_ready(lab: &Laboratory) -> bool {
    if lab.training_capture { return lab.training_capture_ready && lab.ui.viewport_ready >= 4; }
    if matches!(
        std::env::var("RTS_LAB_CAPTURE_CASE").as_deref(),
        Ok("replay-effects" | "section-unit-laser")
    ) && lab.ui.ready_frames < 24
    {
        return false;
    }
    !lab.active()
        || (!lab.tools.flight.profile
            && lab.replay.target.is_none()
            && lab.ui.ready_frames
                >= if lab.tools.metric > 0 && !lab.tools.section.enabled {
                    20
                } else {
                    4
                }
            && lab.ui.viewport_ready >= 4)
}
/// Explicit screenshot fixtures only; never used by a normal interactive session.
pub fn capture_fixture(lab: &mut Laboratory) -> bool {
    let Ok(case) = std::env::var("RTS_LAB_CAPTURE_CASE") else {
        return false;
    };
    if matches!(
        case.as_str(),
        "ml-training"
            | "ml-training-population"
            | "ml-training-matches"
            | "ml-training-reports"
            | "ml-training-courses"
            | "ml-training-compare"
            | "ml-training-spatial"
            | "ml-training-settings"
            | "ml-training-battle-live"
            | "ml-training-battle-watch"
            | "ml-training-probes"
            | "ml-training-unseen"
            | "ml-training-looplab"
            | "ml-training-looplab-replay"
            | training::CAPTURE_LOOPLAB_LIVE
            | training::CAPTURE_LOOPLAB_STOP
            | training::CAPTURE_LOOPLAB_FOLLOW
    ) {
        lab.training_capture = true;
        lab.training_open = true;
        return true;
    }
    let ai_case = case.strip_suffix("-target").unwrap_or(&case);
    let ai_fixture = std::iter::once(ai_case).chain(
        ["-ready", "-profiles", "-history-overview", "-history", "-overview", "-changes", "-limit", "-complete"]
            .into_iter().filter_map(|suffix| ai_case.strip_suffix(suffix))
    ).find_map(|id| lab.experiments.iter().position(|e| e.id == id && battle_ai::is_scenario(&e.plan)));
    if let Some(index) = ai_fixture {
        experiments::select(lab, index).expect("AI comparison fixture");
        lab.ui.category = battle_ai::CATEGORY;
        if ai_case.ends_with("-ready") {
            lab.ui.tab = battle_ai::DECISIONS;
        }
        return true;
    }
    if matches!(
        case.as_str(),
        "section-unit" | "section-unit-metric" | "unit-metric" | "section-unit-laser"
    ) {
        let c = &mut lab.constructor;
        let tank = c
            .catalog
            .iter()
            .find(|e| e.id == "tank")
            .expect("tank catalog")
            .clone();
        c.placed.clear();
        c.selected = None;
        c.base = None;
        c.stand = false;
        c.placed.push(modding::laboratory::catalog::Placed {
            element: tank,
            at: [384, 16, 336],
            turns: 0,
        });
        let centre = Vec3::new(384.0, 24.0, 336.0);
        lab.tools.flying = true;
        lab.tools.camera = Some(
            Transform::from_translation(centre + Vec3::new(-35.0, 30.0, 55.0))
                .looking_at(centre, Vec3::Y),
        );
        lab.ui.tab = 30;
        return true;
    }
    if case == "melt-steel"
        || case == "metric-section"
        || case == "metric-surface"
        || case == "metric-live"
        || case == "metric-fragment"
        || case == "replay-ui"
        || case == "replay-effects"
    {
        let c = &mut lab.constructor;
        c.placed.clear();
        c.selected = None;
        c.base = None;
        c.stand = false;
        c.placed.push(modding::laboratory::catalog::Placed {
            element: modding::laboratory::catalog::Element {
                id: "melt-capture".into(),
                name: "Стальная плита".into(),
                category: Category::Custom,
                blocks: vec![RangeBlock {
                    min: [0; 3],
                    max: [4, 30, 30],
                    material: 3,
                }],
                units: vec![],
                unit_yaws: vec![],
                shields: vec![],
            },
            at: [384, 16, 330],
            turns: 0,
        });
        let centre = Vec3::new(384.0, 31.0, 345.0);
        lab.tools.flying = true;
        lab.tools.camera = Some(
            Transform::from_translation(centre + Vec3::new(-52.0, 38.0, 62.0))
                .looking_at(centre, Vec3::Y),
        );
        lab.ui.tab = if case.starts_with("metric-") {
            30
        } else if case.starts_with("replay-") {
            31
        } else {
            3
        };
        return true;
    }
    if ["collector-before", "collector-after", "collector-profile"].contains(&case.as_str()) {
        let index = lab
            .experiments
            .iter()
            .position(|e| e.id == "crawler-salvage")
            .unwrap();
        experiments::select(lab, index).expect("collector capture fixture");
        lab.ui.tab = 3;
        return true;
    }
    if ["dune-before", "dune-during", "dune-after", "dune-profile"].contains(&case.as_str()) {
        let index = lab
            .experiments
            .iter()
            .position(|e| e.id == "dune-rockfall")
            .unwrap();
        experiments::select(lab, index).expect("dune capture fixture");
        lab.ui.tab = 3;
        return true;
    }
    if case.starts_with("walk-xray-") {
        let id = match case.as_str() {
            "walk-xray-wrecks" => "walk-wrecks",
            "walk-xray-bridge" => "walk-bridge-2v2",
            "walk-xray-limp" => "walk-limp",
            "walk-xray-stairs" => "walk-stairs",
            "walk-xray-slalom" => "walk-slalom",
            _ => "walk-boulders",
        };
        let index = lab.experiments.iter().position(|e| e.id == id).unwrap();
        experiments::select(lab, index).expect("walk xray fixture");
        lab.ui.category = locomotion::CATEGORY_TRAVERSAL;
        lab.ui.tab = locomotion::TAB_LOCOMOTION;
        lab.locomotion.enable_full_xray(true);
        lab.locomotion.time_scale_milli = 100;
        return true;
    }
    if [
        "water-gravity-before",
        "water-gravity-during",
        "water-gravity-after",
        "water-gravity-profile",
    ]
    .contains(&case.as_str())
    {
        let index = lab
            .experiments
            .iter()
            .position(|e| e.id == "water-fall")
            .unwrap();
        experiments::select(lab, index).expect("water gravity fixture");
        lab.ui.tab = 3;
        return true;
    }
    if ![
        "overview",
        "valid",
        "invalid",
        "help",
        "results",
        "weapon",
        "draft",
        "block",
        "aim",
        "sources",
        "settings",
        "number",
        "bound",
        "error",
        "events",
        "scenarios",
        "collapse-kit",
        "event-preview",
        "material-scene",
        "material-catalog",
        "material-result",
        "water-scene",
        "water-result",
        "water-float",
        "physics-tools",
        "physics-wetting",
        "physics-dome",
        "physics-devices",
        "physics-glass",
        "physics-erosion",
        "material-object",
        "material-stand",
        "voxel-inspector",
        "voxel-editor",
        "live-tools",
        "he-fragments-flight",
        "he-fragments-heat-flight",
        "he-fragments-landed",
        "fragment-inspector",
        "surround",
        "fps-laser",
        "fps-water",
        "fps-menu",
        "fps-overview",
        "fps-profile",
        "fps-water-profile",
        "fps-fire",
        "fps-fire-profile",
        "fps-mg-profile",
        "fps-he-profile",
        "fps-ap-profile",
    ]
    .contains(&case.as_str())
    {
        return false;
    }
    let c = &mut lab.constructor;
    c.stand = false;
    c.placed.clear();
    for (id, at) in [
        ("tank", [272, 16, 320]),
        ("bunker", [384, 16, 400]),
        ("tree", [416, 16, 288]),
    ] {
        if let Some(element) = c.catalog.iter().find(|e| e.id == id).cloned() {
            c.placed.push(modding::laboratory::catalog::Placed {
                element,
                at,
                turns: 0,
            });
        }
    }
    c.selected = Some(0);
    c.revision += 1;
    if case == "fragment-inspector" {
        c.placed.clear();
        c.selected = None;
        c.base = None;
        c.stand = false;
        c.mode = constructor::Mode::Inspect;
        lab.ui.tab = 14;
        return true;
    }
    if case.starts_with("he-fragments-") {
        c.placed.clear();
        c.selected = None;
        c.base = None;
        c.stand = false;
        c.placed.push(modding::laboratory::catalog::Placed {
            element: modding::laboratory::catalog::Element {
                id: "he-fragments-check".into(),
                name: "Бетонная мишень".into(),
                category: Category::Custom,
                blocks: vec![RangeBlock {
                    min: [0; 3],
                    max: [16, 12, 16],
                    material: 2,
                }],
                units: vec![],
                unit_yaws: vec![],
                shields: vec![],
            },
            at: [384, 16, 336],
            turns: 0,
        });
        let centre = Vec3::new(392.0, 18.0, 344.0);
        lab.tools.flying = true;
        lab.tools.camera = Some(
            Transform::from_translation(centre + Vec3::new(48.0, 38.0, 50.0))
                .looking_at(centre, Vec3::Y),
        );
        lab.ui.tab = 3;
        return true;
    }
    if case == "block" {
        c.placed[0].element = c
            .catalog
            .iter()
            .find(|e| e.blocks.len() == 1 && e.units.is_empty() && e.shields.is_empty())
            .unwrap()
            .clone();
    }
    if case == "draft" {
        c.action(LabAction::Create, &lab.definition, &mut lab.recipe)
            .unwrap();
        c.mode = constructor::Mode::Part;
        lab.ui.capture_at = Some([384, 16, 320]);
    }
    if case == "aim" {
        c.mode = constructor::Mode::Aim;
    }
    if case == "valid" || case == "invalid" {
        c.choice = c.catalog.iter().position(|e| e.id == "tank").unwrap();
        c.mode = constructor::Mode::Place;
        c.turns = 1;
        lab.ui.capture_at = Some(if case == "valid" {
            [384, 16, 208]
        } else {
            [272, 16, 320]
        });
    }
    if case == "material-object" || case == "material-stand" {
        if case == "material-object" {
            c.action(LabAction::PickObject(1), &lab.definition, &mut lab.recipe)
                .unwrap();
        } else {
            c.placed.clear();
            c.selected = None;
            c.stand = true;
            c.base = None;
            c.mode = constructor::Mode::Select;
        }
        c.action(LabAction::PickMaterial(5), &lab.definition, &mut lab.recipe)
            .unwrap();
        if case == "material-object" {
            c.action(LabAction::ApplyMaterial, &lab.definition, &mut lab.recipe)
                .unwrap();
        }
        lab.ui.tab = 1;
    }
    if case == "voxel-editor" {
        c.selected = Some(1);
        c.action(LabAction::BeginVoxelEdit, &lab.definition, &mut lab.recipe)
            .unwrap();
        let item = &c.placed[1];
        let b = item
            .element
            .blocks
            .iter()
            .find(|b| b.material != 0)
            .unwrap();
        let at = modding::laboratory::catalog::voxels::world_cell(item, b.min);
        for (p, tool, mat) in [
            (at, modding::laboratory::catalog::voxels::Tool::Paint, 3),
            (
                [at[0], at[1] + 1, at[2]],
                modding::laboratory::catalog::voxels::Tool::Erase,
                3,
            ),
            (
                [at[0] - 1, at[1], at[2]],
                modding::laboratory::catalog::voxels::Tool::Add,
                5,
            ),
        ] {
            c.stage_voxel_cells(std::collections::BTreeSet::from([p]), tool, mat)
                .unwrap();
            c.action(LabAction::VoxelStroke, &lab.definition, &mut lab.recipe)
                .unwrap();
        }
        lab.tools.selected = Some(at);
        lab.tools.probe_direction = Some(Vec3::new(6.0, -5.0, 6.0).normalize());
        let centre = Vec3::from(at.map(|v| v as f32)) + Vec3::splat(0.5);
        lab.tools.camera = Some(
            Transform::from_translation(centre + Vec3::new(-6.0, 5.0, -6.0).normalize() * 10.0)
                .looking_at(centre, Vec3::Y),
        );
        lab.tools.flying = true;
        lab.ui.tab = 17;
    }
    if case == "voxel-inspector" {
        c.selected = None;
        c.mode = constructor::Mode::Inspect;
        lab.ui.tab = 14;
        let item = &c.placed[1];
        let block = item
            .element
            .blocks
            .iter()
            .find(|b| b.material != 0)
            .unwrap();
        lab.tools.selected = Some(std::array::from_fn(|a| item.at[a] + block.min[a]));
        lab.tools.probe_direction = Some(Vec3::new(6.0, -5.0, 6.0).normalize());
        tools::inspector::focus(lab);
        lab.tools.probe_stamp = None;
    }
    lab.ui.help = case == "help";
    if case == "weapon" {
        lab.ui.tab = 2;
    }
    if case == "results" {
        lab.ui.tab = 3;
    }
    if ["sources", "settings", "number", "bound", "error"].contains(&case.as_str()) {
        sources::ensure(lab).unwrap();
        let mut second = sources::active(lab).unwrap().clone();
        second.name = "Источник 2".into();
        second.at = [320, 72, 256];
        second.power_milli = 2750;
        lab.constructor.workspace.sources.push(second);
        lab.constructor.workspace.selected = 1;
        lab.ui.tab = if case == "settings" || case == "error" {
            9
        } else if case == "number" {
            2
        } else {
            10
        };
        if case == "number" {
            // Exercise replacement at the input length limit in native captures.
            lab.ui.editing = Some((0, "11111111111111111111".into(), false));
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(KeyCode::ControlLeft);
            keys.press(KeyCode::KeyA);
            parameters::keyboard(lab, &mut keys);
            for key in [
                KeyCode::Digit2,
                KeyCode::Period,
                KeyCode::Digit7,
                KeyCode::Digit5,
            ] {
                keys.press(key);
                parameters::keyboard(lab, &mut keys);
            }
        }
        if case == "error" {
            lab.ui.editing = Some((20, "1001".into(), false));
            lab.ui.edit_error = Some("Размер: кратный 16, стороны 256–2048, высота 128–512".into());
        }
        if case == "bound" {
            sources::active_mut(lab).unwrap().binding = Some(0);
        }
    }
    if case == "events" || case == "event-preview" {
        lab.ui.category = 7;
    }
    if case == "scenarios" {
        lab.ui.category = 8;
    }
    if case == "material-scene" || case == "material-catalog" || case == "material-result" {
        let index = lab
            .experiments
            .iter()
            .position(|e| e.id == "rock-sand")
            .unwrap();
        experiments::select(lab, index).unwrap();
        lab.ui.category = 8;
        lab.ui.page = 2;
        lab.ui.tab = 3;
    }
    if case == "water-scene" || case == "water-result" || case == "water-float" {
        let id = if case == "water-float" {
            "water-float"
        } else {
            "water-fall"
        };
        let index = lab.experiments.iter().position(|e| e.id == id).unwrap();
        experiments::select(lab, index).unwrap();
        lab.ui.category = 8;
        lab.ui.page = filtered(lab).len().saturating_sub(1) / 8;
        lab.ui.tab = 3;
    }
    if case.starts_with("physics-") {
        let id = match case.as_str() {
            "physics-dome" => "buried-dome",
            "physics-devices" => "drill-crawler",
            "physics-glass" => "vitrification",
            "physics-erosion" => "water-erosion",
            _ => "wetting",
        };
        let index = lab.experiments.iter().position(|e| e.id == id).unwrap();
        experiments::select(lab, index).unwrap();
        lab.ui.category = 8;
        lab.ui.page = filtered(lab).len().saturating_sub(1) / 8;
        lab.ui.tab = if case == "physics-tools" { 16 } else { 3 };
    }
    if case == "collapse-kit" || case == "event-preview" {
        lab.constructor.placed.clear();
        let element = lab
            .constructor
            .catalog
            .iter()
            .find(|e| e.id == "collapse-tower")
            .unwrap()
            .clone();
        lab.constructor
            .placed
            .push(modding::laboratory::catalog::Placed {
                element,
                at: [384, 16, 336],
                turns: 0,
            });
        sources::ensure(lab).unwrap();
        let source = sources::active_mut(lab).unwrap();
        source.name = "Подрыв опоры".into();
        source.detonate = true;
        source.at = [384, 28, 336];
        source.target = source.at;
        source.power_milli = 500;
        lab.ui.tab = 2;
        lab.ui.category = 7;
        if case == "event-preview" {
            lab.constructor.mode = constructor::Mode::Event;
            lab.ui.event = Some(4);
            lab.ui.capture_at = Some([384, 28, 336]);
        }
    }
    true
}

pub fn enabled(lab: &Laboratory, a: LabAction) -> bool {
    if a == LabAction::Training { return true; }
    if let LabAction::Watch(training::WatchAction::Decision(forward)) = a {
        return training::decision_target(lab, forward).is_some();
    }
    if let LabAction::Watch(training::WatchAction::TacticChoice(slot)) = a {
        return training::tactic_choice_target(lab, slot).is_some();
    }
    if let LabAction::Watch(training::WatchAction::SupportFrame(forward)) = a {
        return training::support_frame_target(lab, forward).is_some();
    }
    if a == LabAction::Watch(training::WatchAction::SupportEvent) {
        return training::support_event_target(lab).is_some();
    }
    if let LabAction::Watch(action) = a {
        return lab.training_sample.is_some() && lab.training_watch.allows(action);
    }
    if matches!(a, LabAction::ToolbarPage(_)) { return true; }
    if !lab.constructor.voxel_allowed(a) && !lab.watch_playback_action(a) {
        return false;
    }
    if !live_tools::allowed(lab, a) {
        return false;
    }
    if a == LabAction::BeginVoxelEdit {
        return lab.constructor.can_voxel_edit();
    }
    let c = &lab.constructor;
    match a {
        LabAction::Fire if battle_ai::active(lab) => lab.shots == 0 && lab.launch.is_empty(),
        LabAction::AiPlay => battle_ai::active(lab) && !lab.battle_ai.finished() && lab.replay.position.is_none(),
        LabAction::Pause | LabAction::Step if battle_ai::active(lab) && lab.replay.position.is_none() =>
            lab.shots > 0 && !lab.battle_ai.finished(),
        LabAction::AiStepDecision => battle_ai::active(lab) && lab.replay.position.is_none() && !lab.replay.recording
            && (if lab.shots == 0 { lab.launch.is_empty() } else { lab.battle_ai.enabled(a) }),
        LabAction::AiSetting(_, _) | LabAction::AiSwap | LabAction::AiFocus(_) | LabAction::AiActor(_, _) | LabAction::AiNext | LabAction::AiCandidate(_)
        | LabAction::AiHistory(_) | LabAction::AiChange(_) | LabAction::AiSeek(_) | LabAction::AiOverlay | LabAction::AiOverview | LabAction::AiSave => battle_ai::active(lab) && lab.battle_ai.enabled(a),
        LabAction::Tab(battle_ai::TAB | battle_ai::DECISIONS) => battle_ai::active(lab),
        LabAction::ReplayStart => !lab.replay.recording,
        LabAction::ReplayStop => lab.replay.recording,
        LabAction::ReplaySave => lab.replay.bounds().is_some() && !lab.replay.live_unsealed(),
        LabAction::ReplayOpen => !lab.replay.recording,
        LabAction::ReplayBrowse(_) => !lab.replay.recording,
        LabAction::ReplayPlay => lab.replay.can_play(),
        LabAction::Pause if lab.replay.live_waiting() => true,
        LabAction::Pause | LabAction::Step if lab.replay.position.is_some() => lab.replay.can_play(),
        LabAction::ReplayLeave => lab.replay.position.is_some() || lab.replay.target.is_some(),
        LabAction::ReplaySeek(_) | LabAction::ReplayJump(_) =>
            lab.replay.bounds().is_some() && !lab.replay.live_unsealed(),
        LabAction::LiveTool(_)
        | LabAction::LivePoint
        | LabAction::LivePower(_)
        | LabAction::LiveCapture
        | LabAction::LiveSpeed(_)
        | LabAction::LiveLook(_)
        | LabAction::LiveFov(_)
        | LabAction::Tab(21) => lab.tools.live,
        LabAction::VoxelUndo => c.voxel_can_undo(false),
        LabAction::VoxelRedo => c.voxel_can_undo(true),
        LabAction::VoxelTool(_) | LabAction::VoxelFinish(_) => c.voxel_editing(),
        LabAction::SavePart => c.selected.is_some(),
        LabAction::Tab(17) => c.voxel_editing() || c.can_voxel_edit(),
        LabAction::ReturnConstruction => c.can_return(),
        LabAction::PickEvent(i) | LabAction::PlaceEvent(i, _) => {
            i < lab.events.len() && c.workspace.sources.len() < 32
        }
        LabAction::LocalCharge(local) => {
            sources::active(lab).is_some_and(|s| !local || s.config.delivery == Delivery::Blast)
        }
        LabAction::ApplyNumber | LabAction::CancelNumber => lab.ui.editing.is_some(),
        LabAction::EditNumber(id) | LabAction::AdjustNumber(id, _) if matches!(id,0..=15|40..=54) => {
            sources::active(lab).is_some()
        }
        LabAction::AddSource => {
            c.workspace.sources.len() < 32 && !c.base.as_ref().is_some_and(|b| b.battle)
        }
        LabAction::Source(i) => i < c.workspace.sources.len(),
        LabAction::RemoveSource => {
            !c.workspace.sources.is_empty()
                && (c.experiment.is_some() || c.workspace.sources.len() > 1)
        }
        LabAction::BindSource(true) => {
            c.selected
                .is_some_and(|i| !c.placed[i].element.units.is_empty())
                && sources::active(lab).is_some()
        }
        LabAction::SourcePosition | LabAction::BindSource(false) => sources::active(lab).is_some(),
        LabAction::Delete | LabAction::Duplicate | LabAction::MoveAt(_) => editing(lab).is_some(),
        LabAction::PickObject(i) => i < c.placed.len(),
        LabAction::Form(_) | LabAction::Thickness | LabAction::Strength => {
            c.stand && c.base.is_none()
        }
        LabAction::ApplyMaterial => c.can_apply_material(),
        LabAction::ApplySize => single_block(lab),
        LabAction::Split => {
            editing(lab).is_some_and(|e| e.blocks.len() + e.units.len() + e.shields.len() > 1)
        }
        LabAction::Move(_, _) => {
            c.selected.is_some()
                && !matches!(
                    c.mode,
                    constructor::Mode::Place
                        | constructor::Mode::Part
                        | constructor::Mode::Drill
                        | constructor::Mode::Crawler
                        | constructor::Mode::Collector
                )
        }
        LabAction::Tool(1) => c.selected.is_some(),
        LabAction::Turn(_) => {
            c.selected.is_some()
                || matches!(
                    c.mode,
                    constructor::Mode::Place
                        | constructor::Mode::Part
                        | constructor::Mode::Drill
                        | constructor::Mode::Crawler
                        | constructor::Mode::Collector
                )
        }
        LabAction::Elevation(_) => {
            c.selected.is_some()
                || matches!(
                    c.mode,
                    constructor::Mode::Place
                        | constructor::Mode::Part
                        | constructor::Mode::Source
                        | constructor::Mode::Event
                        | constructor::Mode::Brush
                        | constructor::Mode::Erase
                        | constructor::Mode::Drill
                        | constructor::Mode::Crawler
                        | constructor::Mode::Collector
                )
        }
        LabAction::SaveElement => c.creating() && !c.placed.is_empty(),
        LabAction::CancelCreate => c.creating(),
        LabAction::Create => !c.creating(),
        LabAction::Page(delta) => {
            if delta < 0 {
                lab.ui.page > 0
            } else {
                lab.ui
                    .page
                    .saturating_add(1)
                    .saturating_mul(lab.ui.per_page)
                    < filtered(lab).len()
            }
        }
        _ => true,
    }
}

fn display(node: &mut Mut<'_, Node>, value: Display) {
    if node.display != value {
        node.display = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metric_legend_describes_global_coverage_and_unknown_values() {
        let mut lab = Laboratory::new(false);
        lab.tools.metric = 6;
        lab.tools.metric_scale = 4;
        assert!(text(&lab, 28).contains("5 м/с"));
        assert!(text(&lab, 29).contains("Весь мир"));
        assert!(text(&lab, 29).contains("все юниты и обломки"));
        assert!(!section_visible(&lab, 23));
    }
    #[test]
    fn scenario_and_device_panels_show_only_applicable_fields() {
        use modding::laboratory::experiments::{Input, Plan};
        let mut lab = Laboratory::new(false);
        lab.constructor.experiment = Some(Plan {
            name: "Проверка".into(),
            description: String::new(),
            duration_ticks: 10,
            inputs: vec![
                Input::FreeControl,
                Input::Move {
                    actor: 0,
                    to: [80, 80],
                },
                Input::Pilot {
                    actor: 0,
                    throttle: 1,
                    turn: 0,
                    aim: [80, 16, 80],
                    fire: false,
                },
            ],
        });
        lab.ui.tab = 24;
        assert!(section_visible(&lab, 24));
        assert!(!section_visible(&lab, 25));
        assert!(!section_visible(&lab, 22));
        assert!(!section_visible(&lab, 26));
        assert!(!section_visible(&lab, 27));
        lab.ui.scenario_input = 1;
        assert!(section_visible(&lab, 26));
        assert!(section_visible(&lab, 27));
        assert!(!section_visible(&lab, 28));
        lab.ui.scenario_input = 2;
        assert!(section_visible(&lab, 28));
        lab.ui.tab = 25;
        assert!(section_visible(&lab, 25));
        assert!(!section_visible(&lab, 24));
        assert!(!section_visible(&lab, 29));
    }
    #[test]
    fn laboratory_docks_filter_cards_and_switch_tabs_without_rebuilding_the_world() {
        let mut app = super::super::integration_tests::app();
        app.init_resource::<UiScale>()
            .init_resource::<Assets<Image>>()
            .add_systems(Startup, |mut commands: Commands| {
                let camera = commands.spawn_empty().id();
                build(&mut commands, camera, &TextFont::default());
            })
            .add_systems(
                Update,
                (super::super::refresh, sync, parameters::sync)
                    .chain()
                    .after(super::super::actions),
            );
        super::super::integration_tests::enter(&mut app);
        assert_eq!(
            app.world()
                .resource::<Laboratory>()
                .viewport_margins(Vec2::new(3840.0, 2160.0)),
            Some([234.5, 556.5, 458.5, 619.5])
        );
        let before = app.world().resource::<Scene>().sim.snapshot();
        super::super::integration_tests::click(&mut app, LabAction::Category(3));
        let world = app.world_mut();
        let mut cards = world.query::<(&Card, &Node, &LabAction)>();
        let visible: Vec<_> = cards
            .iter(world)
            .filter(|(_, n, _)| n.display == Display::Flex)
            .collect();
        assert_eq!(visible.len(), 6); // Tank, walker, spider, lightning, Eidolon and crawler.
        for (_, _, action) in visible {
            let LabAction::PickCatalog(i) = action else {
                panic!("card is not actionable")
            };
            assert_eq!(
                world.resource::<Laboratory>().constructor.catalog[*i].category,
                Category::Unit
            );
        }
        super::super::integration_tests::click(&mut app, LabAction::Tab(2));
        let world = app.world_mut();
        let mut tabs = world.query::<(&Inspector, &Node)>();
        assert!(tabs
            .iter(world)
            .filter(|(i, _)| i.0 < 4)
            .all(|(i, n)| (n.display == Display::Flex) == (i.0 == 2)));
        for category in [7, 8, battle_ai::CATEGORY] {
            super::super::integration_tests::click(&mut app, LabAction::Category(category));
            let world = app.world_mut();
            let mut cards = world.query::<(&Card, &Node, &LabAction)>();
            let actions: Vec<_> = cards
                .iter(world)
                .filter(|(_, n, _)| n.display == Display::Flex)
                .map(|(_, _, a)| *a)
                .collect();
            assert!(!actions.is_empty());
            if category == battle_ai::CATEGORY {
                let lab = world.resource::<Laboratory>();
                assert_eq!(actions.len(), filtered(lab).len().min(lab.ui.per_page));
                assert!(actions.iter().all(|a| match a {
                    LabAction::Experiment(i) => battle_ai::is_scenario(&lab.experiments[*i].plan),
                    _ => false,
                }));
            }
            assert!(actions.iter().all(|a| if category == 7 {
                matches!(a, LabAction::PickEvent(_))
            } else {
                matches!(a, LabAction::Experiment(_))
            }));
        }
        app.world_mut().spawn(Window {
            resolution: bevy::window::WindowResolution::new(960, 540).with_scale_factor_override(1.0),
            ..default()
        });
        super::super::integration_tests::click(&mut app, LabAction::Category(battle_ai::CATEGORY));
        let lab = app.world().resource::<Laboratory>();
        let expected = filtered(lab);
        let pages = expected.len().div_ceil(lab.ui.per_page);
        assert!(pages > 1);
        let mut visited = Vec::new();
        for page in 0..pages {
            if page > 0 {
                super::super::integration_tests::click(&mut app, LabAction::Page(1));
            }
            let world = app.world_mut();
            let mut cards = world.query::<(&Card, &Node, &LabAction)>();
            let mut shown: Vec<_> = cards.iter(world).filter_map(|(card, node, action)| {
                match action {
                    LabAction::Experiment(index) if node.display == Display::Flex => Some((card.0, *index)),
                    _ => None,
                }
            }).collect();
            shown.sort_unstable();
            visited.extend(shown.into_iter().map(|(_, index)| index));
        }
        assert_eq!(visited, expected);
        assert_eq!(
            app.world().resource::<Scene>().sim.snapshot(),
            before,
            "UI browsing must not reset or tick SIM"
        );
    }
    #[test]
    fn laboratory_empty_custom_category_is_safe_and_disabled_actions_are_explicit() {
        let mut lab = Laboratory::new(false);
        lab.constructor
            .catalog
            .retain(|e| e.category != Category::Custom);
        lab.ui.category = 6;
        assert!(filtered(&lab).is_empty());
        assert!(!enabled(&lab, LabAction::Delete));
        assert!(!enabled(&lab, LabAction::Tool(1)));
        assert!(!enabled(&lab, LabAction::SaveElement));
        assert!(!enabled(&lab, LabAction::Page(1)));
        assert_eq!(text(&lab, 13), "БИБЛИОТЕКА");
        let guidance = text(&lab, 15);
        assert!(guidance.contains("пока пусто"));
        assert!(guidance.contains("Новый элемент"));
    }

    #[test]
    fn inspector_actions_follow_object_type_and_active_placement() {
        let mut lab = Laboratory::new(false);
        let tank = lab
            .constructor
            .catalog
            .iter()
            .find(|e| e.id == "tank")
            .unwrap()
            .clone();
        lab.constructor
            .placed
            .push(modding::laboratory::catalog::Placed {
                element: tank,
                at: [272, 16, 320],
                turns: 0,
            });
        lab.constructor.selected = Some(0);
        assert!(enabled(&lab, LabAction::Delete));
        assert!(!enabled(&lab, LabAction::ApplySize));
        assert!(!enabled(&lab, LabAction::ApplyMaterial));
        assert!(!enabled(&lab, LabAction::Split));
        assert!(!section_visible(&lab, 7));
        lab.constructor.placed[0].element = lab
            .constructor
            .catalog
            .iter()
            .find(|e| e.blocks.len() == 1 && e.units.is_empty() && e.shields.is_empty())
            .unwrap()
            .clone();
        assert!(enabled(&lab, LabAction::ApplySize));
        assert!(section_visible(&lab, 7));
        lab.constructor.mode = constructor::Mode::Place;
        for action in [
            LabAction::Delete,
            LabAction::Duplicate,
            LabAction::ApplyMaterial,
            LabAction::ApplySize,
            LabAction::Move(0, 1),
        ] {
            assert!(
                !enabled(&lab, action),
                "placement cannot edit stale selection"
            );
        }
        assert!(!section_visible(&lab, 5));
        assert!(section_visible(&lab, 6));
        assert!(!enabled(&lab, LabAction::PickObject(99)));
        lab.constructor.mode = constructor::Mode::Aim;
        assert!(text(&lab, 12).contains("Выбор цели"));
    }
}

impl Laboratory {
    pub(crate) fn audit_ui(&self) -> (u8, u8, i64, usize) { (self.ui.tab, self.ui.category, self.ui.toolbar_page, self.ui.page) }
    pub fn viewport_margins(&self, viewport: Vec2) -> Option<[f32; 4]> {
        (self.active() && !first_person::immersive(self)).then(|| {
            let factor = (viewport.x / 1920.0).clamp(1.0, 1.75);
            let compact = viewport.x / factor < 1400.0 || viewport.y / factor < 780.0;
            let margins = if self.training_sample.is_some() {
                [24.0, if compact { 238.0 } else { 190.0 }, 24.0, 24.0]
            } else if battle_ai::active(self) && self.ui.tab == battle_ai::DECISIONS {
                [130.0, 193.0, 32.0, if compact { 284.0 } else { 354.0 }]
            } else {
                [134.0, 318.0, 262.0, 354.0]
            };
            margins.map(|v| v * factor)
        })
    }
}

#[cfg(test)]
#[test]
fn voxel_editor_sections_and_history_controls_are_visible_for_a_single_block() {
    let mut lab = Laboratory::new(false);
    lab.constructor.stand = false;
    let element = lab
        .constructor
        .catalog
        .iter()
        .find(|e| e.blocks.len() == 1 && e.units.is_empty() && e.shields.is_empty())
        .unwrap()
        .clone();
    lab.constructor.placed = vec![modding::laboratory::catalog::Placed {
        element,
        at: [384, 16, 336],
        turns: 0,
    }];
    lab.constructor.selected = Some(0);
    lab.ui.tab = 0;
    assert!(section_visible(&lab, 18));
    assert!(enabled(&lab, LabAction::BeginVoxelEdit));
    lab.constructor
        .action(LabAction::BeginVoxelEdit, &lab.definition, &mut lab.recipe)
        .unwrap();
    lab.ui.tab = 17;
    assert!(section_visible(&lab, 17));
    assert!(enabled(&lab, LabAction::VoxelFinish(true)));
    assert!(!enabled(&lab, LabAction::VoxelUndo));
    assert!(!enabled(&lab, LabAction::Fire));
    assert!(enabled(&lab, LabAction::Tab(1)));
    assert!(!enabled(&lab, LabAction::PickObject(0)));
    assert!(lab
        .constructor
        .material_context(&lab.definition, lab.recipe)
        .contains("кисти кубиков"));
}
