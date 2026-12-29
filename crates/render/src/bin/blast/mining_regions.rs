//! Interactive Mining Region selection tool (`[G]` / `Участок`), live geological
//! strata scanner, terrain-projected 3D quarry contours, minimap overlays, and
//! stationary optical inspector controls (`16-ui.md`, `ui-optical-work.md`).
#[path = "mining_regions/draft.rs"]
pub(super) mod draft;
use self::draft::Draft;
use super::*;
use geo_scan::scope;
use bevy::text::LetterSpacing;
use bevy::ui::FocusPolicy;
use panel::theme;
use sim_core::blast::{
    battle::commands::{Command, DeliveryTarget, MiningMode},
    economy::mining_region::{GeologicalSurvey, MiningRegion},
};

const MAX_UI_REGIONS: usize = 16;
const MINIMAP_PX: f32 = 142.0;

const STRATUM_COLORS: [Color; 4] = [
    Color::srgb(0.90, 0.56, 0.24), // [0] 17 Ferrite
    Color::srgb(0.56, 0.86, 0.98), // [1] 18 Rich deep vein
    Color::srgb(0.24, 0.90, 0.64), // [2] 19 Energy seam
    Color::srgb(0.42, 0.50, 0.54), // [3] 1/6 Overburden & bedrock
];

/// Authoritative UI state for the Mining Region placement tool & inspector.
#[derive(Resource, Default)]
pub struct ToolState {
    pub active_tool: bool,
    pub draft_mode: MiningMode,
    pub draft_delivery: DeliveryTarget,
    pub drag_anchor: Option<[i32; 2]>,
    pub drag_cursor: Option<[i32; 2]>,
    pub hover_xz: Option<[i32; 2]>,
    pub selected_region: Option<u16>,
    // The same selected probe and cuts survive both pages of a short dock.
    pub(crate) compact_beacon: Option<(u64, u16)>,
    pub(crate) beacon_card: bool,
    last_generation: Option<u64>,
    cached_bounds: Option<([i32; 2], [i32; 2], u64)>,
    cached_survey: GeologicalSurvey,
}

impl ToolState {
    // A placement borrows the inspector space, never the selection itself.
    fn inspected_region(&self, catalog: Option<&construction::Catalog>) -> Option<u16> {
        self.selected_region.filter(|_| {
            self.active_tool || !catalog.is_some_and(|c| c.rail_placement().is_some())
        })
    }

    pub fn cancel_tool(&mut self) {
        self.active_tool = false;
        self.drag_anchor = None;
        self.drag_cursor = None;
        self.hover_xz = None;
    }

    fn active_draft_rect(&self, bounds: Draft) -> Option<draft::Rect> {
        let a = self.drag_anchor.or(self.hover_xz)?;
        let b = if self.drag_anchor.is_some() {
            self.drag_cursor.or(self.hover_xz).unwrap_or(a)
        } else {
            a
        };
        Some(bounds.drag(a, b))
    }
}

/// The scope and its dock must agree before this frame's UI layout runs.
/// A covered session keeps the selection, unlike leaving a mining battle.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct DockMode<'w> {
    menu: Option<Res<'w, frontend::Menu>>,
    lab: Option<Res<'w, laboratory::Laboratory>>,
    pilot: Option<Res<'w, pilot::Pilot>>,
    overrides: Option<Res<'w, knobs::Overrides>>,
}

impl DockMode<'_> {
    fn battle_active(&self, scene: &Scene, edit: &Workshop) -> bool {
        !self.lab.as_ref().is_some_and(|l| l.active())
            && !self.menu.as_ref().is_some_and(|m| m.shown())
            && !edit.editing
            && scene.sim.battle_mode()
            && scene.sim.mining().is_some()
    }

    fn show_map(&self, scene: &Scene, edit: &Workshop) -> bool {
        self.battle_active(scene, edit) && !self.pilot.as_ref().is_some_and(|p| p.active())
    }

    pub(crate) fn visible(&self, scene: &Scene, edit: &Workshop) -> bool {
        self.show_map(scene, edit) && !self.overrides.as_ref().is_some_and(|o| o.open)
    }
}

#[derive(Component)]
struct RegionDockRoot;

