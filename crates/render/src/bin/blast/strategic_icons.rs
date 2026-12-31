//! Screen-space strategic identifiers for distant units. Presentation only.
use super::*;
use bevy::ui::FocusPolicy;
use workbench::EditorCamera;

struct IconEntry {
    root: Entity,
    label: Entity,
    accent: Entity,
    measured: Option<(String, f32)>,
}

#[derive(Component)]
pub(super) struct BadgeAccent;

#[derive(Resource)]
pub(super) struct Icons {
    camera: Entity,
    font: TextFont,
    entries: Vec<IconEntry>,
    construction: Vec<(Entity, [Entity; 10])>,
    cluster_grid: ScreenRectGrid,
    placed_grid: ScreenRectGrid,
}

pub fn setup(commands: &mut Commands, camera: Entity, font: &TextFont) {
    commands.insert_resource(Icons {
        camera,
        font: font.clone(),
        entries: Vec::new(),
        construction: Vec::new(),
        cluster_grid: ScreenRectGrid::default(),
        placed_grid: ScreenRectGrid::default(),
    });
}

// The value depends on projected scale, not camera altitude or map dimensions.
fn opacity(world_per_pixel: f32) -> f32 {
    let t = ((world_per_pixel - 0.45) / 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn badge_name(kind: RangeUnitKind, selected: bool) -> &'static str {
    if selected { super::unit_names::names(kind).full } else { designation(kind) }
}

fn designation(kind: RangeUnitKind) -> &'static str {
    crate::unit_names::names(kind).code
}

fn badge_label(sim: &BlastRange, id: usize, kind: RangeUnitKind, selected: bool) -> &'static str {
    if kind == RangeUnitKind::Base && sim.local_colony_base(id) {
        return if selected { "Грибница" } else { "ГРИБ" };
    }
    if let Some(model) = crate::unit_names::custom_picture(sim, id) {
        let custom: &'static str = if selected {
            model.title.as_ref()
        } else {
            model.callsign.as_ref()
        };
        if !custom.is_empty() {
            return custom;
        }
    }
    badge_name(kind, selected)
}

// A broad cap projects above the centre of its top plane. Use the actual
// orthographic screen-space extent so orbit, zoom and UI scale agree.
fn colony_badge(centre: Vec2, top: f32, alpha: f32) -> (Vec2, f32) {
    let lifted = Vec2::new(centre.x, top.min(centre.y) - 4.);
    (lifted, ((alpha - 0.01) * 10.).clamp(0., 1.))
}

const BADGE_HEIGHT: f32 = 18.0;
const DECONFLICT_GAP: f32 = 4.0;

fn estimate_badge_width(shown: &str) -> f32 {
    (shown.chars().count() as f32 * 6.8 + 10.0).max(30.0)
}

fn priority_rank(kind: RangeUnitKind, allied: bool, selected: bool) -> u8 {
    use RangeUnitKind::*;
    if selected {
        0
    } else if !allied {
        1
    } else if matches!(
        kind,
        Base | Commander
            | KilFactoryT1
            | KilFactoryT2
            | KilFactoryT3
            | KilFactoryT4
            | NuclearSilo
            | GrebenStorage
            | PowerPlantT1
            | PowerPlantT2
            | PowerPlantT3
            | RailDepot
            | RailFieldFactory
            | RailLoader
    ) {
        2
    } else if kind == SkobaDrone {
        5
    } else if matches!(kind, Crawler | PryahaT4 | KupelT4 | RailWagon | RailDeck) {
        4
    } else {
        3
    }
}

fn rects_overlap_with_gap(a: [f32; 4], b: [f32; 4], gap: f32) -> bool {
    a[0] < b[2] + gap && a[2] + gap > b[0] && a[1] < b[3] + gap && a[3] + gap > b[1]
}

fn spawn_icon(commands: &mut Commands, camera: Entity, font: &TextFont) -> IconEntry {
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                min_width: px(30),
                height: px(BADGE_HEIGHT),
                padding: UiRect::horizontal(px(4)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::bottom(px(1)),
                border_radius: BorderRadius::ZERO,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::NONE),
            BorderColor::all(Color::NONE),
            GlobalZIndex(-5),
            FocusPolicy::Pass,
            Pickable::IGNORE,
            UiTargetCamera(camera),
        ))
        .id();
    let accent = commands
        .spawn((
            BadgeAccent,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                height: px(2),
                ..default()
            },
            BackgroundColor(Color::NONE),
            FocusPolicy::Pass,
            Pickable::IGNORE,
        ))
        .id();
    let label = commands
        .spawn((
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(panel::theme::TYPE_SCALE[0]),
                ..font.clone()
            },
            TextColor(Color::WHITE),
            FocusPolicy::Pass,
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(root).add_child(accent);
    commands.entity(root).add_child(label);
    IconEntry {
        root,
        label,
        accent,
        measured: None,
    }
}

/// Lightweight 2D screen-space spatial index eliminating `O(N^2)` linear
/// scans during icon clustering and greedy label deconfliction.
#[derive(Default)]
struct ScreenRectGrid {
    cells: std::collections::BTreeMap<(i32, i32), Vec<usize>>,
}

