//! RTS command deck. The simulation owns orders and loadouts; this is presentation.
use super::*;
use bevy::ui::FocusPolicy;
#[path = "hud/resource_graphs.rs"]
pub mod resource_graphs;
#[derive(Component)]
pub struct Drawer;
#[derive(Component)]
pub struct DrawerSection(pub u8);
#[derive(Component)]
pub struct HudText(pub(super) u16);
#[derive(Component)]
pub struct Roster(usize);
#[derive(Component)]
pub struct RosterKindTile(usize);
#[derive(Component)]
pub struct BattleLoadout;
#[derive(Component)]
pub struct SoloLoadout;
#[derive(Component)]
pub struct BattleButton;
#[derive(Component)]
pub struct BriefingCard;
#[derive(Component)]
pub struct HeaderIsland;
#[derive(Component)]
pub struct RosterStrip;
#[derive(Resource)]
pub struct RosterPool {
    strip: Entity,
    unit_cap: usize,
    font: TextFont,
    data_font: TextFont,
}
#[derive(Component)]
pub struct CommandDeck;
#[derive(Component)]
pub struct FixedCommand;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum LowerIsland {
    Navigation,
    Commands,
}
#[derive(Component)]
pub struct HeaderBrand;
#[derive(Component)]
pub struct HeaderEconomy;
#[derive(Component)]
pub struct HeaderForce;
#[derive(Component)]
pub struct HeaderMeter(pub u8, pub u8);
#[derive(Component)]
pub struct PauseIcon {
    pub pause: Handle<Image>,
    pub play: Handle<Image>,
}
#[derive(Component)]
pub struct RosterThumb(#[allow(dead_code)] pub usize);
#[derive(Component)]
pub struct RosterHp(#[allow(dead_code)] pub usize);
#[derive(Component)]
pub struct RosterBracket(#[allow(dead_code)] pub usize);
#[derive(Component)]
pub struct BattleControls;
#[derive(Component)]
pub struct SelectionBox;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RosterSlot {
    Unit(usize),
    Kind(usize),
}
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterThumbSlot(RosterSlot);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterHpSlot(RosterSlot);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterShieldTrack(RosterSlot);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterShieldSlot(RosterSlot);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterBracketSlot(RosterSlot);
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RosterGroupText(RosterSlot);
#[derive(Component)]
pub(crate) struct AutoFireLabel;

// D dispatches Hold when the entire selection has Order::Auto, Auto otherwise.
// These are the next commands. A Dig order alone cannot tell us whether it
// came from a prospector or a person, and Auto does not imply powered work.
fn industrial_shortcut(
    side: Option<modding::range_frontier::Faction>,
    selected: Option<RangeUnitKind>,
    all_auto: bool,
) -> Option<&'static str> {
    use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage};
    if side?.replicates() && matches!(selected, Some(Commander | Crawler | GrebenStorage)) {
        Some(if all_auto { "Стоп" } else { "Авто" })
    } else {
        None
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HudPart {
    MassCell,
    MassValueRow,
    MassHint,
    MassDivider,
    EnergyCell,
    EnergyValueRow,
    EnergyHint,
    ForceLeadDivider,
    StatusLeadDivider,
    NavButton,
    NavLabel,
    CommandKey(KeyCode),
    RosterPager,
    RosterGroupToggle,
}

fn matter_rate_label(hundredths: Option<i64>) -> String {
    let value = hundredths.unwrap_or_default();
    if value == 0 {
        return "0/с".into();
    }
    let sign = if value < 0 { '−' } else { '+' };
    let n = value.unsigned_abs();
    if n < 100 {
        format!("{sign}0,{n:02}/с")
    } else {
        format!("{sign}{}/с", n / 100)
    }
}

pub const ROSTER_PAGE_SIZE: usize = 8;
pub fn roster_page_size(window_width: f32) -> usize {
    if window_width < 1280.0 {
        5
    } else {
        ROSTER_PAGE_SIZE
    }
}
/// The compact layout handles the supported 960×540 window without shrinking
/// labels and click targets along with the rest of the interface.
pub fn scale(size: Vec2) -> f32 {
    (size.x / 1920.).min(size.y / 1080.).clamp(1., 2.)
}
fn notice_layout(viewport: Vec2, header_width: f32, queue_width: f32) -> (Vec2, f32, f32) {
    let left = 32. + header_width.max(132.);
    let right = viewport.x - 16. - queue_width - 12.;
    (
        Vec2::new(left, 12.),
        (right - left).clamp(120., 380.),
        88.,
    )
}

pub fn section(editor: bool, a: Action) -> u8 {
    if editor {
        return 4;
    }
    match a {
        Action::Skirmish(_)
        | Action::BattleWorld
        | Action::BattleWorldAuto
        | Action::BattlePreset
        | Action::BattleStart
        | Action::FreeControl
        | Action::FreeRange
        | Action::BattleReplay
        | Action::BattleChoose
        | Action::SelectAllOwn
        | Action::MissionTarget
        | Action::MissionParticipants
        | Action::RangeMode => 1,
        Action::Overview
        | Action::WholeMap
        | Action::Own
        | Action::FirstPerson
        | Action::Target
        | Action::Zoom(_)
        | Action::Pan(..)
        | Action::Orbit(_)
        | Action::Pitch(_)
        | Action::ProjectileMarkers => 3,
        Action::Play | Action::Edit | Action::StudioNew(_) | Action::FreePlacement | Action::Reset => 4,
        Action::ScenarioMenu
        | Action::Scenario(_)
        | Action::Chassis(_)
        | Action::Power(_)
        | Action::Patrol
        | Action::Routes
        | Action::Zone(_)
        | Action::RestartHere => 2,
        _ => 5,
    }
}
fn label(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    text: &str,
    size: f32,
    color: Color,
) -> Entity {
    p.spawn((
        Text::new(text),
        TextFont {
            font_size: FontSize::Px(size.max(theme::TYPE_SCALE[0])),
            ..font.clone()
        },
        TextColor(color),
    ))
    .id()
}
fn hud_icon(bytes: &[u8], images: &mut Assets<Image>) -> Handle<Image> {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let mut img = Image::new(
        Extent3d {
            width: 40,
            height: 40,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes.to_vec(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    img.sampler = bevy::image::ImageSampler::linear();
    images.add(img)
}
pub(super) fn button(p: &mut ChildSpawnerCommands, font: &TextFont, text: &str, action: Action) -> Entity {
    button_icon(p, font, text, action, None, None)
}
fn button_icon(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    text: &str,
    action: Action,
    icon: Option<Handle<Image>>,
    hotkey: Option<&str>,
) -> Entity {
    let mut b = p.spawn((
        Button,
        theme::Style::Pixel,
        action,
        Node {
            min_height: px(30),
            padding: UiRect::axes(px(9), px(4)),
            column_gap: px(6),
            align_items: AlignItems::Center,
            justify_content: if hotkey.is_some() {
                JustifyContent::SpaceBetween
            } else {
                JustifyContent::Center
            },
            border: UiRect::bottom(px(2)),
            border_radius: BorderRadius::ZERO,
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ));
    if matches!(action, Action::BattleStart | Action::NextOwn) {
        b.insert(BattleButton);
    }
    b.with_children(|p| {
        if let Some(handle) = icon {
            p.spawn((
                ImageNode {
                    image: handle,
                    color: theme::INSTRUMENT,
                    ..default()
                },
                Node {
                    width: px(14),
                    height: px(14),
                    flex_shrink: 0.,
                    ..default()
                },
                Pickable::IGNORE,
            ));
        }
        let e = label(p, font, text, 13.0, theme::TEXT);
        if let Action::SelectUnit(id) = action {
            let tid = if id < 64 { 100 + id as u16 } else { 10_000 + id as u16 };
            p.commands().entity(e).insert(HudText(tid));
        } else if action == Action::Pause {
            p.commands().entity(e).insert(HudText(4));
        } else if action == Action::Reset {
            p.commands().entity(e).insert(HudText(6));
        } else if action == Action::NuclearLaunch {
            p.commands().entity(e).insert(HudText(8));
        }
        if let Some(hk) = hotkey {
            p.spawn((
                Text::new(hk),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..theme::data_font(font)
                },
                TextColor(theme::MUTED),
                Pickable::IGNORE,
            ));
        }
    })
    .id()
}
fn spawn_roster_tile(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    data_font: &TextFont,
    slot: RosterSlot,
    action: Action,
    initial_name: &str,
) {
    let mut tile = p.spawn((
        Button,
        theme::Style::Pixel,
        action,
        Node {
            display: if matches!(slot, RosterSlot::Unit(id) if id >= 64) {
                Display::None
            } else {
                Display::Flex
            },
            width: px(64),
            min_width: px(64),
            height: px(58),
            min_height: px(58),
            padding: UiRect {
                left: px(4),
                right: px(4),
                top: px(4),
                bottom: px(3),
            },
            row_gap: px(2),
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(2)),
            border_radius: BorderRadius::ZERO,
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ));
    match slot {
        RosterSlot::Unit(id) => {
            tile.insert(Roster(id));
        }
        RosterSlot::Kind(idx) => {
            tile.insert(RosterKindTile(idx));
        }
    }
    tile.with_children(|p| {
        for (right, bottom) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut br = p.spawn((
                RosterBracketSlot(slot),
                Node {
                    position_type: PositionType::Absolute,
                    left: if right { Val::Auto } else { px(0) },
                    right: if right { px(0) } else { Val::Auto },
                    top: if bottom { Val::Auto } else { px(0) },
                    bottom: if bottom { px(0) } else { Val::Auto },
                    width: px(6),
                    height: px(6),
                    display: Display::None,
                    border: UiRect {
                        left: px(if right { 0. } else { 1. }),
                        right: px(if right { 1. } else { 0. }),
                        top: px(if bottom { 0. } else { 1. }),
                        bottom: px(if bottom { 1. } else { 0. }),
                    },
                    ..default()
                },
                BorderColor::all(theme::CYAN),
                Pickable::IGNORE,
            ));
            if let RosterSlot::Unit(id) = slot {
                br.insert(RosterBracket(id));
            }
        }
        // Control group 1..9 badge in top-left corner.
        p.spawn((
            RosterGroupText(slot),
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..data_font.clone()
            },
            TextColor(theme::CYAN),
            TextLayout::no_wrap(),
            Node {
                position_type: PositionType::Absolute,
                left: px(3),
                top: px(1),
                ..default()
            },
            Pickable::IGNORE,
        ));
        // Type-grouped count badge (×N) in top-right corner.
        if let RosterSlot::Kind(idx) = slot {
            p.spawn((
                HudText(2000 + idx as u16),
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..data_font.clone()
                },
                TextColor(theme::TEXT),
                TextLayout::no_wrap(),
                Node {
                    position_type: PositionType::Absolute,
                    right: px(3),
                    top: px(1),
                    ..default()
                },
                Pickable::IGNORE,
            ));
        }
        let mut thumb = p.spawn((
            RosterThumbSlot(slot),
            ImageNode::default(),
            Node {
                width: px(44),
                height: px(30),
                flex_shrink: 0.,
                display: Display::None,
                ..default()
            },
            Pickable::IGNORE,
        ));
        if let RosterSlot::Unit(id) = slot {
            thumb.insert(RosterThumb(id));
        }
        p.spawn((
            RosterShieldTrack(slot),
            Node {
                width: percent(100),
                height: px(2),
                flex_shrink: 0.,
                display: Display::None,
                ..default()
            },
            BackgroundColor(theme::PANEL.with_alpha(0.85)),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            p.spawn((
                RosterShieldSlot(slot),
                Node {
                    height: px(2),
                    width: percent(0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.38, 0.88, 1.0, 0.92)),
                Pickable::IGNORE,
            ));
        });
        p.spawn((
            Node {
                width: percent(100),
                height: px(4),
                flex_shrink: 0.,
                ..default()
            },
            BackgroundColor(theme::PANEL.with_alpha(0.85)),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            let mut hp = p.spawn((
                RosterHpSlot(slot),
                Node {
                    height: px(4),
                    width: percent(100),
                    ..default()
                },
                BackgroundColor(theme::CYAN),
                Pickable::IGNORE,
            ));
            if let RosterSlot::Unit(id) = slot {
                hp.insert(RosterHp(id));
            }
        });
        let text_id = match slot {
            RosterSlot::Unit(id) => if id < 64 { 100 + id as u16 } else { 10_000 + id as u16 },
            RosterSlot::Kind(idx) => 2200 + idx as u16,
        };
        p.spawn((
            Text::new(initial_name),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..font.clone()
            },
            TextColor(theme::TEXT.with_alpha(0.74)),
            TextLayout::no_wrap(),
            HudText(text_id),
            Pickable::IGNORE,
        ));
    });
}
fn row() -> Node {
    Node {
        column_gap: px(6),
        row_gap: px(6),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    }
}
fn chrome(node: Node, camera: Entity) -> impl Bundle {
    (
        PanelRoot,
        theme::Style::Pixel,
        bevy::ui::RelativeCursorPosition::default(),
        node,
        BackgroundColor(theme::PANEL),
        BorderColor::all(Color::NONE),
        UiTargetCamera(camera),
    )
}
#[cfg(test)]
pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    build_with_icons(commands, camera, font, None, None);
}
pub fn build_with_icons(
    commands: &mut Commands,
    camera: Entity,
    font: &TextFont,
    data_face: Option<&TextFont>,
    mut images: Option<&mut Assets<Image>>,
) {
    let _ = frontend::entry as fn(&mut ChildSpawnerCommands, &TextFont);
    let oswald_data = theme::data_font(font);
    let badge_face = data_face.unwrap_or(&oswald_data);
    let data = &oswald_data;

    let icon_mass = images.as_deref_mut().map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/box.rgba"), im));
    let icon_energy = images.as_deref_mut().map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/zap.rgba"), im));
    let icon_grid = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/grid-3x3.rgba"), im));
    let icon_layers = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/layers.rgba"), im));
    let icon_sliders = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/sliders.rgba"), im));
    let icon_pause = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/pause.rgba"), im));
    let icon_play = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/play.rgba"), im));
    let icon_move = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/move.rgba"), im));
    let icon_bomb = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/bomb.rgba"), im));
    let icon_square = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/square.rgba"), im));
    let icon_patrol = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/rotate-cw.rgba"), im));
    let icon_cross = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/crosshair.rgba"), im));
    let icon_more = images.as_deref_mut().map(|im| {
        hud_icon(
            include_bytes!("../../../../../../data/ui/icons/more-horizontal.rgba"),
            im,
        )
    });
    let icon_users = images
        .as_deref_mut()
        .map(|im| hud_icon(include_bytes!("../../../../../../data/ui/icons/users.rgba"), im));

    // Quiet telemetry glass: values, hairline meters and short register marks.
    commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(10),
                padding: UiRect::axes(px(10), px(6)),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(10),
                row_gap: px(4),
                max_width: percent(46),
                border: UiRect::ZERO,
                ..default()
            },
            camera,
        ))
        .insert((
            HeaderIsland,
            optical_ui::Rail,
            // Keep the telemetry readable against open sky and white flashes.
            // Only the small numeric island uses this denser backing.
            BackgroundColor(theme::PANEL_GLASS.with_alpha(0.88)),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 4., theme::INSTRUMENT.with_alpha(0.18));
            // Collapsed marker retained for compatibility; duplicate ПЕРИМЕТР brand is omitted in combat HUD.
            p.spawn((
                HeaderBrand,
                Node {
                    display: Display::None,
                    ..default()
                },
                Pickable::IGNORE,
            ));
            p.spawn((
                HeaderEconomy,
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                },
            ))
            .with_children(|p| {
                // Values above a subdued live trace and a functional capacity/load hairline.
                p.spawn((
                    HudPart::MassCell,
                    bevy::ui::RelativeCursorPosition::default(),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(2),
                        min_width: px(120),
                        ..default()
                    },
                ))
                .with_children(|p| {

                    p.spawn((
                        HudPart::MassValueRow,
                        Node {
                            min_width: px(138),
                            align_items: AlignItems::Baseline,
                            justify_content: JustifyContent::SpaceBetween,
                            column_gap: px(6),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        if let Some(handle) = icon_mass.clone() {
                            p.spawn((ImageNode {image:handle,color:theme::INSTRUMENT,..default()},Node {width:px(17),height:px(17),flex_shrink:0.,align_self:AlignSelf::Center,..default()},Pickable::IGNORE));
                        }
                        p.spawn((
                            HudText(9),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(16.0),
                                ..data.clone()
                            },
                            TextColor(theme::TEXT),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                        p.spawn((
                            HudText(13),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(13.0),
                                ..data.clone()
                            },
                            TextColor(theme::MUTED),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                    p.spawn((
                        Node {
                            width: px(120),
                            height: px(12),
                            column_gap: px(1),
                            align_items: AlignItems::FlexEnd,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        resource_graphs::build(p, 0);
                        for seg in 0..20 {
                            p.spawn((
                                HeaderMeter(0, seg),
                                Node {
                                    width: px(5),
                                    height: px(2),
                                    ..default()
                                },
                                BackgroundColor(theme::FRAME),
                                Pickable::IGNORE,
                            ));
                        }
                    });
                    p.spawn((
                        HudPart::MassHint,
                        HudText(92),
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(14.),
                            ..data.clone()
                        },
                        TextColor(theme::TEXT),
                        TextLayout::no_wrap(),
                        BackgroundColor(theme::PANEL_MODAL),
                        Node {
                            position_type: PositionType::Absolute,
                            top: percent(100),
                            left: px(0),
                            margin: UiRect::top(px(8)),
                            padding: UiRect::axes(px(8), px(4)),
                            display: Display::None,
                            ..default()
                        },
                        GlobalZIndex(40),
                        Pickable::IGNORE,
                    ));
                });
                p.spawn((
                    HudPart::MassDivider,
                    Node {
                        width: px(1),
                        height: px(8),
                        ..default()
                    },
                    BackgroundColor(theme::INSTRUMENT.with_alpha(0.24)),
                    Pickable::IGNORE,
                ));
                // Keep the net balance next to its symbol and the full breakdown on hover.
                p.spawn((
                    HudPart::EnergyCell,
                    bevy::ui::RelativeCursorPosition::default(),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(2),
                        min_width: px(120),
                        ..default()
                    },
                ))
                .with_children(|p| {

                    p.spawn((
                        HudPart::EnergyValueRow,
                        Node {
                            min_width: px(132),
                            align_items: AlignItems::Baseline,
                            column_gap: px(6),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        if let Some(handle) = icon_energy.clone() {
                            p.spawn((ImageNode {image:handle,color:theme::INSTRUMENT,..default()},Node {width:px(17),height:px(17),flex_shrink:0.,align_self:AlignSelf::Center,..default()},Pickable::IGNORE));
                        }
                        p.spawn((
                            HudText(11),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(16.0),
                                ..data.clone()
                            },
                            TextColor(theme::CYAN),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                    p.spawn((
                        Node {
                            width: px(120),
                            height: px(12),
                            column_gap: px(1),
                            align_items: AlignItems::FlexEnd,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        resource_graphs::build(p, 1);
                        for seg in 0..20 {
                            p.spawn((
                                HeaderMeter(1, seg),
                                Node {
                                    width: px(5),
                                    height: px(2),
                                    ..default()
                                },
                                BackgroundColor(theme::FRAME),
                                Pickable::IGNORE,
                            ));
                        }
                    });
                    p.spawn((
                        HudPart::EnergyHint, HudText(90), Text::new(""),
                        TextFont { font_size: FontSize::Px(14.), ..data.clone() },
                        TextColor(theme::TEXT), TextLayout::no_wrap(), BackgroundColor(theme::PANEL_MODAL),
                        Node { position_type: PositionType::Absolute, top: percent(100), left: px(0),
                            margin: UiRect::top(px(8)), padding: UiRect::axes(px(8), px(4)),
                            display: Display::None, ..default() }, GlobalZIndex(40), Pickable::IGNORE,
                    ));
                });
            });
            // Force census cell: grid-3x3 icon + own (CYAN) / foe (DANGER), hidden on compact.
            p.spawn((
                HeaderForce,
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(4),
                    ..default()
                },
            ))
            .with_children(|p| {
                p.spawn((
                    HudPart::ForceLeadDivider,
                    Node {
                        width: px(1),
                        height: px(8),
                        margin: UiRect::right(px(4)),
                        ..default()
                    },
                    BackgroundColor(theme::INSTRUMENT.with_alpha(0.24)),
                    Pickable::IGNORE,
                ));
                if let Some(h) = icon_grid.clone() {
                    p.spawn((
                        ImageNode {
                            image: h,
                            color: theme::LAVENDER,
                            ..default()
                        },
                        Node {
                            width: px(13),
                            height: px(13),
                            margin: UiRect::right(px(2)),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }
                p.spawn((
                    HudText(12),
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..data.clone()
                    },
                    TextColor(theme::CYAN),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
                p.spawn((
                    Text::new("/"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..data.clone()
                    },
                    TextColor(theme::MUTED),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
                p.spawn((
                    HudText(15),
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..data.clone()
                    },
                    TextColor(theme::DANGER),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            });
            // Clock + compact phase chip (MM:SS LAVENDER + 1px LAVENDER 0.45 bordered chip).
            p.spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(8),
                ..default()
            })
            .with_children(|p| {
                p.spawn((
                    HudPart::StatusLeadDivider,
                    Node {
                        width: px(1),
                        height: px(28),
                        ..default()
                    },
                    BackgroundColor(theme::FRAME),
                    Pickable::IGNORE,
                ));
                p.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::FlexEnd,
                    justify_content: JustifyContent::Center,
                    row_gap: px(3),
                    ..default()
                })
                .with_children(|p| {
                    p.spawn((
                        HudText(10),
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(14.0),
                            ..data.clone()
                        },
                        TextColor(theme::LAVENDER),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ));
                    p.spawn((
                        Node {
                            padding: UiRect::axes(px(5), px(1)),
                            border: UiRect::ZERO,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        BorderColor::all(theme::INSTRUMENT.with_alpha(0.20)),
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            HudText(0),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..font.clone()
                            },
                            bevy::text::LetterSpacing::Px(0.8),
                            TextColor(theme::LAVENDER),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                });
            });
        });

    // LowerIsland::Navigation — Menu (layers), Systems (sliders), Pause/Play (dynamic PauseIcon), 30x30 icon-only on <1480x780.
    commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                left: px(186),
                bottom: px(16),
                max_width: px(450),
                flex_wrap: FlexWrap::Wrap,
                padding: UiRect::axes(px(6), px(4)),
                column_gap: px(4),
                align_items: AlignItems::Center,
                ..default()
            },
            camera,
        ))
        .insert((
            LowerIsland::Navigation,
            optical_ui::Rail,
            LayoutOnly,
            Pickable::IGNORE,
            BackgroundColor(theme::PANEL_GLASS),
        ))
        .with_children(|p| {
            theme::corners(p);
            // Menu entry button with layers icon and compact-collapsible label.
            p.spawn((
                Button,
                frontend::Action::Menu,
                theme::Style::Pixel,
                ui_motion::Target::panel(ui_motion::Role::Button),
                HitIsland,
                bevy::ui::RelativeCursorPosition::default(),
                HudPart::NavButton,
                Node {
                    min_height: px(30),
                    padding: UiRect::axes(px(9), px(4)),
                    column_gap: px(6),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(theme::Style::Pixel.palette().button),
                BorderColor::all(Color::NONE),
            ))
            .with_children(|p| {
                if let Some(h) = icon_layers {
                    p.spawn((
                        ImageNode {
                            image: h,
                            color: theme::INSTRUMENT,
                            ..default()
                        },
                        Node {
                            width: px(14),
                            height: px(14),
                            flex_shrink: 0.,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }
                p.spawn((
                    HudPart::NavLabel,
                    frontend::ReadableInk(13.),
                    Text::new("Меню"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..font.clone()
                    },
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            });

            // Systems button (sliders.rgba).
            p.spawn((
                Node {
                    width: px(1),
                    height: px(12),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ));
            p.spawn((
                Button,
                theme::Style::Pixel,
                Action::Drawer(6),
                HitIsland,
                bevy::ui::RelativeCursorPosition::default(),
                HudPart::NavButton,
                Node {
                    min_height: px(30),
                    padding: UiRect::axes(px(9), px(4)),
                    column_gap: px(6),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::NONE),
            ))
            .with_children(|p| {
                if let Some(h) = icon_sliders {
                    p.spawn((
                        ImageNode {
                            image: h,
                            color: theme::INSTRUMENT,
                            ..default()
                        },
                        Node {
                            width: px(14),
                            height: px(14),
                            flex_shrink: 0.,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }
                p.spawn((
                    HudPart::NavLabel,
                    Text::new("Системы"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..font.clone()
                    },
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            });

            // Pause / Resume button with dynamic PauseIcon (pause.rgba <-> play.rgba).
            p.spawn((
                Node {
                    width: px(1),
                    height: px(12),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ));
            let pause_handle = icon_pause.unwrap_or_default();
            let play_handle = icon_play.unwrap_or_default();
            p.spawn((
                Button,
                theme::Style::Pixel,
                Action::Pause,
                HitIsland,
                bevy::ui::RelativeCursorPosition::default(),
                HudPart::NavButton,
                Node {
                    min_height: px(30),
                    padding: UiRect::axes(px(9), px(4)),
                    column_gap: px(6),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::NONE),
            ))
            .with_children(|p| {
                p.spawn((
                    PauseIcon {
                        pause: pause_handle.clone(),
                        play: play_handle,
                    },
                    ImageNode {
                        image: pause_handle,
                        color: theme::INSTRUMENT,
                        ..default()
                    },
                    Node {
                        width: px(14),
                        height: px(14),
                        flex_shrink: 0.,
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                p.spawn((
                    HudPart::NavLabel,
                    HudText(4),
                    Text::new("Пауза"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..font.clone()
                    },
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            });
        });

    // LowerIsland::Commands — 3x2 frameless matrix (3 cols * 66px + 2 * 1px gap + 2px pad = 202px x 87px).
    commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                right: px(16),
                bottom: px(16),
                width: px(202),
                flex_wrap: FlexWrap::Wrap,
                padding: UiRect::all(px(1)),
                column_gap: px(1),
                row_gap: px(1),
                border: UiRect::ZERO,
                ..default()
            },
            camera,
        ))
        .insert((
            LowerIsland::Commands,
            optical_ui::Rail,
            BackgroundColor(theme::PANEL_GLASS.with_alpha(0.58)),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 4., theme::INSTRUMENT.with_alpha(0.18));
            // Short registration marks preserve the 3x2 rhythm without enclosing each button.
            for left_px in [67.0, 134.0] {
                p.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(left_px),
                        top: px(6),
                        height: px(8),
                        width: px(1),
                        ..default()
                    },
                    BackgroundColor(theme::INSTRUMENT.with_alpha(0.10)),
                    Pickable::IGNORE,
                ));
            }
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(91),
                    width: px(20),
                    top: px(43),
                    height: px(1),
                    ..default()
                },
                BackgroundColor(theme::INSTRUMENT.with_alpha(0.10)),
                Pickable::IGNORE,
            ));
            for (name, action, ic, key, hk) in [
                ("Ход", Action::MoveOrder, icon_move, KeyCode::KeyM, "M"),
                ("Атака", Action::Fire, icon_bomb, KeyCode::KeyF, "F"),
                ("Стоп", Action::Stop, icon_square, KeyCode::KeyS, "S"),
                ("Патруль", Action::Patrol, icon_patrol, KeyCode::KeyP, "P"),
                ("Автоогонь", Action::AutoAttack, icon_cross, KeyCode::KeyD, "D"),
                ("Сводка", Action::Drawer(5), icon_more, KeyCode::KeyI, "I"),
            ] {
                p.spawn((
                    Button,
                    theme::Style::Pixel,
                    action,
                    FixedCommand,
                    Node {
                        width: px(66),
                        height: px(42),
                        min_height: px(42),
                        padding: UiRect {
                            left: px(3),
                            right: px(3),
                            top: px(2),
                            bottom: px(1),
                        },
                        row_gap: px(0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        border: UiRect::bottom(px(2)),
                        border_radius: BorderRadius::ZERO,
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                    BorderColor::all(Color::NONE),
                ))
                .with_children(|p| {
                    // 17x17px 1px FRAME top-right hotkey badge.
                    if action == Action::AutoAttack {
                        p.spawn((
                            HudText(91), Text::new(""),
                            TextFont { font_size: FontSize::Px(11.0), ..badge_face.clone() },
                            TextColor(theme::TEXT), TextLayout::no_wrap(),
                            Node { position_type: PositionType::Absolute, top: px(4), left: px(17), ..default() },
                            Pickable::IGNORE,
                        ));
                    }
                    p.spawn((
                        HudPart::CommandKey(key),
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(2),
                            top: px(2),
                            width: px(17),
                            height: px(17),
                            border: UiRect::ZERO,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        BorderColor::all(theme::FRAME),
                        Pickable::IGNORE,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            Text::new(hk),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..badge_face.clone()
                            },
                            TextColor(theme::TEXT),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                    if let Some(handle) = ic {
                        // Keep the icon, state and shortcut in distinct columns.
                        let instrument = if action == Action::AutoAttack {
                            p.spawn((Node { width: px(20), height: px(20), flex_shrink: 0., ..default() }, Pickable::IGNORE));
                            Node { position_type: PositionType::Absolute, left: px(2), top: px(4), width: px(12), height: px(12), ..default() }
                        } else {
                            Node { width: px(20), height: px(20), flex_shrink: 0., ..default() }
                        };
                        p.spawn((
                            ImageNode {
                                image: handle,
                                color: theme::INSTRUMENT,
                                ..default()
                            },
                            instrument,
                            Pickable::IGNORE,
                        ));
                    } else {
                        p.spawn((
                            Node {
                                width: px(20),
                                height: px(20),
                                flex_shrink: 0.,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                    }
                    let mut lbl = p.spawn((
                        Text::new(name),
                        TextFont {
                            font_size: FontSize::Px(14.0),
                            ..font.clone()
                        },
                        TextColor(if action == Action::AutoAttack {
                            theme::MUTED
                        } else {
                            theme::TEXT
                        }),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ));
                    if action == Action::AutoAttack {
                        lbl.insert(AutoFireLabel);
                    } else if action == Action::MoveOrder {
                        lbl.insert(HudText(93));
                    } else if action == Action::Stop {
                        lbl.insert(HudText(94));
                    }
                });
            }
        });

    commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                right: px(16),
                bottom: px(16),
                height: px(160),
                padding: UiRect::all(px(14)),
                column_gap: px(20),
                border: UiRect::top(px(2)),
                ..default()
            },
            camera,
        ))
        .insert(CommandDeck)
        .with_children(|p| {
            p.spawn(Node {
                width: percent(28),
                flex_direction: FlexDirection::Column,
                row_gap: px(9),
                ..default()
            })
            .with_children(|p| {
                label(p, font, "ВЫБРАННЫЙ ЮНИТ", 11.0, theme::MUTED);
                p.spawn((
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(16.0),
                        ..font.clone()
                    },
                    TextColor(theme::TEXT),
                    HudText(1),
                ));
                p.spawn(row()).with_children(|p| {
                    button(p, font, "Следующий свой", Action::NextOwn);
                    button(p, font, "К юниту", Action::Own);
                    button(p, font, "1-е лицо [V]", Action::FirstPerson);
                });
            });
            p.spawn(Node {
                width: percent(35),
                flex_direction: FlexDirection::Column,
                row_gap: px(9),
                ..default()
            })
            .with_children(|p| {
                label(p, font, "ПРИКАЗЫ", 11.0, theme::MUTED);
                p.spawn(row()).with_children(|p| {
                    construction::shortcuts(p, font);
                    for (name, a) in [
                        ("Атаковать точку", Action::Fire),
                        ("Запустить ядерную ракету", Action::NuclearLaunch),
                        ("Стоп", Action::Stop),
                        ("Автоатака", Action::AutoAttack),
                        ("Улучшить завод", Action::UpgradeKil),
                        ("4 дрона на краулер", Action::UpgradeCrawler),
                        ("Поддержать электротанк", Action::ElectricSupport),
                        ("Радиусы выбранных", Action::Ranges),
                    ] {
                        button(p, font, name, a);
                    }
                });
                p.spawn(row()).with_children(|p| {
                    button(p, font, "Разгрузить", Action::CrawlerUnload);
                    for (name, mode) in [
                        ("Движение", CrawlerMode::Move),
                        ("Сбор", CrawlerMode::Reclaim),
                        ("Бурение", CrawlerMode::Drill),
                    ] {
                        button(p, font, name, Action::CrawlerMode(mode));
                    }
                });
                label(
                    p,
                    font,
                    "ПКМ: Сбор — по обломкам · Бурение — по породе",
                    12.0,
                    theme::MUTED,
                );
                label(
                    p,
                    font,
                    "Разгрузить — ближайший склад · ПКМ по гребню — выбрать склад",
                    12.0,
                    theme::MUTED,
                );
                for site in 0..4 {
                    label(
                        p,
                        font,
                        &format!("Площадка {} · дронов на стройку", site + 1),
                        11.0,
                        theme::MUTED,
                    );
                    p.spawn(row()).with_children(|p| {
                        for quota in [2, 4, 6, 8] {
                            button(p, font, &format!("{quota}"), Action::SiteQuota(site, quota));
                        }
                    });
                }
            });
            p.spawn(Node {
                width: percent(31),
                flex_direction: FlexDirection::Column,
                row_gap: px(9),
                ..default()
            })
            .with_children(|p| {
                label(p, font, "ВООРУЖЕНИЕ", 11.0, theme::MUTED);
                p.spawn((row(), BattleLoadout)).with_children(|p| {
                    for (name, w) in [
                        ("По цели", None),
                        ("Фугас", Some(BattleWeapon::Blast)),
                        ("Бронебойный", Some(BattleWeapon::Kinetic)),
                        ("Энергия", Some(BattleWeapon::Energy)),
                        ("Аннигиляция", Some(BattleWeapon::Annihilation)),
                        ("Огнемёт", Some(BattleWeapon::Flame)),
                    ] {
                        button(p, font, name, Action::BattleWeapon(w));
                    }
                });
                p.spawn((row(), SoloLoadout)).with_children(|p| {
                    for (name, w) in [
                        ("Фугас", 0),
                        ("Энергия", 1),
                        ("Аннигиляция", 2),
                        ("Бронебойный", 5),
                        ("Огнемёт", 3),
                        ("Пулемёт", 4),
                        ("Лазер", 6),
                    ] {
                        button(p, font, name, Action::Weapon(w));
                    }
                });
                p.spawn((
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..font.clone()
                    },
                    TextColor(theme::ACCENT),
                    HudText(2),
                ));
            });
        });

    // RosterStrip — PANEL_GLASS strip, users.rgba select-all + count, grouping toggle, conditional ‹ ›, 64x58 unit & kind tiles.
    let initial_roster_cap = 64usize.min(modding::range::MAX_RANGE_UNITS);
    let strip_entity = commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                left: px(186),
                right: Val::Auto,
                bottom: px(64),
                padding: UiRect::axes(px(8), px(5)),
                column_gap: px(6),
                row_gap: px(4),
                border: UiRect::ZERO,
                max_width: px(860),
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                ..default()
            },
            camera,
        ))
        .insert((
            RosterStrip,
            optical_ui::Rail,
            BackgroundColor(theme::PANEL_GLASS),
        ))
        .with_children(|p| {
            theme::corners(p);
            // Left controls: Select-All button (users.rgba 16x16 + selected count).
            p.spawn((
                Button,
                theme::Style::Pixel,
                Action::SelectAllOwn,
                Node {
                    min_height: px(32),
                    padding: UiRect::axes(px(7), px(4)),
                    column_gap: px(5),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::NONE),
            ))
            .with_children(|p| {
                if let Some(h) = icon_users {
                    p.spawn((
                        ImageNode {
                            image: h,
                            color: theme::INSTRUMENT,
                            ..default()
                        },
                        Node {
                            width: px(16),
                            height: px(16),
                            flex_shrink: 0.,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                } else {
                    p.spawn((
                        Text::new("Все"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..font.clone()
                        },
                        TextColor(theme::TEXT),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ));
                }
                p.spawn((
                    HudText(16),
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..data.clone()
                    },
                    TextColor(theme::TEXT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            });

            // Grouping toggle button (grid-3x3.rgba).
            p.spawn((
                Button,
                theme::Style::Pixel,
                Action::ToggleRosterGrouping,
                HudPart::RosterGroupToggle,
                Node {
                    min_width: px(28),
                    min_height: px(32),
                    padding: UiRect::axes(px(6), px(4)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(px(2)),
                    border_radius: BorderRadius::ZERO,
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::NONE),
            ))
            .with_children(|p| {
                if let Some(h) = icon_grid {
                    p.spawn((
                        ImageNode {
                            image: h,
                            color: theme::LAVENDER,
                            ..default()
                        },
                        Node {
                            width: px(14),
                            height: px(14),
                            flex_shrink: 0.,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                } else {
                    p.spawn((
                        Text::new("×"),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..data.clone()
                        },
                        TextColor(theme::LAVENDER),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ));
                }
            });

            // Conditional paginator (shown ONLY when display_pages > 1).
            let prev = button(p, font, "‹", Action::RosterPage(-1));
            p.commands().entity(prev).insert(HudPart::RosterPager);
            let label_id = label(p, data, "", 12.5, theme::LAVENDER);
            p.commands()
                .entity(label_id)
                .insert((HudText(5), HudPart::RosterPager));
            let next = button(p, font, "›", Action::RosterPage(1));
            p.commands().entity(next).insert(HudPart::RosterPager);

            p.spawn((
                Node {
                    width: px(1),
                    height: px(32),
                    margin: UiRect::horizontal(px(2)),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ));

            for id in 0..initial_roster_cap {
                spawn_roster_tile(
                    p,
                    font,
                    data,
                    RosterSlot::Unit(id),
                    Action::SelectUnit(id),
                    "",
                );
            }
            for (idx, kind) in RangeUnitKind::ALL.into_iter().enumerate() {
                spawn_roster_tile(
                    p,
                    font,
                    data,
                    RosterSlot::Kind(idx),
                    Action::SelectKind(kind),
                    crate::unit_names::names(kind).short,
                );
            }
        })
        .id();
    commands.insert_resource(RosterPool {
        strip: strip_entity,
        unit_cap: initial_roster_cap,
        font: font.clone(),
        data_font: data.clone(),
    });

    commands
        .spawn(chrome(
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(132),
                width: percent(47),
                padding: UiRect::all(px(10)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                ..default()
            },
            camera,
        ))
        .insert(BattleControls)
        .with_children(|p| {
            label(p, font, "ПОЛИГОН · РЕЖИМ И СЦЕНАРИЙ", 11.0, theme::MUTED);
            p.spawn(row()).with_children(|p| {
                button(p, font, "Свободный полигон", Action::FreeRange);
                button(p, font, "Управлять без боя", Action::FreeControl);
                button(p, font, "Начать бой", Action::BattleStart);
                button(p, font, "Повторить бой", Action::BattleReplay);
                button(p, font, "Другой бой", Action::BattleChoose);
                let manual = button(p, font, "Управлять юнитом", Action::Play);
                p.commands().entity(manual).insert(RangeOnly);
                let summary = button(p, font, "Сводка", Action::Drawer(5));
                p.commands().entity(summary).insert(BattleButton);
                button(p, font, "К цели задачи", Action::MissionTarget);
                button(p, font, "Выбрать исполнителей", Action::MissionParticipants);
            });
        });
    commands
        .spawn((
            SelectionBox,
            Node {
                position_type: PositionType::Absolute,
                display: Display::None,
                border: UiRect::all(px(theme::HAIRLINE)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.16, 0.68, 0.92, 0.08)),
            BorderColor::all(theme::CYAN.with_alpha(0.92)),
            FocusPolicy::Pass,
            UiTargetCamera(camera),
        ))
        .with_children(|p| {
            theme::corners(p);
        });
    // BriefingCard — P2-12: 2px left CYAN rail + corners_card (no 3-sided solid cyan box).
    commands
        .spawn((
            BriefingCard,
            ScrollPanel,
            ScrollPosition::default(),
            PanelRoot,
            theme::Style::Pixel,
            bevy::ui::RelativeCursorPosition::default(),
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(132),
                width: percent(47),
                padding: UiRect::all(px(10)),
                border: UiRect::left(px(2)),
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS),
            BorderColor::all(theme::CYAN.with_alpha(0.82)),
            UiTargetCamera(camera),
        ))
        .with_children(|p| {
            theme::corners_card(p);
            p.spawn((
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..font.clone()
                },
                TextColor(theme::TEXT),
                HudText(3),
            ));
            p.spawn((Button, Action::ToggleBriefing, Node {
                align_self: AlignSelf::Start, padding: UiRect::axes(px(6), px(2)), ..default()
            }, BackgroundColor(theme::PANEL_SHEET))).with_children(|p| {
                p.spawn((HudText(250), Text::new(""), font.clone(), TextColor(theme::MUTED), Pickable::IGNORE));
            });
        });
}
fn weapon_name(w: BattleWeapon) -> &'static str {
    match w {
        BattleWeapon::Blast => "Фугас",
        BattleWeapon::Kinetic => "Бронебойный",
        BattleWeapon::MachineGun => "Два пулемёта",
        BattleWeapon::Energy => "Энергопушка",
        BattleWeapon::Annihilation => "Аннигиляционная пушка",
        BattleWeapon::Laser => "Тяжёлый лазер",
        BattleWeapon::Lightning => "Электрический разряд",
        BattleWeapon::Canister => "Картечь",
        BattleWeapon::Siege => "Осадный фугас T3",
        BattleWeapon::Nuclear => "Ядерная ракета · ручной запуск",
        BattleWeapon::Flame => "Огнемёт",
    }
}

fn unit_roster_hp_pct(u: &sim_core::blast::read_model::Unit) -> i32 {
    if !u.status.alive {
        return 0;
    }
    let pct = |v: fx::Fx| v.mul(fx::Fx::from_int(100)).to_int_trunc().clamp(0, 100);
    let core = pct(u.integrity.core);
    let eng = pct(u.integrity.engine);
    let drv = pct(u.integrity.drive);
    // Blend core + subsystem integrity for mobile units so exterior/subsystem battle damage
    // shows clearly before sudden core collapse, while buildings report core directly.
    let mut sum = core * 2;
    let mut w = 2;
    if eng > 0 || u.status.engine {
        sum += eng;
        w += 1;
    }
    if drv > 0 {
        sum += drv;
        w += 1;
    }
    (sum / w).min(core.clamp(0, 100)).clamp(0, 100)
}

fn unit_shield_state(
    u: &sim_core::blast::read_model::Unit,
    sim: Option<&BlastRange>,
) -> Option<(i32, bool)> {
    let sim = sim?;
    if !u.status.alive || sim.shields.is_empty() {
        return None;
    }
    let cap = sim.shield_tuning().capacity.max(1) as f32;
    let ux = u.position[0].to_f64_lossy() as f32;
    let uz = u.position[2].to_f64_lossy() as f32;
    let mut best: Option<(i32, bool)> = None;
    for s in &sim.shields {
        let dx = ux - s.at[0] as f32;
        let dz = uz - s.at[2] as f32;
        let reach = s.radius as f32 + 12.0;
        if dx * dx + dz * dz <= reach * reach {
            let standing = s.down == 0 && s.charge > 0;
            let pct = if standing {
                ((s.charge as f32 / cap) * 100.0).round().clamp(0.0, 100.0) as i32
            } else {
                0
            };
            let better = match best {
                None => true,
                Some((bp, bs)) => (standing && !bs) || (standing == bs && pct > bp),
            };
            if better {
                best = Some((pct, standing));
            }
        }
    }
    best
}

/// Lazily grow `RosterSlot::Unit` tiles beyond the initial 64-slot pool so
/// high-unit-count railway battles (`64..MAX_RANGE_UNITS`) never render blank tiles.
pub fn grow_roster_pool(
    mut commands: Commands,
    snapshot: Res<super::super::ui_snapshot::UiSnapshot>,
    pool: Option<ResMut<RosterPool>>,
) {
    let Some(mut pool) = pool else { return };
    let Some(view) = snapshot.view.as_ref() else { return };
    let want = view.units.len().min(modding::range::MAX_RANGE_UNITS);
    if want <= pool.unit_cap {
        return;
    }
    let start = pool.unit_cap;
    let strip = pool.strip;
    let font = pool.font.clone();
    let data = pool.data_font.clone();
    commands.entity(strip).with_children(|p| {
        for id in start..want {
            spawn_roster_tile(
                p,
                &font,
                &data,
                RosterSlot::Unit(id),
                Action::SelectUnit(id),
                "",
            );
        }
    });
    pool.unit_cap = want;
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn refresh(
    scene: Res<super::super::ui_snapshot::UiSnapshot>,
    edit: Res<Workshop>,
    panel: Res<Panel>,
    _spatial: Option<Res<spatial_ui::State>>,
    (catalog, control_groups, pilot, settings, live_scene, mining, geo, planner): (
        Option<Res<construction::Catalog>>,
        Option<Res<workbench::ControlGroups>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<knobs::Overrides>>,
        Option<Res<Scene>>,
        Option<Res<mining_regions::ToolState>>,
        Option<Res<geo_scan::GeoScanState>>,
        Option<Res<rail::RailPlanner>>,
    ),
    windows: Query<&Window>,
    (energy_cells, header_nodes, production_nodes): (
        Query<(&HudPart, &bevy::ui::RelativeCursorPosition)>,
        Query<&ComputedNode, With<HeaderIsland>>,
        Query<&ComputedNode, With<construction::production_hud::Root>>,
    ),
    mut text: Query<
        (
            Option<&HudText>,
            Option<&RosterGroupText>,
            Option<&AutoFireLabel>,
            &mut Text,
            Option<&mut TextColor>,
        ),
        Or<(With<HudText>, With<RosterGroupText>, With<AutoFireLabel>)>,
    >,
    mut nodes: Query<
        (
            &mut Node,
            Option<&Drawer>,
            Option<&Roster>,
            Option<&RosterKindTile>,
            Option<&BattleLoadout>,
            Option<&SoloLoadout>,
            Option<&BattleButton>,
            Option<&Action>,
            Option<&BriefingCard>,
            Option<&RosterStrip>,
            Option<&CommandDeck>,
            Option<&BattleControls>,
            Option<&FixedCommand>,
            (
                Option<&HeaderBrand>,
                Option<&HudPart>,
                Has<HeaderEconomy>,
                Has<HeaderForce>,
            ),
        ),
        (
            Without<RosterThumbSlot>,
            Without<RosterHpSlot>,
            Without<RosterShieldTrack>,
            Without<RosterShieldSlot>,
            Without<RosterBracketSlot>,
        ),
    >,
    tile_interactions: Query<
        (&Interaction, Option<&Roster>, Option<&RosterKindTile>),
        Or<(With<Roster>, With<RosterKindTile>)>,
    >,
    (
        mut header_meters,
        mut roster_thumbs,
        mut roster_hps,
        mut roster_shield_tracks,
        mut roster_shields,
        mut roster_brackets,
        mut pause_icons,
    ): (
        Query<
            (&HeaderMeter, &mut BackgroundColor),
            (
                Without<RosterHpSlot>,
                Without<RosterShieldTrack>,
                Without<RosterShieldSlot>,
            ),
        >,
        Query<
            (&RosterThumbSlot, &mut Node, &mut ImageNode),
            (
                Without<PauseIcon>,
                Without<RosterHpSlot>,
                Without<RosterShieldTrack>,
                Without<RosterShieldSlot>,
                Without<RosterBracketSlot>,
            ),
        >,
        Query<
            (&RosterHpSlot, &mut Node, &mut BackgroundColor),
            (
                Without<HeaderMeter>,
                Without<RosterThumbSlot>,
                Without<RosterShieldTrack>,
                Without<RosterShieldSlot>,
                Without<RosterBracketSlot>,
            ),
        >,
        Query<
            (&RosterShieldTrack, &mut Node),
            (
                Without<RosterThumbSlot>,
                Without<RosterHpSlot>,
                Without<RosterShieldSlot>,
                Without<RosterBracketSlot>,
            ),
        >,
        Query<
            (&RosterShieldSlot, &mut Node, &mut BackgroundColor),
            (
                Without<HeaderMeter>,
                Without<RosterThumbSlot>,
                Without<RosterHpSlot>,
                Without<RosterShieldTrack>,
                Without<RosterBracketSlot>,
            ),
        >,
        Query<
            (&RosterBracketSlot, &mut Node),
            (
                Without<RosterThumbSlot>,
                Without<RosterHpSlot>,
                Without<RosterShieldTrack>,
                Without<RosterShieldSlot>,
            ),
        >,
        Query<(&PauseIcon, &mut ImageNode), Without<RosterThumbSlot>>,
    ),
) {
    let Some(view) = &scene.view else { return };
    let battle = view.battle;
    let compact = windows
        .single()
        .is_ok_and(|w| w.width() < 1280.0 || w.height() < 760.0);
    let viewport = windows
        .single()
        .map_or(Vec2::new(1920., 1080.), |w| w.size() / scale(w.size()));
    let compact_nav = viewport.x < 1480.0 || viewport.y < 780.0;
    let header_width = header_nodes
        .iter()
        .map(|n| n.size().x * n.inverse_scale_factor())
        .fold(0., f32::max);
    let queue_width = production_nodes.iter()
        .map(|node| node.size().x * node.inverse_scale_factor())
        .fold(0., f32::max);
    let (notice_at, notice_width, notice_height) = notice_layout(viewport, header_width, queue_width);
    let energy_hovered = energy_cells.iter().any(|(part, cursor)| *part == HudPart::EnergyCell && cursor.cursor_over());
    let mass_hovered = energy_cells
        .iter()
        .any(|(part, cursor)| *part == HudPart::MassCell && cursor.cursor_over());
    let selected = if battle {
        edit.controlled
            .and_then(|i| view.units.get(i).map(|u| (i, u)))
    } else {
        Some((usize::MAX, &view.gun))
    };
    let selected_ids = if battle {
        view.selected_allies(edit.controlled, &edit.selected_units)
    } else {
        Vec::new()
    };
    let loadout_count = selected_ids
        .iter()
        .filter(|&&i| {
            view.units
                .get(i)
                .is_some_and(|u| matches!(u.kind, RangeUnitKind::Tank | RangeUnitKind::Artillery))
        })
        .count();
    let roster: Vec<usize> = view
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.allied && u.status.alive)
        .map(|(i, _)| i)
        .collect();

    let sim_ref = live_scene.as_deref().map(|s| &s.sim);
    let mut kind_counts = [0usize; RangeUnitKind::ALL.len()];
    let mut kind_hp_sum = [0i64; RangeUnitKind::ALL.len()];
    let mut kind_shield_sum = [0i64; RangeUnitKind::ALL.len()];
    let mut kind_shield_count = [0usize; RangeUnitKind::ALL.len()];
    let mut kind_shield_standing = [false; RangeUnitKind::ALL.len()];
    let mut kind_selected = [false; RangeUnitKind::ALL.len()];
    let mut kind_group = [None::<u8>; RangeUnitKind::ALL.len()];
    if battle {
        for &unit_id in &roster {
            if let Some(u) = view.units.get(unit_id) {
                let idx = RangeUnitKind::ALL
                    .iter()
                    .position(|&k| k == u.kind)
                    .unwrap_or(0);
                kind_counts[idx] += 1;
                let hp = unit_roster_hp_pct(u);
                kind_hp_sum[idx] += i64::from(hp);
                if let Some((sh_pct, standing)) = unit_shield_state(u, sim_ref) {
                    kind_shield_sum[idx] += i64::from(sh_pct);
                    kind_shield_count[idx] += 1;
                    if standing {
                        kind_shield_standing[idx] = true;
                    }
                }
                if selected_ids.contains(&unit_id) {
                    kind_selected[idx] = true;
                }
                if let Some(g) = control_groups.as_ref().and_then(|cg| cg.group_of(unit_id)) {
                    kind_group[idx] = Some(kind_group[idx].map_or(g, |cur| cur.min(g)));
                }
            }
        }
    }
    let active_kind_indices: Vec<usize> = (0..RangeUnitKind::ALL.len())
        .filter(|&idx| kind_counts[idx] > 0)
        .collect();

    let page_size = roster_page_size(viewport.x);
    let grouped = battle && panel.is_roster_grouped(roster.len(), page_size);
    let display_total = if grouped {
        active_kind_indices.len()
    } else {
        roster.len()
    };
    let display_pages = display_total.div_ceil(page_size).max(1);
    let display_page = panel.roster_page % display_pages;
    let catalog_hidden = catalog.as_ref().is_none_or(|c| c.is_hidden());

    let command_keys = command_keys_enabled(battle, &edit, pilot.as_deref(), settings.as_deref(), catalog.as_deref());
    let has_mass = battle && scene.matter_total.is_some();
    let has_energy = battle && (scene.matter_total.is_some() || scene.energy_total != (0, 0));
    let has_economy = has_mass || has_energy;
    let show_force = battle && viewport.x >= 1180.;
    let guide = live_scene.as_deref()
        .filter(|s| s.generation == view.generation)
        .and_then(|s| colony::guide::command_base(
            s, &edit, &panel, mining.as_deref(), geo.as_deref(), catalog.as_deref(),
            planner.as_ref().is_some_and(|p| p.active),
        ));

    for (
        mut node,
        drawer,
        roster_button,
        kind_button,
        loadout,
        solo,
        battle_button,
        action,
        briefing,
        strip,
        deck,
        battle_controls,
        fixed,
        (brand, part, header_econ, header_force),
    ) in &mut nodes
    {
        if deck.is_some() {
            let height = px(if compact { 210 } else { 160 });
            if node.height != height {
                node.height = height;
            }
        }
        if drawer.is_some() {
            let width = px(if compact { 316 } else { 336 });
            if node.width != width { node.width = width; }
            let queue_height = production_nodes.iter().map(|n| n.size().y * n.inverse_scale_factor()).fold(0., f32::max);
            let top = px((12. + queue_height + 8.).max(74.));
            if node.top != top { node.top = top; }
            let bottom = px(if compact { 116 } else { 196 });
            if node.bottom != bottom {
                node.bottom = bottom;
            }
        }
        if briefing.is_some() {
            let w = px(notice_width);
            let max_w = percent(42);
            let l = px(notice_at.x);
            let t = px(notice_at.y);
            let max_h = if panel.mission.is_some() {
                px(if panel.briefing_expanded { viewport.y * 0.55 } else { viewport.y * 0.32 })
            } else if notice_height.is_finite() {
                px(notice_height)
            } else {
                Val::Auto
            };
            let ov = Overflow::scroll_y();
            if node.width != w {
                node.width = w;
            }
            if node.max_width != max_w {
                node.max_width = max_w;
            }
            if node.left != l {
                node.left = l;
            }
            if node.right != Val::Auto {
                node.right = Val::Auto;
            }
            if node.top != t {
                node.top = t;
            }
            if node.max_height != max_h {
                node.max_height = max_h;
            }
            if node.overflow != ov {
                node.overflow = ov;
            }
        }
        if battle_controls.is_some() {
            let l = px(if compact { 182 } else { 16 });
            let r = if battle && compact {
                px(if panel.drawer != 0 { 362 } else { 16 })
            } else {
                Val::Auto
            };
            let t = px(132);
            let w = if !battle {
                px(230)
            } else if compact {
                Val::Auto
            } else {
                px(420)
            };
            if node.left != l {
                node.left = l;
            }
            if node.right != r {
                node.right = r;
            }
            if node.top != t {
                node.top = t;
            }
            if node.width != w {
                node.width = w;
            }
        }
        if strip.is_some() {
            let compact = construction::is_compact_dock(viewport);
            let left = px(construction::catalogue_left(viewport));
            let bottom = px(if compact { 64. } else { 16. });
            let max_w = px((viewport.x - construction::catalogue_left(viewport) - 226.).clamp(96., 1000.));
            if node.left != left { node.left = left; }
            if node.bottom != bottom { node.bottom = bottom; }
            if node.right != Val::Auto { node.right = Val::Auto; }
            if node.max_width != max_w { node.max_width = max_w; }
        }
        match part {
            Some(HudPart::MassValueRow) => {
                let mw = px(if compact { 118.0 } else { 138.0 });
                if node.min_width != mw {
                    node.min_width = mw;
                }
            }
            Some(HudPart::EnergyValueRow) => {
                let mw = px(if compact { 116.0 } else { 132.0 });
                if node.min_width != mw {
                    node.min_width = mw;
                }
            }
            Some(HudPart::NavButton) => {
                let (w, h, pad, gap) = if compact_nav {
                    (px(30), px(30), UiRect::ZERO, px(0))
                } else {
                    (Val::Auto, Val::Auto, UiRect::axes(px(9), px(4)), px(6))
                };
                if node.width != w {
                    node.width = w;
                }
                if node.height != h {
                    node.height = h;
                }
                if node.padding != pad {
                    node.padding = pad;
                }
                if node.column_gap != gap {
                    node.column_gap = gap;
                }
            }
            _ => {}
        }
        let visible = if let Some(p) = part {
            match p {
                HudPart::MassCell => Some(has_mass),
                HudPart::MassHint => Some(has_mass && mass_hovered),
                HudPart::MassDivider => Some(has_mass && has_energy),
                HudPart::EnergyCell => Some(has_energy),
                HudPart::EnergyHint => Some(has_energy && energy_hovered),
                HudPart::ForceLeadDivider => Some(has_economy && show_force),
                HudPart::StatusLeadDivider => Some(has_economy || show_force),
                HudPart::NavLabel => Some(!compact_nav),
                HudPart::CommandKey(key) => Some(command_keys && command_key_available(*key, !catalog_hidden)),
                HudPart::RosterPager => Some(battle && display_pages > 1),
                HudPart::RosterGroupToggle => Some(battle && roster.len() > 1),
                HudPart::MassValueRow | HudPart::EnergyValueRow => None,
                HudPart::NavButton => {
                    if action == Some(&Action::Pause) {
                        Some(!edit.editing)
                    } else {
                        None
                    }
                }
            }
        } else if fixed.is_some() {
            Some(guide.is_none() || !action.is_some_and(|a| colony::guide::combat_only(*a)))
        } else if deck.is_some() {
            Some(false)
        } else if brand.is_some() {
            Some(false)
        } else if battle_controls.is_some() {
            Some(false)
        } else if drawer.is_some() {
            Some(panel.drawer != 0)
        } else if let Some(Roster(i)) = roster_button {
            Some(
                battle
                    && !grouped
                    && roster
                        .iter()
                        .skip(display_page * page_size)
                        .take(page_size)
                        .any(|id| id == i),
            )
        } else if let Some(RosterKindTile(idx)) = kind_button {
            Some(
                battle
                    && grouped
                    && active_kind_indices
                        .iter()
                        .skip(display_page * page_size)
                        .take(page_size)
                        .any(|k| k == idx),
            )
        } else if matches!(action, Some(Action::RosterPage(_))) {
            Some(battle && display_pages > 1)
        } else if loadout.is_some() {
            Some(battle && loadout_count > 0)
        } else if matches!(action, Some(Action::BattleWeapon(Some(BattleWeapon::Flame)))) {
            Some(
                battle
                    && selected_ids.iter().any(|&id| {
                        view.units
                            .get(id)
                            .is_some_and(|u| u.kind == RangeUnitKind::Tank && u.status.alive)
                    }),
            )
        } else if solo.is_some() {
            Some(!battle)
        } else if matches!(action, Some(Action::FreeRange)) {
            Some(!battle)
        } else if matches!(action, Some(Action::FreeControl)) {
            Some(battle && edit.editing && view.phase == sim_core::blast::battle::Phase::Setup)
        } else if matches!(action, Some(Action::NuclearLaunch)) {
            Some(
                battle
                    && !edit.editing
                    && view.phase == sim_core::blast::battle::Phase::Fighting
                    && selected_ids.iter().any(|&id| {
                        view.units.get(id).is_some_and(|u| {
                            u.kind == RangeUnitKind::NuclearSilo
                                && u.status.alive
                                && u.status.weapon
                        })
                    }),
            )
        } else if matches!(action, Some(Action::CrawlerMode(_) | Action::CrawlerUnload)) {
            Some(
                battle
                    && scene.expedition.is_none()
                    && !edit.editing
                    && selected_ids.iter().any(|&id| {
                        view.units.get(id).is_some_and(|u| {
                            matches!(u.kind, RangeUnitKind::Crawler) && u.status.alive
                        })
                    }),
            )
        } else if matches!(action, Some(Action::UpgradeKil)) {
            Some(
                battle
                    && !edit.editing
                    && selected_ids.iter().any(|&id| {
                        view.units.get(id).is_some_and(|u| {
                            matches!(
                                u.kind,
                                RangeUnitKind::KilFactoryT1
                                    | RangeUnitKind::KilFactoryT2
                                    | RangeUnitKind::KilFactoryT3
                            ) && u.status.alive
                        })
                    }),
            )
        } else if matches!(action, Some(Action::ElectricSupport)) {
            Some(
                battle
                    && !edit.editing
                    && selected_ids.iter().any(|&id| {
                        view.units
                            .get(id)
                            .is_some_and(|u| u.kind == RangeUnitKind::LightningTank && u.status.alive)
                    }),
            )
        } else if matches!(action, Some(Action::Fire | Action::AutoAttack)) {
            Some(
                !battle
                    || (view.phase == sim_core::blast::battle::Phase::Fighting
                        && (selected_ids.is_empty()
                            || selected_ids.iter().any(|&id| {
                                view.units
                                    .get(id)
                                    .is_some_and(|u| u.kind != RangeUnitKind::NuclearSilo)
                            }))),
            )
        } else if matches!(action, Some(Action::FreePlacement)) {
            Some(battle && !panel.sandbox && scene.expedition.is_none())
        } else if matches!(action, Some(Action::BattleReplay)) {
            Some(battle && view.phase != sim_core::blast::battle::Phase::Setup)
        } else if matches!(action, Some(Action::BattleChoose)) {
            Some(battle)
        } else if matches!(action, Some(Action::Pause)) {
            Some(!edit.editing)
        } else if battle_button.is_some() {
            Some(
                battle
                    && (action != Some(&Action::BattleStart)
                        || view.phase == sim_core::blast::battle::Phase::Setup),
            )
        } else if matches!(
            action,
            Some(Action::MissionTarget | Action::MissionParticipants)
        ) {
            Some(
                battle
                    && panel
                        .mission
                        .as_ref()
                        .is_some_and(|m| m.active_goal(view).is_some()),
            )
        } else if action == Some(&Action::ToggleBriefing) {
            Some(panel.mission.is_some())
        } else if briefing.is_some() {
            Some(
                !(compact && panel.drawer != 0)
                    && (!scene.notice.is_empty()
                        || (battle && view.phase == sim_core::blast::battle::Phase::Setup)
                        || panel.mission.is_some()
                        || (!battle && !panel.briefing.is_empty())),
            )
        } else if strip.is_some() {
            Some(battle && view.counts[0] > 0 && catalog_hidden)
        } else if header_econ {
            Some(has_economy)
        } else if header_force {
            Some(show_force)
        } else {
            None
        };
        if let Some(show) = visible {
            let want = if show { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
    }

    // Dynamic Pause/Play icon switching (P0-5).
    for (pause_ic, mut img) in &mut pause_icons {
        let want = if scene.paused {
            &pause_ic.play
        } else {
            &pause_ic.pause
        };
        if &img.image != want {
            img.image = want.clone();
        }
    }

    // 20-segment 120x3px resource meters (P0-1):
    // Mass: held / cap (AMBER at >= 95% full, else CYAN).
    // Energy: load dem / max(gen, 1) with NO 0.18 floor; all 20 DANGER on deficit (dem > gen).
    let mass_ratio = scene.matter_total.map_or(0.0, |(held, cap)| {
        if cap == 0 {
            0.0
        } else {
            (held as f32 / cap as f32).clamp(0.0, 1.0)
        }
    });
    let mass_full = mass_ratio >= 0.95;
    let (gen_e, dem_e) = scene.energy_total;
    let energy_deficit = battle && dem_e > gen_e;
    let energy_load_ratio = if gen_e == 0 && dem_e == 0 {
        0.0
    } else if energy_deficit {
        1.0
    } else {
        (dem_e as f32 / gen_e.max(1) as f32).clamp(0.0, 1.0)
    };
    for (HeaderMeter(kind, seg), mut bg) in &mut header_meters {
        let next = if *kind == 0 {
            let lit = (*seg as f32 + 0.5) / 20.0 <= mass_ratio;
            if !lit {
                theme::FRAME.with_alpha(0.18)
            } else if mass_full {
                theme::AMBER
            } else {
                theme::CYAN.with_alpha(0.42)
            }
        } else if energy_deficit {
            theme::DANGER
        } else {
            let lit = (*seg as f32 + 0.5) / 20.0 <= energy_load_ratio;
            if lit {
                theme::CYAN.with_alpha(0.42)
            } else {
                theme::FRAME.with_alpha(0.18)
            }
        };
        if bg.0 != next {
            bg.0 = next;
        }
    }

    let mut hovered_unit = [false; modding::range::MAX_RANGE_UNITS];
    let mut hovered_kind = [false; RangeUnitKind::ALL.len()];
    for (interaction, roster_u, roster_k) in &tile_interactions {
        if *interaction != Interaction::None {
            if let Some(Roster(id)) = roster_u {
                if *id < hovered_unit.len() {
                    hovered_unit[*id] = true;
                }
            }
            if let Some(RosterKindTile(idx)) = roster_k {
                if *idx < hovered_kind.len() {
                    hovered_kind[*idx] = true;
                }
            }
        }
    }

    for (RosterThumbSlot(slot), mut node, mut img) in &mut roster_thumbs {
        let (handle, sel) = match *slot {
            RosterSlot::Unit(id) => {
                let h = view
                    .units
                    .get(id)
                    .filter(|u| battle && u.allied && u.status.alive)
                    .and_then(|u| catalog.as_ref().and_then(|c| c.profile_icon(u.kind)))
                    .unwrap_or_default();
                (h, selected_ids.contains(&id))
            }
            RosterSlot::Kind(idx) => {
                let kind = RangeUnitKind::ALL[idx];
                let h = if battle && kind_counts[idx] > 0 {
                    catalog
                        .as_ref()
                        .and_then(|c| c.profile_icon(kind))
                        .unwrap_or_default()
                } else {
                    Handle::default()
                };
                (h, kind_selected[idx])
            }
        };
        let display = if handle != Handle::default() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let settled = if handle == Handle::default() {
            Color::NONE
        } else if sel {
            Color::WHITE
        } else {
            Color::srgba(0.84, 0.92, 0.98, 0.86)
        };
        if img.image != handle || img.color != settled {
            img.image = handle;
            img.color = settled;
        }
    }

    for (RosterBracketSlot(slot), mut node) in &mut roster_brackets {
        let show = battle
            && match *slot {
                RosterSlot::Unit(id) => {
                    selected_ids.contains(&id) || hovered_unit.get(id).copied().unwrap_or(false)
                }
                RosterSlot::Kind(idx) => {
                    kind_selected[idx] || hovered_kind.get(idx).copied().unwrap_or(false)
                }
            };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }

    // Always-visible combat roster HP/core + shield bars even when NOT selected (`NEW-P1-05`).
    for (RosterHpSlot(slot), mut node, mut bg) in &mut roster_hps {
        let (hp, sel) = match *slot {
            RosterSlot::Unit(id) => {
                let hp = view.units.get(id).map_or(0, unit_roster_hp_pct);
                (hp, selected_ids.contains(&id))
            }
            RosterSlot::Kind(idx) => {
                let c = kind_counts[idx];
                let avg = if c > 0 {
                    (kind_hp_sum[idx] / c as i64).clamp(0, 100) as i32
                } else {
                    0
                };
                (avg, kind_selected[idx])
            }
        };
        let display = if battle && hp > 0 {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let width = percent(if hp <= 0 {
            0.0
        } else {
            (hp as f32).clamp(6.0, 100.0)
        });
        if node.width != width {
            node.width = width;
        }
        let next = if hp >= 65 {
            theme::CYAN.with_alpha(if sel { 1.0 } else { 0.90 })
        } else if hp >= 30 {
            theme::AMBER
        } else {
            theme::DANGER
        };
        if bg.0 != next {
            bg.0 = next;
        }
    }

    for (RosterShieldTrack(slot), mut node) in &mut roster_shield_tracks {
        let has_shield = battle
            && match *slot {
                RosterSlot::Unit(id) => view
                    .units
                    .get(id)
                    .is_some_and(|u| unit_shield_state(u, sim_ref).is_some()),
                RosterSlot::Kind(idx) => kind_shield_count[idx] > 0,
            };
        let display = if has_shield {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }

    for (RosterShieldSlot(slot), mut node, mut bg) in &mut roster_shields {
        let (sh_state, sel) = match *slot {
            RosterSlot::Unit(id) => (
                view.units
                    .get(id)
                    .and_then(|u| unit_shield_state(u, sim_ref)),
                selected_ids.contains(&id),
            ),
            RosterSlot::Kind(idx) => {
                let c = kind_shield_count[idx];
                let state = (c > 0).then(|| {
                    (
                        (kind_shield_sum[idx] / c as i64).clamp(0, 100) as i32,
                        kind_shield_standing[idx],
                    )
                });
                (state, kind_selected[idx])
            }
        };
        let (pct, standing) = sh_state.unwrap_or((0, false));
        let width = percent(if !battle || sh_state.is_none() || pct <= 0 {
            0.0
        } else {
            (pct as f32).clamp(6.0, 100.0)
        });
        if node.width != width {
            node.width = width;
        }
        let next = if standing {
            Color::srgba(0.42, 0.90, 1.0, if sel { 1.0 } else { 0.90 })
        } else {
            theme::AMBER.with_alpha(0.65)
        };
        if bg.0 != next {
            bg.0 = next;
        }
    }

    let auto_count = selected_ids.iter().filter(|&&i| {
        view.units.get(i).is_some_and(|unit| unit.order == Some(sim_core::blast::battle::Order::Auto))
    }).count();
    let auto_fire_active = if battle { auto_count > 0 && auto_count == selected_ids.len() } else { view.auto_attack };
    let industrial = match selected_ids.as_slice() {
        [id] if battle && view.phase == sim_core::blast::battle::Phase::Fighting => {
            industrial_shortcut(
                sim_ref.and_then(|sim| sim.faction(true)),
                view.units.get(*id).map(|unit| unit.kind),
                auto_fire_active,
            )
        }
        _ => None,
    };
    let separate_energy = text
        .iter()
        .any(|(hud_id, _, _, _, _)| hud_id.is_some_and(|id| id.0 == 11));

    for (hud_id, group_badge, auto_fire, mut t, color) in &mut text {
        if let Some(id) = hud_id.filter(|id| matches!(id.0, 93 | 94)) {
            let caption = match (id.0, guide) {
                (93, Some(base)) if panel.ground_move && panel.colony_aim == Some((view.generation, base)) => "Отмена",
                (93, Some(_)) => "Рост",
                (94, Some(_)) => "Снять",
                (93, None) => "Ход",
                _ => "Стоп",
            };
            if t.as_str() != caption { **t = caption.to_owned(); }
            continue;
        }
        if hud_id.is_some_and(|id| id.0 == 91) {
            let (state, ink) = if industrial.is_some() {
                ("", theme::TEXT)
            } else if auto_fire_active {
                ("ВКЛ", theme::CYAN)
            } else if battle && auto_count > 0 {
                ("ЧАСТ.", theme::ACCENT)
            } else {
                ("ВЫКЛ", theme::TEXT)
            };
            if t.as_str() != state { **t = state.to_owned(); }
            if let Some(mut color) = color { color.set_if_neq(TextColor(ink)); }
            continue;
        }
        if let Some(RosterGroupText(slot)) = group_badge {
            let value = if battle {
                match *slot {
                    RosterSlot::Unit(unit_id) => view
                        .units
                        .get(unit_id)
                        .filter(|u| u.allied && u.status.alive)
                        .and_then(|_| control_groups.as_ref().and_then(|cg| cg.group_of(unit_id)))
                        .map_or_else(String::new, |g| g.to_string()),
                    RosterSlot::Kind(idx) => kind_group[idx].map_or_else(String::new, |g| g.to_string()),
                }
            } else {
                String::new()
            };
            if **t != value {
                **t = value;
            }
            continue;
        }
        if auto_fire.is_some() {
            let caption = industrial.unwrap_or("Автоогонь");
            if t.as_str() != caption { **t = caption.to_owned(); }
            if let Some(mut c) = color {
                let want = if auto_fire_active || industrial.is_some() {
                    theme::TEXT
                } else {
                    theme::MUTED
                };
                if c.0 != want {
                    c.0 = want;
                }
            }
            continue;
        }
        let Some(id) = hud_id else { continue };
        if let Some(mut c) = color {
            let want_color = match id.0 {
                0 => {
                    if battle {
                        match view.phase {
                            sim_core::blast::battle::Phase::Victory => Some(theme::CYAN),
                            sim_core::blast::battle::Phase::Defeat => Some(theme::DANGER),
                            _ => Some(theme::LAVENDER),
                        }
                    } else {
                        Some(theme::LAVENDER)
                    }
                }
                11 => Some(if energy_deficit {
                    theme::DANGER
                } else if gen_e > dem_e {
                    theme::CYAN
                } else {
                    theme::MUTED
                }),
                13 => Some(match scene.matter_rate_hundredths {
                    Some(r) if r > 0 => theme::CYAN,
                    Some(r) if r < 0 => theme::DANGER,
                    _ => theme::MUTED,
                }),
                16 => Some(if !selected_ids.is_empty() {
                    theme::TEXT
                } else {
                    theme::MUTED
                }),
                n if (100..164).contains(&n) || (10_064..10_000 + modding::range::MAX_RANGE_UNITS as u16).contains(&n) => {
                    let unit_id = if n < 164 { (n - 100) as usize } else { (n - 10_000) as usize };
                    Some(if selected_ids.contains(&unit_id) {
                        Color::WHITE
                    } else {
                        theme::TEXT.with_alpha(0.74)
                    })
                }
                n if (2200..2200 + RangeUnitKind::COUNT as u16).contains(&n) => {
                    let idx = (n - 2200) as usize;
                    Some(if kind_selected.get(idx).copied().unwrap_or(false) {
                        Color::WHITE
                    } else {
                        theme::TEXT.with_alpha(0.74)
                    })
                }
                _ => None,
            };
            if let Some(want) = want_color {
                if c.0 != want {
                    c.0 = want;
                }
            }
        }
        let value = match id.0 {
            90 if energy_hovered => format!("Выработка {}/с · расход {}/с",
                economy_display::energy(gen_e), economy_display::energy(dem_e)),
            92 if mass_hovered => {
                if let Some((sh, sc, ch, cc, raw)) = scene.matter_breakdown {
                    let mut out = format!(
                        "Склад {} / {}",
                        economy_display::mass(sh),
                        economy_display::mass(sc)
                    );
                    if cc > 0 || ch > 0 {
                        out.push_str(&format!(
                            " · Командир {} / {}",
                            economy_display::mass(ch),
                            economy_display::mass(cc)
                        ));
                    }
                    if raw > 0 {
                        out.push_str(&format!(" · Сырьё {}", economy_display::mass(raw)));
                    }
                    out
                } else {
                    match scene.matter_total {
                        Some((held, cap)) => format!(
                            "Запас {} / {}",
                            economy_display::mass(held),
                            economy_display::mass(cap)
                        ),
                        None => String::new(),
                    }
                }
            }
            9 => {
                if !separate_energy {
                    let matter = scene
                        .matter_total
                        .map_or_else(|| "—".into(), |v| economy_display::mass(v.0));
                    let (generation, demand) = scene.energy_total;
                    format!(
                        "М {matter}  /  Э +{} · −{}",
                        economy_display::energy(generation),
                        economy_display::energy(demand)
                    )
                } else if battle {
                    match scene.matter_total {
                        Some((held, cap)) if cap > 0 => {
                            format!("{} / {}", economy_display::mass(held), economy_display::mass(cap))
                        }
                        Some((held, _)) => economy_display::mass(held),
                        None => String::new(),
                    }
                } else {
                    String::new()
                }
            }
            10 => {
                let secs = view.tick / (sim_core::TICKS_PER_SECOND as u32).max(1);
                format!("{:02}:{:02}", secs / 60, secs % 60)
            }
            11 => {
                if has_energy {
                    let (generation, demand) = scene.energy_total;
                    if generation > demand {
                        format!("+{}/с", economy_display::energy(generation - demand))
                    } else if demand > generation {
                        format!("−{}/с", economy_display::energy(demand - generation))
                    } else {
                        "0/с".into()
                    }
                } else {
                    String::new()
                }
            }
            12 => {
                if battle {
                    format!("Свои {}", view.counts[0])
                } else {
                    String::new()
                }
            }
            13 => {
                if has_mass {
                    matter_rate_label(scene.matter_rate_hundredths)
                } else {
                    String::new()
                }
            }
            15 => {
                if battle {
                    format!("Враг {}", view.counts[1])
                } else {
                    String::new()
                }
            }
            16 => {
                if battle {
                    selected_ids.len().to_string()
                } else {
                    String::new()
                }
            }
            5 => format!("{}/{}", display_page + 1, display_pages),
            7 => format!(
                "Метки снарядов: {}",
                if panel.projectile_markers {
                    "вкл"
                } else {
                    "выкл"
                }
            ),
            8 => selected
                .filter(|(_, u)| u.kind == RangeUnitKind::NuclearSilo)
                .and_then(|(_, u)| u.reload_until)
                .filter(|t| *t > view.tick)
                .map_or_else(
                    || "Запустить ядерную ракету".into(),
                    |t| {
                        format!(
                            "Перезарядка: {} с",
                            (t - view.tick).div_ceil(sim_core::TICKS_PER_SECOND as u32)
                        )
                    },
                ),
            n if (100..164).contains(&n) || (10_064..10_000 + modding::range::MAX_RANGE_UNITS as u16).contains(&n) => {
                let unit_id = if n < 164 { (n - 100) as usize } else { (n - 10_000) as usize };
                view.units.get(unit_id).map_or_else(String::new, |u| {
                    format!("{} {:02}", crate::unit_names::names(u.kind).short, unit_id + 1)
                })
            }
            n if (2000..2000 + RangeUnitKind::COUNT as u16).contains(&n) => {
                let idx = (n - 2000) as usize;
                let count = kind_counts.get(idx).copied().unwrap_or(0);
                if battle && count > 0 {
                    format!("×{count}")
                } else {
                    String::new()
                }
            }
            n if (2200..2200 + RangeUnitKind::COUNT as u16).contains(&n) => {
                let idx = (n - 2200) as usize;
                RangeUnitKind::ALL
                    .get(idx)
                    .map_or_else(String::new, |&k| crate::unit_names::names(k).short.into())
            }
            4 => {
                if scene.paused {
                    "Продолжить".into()
                } else {
                    "Пауза".into()
                }
            }
            6 => {
                if battle {
                    "Расстановка".into()
                } else {
                    "Сброс".into()
                }
            }
            0 => {
                if battle {
                    match view.phase {
                        sim_core::blast::battle::Phase::Setup if !edit.editing => "БЕЗ БОЯ".into(),
                        sim_core::blast::battle::Phase::Setup => "РАССТАНОВКА".into(),
                        sim_core::blast::battle::Phase::Fighting
                            if edit.layout.as_ref().is_some_and(|l| l.idle_enemies) =>
                        {
                            "МИШЕНИ".into()
                        }
                        // Colony growth continues under either commander. Show
                        // who owns the army after a manual order, even paused.
                        sim_core::blast::battle::Phase::Fighting
                            if edit.layout.as_ref().is_some_and(|l| l.frontier.is_some()) =>
                        {
                            if view.autonomous { "ИИ × ИИ" } else { "ВЫ × ИИ" }.into()
                        }
                        sim_core::blast::battle::Phase::Fighting if compact => "БОЙ".into(),
                        sim_core::blast::battle::Phase::Fighting => "ИИ АКТИВЕН".into(),
                        sim_core::blast::battle::Phase::Victory => "ПОБЕДА".into(),
                        sim_core::blast::battle::Phase::Defeat => "ПОРАЖЕНИЕ".into(),
                        sim_core::blast::battle::Phase::Draw => "НИЧЬЯ".into(),
                    }
                } else if scene.paused {
                    "ПАУЗА".into()
                } else {
                    "ИСПЫТАНИЯ".into()
                }
            }
            1 => selected.map_or_else(
                || "Выберите свой юнит".into(),
                |(id, u)| {
                    if u.kind == RangeUnitKind::PryahaT4 {
                        let (a,b,value) = scene.loom.get(id).copied().unwrap_or_default();
                        let power = economy_display::energy(value);
                        return format!("ПРЯХА Т4   {a} / {b}   +{power}   ·   союзники по бортам в 60 м");
                    }
                    if u.kind == RangeUnitKind::KupelT4 {
                        let (bells, targets, sources, feed) =
                            scene.crucible.get(id).copied().unwrap_or_default();
                        let state = if !u.status.alive {
                            "УНИЧТОЖЕНА"
                        } else if bells == 0 {
                            "РЕЗОНАТОРЫ ОТКЛЮЧЕНЫ"
                        } else if targets > 0 && !feed {
                            "НУЖНА МАССА"
                        } else {
                            "В СТРОЮ"
                        };
                        return format!(
                            "КУПЕЛЬ Т4 · {state}\nКолокола {bells}/4 · целей ремонта {targets} · источников сырья {sources}"
                        );
                    }
                    if matches!(
                        u.kind,
                        RangeUnitKind::PowerPlantT1
                            | RangeUnitKind::PowerPlantT2
                            | RangeUnitKind::PowerPlantT3
                    ) {
                        let tier = match u.kind {
                            RangeUnitKind::PowerPlantT1 => 1,
                            RangeUnitKind::PowerPlantT2 => 2,
                            _ => 3,
                        };
                        let state = if !u.status.alive {
                            "УНИЧТОЖЕНА"
                        } else if scene.unfinished.get(id).copied().unwrap_or(false) {
                            "СТРОИТСЯ"
                        } else if !u.status.engine {
                            "РЕАКТОР ПОВРЕЖДЁН"
                        } else {
                            "В СТРОЮ"
                        };
                        let generation =
                            sim_core::blast::economy::construction::energy_generation(u.kind);
                        let number = if id == usize::MAX {
                            String::new()
                        } else {
                            format!(" {:02}", id + 1)
                        };
                        return format!(
                            "ЭЛЕКТРОСТАНЦИЯ T{tier}{number} · {state}\nНоминальная выработка: +{} мощн.",
                            economy_display::energy(generation)
                        );
                    }
                    if u.kind == RangeUnitKind::NuclearSilo {
                        let state = if !u.status.alive {
                            "УНИЧТОЖЕНА".into()
                        } else if !u.status.weapon {
                            "ПУСКОВАЯ ПОВРЕЖДЕНА".into()
                        } else if let Some(t) = u.charge_until {
                            if t > view.tick {
                                format!(
                                    "ПОДГОТОВКА: {} с",
                                    (t - view.tick).div_ceil(sim_core::TICKS_PER_SECOND as u32)
                                )
                            } else {
                                "ПУСК ПОДГОТОВЛЕН".into()
                            }
                        } else if u.reload_until.is_some_and(|t| t > view.tick) {
                            format!(
                                "ПЕРЕЗАРЯДКА: {} с",
                                u.reload_until
                                    .unwrap()
                                    .saturating_sub(view.tick)
                                    .div_ceil(sim_core::TICKS_PER_SECOND as u32)
                            )
                        } else {
                            "ГОТОВА К РУЧНОМУ ЗАПУСКУ".into()
                        };
                        return format!(
                            "ЯДЕРНАЯ ШАХТА {:02}\n{} · Ядро {}%",
                            id + 1,
                            state,
                            u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc()
                        );
                    }
                    if matches!(
                        u.kind,
                        RangeUnitKind::Base
                            | RangeUnitKind::GrebenStorage
                            | RangeUnitKind::KilFactoryT1
                            | RangeUnitKind::KilFactoryT2
                            | RangeUnitKind::KilFactoryT3
                            | RangeUnitKind::KilFactoryT4
                    ) {
                        if let Some((stored, capacity)) = scene.base_cargo.get(id).copied().flatten()
                        {
                            return format!(
                                "БАЗА {:02} · {}\nЗапас стороны {} / {}",
                                id + 1,
                                if u.status.alive { "В СТРОЮ" } else { "УНИЧТОЖЕНА" },
                                economy_display::mass(stored),
                                economy_display::mass(capacity)
                            );
                        }
                        return format!(
                            "БАЗА {:02}  ·  {}\nЯдро {}%   ·   ЦЕЛЬ БОЯ",
                            id + 1,
                            if u.status.alive {
                                "В СТРОЮ"
                            } else {
                                "УНИЧТОЖЕНА"
                            },
                            u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc()
                        );
                    }
                    if u.kind == RangeUnitKind::Commander {
                        let cargo = scene.crawler_cargo.get(id).copied().flatten();
                        let detail = cargo.map_or_else(
                            || "Бак недоступен".to_string(),
                            |(held, cap, _, _, _, _, mode)| {
                                format!(
                                    "Масса {} / {} · {mode}\nПостройка: выберите здание · ПКМ по союзнику: ремонт / помощь стройке\nДобыча: Ctrl+ПКМ · Сбор: Ctrl+Shift+ПКМ",
                                    economy_display::mass(held),
                                    economy_display::mass(cap)
                                )
                            },
                        );
                        return format!("КОМАНДИР · ПРОТОТИП {:02}\n{}", id + 1, detail);
                    }
                    if matches!(u.kind, RangeUnitKind::Crawler) {
                        let cargo = scene.crawler_cargo.get(id).copied().flatten();
                        let detail = cargo.map_or_else(
                            || "Бак недоступен: экономика сцены выключена".to_string(),
                            |(held, cap, hauling, drill, stored, capacity, mode)| {
                                format!(
                                    "Груз {} / {} · база {} / {}\n{} · бур: {}",
                                    economy_display::mass(held),
                                    economy_display::mass(cap),
                                    economy_display::mass(stored),
                                    economy_display::mass(capacity),
                                    if hauling { "ДОСТАВКА" } else { mode },
                                    if drill { "ГОТОВ" } else { "ПОВРЕЖДЁН" }
                                )
                            },
                        );
                        let number = if id == usize::MAX {
                            String::new()
                        } else {
                            format!(" {:02}", id + 1)
                        };
                        return format!(
                            "КРАУЛЕР{number} · {}\n{}",
                            if u.status.alive { "В СТРОЮ" } else { "УНИЧТОЖЕН" },
                            detail
                        );
                    }
                    if u.kind == RangeUnitKind::LightningTank {
                        let detail = match u.order {
                            Some(sim_core::blast::battle::Order::Support(target)) => {
                                format!("ПОДДЕРЖИВАЕТ ЭЛЕКТРОТАНК {:02}", target + 1)
                            }
                            _ => format!(
                                "АКТИВНЫХ ПОМОЩНИКОВ: {}",
                                scene.electric_support.get(id).copied().unwrap_or(0)
                            ),
                        };
                        let number = if id == usize::MAX {
                            String::new()
                        } else {
                            format!(" {:02}", id + 1)
                        };
                        return format!(
                            "ЭЛЕКТРОТАНК T2{number} · {}\n{}",
                            if u.status.alive { "В СТРОЮ" } else { "УНИЧТОЖЕН" },
                            detail
                        );
                    }
                    if matches!(
                        u.kind,
                        RangeUnitKind::ArtilleryTurretT2 | RangeUnitKind::ArtilleryTurretT3
                    ) {
                        return format!(
                            "{} {:02}  ·  {}\nЯдро {}%",
                            if u.kind == RangeUnitKind::ArtilleryTurretT3 {
                                "ОСАДНАЯ ТУРЕЛЬ T3"
                            } else {
                                "АРТ. ТУРЕЛЬ T2"
                            },
                            id + 1,
                            if u.status.alive {
                                "В СТРОЮ"
                            } else {
                                "УНИЧТОЖЕНА"
                            },
                            u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc()
                        );
                    }
                    format!(
                        "{} {}  ·  {}\nЯдро {}%   Ходовая {}%",
                        crate::unit_names::names(u.kind).full.to_uppercase(),
                        if id == usize::MAX {
                            String::new()
                        } else {
                            format!("{:02}", id + 1)
                        },
                        if u.status.alive {
                            "В СТРОЮ"
                        } else {
                            "УНИЧТОЖЕН"
                        },
                        u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc(),
                        u.integrity.drive.mul(fx::Fx::from_int(100)).to_int_trunc()
                    )
                },
            ),
            2 => {
                if battle {
                    if selected_ids.len() > 1 {
                        format!(
                            "В отряде {} танков/артиллерий\nСмена заряда — для всей группы",
                            loadout_count
                        )
                    } else {
                        selected.map_or_else(
                            || "Выберите танк или артиллерию для смены боеприпаса".into(),
                            |(_, u)| {
                                if u.kind == RangeUnitKind::KupelT4 {
                                    return "Без вооружения · рабочая зона 52 м / 36 м\nПлавка лома и груза краулера 0% потерь · 4 колокола спекания".into();
                                }
                                format!(
                                    "{} · дальность {} м\n{}",
                                    if u.kind == RangeUnitKind::RazlomT3 {
                                        "Разрушительная волна"
                                    } else {
                                        weapon_name(u.weapon.unwrap_or(BattleWeapon::Blast))
                                    },
                                    u.attack_range.unwrap_or(0) / 10,
                                    if matches!(
                                        u.kind,
                                        RangeUnitKind::Tank | RangeUnitKind::Artillery
                                    ) {
                                        "Смена заряда сохраняет перезарядку"
                                    } else if u.kind.emplacement() {
                                        "Стационарное орудие"
                                    } else {
                                        "Ведёт огонь во время движения"
                                    }
                                )
                            },
                        )
                    }
                } else {
                    format!(
                        "Мощность {:.1}×  ·  {}",
                        scene.power as f32 / 1000.0,
                        if view.ready {
                            "Готов к выстрелу"
                        } else {
                            "Заряд / выстрел"
                        }
                    )
                }
            }
            250 => if panel.briefing_expanded { "Свернуть задание" } else { "Подробнее о задании" }.into(),
            3 => {
                let phase = if battle {
                    match view.phase {
                        sim_core::blast::battle::Phase::Setup if !edit.editing => {
                            "СВОБОДНОЕ УПРАВЛЕНИЕ · стрельба и ИИ выключены"
                        }
                        sim_core::blast::battle::Phase::Setup => {
                            "РАССТАНОВКА · выберите бой или управление без боя"
                        }
                        sim_core::blast::battle::Phase::Fighting if view.autonomous => {
                            "ИИ × ИИ · ваш приказ передаёт вам управление"
                        }
                        sim_core::blast::battle::Phase::Fighting => {
                            "БОЙ · ЛКМ/рамка — выбор, ПКМ — приказ"
                        }
                        sim_core::blast::battle::Phase::Victory => "ПОБЕДА",
                        sim_core::blast::battle::Phase::Defeat => "ПОРАЖЕНИЕ",
                        sim_core::blast::battle::Phase::Draw => "НИЧЬЯ",
                    }
                } else {
                    ""
                };
                let briefing = if let Some(mission) = &panel.mission {
                    if !panel.briefing_expanded {
                        mission.summary()
                    } else {
                        format!("{}\n{}", mission.readout(), panel.briefing)
                    }
                } else if compact && battle {
                    let mut chars = panel.briefing.chars();
                    let short: String = chars.by_ref().take(64).collect();
                    if chars.next().is_some() {
                        format!("{short}…")
                    } else {
                        short
                    }
                } else {
                    panel.briefing.clone()
                };
                let heading = if phase.is_empty()
                    || (panel.mission.is_some()
                        && view.phase == sim_core::blast::battle::Phase::Fighting)
                {
                    String::new()
                } else {
                    format!("{phase}\n")
                };
                format!(
                    "{heading}{}{}",
                    briefing,
                    if scene.notice.is_empty() {
                        String::new()
                    } else {
                        format!("\n{}", scene.notice)
                    }
                )
            }
            _ => String::new(),
        };
        let value = if id.0 == 1 && battle {
            if let Some((unit_id, _)) = selected
                .filter(|(_, u)| u.allied && (u.kind.emplacement() || u.kind == RangeUnitKind::Commander))
            {
                let power = scene.energy_local.get(unit_id).copied().flatten();
                match power {
                    Some((generation, demand)) => format!(
                        "{value}\nСеть рядом: +{} / −{} · свободно {}",
                        super::super::economy_display::energy(generation),
                        super::super::economy_display::energy(demand),
                        super::super::economy_display::energy(generation.saturating_sub(demand))
                    ),
                    None => format!("{value}\nЭнергосеть: нет подключения"),
                }
            } else {
                value
            }
        } else {
            value
        };
        let value = if id.0 == 1 {
            let count = selected_ids.len();
            if count > 1 {
                format!("ОТРЯД: {count}\n{value}")
            } else {
                value
            }
        } else {
            value
        };
        if **t != value {
            **t = value;
        }
    }
}

pub fn refresh_selection_box(
    edit: Res<Workshop>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    mut boxes: Query<&mut Node, With<SelectionBox>>,
) {
    let pointer_inside = windows
        .single()
        .is_ok_and(|w| w.focused && w.cursor_position().is_some());
    for mut node in &mut boxes {
        let drag = match (edit.drag_start, edit.drag_current) {
            (Some(start), Some(end))
                if mouse.pressed(MouseButton::Left)
                    && pointer_inside
                    && !edit.editing
                    && start.is_finite()
                    && end.is_finite()
                    && start.distance_squared(end) >= 64.0 =>
            {
                Some((start, end))
            }
            _ => None,
        };
        if let Some((start, end)) = drag {
            let (start, end) = if let Ok(window) = windows.single() {
                let size = Vec2::new(window.width(), window.height());
                (start.clamp(Vec2::ZERO, size), end.clamp(Vec2::ZERO, size))
            } else {
                (start, end)
            };
            let lo = start.min(end);
            let hi = start.max(end);
            let (l, t, w, h) = (px(lo.x), px(lo.y), px(hi.x - lo.x), px(hi.y - lo.y));
            if node.left != l {
                node.left = l;
            }
            if node.top != t {
                node.top = t;
            }
            if node.width != w {
                node.width = w;
            }
            if node.height != h {
                node.height = h;
            }
            if node.display != Display::Flex {
                node.display = Display::Flex;
            }
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
}

#[cfg(test)]
#[path = "hud/selection_render_tests.rs"]
mod selection_render_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn optical_app() -> App {
        // UI readout checks need a publication, not the full battle preset.
        let mut layout = RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [128, 128, 128];
        layout.gun = [32, 16, 32];
        layout.gun_point = true;
        layout.target = [84, 16, 84];
        layout.clear_min = [1, 1];
        layout.clear_max = [127, 127];
        layout.units.clear();
        let mut economy = modding::range_economy::RangeEconomy::stock();
        economy.production = None;
        layout.economy = Some(economy);
        let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        app_with_scene(sim, Workshop::new(Some(layout), false))
    }
    #[test]
    fn frontier_alien_commander_ctrl_rmb_credits_only_the_actual_ore_cut() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use bevy::input::mouse::MouseWheel;
        use modding::range::{RangeBlock, RangeUnitDef};
        use modding::range_frontier::{Contest, Faction};
        use modding::range::strata::MAT_ORE_FERRITE;
        use sim_core::blast::battle::Order;

        // The menu's two-Commander opening on a small flat field. Each cut
        // fits wholly inside one material. No hubs, factories or second miner.
        let mut field = RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        field.size = [1024, 256, 1024];
        field.clear_min = [1, 1];
        field.clear_max = [1023, 1023];
        field.ground_level = 16;
        field.idle_enemies = true;
        field.units = [([280, 16, 384], true), ([850, 16, 840], false)]
            .into_iter().map(|(at, allied)| RangeUnitDef {
                kind: RangeUnitKind::Commander, allied, at, weapon: None,
            }).collect();
        field.blocks = vec![
            RangeBlock { min: [0; 3], max: [1024, 256, 1024], material: 0 },
            RangeBlock { min: [0; 3], max: [1024, 16, 1024], material: 1 },
            RangeBlock { min: [512, 0, 320], max: [640, 16, 448], material: MAT_ORE_FERRITE },
        ];
        let rules = Contest { player: Faction::Aliens, rival: Faction::Terrans, ..Contest::stock() };
        let field = rules.deploy(field).unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), field.clone()).unwrap();
        sim.set_navigation_workers(1);
        sim.set_physics_workers(1);
        sim.start_battle().unwrap();
        let mut workshop = Workshop::new(Some(field), false);
        workshop.editing = false;
        workshop.frontier_focus();
        assert_eq!(workshop.selected_units, [0]);
        let mut app = app_with_scene(sim, workshop);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, workbench::input);
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320., -240.), Vec2::new(320., 240.)),
            near: 1., far: 1200., ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900), scale_factor: 1.,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(500., 340., 384.).looking_at(Vec3::new(500., 0., 384.), Vec3::NEG_Z),
        );
        let screens = [420.5, 570.5].map(|x| {
            camera.world_to_viewport(&gt, Vec3::new(x, 15.5, 384.5)).unwrap()
        });
        app.world_mut().spawn((camera, gt, GasCamera));
        let window = app.world_mut().spawn(Window {
            resolution: bevy::window::WindowResolution::new(1600, 900).with_scale_factor_override(1.),
            focused: true, ..default()
        }).id();
        for (cursor, material) in screens.into_iter().zip([1, MAT_ORE_FERRITE]) {
            app.world_mut().get_mut::<Window>(window).unwrap().set_cursor_position(Some(cursor));
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.reset_all();
            mouse.press(MouseButton::Right);
            app.update();
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let sim = &mut scene.sim;
            let Order::Dig(hit) = sim.battle.actors[0].order else { panic!("expected Dig"); };
            assert_eq!(sim_core::blast::material(&sim.world, hit), material);
            let before = sim.tank_held(0).unwrap();
            assert_eq!(sim.frontier().unwrap().1.player.ore, 0);
            sim.step();
            let rate = u128::from(sim.economic_rules().commander_matter_per_second);
            let hz = u128::from(modding::clock::HZ);
            let t = u128::from(sim.tick);
            let passive = (((t + 1) * rate / hz) - (t * rate / hz)) as u64;
            let moved = sim.tank_held(0).unwrap().checked_sub(before).unwrap();
            let cut = moved.checked_sub(passive).unwrap();
            assert!(cut > 0);
            assert!(sim.matter.economy.ledger.balanced());
            let score = sim.frontier().unwrap().1;
            assert_eq!(score.player.fabricated, 0);
            assert_eq!(score.player.ore, if material == MAT_ORE_FERRITE { cut } else { 0 });
        }
    }

    #[test]
    fn frontier_auto_button_names_the_next_order_only_for_single_industrial_selections() {
        use modding::range::RangeUnitKind::{Commander, Crawler, GrebenStorage, Tank};
        use modding::range_frontier::Faction::*;
        for side in [Terrans, Cybers] {
            for unit in [Commander, Crawler, GrebenStorage] {
                assert_eq!(industrial_shortcut(Some(side), Some(unit), true), Some("Стоп"));
                assert_eq!(industrial_shortcut(Some(side), Some(unit), false), Some("Авто"));
            }
            for selection in [None, Some(Tank)] {
                assert_eq!(industrial_shortcut(Some(side), selection, false), None);
            }
        }
        for side in [None, Some(Aliens), Some(Mycelium)] {
            assert_eq!(industrial_shortcut(side, Some(Commander), true), None);
        }
    }

    #[test]
    fn matter_rate_labels_keep_the_header_compact_and_have_a_neutral_fallback() {
        assert_eq!(matter_rate_label(None), "0/с");
        assert_eq!(matter_rate_label(Some(0)), "0/с");
        assert_eq!(matter_rate_label(Some(8)), "+0,08/с");
        assert_eq!(matter_rate_label(Some(-13)), "−0,13/с");
        assert_eq!(matter_rate_label(Some(100)), "+1/с");
        assert_eq!(matter_rate_label(Some(-1_200)), "−12/с");
        for rate in -99..=99 {
            let label = matter_rate_label(Some(rate));
            assert!(label.chars().count() <= "+9999/с".chars().count());
            assert!(!label.contains(char::is_whitespace));
        }
    }

    #[test]
    fn optical_resource_rail_reads_allied_store_and_keeps_network_totals_separate() {
        let mut app = optical_app();
        app.add_systems(Startup, |mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            build(&mut commands, camera, &TextFont::default());
        });
        app.add_systems(PostUpdate, refresh.after(super::super::super::ui_snapshot::publish));
        app.update();
        let scene = app.world().resource::<Scene>();
        let (held, cap) = scene.sim.side_store(true).unwrap();
        let (generation, demand) = scene.sim.construction_energy(true);
        let expected_mass = format!("{} / {}", economy_display::mass(held), economy_display::mass(cap));
        let expected_energy_net = if generation > demand {
            format!("+{}/с", economy_display::energy(generation - demand))
        } else if demand > generation {
            format!("−{}/с", economy_display::energy(demand - generation))
        } else {
            "0/с".into()
        };
        let mut texts = app.world_mut().query::<(&HudText, &Text)>();
        let mut find_text = |world: &World, code: u16| -> String {
            texts
                .iter(world)
                .find(|(id, _)| id.0 == code)
                .unwrap()
                .1
                .0
                .clone()
        };
        assert_eq!(find_text(app.world(), 9), expected_mass);
        assert_eq!(find_text(app.world(), 13), "0/с");
        assert_eq!(find_text(app.world(), 11), expected_energy_net);
        assert_eq!(find_text(app.world(), 90), "");
        app.world_mut().query::<(&HudPart, &mut bevy::ui::RelativeCursorPosition)>()
            .iter_mut(app.world_mut()).find(|(part, _)| **part == HudPart::EnergyCell)
            .unwrap().1.cursor_over = true;
        app.update();
        assert_eq!(find_text(app.world(), 90), format!("Выработка {}/с · расход {}/с",
            economy_display::energy(generation), economy_display::energy(demand)));
        let meters = app
            .world_mut()
            .query::<&HeaderMeter>()
            .iter(app.world())
            .count();
        assert_eq!(meters, 40, "20 segments per resource bar (mass + energy)");
    }
    #[test]
    fn compact_battle_header_keeps_long_scenario_titles_out_of_navigation() {
        let mut app = optical_app();
        app.world_mut().resource_mut::<Panel>().battle_name =
            "Гребень: хранилище и снабжение · очень длинное название сценария".into();
        app.world_mut().spawn(Window {
            resolution: (960, 540).into(),
            ..default()
        });
        app.add_systems(
            PostUpdate,
            refresh.after(super::super::super::ui_snapshot::publish),
        );
        let status = app.world_mut().spawn((HudText(0), Text::new(""))).id();
        app.update();
        let text = &app.world().get::<Text>(status).unwrap().0;
        assert!(
            !text.contains("Гребень:") && text.chars().count() <= 14,
            "{text}"
        );
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .resolution
            .set(3840.0, 2160.0);
        app.update();
        let desktop_text = &app.world().get::<Text>(status).unwrap().0;
        assert!(
            !desktop_text.contains("Гребень:") && desktop_text.chars().count() <= 14,
            "desktop combat header keeps a concise phase chip without overflowing resources: {desktop_text}"
        );
    }
    #[test]fn compact_notice_stays_between_header_and_queue_above_the_projection(){
        for width in [960.,1280.] {
            let viewport = Vec2::new(width, 540.);
            let queue = construction::production_hud::panel_width(viewport);
            let (at, w, h) = notice_layout(viewport, 358., queue);
            assert!(at.x >= 16. + 358. + 16.);
            assert!(w >= 260.);
            assert!(at.x + w <= width - queue - 16. - 12.);
            assert!(at.y+h<=104.,"the projection's first safe row stays free");
        }
    }
    #[test]
    fn inspection_is_published_only_for_an_open_populated_drawer() {
        use super::super::{super::ui_snapshot, Readout};
        let mut app = app();
        app.add_systems(
            PostUpdate,
            super::super::refresh.after(ui_snapshot::publish),
        );
        let readout = app
            .world_mut()
            .spawn((Readout, Text::new("hidden sentinel")))
            .id();
        app.update();
        assert!(app
            .world()
            .resource::<ui_snapshot::UiSnapshot>()
            .inspection
            .is_none());
        assert_eq!(
            app.world().get::<Text>(readout).unwrap().0,
            "hidden sentinel"
        );
        app.world_mut().resource_mut::<Panel>().drawer = 5;
        app.update();
        assert!(app
            .world()
            .resource::<ui_snapshot::UiSnapshot>()
            .inspection
            .is_some());
        assert!(app
            .world()
            .get::<Text>(readout)
            .unwrap()
            .0
            .contains("Свои:"));
        app.world_mut().resource_mut::<Panel>().drawer = 0;
        app.update();
        assert!(app
            .world()
            .resource::<ui_snapshot::UiSnapshot>()
            .inspection
            .is_none());
        app.world_mut().resource_mut::<Panel>().drawer = 5;
        app.world_mut().despawn(readout);
        app.update();
        assert!(app
            .world()
            .resource::<ui_snapshot::UiSnapshot>()
            .inspection
            .is_none());
    }

    #[test]
    fn detached_panel_preserves_auto_loadout_and_rejects_stale_details() {
        use super::super::{super::ui_snapshot::UiSnapshot, Readout};
        use sim_core::blast::read_model::{Inspection, View};
        let source = app();
        let sim = &source.world().resource::<Scene>().sim;
        let mut view = View::new(sim, 9);
        let mut inspection = Inspection::new(sim, 9);
        drop(source);
        // Effective blast and automatic loadout are different UI states.
        view.units[0].kind = RangeUnitKind::Tank;
        view.units[0].allied = true;
        view.units[0].status.alive = true;
        view.units[0].loadout = Some(None);
        view.units[0].weapon = Some(BattleWeapon::Blast);
        inspection.fragments = 7;
        inspection.resting_fragments = 5;
        let mut ui = App::new();
        let mut edit = Workshop::new(None, false);
        edit.controlled = Some(0);
        let mut panel = Panel::new(true, false);
        panel.drawer = 5;
        ui.insert_resource(edit)
            .insert_resource(panel)
            .insert_resource(UiSnapshot {
                view: Some(view),
                inspection: Some(inspection),
                ..default()
            })
            .add_systems(Update, super::super::refresh);
        let readout = ui.world_mut().spawn((Readout, Text::new(""))).id();
        let auto = ui
            .world_mut()
            .spawn((
                Action::BattleWeapon(None),
                Interaction::None,
                BackgroundColor::default(),
            ))
            .id();
        let blast = ui
            .world_mut()
            .spawn((
                Action::BattleWeapon(Some(BattleWeapon::Blast)),
                Interaction::None,
                BackgroundColor::default(),
            ))
            .id();
        ui.update();
        assert_eq!(
            ui.world().get::<BackgroundColor>(auto).unwrap().0,
            theme::ACTIVE
        );
        assert_eq!(
            ui.world().get::<BackgroundColor>(blast).unwrap().0,
            theme::BUTTON
        );
        assert!(ui
            .world()
            .get::<Text>(readout)
            .unwrap()
            .0
            .contains("Обломки: 2 летят / 5 на земле"));
        {
            let mut snapshot = ui.world_mut().resource_mut::<UiSnapshot>();
            let view = snapshot.view.as_mut().unwrap();
            view.units[0].loadout = Some(Some(BattleWeapon::Blast));
            view.generation += 1;
        }
        ui.update();
        assert_eq!(
            ui.world().get::<BackgroundColor>(auto).unwrap().0,
            theme::BUTTON
        );
        assert_eq!(
            ui.world().get::<BackgroundColor>(blast).unwrap().0,
            theme::ACTIVE
        );
        assert!(ui.world().get::<Text>(readout).unwrap().0.is_empty());
    }

    #[test]
    fn detached_solo_inspection_keeps_shields_and_stream_weapon_readout() {
        use super::super::{super::ui_snapshot::UiSnapshot, Readout};
        use sim_core::blast::read_model::{Inspection, View};
        let mut sim = BlastRange::new(
            ExplosionConfig::from_ron(include_str!("../../../../../../data/machine-gun.ron"))
                .unwrap(),
        );
        sim.shields.push(sim_core::blast::RangeShield {
            at: [160, 32, 320],
            radius: 40,
            charge: 0,
            down: sim_core::TICKS_PER_SECOND as u32,
            hits: 0,
            allied: None,
            owner_unit: None,
        });
        let snapshot = UiSnapshot {
            view: Some(View::new(&sim, 4)),
            inspection: Some(Inspection::new(&sim, 4)),
            ..default()
        };
        let range = sim.gun_attack_range() / 10;
        let barrels = sim.stream_muzzles().len();
        drop(sim);
        let mut panel = Panel::new(true, false);
        panel.drawer = 5;
        let mut edit = Workshop::new(None, false);
        edit.selected = Some(Selection::Shield(0));
        let mut ui = App::new();
        ui.insert_resource(snapshot)
            .insert_resource(panel)
            .insert_resource(edit)
            .add_systems(Update, super::super::refresh);
        let readout = ui.world_mut().spawn((Readout, Text::new(""))).id();
        ui.update();
        let text = &ui.world().get::<Text>(readout).unwrap().0;
        assert!(text.contains(&format!("Пулемёт · {barrels} ствола · дальность {range} м")));
        assert!(text.contains("Щит 1 · радиус 40 · заряд 0% · перегружен"));
        assert!(text.contains("перегружен 1.0 с"));
    }

    #[test]
    fn detached_hud_publication_needs_no_scene_and_replaces_old_roster() {
        use super::super::super::ui_snapshot::UiSnapshot;
        let source = app();
        let view =
            sim_core::blast::read_model::View::new(&source.world().resource::<Scene>().sim, 8);
        drop(source);
        let mut ui = App::new();
        let mut edit = Workshop::new(None, false);
        edit.controlled = Some(0);
        ui.insert_resource(UiSnapshot {
            view: Some(view),
            ..default()
        })
        .insert_resource(edit)
        .insert_resource(Panel::new(true, false))
        .add_systems(Update, refresh);
        let status = ui.world_mut().spawn((HudText(0), Text::new(""))).id();
        let actor = ui.world_mut().spawn((HudText(100), Text::new(""))).id();
        let selected = ui.world_mut().spawn((HudText(1), Text::new(""))).id();
        let row = ui.world_mut().spawn((Roster(0), Node::default())).id();
        ui.update();
        assert!(
            ui.world()
                .resource::<UiSnapshot>()
                .view
                .as_ref()
                .unwrap()
                .battle
        );
        assert!(!ui.world().get::<Text>(status).unwrap().0.is_empty());
        assert!(!ui.world().get::<Text>(actor).unwrap().0.is_empty());
        assert_eq!(ui.world().get::<Node>(row).unwrap().display, Display::Flex);
        {
            let mut publication = ui.world_mut().resource_mut::<UiSnapshot>();
            let view = publication.view.as_mut().unwrap();
            view.generation += 1;
            view.units.clear();
            view.counts = [0, 0];
            view.base_integrity = None;
        }
        ui.update();
        assert!(ui.world().get::<Text>(actor).unwrap().0.is_empty());
        assert_eq!(
            ui.world().get::<Text>(selected).unwrap().0,
            "Выберите свой юнит"
        );
        assert_eq!(ui.world().get::<Node>(row).unwrap().display, Display::None);
    }

    #[test]
    fn selection_outline_only_appears_during_a_real_drag() {
        let mut app = App::new();
        app.insert_resource(Workshop::new(None, false))
            .init_resource::<ButtonInput<MouseButton>>()
            .add_systems(Update, refresh_selection_box);
        let box_id = app.world_mut().spawn((SelectionBox, Node::default())).id();
        let mut window = Window::default();
        window.set_cursor_position(Some(Vec2::new(800.0, 600.0)));
        let window_id = app.world_mut().spawn(window).id();
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.drag_start = Some(Vec2::new(20.0, 30.0));
            edit.drag_current = Some(Vec2::new(800.0, 600.0));
        }
        app.update();
        assert_eq!(
            app.world().entity(box_id).get::<Node>().unwrap().display,
            Display::None
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut().resource_mut::<Workshop>().drag_current = Some(Vec2::new(24.0, 34.0));
        app.update();
        assert_eq!(
            app.world().entity(box_id).get::<Node>().unwrap().display,
            Display::None
        );
        app.world_mut().resource_mut::<Workshop>().drag_current = Some(Vec2::new(800.0, 600.0));
        app.update();
        assert_eq!(
            app.world().entity(box_id).get::<Node>().unwrap().display,
            Display::Flex
        );
        app.world_mut()
            .entity_mut(window_id)
            .get_mut::<Window>()
            .unwrap()
            .focused = false;
        app.update();
        assert_eq!(
            app.world().get::<Node>(box_id).unwrap().display,
            Display::None
        );
        app.world_mut()
            .entity_mut(window_id)
            .get_mut::<Window>()
            .unwrap()
            .focused = true;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert_eq!(
            app.world().entity(box_id).get::<Node>().unwrap().display,
            Display::None
        );
    }
    pub(crate) fn app() -> App {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.battle_preset(config(false, false)).unwrap();
        let (c, layout) = workshop.pending.take().unwrap();
        let sim = BlastRange::with_layout(c, layout).unwrap();
        app_with_scene(sim, workshop)
    }
    #[test]
    fn actual_lower_builder_separates_command_islands_and_discloses_debug_tools() {
        let mut app=App::new();let camera=app.world_mut().spawn_empty().id();
        build(&mut app.world_mut().commands(),camera,&TextFont::default());app.world_mut().flush();
        let islands:Vec<_>=app.world_mut().query::<(&LowerIsland,&Node,Has<LayoutOnly>)>().iter(app.world())
            .map(|(kind,node,layout)|(*kind,node.left,node.right,node.bottom,layout)).collect();
        assert_eq!(islands.len(),2);
        assert!(islands.contains(&(LowerIsland::Navigation,px(186),Val::Auto,px(16),true)));
        assert!(islands.contains(&(LowerIsland::Commands,Val::Auto,px(16),px(16),false)));
        let actions:Vec<_>=app.world_mut().query::<&Action>().iter(app.world()).copied().collect();
        assert_eq!(actions.iter().filter(|a|**a==Action::Drawer(6)).count(),1);
        assert!(!actions.iter().any(|a|matches!(a,Action::Laboratory|Action::Drawer(1|2|3|4))));
        assert!(actions.contains(&Action::Stop) && actions.contains(&Action::Fire));
    }
    pub(crate) fn app_with_scene(sim: BlastRange, workshop: Workshop) -> App {
        let scene = Scene {
            generation: 0,
            sim,
            energy: true,
            anni: false,
            paused: true,
            frame: 0,
            finish: 420,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: Some("data/range-cover.ron".into()),
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        };

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(workshop)
            .insert_resource(Panel::new(true, false))
            .insert_resource(GasInput::default())
            .init_resource::<super::super::super::ui_snapshot::UiSnapshot>()
            .add_systems(
                PostUpdate,
                super::super::super::ui_snapshot::publish.before(refresh),
            )
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(
                Update,
                (super::super::actions, super::super::scenario_progress).chain(),
            );
        app
    }
    fn click(app: &mut App, action: Action) {
        let e = app.world_mut().spawn((action, Interaction::Pressed)).id();
        app.update();
        app.world_mut().despawn(e);
    }
    #[test]
    fn crawler_field_hud_shows_the_tank_and_the_base_store() {
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-crawler-field.ron"
        ))
        .unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.controlled = Some(0);
        let mut app = app_with_scene(sim, workshop);
        app.add_systems(
            PostUpdate,
            refresh.after(super::super::super::ui_snapshot::publish),
        );
        let text = app.world_mut().spawn((HudText(1), Text::new(""))).id();
        app.update();
        let label = &app.world().get::<Text>(text).unwrap().0;
        assert!(
            label.contains("Груз 0 / 1 600") && label.contains("база 0 / 1 501"),
            "{label}"
        );
        app.world_mut().resource_mut::<Workshop>().controlled = Some(1);
        app.update();
        let label = &app.world().get::<Text>(text).unwrap().0;
        assert!(
            label.contains("БАЗА") && label.contains("Запас стороны 0 / 1 501"),
            "{label}"
        );
    }
    #[test]
    fn staratel_hud_shows_cargo_and_the_current_reclaim_order() {
        let preset = modding::range_skirmish::stock(23).unwrap();
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
        let layout = preset.apply_to(layout).unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.controlled = Some(0);
        let mut app = app_with_scene(sim, workshop);
        app.world_mut().resource_mut::<Panel>().script = preset.script;
        app.add_systems(
            PostUpdate,
            refresh.after(super::super::super::ui_snapshot::publish),
        );
        let text = app.world_mut().spawn((HudText(1), Text::new(""))).id();
        app.update();
        let label = &app.world().get::<Text>(text).unwrap().0;
        assert!(label.contains("КРАУЛЕР"), "{label}");
        assert!(label.contains("Груз 0 / 1 600"), "{label}");
        assert!(label.contains("СБОР ОБЛОМКОВ"), "{label}");
    }
    #[test]
    fn new_scenarios_launch_from_the_menu_on_the_real_editor_ground() {
        for id in 21..=26 {
            let layout = RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron"))
                .unwrap()
                .with_ground_level(80)
                .unwrap();
            let sim = BlastRange::new(config(false, false));
            let mut app = app_with_scene(sim, Workshop::new(Some(layout), false));
            // A previous placement operation must not leak into a scenario.
            app.world_mut().resource_mut::<Panel>().construction_kind =
                Some(RangeUnitKind::GrebenStorage);
            click(&mut app, Action::Skirmish(id));
            let preset = modding::range_skirmish::stock(id as usize).unwrap();
            for (actual, authored) in app
                .world()
                .resource::<Panel>()
                .script
                .iter()
                .zip(&preset.script)
            {
                use modding::range_skirmish::ScriptedOrder;
                if let (
                    ScriptedOrder::Dig(a) | ScriptedOrder::Reclaim(a),
                    ScriptedOrder::Dig(b) | ScriptedOrder::Reclaim(b),
                ) = (&actual.order, &authored.order)
                {
                    assert_eq!(
                        a[1],
                        b[1] + 64,
                        "script stayed below the raised ground: {id}"
                    );
                }
            }
            let pending = app.world_mut().resource_mut::<Workshop>().pending.take();
            assert!(
                pending.is_some(),
                "menu rejected scenario {id}: {}",
                app.world().resource::<Scene>().notice
            );
            let (c, layout) = pending.unwrap();
            app.world_mut()
                .resource_scope(|world, workshop: Mut<Workshop>| {
                    world
                        .resource_mut::<Scene>()
                        .reset_world(c, Some(layout), &workshop.validator)
                        .unwrap_or_else(|e| panic!("scenario {id} publication failed: {e}"));
                });
            app.update();
            assert_eq!(
                app.world().resource::<Scene>().sim.battle.phase,
                sim_core::blast::battle::Phase::Fighting,
                "scenario {id}"
            );
            assert!(
                !app.world().resource::<Workshop>().editing,
                "scenario {id} opened placement"
            );
            assert!(!app.world().resource::<Scene>().paused);
            assert!(app.world().resource::<Panel>().construction_kind.is_none());
            if id >= 23 {
                let scene = app.world().resource::<Scene>();
                let actor = if id == 23 {
                    0
                } else if id == 25 {
                    1
                } else {
                    2
                };
                assert!(
                    matches!(scene.sim.battle.actors[actor].order,
                    sim_core::blast::battle::Order::Reclaim(p) if p[1] >= 80),
                    "crawler did not start: {id}"
                );
            }
            if id == 25 {
                // Mission launch orders Hold. Explicitly dispatch the supplied drone.
                assert!(app.world_mut().resource_mut::<Scene>().sim.battle_order(
                    2, sim_core::blast::battle::Order::Build(0), None,
                ));
            }
            app.world_mut().resource_mut::<Scene>().sim.step();
            if id == 25 {
                assert_eq!(
                    app.world()
                        .resource::<Scene>()
                        .sim
                        .construction_sites()
                        .len(),
                    2
                );
                assert!(app
                    .world()
                    .resource::<Scene>()
                    .sim
                    .construction_sites()
                    .iter()
                    .any(|s| s.assigned > 0));
            }
        }
    }

    #[test]
    fn walker04_menu_scenario_starts_and_applies_its_focus_order() {
        let mut app = app();
        click(&mut app, Action::Skirmish(21));
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .unwrap();
        assert_eq!(layout.size[1], 768);
        app.world_mut().resource_mut::<Scene>().sim =
            BlastRange::with_layout(config, layout).unwrap();
        app.update();
        let scene = app.world().resource::<Scene>();
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        assert_eq!(scene.sim.units.len(), 6);
        assert!(matches!(
            scene.sim.battle.actors[1].order,
            sim_core::blast::battle::Order::Attack(2)
        ));
    }
    #[test]
    fn crawler_mode_buttons_select_a_mode_without_issuing_an_order() {
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-crawler-field.ron"
        ))
        .unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.controlled = Some(0);
        let mut app = app_with_scene(sim, workshop);
        let before = app.world().resource::<Scene>().sim.battle.actors[0].order;
        for mode in [CrawlerMode::Reclaim, CrawlerMode::Drill, CrawlerMode::Move] {
            click(&mut app, Action::CrawlerMode(mode));
            assert_eq!(app.world().resource::<Panel>().crawler_mode, mode);
            assert_eq!(
                app.world().resource::<Scene>().sim.battle.actors[0].order,
                before
            );
            assert!(!app.world().resource::<Panel>().ground_fire);
        }
    }
    #[test]
    fn electric_support_button_waits_for_an_allied_target() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units[0].kind = RangeUnitKind::LightningTank;
        layout.units[0].allied = true;
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.editing = false;
        workshop.controlled = Some(0);
        workshop.selected_units = vec![0];
        let mut app = app_with_scene(sim, workshop);
        let before = app.world().resource::<Scene>().sim.battle.actors[0].order;
        click(&mut app, Action::ElectricSupport);
        assert!(app.world().resource::<Panel>().electric_support_target);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            before
        );
        click(&mut app, Action::Stop);
        assert!(!app.world().resource::<Panel>().electric_support_target);
    }
    #[test]
    fn crawler_menu_starts_the_authored_reclaim_order() {
        let preset = modding::range_skirmish::stock(23).unwrap();
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
        let layout = preset.apply_to(layout).unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        let mut app = app_with_scene(sim, Workshop::new(Some(layout), false));
        click(&mut app, Action::Skirmish(23));
        assert!(app.world().resource::<Panel>().battle_launch);
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .unwrap();
        // The authored salvage point is two cells above the ground.
        // A selected map can add subsoil when the menu commits the layout.
        let reclaim = [1102, layout.ground_level + 2, 2362];
        app.world_mut().resource_mut::<Scene>().sim =
            BlastRange::with_layout(config, layout).unwrap();
        app.update();
        let scene = app.world().resource::<Scene>();
        assert!(scene.sim.battle_mode() && scene.sim.player && !scene.paused);
        assert_eq!(
            scene.sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Reclaim(reclaim)
        );
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(0));
        assert!(!app.world().resource::<Panel>().free_launch);
    }
    #[test]
    fn nuclear_launch_button_selects_only_silos_and_arms_point_selection() {
        let mut app = app();
        let source = &app.world().resource::<Scene>().sim;
        let cfg = source.config;
        let mut layout = source.layout.clone().unwrap();
        layout.units[0].kind = RangeUnitKind::NuclearSilo;
        let mut sim = BlastRange::with_layout(cfg, layout).unwrap();
        sim.start_battle().unwrap();
        app.world_mut().resource_mut::<Scene>().sim = sim;
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.editing = false;
            edit.controlled = Some(0);
            edit.selected_units = vec![0, 1];
        }
        click(&mut app, Action::NuclearLaunch);
        assert!(app.world().resource::<Panel>().ground_fire);
        assert_eq!(app.world().resource::<Workshop>().selected_units, vec![0]);
        assert!(!app.world().resource::<Scene>().paused);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].fired,
            0,
            "button must await a map point"
        );
        click(&mut app, Action::Stop);
        assert!(!app.world().resource::<Panel>().ground_fire);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Hold
        );
    }
    fn rebuild_pending(app: &mut App) {
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .expect("UI action queued a rebuild");
        app.world_mut().resource_mut::<Scene>().sim =
            BlastRange::with_layout(config, layout).unwrap();
        app.update();
    }

    #[test]
    fn lifecycle_buttons_use_common_commands_and_keep_launch_errors_visible() {
        use sim_core::blast::battle::commands::{BattleLifecycle as L, Command, Outcome};
        let mut app = app();
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_battle_command_capture(16)
            .unwrap();
        click(&mut app, Action::FreeControl);
        let actor = app.world().resource::<Workshop>().controlled.unwrap();
        click(&mut app, Action::BattleWeapon(Some(BattleWeapon::Energy)));
        click(&mut app, Action::BattleStart);
        click(&mut app, Action::BattleStart);
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert!(!scene.paused);
        assert_eq!(
            scene.notice,
            "Бой уже начат; восстановите расстановку для нового боя"
        );
        let trace = scene.sim.finish_battle_command_capture().unwrap();
        assert!(trace.complete());
        assert_eq!(
            trace.records.iter().map(|r| r.command).collect::<Vec<_>>(),
            vec![
                Command::BattleLifecycle(L::FreeControl),
                Command::SetBattleWeapon {
                    actor,
                    weapon: Some(BattleWeapon::Energy)
                },
                Command::BattleLifecycle(L::StartBattle),
                Command::BattleLifecycle(L::StartBattle),
            ]
        );
        assert_eq!(trace.records[0].outcome, Outcome::Applied);
        assert_eq!(trace.records[2].outcome, Outcome::Applied);
        assert_eq!(trace.records[3].outcome, Outcome::Rejected);
    }

    #[test]
    fn lifecycle_pending_menu_launch_and_replay_record_autonomy_before_start() {
        use sim_core::blast::battle::commands::{BattleLifecycle as L, Command, Outcome};
        let mut app = app();
        for action in [Action::BattleWorldAuto, Action::BattleReplay] {
            click(&mut app, action);
            let (config, layout) = app
                .world_mut()
                .resource_mut::<Workshop>()
                .pending
                .take()
                .unwrap();
            let mut sim = BlastRange::with_layout(config, layout).unwrap();
            sim.start_battle_command_capture(4).unwrap();
            app.world_mut().resource_mut::<Scene>().sim = sim;
            app.update();
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert!(!scene.paused);
            assert!(scene.sim.battle.autonomous);
            let trace = scene.sim.finish_battle_command_capture().unwrap();
            assert_eq!(
                trace
                    .records
                    .iter()
                    .map(|r| (r.command, r.outcome))
                    .collect::<Vec<_>>(),
                vec![
                    (
                        Command::BattleLifecycle(L::Autonomy { enabled: true }),
                        Outcome::Applied
                    ),
                    (Command::BattleLifecycle(L::StartBattle), Outcome::Applied),
                ]
            );
            assert!(trace.complete());
        }
    }
    #[test]
    fn free_range_entry_is_visible_in_solo_and_combat_controls_stay_separate() {
        let mut app = app();
        app.add_systems(Startup, |mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            build(&mut commands, camera, &TextFont::default());
        });
        app.add_systems(PostUpdate, refresh);
        click(&mut app, Action::RangeMode);
        rebuild_pending(&mut app);
        let visible = |app: &mut App, action| {
            let mut query = app.world_mut().query::<(&Action, &Node, Has<FixedCommand>)>();
            query
                .iter(app.world())
                .find(|(a, _, fixed)| **a == action && !*fixed)
                .unwrap()
                .1
                .display
                != Display::None
        };
        assert!(visible(&mut app, Action::FreeRange));
        assert!(!visible(&mut app, Action::BattleStart));
        assert!(!visible(&mut app, Action::FreeControl));
        assert!(!visible(&mut app, Action::BattleReplay));
        let mut bars = app
            .world_mut()
            .query_filtered::<&Node, With<BattleControls>>();
        let bar = bars.single(app.world()).unwrap();
        assert_eq!(bar.display, Display::None);
        assert_eq!(bar.width, px(230));
        click(&mut app, Action::FreeRange);
        rebuild_pending(&mut app);
        assert!(!visible(&mut app, Action::FreeRange));
        assert!(visible(&mut app, Action::BattleStart));
        assert!(!visible(&mut app, Action::Fire));
        assert!(!visible(&mut app, Action::AutoAttack));
        click(&mut app, Action::BattleStart);
        assert!(!visible(&mut app, Action::BattleStart));
        assert!(visible(&mut app, Action::BattleReplay));
        assert!(visible(&mut app, Action::Fire));
        assert!(visible(&mut app, Action::AutoAttack));
    }

    #[test]
    fn free_range_button_enters_control_from_solo_without_a_second_click() {
        let mut app = app();
        click(&mut app, Action::RangeMode);
        rebuild_pending(&mut app);
        assert!(!app.world().resource::<Scene>().sim.battle_mode());
        let map = app
            .world()
            .resource::<Scene>()
            .sim
            .layout
            .as_ref()
            .unwrap()
            .blocks
            .clone();
        click(&mut app, Action::FreeRange);
        assert!(app.world().resource::<Panel>().free_launch);
        rebuild_pending(&mut app);
        let scene = app.world().resource::<Scene>();
        assert!(scene.sim.battle_mode());
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Setup
        );
        assert!(!scene.sim.battle.autonomous);
        assert!(!scene.paused);
        assert_eq!(scene.sim.layout.as_ref().unwrap().blocks, map);
        assert_eq!(scene.sim.battle_counts(), [2, 2]);
        let workshop = app.world().resource::<Workshop>();
        assert!(!workshop.editing);
        let controlled = workshop.controlled.unwrap();
        assert!(scene.sim.allied(controlled));
        assert_eq!(workshop.selected_units, vec![controlled]);
        assert!(!app.world().resource::<Panel>().free_launch);
        // A quiet Setup keeps the same roster and never starts combat by itself.
        for _ in 0..30 {
            app.world_mut().resource_mut::<Scene>().sim.step();
        }
        assert!(app
            .world()
            .resource::<Scene>()
            .sim
            .battle
            .actors
            .iter()
            .all(|a| a.fired == 0));
        click(&mut app, Action::BattleStart);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
    }

    #[test]
    fn switching_scenarios_cancels_a_pending_free_range_launch() {
        let mut app = app();
        click(&mut app, Action::FreeRange);
        assert!(app.world().resource::<Panel>().free_launch);
        click(&mut app, Action::BattleWorldAuto);
        assert!(!app.world().resource::<Panel>().free_launch);
        rebuild_pending(&mut app);
        let scene = app.world().resource::<Scene>();
        assert!(scene.sim.battle.autonomous);
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        click(&mut app, Action::FreeRange);
        click(&mut app, Action::RangeMode);
        rebuild_pending(&mut app);
        assert!(!app.world().resource::<Scene>().sim.battle_mode());
        assert!(!app.world().resource::<Panel>().free_launch);
    }

    #[test]
    fn free_control_then_start_and_switch_battle_from_buttons() {
        let mut app = app();
        click(&mut app, Action::FreeControl);
        let scene = app.world().resource::<Scene>();
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Setup
        );
        assert!(!scene.paused);
        assert!(!app.world().resource::<Workshop>().editing);
        assert!(app.world().resource::<Workshop>().controlled.is_some());
        click(&mut app, Action::Fire);
        assert!(!app.world().resource::<Panel>().ground_fire);
        click(&mut app, Action::BattleStart);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        click(&mut app, Action::BattleChoose);
        assert_eq!(app.world().resource::<Panel>().drawer, 1);
        click(&mut app, Action::BattlePreset);
        rebuild_pending(&mut app);
        click(&mut app, Action::FreeControl);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.phase,
            sim_core::blast::battle::Phase::Setup
        );
        assert!(!app.world().resource::<Workshop>().editing);
    }
    #[test]
    fn a_started_battle_can_be_replayed_and_switched_from_the_hud() {
        let mut app = app();
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .set_ai_vs_ai(true));
        click(&mut app, Action::BattleStart);
        app.world_mut().resource_mut::<Scene>().sim.units[0]
            .status
            .alive = false;
        click(&mut app, Action::BattleChoose);
        assert_eq!(app.world().resource::<Panel>().drawer, 1);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        assert!(!app.world().resource::<Scene>().sim.units[0].status.alive);

        click(&mut app, Action::BattleReplay);
        assert_eq!(app.world().resource::<Panel>().drawer, 0);
        assert!(app.world().resource::<Panel>().battle_launch);
        assert!(app.world().resource::<Panel>().battle_auto);
        assert!(app.world().resource::<Scene>().paused);
        rebuild_pending(&mut app);
        assert!(!app.world().resource::<Panel>().battle_launch);
        assert!(!app.world().resource::<Scene>().paused);
        assert!(app.world().resource::<Scene>().sim.battle.autonomous);
        assert_eq!(app.world().resource::<Scene>().sim.battle_counts(), [2, 2]);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );

        click(&mut app, Action::BattleChoose);
        click(&mut app, Action::Skirmish(1));
        assert_eq!(
            app.world().resource::<Panel>().battle_name,
            "Встреча в окружении"
        );
        rebuild_pending(&mut app);
        assert_eq!(app.world().resource::<Scene>().sim.battle_counts(), [3, 4]);
        assert!(!app.world().resource::<Scene>().sim.battle.autonomous);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
    }
    #[test]
    fn hud_selects_tank_ammunition_and_issues_orders() {
        let mut app = app();
        {
            let mut panel = app.world_mut().resource_mut::<Panel>();
            panel.briefing = "Тактическая сводка".into();
            panel.drawer = 1;
        }
        click(&mut app, Action::BattleStart);
        assert!(app.world().resource::<Panel>().briefing.is_empty());
        assert_eq!(app.world().resource::<Panel>().drawer, 0);
        click(&mut app, Action::SelectUnit(0));
        click(&mut app, Action::BattleWeapon(Some(BattleWeapon::Kinetic)));
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].weapon,
            Some(BattleWeapon::Kinetic)
        );
        for weapon in [BattleWeapon::Energy, BattleWeapon::Annihilation] {
            click(&mut app, Action::BattleWeapon(Some(weapon)));
            assert_eq!(
                app.world().resource::<Scene>().sim.battle_weapon(0),
                Some(weapon)
            );
        }
        click(&mut app, Action::Stop);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Hold
        );
        click(&mut app, Action::AutoAttack);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Auto
        );
        click(&mut app, Action::Drawer(3));
        assert_eq!(app.world().resource::<Panel>().drawer, 3);
        click(&mut app, Action::Ranges);
        assert!(!app.world().resource::<Panel>().ranges);
    }
    #[test]
    fn projectile_markers_toggle_without_changing_battle_or_selection() {
        let mut app = app();
        click(&mut app, Action::BattleStart);
        click(&mut app, Action::SelectUnit(0));
        let hash = app.world().resource::<Scene>().sim.state_hash();
        let controlled = app.world().resource::<Workshop>().controlled;
        assert_eq!(section(false, Action::ProjectileMarkers), 3);
        assert!(app.world().resource::<Panel>().projectile_markers);
        for enabled in [false, true] {
            click(&mut app, Action::ProjectileMarkers);
            assert_eq!(app.world().resource::<Panel>().projectile_markers, enabled);
            assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
            assert_eq!(app.world().resource::<Workshop>().controlled, controlled);
            assert!(app.world().resource::<Workshop>().pending.is_none());
        }
    }
    #[test]
    fn group_selection_and_commands_apply_to_every_selected_ally() {
        use sim_core::blast::battle::Order;
        let mut app = app();
        click(&mut app, Action::BattleStart);
        click(&mut app, Action::SelectAllOwn);
        assert_eq!(app.world().resource::<Workshop>().selected_units, [0, 1]);
        click(&mut app, Action::Stop);
        assert!(app.world().resource::<Scene>().sim.battle.actors[..2]
            .iter()
            .all(|actor| actor.order == Order::Hold));
        click(&mut app, Action::AutoAttack);
        assert!(app.world().resource::<Scene>().sim.battle.actors[..2]
            .iter()
            .all(|actor| actor.order == Order::Auto));
        click(&mut app, Action::BattleWeapon(Some(BattleWeapon::Energy)));
        assert_eq!(
            app.world().resource::<Scene>().sim.battle_weapon(0),
            Some(BattleWeapon::Energy)
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        click(&mut app, Action::SelectUnit(0));
        assert_eq!(app.world().resource::<Workshop>().selected_units, [1]);
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        click(&mut app, Action::SelectAllOwn);
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert_eq!(
            workbench::issue_battle_group_order(&mut scene.sim, &[0, 1], Order::Attack(2), None),
            2
        );
        assert!(scene.sim.battle.actors[..2]
            .iter()
            .all(|actor| actor.order == Order::Attack(2)));
        assert_eq!(
            workbench::issue_battle_group_order(
                &mut scene.sim,
                &[0, 1],
                Order::Move,
                Some([3530, 2400])
            ),
            2
        );
        assert_ne!(
            scene.sim.units[0].motion.destination,
            scene.sim.units[1].motion.destination
        );
    }
    #[test]
    fn tactical_mission_hud_launch_replay_and_replacement_keep_orders_and_goals_coherent() {
        let mut app = app();
        click(&mut app, Action::Skirmish(7));
        let (cfg, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .unwrap();
        app.world_mut().resource_mut::<Scene>().sim = BlastRange::with_layout(cfg, layout).unwrap();
        app.update();
        assert!(app.world().resource::<Panel>().mission.is_some());
        assert!(!app.world().resource::<Panel>().briefing.is_empty());
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        for _ in 0..30 {
            scene.sim.step();
        }
        assert!(scene.sim.battle.actors.iter().all(|a| a.fired == 0));
        drop(scene);
        click(&mut app, Action::BattleReplay);
        let (cfg, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .unwrap();
        app.world_mut().resource_mut::<Scene>().sim = BlastRange::with_layout(cfg, layout).unwrap();
        app.update();
        assert!(app
            .world()
            .resource::<Panel>()
            .mission
            .as_ref()
            .unwrap()
            .readout()
            .contains("ЗАДАЧА 1/"));
        assert!(!app.world().resource::<Panel>().briefing.is_empty());
        click(&mut app, Action::Skirmish(0));
        assert!(app.world().resource::<Panel>().mission.is_none());
    }
    #[test]
    fn mission_navigation_buttons_change_camera_and_selection_without_combat_orders() {
        let mut app = app();
        app.add_systems(Startup, |mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            build(&mut commands, camera, &TextFont::default());
        });
        app.add_systems(PostUpdate, refresh);
        click(&mut app, Action::Skirmish(13));
        rebuild_pending(&mut app);
        app.world_mut().spawn(Window {
            resolution: (960, 540).into(),
            ..default()
        });
        app.update();
        let mut texts = app.world_mut().query::<(&HudText, &Text)>();
        let briefing = texts.iter(app.world()).find(|(id, _)| id.0 == 3).unwrap().1;
        assert!(briefing.starts_with("ЗАДАЧА 1/"));
        assert!(
            !briefing.contains("ПКМ"),
            "compact HUD already explains controls in the command deck"
        );
        let full = app.world().resource::<Panel>().briefing.clone();
        assert!(!full.is_empty() && !briefing.ends_with(&full));
        click(&mut app, Action::ToggleBriefing);
        assert!(texts.iter(app.world()).find(|(id, _)| id.0 == 3).unwrap().1.ends_with(&full));
        click(&mut app, Action::ToggleBriefing);
        assert!(!texts.iter(app.world()).find(|(id, _)| id.0 == 3).unwrap().1.ends_with(&full));
        let mut cards = app.world_mut().query_filtered::<
            &mut bevy::ui::RelativeCursorPosition,
            (With<BriefingCard>, With<PanelRoot>),
        >();
        cards.single_mut(app.world_mut()).unwrap().cursor_over = true;
        let hash = app.world().resource::<Scene>().sim.state_hash();
        click(&mut app, Action::MissionTarget);
        assert!(app.world().resource::<Panel>().blocked);
        let visible = |app: &mut App| {
            let mut buttons = app.world_mut().query::<(&Action, &Node)>();
            buttons
                .iter(app.world())
                .filter(|(a, n)| {
                    matches!(a, Action::MissionTarget | Action::MissionParticipants)
                        && n.display != Display::None
                })
                .count()
        };
        assert_eq!(visible(&mut app), 2);
        let workshop = app.world().resource::<Workshop>();
        assert_eq!(workshop.pan, Vec2::new(-920.0, -100.0));
        assert_eq!(workshop.zoom, 1.0);
        assert_eq!(app.world().resource::<Scene>().view, 1);
        click(&mut app, Action::MissionParticipants);
        let workshop = app.world().resource::<Workshop>();
        assert_eq!(workshop.selected_units, vec![4, 5]);
        assert_eq!(workshop.controlled, Some(4));
        assert_eq!(workshop.pan, Vec2::new(-1490.0, -540.0));
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
        // A failed operation must not jump to stale targets, even if invoked directly.
        app.world_mut()
            .resource_mut::<Panel>()
            .mission
            .as_mut()
            .unwrap()
            .failure = Some("failed");
        click(&mut app, Action::MissionTarget);
        click(&mut app, Action::MissionParticipants);
        assert_eq!(
            app.world().resource::<Workshop>().selected_units,
            vec![4, 5]
        );
        assert_eq!(
            app.world().resource::<Workshop>().pan,
            Vec2::new(-1490.0, -540.0)
        );
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
        assert_eq!(visible(&mut app), 0);
    }
    #[test]
    fn mission_manual_start_preserves_profile_selection_including_stationary_t3() {
        let mut app = app();
        for id in [12, 16] {
            click(&mut app, Action::Skirmish(id));
            app.world_mut().resource_mut::<Panel>().battle_launch = false;
            rebuild_pending(&mut app);
            let focused = app.world().resource::<Workshop>().controlled;
            click(&mut app, Action::BattleStart);
            assert_eq!(app.world().resource::<Workshop>().controlled, focused);
            assert_eq!(
                app.world().resource::<Workshop>().selected_units,
                focused.into_iter().collect::<Vec<_>>()
            );
            assert_eq!(
                app.world().resource::<Scene>().sim.battle.phase,
                sim_core::blast::battle::Phase::Fighting
            );
        }
    }
    #[test]
    fn authored_battles_load_through_hud_and_enemy_ai_acquires_targets() {
        let mut app = app();
        for (id, expected) in [(0, [3, 3]), (1, [3, 4]), (5, [3, 4])] {
            click(&mut app, Action::Skirmish(id));
            assert!(app.world().resource::<Panel>().battle_launch);
            let (cfg, layout) = app
                .world_mut()
                .resource_mut::<Workshop>()
                .pending
                .take()
                .unwrap();
            app.world_mut().resource_mut::<Scene>().sim =
                BlastRange::with_layout(cfg, layout).unwrap();
            app.update();
            assert!(!app.world().resource::<Panel>().battle_launch);
            assert!(app.world().resource::<Panel>().briefing.is_empty());
            assert!(!app.world().resource::<Workshop>().editing);
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert_eq!(scene.sim.battle_counts(), expected);
            assert_eq!(
                scene.sim.battle.phase,
                sim_core::blast::battle::Phase::Fighting
            );
            scene.sim.step();
            assert!(scene
                .sim
                .battle
                .actors
                .iter()
                .enumerate()
                .any(|(i, a)| !scene.sim.allied(i) && a.target.is_some()));
        }
    }

    #[test]
    fn world_battle_button_loads_bases_and_starts_both_armies() {
        let mut app = app();
        click(&mut app, Action::BattleWorld);
        assert_eq!(app.world().resource::<Scene>().view, 1);
        assert!(app.world().resource::<Panel>().battle_launch);
        assert!(app.world().resource::<Panel>().briefing.contains("баз"));
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .expect("world battle rebuild");
        assert_eq!(layout.units.len(), 64);
        assert_eq!(layout.units[62].kind, RangeUnitKind::GrebenStorage);
        assert_eq!(layout.units[63].kind, RangeUnitKind::KilFactoryT1);
        let block_count = layout.blocks.len();
        app.world_mut().resource_mut::<Scene>().sim =
            BlastRange::with_layout(config, layout).unwrap();
        app.update();
        let scene = app.world().resource::<Scene>();
        // The yard adds two buildings and deploys a crawler with eight drones.
        assert_eq!(scene.sim.battle_counts(), [42, 31]);
        assert_eq!(scene.sim.battle_base_integrity(), Some([100, 100]));
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        for (id, weapon) in [
            (4, BattleWeapon::Kinetic),
            (17, BattleWeapon::Energy),
            (16, BattleWeapon::Canister),
            (10, BattleWeapon::Kinetic),
            (41, BattleWeapon::Energy),
            (40, BattleWeapon::Canister),
            (60, BattleWeapon::Siege),
            (61, BattleWeapon::Siege),
        ] {
            assert_eq!(scene.sim.battle_weapon(id), Some(weapon));
        }
        assert!(!app.world().resource::<Workshop>().editing);
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(1));
        assert!(!app.world().resource::<Panel>().battle_launch);
        click(&mut app, Action::RosterPage(1));
        assert_eq!(app.world().resource::<Panel>().roster_page, 1);
        click(&mut app, Action::SelectUnit(21));
        click(&mut app, Action::NextOwn);
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(22));
        assert_eq!(app.world().resource::<Panel>().roster_page, 2);
        click(&mut app, Action::SelectUnit(1));
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert!(scene
            .sim
            .battle_order(1, sim_core::blast::battle::Order::Attack(6), None));
        scene.sim.step();
        assert_eq!(scene.sim.battle.actors[1].target, Some(6));
        assert!(scene.sim.units[1].motion.destination.is_some());
        drop(scene);
        click(&mut app, Action::SelectUnit(4));
        click(&mut app, Action::BattleWeapon(Some(BattleWeapon::Blast)));
        assert_eq!(
            app.world().resource::<Scene>().sim.battle_weapon(4),
            Some(BattleWeapon::Blast)
        );
        click(&mut app, Action::BattleWorldAuto);
        let (config, layout) = app
            .world_mut()
            .resource_mut::<Workshop>()
            .pending
            .take()
            .expect("world battle reset rebuild");
        assert_eq!(layout.units.len(), 64);
        assert_eq!(layout.units[62].kind, RangeUnitKind::GrebenStorage);
        assert_eq!(layout.units[63].kind, RangeUnitKind::KilFactoryT1);
        assert_eq!(layout.blocks.len(), block_count);
        app.world_mut().resource_mut::<Scene>().sim =
            BlastRange::with_layout(config, layout).unwrap();
        app.update();
        let scene = app.world().resource::<Scene>();
        assert_eq!(scene.sim.battle_counts(), [42, 31]);
        assert_eq!(scene.sim.battle_base_integrity(), Some([100, 100]));
        assert_eq!(
            scene.sim.battle.phase,
            sim_core::blast::battle::Phase::Fighting
        );
        assert_eq!(scene.sim.battle.actors[1].target, None);
        assert!(scene.sim.battle.autonomous);
        assert!((0..scene.sim.units.len())
            .all(|id| scene.sim.battle_weapon(id) != Some(BattleWeapon::Annihilation)));
        assert_eq!(scene.sim.battle_weapon(4), Some(BattleWeapon::Kinetic));
        assert_eq!(scene.sim.battle_weapon(41), Some(BattleWeapon::Energy));
        assert_eq!(scene.sim.battle_weapon(16), Some(BattleWeapon::Canister));
    }

    #[test]
    fn range_mode_cancels_a_pending_world_battle_launch() {
        let mut app = app();
        let original =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
        click(&mut app, Action::BattleWorld);
        assert!(app.world().resource::<Panel>().battle_launch);
        click(&mut app, Action::RangeMode);
        assert!(!app.world().resource::<Panel>().battle_launch);
        assert!(!app.world().resource::<Panel>().battle_auto);
        assert_eq!(app.world().resource::<Panel>().drawer, 0);
        assert!(app.world().resource::<Workshop>().controlled.is_none());
        rebuild_pending(&mut app);
        let scene = app.world().resource::<Scene>();
        assert_eq!(scene.sim.layout.as_ref(), Some(&original));
        assert!(scene.notice.is_empty(), "{}", scene.notice);
        assert!(app.world().resource::<Workshop>().pending.is_none());
    }
    #[test]
    fn editor_buttons_explain_missing_selection_and_reach_spider_tool() {
        let mut app = app();
        app.world_mut().resource_mut::<Workshop>().editing = true;
        click(&mut app, Action::Tool(Tool::Spider));
        assert_eq!(app.world().resource::<Workshop>().tool, Tool::Spider);
        click(&mut app, Action::Delete);
        assert!(app
            .world()
            .resource::<Scene>()
            .notice
            .contains("выберите объект"));
        click(&mut app, Action::AssignRoute);
        assert!(app
            .world()
            .resource::<Scene>()
            .notice
            .contains("выберите юнит"));
        click(&mut app, Action::Undo);
        assert!(app
            .world()
            .resource::<ButtonInput<KeyCode>>()
            .pressed(KeyCode::KeyZ));
    }

    #[test]
    fn header_hides_dead_economy_when_absent_and_flags_energy_deficit_and_full_mass() {
        use super::super::super::ui_snapshot::UiSnapshot;
        let source = app();
        let view =
            sim_core::blast::read_model::View::new(&source.world().resource::<Scene>().sim, 3);
        drop(source);

        let mut ui = App::new();
        let mut images = Assets::<Image>::default();
        let camera = ui.world_mut().spawn_empty().id();
        build_with_icons(
            &mut ui.world_mut().commands(),
            camera,
            &TextFont::default(),
            None,
            Some(&mut images),
        );
        ui.world_mut().flush();
        ui.insert_resource(images)
            .insert_resource(Workshop::new(None, false))
            .insert_resource(Panel::new(true, false))
            .insert_resource(UiSnapshot {
                view: Some(view),
                matter_total: None,
                matter_rate_hundredths: None,
                energy_total: (0, 0),
                ..default()
            })
            .add_systems(Update, refresh);
        ui.update();

        for text in ui.world_mut().query::<&Text>().iter(ui.world()) {
            assert!(!text.0.contains("ПЕРИМЕТР"), "duplicate brand left in HUD: {}", text.0);
            assert!(!text.0.contains("ВР"), "cryptogram ВР left in HUD: {}", text.0);
        }

        let briefing_border = ui
            .world_mut()
            .query_filtered::<&Node, With<BriefingCard>>()
            .single(ui.world())
            .unwrap()
            .border;
        assert_eq!(briefing_border, UiRect::left(px(2)));

        // A sky or flash behind the header can reach display white. Check
        // linear light before the optional display finish and antialiasing.
        let backing = ui
            .world_mut()
            .query_filtered::<&BackgroundColor, With<HeaderIsland>>()
            .single(ui.world())
            .unwrap()
            .0
            .to_linear();
        let luma = |c: LinearRgba| 0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue;
        let brightest = 1.0 - backing.alpha * (1.0 - luma(backing));
        assert!((luma(theme::TEXT.to_linear()) + 0.05) / (brightest + 0.05) >= 4.5);
        assert!((luma(theme::CYAN.to_linear()) + 0.05) / (brightest + 0.05) >= 3.0);

        let econ_display = ui
            .world_mut()
            .query_filtered::<&Node, With<HeaderEconomy>>()
            .single(ui.world())
            .unwrap()
            .display;
        assert_eq!(econ_display, Display::None);
        for (part, node) in ui.world_mut().query::<(&HudPart, &Node)>().iter(ui.world()) {
            if matches!(part, HudPart::MassCell | HudPart::EnergyCell) {
                assert_eq!(node.display, Display::None);
            }
        }

        {
            let mut snap = ui.world_mut().resource_mut::<UiSnapshot>();
            snap.matter_total = Some((98_000_000, 100_000_000));
            snap.matter_breakdown = Some((75_000_000, 75_000_000, 23_000_000, 25_000_000, 12_000_000));
            snap.matter_rate_hundredths = Some(2_400);
            snap.energy_total = (100_000, 220_000);
        }
        for (part, mut rel) in ui
            .world_mut()
            .query::<(&HudPart, &mut bevy::ui::RelativeCursorPosition)>()
            .iter_mut(ui.world_mut())
        {
            if *part == HudPart::MassCell {
                rel.cursor_over = true;
            }
        }
        ui.update();

        for (part, node) in ui.world_mut().query::<(&HudPart, &Node)>().iter(ui.world()) {
            if matches!(part, HudPart::MassCell | HudPart::EnergyCell | HudPart::MassHint) {
                assert_eq!(node.display, Display::Flex, "header economy part must be visible");
            }
        }
        let mass_hint = ui
            .world_mut()
            .query::<(&HudText, &Text)>()
            .iter(ui.world())
            .find(|(id, _)| id.0 == 92)
            .unwrap()
            .1
            .0
            .clone();
        assert!(
            mass_hint.contains("Склад") && mass_hint.contains("Командир") && mass_hint.contains("Сырьё"),
            "mass hover breakdown must show warehouse, commander and raw ore: {mass_hint}"
        );
        for (id, t, col) in ui
            .world_mut()
            .query::<(&HudText, &Text, &TextColor)>()
            .iter(ui.world())
        {
            if id.0 == 13 {
                assert_eq!(t.0, "+24/с");
                assert_eq!(col.0, theme::CYAN);
            } else if id.0 == 11 {
                assert!(t.0.starts_with('−'), "deficit must show negative net rate: {}", t.0);
                assert_eq!(col.0, theme::DANGER);
            }
        }
        for (rate, label, ink) in [
            (Some(8), "+0,08/с", theme::CYAN),
            (Some(-13), "−0,13/с", theme::DANGER),
            (None, "0/с", theme::MUTED),
        ] {
            ui.world_mut().resource_mut::<UiSnapshot>().matter_rate_hundredths = rate;
            ui.update();
            let (_, text, color) = ui
                .world_mut()
                .query::<(&HudText, &Text, &TextColor)>()
                .iter(ui.world())
                .find(|(id, _, _)| id.0 == 13)
                .unwrap();
            assert_eq!(text.0, label);
            assert_eq!(color.0, ink);
        }
        let mut mass_amber = 0usize;
        let mut energy_danger = 0usize;
        for (HeaderMeter(kind, _), bg) in ui
            .world_mut()
            .query::<(&HeaderMeter, &BackgroundColor)>()
            .iter(ui.world())
        {
            if *kind == 0 && bg.0 == theme::AMBER {
                mass_amber += 1;
            } else if *kind == 1 && bg.0 == theme::DANGER {
                energy_danger += 1;
            }
        }
        assert!(mass_amber >= 19, "full mass bar must turn AMBER, got {mass_amber}");
        assert_eq!(energy_danger, 20, "energy deficit must turn all 20 segments DANGER");
    }

    #[test]
    fn command_matrix_3x2_pause_icon_and_compact_navigation() {
        let mut app = app();
        let mut images = Assets::<Image>::default();
        let camera = app.world_mut().spawn_empty().id();
        build_with_icons(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
            None,
            Some(&mut images),
        );
        app.world_mut().flush();
        app.insert_resource(images);
        app.add_systems(
            PostUpdate,
            (refresh, super::super::refresh)
                .chain()
                .after(super::super::super::ui_snapshot::publish),
        );

        let win = app
            .world_mut()
            .spawn(Window {
                resolution: (1920, 1080).into(),
                ..default()
            })
            .id();
        app.update();

        let cmd_node = app
            .world_mut()
            .query::<(&LowerIsland, &Node)>()
            .iter(app.world())
            .find(|(k, _)| **k == LowerIsland::Commands)
            .unwrap()
            .1;
        assert_eq!(cmd_node.width, px(202));
        assert_eq!(cmd_node.right, px(16));

        let fixed_cells: Vec<_> = app
            .world_mut()
            .query_filtered::<(&Action, &Node), With<FixedCommand>>()
            .iter(app.world())
            .map(|(a, n)| (*a, n.width, n.height))
            .collect();
        assert_eq!(fixed_cells.len(), 6);
        for (_, w, h) in &fixed_cells {
            assert_eq!((*w, *h), (px(66), px(42)));
        }

        // Initially paused == true in test app -> PauseIcon displays play handle.
        let (pause_h, play_h, shown_paused) = {
            let (pi, im) = app
                .world_mut()
                .query::<(&PauseIcon, &ImageNode)>()
                .single(app.world())
                .unwrap();
            (pi.pause.clone(), pi.play.clone(), im.image.clone())
        };
        assert_ne!(pause_h, play_h);
        assert_eq!(shown_paused, play_h);

        // Stop cell icon must never share pause.rgba or play.rgba.
        let stop_entity = app
            .world_mut()
            .query_filtered::<(Entity, &Action), With<FixedCommand>>()
            .iter(app.world())
            .find(|(_, a)| **a == Action::Stop)
            .unwrap()
            .0;
        let stop_children: Vec<Entity> = app
            .world()
            .get::<Children>(stop_entity)
            .unwrap()
            .iter()
            .collect();
        let stop_icon = stop_children
            .into_iter()
            .find_map(|ch| app.world().get::<ImageNode>(ch).map(|i| i.image.clone()))
            .unwrap();
        assert_ne!(stop_icon, pause_h);
        assert_ne!(stop_icon, play_h);

        click(&mut app, Action::BattleStart);
        let shown_running = app
            .world_mut()
            .query::<(&PauseIcon, &ImageNode)>()
            .single(app.world())
            .unwrap()
            .1
            .image
            .clone();
        assert_eq!(shown_running, pause_h);

        // Active AutoAttack ("Огонь") uses bottom 2px CYAN rail + TEXT color without ACTIVE box fill; clicking toggles off and back on.
        click(&mut app, Action::SelectAllOwn);
        let (auto_bg, auto_border) = app
            .world_mut()
            .query_filtered::<(&Action, &BackgroundColor, &BorderColor), With<FixedCommand>>()
            .iter(app.world())
            .find(|(a, _, _)| **a == Action::AutoAttack)
            .map(|(_, bg, bd)| (bg.0, *bd))
            .unwrap();
        assert_eq!(auto_bg, Color::NONE);
        assert_eq!(auto_border, BorderColor::all(theme::CYAN));
        let fire_label_color = app
            .world_mut()
            .query_filtered::<&TextColor, With<AutoFireLabel>>()
            .single(app.world())
            .unwrap()
            .0;
        assert_eq!(fire_label_color, theme::TEXT);
        let mut hud_text = app.world_mut().query::<(&HudText, &Text)>();
        assert!(hud_text.iter(app.world()).any(|(id, t)| id.0 == 91 && t.as_str() == "ВКЛ"));

        click(&mut app, Action::AutoAttack);
        let off_label_color = app
            .world_mut()
            .query_filtered::<&TextColor, With<AutoFireLabel>>()
            .single(app.world())
            .unwrap()
            .0;
        assert_eq!(off_label_color, theme::MUTED);
        assert!(hud_text.iter(app.world()).any(|(id, t)| id.0 == 91 && t.as_str() == "ВЫКЛ"));
        click(&mut app, Action::AutoAttack);

        // Compact <1480x780 hides navigation text labels and shrinks buttons to 30x30.
        app.world_mut()
            .get_mut::<Window>(win)
            .unwrap()
            .resolution
            .set(1280.0, 720.0);
        app.update();
        for (part, node) in app.world_mut().query::<(&HudPart, &Node)>().iter(app.world()) {
            if *part == HudPart::NavLabel {
                assert_eq!(node.display, Display::None);
            } else if *part == HudPart::NavButton {
                assert_eq!((node.width, node.height), (px(30), px(30)));
            }
        }
        app.world_mut()
            .get_mut::<Window>(win)
            .unwrap()
            .resolution
            .set(1920.0, 1080.0);
        app.update();
        for (part, node) in app.world_mut().query::<(&HudPart, &Node)>().iter(app.world()) {
            if *part == HudPart::NavLabel {
                assert_eq!(node.display, Display::Flex);
            }
        }

        // F is the displayed attack key in both dock states; T remains an alias outside the catalogue.
        assert!(command_key_available(KeyCode::KeyF, true));
        assert!(!command_key_available(KeyCode::KeyT, true));
        assert!(!command_key_available(KeyCode::KeyI, true));
        let attack_badge = app.world_mut()
            .query::<(&HudPart, &Node, &Children)>()
            .iter(app.world())
            .find(|(part, _, _)| **part == HudPart::CommandKey(KeyCode::KeyF))
            .expect("visible attack shortcut");
        assert_eq!(attack_badge.1.display, Display::Flex);
        assert_eq!(app.world().get::<Text>(attack_badge.2[0]).unwrap().0, "F");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyF);
        app.update();
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert!(app.world().resource::<Panel>().ground_fire);

        // Combat command matrix hotkeys M, T, S, D.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyM);
        app.update();
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert!(app.world().resource::<Panel>().ground_move);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyT);
        app.update();
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert!(app.world().resource::<Panel>().ground_fire);
        assert!(!app.world().resource::<Panel>().ground_move);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyS);
        app.update();
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert!(!app.world().resource::<Panel>().ground_fire);
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Hold
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyD);
        app.update();
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            sim_core::blast::battle::Order::Auto
        );
    }

    #[test]
    fn roster_strip_groups_by_kind_shows_control_groups_and_hides_single_page_arrows() {
        let mut app = app();
        app.init_resource::<workbench::ControlGroups>();
        let camera = app.world_mut().spawn_empty().id();
        build(&mut app.world_mut().commands(), camera, &TextFont::default());
        app.world_mut().flush();
        app.add_systems(
            PostUpdate,
            (refresh, super::super::refresh)
                .chain()
                .after(super::super::super::ui_snapshot::publish),
        );

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron"))
                .unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [940, 16, 940];
        layout.clear_min = [1, 1];
        layout.clear_max = [1023, 1023];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 256, 1024],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 16, 1024],
                material: 1,
            },
        ];
        layout.units = (0..6)
            .map(|i| modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [160 + i * 90, 16, 220],
                weapon: None,
            })
            .chain((0..4).map(|i| modding::range::RangeUnitDef {
                kind: RangeUnitKind::Artillery,
                allied: true,
                at: [160 + i * 90, 16, 360],
                weapon: None,
            }))
            .chain(std::iter::once(modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [900, 16, 900],
                weapon: None,
            }))
            .collect();
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.start_battle().unwrap();
        app.world_mut().resource_mut::<Scene>().sim = sim;
        app.world_mut().resource_mut::<Workshop>().layout = Some(layout);
        app.world_mut().resource_mut::<Workshop>().editing = false;
        app.world_mut().resource_mut::<workbench::ControlGroups>().0[2].push(1);
        app.update();

        // 10 allied units > 8 per page, 2 distinct kinds -> automatic type grouping on 1 page -> paginator hidden.
        let visible_kinds = app
            .world_mut()
            .query::<(&RosterKindTile, &Node)>()
            .iter(app.world())
            .filter(|(_, n)| n.display != Display::None)
            .count();
        assert!(visible_kinds > 0);
        let visible_units = app
            .world_mut()
            .query::<(&Roster, &Node)>()
            .iter(app.world())
            .filter(|(_, n)| n.display != Display::None)
            .count();
        assert_eq!(visible_units, 0);
        for (part, node) in app.world_mut().query::<(&HudPart, &Node)>().iter(app.world()) {
            if *part == HudPart::RosterPager {
                assert_eq!(node.display, Display::None);
            }
        }

        // Group tile click selects all live allied units of that kind; Shift-click adds another kind.
        click(&mut app, Action::SelectKind(RangeUnitKind::Tank));
        let tanks: Vec<usize> = app
            .world()
            .resource::<Scene>()
            .sim
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| {
                app.world().resource::<Scene>().sim.allied(*i)
                    && u.status.alive
                    && u.kind == RangeUnitKind::Tank
            })
            .map(|(i, _)| i)
            .collect();
        assert!(!tanks.is_empty());
        assert_eq!(app.world().resource::<Workshop>().selected_units, tanks);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        click(&mut app, Action::SelectKind(RangeUnitKind::Artillery));
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        assert!(
            app.world().resource::<Workshop>().selected_units.len() > tanks.len(),
            "Shift-clicking another kind tile must add its units to selection"
        );

        // Toggle grouping off -> 64x58 individual tiles, 44x30 thumbs, control group badge "3", paginator visible.
        click(&mut app, Action::ToggleRosterGrouping);
        let (tile_w, tile_h) = app
            .world_mut()
            .query::<(&Roster, &Node)>()
            .iter(app.world())
            .find(|(r, _)| r.0 == 1)
            .map(|(_, n)| (n.width, n.height))
            .unwrap();
        assert_eq!((tile_w, tile_h), (px(64), px(58)));
        let (thumb_w, thumb_h) = app
            .world_mut()
            .query::<(&RosterThumb, &Node)>()
            .iter(app.world())
            .find(|(r, _)| r.0 == 1)
            .map(|(_, n)| (n.width, n.height))
            .unwrap();
        assert_eq!((thumb_w, thumb_h), (px(44), px(30)));
        let badge_1 = app
            .world_mut()
            .query::<(&RosterGroupText, &Text)>()
            .iter(app.world())
            .find(|(g, _)| g.0 == RosterSlot::Unit(1))
            .unwrap()
            .1
            .0
            .clone();
        assert_eq!(badge_1, "3");
        let unit_1_kind = app.world().resource::<Scene>().sim.units[1].kind;
        let label_1 = app
            .world_mut()
            .query::<(&HudText, &Text)>()
            .iter(app.world())
            .find(|(id, _)| id.0 == 101)
            .unwrap()
            .1
            .0
            .clone();
        assert_eq!(
            label_1,
            format!("{} 02", crate::unit_names::names(unit_1_kind).short)
        );
        for (part, node) in app.world_mut().query::<(&HudPart, &Node)>().iter(app.world()) {
            if *part == HudPart::RosterPager {
                assert_eq!(node.display, Display::Flex);
            }
        }
    }

    #[test]
    fn narrow_viewport_drawer_and_knobs_mutually_yield() {
        let mut app = app();
        let mut overrides = knobs::Overrides::default();
        overrides.open = true;
        app.insert_resource(overrides);
        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });
        let body = app.world_mut().spawn((DrawerBody, ScrollPanel, ScrollPosition::default())).id();
        let other = app.world_mut().spawn((ScrollPanel, ScrollPosition(Vec2::new(0., 75.)))).id();
        click(&mut app, Action::Drawer(6));
        assert_eq!(app.world().resource::<Panel>().drawer, 6);
        assert!(
            !app.world().resource::<knobs::Overrides>().open,
            "opening systems drawer on <2200px must close knobs sheet"
        );
        app.world_mut().get_mut::<ScrollPosition>(body).unwrap().y = 42.;
        click(&mut app, Action::DrawerTab(6));
        assert_eq!(app.world().resource::<Panel>().drawer, 6);
        assert_eq!(app.world().get::<ScrollPosition>(body).unwrap().y, 42.);
        click(&mut app, Action::DrawerTab(1));
        assert_eq!(app.world().resource::<Panel>().drawer, 1);
        assert_eq!(app.world().get::<ScrollPosition>(body).unwrap().y, 0.);
        assert_eq!(app.world().get::<ScrollPosition>(other).unwrap().y, 75.);
        click(&mut app, Action::Drawer(0));
        assert_eq!(app.world().resource::<Panel>().drawer, 0);
        click(&mut app, Action::Drawer(6));
        click(&mut app, Action::Settings);
        assert_eq!(
            app.world().resource::<Panel>().drawer,
            0,
            "opening settings/knobs on <2200px must close systems drawer"
        );
    }
}
