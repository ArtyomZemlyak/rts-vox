//! Stationary probe display. The mining dock owns visibility, hit testing,
//! camera and quarry actions. This child owns only the two charts and cuts.
use super::*;

const SIDE: f32 = 176.0;
const CONTENT: f32 = SIDE * 2.0 + 8.0;
const WIDTH: f32 = CONTENT + 23.0;
const HEIGHT: f32 = 252.0;
const SHORT: f32 = 840.0;

pub(crate) fn card_width() -> f32 {
    WIDTH
}

#[derive(Component)]
pub(crate) struct Scope;

#[derive(Component, Clone, Copy)]
pub(crate) enum Label {
    Tab(Control),
    Guide,
    Probe,
    Tick(i32),
    Bed(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hover {
    Outside,
    Sample(usize, Slice),
}

// The same pick as a click, including clipping and partial pulse coverage.
// Hover never moves the pinned probe or requests a new field scan.
fn hover(view: View, chart: Chart, cursor: &RelativeCursorPosition) -> Option<Hover> {
    cursor
        .cursor_over()
        .then(|| match view.pick(chart, cursor) {
            Some((i, slice)) => Hover::Sample(i, slice),
            None => Hover::Outside,
        })
}

fn guide(view: View, hover: Option<Hover>) -> (String, Color) {
    let (i, slice) = match hover {
        None => {
            return (
                "ЛКМ на плане — проба   ·   ЛКМ на разрезе или PgUp / PgDn — срез".into(),
                theme::INSTRUMENT,
            )
        }
        Some(Hover::Outside) => {
            return (
                "Нет данных. Наведите на просканированную область".into(),
                theme::MUTED,
            )
        }
        Some(Hover::Sample(i, slice)) => (i, slice),
    };
    let Some(col) = view.visible(i) else {
        return ("Нет данных".into(), theme::MUTED);
    };
    if col.dist > view.clear {
        return (
            "Помехи. Для точной пробы поставьте зонд ближе".into(),
            theme::AMBER,
        );
    }
    let stratum = view
        .beds(i, *col)
        .find(|(_, bed)| slice.includes(view.grid.layers(col.surface, *bed)));
    let Some((mat, bed)) = stratum else {
        let level = tab(view, Control::Filter(slice));
        return (
            format!("{level}   ·   Нет сигнала   ·   ЛКМ — выбрать пробу"),
            theme::INSTRUMENT,
        );
    };
    let depth = bed_depth(view, *col, bed);
    (
        format!(
            "{}   {depth}   ·   ЛКМ — выбрать пробу",
            stratum_short_name_ru(mat)
        ),
        stratum_color(mat),
    )
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Stamp {
    generation: u64,
    beacon: u16,
    revision: u64,
    reveal: f32,
    slice: Slice,
    focus: Option<usize>,
}

fn text(
    parent: &mut ChildSpawnerCommands,
    font: &TextFont,
    label: &str,
    size: f32,
    height: f32,
    ink: Color,
    dynamic: Option<Label>,
) {
    let mut entity = parent.spawn((
        Text::new(label),
        Node {
            height: px(height),
            flex_shrink: 0.0,
            ..default()
        },
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(ink),
        TextLayout::no_wrap(),
        Pickable::IGNORE,
    ));
    if let Some(tag) = dynamic {
        entity.insert(tag);
    }
}

fn control(parent: &mut ChildSpawnerCommands, font: &TextFont, action: Control) {
    parent
        .spawn((
            Button,
            action,
            theme::Style::Optical,
            Node {
                height: px(24),
                flex_basis: px(0),
                flex_grow: 1.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border: UiRect {
                    bottom: px(2),
                    ..UiRect::all(px(1))
                },
                ..default()
            },
            BorderColor::all(theme::FRAME),
            BackgroundColor(theme::OPTICAL.button),
        ))
        .with_children(|p| {
            text(
                p,
                font,
                "",
                12.5,
                16.,
                theme::TEXT,
                Some(Label::Tab(action)),
            )
        });
}

fn chart(parent: &mut ChildSpawnerCommands, chart: Chart, width: f32, height: f32) {
    parent.spawn((
        chart,
        Button,
        ImageNode::default(),
        RelativeCursorPosition::default(),
        Node {
            width: px(width),
            height: px(height),
            flex_shrink: 0.,
            overflow: Overflow::clip(),
            ..default()
        },
    ));
}

fn profile(parent: &mut ChildSpawnerCommands, data: &TextFont) {
    // The labels sit next to the button. Normalised cursor coordinates
    // must continue to refer to samples, including the first column.
    const HEIGHT_PX: f32 = 98.;
    const SCALE: f32 = 32.;
    parent
        .spawn((
            Node {
                width: px(SIDE),
                height: px(HEIGHT_PX),
                flex_shrink: 0.,
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|line| {
            line.spawn((
                Node {
                    width: px(SCALE),
                    height: px(HEIGHT_PX),
                    flex_shrink: 0.,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|scale| {
                for i in 0..=3 {
                    let top = (HEIGHT_PX * i as f32 / 3.0 - 7.).clamp(0., HEIGHT_PX - 14.);
                    scale
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                top: px(top),
                                right: px(3.),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|p| {
                            text(
                                p,
                                data,
                                "",
                                11.5,
                                14.,
                                theme::INSTRUMENT,
                                Some(Label::Tick(i)),
                            );
                        });
                }
            });
            chart(line, Chart::Section, SIDE - SCALE, HEIGHT_PX);
        });
}

pub(crate) fn build(parent: &mut ChildSpawnerCommands, data: &TextFont) {
    parent
        .spawn((
            Scope,
            panel::HitIsland,
            RelativeCursorPosition::default(),
            Node {
                display: Display::None,
                width: px(WIDTH),
                height: px(HEIGHT),
                flex_direction: FlexDirection::Column,
                flex_shrink: 0.,
                padding: UiRect::axes(px(10), px(5)),
                row_gap: px(4),
                border: UiRect {
                    left: px(2),
                    ..UiRect::all(px(1))
                },
                ..default()
            },
            BackgroundColor(theme::OPTICAL.panel.with_alpha(0.94)),
            BorderColor {
                left: theme::CYAN,
                ..BorderColor::all(theme::OPTICAL.frame)
            },
        ))
        .with_children(|scope| {
            let row = |gap| Node {
                width: px(CONTENT),
                column_gap: px(gap),
                ..default()
            };
            scope
                .spawn((row(4.), Pickable::IGNORE))
                .with_children(|buttons| {
                    for slice in Slice::TABS {
                        control(buttons, data, Control::Filter(slice));
                    }
                    control(buttons, data, Control::Peak);
                });
            scope
                .spawn((row(8.), Pickable::IGNORE))
                .with_children(|plots| {
                    let column = || Node {
                        width: px(SIDE),
                        flex_direction: FlexDirection::Column,
                        ..default()
                    };
                    plots
                        .spawn((column(), Pickable::IGNORE))
                        .with_children(|p| {
                            text(
                                p,
                                data,
                                "ПЛАН   ·   СЕВЕР СВЕРХУ",
                                11.5,
                                16.,
                                theme::INSTRUMENT,
                                None,
                            );
                            chart(p, Chart::Plan, SIDE, SIDE);
                        });
                    plots
                        .spawn((column(), Pickable::IGNORE))
                        .with_children(|p| {
                            text(
                                p,
                                data,
                                "РАЗРЕЗ    ·    ЗАПАД — ВОСТОК",
                                11.5,
                                16.,
                                theme::INSTRUMENT,
                                None,
                            );
                            profile(p, data);
                            text(p, data, "", 12., 20., theme::TEXT, Some(Label::Probe));
                            for j in 0..3 {
                                text(p, data, "", 13., 19., theme::TEXT, Some(Label::Bed(j)));
                            }
                        });
                });
            text(
                scope,
                data,
                "",
                12.,
                16.,
                theme::INSTRUMENT,
                Some(Label::Guide),
            );
            mining_regions::profile_navigation(scope, data);
        });
}

pub(crate) fn subtitle(b: &GeoBeacon) -> String {
    format!(
        "Радиус {} м · Помехи после {} м · × скрывает карточку",
        b.radius_cells / 10,
        b.clear_radius_f as i32 / 10
    )
}

fn tab(view: View, action: Control) -> String {
    let Control::Filter(slice) = action else {
        return if view.peak.is_some() {
            "К пику"
        } else {
            "К зонду"
        }
        .into();
    };
    if slice == Slice::All || !view.calibrated {
        return slice.name().into();
    }
    let from = (slice as i32 - 1) * view.grid.interval / 10;
    format!("{}–{} м", from, from + view.grid.interval / 10)
}

fn readout(view: View, label: Label) -> (String, Color) {
    if let Label::Tab(action) = label {
        return (tab(view, action), theme::TEXT);
    }
    if let Label::Tick(i) = label {
        let value = if view.calibrated {
            format!("{} м", i * view.grid.interval / 10)
        } else {
            // A basic scan cannot claim metric precision.
            match i {
                0 => "Верх".into(),
                3 => "Низ".into(),
                _ => String::new(),
            }
        };
        let selected = view.slice as i32;
        let ink = if selected > 0 && (i == selected || i == selected - 1) {
            theme::CYAN
        } else {
            theme::INSTRUMENT
        };
        return (value, ink);
    }
    let Some((i, col)) = view.focus.and_then(|i| view.visible(i).map(|c| (i, c))) else {
        return (
            if matches!(label, Label::Probe) {
                "Нет пробы".into()
            } else {
                String::new()
            },
            theme::MUTED,
        );
    };
    let fringe = col.dist > view.clear;
    if matches!(label, Label::Probe) {
        let kind = if Some(i) == view.peak {
            "Пик"
        } else {
            "Проба"
        };
        let status = if fringe {
            "помехи"
        } else if view.slice == Slice::All {
            "от поверхности"
        } else if view
            .beds(i, *col)
            .any(|(_, bed)| view.slice.includes(view.grid.layers(col.surface, bed)))
        {
            "руда в срезе"
        } else {
            "в срезе нет сигнала"
        };
        return (
            format!("{kind}   ·   {status}"),
            if fringe { theme::AMBER } else { theme::TEXT },
        );
    }
    let Label::Bed(j) = label else { unreachable!() };
    let Some((mat, bed)) = view.beds(i, *col).nth(j) else {
        let no_ore = j == 0 && !fringe;
        return (
            if no_ore {
                "Пластов не видно".into()
            } else {
                String::new()
            },
            theme::MUTED,
        );
    };
    let depth = bed_depth(view, *col, bed);
    let ink = if view.slice.includes(view.grid.layers(col.surface, bed)) {
        stratum_color(mat)
    } else {
        theme::MUTED
    };
    (format!("{}   {depth}", stratum_short_name_ru(mat)), ink)
}

fn bed_depth(view: View, col: Column, bed: BandSpan) -> String {
    let from = col.surface - bed.y_hi;
    let to = col.surface - bed.y_lo;
    if view.calibrated && col.dist <= view.clear {
        format!("~{:.1}–{:.1} м", from as f32 * 0.1, to as f32 * 0.1).replace('.', ",")
    } else {
        view.grid.level(from).name().to_lowercase()
    }
}

fn layout(viewport: Vec2, drawer: bool, queue_height: f32) -> Option<(PositionType, Val, Val)> {
    if viewport.y >= SHORT {
        return Some((PositionType::Relative, Val::Auto, Val::Auto));
    }
    // A neighbouring panel at x=407 covers the selected drill on 720p.
    // Keep the plan and the section at native size, on the opposite edge.
    // The parent starts 16px from the left. The inspector may lift its
    // bottom to 232px. Include the queue's actual height, as the drawer does.
    let compact = construction::is_compact_dock(viewport);
    let dock = if compact { 214. } else { 232. };
    let mut reserve: f32 = if drawer { 336. + 8. } else { 0. };
    if 12. + queue_height + 8. + HEIGHT > viewport.y - dock {
        reserve = reserve.max(construction::production_hud::panel_width(viewport) + 8.);
    }
    let left = viewport.x - 32. - reserve - WIDTH;
    (left >= WIDTH + 8.).then_some((PositionType::Absolute, px(left), px(0)))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn refresh(
    geo: Res<GeoScanState>,
    mut mining: ResMut<mining_regions::ToolState>,
    scene: Res<Scene>,
    edit: Res<Workshop>,
    dock: mining_regions::DockMode,
    panel: Option<Res<panel::Panel>>,
    scale: Option<Res<UiScale>>,
    windows: Query<&Window>,
    queues: Query<&ComputedNode, With<construction::production_hud::Root>>,
    mut roots: Query<&mut Node, With<Scope>>,
    mut charts: Query<(&Chart, &mut ImageNode, &RelativeCursorPosition)>,
    mut buttons: Query<(
        &Control,
        &Interaction,
        &mut BorderColor,
        &mut BackgroundColor,
    )>,
    mut labels: Query<(&Label, &mut Text, &mut TextColor)>,
    mut images: ResMut<Assets<Image>>,
    mut stamp: Local<Option<(Stamp, Option<Hover>, bool)>>,
) {
    let Ok(mut root) = roots.single_mut() else {
        return;
    };
    if !dock.visible(&scene, &edit) {
        if root.display != Display::None {
            root.display = Display::None;
        }
        return;
    }
    let size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920., 1080.), |w| w.size());
    let viewport = size / scale.map_or(1., |s| s.0.max(0.01));
    let active = geo
        .selected()
        .filter(|_| !geo.placing_beacon && !mining.active_tool);
    let queue_height = queues
        .iter()
        .map(|node| node.size().y * node.inverse_scale_factor())
        .fold(0., f32::max);
    let place = layout(viewport, panel.is_some_and(|p| p.drawer != 0), queue_height);
    // When a second column cannot fit, swap with the left inspector in its
    // existing dock. Keep the chart at full resolution and the probe in view.
    let single = place.is_none();
    let compact_beacon = active.filter(|_| single).map(|b| (scene.generation, b.id));
    if mining.compact_beacon != compact_beacon {
        mining.compact_beacon = compact_beacon;
        mining.beacon_card = false;
    }
    let Some(b) = active.filter(|_| !single || !mining.beacon_card) else {
        if root.display != Display::None {
            root.display = Display::None;
        }
        return;
    };
    let (position, left, bottom) = place.unwrap_or((PositionType::Relative, Val::Auto, Val::Auto));
    let moved = root.display != Display::Flex
        || root.position_type != position
        || root.left != left
        || root.bottom != bottom;
    if moved {
        root.display = Display::Flex;
        root.position_type = position;
        root.left = left;
        root.bottom = bottom;
    }
    let view = View::new(b);
    for (control, &interaction, mut border, mut bg) in &mut buttons {
        let on = *control == Control::Filter(view.slice);
        let frame = BorderColor {
            bottom: if on {
                theme::CYAN
            } else {
                theme::OPTICAL.frame
            },
            ..BorderColor::all(if interaction == Interaction::None {
                theme::OPTICAL.frame
            } else {
                theme::CYAN
            })
        };
        if *border != frame {
            *border = frame;
        }
        let fill = theme::Style::Optical.button(interaction, on);
        if bg.0 != fill {
            bg.0 = fill;
        }
    }
    let next = Stamp {
        generation: scene.generation,
        beacon: b.id,
        revision: b.scope.revision,
        reveal: b.reveal_r,
        slice: view.slice,
        focus: view.focus,
    };
    let sample = charts
        .iter()
        .find_map(|(&chart, _, cursor)| hover(view, chart, cursor));
    if !moved && *stamp == Some((next, sample, single)) {
        return;
    }
    let redraw = stamp.is_none_or(|(previous, _, _)| previous != next);
    if redraw {
        for (&chart, mut node, _) in &mut charts {
            let image = plot::render(view, chart);
            // ImageNode defaults to Bevy's shared transparent texture. Never
            // overwrite that built-in when publishing the first pair of charts.
            if stamp.is_some() && images.contains(&node.image) {
                *images.get_mut(&node.image).unwrap() = image;
            } else {
                node.image = images.add(image);
            }
        }
    }
    *stamp = Some((next, sample, single));
    for (&tag, mut text, mut color) in &mut labels {
        let (value, ink) = match tag {
            Label::Guide if single => match sample {
                Some(Hover::Outside) => ("Нет данных".into(), theme::MUTED),
                Some(Hover::Sample(i, _)) if view.visible(i).is_some_and(|c| c.dist > view.clear) =>
                    ("Помехи".into(), theme::AMBER),
                Some(_) => ("ЛКМ — взять пробу".into(), theme::TEXT),
                None => ("Проба · PgUp/PgDn".into(), theme::INSTRUMENT),
            },
            Label::Guide => guide(view, sample),
            _ if redraw => readout(view, tag),
            _ => continue,
        };
        if text.0 != value {
            text.0 = value;
        }
        if color.0 != ink {
            color.0 = ink;
        }
    }
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