impl ScreenRectGrid {
    const CELL_W: f32 = 128.0;
    const CELL_H: f32 = 32.0;

    /// Clear every cell bucket while retaining allocated `Vec` capacities so
    /// steady-state frames do not churn heap allocations.
    fn clear_reuse(&mut self) {
        if self.cells.len() > 4096 {
            self.cells.clear();
        } else {
            for bucket in self.cells.values_mut() {
                bucket.clear();
            }
        }
    }

    fn span(rect: [f32; 4], pad: f32) -> (i32, i32, i32, i32) {
        let x0 = ((rect[0] - pad) / Self::CELL_W).floor() as i32;
        let x1 = ((rect[2] + pad) / Self::CELL_W).floor() as i32;
        let y0 = ((rect[1] - pad) / Self::CELL_H).floor() as i32;
        let y1 = ((rect[3] + pad) / Self::CELL_H).floor() as i32;
        (x0, x1, y0, y1)
    }

    fn insert(&mut self, idx: usize, rect: [f32; 4], pad: f32) {
        let (x0, x1, y0, y1) = Self::span(rect, pad);
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let bucket = self.cells.entry((cx, cy)).or_default();
                if !bucket.contains(&idx) {
                    bucket.push(idx);
                }
            }
        }
    }

    fn for_each_in(&self, rect: [f32; 4], pad: f32, mut f: impl FnMut(usize)) {
        let (x0, x1, y0, y1) = Self::span(rect, pad);
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for &idx in bucket {
                        f(idx);
                    }
                }
            }
        }
    }
}

fn single_badge_width(base_code: &str, id: usize, selected: bool) -> f32 {
    let id_digits = (id + 1).ilog10().max(1) + 1;
    estimate_badge_width(base_code)
        + if selected {
            (1 + id_digits) as f32 * 6.8
        } else {
            0.0
        }
}

fn cluster_rect(cl: &Cluster) -> [f32; 4] {
    let cl_w = if cl.count == 1 {
        single_badge_width(cl.label, cl.id, cl.selected)
    } else {
        // Same kind and selection as the candidate. Count the space,
        // multiplication sign and digits without allocating a label.
        let chars = cl.label.chars().count() + 3 + cl.count.ilog10() as usize;
        (chars as f32 * 6.8 + 10.).max(30.)
    };
    [
        cl.pixel.x - cl_w * 0.5,
        cl.pixel.y - 20.0,
        cl.pixel.x + cl_w * 0.5,
        cl.pixel.y - 20.0 + BADGE_HEIGHT,
    ]
}

fn filled_segments(delivered: u64, required: u64) -> usize {
    ((u128::from(delivered) * 10) / u128::from(required.max(1))).min(10) as usize
}