#[derive(Component)]
struct RegionCardRoot;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum RegionButton {
    ToggleTool,
    ToggleBeacon,
    SelectChip(usize),
    SetMode(MiningMode),
    CycleDelivery,
    SelectRegionCrawlers,
    AssignSelectedCrawlers,
    TogglePause,
    FinishRegion,
    RemoveRegion,
    CreateQuarryFromBeacon,
    UpgradeBeaconT2,
    PulseBeacon,
    RemoveBeacon,
    ShowProfile,
    ShowBeacon,
    CloseProfile,
    FocusCamera,
    CloseCard,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum RegionText {
    ToolPillLabel,
    BeaconPillLabel,
    ChipLabel(usize),
    CardTitle,
    CardBadge,
    CardSubtitle,
    StratumCell(usize),
    ExpectedOutput,
    DeliveryLabel,
    WorkersLabel,
    PauseLabel,
    AssignLabel,
    QuarryTarget,
}

#[derive(Component)]
struct StratumBar(usize);

#[derive(Component)]
struct MinimapRegionBox(usize);

#[derive(Component)]
struct MinimapBeaconRing(usize);

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiningInputSet;

pub fn install(app: &mut App) {
    install_panel(app);
    app.add_systems(
        Update,
        draw_world_gizmos
            .run_if(frontend::in_session)
            .after(construction::plans::update),
    );
}

pub(super) fn install_panel(app: &mut App) {
    app.init_resource::<ToolState>()
        .add_systems(PostStartup, setup_ui)
        .add_systems(
            Update,
            (
                handle_ui_and_world_input
                    .in_set(MiningInputSet)
                    .run_if(frontend::in_session)
                    .after(panel::actions)
                    .after(construction::input)
                    .after(knobs::actions)
                    .after(pilot::input)
                    .before(workbench::input),
                refresh_ui.after(ui_snapshot::publish).after(scope::refresh),
            ),
        );
}

fn setup_ui(
    mut commands: Commands,
    fonts: Option<Res<theme::Fonts>>,
    ui_cameras: Query<Entity, With<Camera2d>>,
    minimaps: Query<Entity, With<panel::minimap::MiniMap>>,
) {
    let Some(fonts) = fonts else {
        return;
    };
    let Some(camera) = ui_cameras.iter().next() else {
        return;
    };
    let optical = fonts.optical.clone();
    let data = theme::data_font(&fonts.service);

    // Attach 16 lightweight tactical region rectangles + 3 seismic beacon rings onto the radar minimap.
    if let Some(map_entity) = minimaps.iter().next() {
        commands.entity(map_entity).with_children(|p| {
            for idx in 0..MAX_UI_REGIONS {
                p.spawn((
                    MinimapRegionBox(idx),
                    ZIndex(1),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                    Node {
                        position_type: PositionType::Absolute,
                        display: Display::None,
                        border: UiRect::all(px(1.0)),
                        ..default()
                    },
                    BackgroundColor(theme::CYAN.with_alpha(0.14)),
                    BorderColor::all(theme::CYAN.with_alpha(0.85)),
                ));
            }
            for idx in 0..geo_scan::MAX_BEACONS {
                p.spawn((
                    MinimapBeaconRing(idx),
                    ZIndex(2),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                    Node {
                        position_type: PositionType::Absolute,
                        display: Display::None,
                        border: UiRect::all(px(1.0)),
                        ..default()
                    },
                    BackgroundColor(theme::CYAN.with_alpha(0.10)),
                    BorderColor::all(Color::WHITE.with_alpha(0.85)),
                ));
            }
        });
    }

    // Tactical Mining Dock anchored cleanly above the bottom-left radar (`bottom: 196px, left: 16px`).
    commands
        .spawn((
            RegionDockRoot,
            optical_ui::Rail,
            panel::PanelRoot,
            panel::LayoutOnly,
            theme::Style::Optical,
            Node {
                position_type: PositionType::Absolute,
                left: px(16.0),
                bottom: px(196.0),
                flex_direction: FlexDirection::Column,
                row_gap: px(6.0),
                align_items: AlignItems::FlexStart,
                display: Display::None,
                ..default()
            },
            Pickable::IGNORE,
            FocusPolicy::Pass,
            UiTargetCamera(camera),
        ))
        .with_children(|root| {
            // Stationary Optical Card: Geological Strata Scanner / Selected Region Inspector.
            root.spawn((
                RegionCardRoot,
                panel::HitIsland,
                bevy::ui::RelativeCursorPosition::default(),
                Node {
                    width: px(296.0),
                    padding: UiRect::axes(px(10.0), px(8.0)),
                    border: UiRect {
                        left: px(2.0),
                        top: px(1.0),
                        right: px(1.0),
                        bottom: px(1.0),
                    },
                    flex_direction: FlexDirection::Column,
                    row_gap: px(5.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(theme::OPTICAL.panel.with_alpha(0.86)),
                BorderColor {
                    left: theme::CYAN.with_alpha(0.85),
                    top: theme::OPTICAL.frame,
                    right: theme::OPTICAL.frame,
                    bottom: theme::OPTICAL.frame,
                },
            ))
            .with_children(|card| {
                theme::corners_sized(card, 6.0, theme::CYAN.with_alpha(0.50));

                // Title row + status badge + close `[×]`
                card.spawn((
                    Node {
                        width: percent(100.0),
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        column_gap: px(6.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|row| {
                    row.spawn((
                        RegionText::CardTitle,
                        Text::new("РАЗВЕДКА ПЛАСТОВ"),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..optical.clone()
                        },
                        TextColor(theme::TEXT),
                        LetterSpacing::Px(0.9),
                        Pickable::IGNORE,
                    ));
                    row.spawn((
                        Node {
                            align_items: AlignItems::Center,
                            column_gap: px(6.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|right| {
                        right.spawn((
                            RegionText::CardBadge,
                            Text::new("СКАНЕР"),
                            TextFont {
                                font_size: FontSize::Px(11.0),
                                ..data.clone()
                            },
                            TextColor(theme::CYAN),
                            LetterSpacing::Px(0.6),
                            Pickable::IGNORE,
                        ));
                        spawn_small_button(right, &data, "Обзор", RegionButton::FocusCamera);
                        spawn_small_button(right, &data, "×", RegionButton::CloseCard);
                    });
                });

                // Dimensions / bench progress subtitle
                card.spawn((
                    RegionText::CardSubtitle,
                    Text::new("Протяните ЛКМ по рельефу для разметки карьера"),
                    TextFont {
                        font_size: FontSize::Px(11.5),
                        ..data.clone()
                    },
                    TextColor(theme::MUTED),
                    Pickable::IGNORE,
                ));

                // 4-segment proportional geological stratum bar:
                // [0] Ferrite (ochre), [1] Rich Vein (cyan-steel), [2] Energy Seam (emerald), [3] Rock/Overburden (slate)
                card.spawn((
                    Node {
                        width: percent(100.0),
                        height: px(7.0),
                        flex_direction: FlexDirection::Row,
                        overflow: Overflow::clip(),
                        border: UiRect::all(px(1.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.05, 0.07, 0.90)),
                    BorderColor::all(theme::FRAME),
                    Pickable::IGNORE,
                ))
                .with_children(|bar| {
                    for (i, c) in STRATUM_COLORS.into_iter().enumerate() {
                        bar.spawn((
                            StratumBar(i),
                            Node {
                                width: percent(25.0),
                                height: percent(100.0),
                                ..default()
                            },
                            BackgroundColor(c),
                            Pickable::IGNORE,
                        ));
                    }
                });

                // Color-keyed 2x2 geological stratum legend matching the 4 bar segments above.
                card.spawn((
                    Node {
                        width: percent(100.0),
                        display: Display::Grid,
                        grid_template_columns: vec![GridTrack::fr(1.0), GridTrack::fr(1.0)],
                        row_gap: px(2.0),
                        column_gap: px(8.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|grid| {
                    let defaults = ["Феррит 0", "Жила 0", "Энерго 0", "Порода 0"];
                    for (i, (swatch, label)) in
                        STRATUM_COLORS.into_iter().zip(defaults).enumerate()
                    {
                        grid.spawn((
                            Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: px(5.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|cell| {
                            cell.spawn((
                                Node {
                                    width: px(6.0),
                                    height: px(6.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                                BackgroundColor(swatch),
                                Pickable::IGNORE,
                            ));
                            cell.spawn((
                                RegionText::StratumCell(i),
                                Text::new(label),
                                TextFont {
                                    font_size: FontSize::Px(11.5),
                                    ..data.clone()
                                },
                                TextColor(theme::INSTRUMENT),
                                Pickable::IGNORE,
                            ));
                        });
                    }
                });

                // Expected Mass + Energy boost readout
                card.spawn((
                    RegionText::ExpectedOutput,
                    Text::new("Выход массы: 0"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..data.clone()
                    },
                    TextColor(theme::CYAN),
                    Pickable::IGNORE,
                ));

                // Mode segmented row: `Карьер` | `Только руда`
                card.spawn((
                    Node {
                        width: percent(100.0),
                        column_gap: px(4.0),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|row| {
                    spawn_text_button(
                        row,
                        &data,
                        "Карьер (уступы)",
                        RegionButton::SetMode(MiningMode::Quarry),
                        None,
                    );
                    spawn_text_button(
                        row,
                        &data,
                        "Только руда",
                        RegionButton::SetMode(MiningMode::OreOnly),
                        None,
                    );
                    spawn_text_button(row, &data, "Разрез · PgDn", RegionButton::ShowProfile, None);
                });

                // Delivery target cycle button (`Сдача: Авто / Гребень / Погрузчик`)
                spawn_text_button(
                    card,
                    &data,
                    "Сдача: Авто",
                    RegionButton::CycleDelivery,
                    Some(RegionText::DeliveryLabel),
                );

                // Selected-region action row: `Краулеры (N)`, `+/- Назначить`, `Пауза`, `Закончить`, `Снять`
                card.spawn((
                    Node {
                        width: percent(100.0),
                        column_gap: px(4.0),
                        flex_wrap: FlexWrap::Wrap,
                        row_gap: px(4.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|row| {
                    spawn_text_button(
                        row,
                        &data,
                        "Краулеры (0)",
                        RegionButton::SelectRegionCrawlers,
                        Some(RegionText::WorkersLabel),
                    );
                    spawn_text_button(
                        row,
                        &data,
                        "+ Краулеры",
                        RegionButton::AssignSelectedCrawlers,
                        Some(RegionText::AssignLabel),
                    );
                    spawn_text_button(
                        row,
                        &data,
                        "Пауза",
                        RegionButton::TogglePause,
                        Some(RegionText::PauseLabel),
                    );
                    spawn_text_button(row, &data, "Закончить", RegionButton::FinishRegion, None);
                    spawn_text_button(row, &data, "Снять", RegionButton::RemoveRegion, None);
                    spawn_text_button(
                        row,
                        &data,
                        "Карьер здесь",
                        RegionButton::CreateQuarryFromBeacon,
                        Some(RegionText::QuarryTarget),
                    );
                    spawn_text_button(
                        row,
                        &data,
                        "Т2 томограф",
                        RegionButton::UpgradeBeaconT2,
                        None,
                    );
                    spawn_text_button(row, &data, "Импульс", RegionButton::PulseBeacon, None);
                    spawn_text_button(row, &data, "Снять маяк", RegionButton::RemoveBeacon, None);
                });
            });

            scope::build(root, &data);

            // Compact Launcher Pills (`[G] УЧАСТОК` + `[H] ГЕОЗОНД`) + Active Region Chips row
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: px(4.0),
                    row_gap: px(4.0),
                    flex_wrap: FlexWrap::Wrap,
                    max_width: px(320.0),
                    align_items: AlignItems::Center,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|bar| {
                bar.spawn((
                    Button,
                    panel::HitIsland,
                    bevy::ui::RelativeCursorPosition::default(),
                    RegionButton::ToggleTool,
                    Node {
                        padding: UiRect::axes(px(8.0), px(4.0)),
                        border: UiRect::all(px(1.0)),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(theme::OPTICAL.panel.with_alpha(0.78)),
                    BorderColor::all(theme::OPTICAL.frame),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        RegionText::ToolPillLabel,
                        Text::new("[G] УЧАСТОК"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..optical.clone()
                        },
                        TextColor(theme::INSTRUMENT),
                        LetterSpacing::Px(0.8),
                        Pickable::IGNORE,
                    ));
                });

                bar.spawn((
                    Button,
                    panel::HitIsland,
                    bevy::ui::RelativeCursorPosition::default(),
                    RegionButton::ToggleBeacon,
                    Node {
                        padding: UiRect::axes(px(8.0), px(4.0)),
                        border: UiRect::all(px(1.0)),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(theme::OPTICAL.panel.with_alpha(0.78)),
                    BorderColor::all(theme::OPTICAL.frame),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        RegionText::BeaconPillLabel,
                        Text::new("[H] ГЕОЗОНД"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..optical.clone()
                        },
                        TextColor(theme::INSTRUMENT),
                        LetterSpacing::Px(0.8),
                        Pickable::IGNORE,
                    ));
                });

                for idx in 0..6 {
                    bar.spawn((
                        Button,
                        panel::HitIsland,
                        bevy::ui::RelativeCursorPosition::default(),
                        RegionButton::SelectChip(idx),
                        Node {
                            padding: UiRect::axes(px(6.0), px(4.0)),
                            border: UiRect::all(px(1.0)),
                            display: Display::None,
                            ..default()
                        },
                        BackgroundColor(theme::OPTICAL.panel.with_alpha(0.72)),
                        BorderColor::all(theme::OPTICAL.frame),
                    ))
                    .with_children(|chip| {
                        chip.spawn((
                            RegionText::ChipLabel(idx),
                            Text::new("#1"),
                            TextFont {
                                font_size: FontSize::Px(11.5),
                                ..data.clone()
                            },
                            TextColor(theme::TEXT),
                            Pickable::IGNORE,
                        ));
                    });
                }
            });
        });
}

/// Shares the scope's existing guide row, without taking pixels from the plots.
pub(crate) fn profile_navigation(parent: &mut ChildSpawnerCommands, font: &TextFont) {
    parent.spawn((
        Node {
            position_type: PositionType::Absolute,
            right: px(10),
            bottom: px(2),
            height: px(22),
            column_gap: px(4),
            ..default()
        },
        Pickable::IGNORE,
    )).with_children(|row| {
        spawn_small_button(row, font, "К маяку · Backspace", RegionButton::ShowBeacon);
        spawn_small_button(row, font, "Закрыть ×", RegionButton::CloseProfile);
    });
}

fn spawn_small_button(
    parent: &mut ChildSpawnerCommands,
    font: &TextFont,
    label: &str,
    action: RegionButton,
) {
    parent
        .spawn((
            Button,
            action,
            Node {
                min_width: px(20.0),
                padding: UiRect::axes(px(5.0), px(1.0)),
                border: UiRect::all(px(1.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(theme::OPTICAL.button),
            BorderColor::all(theme::OPTICAL.frame),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..font.clone()
                },
                TextColor(theme::MUTED),
                Pickable::IGNORE,
            ));
        });
}

fn spawn_text_button(
    parent: &mut ChildSpawnerCommands,
    font: &TextFont,
    label: &str,
    action: RegionButton,
    dynamic_tag: Option<RegionText>,
) {
    let is_mode = matches!(action, RegionButton::SetMode(_));
    let is_delivery = matches!(action, RegionButton::CycleDelivery);
    let pad_x = if is_mode || is_delivery { 7.0 } else { 5.5 };
    parent
        .spawn((
            Button,
            action,
            Node {
                width: if is_delivery { percent(100.0) } else { Val::Auto },
                flex_grow: if is_mode { 1.0 } else { 0.0 },
                padding: UiRect::axes(px(pad_x), px(3.0)),
                border: UiRect::all(px(1.0)),
                justify_content: if is_delivery {
                    JustifyContent::FlexStart
                } else {
                    JustifyContent::Center
                },
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(theme::OPTICAL.button),
            BorderColor::all(theme::OPTICAL.frame),
        ))
        .with_children(|b| {
            let mut text = b.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(11.5),
                    ..font.clone()
                },
                TextColor(theme::TEXT),
                Pickable::IGNORE,
            ));
            if let Some(tag) = dynamic_tag {
                text.insert(tag);
            }
        });
}

fn cycle_delivery_target(sim: &BlastRange, current: DeliveryTarget) -> DeliveryTarget {
    let mut choices = vec![DeliveryTarget::Auto];
    for h in sim.raw_hoppers() {
        if h.alive && h.allied {
            choices.push(DeliveryTarget::Hopper(h.id));
        }
    }
    if let Some(m) = sim.mining() {
        for (slot, u) in sim.units.iter().enumerate() {
            if u.status.alive
                && sim.allied(slot)
                && !sim.unit_under_construction(slot)
                && m.data().store(u.kind) > 0
                && !matches!(
                    u.kind,
                    RangeUnitKind::KilFactoryT1
                        | RangeUnitKind::KilFactoryT2
                        | RangeUnitKind::KilFactoryT3
                        | RangeUnitKind::KilFactoryT4
                )
            {
                choices.push(DeliveryTarget::Dock(slot as u16));
            }
        }
    }
    let pos = choices.iter().position(|&c| c == current).unwrap_or(0);
    choices[(pos + 1) % choices.len()]
}

pub fn format_delivery_target(sim: &BlastRange, target: DeliveryTarget) -> String {
    format_delivery_target_from(sim, target, None).0
}

fn format_delivery_target_from(
    sim: &BlastRange,
    target: DeliveryTarget,
    origin_xz: Option<[i32; 2]>,
) -> (String, bool) {
    let dist_m = |dst: [i32; 2]| -> Option<u32> {
        let org = origin_xz?;
        let dx = (dst[0] - org[0]) as f32;
        let dz = (dst[1] - org[1]) as f32;
        Some(((dx * dx + dz * dz).sqrt() * 0.1).round() as u32)
    };
    let dock_name = |slot: usize| -> &'static str {
        sim.units
            .get(slot)
            .map(|u| match u.kind {
                RangeUnitKind::GrebenStorage => "Гребень",
                RangeUnitKind::Base => "База",
                _ => "Склад",
            })
            .unwrap_or("Склад")
    };

    match target {
        DeliveryTarget::Auto => {
            if let Some(org) = origin_xz {
                let reach = sim
                    .mining()
                    .map_or(240, |m| i64::from(m.data().regions_config().hopper_local_reach));
                let best_hopper = sim
                    .raw_hoppers()
                    .iter()
                    .filter(|h| {
                        h.alive
                            && h.allied
                            && sim.raw_hopper_fill(h.id).is_some_and(|(held, cap)| held < cap)
                    })
                    .filter_map(|h| {
                        let dx = i64::from(h.pos[0] - org[0]);
                        let dz = i64::from(h.pos[2] - org[1]);
                        let d2 = dx * dx + dz * dz;
                        (d2 <= reach * reach).then_some((d2, h.id, [h.pos[0], h.pos[2]]))
                    })
                    .min_by_key(|x| (x.0, x.1));
                let best_dock = sim.mining().and_then(|m| {
                    sim.units
                        .iter()
                        .enumerate()
                        .filter(|&(slot, u)| {
                            u.status.alive
                                && sim.allied(slot)
                                && !sim.unit_under_construction(slot)
                                && m.data().store(u.kind) > 0
                                && !matches!(
                                    u.kind,
                                    RangeUnitKind::KilFactoryT1
                                        | RangeUnitKind::KilFactoryT2
                                        | RangeUnitKind::KilFactoryT3
                                        | RangeUnitKind::KilFactoryT4
                                )
                        })
                        .filter_map(|(slot, u)| {
                            let p = u.motion.pos.map(fx::Fx::to_int_trunc);
                            let dx = i64::from(p[0] - org[0]);
                            let dz = i64::from(p[2] - org[1]);
                            Some((dx * dx + dz * dz, slot, [p[0], p[2]]))
                        })
                        .min_by_key(|x| (x.0, x.1))
                });
                if let Some((hd2, hid, hp)) = best_hopper {
                    if best_dock.is_none_or(|(dd2, _, _)| hd2 <= dd2) {
                        let dm = dist_m(hp).unwrap_or(0);
                        return (format!("Сдача: Авто · Погрузчик #{} ({dm} м)", hid + 1), false);
                    }
                }
                if let Some((_, slot, dp)) = best_dock {
                    let dm = dist_m(dp).unwrap_or(0);
                    let long_haul = dm > 180;
                    let warn = if long_haul { " · далеко" } else { "" };
                    return (
                        format!("Сдача: Авто · {} {:02} ({dm} м{warn})", dock_name(slot), slot + 1),
                        long_haul,
                    );
                }
            }
            ("Сдача: Авто (погрузчик / склад)".into(), false)
        }
        DeliveryTarget::Hopper(hid) => {
            let hp = sim
                .raw_hoppers()
                .iter()
                .find(|h| h.id == hid && h.alive)
                .map(|h| [h.pos[0], h.pos[2]]);
            let d_suffix = hp
                .and_then(dist_m)
                .map_or_else(String::new, |dm| format!(" · {dm} м"));
            if let Some((held, cap)) = sim.raw_hopper_fill(hid) {
                (
                    format!(
                        "Сдача: Погрузчик #{} ({} / {}){d_suffix}",
                        hid + 1,
                        economy_display::mass(held),
                        economy_display::mass(cap)
                    ),
                    false,
                )
            } else {
                (format!("Сдача: Погрузчик #{}{d_suffix}", hid + 1), false)
            }
        }
        DeliveryTarget::Dock(slot) => {
            let idx = usize::from(slot);
            let name = dock_name(idx);
            let dp = sim
                .units
                .get(idx)
                .filter(|u| u.status.alive)
                .map(|u| {
                    let p = u.motion.pos.map(fx::Fx::to_int_trunc);
                    [p[0], p[2]]
                });
            if let Some(dm) = dp.and_then(dist_m) {
                let long_haul = dm > 180;
                let warn = if long_haul { " · далеко" } else { "" };
                (
                    format!("Сдача: {} {:02} ({dm} м{warn})", name, idx + 1),
                    long_haul,
                )
            } else {
                (format!("Сдача: {} {:02}", name, idx + 1), false)
            }
        }
    }
}

fn allied_regions(sim: &BlastRange) -> Vec<&MiningRegion> {
    sim.mining_regions().iter().filter(|r| r.allied).collect()
}

fn focus_camera_on_xz(edit: &mut Workshop, scene: &mut Scene, xz: [i32; 2]) {
    let fallback = scene.sim.gun.at;
    let size = scene.sim.size();
    let generation = scene.generation;
    edit.pan_to_world(
        generation,
        &mut scene.view,
        Vec2::new(xz[0] as f32, xz[1] as f32),
        fallback,
        size,
    );
}

fn focus_camera_on_region(edit: &mut Workshop, scene: &mut Scene, r: &MiningRegion) {
    focus_camera_on_xz(edit, scene, r.center());
}

/// Starting a fresh map tool must release unfinished gestures. Existing
/// beacons, pending deployments and registered mining regions stay in the world.
pub(super) fn take_map_cursor(
    state: Option<&mut ToolState>,
    geo: Option<&mut geo_scan::GeoScanState>,
    panel: Option<&mut panel::Panel>,
) {
    if let Some(state) = state {
        state.cancel_tool();
    }
    if let Some(geo) = geo {
        geo.cancel_placing();
    }
    if let Some(p) = panel {
        p.construction_kind = None;
        p.clear_ground_modes();
        p.electric_support_target = false;
    }
}

// Mirror only map-independent creation gates exposed by the public API.
// The simulation still owns the survey, rectangle and delivery validation.
fn quarry_blocker(sim: &BlastRange) -> Option<&'static str> {
    use sim_core::blast::battle::Phase;
    if !matches!(sim.battle.phase, Phase::Setup | Phase::Fighting) {
        return Some("Бой завершён. Новые участки недоступны.");
    }
    if sim.side_store(true).is_none() {
        return Some("Нет сети выгрузки. Для разведки используйте геозонд [H].");
    }
    let limit = usize::from(sim.mining()?.data().regions_config().max_per_side);
    (sim.mining_regions().iter().filter(|r| r.allied).count() >= limit)
        .then_some("Лимит участков исчерпан. Снимите один из своих участков.")
}

enum Placement {
    Quarry,
    Beacon,
}

fn toggle_placement(
    target: Placement,
    quarry_block: Option<&'static str>,
    state: &mut ToolState,
    geo: &mut geo_scan::GeoScanState,
    panel: Option<&mut panel::Panel>,
) -> String {
    match target {
        Placement::Quarry if state.active_tool => {
            state.cancel_tool();
            "Инструмент разметки участка закрыт".into()
        }
        Placement::Beacon if geo.placing_beacon => {
            geo.cancel_placing();
            "Сброс сейсмомаяка отменён".into()
        }
        Placement::Quarry => {
            if let Some(why) = quarry_block {
                return why.into();
            }
            take_map_cursor(Some(state), Some(geo), panel);
            state.active_tool = true;
            geo.selected_beacon = None;
            "Участок добычи [G] · протяните прямоугольник ЛКМ · [Tab] карьер или только руда".into()
        }
        Placement::Beacon => {
            take_map_cursor(Some(state), Some(geo), panel);
            geo.placing_beacon = true;
            format!(
                "Геозонд [H] · ЛКМ по рельефу для сброса сейсмомаяка · радиус {} м",
                geo_scan::T1_RADIUS_CELLS / 10
            )
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn handle_ui_and_world_input(
    mut state: ResMut<ToolState>,
    mut geo: ResMut<geo_scan::GeoScanState>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: Option<ResMut<panel::Panel>>,
    (dock, catalog): (DockMode, Option<Res<construction::Catalog>>),
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform), With<workbench::EditorCamera>>,
    buttons: Query<(&RegionButton, &Interaction), Changed<Interaction>>,
    all_interactions: Query<&Interaction, With<RegionButton>>,
    charts: Query<(&scope::Chart, &Interaction, &bevy::ui::RelativeCursorPosition)>,
    controls: Query<(&scope::Control, &Interaction), Changed<Interaction>>,
    scopes: Query<&Node, With<scope::Scope>>,
) {
    if !dock.battle_active(&scene, &edit) {
        state.cancel_tool();
        state.selected_region = None;
        geo.cancel_placing();
        return;
    }

    // Re-populate only on a valid terrain hit for this frame. A missing
    // camera, cursor outside the window or a UI capture hides the reticle.
    if geo.placing_beacon {
        geo.hover_xz = None;
    }
    let quarry_block = quarry_blocker(&scene.sim);
    if quarry_block.is_some() && state.active_tool {
        state.cancel_tool();
    }
    // Prune stale selected_region if it finished & auto-retired.
    if let Some(sel) = state.selected_region {
        if !scene.sim.mining_regions().iter().any(|r| r.id == sel && r.allied) {
            state.selected_region = None;
        }
    }

    // If another ground command or construction placement started, yield the cursor cleanly.
    if panel.as_ref().is_some_and(|p| {
        p.construction_kind.is_some()
            || p.ground_fire
            || p.ground_move
            || p.ground_patrol
            || p.electric_support_target
    }) || catalog.as_ref().is_some_and(|c| c.placing())
    {
        if state.active_tool {
            state.cancel_tool();
        }
        if geo.placing_beacon {
            geo.cancel_placing();
        }
    }

    if !dock.visible(&scene, &edit)
        || dock.pilot.as_ref().is_some_and(|p| p.consumed_escape)
    {
        // Do not commit a drag released while another mode owns the cursor.
        state.drag_anchor = None;
        state.drag_cursor = None;
        state.hover_xz = None;
        geo.hover_xz = None;
        if let Some(p) = panel.as_mut() {
            p.mining_region_toggle = false;
        }
        return;
    }

    // A hidden chart can still have an interaction from the previous frame.
    let scope_visible = scopes.iter().any(|root| root.display != Display::None);
    let scope_hot = scope_visible
        && (charts.iter().any(|(_, i, _)| *i != Interaction::None)
            || controls.iter().any(|(_, i)| *i != Interaction::None));
    if scope_hot && mouse.just_pressed(MouseButton::Left)
        && (charts.iter().any(|(_, i, _)| *i == Interaction::Pressed)
            || controls.iter().any(|(_, i)| *i == Interaction::Pressed))
    {
        // Preserve the held state for dragging across samples.
        mouse.clear_just_pressed(MouseButton::Left);
    }
    let ui_hot = scope_hot || all_interactions.iter().any(|i| *i != Interaction::None);
    if ui_hot {
        if let Some(p) = panel.as_mut() {
            p.blocked = true;
        }
    }
    if panel.as_ref().is_some_and(|p| p.mining_region_toggle) {
        if let Some(p) = panel.as_mut() {
            p.mining_region_toggle = false;
        }
        scene.notice = toggle_placement(
            Placement::Quarry, quarry_block, &mut state, &mut geo, panel.as_deref_mut(),
        );
    }

    // Handle UI button presses.
    for (&btn, &interaction) in &buttons {
        if interaction != Interaction::Pressed {
            continue;
        }
        mouse.clear_just_pressed(MouseButton::Left);
        match btn {
            RegionButton::ToggleTool => {
                scene.notice = toggle_placement(
                    Placement::Quarry, quarry_block, &mut state, &mut geo, panel.as_deref_mut(),
                );
            }
            RegionButton::ToggleBeacon => {
                scene.notice = toggle_placement(
                    Placement::Beacon, quarry_block, &mut state, &mut geo, panel.as_deref_mut(),
                );
            }
            RegionButton::SelectChip(idx) => {
                let target_reg = allied_regions(&scene.sim).get(idx).cloned().cloned();
                if let Some(r) = target_reg {
                    let already_selected =
                        !state.active_tool && state.selected_region == Some(r.id);
                    state.selected_region = Some(r.id);
                    state.cancel_tool();
                    geo.cancel_placing();
                    geo.selected_beacon = None;
                    if already_selected {
                        focus_camera_on_region(&mut edit, &mut scene, &r);
                    }
                }
            }
            RegionButton::FocusCamera => {
                if let Some(b) = geo.selected() {
                    focus_camera_on_xz(&mut edit, &mut scene, [b.pos[0], b.pos[2]]);
                } else if let Some(rid) = state.selected_region {
                    if let Some(r) = scene
                        .sim
                        .mining_regions()
                        .iter()
                        .find(|r| r.id == rid && r.allied)
                        .cloned()
                    {
                        focus_camera_on_region(&mut edit, &mut scene, &r);
                    }
                }
            }
            RegionButton::SetMode(mode) => {
                if state.active_tool || state.selected_region.is_none() {
                    if quarry_block.is_some() {
                        continue;
                    }
                    state.draft_mode = mode;
                } else if let Some(rid) = state.selected_region {
                    let _ = scene.sim.execute_command(Command::ConfigureMiningRegion {
                        id: rid,
                        mode: Some(mode),
                        delivery: None,
                        paused: None,
                        finish: false,
                    });
                }
            }
            RegionButton::CycleDelivery => {
                if state.active_tool || state.selected_region.is_none() {
                    let next = cycle_delivery_target(&scene.sim, state.draft_delivery);
                    state.draft_delivery = next;
                } else if let Some(rid) = state.selected_region {
                    let cur = scene
                        .sim
                        .mining_regions()
                        .iter()
                        .find(|r| r.id == rid)
                        .map_or(DeliveryTarget::Auto, |r| r.delivery);
                    let next = cycle_delivery_target(&scene.sim, cur);
                    let _ = scene.sim.execute_command(Command::ConfigureMiningRegion {
                        id: rid,
                        mode: None,
                        delivery: Some(next),
                        paused: None,
                        finish: false,
                    });
                }
            }
            RegionButton::SelectRegionCrawlers => {
                if let Some(rid) = state.selected_region {
                    let assigned = scene.sim.mining_region_assigned_crawlers(rid);
                    if !assigned.is_empty() {
                        let shift = keys.pressed(KeyCode::ShiftLeft)
                            || keys.pressed(KeyCode::ShiftRight);
                        edit.select_battle_group(&scene.sim, &assigned, shift);
                        scene.notice = format!(
                            "Выделены краулеры участка #{:02} ({})",
                            rid + 1,
                            assigned.len()
                        );
                    }
                }
            }
            RegionButton::AssignSelectedCrawlers => {
                if let Some(rid) = state.selected_region {
                    let sel_crawlers: Vec<usize> = edit
                        .battle_selected_ids(&scene.sim)
                        .into_iter()
                        .filter(|&id| {
                            scene.sim.units.get(id).is_some_and(|u| {
                                u.status.alive
                                    && u.kind == RangeUnitKind::Crawler
                                    && scene.sim.allied(id)
                            })
                        })
                        .collect();
                    let all_bound_here = !sel_crawlers.is_empty()
                        && sel_crawlers.iter().all(|&id| {
                            scene
                                .sim
                                .unit_mining_region(id)
                                .is_some_and(|b| b.region == rid)
                        });
                    let target_region = (!all_bound_here).then_some(rid);
                    let mut count = 0usize;
                    for id in sel_crawlers {
                        if scene
                            .sim
                            .execute_command(Command::AssignMiningRegion {
                                actor: id,
                                region: target_region,
                            })
                            .accepted()
                        {
                            count += 1;
                        }
                    }
                    scene.notice = if count > 0 {
                        if all_bound_here {
                            format!("Откреплено от участка #{:02} краулеров: {count}", rid + 1)
                        } else {
                            format!("За участком #{:02} закреплено краулеров: {count}", rid + 1)
                        }
                    } else {
                        "Выберите союзные краулеры для управления привязкой к участку".into()
                    };
                }
            }
            RegionButton::TogglePause => {
                if let Some(rid) = state.selected_region {
                    if let Some(cur) = scene
                        .sim
                        .mining_regions()
                        .iter()
                        .find(|r| r.id == rid)
                        .map(|r| r.paused)
                    {
                        let _ = scene.sim.execute_command(Command::ConfigureMiningRegion {
                            id: rid,
                            mode: None,
                            delivery: None,
                            paused: Some(!cur),
                            finish: false,
                        });
                    }
                }
            }
            RegionButton::FinishRegion => {
                if let Some(rid) = state.selected_region {
                    if scene
                        .sim
                        .execute_command(Command::ConfigureMiningRegion {
                            id: rid,
                            mode: None,
                            delivery: None,
                            paused: None,
                            finish: true,
                        })
                        .accepted()
                    {
                        scene.notice = format!(
                            "Участок #{:02}: доработка забоев и отправка неполного груза на склад",
                            rid + 1
                        );
                    }
                }
            }
            RegionButton::RemoveRegion => {
                if let Some(rid) = state.selected_region {
                    if scene
                        .sim
                        .execute_command(Command::RemoveMiningRegion { id: rid })
                        .accepted()
                    {
                        state.selected_region = None;
                        scene.notice = format!("Участок #{:02} снят", rid + 1);
                    }
                }
            }
            RegionButton::CreateQuarryFromBeacon => {
                if let Some(why) = quarry_block {
                    scene.notice = why.into();
                    continue;
                }
                if let Some(beacon) = geo.selected() {
                    let Some((min,max)) = geo_scan::recommended_quarry_rect(&scene.sim, beacon) else {
                        scene.notice = "Слишком мало места для карьера с учётом отступа от края".into();
                        continue;
                    };
                    let mode = state.draft_mode;
                    let delivery = state.draft_delivery;
                    if scene
                        .sim
                        .execute_command(Command::CreateMiningRegion {
                            min,
                            max,
                            mode,
                            delivery,
                        })
                        .accepted()
                    {
                        let new_id = scene
                            .sim
                            .mining_regions()
                            .iter()
                            .filter(|r| r.allied)
                            .map(|r| r.id)
                            .max();
                        state.selected_region = new_id;
                        geo.selected_beacon = None;
                        let id_num = new_id.map_or(1, |id| id + 1);
                        scene.notice = format!("Участок #{id_num:02} заложен по рекомендации зонда");
                    } else {
                        scene.notice =
                            "Проверьте запас породы, разгрузку и лимит участков"
                                .into();
                    }
                }
            }
            RegionButton::UpgradeBeaconT2 => {
                if let Some(sel) = geo.selected_beacon {
                    if let Some(b) = geo.beacons.iter_mut().find(|b| b.id == sel) {
                        if b.start_t2_calibration() {
                            scene.notice = format!(
                                "Сейсмомаяк #{:02} · калибровка Т2 ({:.1} с) · радиус {} м и оценка запасов",
                                sel + 1,
                                geo_scan::T2_CALIBRATE_S,
                                geo_scan::T2_RADIUS_CELLS / 10
                            );
                        } else if !b.is_calibrating() && !b.is_calibrated_t2() {
                            scene.notice = "Маяк скоро отключится. Для Т2 установите новый зонд [H].".into();
                        }
                    }
                }
            }
            RegionButton::PulseBeacon => {
                if let Some(sel) = geo.selected_beacon {
                    if let Some(b) = geo.beacons.iter_mut().find(|b| b.id == sel) {
                        b.retrigger_pulse();
                        scene.notice = format!("Сейсмомаяк #{:02}: повторный импульс", sel + 1);
                    }
                }
            }
            RegionButton::RemoveBeacon => {
                if let Some(sel) = geo.selected_beacon {
                    geo.pending_remove = Some(sel);
                    scene.notice = format!("Сейсмомаяк #{:02} снят", sel + 1);
                }
            }
            RegionButton::ShowProfile | RegionButton::ShowBeacon => {
                state.beacon_card = btn == RegionButton::ShowBeacon;
                return;
            }
            RegionButton::CloseCard | RegionButton::CloseProfile => {
                if state.active_tool {
                    state.cancel_tool();
                } else if geo.placing_beacon {
                    geo.cancel_placing();
                } else if geo.selected_beacon.is_some() {
                    geo.selected_beacon = None;
                } else {
                    state.selected_region = None;
                }
                return;
            }
        }
    }

    // Keyboard shortcuts: `[G]` toggles quarry tool, `[H]` arms seismic geo-beacon,
    // `[Tab]` flips mode while active, `[Esc]` cancels active tool.
    let shortcuts = !dock.overrides.as_ref().is_some_and(|o| o.editing.is_some())
        && !catalog.as_ref().is_some_and(|c| c.placing())
        && !keys.pressed(KeyCode::ControlLeft)
        && !keys.pressed(KeyCode::ControlRight)
        && !keys.pressed(KeyCode::AltLeft)
        && !keys.pressed(KeyCode::AltRight);
    if shortcuts {
        for (key, tool) in [(KeyCode::KeyG, Placement::Quarry), (KeyCode::KeyH, Placement::Beacon)] {
            if keys.just_pressed(key) {
                scene.notice = toggle_placement(tool, quarry_block, &mut state, &mut geo, panel.as_deref_mut());
                keys.clear_just_pressed(key);
            }
        }
    }
    let inspecting = !state.active_tool && !geo.placing_beacon && geo.selected().is_some();
    let single = inspecting
        && state.compact_beacon == geo.selected_beacon.map(|id| (scene.generation, id));
    if inspecting {
        if single && scope_visible && shortcuts && keys.just_pressed(KeyCode::Backspace) {
            keys.clear_just_pressed(KeyCode::Backspace);
            state.beacon_card = true;
            return;
        }
        if scope_visible {
            scope::input(&mut geo, &mut keys, shortcuts, &charts, &controls);
        } else if single && shortcuts && scope::step_depth(&mut geo, &mut keys) {
            // Hidden chart interactions must not override the new keyboard cut.
            state.beacon_card = false;
        }
    }
    let mode_card = state.active_tool
        || (quarry_block.is_none() && inspecting && (!single || state.beacon_card));
    if shortcuts && mode_card && !geo.placing_beacon && keys.just_pressed(KeyCode::Tab) {
        state.draft_mode = match state.draft_mode {
            MiningMode::Quarry => MiningMode::OreOnly,
            MiningMode::OreOnly => MiningMode::Quarry,
        };
        keys.clear_just_pressed(KeyCode::Tab);
    }
    if state.active_tool && keys.just_pressed(KeyCode::Escape) {
        state.cancel_tool();
        scene.notice = "Разметка участка отменена".into();
        keys.clear_just_pressed(KeyCode::Escape);
        return;
    }
    if geo.placing_beacon && keys.just_pressed(KeyCode::Escape) {
        geo.cancel_placing();
        scene.notice = "Сброс сейсмомаяка отменён".into();
        keys.clear_just_pressed(KeyCode::Escape);
        return;
    }

    let blocked = ui_hot || panel.as_ref().is_some_and(|p| p.blocked);
    let Ok(window) = windows.single() else {
        return;
    };
    let Ok((camera, gt)) = cameras.single() else {
        return;
    };
    let ray_hit = window
        .cursor_position()
        .and_then(|c| camera.viewport_to_world(gt, c).ok())
        .and_then(|ray| workbench::pick(&scene.sim, ray));

    // Mode A0: Deployable Seismic Geo-Beacon targeting (`[H] ГЕОЗОНД`).
    if geo.placing_beacon {
        if let Some((hit, _)) = ray_hit.filter(|_| !blocked) {
            let xz = geo_scan::beacon_center(scene.sim.size(), [hit[0], hit[2]]);
            geo.hover_xz = Some(xz);
            if mouse.just_pressed(MouseButton::Left) {
                mouse.clear_just_pressed(MouseButton::Left);
                if geo.can_deploy() {
                    geo.pending_deploy = Some(xz);
                    geo.cancel_placing();
                    state.selected_region = None;
                    scene.notice = format!(
                        "Сейсмомаяк установлен · радиус {} м",
                        geo_scan::T1_RADIUS_CELLS / 10
                    );
                } else {
                    scene.notice = format!(
                        "Геозонд на перезарядке ({:.1} с)",
                        geo.cooldown_s
                    );
                }
            }
        }
        if !blocked && mouse.just_pressed(MouseButton::Right) {
            geo.cancel_placing();
            mouse.clear_just_pressed(MouseButton::Right);
            scene.notice = "Сброс сейсмомаяка отменён".into();
        }
        return;
    }

    // Mode A: Active Mining Region placement tool (`active_tool == true`).
    if state.active_tool {
        if let Some((hit, _)) = ray_hit {
            let xz = [hit[0], hit[2]];
            state.hover_xz = Some(xz);
            if !blocked && mouse.just_pressed(MouseButton::Left) {
                state.drag_anchor = Some(xz);
                state.drag_cursor = Some(xz);
                mouse.clear_just_pressed(MouseButton::Left);
            }
            if state.drag_anchor.is_some() && mouse.pressed(MouseButton::Left) {
                state.drag_cursor = Some(xz);
            }
        }
        if state.drag_anchor.is_some() && mouse.just_released(MouseButton::Left) {
            let anchor = state.drag_anchor.take().unwrap();
            let end = state.drag_cursor.take().or(state.hover_xz).unwrap_or(anchor);
            mouse.clear_just_released(MouseButton::Left);
            if blocked {
                return;
            }
            let bounds = Draft::from_sim(&scene.sim);
            let (min, max) = bounds.drag(anchor, end);
            if !bounds.valid((min, max)) {
                scene.notice = format!(
                    "Каждая сторона участка должна быть от {:.1} до {:.1} м",
                    bounds.min as f32 * 0.1, bounds.max as f32 * 0.1,
                );
            } else {
                let delivery = state.draft_delivery;
                let mode = state.draft_mode;
                let outcome = scene.sim.execute_command(Command::CreateMiningRegion {
                    min,
                    max,
                    mode,
                    delivery,
                });
                if outcome.accepted() {
                    let new_id = scene
                        .sim
                        .mining_regions()
                        .iter()
                        .filter(|r| r.allied)
                        .map(|r| r.id)
                        .max();
                    state.selected_region = new_id;
                    let shift =
                        keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
                    if !shift {
                        state.active_tool = false;
                    }
                    // Auto-pin any currently selected friendly Crawlers to the newly created region!
                    let mut pinned = 0usize;
                    if let Some(rid) = new_id {
                        for cid in edit.battle_selected_ids(&scene.sim) {
                            if scene.sim.units.get(cid).is_some_and(|u| {
                                u.status.alive
                                    && u.kind == RangeUnitKind::Crawler
                                    && scene.sim.allied(cid)
                            }) && scene
                                .sim
                                .execute_command(Command::AssignMiningRegion {
                                    actor: cid,
                                    region: Some(rid),
                                })
                                .accepted()
                            {
                                pinned += 1;
                            }
                        }
                    }
                    let id_num = new_id.map_or(1, |id| id + 1);
                    scene.notice = if pinned > 0 {
                        format!(
                            "Участок добычи #{id_num:02} создан · закреплено краулеров: {pinned}"
                        )
                    } else {
                        format!(
                            "Участок добычи #{id_num:02} создан · свободные краулеры подключатся автоматически"
                        )
                    };
                } else {
                    scene.notice =
                        "Не удалось создать участок: проверьте границы карты и лимит участков"
                            .into();
                }
            }
        }
        if !blocked && mouse.just_pressed(MouseButton::Right) {
            state.cancel_tool();
            mouse.clear_just_pressed(MouseButton::Right);
            scene.notice = "Разметка участка отменена".into();
        }
        return;
    }

    // Mode B: Normal battlefield clicks on existing MiningRegions:
    // - RMB inside an allied MiningRegion with selected Crawlers pins them to that region.
    // - LMB click on bare ground inside an allied MiningRegion selects it in the inspector.
    if blocked {
        return;
    }
    let Some((hit, selection)) = ray_hit else {
        return;
    };
    let hit_xz = [hit[0], hit[2]];
    if mouse.just_pressed(MouseButton::Left) && selection.is_none() {
        if let Some(bid) = geo_scan::pick_beacon_xz(&geo, hit_xz) {
            geo.selected_beacon = Some(bid);
            state.selected_region = None;
            mouse.clear_just_pressed(MouseButton::Left);
            return;
        }
    }
    let hit_region = scene
        .sim
        .mining_regions()
        .iter()
        .find(|r| r.allied && !r.finishing && r.contains_xz(hit_xz))
        .map(|r| r.id);

    if let Some(rid) = hit_region {
        let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
        let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
        let building = panel.as_ref().and_then(|p| p.construction_kind);
        if mouse.just_pressed(MouseButton::Right)
            && !ctrl
            && !shift
            && building.is_none()
            && selection.is_none()
            && scene.sim.construction_site_at(hit).is_none()
        {
            let ids = edit.battle_selected_ids(&scene.sim);
            let crawlers: Vec<usize> = ids
                .iter()
                .copied()
                .filter(|&id| {
                    scene.sim.units.get(id).is_some_and(|u| {
                        u.status.alive && u.kind == RangeUnitKind::Crawler && scene.sim.allied(id)
                    })
                })
                .collect();
            if !crawlers.is_empty() && crawlers.len() == ids.len() {
                let mut pinned = 0usize;
                for cid in crawlers {
                    if scene
                        .sim
                        .execute_command(Command::AssignMiningRegion {
                            actor: cid,
                            region: Some(rid),
                        })
                        .accepted()
                    {
                        pinned += 1;
                    }
                }
                if pinned > 0 {
                    state.selected_region = Some(rid);
                    scene.notice = format!(
                        "Краулеры направлены на разработку участка #{:02} ({pinned})",
                        rid + 1
                    );
                    mouse.clear_just_pressed(MouseButton::Right);
                    return;
                }
            }
        }
        if mouse.just_pressed(MouseButton::Left) && selection.is_none() {
            state.selected_region = Some(rid);
            geo.selected_beacon = None;
        }
    } else if let Some(sel_rid) = state.selected_region.filter(|_| {
        mouse.just_pressed(MouseButton::Right)
            && !keys.pressed(KeyCode::ControlLeft)
            && !keys.pressed(KeyCode::ControlRight)
            && !keys.pressed(KeyCode::ShiftLeft)
            && !keys.pressed(KeyCode::ShiftRight)
            && panel.as_ref().and_then(|p| p.construction_kind).is_none()
            && edit.battle_selected_ids(&scene.sim).is_empty()
    }) {
        // Direct RMB on an allied RawHopper pad or allied Greben/Base dock binds DeliveryTarget!
        let hopper_hit = scene
            .sim
            .raw_hoppers()
            .iter()
            .find(|h| {
                h.alive
                    && h.allied
                    && (hit_xz[0] - h.pos[0]).abs() <= 32
                    && (hit_xz[1] - h.pos[2]).abs() <= 32
            })
            .map(|h| DeliveryTarget::Hopper(h.id));
        let dock_hit = match selection {
            Some(workbench::Selection::Unit(uid)) => scene
                .sim
                .mining()
                .filter(|m| {
                    scene.sim.units.get(uid).is_some_and(|u| {
                        u.status.alive
                            && scene.sim.allied(uid)
                            && !scene.sim.unit_under_construction(uid)
                            && m.data().store(u.kind) > 0
                            && !matches!(
                                u.kind,
                                RangeUnitKind::KilFactoryT1
                                    | RangeUnitKind::KilFactoryT2
                                    | RangeUnitKind::KilFactoryT3
                                    | RangeUnitKind::KilFactoryT4
                            )
                    })
                })
                .map(|_| DeliveryTarget::Dock(uid as u16)),
            _ => None,
        };
        if let Some(next_del) = hopper_hit.or(dock_hit) {
            if scene
                .sim
                .execute_command(Command::ConfigureMiningRegion {
                    id: sel_rid,
                    mode: None,
                    delivery: Some(next_del),
                    paused: None,
                    finish: false,
                })
                .accepted()
            {
                let label = format_delivery_target(&scene.sim, next_del);
                scene.notice = format!("Участок #{:02} · {label}", sel_rid + 1);
                mouse.clear_just_pressed(MouseButton::Right);
                return;
            }
        }
    } else if mouse.just_pressed(MouseButton::Left) && selection.is_some() {
        // Selecting a unit focuses unit inspection unless user clicks a region chip.
        state.selected_region = None;
        geo.selected_beacon = None;
    }
}

fn terrain_y(sim: &BlastRange, x: i32, z: i32) -> f32 {
    let cx = x.clamp(1, sim.size()[0] as i32 - 2);
    let cz = z.clamp(1, sim.size()[2] as i32 - 2);
    sim_core::blast::motion::floor(&sim.world, cx, cz) as f32 + 0.8
}

fn draw_terrain_rect(
    giz: &mut Gizmos,
    sim: &BlastRange,
    min: [i32; 2],
    max: [i32; 2],
    color: Color,
    corner_color: Color,
    step_ticks: Option<i32>,
) {
    let segs_x = ((max[0] - min[0]) / 24).clamp(2, 32);
    let segs_z = ((max[1] - min[1]) / 24).clamp(2, 32);
    for z_edge in [min[1], max[1]] {
        let mut prev = None;
        for i in 0..=segs_x {
            let x = min[0] + (max[0] - min[0]) * i / segs_x;
            let p = Vec3::new(x as f32, terrain_y(sim, x, z_edge), z_edge as f32);
            if let Some(a) = prev {
                giz.line(a, p, color);
            }
            prev = Some(p);
        }
    }
    for x_edge in [min[0], max[0]] {
        let mut prev = None;
        for i in 0..=segs_z {
            let z = min[1] + (max[1] - min[1]) * i / segs_z;
            let p = Vec3::new(x_edge as f32, terrain_y(sim, x_edge, z), z as f32);
            if let Some(a) = prev {
                giz.line(a, p, color);
            }
            prev = Some(p);
        }
    }

    // Crisp optical corner L-brackets + short vertical survey stakes.
    let arm = ((max[0] - min[0]).min(max[1] - min[1]) as f32 * 0.18).clamp(4.0, 22.0);
    for &(cx, sx) in &[(min[0], 1.0_f32), (max[0], -1.0_f32)] {
        for &(cz, sz) in &[(min[1], 1.0_f32), (max[1], -1.0_f32)] {
            let y = terrain_y(sim, cx, cz) + 0.35;
            let corner = Vec3::new(cx as f32, y, cz as f32);
            giz.line(corner, corner + Vec3::new(sx * arm, 0.0, 0.0), corner_color);
            giz.line(corner, corner + Vec3::new(0.0, 0.0, sz * arm), corner_color);
            giz.line(corner, corner + Vec3::Y * 7.0, corner_color);
        }
    }

    // Optional quarry grid subdivisions along the perimeter when dragging/inspecting.
    if let Some(step) = step_ticks.filter(|&s| s >= 12) {
        let tick_c = color.with_alpha(0.32);
        let mut x = min[0] + step;
        let mut count = 0;
        while x < max[0] && count < 48 {
            for &(ze, dir) in &[(min[1], 1.0_f32), (max[1], -1.0_f32)] {
                let y = terrain_y(sim, x, ze);
                let a = Vec3::new(x as f32, y, ze as f32);
                giz.line(a, a + Vec3::new(0.0, 0.0, dir * 4.5), tick_c);
            }
            x += step;
            count += 1;
        }
        let mut z = min[1] + step;
        count = 0;
        while z < max[1] && count < 48 {
            for &(xe, dir) in &[(min[0], 1.0_f32), (max[0], -1.0_f32)] {
                let y = terrain_y(sim, xe, z);
                let a = Vec3::new(xe as f32, y, z as f32);
                giz.line(a, a + Vec3::new(dir * 4.5, 0.0, 0.0), tick_c);
            }
            z += step;
            count += 1;
        }
    }
}

fn delivery_world_point(sim: &BlastRange, region: &MiningRegion) -> Option<Vec3> {
    match region.delivery {
        DeliveryTarget::Hopper(hid) => sim
            .raw_hoppers()
            .iter()
            .find(|h| h.id == hid && h.alive)
            .map(|h| Vec3::new(h.pos[0] as f32, h.pos[1] as f32 + 3.0, h.pos[2] as f32)),
        DeliveryTarget::Dock(slot) => sim.units.get(usize::from(slot)).filter(|u| u.status.alive).map(|u| {
            let p = u.motion.pos.map(fx::Fx::to_int_trunc);
            Vec3::new(p[0] as f32, p[1] as f32 + 4.0, p[2] as f32)
        }),
        DeliveryTarget::Auto => None,
    }
}

fn draw_terrain_perimeter(
    giz: &mut Gizmos,
    sim: &BlastRange,
    min: [i32; 2],
    max: [i32; 2],
    y_bias: f32,
    color: Color,
) {
    let segs_x = ((max[0] - min[0]) / 24).clamp(2, 32);
    let segs_z = ((max[1] - min[1]) / 24).clamp(2, 32);
    for z_edge in [min[1], max[1]] {
        let mut prev = None;
        for i in 0..=segs_x {
            let x = min[0] + (max[0] - min[0]) * i / segs_x;
            let p = Vec3::new(x as f32, terrain_y(sim, x, z_edge) + y_bias, z_edge as f32);
            if let Some(a) = prev {
                giz.line(a, p, color);
            }
            prev = Some(p);
        }
    }
    for x_edge in [min[0], max[0]] {
        let mut prev = None;
        for i in 0..=segs_z {
            let z = min[1] + (max[1] - min[1]) * i / segs_z;
            let p = Vec3::new(x_edge as f32, terrain_y(sim, x_edge, z) + y_bias, z as f32);
            if let Some(a) = prev {
                giz.line(a, p, color);
            }
            prev = Some(p);
        }
    }
}

fn draw_dashed_line(giz: &mut Gizmos, a: Vec3, b: Vec3, segments: usize, color: Color) {
    let segs = segments.max(2);
    for s in (0..segs).step_by(2) {
        let p0 = a.lerp(b, s as f32 / segs as f32);
        let p1 = a.lerp(b, (s + 1).min(segs) as f32 / segs as f32);
        giz.line(p0, p1, color);
    }
}

fn draw_diamond_xz(giz: &mut Gizmos, c: Vec3, radius: f32, color: Color) {
    let n = c + Vec3::new(0.0, 0.0, -radius);
    let e = c + Vec3::new(radius, 0.0, 0.0);
    let s = c + Vec3::new(0.0, 0.0, radius);
    let w = c + Vec3::new(-radius, 0.0, 0.0);
    giz.line(n, e, color);
    giz.line(e, s, color);
    giz.line(s, w, color);
    giz.line(w, n, color);
}

fn draw_world_gizmos(
    guides: Option<Res<CaptureGuides>>,
    state: Res<ToolState>,
    scene: Res<Scene>,
    lab: Option<Res<laboratory::Laboratory>>,
    time: Option<Res<Time>>,
    mut gizmos: Gizmos,
) {
    if lab.as_ref().is_some_and(|l| l.active()) || !scene.sim.battle_mode() {
        return;
    }
    let cell_step = scene
        .sim
        .mining()
        .map_or(28, |m| m.data().regions_config().cell_step);
    let scan_pulse = time.as_ref().map_or(0.5, |t| (t.elapsed_secs() * 2.4).sin() * 0.5 + 0.5);

    // 1. Draw all active allied MiningRegions.
    // The hopper apron and mounted gauge below belong to the site itself.
    let show_guides = state.active_tool || CaptureGuides::inspections_visible(guides);
    for r in scene.sim.mining_regions().iter().filter(|r| show_guides && r.allied) {
        let is_sel = state.selected_region == Some(r.id);
        let (line_c, corner_c) = if r.finishing {
            (theme::AMBER.with_alpha(0.72), theme::AMBER)
        } else if r.paused {
            (theme::MUTED.with_alpha(0.42), theme::MUTED.with_alpha(0.75))
        } else if is_sel {
            (theme::CYAN.with_alpha(0.88), Color::WHITE)
        } else {
            (theme::CYAN.with_alpha(0.48), theme::CYAN.with_alpha(0.88))
        };
        draw_terrain_rect(
            &mut gizmos,
            &scene.sim,
            r.min,
            r.max,
            line_c,
            corner_c,
            is_sel.then_some(cell_step),
        );
        if is_sel && (r.max[0] - r.min[0]) >= 20 && (r.max[1] - r.min[1]) >= 20 {
            draw_terrain_perimeter(
                &mut gizmos,
                &scene.sim,
                [r.min[0] + 3, r.min[1] + 3],
                [r.max[0] - 3, r.max[1] - 3],
                0.05,
                line_c.with_alpha(0.28),
            );
        }

        // Surface-visible quarry bench markers only on corners already excavated near `bench_floor_y`
        // (avoids X-ray wireframe lines slicing through uncut rock or Crawlers).
        if r.mode == MiningMode::Quarry && is_sel {
            let by = r.bench_floor_y as f32 + 0.35;
            let bc = theme::CYAN.with_alpha(0.42);
            let arm = ((r.max[0] - r.min[0]).min(r.max[1] - r.min[1]) as f32 * 0.12).clamp(6.0, 14.0);
            for &(cx, sx) in &[(r.min[0], 1.0_f32), (r.max[0], -1.0_f32)] {
                for &(cz, sz) in &[(r.min[1], 1.0_f32), (r.max[1], -1.0_f32)] {
                    let top_y = terrain_y(&scene.sim, cx, cz);
                    if top_y <= by + 4.0 {
                        let floor_pt = Vec3::new(cx as f32, top_y + 0.15, cz as f32);
                        gizmos.line(floor_pt, floor_pt + Vec3::new(sx * arm, 0.0, 0.0), bc);
                        gizmos.line(floor_pt, floor_pt + Vec3::new(0.0, 0.0, sz * arm), bc);
                    }
                }
            }
        }

        // Draw geotechnical two-lane haul ramp guide rails + multi-chevron entry for wide open-pit quarries.
        if let Some((side, mid, hw)) = scene.sim.mining_region_haul_ramp(r) {
            let rail_c = theme::CYAN.with_alpha(if is_sel { 0.68 } else { 0.38 });
            let drop_needed = (r.initial_top_y - r.bench_floor_y).max(8);
            draw_haul_ramp_gizmo(
                &mut gizmos,
                &scene.sim,
                r.min,
                r.max,
                drop_needed,
                side,
                mid,
                hw,
                rail_c,
                corner_c,
            );
        }

        // Highlight active Crawler bore targets (`bind.cell`) with concentric double diamonds + drill plumb.
        if is_sel {
            for cid in scene.sim.mining_region_assigned_crawlers(r.id) {
                if let Some([cx, cz]) = scene.sim.unit_mining_region(cid).and_then(|b| b.cell) {
                    let y = terrain_y(&scene.sim, cx, cz) + 0.35;
                    let c = Vec3::new(cx as f32, y, cz as f32);
                    draw_diamond_xz(&mut gizmos, c, 5.5, theme::CYAN.with_alpha(0.82));
                    draw_diamond_xz(&mut gizmos, c + Vec3::Y * 0.15, 2.8, Color::WHITE.with_alpha(0.85));
                    gizmos.line(c, c + Vec3::Y * 4.5, theme::CYAN.with_alpha(0.70));
                    if let Some(u) = scene.sim.units.get(cid) {
                        let up = u.motion.pos.map(fx::Fx::to_int_trunc);
                        let ua = Vec3::new(up[0] as f32, up[1] as f32 + 4.0, up[2] as f32);
                        draw_dashed_line(&mut gizmos, ua, c + Vec3::Y * 4.5, 8, theme::CYAN.with_alpha(0.36));
                    }
                }
            }
        }

        // Delivery tether to explicit Hopper or Dock.
        if is_sel || state.active_tool {
            if let Some(dst) = delivery_world_point(&scene.sim, r) {
                let c = r.center();
                let src = Vec3::new(c[0] as f32, terrain_y(&scene.sim, c[0], c[1]) + 2.5, c[1] as f32);
                draw_dashed_line(&mut gizmos, src, dst, 14, theme::CYAN.with_alpha(0.55));
            }
        }
    }

    // 2. Draw registered RawHoppers (`Бункер-погрузчик`) with grounded industrial apron,
    // low corner safety bollards, intake grate, rim-anchored 3-segment gauge (`1/2/3` loads),
    // and dashed rail-corridor preview to `linked_dock`.
    for h in scene.sim.raw_hoppers().iter().filter(|h| h.alive && h.allied) {
        let p = [h.pos[0] - 24, h.pos[2] - 24];
        let q = [h.pos[0] + 24, h.pos[2] + 24];
        draw_terrain_perimeter(&mut gizmos, &scene.sim, p, q, 0.15, theme::AMBER.with_alpha(0.78));
        draw_terrain_perimeter(
            &mut gizmos,
            &scene.sim,
            [p[0] + 3, p[1] + 3],
            [q[0] - 3, q[1] - 3],
            0.12,
            theme::AMBER.with_alpha(0.30),
        );

        // Grounded heavy corner L-brackets + low `0.4 m` safety bollards (no tall floating legs).
        let bollard_c = theme::AMBER;
        for &(cx, sx) in &[(p[0], 1.0_f32), (q[0], -1.0_f32)] {
            for &(cz, sz) in &[(p[1], 1.0_f32), (q[1], -1.0_f32)] {
                let y0 = terrain_y(&scene.sim, cx, cz) + 0.25;
                let base = Vec3::new(cx as f32, y0, cz as f32);
                gizmos.line(base, base + Vec3::new(sx * 7.5, 0.0, 0.0), bollard_c);
                gizmos.line(base, base + Vec3::new(0.0, 0.0, sz * 7.5), bollard_c);
                gizmos.line(base, base + Vec3::Y * 4.2, bollard_c);
            }
        }

        // Inner loading chute square (`2.6 x 2.6 m`) + industrial intake grate crossbars.
        let inner_p = [h.pos[0] - 13, h.pos[2] - 13];
        let inner_q = [h.pos[0] + 13, h.pos[2] + 13];
        draw_terrain_perimeter(
            &mut gizmos,
            &scene.sim,
            inner_p,
            inner_q,
            0.22,
            theme::AMBER.with_alpha(0.62),
        );
        let gy_c = terrain_y(&scene.sim, h.pos[0], h.pos[2]) + 0.30;
        let g00 = Vec3::new(inner_p[0] as f32, gy_c, inner_p[1] as f32);
        let g10 = Vec3::new(inner_q[0] as f32, gy_c, inner_p[1] as f32);
        let g11 = Vec3::new(inner_q[0] as f32, gy_c, inner_q[1] as f32);
        let g01 = Vec3::new(inner_p[0] as f32, gy_c, inner_q[1] as f32);
        let grate_c = theme::AMBER.with_alpha(0.36);
        gizmos.line(g00, g11, grate_c);
        gizmos.line(g10, g01, grate_c);
        gizmos.line(
            Vec3::new(h.pos[0] as f32, gy_c, inner_p[1] as f32),
            Vec3::new(h.pos[0] as f32, gy_c, inner_q[1] as f32),
            theme::AMBER.with_alpha(0.28),
        );
        gizmos.line(
            Vec3::new(inner_p[0] as f32, gy_c, h.pos[2] as f32),
            Vec3::new(inner_q[0] as f32, gy_c, h.pos[2] as f32),
            theme::AMBER.with_alpha(0.28),
        );

        // Rim-anchored 3-segment optical buffer fill gauge (`1/3`, `2/3`, `3/3` crawler loads)
        // mounted on two short posts along the back edge (`z = p[1]`) so it stays grounded.
        if let Some((held, cap)) = scene.sim.raw_hopper_fill(h.id).filter(|&(_, c)| c > 0) {
            let ratio = (held as f32 / cap as f32).clamp(0.0, 1.0);
            let gz = p[1] as f32;
            let ground_y = terrain_y(&scene.sim, h.pos[0], p[1]) + 0.25;
            let gy = ground_y + 5.2;
            let x0 = (h.pos[0] - 21) as f32;
            let x1 = (h.pos[0] + 21) as f32;
            let frame_c = theme::AMBER.with_alpha(0.68);
            let post_c = theme::AMBER.with_alpha(0.48);
            let tick_c = theme::AMBER.with_alpha(0.55);
            // Vertical anchor posts linking gauge frame to apron rim.
            gizmos.line(Vec3::new(x0, ground_y, gz), Vec3::new(x0, gy + 2.6, gz), post_c);
            gizmos.line(Vec3::new(x1, ground_y, gz), Vec3::new(x1, gy + 2.6, gz), post_c);
            // Gauge rails & 1/3, 2/3 segment dividers.
            gizmos.line(Vec3::new(x0, gy, gz), Vec3::new(x1, gy, gz), frame_c);
            gizmos.line(Vec3::new(x0, gy + 2.4, gz), Vec3::new(x1, gy + 2.4, gz), frame_c);
            for seg in 1..=2 {
                let xt = x0 + (x1 - x0) * (seg as f32 / 3.0);
                gizmos.line(Vec3::new(xt, gy, gz), Vec3::new(xt, gy + 2.4, gz), tick_c);
            }
            if ratio > 0.005 {
                let fill_c = if ratio >= 0.75 {
                    theme::AMBER
                } else {
                    theme::CYAN
                };
                let xf = x0 + (x1 - x0) * ratio;
                gizmos.line(Vec3::new(x0 + 0.4, gy + 0.65, gz), Vec3::new(xf, gy + 0.65, gz), fill_c);
                gizmos.line(Vec3::new(x0 + 0.4, gy + 1.20, gz), Vec3::new(xf, gy + 1.20, gz), fill_c);
                gizmos.line(Vec3::new(x0 + 0.4, gy + 1.75, gz), Vec3::new(xf, gy + 1.75, gz), fill_c);
                gizmos.line(Vec3::new(xf, gy - 0.2, gz), Vec3::new(xf, gy + 2.6, gz), Color::WHITE);
            }
        }

        // Subtle dashed amber quarry-train rail corridor preview to linked storage dock.
        if let Some(dock_slot) = h.linked_dock.filter(|_| show_guides) {
            if let Some(u) = scene.sim.units.get(usize::from(dock_slot)).filter(|u| u.status.alive) {
                let dp = u.motion.pos.map(fx::Fx::to_int_trunc);
                let src = Vec3::new(h.pos[0] as f32, terrain_y(&scene.sim, h.pos[0], h.pos[2]) + 1.5, h.pos[2] as f32);
                let dst = Vec3::new(dp[0] as f32, dp[1] as f32 + 2.5, dp[2] as f32);
                draw_dashed_line(&mut gizmos, src, dst, 16, theme::AMBER.with_alpha(0.42));
            }
        }
    }

    // 3. Draw live drag/probe rectangle, 3D subsurface borehole markers, and live 1:6 auto-ramp preview.
    if state.active_tool {
        if let Some((min, max)) = state.active_draft_rect(Draft::from_sim(&scene.sim)) {
            let valid = Draft::from_sim(&scene.sim).valid((min,max));
            let (lc, cc) = if valid {
                (theme::CYAN.with_alpha(0.92), Color::WHITE)
            } else {
                (theme::AMBER.with_alpha(0.75), theme::AMBER)
            };
            draw_terrain_rect(
                &mut gizmos,
                &scene.sim,
                min,
                max,
                lc,
                cc,
                Some(cell_step),
            );

            // Live 1:6 haul-ramp preview while dragging a wide Quarry (`> 24 x 24 m`).
            if valid {
                if let Some((side, mid, hw)) = scene.sim.mining_region_haul_ramp_preview(
                    true,
                    min,
                    max,
                    state.draft_mode,
                    state.draft_delivery,
                ) {
                    draw_haul_ramp_gizmo(
                        &mut gizmos,
                        &scene.sim,
                        min,
                        max,
                        32,
                        side,
                        mid,
                        hw,
                        theme::CYAN.with_alpha(0.68),
                        Color::WHITE,
                    );
                }
            }

            // Sweeping optical ground scanline bar gliding across the `[G]` draft footprint.
            let sweep_u = time.as_ref().map_or(0.5, |t| (t.elapsed_secs() * 0.65).fract());
            let scan_z = min[1] + ((max[1] - min[1]) as f32 * sweep_u) as i32;
            let segs = ((max[0] - min[0]) / 20).clamp(4, 24);
            let mut prev_scan = None;
            for i in 0..=segs {
                let x = min[0] + (max[0] - min[0]) * i / segs;
                let p = Vec3::new(x as f32, terrain_y(&scene.sim, x, scan_z) + 0.35, scan_z as f32);
                if let Some(a) = prev_scan {
                    gizmos.line(a, p, Color::WHITE.with_alpha(0.65));
                }
                prev_scan = Some(p);
            }

            // 3D subsurface ore-seam borehole stakes (`<= 7 x 7` sample grid inside `[min..max]`)
            // with terrain-hugging diamond ground collars and subtle scanner pulse.
            let span_x = (max[0] - min[0]).max(1);
            let span_z = (max[1] - min[1]).max(1);
            let nx = (span_x / 32).clamp(2, 7);
            let nz = (span_z / 32).clamp(2, 7);
            for gz in 0..nz {
                let sz = min[1] + span_z * (2 * gz + 1) / (2 * nz);
                for gx in 0..nx {
                    let sx = min[0] + span_x * (2 * gx + 1) / (2 * nx);
                    if let Some((mat, ore_vox, _)) = scene.sim.column_dominant_ore(sx, sz) {
                        let base_c = match mat {
                            17 => STRATUM_COLORS[0], // Ferrite seam / placer
                            18 => STRATUM_COLORS[1], // Rich deep vein
                            _ => STRATUM_COLORS[2],  // Energy seam
                        };
                        let stake_c = base_c.with_alpha(0.88);
                        let collar_c = base_c.with_alpha(0.58);
                        let y0 = terrain_y(&scene.sim, sx, sz) + 0.25;
                        let h = 3.4 + (ore_vox.min(36) as f32) * 0.24 + scan_pulse * 0.7;
                        let base = Vec3::new(sx as f32, y0, sz as f32);
                        let top = base + Vec3::Y * h;
                        draw_diamond_xz(&mut gizmos, base, 3.2, collar_c);
                        gizmos.line(base, top, stake_c);
                        gizmos.line(top + Vec3::new(-2.4, 0.0, 0.0), top + Vec3::new(2.4, 0.0, 0.0), stake_c);
                        gizmos.line(top + Vec3::new(0.0, 0.0, -2.4), top + Vec3::new(0.0, 0.0, 2.4), stake_c);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_haul_ramp_gizmo(
    gizmos: &mut Gizmos,
    sim: &BlastRange,
    min: [i32; 2],
    max: [i32; 2],
    drop_needed: i32,
    side: u8,
    mid: i32,
    hw: i32,
    rail_c: Color,
    chevron_c: Color,
) {
    let span = if side <= 1 {
        max[0] - min[0]
    } else {
        max[1] - min[1]
    };
    let run = (28 + drop_needed.max(8) * 6).min(span - 16).max(56);
    let ((r0a, r0b), (r1a, r1b), (rm_a, rm_b), dir_in, perp) = match side {
        0 => {
            let z0 = (mid - hw).max(min[1] + 4);
            let z1 = (mid + hw).min(max[1] - 4);
            let xr = max[0];
            let xi = max[0] - run;
            (([xr, z0], [xi, z0]), ([xr, z1], [xi, z1]), ([xr, mid], [xi, mid]), [-1, 0], [0, 1])
        }
        1 => {
            let z0 = (mid - hw).max(min[1] + 4);
            let z1 = (mid + hw).min(max[1] - 4);
            let xr = min[0];
            let xi = min[0] + run;
            (([xr, z0], [xi, z0]), ([xr, z1], [xi, z1]), ([xr, mid], [xi, mid]), [1, 0], [0, 1])
        }
        2 => {
            let x0 = (mid - hw).max(min[0] + 4);
            let x1 = (mid + hw).min(max[0] - 4);
            let zr = max[1];
            let zi = max[1] - run;
            (([x0, zr], [x0, zi]), ([x1, zr], [x1, zi]), ([mid, zr], [mid, zi]), [0, -1], [1, 0])
        }
        _ => {
            let x0 = (mid - hw).max(min[0] + 4);
            let x1 = (mid + hw).min(max[0] - 4);
            let zr = min[1];
            let zi = min[1] + run;
            (([x0, zr], [x0, zi]), ([x1, zr], [x1, zi]), ([mid, zr], [mid, zi]), [0, 1], [1, 0])
        }
    };

    // Two parallel outer lane rails hugging the 1:6 ramp floor.
    for (pa, pb) in [(r0a, r0b), (r1a, r1b)] {
        let mut prev = None;
        for i in 0..=10 {
            let x = pa[0] + (pb[0] - pa[0]) * i / 10;
            let z = pa[1] + (pb[1] - pa[1]) * i / 10;
            let p = Vec3::new(x as f32, terrain_y(sim, x, z) + 0.25, z as f32);
            if let Some(a) = prev {
                gizmos.line(a, p, rail_c);
            }
            prev = Some(p);
        }
    }

    // Subtle dashed centerline separating ascending and descending haul lanes.
    let center_c = rail_c.with_alpha(0.34);
    for i in (0..12).step_by(2) {
        let x0 = rm_a[0] + (rm_b[0] - rm_a[0]) * i / 12;
        let z0 = rm_a[1] + (rm_b[1] - rm_a[1]) * i / 12;
        let x1 = rm_a[0] + (rm_b[0] - rm_a[0]) * (i + 1) / 12;
        let z1 = rm_a[1] + (rm_b[1] - rm_a[1]) * (i + 1) / 12;
        gizmos.line(
            Vec3::new(x0 as f32, terrain_y(sim, x0, z0) + 0.25, z0 as f32),
            Vec3::new(x1 as f32, terrain_y(sim, x1, z1) + 0.25, z1 as f32),
            center_c,
        );
    }

    // 3 sequential descending chevrons (`>>>`) along the ramp entry corridor.
    let pt = |c: [i32; 2]| Vec3::new(c[0] as f32, terrain_y(sim, c[0], c[1]) + 0.45, c[1] as f32);
    let wing = (hw - 12).clamp(10, 18);
    let step = (run / 5).clamp(12, 22);
    for (idx, alpha) in [(0_i32, 0.95_f32), (1, 0.74), (2, 0.52)] {
        let d_tip = 18 + idx * step;
        if d_tip > run - 6 {
            break;
        }
        let d_wing = d_tip - 11;
        let tip = pt([rm_a[0] + dir_in[0] * d_tip, rm_a[1] + dir_in[1] * d_tip]);
        let wa = pt([
            rm_a[0] + dir_in[0] * d_wing - perp[0] * wing,
            rm_a[1] + dir_in[1] * d_wing - perp[1] * wing,
        ]);
        let wb = pt([
            rm_a[0] + dir_in[0] * d_wing + perp[0] * wing,
            rm_a[1] + dir_in[1] * d_wing + perp[1] * wing,
        ]);
        let c = chevron_c.with_alpha(alpha);
        gizmos.line(wa, tip, c);
        gizmos.line(wb, tip, c);
    }
}

fn dock_bottom_px(compact_dock: bool, unit_inspector_shown: bool) -> f32 {
    if compact_dock {
        // Clears both bottom-left MiniRoot (`170`) and compact production catalog tabs (`206`).
        214.0
    } else if unit_inspector_shown {
        // Clears `spatial_ui::Part::Deck` (`left: 186, bottom: 64..220`) with a crisp 12px gap.
        232.0
    } else {
        196.0
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn refresh_ui(
    mut state: ResMut<ToolState>,
    geo: Res<geo_scan::GeoScanState>,
    scene: Res<Scene>,
    edit: Res<Workshop>,
    (dock, catalog): (DockMode, Option<Res<construction::Catalog>>),
    ui_scale: Option<Res<UiScale>>,
    windows: Query<&Window>,
    mut dock_q: Query<&mut Node, (With<RegionDockRoot>, Without<RegionCardRoot>, Without<RegionButton>, Without<StratumBar>, Without<MinimapRegionBox>, Without<MinimapBeaconRing>)>,
    mut card_q: Query<(&mut Node, &mut BorderColor, &mut BackgroundColor), (With<RegionCardRoot>, Without<RegionDockRoot>, Without<RegionButton>, Without<StratumBar>, Without<MinimapRegionBox>, Without<MinimapBeaconRing>)>,
    mut btn_q: Query<(&RegionButton, &Interaction, &mut Node, &mut BackgroundColor, &mut BorderColor), (Without<RegionDockRoot>, Without<RegionCardRoot>, Without<StratumBar>, Without<MinimapRegionBox>, Without<MinimapBeaconRing>)>,
    mut bar_q: Query<(&StratumBar, &mut Node), (Without<RegionDockRoot>, Without<RegionCardRoot>, Without<RegionButton>, Without<MinimapRegionBox>, Without<MinimapBeaconRing>)>,
    mut map_q: Query<(&MinimapRegionBox, &mut Node, &mut BorderColor, &mut BackgroundColor), (Without<RegionDockRoot>, Without<RegionCardRoot>, Without<RegionButton>, Without<StratumBar>, Without<MinimapBeaconRing>)>,
    mut beacon_map_q: Query<(&MinimapBeaconRing, &mut Node, &mut BorderColor, &mut BackgroundColor), (Without<RegionDockRoot>, Without<RegionCardRoot>, Without<RegionButton>, Without<StratumBar>, Without<MinimapRegionBox>)>,
    mut text_q: Query<(&RegionText, &mut Text, &mut TextColor)>,
) {
    let shown = dock.show_map(&scene, &edit);

    let scale = ui_scale.as_ref().map_or(1.0, |s| s.0.max(0.01));
    let viewport = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920.0, 1080.0), |w| w.size() / scale);
    let compact_dock = construction::is_compact_dock(viewport);
    let unit_inspector_shown = !compact_dock
        && edit.controlled.is_some_and(|id| {
            scene
                .sim
                .units
                .get(id)
                .is_some_and(|u| u.status.alive && scene.sim.allied(id))
        });
    let want_dock_bottom = px(dock_bottom_px(compact_dock, unit_inspector_shown));
    // The launcher row is empty on the full-size profile page. Do not charge
    // its gap against the 252 px available between header and radar at 540p.
    let want_dock_gap = px(if state.compact_beacon.is_some() && !state.beacon_card {
        0.0
    } else if compact_dock { 4.0 } else { 6.0 });

    let visible = dock.visible(&scene, &edit);
    for mut node in &mut dock_q {
        let want = if visible { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
        if shown {
            if node.bottom != want_dock_bottom {
                node.bottom = want_dock_bottom;
            }
            if node.row_gap != want_dock_gap {
                node.row_gap = want_dock_gap;
            }
        }
    }

    // Refresh minimap region & seismic beacon overlays.
    let regs = allied_regions(&scene.sim);
    if state.last_generation != Some(scene.generation) {
        state.last_generation = Some(scene.generation);
        if state
            .selected_region
            .is_none_or(|rid| !regs.iter().any(|r| r.id == rid))
            && !geo.demo_active()
            && geo.selected_beacon.is_none()
        {
            state.selected_region = regs.first().map(|r| r.id);
        }
    }
    let map_size = scene.sim.size();
    let (mw, mz) = (map_size[0].max(1) as f32, map_size[2].max(1) as f32);
    for (box_idx, mut node, mut border, mut bg) in &mut map_q {
        if let Some(r) = regs.get(box_idx.0).filter(|_| shown) {
            let x0 = (r.min[0] as f32 / mw).clamp(0.0, 1.0) * MINIMAP_PX;
            let x1 = (r.max[0] as f32 / mw).clamp(0.0, 1.0) * MINIMAP_PX;
            let z0 = (r.min[1] as f32 / mz).clamp(0.0, 1.0) * MINIMAP_PX;
            let z1 = (r.max[1] as f32 / mz).clamp(0.0, 1.0) * MINIMAP_PX;
            let (want_l, want_t) = (px(x0), px(z0));
            let (want_w, want_h) = (px((x1 - x0).max(3.0)), px((z1 - z0).max(3.0)));
            if node.display != Display::Flex
                || node.left != want_l
                || node.top != want_t
                || node.width != want_w
                || node.height != want_h
            {
                node.display = Display::Flex;
                node.left = want_l;
                node.top = want_t;
                node.width = want_w;
                node.height = want_h;
            }
            let is_sel = state.selected_region == Some(r.id);
            let stroke = if r.finishing {
                theme::AMBER
            } else if r.paused {
                theme::MUTED
            } else if is_sel {
                Color::WHITE
            } else {
                theme::CYAN
            };
            *border = BorderColor::all(stroke);
            *bg = BackgroundColor(stroke.with_alpha(if is_sel { 0.24 } else { 0.12 }));
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
    for (ring_idx, mut node, mut border, mut bg) in &mut beacon_map_q {
        if let Some(b) = geo.beacons.get(ring_idx.0).filter(|_| shown) {
            let r_px = (b.radius_f() / mw) * MINIMAP_PX;
            let cx = (b.pos[0] as f32 / mw).clamp(0.0, 1.0) * MINIMAP_PX;
            let cz = (b.pos[2] as f32 / mz).clamp(0.0, 1.0) * MINIMAP_PX;
            let x0 = (cx - r_px).clamp(0.0, MINIMAP_PX - 4.0);
            let z0 = (cz - r_px).clamp(0.0, MINIMAP_PX - 4.0);
            let side = (r_px * 2.0).clamp(6.0, MINIMAP_PX);
            let (want_l, want_t, want_s) = (px(x0), px(z0), px(side));
            if node.display != Display::Flex
                || node.left != want_l
                || node.top != want_t
                || node.width != want_s
                || node.height != want_s
            {
                node.display = Display::Flex;
                node.left = want_l;
                node.top = want_t;
                node.width = want_s;
                node.height = want_s;
            }
            let is_sel = geo.selected_beacon == Some(b.id);
            let stroke = if is_sel {
                Color::WHITE.with_alpha(0.92)
            } else {
                theme::CYAN.with_alpha(0.75)
            };
            *border = BorderColor::all(stroke);
            *bg = BackgroundColor(theme::CYAN.with_alpha(if is_sel { 0.18 } else { 0.08 }));
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }

    if !shown {
        return;
    }

    let selected_beacon = geo.selected().filter(|_| !geo.placing_beacon && !state.active_tool);
    let selected_reg = if selected_beacon.is_some() || geo.placing_beacon {
        None
    } else {
        state
            .inspected_region(catalog.as_deref())
            .and_then(|rid| scene.sim.mining_regions().iter().find(|r| r.id == rid && r.allied))
            .cloned()
    };
    let beacon_inspect = !state.active_tool && !geo.placing_beacon && selected_beacon.is_some();
    let single = selected_beacon.is_some_and(|b| state.compact_beacon == Some((scene.generation, b.id)));
    let profile = single && !state.beacon_card;
    let card_visible =
        state.active_tool || geo.placing_beacon || selected_beacon.is_some() || selected_reg.is_some();
    let card_accent = if state.active_tool || geo.placing_beacon || selected_beacon.is_some() {
        if geo.placing_beacon && !geo.can_deploy() {
            theme::AMBER.with_alpha(0.90)
        } else {
            theme::CYAN.with_alpha(0.92)
        }
    } else if let Some(ref r) = selected_reg {
        if r.finishing {
            theme::AMBER.with_alpha(0.92)
        } else if r.paused {
            theme::MUTED.with_alpha(0.70)
        } else {
            theme::CYAN.with_alpha(0.88)
        }
    } else {
        theme::CYAN.with_alpha(0.85)
    };
    let want_card_border = BorderColor {
        left: card_accent,
        top: theme::OPTICAL.frame,
        right: theme::OPTICAL.frame,
        bottom: theme::OPTICAL.frame,
    };
    let want_card_width = px(if beacon_inspect {
        scope::card_width()
    } else if compact_dock { 276.0 } else { 296.0 });
    let want_card_pad = if compact_dock {
        UiRect::axes(px(8.0), px(5.0))
    } else {
        UiRect::axes(px(10.0), px(8.0))
    };
    let want_card_gap = px(if compact_dock { 3.0 } else { 5.0 });
    for (mut node, mut border, mut bg) in &mut card_q {
        let want = if card_visible && !profile { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
        if card_visible {
            let glass = theme::OPTICAL.panel.with_alpha(if beacon_inspect { 0.96 } else { 0.86 });
            if bg.0 != glass {
                bg.0 = glass;
            }
            if node.width != want_card_width {
                node.width = want_card_width;
            }
            if node.padding != want_card_pad {
                node.padding = want_card_pad;
            }
            if node.row_gap != want_card_gap {
                node.row_gap = want_card_gap;
            }
            if *border != want_card_border {
                *border = want_card_border;
            }
        }
    }

    // Compute or reuse cached live GeologicalSurvey when `active_tool` is probing/dragging.
    if state.active_tool {
        if let Some((min, max)) = state.active_draft_rect(Draft::from_sim(&scene.sim)) {
            let epoch = scene.sim.world.mutation_epoch() ^ (scene.generation << 16);
            if state.cached_bounds != Some((min, max, epoch)) {
                state.cached_survey = scene.sim.survey_geology(min, max, 1);
                state.cached_bounds = Some((min, max, epoch));
            }
        }
    }

    let active_mode = if state.active_tool || selected_reg.is_none() {
        state.draft_mode
    } else {
        selected_reg.as_ref().unwrap().mode
    };
    let inspect_only = !state.active_tool && !geo.placing_beacon && selected_reg.is_some();
    let sel_crawlers: Vec<usize> = edit
        .battle_selected_ids(&scene.sim)
        .into_iter()
        .filter(|&id| {
            scene.sim.units.get(id).is_some_and(|u| {
                u.status.alive && u.kind == RangeUnitKind::Crawler && scene.sim.allied(id)
            })
        })
        .collect();
    let selected_crawlers_count = sel_crawlers.len();
    let region_workers_count = selected_reg
        .as_ref()
        .map_or(0, |r| scene.sim.mining_region_crawler_count(r.id));
    let all_sel_bound_here = selected_reg.as_ref().is_some_and(|r| {
        !sel_crawlers.is_empty()
            && sel_crawlers.iter().all(|&id| {
                scene
                    .sim
                    .unit_mining_region(id)
                    .is_some_and(|b| b.region == r.id)
            })
    });

    let can_create = quarry_blocker(&scene.sim).is_none();
    for (&btn, &interaction, mut node, mut bg, mut border) in &mut btn_q {
        let (visible, active) = match btn {
            RegionButton::ShowProfile => (single && !profile, false),
            RegionButton::ShowBeacon | RegionButton::CloseProfile => (profile, false),
            RegionButton::ToggleTool => (!profile && can_create, state.active_tool),
            RegionButton::ToggleBeacon => (!profile, geo.placing_beacon || beacon_inspect),
            RegionButton::SelectChip(idx) => (
                !profile && idx < regs.len(),
                regs.get(idx).is_some_and(|r| {
                    !state.active_tool
                        && !geo.placing_beacon
                        && selected_beacon.is_none()
                        && state.selected_region == Some(r.id)
                }),
            ),
            RegionButton::SetMode(m) => (
                card_visible && !geo.placing_beacon && (inspect_only || can_create),
                active_mode == m,
            ),
            RegionButton::CycleDelivery => (card_visible && !geo.placing_beacon && !beacon_inspect, false),
            RegionButton::CloseCard => (card_visible, false),
            RegionButton::FocusCamera => (inspect_only || beacon_inspect, false),
            RegionButton::SelectRegionCrawlers => {
                (inspect_only && region_workers_count > 0, false)
            }
            RegionButton::AssignSelectedCrawlers => {
                (inspect_only && selected_crawlers_count > 0, false)
            }
            RegionButton::TogglePause | RegionButton::FinishRegion | RegionButton::RemoveRegion => {
                (inspect_only, false)
            }
            RegionButton::CreateQuarryFromBeacon => (beacon_inspect && can_create, false),
            RegionButton::PulseBeacon | RegionButton::RemoveBeacon => (beacon_inspect, false),
            RegionButton::UpgradeBeaconT2 => (
                beacon_inspect
                    && selected_beacon.is_some_and(|b| b.can_calibrate()),
                false,
            ),
        };
        let want_disp = if visible { Display::Flex } else { Display::None };
        if node.display != want_disp {
            node.display = want_disp;
        }
        if !visible {
            continue;
        }
        let next_bg = theme::Style::Optical.button(interaction, active);
        if bg.0 != next_bg {
            bg.0 = next_bg;
        }
        let (want_rect, next_border) = if matches!(
            btn,
            RegionButton::SetMode(_)
                | RegionButton::CreateQuarryFromBeacon
                | RegionButton::UpgradeBeaconT2
        ) {
            let is_upgrade = matches!(btn, RegionButton::UpgradeBeaconT2);
            let accent = active
                || matches!(
                    btn,
                    RegionButton::CreateQuarryFromBeacon | RegionButton::UpgradeBeaconT2
                );
            let rail_c = if is_upgrade { theme::AMBER } else { theme::CYAN };
            (
                UiRect {
                    bottom: px(if accent { 2.0 } else { 1.0 }),
                    top: px(1.0),
                    left: px(1.0),
                    right: px(1.0),
                },
                BorderColor {
                    bottom: if accent {
                        rail_c
                    } else if interaction != Interaction::None {
                        theme::CYAN.with_alpha(0.45)
                    } else {
                        theme::OPTICAL.frame
                    },
                    top: theme::OPTICAL.frame,
                    left: theme::OPTICAL.frame,
                    right: theme::OPTICAL.frame,
                },
            )
        } else {
            (
                UiRect::all(px(1.0)),
                BorderColor::all(if active {
                    theme::CYAN.with_alpha(0.88)
                } else if interaction != Interaction::None {
                    theme::CYAN.with_alpha(0.45)
                } else {
                    theme::OPTICAL.frame
                }),
            )
        };
        if node.border != want_rect {
            node.border = want_rect;
        }
        if *border != next_border {
            *border = next_border;
        }
    }

    // Update 4-segment stratum composition bar (`[ferrite, rich, energy, rock+overburden]`).
    let strata_iu = if state.active_tool {
        state.cached_survey.strata_iu
    } else if let Some(b) = selected_beacon {
        b.survey.strata_iu
    } else if let Some(ref r) = selected_reg {
        r.survey_iu
    } else {
        [0; 5]
    };
    let seg_raw = [
        strata_iu[2],
        strata_iu[3],
        strata_iu[4],
        strata_iu[0].saturating_add(strata_iu[1]),
    ];
    let sum_raw = seg_raw.into_iter().fold(0u64, u64::saturating_add);
    for (seg, mut node) in &mut bar_q {
        let pct = if geo.placing_beacon {
            0.0
        } else if sum_raw == 0 {
            [0.0, 0.0, 0.0, 100.0][seg.0]
        } else {
            (seg_raw[seg.0] as f64 * 100.0 / sum_raw as f64) as f32
        };
        node.width = percent(pct);
    }

    // Update text readouts.
    for (&tag, mut text, mut color) in &mut text_q {
        let (next_str, next_col): (String, Color) = match tag {
            RegionText::ToolPillLabel => {
                let s = if state.active_tool {
                    "[G] РАЗМЕТКА..."
                } else if regs.is_empty() {
                    "[G] УЧАСТОК"
                } else {
                    "[G] + УЧАСТОК"
                };
                (
                    s.into(),
                    if state.active_tool {
                        theme::CYAN
                    } else {
                        theme::INSTRUMENT
                    },
                )
            }
            RegionText::BeaconPillLabel => {
                let n = geo.beacons.len();
                let s = if geo.placing_beacon {
                    "[H] СБРОС...".into()
                } else if !geo.can_deploy() {
                    format!("[H] ЗОНД ({:.0}с)", geo.cooldown_s.ceil())
                } else if n > 0 {
                    format!("[H] ЗОНД ({n}/{})", geo_scan::MAX_BEACONS)
                } else {
                    "[H] ГЕОЗОНД".into()
                };
                let col = if geo.placing_beacon || beacon_inspect {
                    theme::CYAN
                } else if !geo.can_deploy() {
                    theme::AMBER
                } else {
                    theme::INSTRUMENT
                };
                (s, col)
            }
            RegionText::ChipLabel(idx) => {
                if let Some(r) = regs.get(idx) {
                    let cnt = scene.sim.mining_region_crawler_count(r.id);
                    let mark = if r.finishing {
                        "·ДОР"
                    } else if r.paused {
                        "·ПАУЗА"
                    } else {
                        ""
                    };
                    (
                        format!("#{:02} · {}кр{}", r.id + 1, cnt, mark),
                        if state.selected_region == Some(r.id)
                            && !state.active_tool
                            && !geo.placing_beacon
                            && selected_beacon.is_none()
                        {
                            theme::CYAN
                        } else {
                            theme::TEXT
                        },
                    )
                } else {
                    (String::new(), theme::TEXT)
                }
            }
            RegionText::CardTitle => {
                if state.active_tool {
                    ("РАЗВЕДКА ПЛАСТОВ · [G]".into(), theme::TEXT)
                } else if geo.placing_beacon {
                    ("СБРОС СЕЙСМОМАЯКА · [H]".into(), theme::TEXT)
                } else if let Some(b) = selected_beacon {
                    if b.is_calibrated_t2() {
                        (format!("ТОМОГРАФ #{:02} · Т2", b.id + 1), theme::TEXT)
                    } else {
                        (format!("СЕЙСМОМАЯК #{:02} · Т1", b.id + 1), theme::TEXT)
                    }
                } else if let Some(ref r) = selected_reg {
                    (format!("УЧАСТОК ДОБЫЧИ #{:02}", r.id + 1), theme::TEXT)
                } else {
                    (String::new(), theme::TEXT)
                }
            }
            RegionText::QuarryTarget => {
                let target = if selected_beacon.is_some_and(|b| b.hotspot.is_some()) {
                    "Карьер у пика"
                } else {
                    "Карьер у зонда"
                };
                (target.into(), theme::TEXT)
            }
            RegionText::CardBadge => {
                if state.active_tool {
                    let m = match state.draft_mode {
                        MiningMode::Quarry => "КАРЬЕР",
                        MiningMode::OreOnly => "РУДА",
                    };
                    (m.into(), theme::CYAN)
                } else if geo.placing_beacon {
                    if geo.can_deploy() {
                        ("ГОТОВ".into(), theme::CYAN)
                    } else {
                        (format!("{:.0}с", geo.cooldown_s.ceil()), theme::AMBER)
                    }
                } else if let Some(b) = selected_beacon {
                    if b.is_calibrating() {
                        (format!("КАЛИБР. {:.0}с", b.calibrating_s.ceil()), theme::AMBER)
                    } else {
                        (format!("СКАН {:.0}с", b.remaining_s().ceil()), theme::CYAN)
                    }
                } else if let Some(ref r) = selected_reg {
                    if r.finishing {
                        ("ДОРАБОТКА".into(), theme::AMBER)
                    } else if r.paused {
                        ("ПАУЗА".into(), theme::MUTED)
                    } else {
                        ("АКТИВЕН".into(), theme::CYAN)
                    }
                } else {
                    (String::new(), theme::CYAN)
                }
            }
            RegionText::CardSubtitle => {
                if state.active_tool {
                    if let Some((min, max)) = state.active_draft_rect(Draft::from_sim(&scene.sim)) {
                        let w = (max[0] - min[0]) as f32 * 0.1;
                        let d = (max[1] - min[1]) as f32 * 0.1;
                        if state.drag_anchor.is_some() {
                            (
                                format!("Размер: {w:.0} × {d:.0} м · отпустите ЛКМ для запуска"),
                                theme::TEXT,
                            )
                        } else {
                            (
                                format!("Проба {w:.0}×{d:.0} м · протяните ЛКМ (или клик для 12×12 м)"),
                                theme::MUTED,
                            )
                        }
                    } else {
                        (
                            "Наведите курсор на рельеф и протяните ЛКМ".into(),
                            theme::MUTED,
                        )
                    }
                } else if geo.placing_beacon {
                    (
                        format!(
                            "ЛКМ по рельефу · радиус {} м · помехи после {:.0} м",
                            geo_scan::T1_RADIUS_CELLS / 10,
                            geo_scan::T1_CLEAR_RADIUS_F * 0.1
                        ),
                        theme::MUTED,
                    )
                } else if let Some(b) = selected_beacon {
                    (scope::subtitle(b), theme::INSTRUMENT)
                } else if let Some(ref r) = selected_reg {
                    let w = (r.max[0] - r.min[0]) as f32 * 0.1;
                    let d = (r.max[1] - r.min[1]) as f32 * 0.1;
                    let cnt = scene.sim.mining_region_crawler_count(r.id);
                    let bench_m = r.bench_floor_y as f32 * 0.1;
                    (
                        format!(
                            "{w:.0}×{d:.0} м · Краулеров: {cnt} · Уступ {bench_m:.1} м"
                        ),
                        theme::MUTED,
                    )
                } else {
                    (String::new(), theme::MUTED)
                }
            }
            RegionText::StratumCell(idx) => {
                const NAMES: [&str; 4] = ["Феррит", "Жила", "Энерго", "Порода"];
                let name = NAMES.get(idx).copied().unwrap_or("Порода");
                let val = seg_raw.get(idx).copied().unwrap_or(0);
                let qualitative_t1 =
                    beacon_inspect && selected_beacon.is_some_and(|b| !b.is_calibrated_t2());
                let display = if geo.placing_beacon {
                    "—".to_string()
                } else if qualitative_t1 {
                    geo_scan::qualitative_band_ru(val, idx == 3).to_string()
                } else {
                    economy_display::mass(val)
                };
                (
                    format!("{name}: {display}"),
                    if val > 0 { theme::TEXT } else { theme::MUTED },
                )
            }
            RegionText::ExpectedOutput => {
                if state.active_tool {
                    let sv = state.cached_survey;
                    let s = if sv.expected_energy_boost > 0 {
                        format!(
                            "Прогноз массы: +{} · Энергобуст: +{}",
                            economy_display::mass(sv.expected_mass_iu),
                            economy_display::energy_work(sv.expected_energy_boost),
                        )
                    } else {
                        format!(
                            "Прогноз массы: +{}",
                            economy_display::mass(sv.expected_mass_iu)
                        )
                    };
                    (s, theme::CYAN)
                } else if geo.placing_beacon {
                    (
                        format!(
                            "Активно зондов: {}/{} · Длительность {:.0} с",
                            geo.beacons.len(),
                            geo_scan::MAX_BEACONS,
                            geo_scan::T1_LIFETIME_S,
                        ),
                        theme::CYAN,
                    )
                } else if let Some(b) = selected_beacon {
                    if b.is_calibrating() {
                        (
                            format!(
                                "Калибровка Т2 · радиус {} м и оценка запасов",
                                geo_scan::T2_RADIUS_CELLS / 10
                            ),
                            theme::AMBER,
                        )
                    } else if !b.is_calibrated_t2() && !b.can_calibrate() {
                        ("Для Т2 не хватит времени. Новый зонд [H]".into(), theme::AMBER)
                    } else if !b.is_calibrated_t2() {
                        (
                            format!(
                                "Оценка: {} · Т2 покажет глубину и объёмы",
                                geo_scan::qualitative_sector_rating_ru(&b.survey)
                            ),
                            theme::CYAN,
                        )
                    } else {
                        let sv = b.survey;
                        let s = if sv.expected_energy_boost > 0 {
                            format!(
                                "Прогноз: +{} · Энергобуст: +{}",
                                economy_display::mass(sv.expected_mass_iu),
                                economy_display::energy_work(sv.expected_energy_boost),
                            )
                        } else {
                            format!(
                                "Прогноз по зоне: +{}",
                                economy_display::mass(sv.expected_mass_iu)
                            )
                        };
                        (s, theme::CYAN)
                    }
                } else if let Some(ref r) = selected_reg {
                    let rem: u64 = r.survey_iu.into_iter().fold(0u64, u64::saturating_add);
                    (
                        format!(
                            "Добыто сырья: {} · Остаток: {}",
                            economy_display::mass(r.extracted_iu),
                            economy_display::mass(rem),
                        ),
                        theme::CYAN,
                    )
                } else {
                    (String::new(), theme::CYAN)
                }
            }
            RegionText::DeliveryLabel => {
                let (del, origin) = if state.active_tool || selected_reg.is_none() {
                    let org = state
                        .active_draft_rect(Draft::from_sim(&scene.sim))
                        .map(|(lo, hi)| [(lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2]);
                    (state.draft_delivery, org)
                } else {
                    let r = selected_reg.as_ref().unwrap();
                    (r.delivery, Some(r.center()))
                };
                let (label, long_haul) = format_delivery_target_from(&scene.sim, del, origin);
                (
                    label,
                    if long_haul { theme::AMBER } else { theme::TEXT },
                )
            }
            RegionText::WorkersLabel => (
                format!("Краулеры ({region_workers_count})"),
                theme::TEXT,
            ),
            RegionText::PauseLabel => {
                let paused = selected_reg.as_ref().is_some_and(|r| r.paused);
                (
                    if paused { "Продолжить" } else { "Пауза" }.into(),
                    theme::TEXT,
                )
            }
            RegionText::AssignLabel => {
                if all_sel_bound_here {
                    (
                        format!("− Откр. ({selected_crawlers_count})"),
                        theme::AMBER,
                    )
                } else {
                    (
                        format!("+ Назн. ({selected_crawlers_count})"),
                        theme::CYAN,
                    )
                }
            }
        };
        if text.0 != next_str {
            text.0 = next_str;
        }
        if color.0 != next_col {
            color.0 = next_col;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_ui_folds_the_passive_quarry_without_losing_selection_or_a_draft() {
        let mut state = ToolState { selected_region: Some(7), ..default() };
        let car = construction::tests::car_tool(Some(0), None);
        assert_eq!(state.inspected_region(Some(&car)), None);
        assert_eq!(state.selected_region, Some(7));
        assert_eq!(state.inspected_region(Some(&construction::Catalog::default())), Some(7));
        assert_eq!(state.inspected_region(None), Some(7));
        state.active_tool = true;
        assert_eq!(state.inspected_region(Some(&car)), Some(7));
    }

    #[test]
    fn beacon_and_quarry_use_the_actual_range_and_release_other_gestures() {
        let mut state = ToolState::default();
        let mut geo = geo_scan::GeoScanState::default();
        let mut panel = panel::Panel::new(false, false);
        panel.electric_support_target = true;
        panel.ground_patrol = true;
        toggle_placement(Placement::Quarry, None, &mut state, &mut geo, Some(&mut panel));
        assert!(state.active_tool && !panel.electric_support_target && !panel.ground_patrol);
        state.drag_anchor = Some([40, 100]);
        state.drag_cursor = Some([160, 220]);
        let notice = toggle_placement(Placement::Beacon, None, &mut state, &mut geo, None);
        assert!(notice.contains(&format!("{} м", geo_scan::T1_RADIUS_CELLS / 10)));
        assert!(geo.placing_beacon && !state.active_tool && state.drag_anchor.is_none());
        assert!(state.drag_cursor.is_none());
        geo.hover_xz = Some([144, 99]);
        toggle_placement(Placement::Quarry, None, &mut state, &mut geo, None);
        assert!(state.active_tool && !geo.placing_beacon && geo.hover_xz.is_none());
        toggle_placement(Placement::Quarry, None, &mut state, &mut geo, None);
        assert!(!state.active_tool && !geo.placing_beacon);
    }

    #[test]
    fn tool_state_draft_rect_normalizes_drag_corners_and_probe() {
        let bounds = Draft { size: [1000; 2], min: 40, max: 2400 };
        let mut s = ToolState::default();
        assert_eq!(s.active_draft_rect(bounds), None);
        s.hover_xz = Some([500, 600]);
        assert_eq!(s.active_draft_rect(bounds), Some(([440, 540], [560, 660])));
        s.drag_anchor = s.hover_xz;
        s.drag_cursor = Some([501,599]);
        assert_eq!(s.active_draft_rect(bounds), Some(([440, 540], [560, 660])));
        s.drag_anchor = Some([720, 410]);
        s.drag_cursor = Some([510, 690]);
        assert_eq!(s.active_draft_rect(bounds), Some(([510, 410], [720, 690])));
        s.cancel_tool();
        assert!(!s.active_tool);
        assert_eq!(s.active_draft_rect(bounds), None);
    }

    #[test]
    fn all_skirmish_fields_prepare_valid_symmetric_geology_and_delivery_labels_track_haul_distance() {
        let mut seen_profiles = Vec::new();
        for field in battle_maps::FIELDS {
            let base = field.layout().expect(field.name);
            let prepared =
                battle_maps::prepare(base, Some(field), false, [150_000_000; 2]).expect(field.name);
            let strata = prepared.strata.expect("skirmish strata");
            assert!(strata.valid(), "invalid strata on {}", field.name);
            assert!(strata.symmetric, "non-symmetric strata on {}", field.name);
            seen_profiles.push((
                strata.overburden,
                strata.fold_amp,
                strata.ferrite_band,
                strata.energy_band,
                strata.rich_depth,
            ));
        }
        seen_profiles.sort_unstable();
        seen_profiles.dedup();
        assert!(
            seen_profiles.len() >= 4,
            "skirmish fields should feature distinct geological profiles"
        );

        // Verify haul-distance formatting & `> 180 m` warning threshold on direct dock delivery.
        let cfg = ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron"))
            .expect("explosion.ron");
        let mut l =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        l.battle = true;
        l.size = [3200, 512, 3200];
        l.ground_level = 80;
        l.clear_min = [64, 64];
        l.clear_max = [3136, 3136];
        l.procedural_relief = false;
        l.course = None;
        l.shields.clear();
        l.blocks.clear();
        l.units = vec![modding::range::RangeUnitDef {
            kind: RangeUnitKind::GrebenStorage,
            allied: true,
            at: [2600, 80, 1600],
            weapon: None,
        }];
        l.economy = Some(modding::range_economy::RangeEconomy::stock());
        let mut sim = BlastRange::with_layout(cfg, l).unwrap();
        sim.start_free_control().unwrap();

        let (near_str, near_warn) =
            format_delivery_target_from(&sim, DeliveryTarget::Dock(0), Some([1400, 1600]));
        assert!(!near_warn, "120m haul should not warn: {near_str}");
        assert!(near_str.contains("120 м"));

        let (far_str, far_warn) =
            format_delivery_target_from(&sim, DeliveryTarget::Dock(0), Some([400, 1600]));
        assert!(far_warn, "220m direct haul must warn (> 180m): {far_str}");
        assert!(far_str.contains("далеко"));

        let hid = sim
            .register_raw_hopper(true, [580, 80, 1600], None, None, Some(0))
            .unwrap();
        let (hop_str, hop_warn) =
            format_delivery_target_from(&sim, DeliveryTarget::Hopper(hid), Some([400, 1600]));
        assert!(!hop_warn);
        assert!(hop_str.contains("18 м"));

        let (auto_hop, _) =
            format_delivery_target_from(&sim, DeliveryTarget::Auto, Some([400, 1600]));
        let (auto_dock, _) =
            format_delivery_target_from(&sim, DeliveryTarget::Auto, Some([1400, 1600]));
        for label in [&near_str, &far_str, &hop_str, &auto_hop, &auto_dock] {
            assert!(
                !label.contains('→') && !label.contains('◎'),
                "Roboto Condensed misses arrow/bullseye glyphs: {label}"
            );
        }
        assert!(dock_bottom_px(false, false) >= 196.0);
        assert!(dock_bottom_px(false, true) >= 230.0, "must clear unit inspector Part::Deck");
        assert!(dock_bottom_px(true, true) >= 214.0, "must clear compact production catalog tabs");
    }

    #[test]
    #[ignore = "generates visual QA snapshot out/mining-region-qa/quarry_fixture.bin on demand"]
    fn write_quarry_visual_qa_snapshot() {
        let cfg = ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron"))
            .expect("explosion.ron");
        let mut l =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        l.battle = true;
        l.size = [1280, 512, 1280];
        l.ground_level = 80;
        l.target = [340, 80, 340];
        l.clear_min = [64, 64];
        l.clear_max = [1216, 1216];
        l.procedural_relief = false;
        l.course = None;
        l.shields.clear();
        let mut strata = modding::range::RangeStrata::stock_for_seed(0x2026_0932);
        strata.overburden = 10;
        strata.fold_amp = 14;
        strata.ferrite_cutoff = 54;
        strata.energy_cutoff = 56;
        strata.rich_depth = 20;
        strata.rich_cutoff = 62;
        l.strata = Some(strata);
        // Guarantee all three distinct strata seams (`17`, `18`, `19`) are visibly sliced inside the quarry cut,
        // plus an already-stepped northern quarry terrace (`material: 0`) exposing the vertical geological seam face.
        l.blocks = vec![
            modding::range::RangeBlock {
                min: [260, 58, 250],
                max: [350, 76, 420],
                material: 17,
            },
            modding::range::RangeBlock {
                min: [350, 58, 250],
                max: [430, 76, 420],
                material: 19,
            },
            modding::range::RangeBlock {
                min: [280, 38, 270],
                max: [410, 58, 400],
                material: 18,
            },
            modding::range::RangeBlock {
                min: [270, 50, 260],
                max: [420, 82, 340],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [295, 42, 275],
                max: [395, 52, 325],
                material: 0,
            },
        ];
        l.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [240, 80, 480],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [440, 80, 420],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::GrebenStorage,
                allied: true,
                at: [760, 80, 340],
                weapon: None,
            },
        ];
        l.economy = Some(modding::range_economy::RangeEconomy::stock());
        let mut r = BlastRange::with_layout(cfg, l).expect("quarry QA layout");
        r.set_physics_workers(2);
        r.set_navigation_workers(2);
        r.start_free_control().unwrap();
        let hid = r
            .register_raw_hopper(true, [530, 80, 340], None, None, Some(2))
            .expect("hopper");
        assert!(r
            .execute_command(Command::CreateMiningRegion {
                min: [190, 210],
                max: [450, 470],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Hopper(hid),
            })
            .accepted());
        for _ in 0..1700 {
            r.step();
        }
        let dir = std::path::Path::new("../../out/mining-region-qa");
        let out_dir = if std::path::Path::new("Cargo.toml").exists()
            && std::path::Path::new("crates").exists()
        {
            std::path::PathBuf::from("out/mining-region-qa")
        } else {
            dir.to_path_buf()
        };
        std::fs::create_dir_all(&out_dir).unwrap();
        let file = out_dir.join("quarry_fixture.bin");
        std::fs::write(&file, r.snapshot()).unwrap();
    }
}