fn spawn_construction_bar(commands: &mut Commands, camera: Entity) -> (Entity, [Entity; 10]) {
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                height: px(11),
                width: px(77),
                padding: UiRect::all(px(2)),
                column_gap: px(1),
                border: UiRect::all(px(1)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.016, 0.036, 0.056, 0.90)),
            BorderColor::all(Color::srgba(0.35, 0.72, 0.86, 0.55)),
            GlobalZIndex(-5),
            FocusPolicy::Pass,
            Pickable::IGNORE,
            UiTargetCamera(camera),
        ))
        .id();
    let segments = std::array::from_fn(|_| {
        commands
            .spawn((
                Node {
                    width: px(6),
                    height: px(5),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(Color::srgb(0.08, 0.14, 0.19)),
                BorderColor::all(Color::NONE),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .id()
    });
    for segment in segments {
        commands.entity(root).add_child(segment);
    }
    (root, segments)
}

#[derive(Clone)]
struct Cluster {
    id: usize,
    label: &'static str,
    kind: RangeUnitKind,
    allied: bool,
    selected: bool,
    pixel: Vec2,
    alpha: f32,
    count: usize,
}

enum BadgeMode {
    Full { shown: String, width: f32 },
    Pip,
}

struct ResolvedBadge {
    allied: bool,
    selected: bool,
    pixel: Vec2,
    alpha: f32,
    mode: BadgeMode,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn update(
    mut commands: Commands,
    scene: Res<Scene>,
    edit: Res<Workshop>,
    pilot: Option<Res<pilot::Pilot>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut icons: Option<ResMut<Icons>>,
    scale: Option<Res<UiScale>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    camera: Query<(&Camera, &Transform, &Projection), With<EditorCamera>>,
    mut nodes: Query<
        (
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
            Option<&ComputedNode>,
        ),
        Without<BadgeAccent>,
    >,
    mut accents: Query<&mut BackgroundColor, With<BadgeAccent>>,
    mut labels: Query<(&mut Text, &mut TextColor)>,
    hud_islands: Query<
        (&ComputedNode, &UiGlobalTransform, Option<&InheritedVisibility>),
        (
            Or<(
                With<panel::HitIsland>,
                With<panel::PanelRoot>,
                With<construction::RecipeTooltip>,
            )>,
            Without<panel::LayoutOnly>,
            Without<BadgeAccent>,
        ),
    >,
) {
    let Some(mut icons) = icons.take() else {
        return;
    };
    let ui_scale = scale.as_ref().map_or(1., |s| s.0);
    let active =
        !pilot.as_ref().is_some_and(|p| p.active()) && !lab.as_ref().is_some_and(|l| l.active());
    let mut hud_rects: Vec<[f32; 4]> = Vec::new();
    if active {
        for (c, g, vis) in &hud_islands {
            if vis.is_some_and(|v| !v.get()) {
                continue;
            }
            let half = c.size() * 0.5;
            if half.x <= 0.5 || half.y <= 0.5 {
                continue;
            }
            let pts = [
                -half,
                Vec2::new(half.x, -half.y),
                half,
                Vec2::new(-half.x, half.y),
            ]
            .map(|p| g.affine().transform_point2(p) * c.inverse_scale_factor());
            let lo = pts.into_iter().fold(Vec2::splat(f32::INFINITY), Vec2::min);
            let hi = pts
                .into_iter()
                .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
            if hi.x - lo.x > 1.0 && hi.y - lo.y > 1.0 {
                hud_rects.push([lo.x, lo.y, hi.x, hi.y]);
            }
        }
    }
    let view = camera
        .single()
        .ok()
        .and_then(|(camera, transform, projection)| {
            let Projection::Orthographic(p) = projection else {
                return None;
            };
            let size = camera.logical_viewport_size()? / ui_scale;
            let height = match p.scaling_mode {
                bevy::camera::ScalingMode::FixedVertical { viewport_height } => {
                    viewport_height * p.scale
                }
                _ => p.area.height(),
            };
            if size.y <= 0.0 || !height.is_finite() || height <= 0.0 {
                return None;
            }
            Some((
                camera,
                GlobalTransform::from(*transform),
                size,
                opacity(height / size.y),
            ))
        });
    let visible = active && view.as_ref().is_some_and(|v| v.3 > 0.01);
    if visible {
        while icons.entries.len() < scene.sim.units.len() {
            let entry = spawn_icon(&mut commands, icons.camera, &icons.font);
            icons.entries.push(entry);
        }
        for entry in &mut icons.entries {
            let Some((ref shown, ref mut width)) = entry.measured else {
                continue;
            };
            if let Ok((node, _, _, Some(computed))) = nodes.get(entry.root) {
                if node.display != Display::None && node.width == Val::Auto {
                    let logical_w = computed.size().x * computed.inverse_scale_factor();
                    if logical_w.is_finite() && logical_w >= 28.0 && !shown.is_empty() {
                        *width = logical_w;
                    }
                }
            }
        }
    }
    // Bars are independent of strategic-icon zoom and use the same shared UI
    // camera. Reuse a small pool; completed or offscreen sites cost no draws.
    let construction_view = active && scene.sim.battle_mode();
    let projection = camera.single().ok().and_then(|(camera, transform, _)| {
        Some((
            camera,
            GlobalTransform::from(*transform),
            camera.logical_viewport_size()? / ui_scale,
        ))
    });
    let mut count = 0;
    if construction_view {
        for site in scene.sim.construction_progress_views() {
            let Some((camera, transform, viewport)) = projection.as_ref() else {
                break;
            };
            let anchor = if let Some(id) = site.unit {
                let Some(unit) = scene.sim.units.get(id).filter(|u| u.status.alive) else {
                    continue;
                };
                let base = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
                let height = unit.body.vol.ny as f32 * unit.body.mm as f32
                    / voxel::unit::WORLD_MM as f32;
                base + Vec3::Y * (height + 4.0)
            } else {
                Vec3::from(site.at.map(|v| v as f32)) + Vec3::Y * 18.0
            };
            let Ok(pixel) = camera.world_to_viewport(transform, anchor) else {
                continue;
            };
            let pixel = pixel / ui_scale;
            let bar_rect = [pixel.x - 38.5, pixel.y - 43.0, pixel.x + 38.5, pixel.y - 32.0];
            if pixel.x < -40.0
                || pixel.x > viewport.x + 40.0
                || pixel.y < -50.0
                || pixel.y > viewport.y + 20.0
                || hud_rects
                    .iter()
                    .any(|&h| rects_overlap_with_gap(bar_rect, h, 0.0))
            {
                continue;
            }
            if count == icons.construction.len() {
                let entry = spawn_construction_bar(&mut commands, icons.camera);
                icons.construction.push(entry);
            }
            let (root, segments) = icons.construction[count];
            count += 1;
            if let Ok((mut node, _, _, _)) = nodes.get_mut(root) {
                if node.display != Display::Flex {
                    node.display = Display::Flex;
                }
                let left = px(pixel.x - 38.5);
                if node.left != left {
                    node.left = left;
                }
                let top = px(pixel.y - 43.0);
                if node.top != top {
                    node.top = top;
                }
            }
            let filled = filled_segments(site.delivered, site.required);
            let lit = if site.allied {
                panel::theme::CYAN
            } else {
                panel::theme::DANGER
            };
            for (i, segment) in segments.into_iter().enumerate() {
                if let Ok((_, mut background, _, _)) = nodes.get_mut(segment) {
                    let colour = if i < filled {
                        lit
                    } else {
                        Color::srgb(0.08, 0.14, 0.19)
                    };
                    if background.0 != colour {
                        background.0 = colour;
                    }
                }
            }
        }
    }
    for &(root, _) in icons.construction.iter().skip(count) {
        if let Ok((mut node, _, _, _)) = nodes.get_mut(root) {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
    }

    // 1) Merge nearby same-kind & same-side badges into `КОД ×N` when their boxes overlap.
    // 2) Greedily place labels by tactical priority with +4px gap; losers collapse to 6x6 pips.
    let mut resolved: Vec<Option<ResolvedBadge>> =
        std::iter::repeat_with(|| None).take(icons.entries.len()).collect();
    if visible {
        let mut clusters: Vec<Cluster> = Vec::new();
        icons.cluster_grid.clear_reuse();
        for id in 0..icons.entries.len() {
            let Some((kind, allied, pixel, alpha)) = scene
                .sim
                .units
                .get(id)
                .filter(|u| u.status.alive)
                .and_then(|unit| {
                    let (camera, transform, viewport, alpha) = view.as_ref()?;
                    let base = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
                    let height = unit.body.vol.ny as f32 * unit.body.mm as f32
                        / voxel::unit::WORLD_MM as f32;
                    let at = base + Vec3::Y * (height + 4.0);
                    let pixel = camera.world_to_viewport(transform, at).ok()? / ui_scale;
                    let (pixel, alpha) = if unit.kind == RangeUnitKind::Base && scene.sim.local_colony_base(id) {
                        let (lo, hi) = unit.bounds();
                        let top = [lo[0], hi[0]].into_iter().flat_map(|x| {
                            [lo[2], hi[2]].into_iter().map(move |z| Vec3::new(x as f32, hi[1] as f32, z as f32))
                        }).filter_map(|corner| camera.world_to_viewport(transform, corner).ok())
                            .map(|p| p.y / ui_scale).fold(pixel.y, f32::min);
                        colony_badge(pixel, top, *alpha)
                    } else {
                        (pixel, *alpha)
                    };
                    (pixel.x >= -36.0
                        && pixel.x <= viewport.x + 36.0
                        && pixel.y >= -28.0
                        && pixel.y <= viewport.y + 28.0)
                        .then_some((unit.kind, scene.sim.allied(id), pixel, alpha))
                })
            else {
                continue;
            };
            let selected = edit.selected_units.contains(&id)
                || (edit.selected_units.is_empty() && edit.controlled == Some(id));
            let base_code = badge_label(&scene.sim, id, kind, selected);
            let single_w = single_badge_width(base_code, id, selected);
            let cand_rect = [
                pixel.x - single_w * 0.5,
                pixel.y - 20.0,
                pixel.x + single_w * 0.5,
                pixel.y - 20.0 + BADGE_HEIGHT,
            ];
            if hud_rects
                .iter()
                .any(|&h| rects_overlap_with_gap(cand_rect, h, 0.0))
            {
                continue;
            }
            let mut best_lead: Option<usize> = None;
            icons.cluster_grid.for_each_in(cand_rect, DECONFLICT_GAP, |cl_idx| {
                if best_lead.is_some_and(|best| cl_idx >= best) {
                    return;
                }
                let cl = &clusters[cl_idx];
                if cl.kind != kind
                    || cl.allied != allied
                    || cl.selected != selected
                    || cl.label != base_code
                {
                    return;
                }
                let cl_rect = cluster_rect(cl);
                if rects_overlap_with_gap(cl_rect, cand_rect, DECONFLICT_GAP) {
                    best_lead = Some(cl_idx);
                }
            });
            if let Some(lead_idx) = best_lead {
                let lead = &mut clusters[lead_idx];
                lead.count += 1;
                lead.selected |= selected;
                // Re-index if cluster width grew across a cell boundary (`×2`, `×10`, ...).
                let grown_rect = cluster_rect(lead);
                icons.cluster_grid.insert(lead_idx, grown_rect, DECONFLICT_GAP);
                continue;
            }
            let cl_idx = clusters.len();
            clusters.push(Cluster {
                id,
                label: base_code,
                kind,
                allied,
                selected,
                pixel,
                alpha,
                count: 1,
            });
            icons.cluster_grid.insert(cl_idx, cand_rect, DECONFLICT_GAP);
        }

        clusters.sort_by_key(|cl| {
            (
                priority_rank(cl.kind, cl.allied, cl.selected),
                std::cmp::Reverse(cl.count),
                cl.id,
            )
        });

        let has_selection = edit.controlled.is_some() || !edit.selected_units.is_empty();
        let cursor = windows.single().ok().and_then(Window::cursor_position).map(|p| p / ui_scale);
        let mut placed: Vec<[f32; 4]> = Vec::with_capacity(clusters.len());
        icons.placed_grid.clear_reuse();
        let dense = clusters.len() > 8;
        let mut named = [[false; RangeUnitKind::ALL.len()]; 2];
        for cl in clusters {
            let base_name = cl.label;
            let key = (usize::from(cl.allied), cl.kind.index());
            let near_marker = cursor.is_some_and(|p|
                (p.x - cl.pixel.x).abs() <= 18. && (cl.pixel.y - p.y - 8.).abs() <= 16.);
            let abbreviated = dense && cl.count > 1 && named[key.0][key.1] && !cl.selected && !near_marker;
            let shown = if abbreviated {
                format!("×{}", cl.count)
            } else if cl.count > 1 {
                format!("{base_name} ×{}", cl.count)
            } else if cl.selected {
                format!("{base_name} {:02}", cl.id + 1)
            } else {
                base_name.to_owned()
            };
            let width = icons.entries[cl.id]
                .measured
                .as_ref()
                .filter(|(prev_text, _)| *prev_text == shown)
                .map_or_else(|| estimate_badge_width(&shown), |(_, w)| *w);
            let rect = [
                cl.pixel.x - width * 0.5,
                cl.pixel.y - 20.0,
                cl.pixel.x + width * 0.5,
                cl.pixel.y - 20.0 + BADGE_HEIGHT,
            ];
            if view.as_ref().is_some_and(|(_, _, viewport, _)| rect[0] < 0. || rect[1] < 0. || rect[2] > viewport.x || rect[3] > viewport.y)
                || hud_rects.iter().any(|&h| rects_overlap_with_gap(rect, h, 0.0))
            {
                continue;
            }
            let mut overlaps = false;
            icons.placed_grid.for_each_in(rect, DECONFLICT_GAP, |p_idx| {
                if !overlaps && rects_overlap_with_gap(rect, placed[p_idx], DECONFLICT_GAP) {
                    overlaps = true;
                }
            });
            let hovered = cursor.is_some_and(|p|
                p.x >= rect[0] - 3. && p.x <= rect[2] + 3.
                    && p.y >= rect[1] - 3. && p.y <= cl.pixel.y + 5.);
            let quiet = has_selection && !cl.selected && cl.allied && cl.count == 1 && !hovered;
            let mode = if overlaps || quiet {
                BadgeMode::Pip
            } else {
                let p_idx = placed.len();
                placed.push(rect);
                icons.placed_grid.insert(p_idx, rect, DECONFLICT_GAP);
                if !abbreviated { named[key.0][key.1] = true; }
                BadgeMode::Full { shown, width }
            };
            resolved[cl.id] = Some(ResolvedBadge {
                allied: cl.allied,
                selected: cl.selected,
                pixel: cl.pixel,
                alpha: cl.alpha,
                mode,
            });
        }
    }

    for (id, entry) in icons.entries.iter_mut().enumerate() {
        let Ok((mut node, mut background, mut border, _)) = nodes.get_mut(entry.root) else {
            continue;
        };
        let Some(badge) = resolved.get_mut(id).and_then(Option::take) else {
            entry.measured = None;
            if node.display != Display::None {
                node.display = Display::None;
            }
            continue;
        };
        if node.display != Display::Flex {
            node.display = Display::Flex;
        }
        match badge.mode {
            BadgeMode::Full { shown, width } => {
                if entry
                    .measured
                    .as_ref()
                    .is_none_or(|(prev, _)| *prev != shown)
                {
                    entry.measured = Some((shown.clone(), width));
                }
                let left = px(badge.pixel.x - width * 0.5);
                let top = px(badge.pixel.y - 20.0);
                let min_w = px(30.0);
                let h = px(BADGE_HEIGHT);
                let pad = UiRect::horizontal(px(4.0));
                if node.left != left {
                    node.left = left;
                }
                if node.top != top {
                    node.top = top;
                }
                if node.min_width != min_w {
                    node.min_width = min_w;
                }
                if node.width != Val::Auto {
                    node.width = Val::Auto;
                }
                if node.height != h {
                    node.height = h;
                }
                if node.padding != pad {
                    node.padding = pad;
                }

                let bg_alpha = if badge.selected {
                    0.62
                } else if !badge.allied {
                    0.78
                } else {
                    0.48
                };
                let bg = Color::srgba(0.020, 0.044, 0.070, bg_alpha * badge.alpha);
                if background.0 != bg {
                    background.0 = bg;
                }
                let frame_ink = if badge.selected {
                    panel::theme::CYAN.with_alpha(0.95 * badge.alpha)
                } else if badge.allied {
                    panel::theme::INSTRUMENT.with_alpha(0.26 * badge.alpha)
                } else {
                    panel::theme::DANGER.with_alpha(0.60 * badge.alpha)
                };
                let frame = BorderColor::all(frame_ink);
                if *border != frame {
                    *border = frame;
                }
                if let Ok(mut accent_bg) = accents.get_mut(entry.accent) {
                    let want = if !badge.allied {
                        panel::theme::DANGER.with_alpha(0.95 * badge.alpha)
                    } else {
                        Color::NONE
                    };
                    if accent_bg.0 != want {
                        accent_bg.0 = want;
                    }
                }
                if let Ok((mut text, mut colour)) = labels.get_mut(entry.label) {
                    if text.0 != shown {
                        text.0 = shown;
                    }
                    let ink = if badge.selected {
                        Color::WHITE.with_alpha(badge.alpha)
                    } else if badge.allied {
                        panel::theme::CYAN.with_alpha(0.90 * badge.alpha)
                    } else {
                        panel::theme::DANGER_TEXT.with_alpha(badge.alpha)
                    };
                    if colour.0 != ink {
                        colour.0 = ink;
                    }
                }
            }
            BadgeMode::Pip => {
                entry.measured = None;
                let left = px(badge.pixel.x - 3.0);
                let top = px(badge.pixel.y - 14.0);
                let pip = px(6.0);
                if node.left != left {
                    node.left = left;
                }
                if node.top != top {
                    node.top = top;
                }
                if node.min_width != pip {
                    node.min_width = pip;
                }
                if node.width != pip {
                    node.width = pip;
                }
                if node.height != pip {
                    node.height = pip;
                }
                if node.padding != UiRect::ZERO {
                    node.padding = UiRect::ZERO;
                }

                let bg = if badge.selected {
                    Color::WHITE.with_alpha(0.95 * badge.alpha)
                } else if badge.allied {
                    panel::theme::CYAN.with_alpha(0.86 * badge.alpha)
                } else {
                    panel::theme::DANGER.with_alpha(0.90 * badge.alpha)
                };
                if background.0 != bg {
                    background.0 = bg;
                }
                let frame = BorderColor::all(if badge.selected {
                    panel::theme::CYAN.with_alpha(0.95 * badge.alpha)
                } else {
                    Color::srgba(0.012, 0.028, 0.044, 0.88 * badge.alpha)
                });
                if *border != frame {
                    *border = frame;
                }
                if let Ok(mut accent_bg) = accents.get_mut(entry.accent) {
                    if accent_bg.0 != Color::NONE {
                        accent_bg.0 = Color::NONE;
                    }
                }
                if let Ok((mut text, _)) = labels.get_mut(entry.label) {
                    if !text.0.is_empty() {
                        text.0.clear();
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
    fn construction_segments_are_bounded_and_handle_zero_cost() {
        assert_eq!(filled_segments(0, 100), 0);
        assert_eq!(filled_segments(49, 100), 4);
        assert_eq!(filled_segments(100, 100), 10);
        assert_eq!(filled_segments(u64::MAX, 1), 10);
        assert_eq!(filled_segments(0, 0), 0);
    }
    #[test]
    fn colony_badge_clears_projected_crown_and_retains_zoom_fade() {
        let centre = Vec2::new(602., 340.);
        let (anchor, ink) = colony_badge(centre, 309., 0.22);
        assert_eq!(anchor, Vec2::new(602., 305.));
        assert!(anchor.y - 20. + BADGE_HEIGHT < 309.);
        assert_eq!(ink, 1.);
        assert_eq!(colony_badge(centre, 342., 0.).1, 0.);
        assert!(colony_badge(centre, 348., 0.07).1 < 1.);
    }
    #[test]
    fn icons_fade_with_zoom_and_identify_every_unit() {
        assert_eq!(opacity(0.3), 0.0);
        assert!(opacity(0.7) > 0.0 && opacity(0.7) < 1.0);
        assert_eq!(opacity(1.0), 1.0);
        assert_eq!(designation(RangeUnitKind::Walker04), "ШАГ·3");
        for kind in RangeUnitKind::ALL {
            assert!(!designation(kind).is_empty());
        }
        assert_ne!(
            designation(RangeUnitKind::Spider),
            designation(RangeUnitKind::Tank)
        );
    }

    #[test]
    fn native_badges_and_construction_bars_follow_world_anchors_at_ui_scale_two() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [1536, 256, 1536];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [1400, 16, 1400];
        layout.clear_min = [1, 1];
        layout.clear_max = [1535, 1535];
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
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [500, 16, 500],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [1400, 16, 1400],
                weapon: None,
            },
        ];
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.start_battle().unwrap();
        let edit = Workshop::new(Some(layout), false);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.insert_resource(UiScale(1.));
        let window = app
            .world_mut()
            .spawn(Window {
                resolution: (1920, 1080).into(),
                ..default()
            })
            .id();
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .create_construction_site(RangeUnitKind::TurretT1, true, [900, 16, 900])
            .is_some());
        let ui_camera = app.world_mut().spawn(Camera2d).id();
        setup(&mut app.world_mut().commands(), ui_camera, &TextFont::default());
        let mut camera = Camera::default();
        camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
            physical_size: UVec2::new(1920, 1080),
            scale_factor: 1.,
        });
        camera.computed.clip_from_view =
            Mat4::orthographic_rh(-2200., 2200., -1237.5, 1237.5, 0.1, 10000.);
        let transform = Transform::from_xyz(1550., 1500., 1950.)
            .looking_at(Vec3::new(550., 100., 550.), Vec3::Y);
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: 2475.,
            },
            ..OrthographicProjection::default_3d()
        });
        let camera_entity = app
            .world_mut()
            .spawn((EditorCamera, camera, transform, projection))
            .id();
        app.add_systems(PostUpdate, update);
        let half_w = estimate_badge_width(designation(RangeUnitKind::Tank)) * 0.5;
        for (width, height, ui_scale) in [(1920, 1080, 1.), (3840, 2160, 2.), (1920, 1080, 1.)] {
            app.world_mut().get_mut::<Window>(window).unwrap().resolution = (width, height).into();
            app.world_mut().resource_mut::<UiScale>().0 = ui_scale;
            app.world_mut()
                .get_mut::<Camera>(camera_entity)
                .unwrap()
                .computed
                .target_info = Some(bevy::camera::RenderTargetInfo {
                physical_size: UVec2::new(width, height),
                scale_factor: 1.,
            });
            app.update();
            app.update();
            assert_eq!(
                app.world().resource::<UiScale>().0,
                ui_scale,
                "exercise the real panel scale"
            );
            let scene = app.world().resource::<Scene>();
            let unit = &scene.sim.units[0];
            let anchor = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32))
                + Vec3::Y
                    * (unit.body.vol.ny as f32 * unit.body.mm as f32
                        / voxel::unit::WORLD_MM as f32
                        + 4.);
            let camera = app.world().get::<Camera>(camera_entity).unwrap();
            let gt = GlobalTransform::from(transform);
            let expected = camera.world_to_viewport(&gt, anchor).unwrap() / ui_scale;
            let icons = app.world().resource::<Icons>();
            assert!(!icons.entries.is_empty());
            let node = app.world().get::<Node>(icons.entries[0].root).unwrap();
            assert_eq!(node.display, Display::Flex);
            assert_eq!(
                (node.left, node.top),
                (px(expected.x - half_w), px(expected.y - 20.)),
                "unit badge at UI scale {ui_scale}"
            );
            assert_eq!(
                app.world().get::<Text>(icons.entries[0].label).unwrap().0,
                designation(RangeUnitKind::Tank),
                "unit badge label at UI scale {ui_scale}"
            );
            let label_font = app.world().get::<TextFont>(icons.entries[0].label).unwrap();
            assert_eq!(label_font.font_size, FontSize::Px(12.0));
            let enemy_accent = app
                .world()
                .get::<BackgroundColor>(icons.entries[1].accent)
                .unwrap();
            assert!(
                enemy_accent.0.to_linear().alpha > 0.5,
                "enemy badge must carry 2px DANGER accent"
            );

            assert_eq!(icons.construction.len(), 1);
            let site = scene.sim.construction_progress_views().next().unwrap();
            assert!(site.unit.is_none());
            let expected = camera
                .world_to_viewport(&gt, Vec3::from(site.at.map(|v| v as f32)) + Vec3::Y * 18.)
                .unwrap()
                / ui_scale;
            let node = app.world().get::<Node>(icons.construction[0].0).unwrap();
            assert_eq!(node.display, Display::Flex);
            assert_eq!(
                (node.left, node.top),
                (px(expected.x - 38.5), px(expected.y - 43.)),
                "construction bar at UI scale {ui_scale}"
            );
            let (badge, bar) = (icons.entries[0].root, icons.construction[0].0);
            let badge_tick = app.world().entity(badge).get_ref::<Node>().unwrap().last_changed();
            let bar_tick = app.world().entity(bar).get_ref::<Node>().unwrap().last_changed();
            app.update();
            assert_eq!(
                app.world().entity(badge).get_ref::<Node>().unwrap().last_changed(),
                badge_tick,
                "stationary badge dirtied layout at UI scale {ui_scale}"
            );
            assert_eq!(
                app.world().entity(bar).get_ref::<Node>().unwrap().last_changed(),
                bar_tick,
                "stationary construction bar dirtied layout at UI scale {ui_scale}"
            );
        }
    }

    #[test]
    fn overlapping_badges_merge_same_kind_and_collapse_lower_priority_into_pips() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [1536, 256, 1536];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [1400, 16, 1400];
        layout.clear_min = [1, 1];
        layout.clear_max = [1535, 1535];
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
        // Two nearby Tanks (merge into ТАНК ×2) right next to a selected Commander (collapses tank cluster to 6x6 pip).
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [500, 16, 500],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [590, 16, 500],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Commander,
                allied: true,
                at: [545, 16, 580],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [1400, 16, 1400],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.selected_units = vec![2];
        edit.controlled = Some(2);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.insert_resource(UiScale(1.));
        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });
        let ui_camera = app.world_mut().spawn(Camera2d).id();
        setup(&mut app.world_mut().commands(), ui_camera, &TextFont::default());
        let mut camera = Camera::default();
        camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
            physical_size: UVec2::new(1920, 1080),
            scale_factor: 1.,
        });
        camera.computed.clip_from_view =
            Mat4::orthographic_rh(-2200., 2200., -1237.5, 1237.5, 0.1, 10000.);
        let transform = Transform::from_xyz(1550., 1500., 1950.)
            .looking_at(Vec3::new(550., 100., 550.), Vec3::Y);
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: 2475.,
            },
            ..OrthographicProjection::default_3d()
        });
        app.world_mut()
            .spawn((EditorCamera, camera, transform, projection));
        app.add_systems(PostUpdate, update);
        app.update();
        app.update();

        let icons = app.world().resource::<Icons>();
        // Unit 1 merged into unit 0 -> hidden.
        assert_eq!(
            app.world().get::<Node>(icons.entries[1].root).unwrap().display,
            Display::None
        );
        // Unit 2 (selected Commander) wins priority -> full badge with WHITE text and CYAN frame.
        let tank_node = app.world().get::<Node>(icons.entries[2].root).unwrap();
        assert_eq!(tank_node.display, Display::Flex);
        assert_eq!(tank_node.width, Val::Auto);
        assert_eq!(
            app.world().get::<Text>(icons.entries[2].label).unwrap().0,
            format!("{} 03", super::super::unit_names::names(RangeUnitKind::Commander).full)
        );
        // Unit 0 (drone cluster overlapping Tank) collapses to 6x6 pip with empty text.
        let drone_node = app.world().get::<Node>(icons.entries[0].root).unwrap();
        assert_eq!(drone_node.display, Display::Flex);
        assert_eq!((drone_node.width, drone_node.height), (px(6.0), px(6.0)));
        assert!(app
            .world()
            .get::<Text>(icons.entries[0].label)
            .unwrap()
            .0
            .is_empty());
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_bodies_keep_localized_strategic_badge_labels() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [768, 256, 768];
        layout.gun = [64, 16, 64];
        layout.target = [400, 16, 400];
        layout.clear_min = [1, 1];
        layout.clear_max = [767, 767];
        layout.idle_enemies = true;
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [160, 16, 160],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                allied: true,
                at: [480, 16, 480],
                weapon: None,
            },
        ];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [768, 256, 768],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [768, 16, 768],
                material: 1,
            },
        ];
        layout.ready = None;
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        for (id, kind) in [(0, RangeUnitKind::Tank), (1, RangeUnitKind::KilFactoryT1)] {
            assert!(sim_core::blast::foundry::registered(kind));
            assert!(crate::unit_names::picture(&sim, id).is_some());
            assert!(crate::unit_names::custom_picture(&sim, id).is_none());
            assert_eq!(badge_label(&sim, id, kind, false), badge_name(kind, false));
            assert_eq!(badge_label(&sim, id, kind, true), badge_name(kind, true));
        }
    }

    #[test]
    fn screen_rect_grid_matches_naive_overlap_on_dense_500_badge_field() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 33) as f32) / ((1u64 << 31) as f32)
        };
        let mut placed: Vec<[f32; 4]> = Vec::new();
        let mut grid = ScreenRectGrid::default();
        for _ in 0..500 {
            let x = next() * 1920.0;
            let y = next() * 1080.0;
            let w = 36.0 + next() * 72.0;
            let rect = [x - w * 0.5, y - 20.0, x + w * 0.5, y - 20.0 + BADGE_HEIGHT];
            let naive = placed
                .iter()
                .any(|&other| rects_overlap_with_gap(rect, other, DECONFLICT_GAP));
            let mut indexed = false;
            grid.for_each_in(rect, DECONFLICT_GAP, |i| {
                if !indexed && rects_overlap_with_gap(rect, placed[i], DECONFLICT_GAP) {
                    indexed = true;
                }
            });
            assert_eq!(indexed, naive);
            if !indexed {
                let idx = placed.len();
                placed.push(rect);
                grid.insert(idx, rect, DECONFLICT_GAP);
            }
        }
        assert!(placed.len() > 100);

        // Ensure >512 cells (typical 1080p/1440p/4K viewports span 600..2200 cells) retain
        // allocated Vec capacities across frames instead of dropping the map every frame,
        // while pathological >4096-cell grids still clear cleanly.
        for cy in 0..36 {
            for cx in 0..24 {
                grid.insert(0, [cx as f32 * 128.0 + 4.0, cy as f32 * 32.0 + 4.0, cx as f32 * 128.0 + 20.0, cy as f32 * 32.0 + 20.0], 0.0);
            }
        }
        let retained_cells = grid.cells.len();
        assert!(retained_cells > 800 && retained_cells <= 4096);
        grid.clear_reuse();
        assert_eq!(grid.cells.len(), retained_cells);
        assert!(grid.cells.values().all(|v| v.is_empty() && v.capacity() >= 1));

        for k in 0..4200 {
            grid.cells.entry((k, 999)).or_default().push(0);
        }
        assert!(grid.cells.len() > 4096);
        grid.clear_reuse();
        assert!(grid.cells.is_empty());
    }
}
