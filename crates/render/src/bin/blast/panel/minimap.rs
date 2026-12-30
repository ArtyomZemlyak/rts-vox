//! A map of actual terrain columns; clicking changes the existing camera pan.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::math::Rot2;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::time::Real;
use bevy::ui::FocusPolicy;
use std::time::Duration;

const TERRAIN_REFRESH_COOLDOWN: Duration = Duration::from_millis(250);
const TERRAIN_ROWS_PER_FRAME: u32 = 8;

const INITIAL_MARKER_POOL: usize = 96;
const SURVEY_START: usize = modding::range::MAX_RANGE_UNITS + 2;
#[derive(Component)]
pub(crate) struct RadarLabel(usize);

#[derive(Component, Default)]
pub struct MiniMap {
    published: Option<TerrainKey>,
    next_refresh: Duration,
    pending: Option<TerrainBuild>,
    marker_cap: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TerrainKey {
    generation: u64,
    side: u32,
    revision: u64,
    rail_sig: u64,
}

fn minimap_rail_signature(sim: &BlastRange) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    if let Some(pr) = sim.published_rail.as_ref() {
        mix(pr.sections.len() as u64);
        for s in &pr.sections {
            // Omit `build_permille` (`P2-9`): minimap renders track state & geometry only,
            // preventing full terrain minimap rebakes every 250 ms during progressive construction.
            mix(u64::from(s.id)
                | ((s.kind as u64) << 16)
                | ((s.state as u64) << 24)
                | (u64::from(s.lanes) << 32)
                | ((s.samples.len() as u64) << 40));
        }
    } else if let Some(r) = sim.rails.as_ref() {
        for (sid, sec_opt) in r.sections.iter().enumerate() {
            if let Some(s) = sec_opt {
                let lanes = r
                    .edges
                    .get(usize::from(s.edge))
                    .and_then(|e| e.as_ref())
                    .map_or(1u64, |e| u64::from(e.lanes));
                mix((sid as u64)
                    | ((s.kind as u64) << 16)
                    | ((s.state as u64) << 24)
                    | (lanes << 32)
                    | ((s.s1.to_int_trunc().max(0) as u64) << 40));
            }
        }
    }
    h
}

fn rasterize_rails_overlay(pixels: &mut [u8], side: u32, sim: &BlastRange) {
    let sx = sim.size()[0].max(1) as f32;
    let sz = sim.size()[2].max(1) as f32;
    let side_i = side as i32;
    let mut plot = |x: i32, y: i32, rgba: [u8; 4]| {
        if x < 0 || y < 0 || x >= side_i || y >= side_i {
            return;
        }
        let idx = ((y as u32 * side + x as u32) * 4) as usize;
        if idx + 3 < pixels.len() {
            pixels[idx..idx + 4].copy_from_slice(&rgba);
        }
    };
    let mut draw_line = |a: [i32; 3], b: [i32; 3], color: [u8; 4], dashed: bool, dash_phase: &mut i32| {
        let x0 = ((a[0] as f32 / sx) * side as f32).round() as i32;
        let y0 = ((a[2] as f32 / sz) * side as f32).round() as i32;
        let x1 = ((b[0] as f32 / sx) * side as f32).round() as i32;
        let y1 = ((b[2] as f32 / sz) * side as f32).round() as i32;
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for step in 0..=steps {
            let phase = *dash_phase;
            *dash_phase = dash_phase.wrapping_add(1);
            if dashed && (phase & 7) >= 4 {
                continue;
            }
            let x = x0 + (x1 - x0) * step / steps;
            let y = y0 + (y1 - y0) * step / steps;
            plot(x, y, color);
            plot(x + 1, y, color);
            plot(x, y + 1, color);
            plot(x + 1, y + 1, color);
        }
    };
    let section_color = |kind: sim_core::blast::rail::SectionKind, state: sim_core::blast::rail::SectionState| -> ([u8; 4], bool) {
        use sim_core::blast::rail::{SectionKind, SectionState};
        if matches!(state, SectionState::Broken | SectionState::Damaged) {
            return ([240, 78, 66, 255], false);
        }
        match kind {
            SectionKind::Bridge => ([242, 188, 92, 255], false),
            SectionKind::Trench => ([108, 218, 174, 255], false),
            SectionKind::Tunnel => ([92, 206, 250, 255], true),
            SectionKind::Surface => ([206, 218, 228, 255], false),
        }
    };
    if let Some(pr) = sim.published_rail.as_ref() {
        for sec in &pr.sections {
            let (col, dashed) = section_color(sec.kind, sec.state);
            let mut dash_phase = 0i32;
            for pair in sec.samples.windows(2) {
                draw_line(pair[0].0, pair[1].0, col, dashed, &mut dash_phase);
            }
        }
    } else if let Some(r) = sim.rails.as_ref() {
        let pr = r.publish(&sim.matter.economy.ledger);
        for sec in &pr.sections {
            let (col, dashed) = section_color(sec.kind, sec.state);
            let mut dash_phase = 0i32;
            for pair in sec.samples.windows(2) {
                draw_line(pair[0].0, pair[1].0, col, dashed, &mut dash_phase);
            }
        }
    }
}

impl MiniMap {
    fn refresh(&mut self, sim: &BlastRange, key: TerrainKey, now: Duration) -> Option<Vec<u8>> {
        let new_texture = self.published.is_none_or(|old| {
            old.generation != key.generation || old.side != key.side
        });
        if new_texture {
            self.pending = None;
        } else if self.pending.is_none()
            && (self.published == Some(key) || now < self.next_refresh)
        {
            return None;
        }

        // Finish the in-flight sweep even during sustained edits. Keep the
        // starting revision so later edits schedule a follow-up sweep.
        let build = self.pending.get_or_insert_with(|| TerrainBuild::new(key));
        let rows = if new_texture {
            key.side * 3
        } else {
            TERRAIN_ROWS_PER_FRAME
        };
        if !build.advance(sim, rows) {
            return None;
        }
        let mut build = self.pending.take().unwrap();
        rasterize_rails_overlay(&mut build.pixels, key.side, sim);
        self.published = Some(build.key);
        self.next_refresh = now + TERRAIN_REFRESH_COOLDOWN;
        Some(build.pixels)
    }
}

#[derive(Component)]
pub struct MiniRoot;
#[derive(Component)]
pub struct Marker(usize);
#[derive(Component)]
pub struct ViewEdge {
    index: usize,
    thickness: f32,
}
const MAP_PIXELS: f32 = 142.0;
// A clipped quadrilateral has at most eight sides. Two more strokes form the heading chevron.
const FOOTPRINT_EDGES: usize = 8;

fn texture_side(ui_scale: f32) -> u32 {
    (MAP_PIXELS * ui_scale.max(1.0)).round().clamp(142.0, 284.0) as u32
}
pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    commands
        .spawn((
            MiniRoot,
            optical_ui::Rail,
            PanelRoot,
            theme::Style::Pixel,
            bevy::ui::RelativeCursorPosition::default(),
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                bottom: px(16),
                width: px(154),
                height: px(154),
                padding: UiRect::all(px(5)),
                flex_direction: FlexDirection::Column,
                border: UiRect::ZERO,
                ..default()
            },
            BackgroundColor(theme::PANEL),
            BorderColor::all(Color::NONE),
            UiTargetCamera(camera),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 7.0, Color::srgba(0.72, 0.84, 0.90, 0.38));
            for (i,left) in [5., 51., 96.].into_iter().enumerate() {
                p.spawn((
                    RadarLabel(i),
                    Text::new(if i==0 {"РАДАР"} else {""}),
                    TextFont {font_size: FontSize::Px(12.),..font.clone()},
                    TextColor(theme::INSTRUMENT),
                    TextLayout::no_wrap(),
                    bevy::text::LetterSpacing::Px(1.2),
                    Node {position_type: PositionType::Absolute, left:px(left), top:px(-18),..default()},
                    Pickable::IGNORE,
                ));
            }
            for i in 0..12 {
                p.spawn((Node {position_type:PositionType::Absolute,left:px(6.+i as f32*12.),bottom:px(-3),width:px(1),height:px(if i%3==0 {4.} else {2.}),..default()},BackgroundColor(theme::INSTRUMENT.with_alpha(0.25)),Pickable::IGNORE));
            }
            p.spawn((
                Button,
                ImageNode::default(),
                MiniMap {
                    marker_cap: INITIAL_MARKER_POOL,
                    ..default()
                },
                bevy::ui::RelativeCursorPosition::default(),
                Node {
                    width: px(MAP_PIXELS),
                    height: px(MAP_PIXELS),
                    overflow: Overflow::clip(),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::all(theme::FRAME),
            ))
            .with_children(|p| {
                // Two strokes keep the view outline legible over both pale
                // roads and dark woods. They pass clicks through to the map.
                for index in 0..FOOTPRINT_EDGES + 2 {
                    let heading = index >= FOOTPRINT_EDGES;
                    for (thickness, color) in [
                        (if heading { 4.0 } else { 3.0 }, Color::srgba(0.010, 0.026, 0.040, 0.92)),
                        (if heading { 2.0 } else { 1.0 }, if heading { theme::TEXT } else { theme::CYAN.with_alpha(0.92) }),
                    ] {
                        p.spawn((
                            ViewEdge { index, thickness },
                            FocusPolicy::Pass,
                            Pickable::IGNORE,
                            UiTransform::default(),
                            Node {
                                position_type: PositionType::Absolute,
                                display: Display::None,
                                height: px(thickness),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    }
                }
                let initial = INITIAL_MARKER_POOL.min(modding::range::MAX_RANGE_UNITS);
                for i in (SURVEY_START..SURVEY_START + colony::guide::DOTS)
                    .chain(0..initial)
                    .chain([modding::range::MAX_RANGE_UNITS, modding::range::MAX_RANGE_UNITS + 1])
                {
                    p.spawn((
                        Marker(i),
                        ZIndex(0),
                        Outline::new(px(0), px(1), theme::CYAN),
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            width: px(4),
                            height: px(4),
                            border: UiRect::ZERO,
                            ..default()
                        },
                        BackgroundColor(theme::CYAN),
                        BorderColor::all(Color::NONE),
                    ));
                }
            });
            // Compass north tick rendered above the map texture (non-interactive).
            p.spawn((
                ZIndex(2),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(69),
                    top: px(7),
                    padding: UiRect::axes(px(4), px(0)),
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.012, 0.028, 0.044, 0.86)),
                BorderColor::all(theme::CYAN.with_alpha(0.55)),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new("N"),
                    TextFont { font_size: FontSize::Px(12.0), ..theme::data_font(font) },
                    TextColor(theme::CYAN),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            });
        });
}

/// Intersect the current orthographic frustum with the range's ground plane.
/// The four resulting corners preserve camera orbit and pitch on the map.
fn ground_footprint(
    transform: &Transform,
    projection: &Projection,
    viewport: Vec2,
    ground: f32,
) -> Option<[Vec2; 4]> {
    let Projection::Orthographic(ortho) = projection else {
        return None;
    };
    let bevy::camera::ScalingMode::FixedVertical { viewport_height } = ortho.scaling_mode else {
        return None;
    };
    if viewport.x <= 0.0 || viewport.y <= 0.0 {
        return None;
    }
    let height = viewport_height * ortho.scale;
    let width = height * viewport.x / viewport.y;
    let right = transform.rotation * Vec3::X;
    let up = transform.rotation * Vec3::Y;
    let forward = transform.rotation * Vec3::NEG_Z;
    if forward.y >= -0.01 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let (x, y) = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)][i];
        let origin = transform.translation + right * (x * width * 0.5) + up * (y * height * 0.5);
        let point = origin + forward * ((ground - origin.y) / forward.y);
        Vec2::new(point.x, point.z)
    }))
}

/// Clip a projected view against the unit square of the tactical map.
/// A four-corner view can yield up to eight edges after clipping.
fn clip_to_map(corners: [Vec2; 4]) -> Vec<Vec2> {
    let mut polygon = corners.to_vec();
    for (axis, limit, greater) in [
        (0, 0.0, true),
        (0, 1.0, false),
        (1, 0.0, true),
        (1, 1.0, false),
    ] {
        if polygon.is_empty() {
            break;
        }
        let mut next = Vec::with_capacity(8);
        let mut previous = *polygon.last().unwrap();
        let mut was_inside = if greater {
            previous[axis] >= limit
        } else {
            previous[axis] <= limit
        };
        for current in polygon.iter().copied() {
            let inside = if greater {
                current[axis] >= limit
            } else {
                current[axis] <= limit
            };
            if inside != was_inside {
                let t = (limit - previous[axis]) / (current[axis] - previous[axis]);
                next.push(previous.lerp(current, t));
            }
            if inside {
                next.push(current);
            }
            previous = current;
            was_inside = inside;
        }
        polygon = next;
    }
    polygon
        .into_iter()
        .map(|p| p.clamp(Vec2::ZERO, Vec2::ONE))
        .collect()
}

fn heading_chevron(polygon: &[Vec2], direction: Vec2) -> Option<[Vec2; 3]> {
    if polygon.len() < 3 { return None; }
    let forward = direction.try_normalize()?;
    let centre = polygon.iter().copied().sum::<Vec2>() / polygon.len() as f32;
    // Intersect the heading ray with the visible footprint, including when the camera sees beyond the map.
    let mut distance = f32::INFINITY;
    for (&a, &b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let edge = b - a;
        let det = forward.perp_dot(edge);
        if det.abs() < 0.0001 { continue; }
        let offset = a - centre;
        let t = offset.perp_dot(edge) / det;
        let u = offset.perp_dot(forward) / det;
        if t >= 0.0 && (-0.001..=1.001).contains(&u) { distance = distance.min(t); }
    }
    if !distance.is_finite() || distance < 2.0 { return None; }
    let tip = centre + forward * (distance - (distance * 0.15).min(3.0));
    let length = (distance * 0.65).min(8.0);
    let base = tip - forward * length;
    let side = forward.perp() * (length * 0.65);
    Some([base - side, tip, base + side])
}

pub fn update_view(
    snapshot: Res<super::super::ui_snapshot::UiSnapshot>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &Transform, &Projection), With<GasCamera>>,
    mut edges: Query<(&ViewEdge, &mut Node, &mut UiTransform)>,
    mut previous: Local<(Vec<Vec2>, Option<[Vec2; 3]>)>,
) {
    let Some((camera, transform, projection)) = cameras.iter().next() else {
        return;
    };
    let viewport = camera
        .logical_viewport_size()
        .or_else(|| {
            windows
                .single()
                .ok()
                .map(|w| Vec2::new(w.width(), w.height()))
        })
        .unwrap_or(Vec2::new(1600.0, 900.0));
    let Some(view) = &snapshot.view else { return };
    let size = view.size;
    let corners = ground_footprint(transform, projection, viewport, view.ground_level as f32)
        .map(|corners| corners.map(|p| Vec2::new(p.x / size[0] as f32, p.y / size[2] as f32)));
    let pixels: Vec<Vec2> = corners.map(clip_to_map).unwrap_or_default()
        .into_iter().map(|p| p * MAP_PIXELS).collect();
    let heading = corners.and_then(|c| heading_chevron(&pixels, (c[0] - c[3]) + (c[1] - c[2])));
    if heading == previous.1 && pixels.len() == previous.0.len()
        && pixels
            .iter()
            .zip(previous.0.iter())
            .all(|(a, b)| a.distance_squared(*b) < 0.04)
    {
        return;
    }
    for (edge, mut node, mut transform) in &mut edges {
        let segment = if edge.index >= FOOTPRINT_EDGES {
            let i = edge.index - FOOTPRINT_EDGES;
            heading.map(|h| (h[i], h[i + 1]))
        } else if pixels.len() >= 3 && edge.index < pixels.len() {
            Some((pixels[edge.index], pixels[(edge.index + 1) % pixels.len()]))
        } else { None };
        let Some((start, end)) = segment else {
            if node.display != Display::None { node.display = Display::None; }
            continue;
        };
        let delta = end - start;
        let length = delta.length();
        let middle = (start + end) * 0.5;
        node.display = Display::Flex;
        node.left = px(middle.x - length * 0.5);
        node.top = px(middle.y - edge.thickness * 0.5);
        node.width = px(length);
        transform.rotation = Rot2::radians(delta.y.atan2(delta.x));
    }
    *previous = (pixels, heading);
}
struct TerrainBuild {
    key: TerrainKey,
    row: u32,
    raw_heights: Vec<f32>,
    surfaces: Vec<([u8; 3], bool)>,
    heights: Vec<f32>,
    pixels: Vec<u8>,
}

impl TerrainBuild {
    fn new(key: TerrainKey) -> Self {
        let total = (key.side * key.side) as usize;
        Self {
            key,
            row: 0,
            raw_heights: vec![0.0; total],
            surfaces: vec![([0; 3], false); total],
            heights: vec![0.0; total],
            pixels: Vec::with_capacity(total * 4),
        }
    }

    fn advance(&mut self, sim: &BlastRange, budget: u32) -> bool {
        let side = self.key.side;
        let size = sim.size();
        if size.contains(&0) {
            self.pixels.resize((side * side * 4) as usize, 0);
            return true;
        }
        let end = (self.row + budget).min(side * 3);
        for row in self.row..end {
            if row < side {
                self.sample_row(sim, size, row);
            } else if row < 2 * side {
                self.smooth_row(row - side);
            } else {
                self.shade_row(row - 2 * side);
            }
        }
        self.row = end;
        end == side * 3
    }

    fn sample_row(&mut self, sim: &BlastRange, size: [u32; 3], gz: u32) {
        let side = self.key.side;
        const SOIL: [u8; 3] = [34, 44, 54];
        const TURF: [u8; 3] = [24, 50, 38];
        const FOREST: [u8; 3] = [18, 56, 34];
        const ROCK: [u8; 3] = [48, 58, 68];
        const WATER: [u8; 3] = [10, 48, 92];
        const CONCRETE: [u8; 3] = [68, 82, 94];
        let wz0 = (gz * size[2] / side).min(size[2] - 1);
        let wz1 = (((gz + 1) * size[2] / side).saturating_sub(1)).clamp(wz0, size[2] - 1);
        let wz_mid = (wz0 + wz1) / 2;
        for gx in 0..side {
            let wx0 = (gx * size[0] / side).min(size[0] - 1);
            let wx1 = (((gx + 1) * size[0] / side).saturating_sub(1)).clamp(wx0, size[0] - 1);
            let wx_mid = (wx0 + wx1) / 2;
            let mut has_water = false;
            let mut forest_hits = 0u8;
            let mut turf_hits = 0u8;
            let mut concrete_hits = 0u8;
            let mut rock_hits = 0u8;
            let mut ferrite_hits = 0u8;
            let mut rich_hits = 0u8;
            let mut energy_hits = 0u8;
            let samples = [(wx0, wz0), (wx1, wz0), (wx0, wz1), (wx1, wz1)];
            for (sx, sz) in samples {
                let c = sim.world.column_ceiling(sx, sz);
                let y = c.saturating_sub(1).min(size[1] - 1);
                let mat = sim_core::blast::material(&sim.world, [sx as i32, y as i32, sz as i32]);
                if mat == modding::water::MATERIAL
                    || (c < size[1] && sim.water.amount([sx, c, sz]) > 0)
                {
                    has_water = true;
                } else if matches!(mat, 4 | 5) {
                    forest_hits += 1;
                } else if mat == 7 {
                    turf_hits += 1;
                } else if matches!(mat, 2 | 3 | 8) {
                    concrete_hits += 1;
                } else if mat == 6 {
                    rock_hits += 1;
                } else if mat == 17 {
                    ferrite_hits += 1;
                } else if mat == 18 {
                    rich_hits += 1;
                } else if mat == 19 {
                    energy_hits += 1;
                }
            }
            let ceiling = sim.world.column_ceiling(wx_mid, wz_mid);
            let y_top = ceiling.saturating_sub(1).min(size[1] - 1);
            let m = sim_core::blast::material(&sim.world, [wx_mid as i32, y_top as i32, wz_mid as i32]);
            let ground_h = if matches!(m, 4 | 5) {
                sim_core::blast::motion::floor(&sim.world, wx_mid as i32, wz_mid as i32) as f32
            } else {
                ceiling as f32
            };
            let base = if has_water {
                WATER
            } else if rich_hits >= 1 {
                [108, 152, 184]
            } else if energy_hits >= 1 {
                [42, 162, 118]
            } else if ferrite_hits >= 1 {
                [168, 108, 48]
            } else if concrete_hits >= 2 {
                CONCRETE
            } else if forest_hits >= 2 {
                FOREST
            } else if forest_hits == 1 && turf_hits >= 1 {
                [21, 53, 36]
            } else if turf_hits >= 2 {
                TURF
            } else if rock_hits >= 2 {
                ROCK
            } else if forest_hits == 1 {
                [26, 50, 44]
            } else if turf_hits == 1 {
                [29, 47, 46]
            } else {
                SOIL
            };
            let idx = (gz * side + gx) as usize;
            self.raw_heights[idx] = ground_h;
            self.surfaces[idx] = (base, has_water);
        }
    }

    fn smooth_row(&mut self, gz: u32) {
        let side = self.key.side;
        let z0 = gz.saturating_sub(1);
        let z1 = (gz + 1).min(side - 1);
        for gx in 0..side {
            let x0 = gx.saturating_sub(1);
            let x1 = (gx + 1).min(side - 1);
            let mut sum = 0.0_f32;
            let mut cnt = 0.0_f32;
            for zz in z0..=z1 {
                for xx in x0..=x1 {
                    sum += self.raw_heights[(zz * side + xx) as usize];
                    cnt += 1.0;
                }
            }
            self.heights[(gz * side + gx) as usize] = sum / cnt;
        }
    }

    fn shade_row(&mut self, gz: u32) {
        let side = self.key.side;
        let sun = Vec3::new(-0.5, 0.8, -0.3).normalize();
        let z_prev = gz.saturating_sub(1);
        let z_next = (gz + 1).min(side - 1);
        for gx in 0..side {
            let x_prev = gx.saturating_sub(1);
            let x_next = (gx + 1).min(side - 1);
            let idx = (gz * side + gx) as usize;
            let h = self.heights[idx];
            let (base, is_water) = self.surfaces[idx];
            let hx_prev = self.heights[(gz * side + x_prev) as usize];
            let hx_next = self.heights[(gz * side + x_next) as usize];
            let hz_prev = self.heights[(z_prev * side + gx) as usize];
            let hz_next = self.heights[(z_next * side + gx) as usize];
            let normal = Vec3::new(hx_prev - hx_next, 2.0, hz_prev - hz_next).normalize_or_zero();
            let mut l = (0.66 + 0.24 * normal.dot(sun)).clamp(0.48, 0.88);
            if !is_water {
                let band = (h / 8.0).floor() as i32;
                let band_right = (hx_next / 8.0).floor() as i32;
                let band_down = (hz_next / 8.0).floor() as i32;
                if band != band_right || band != band_down {
                    l *= 0.86;
                }
            }
            let grey = (f32::from(base[0]) + f32::from(base[1]) + f32::from(base[2])) / 3.0;
            self.pixels.extend(base.map(|v| {
                ((f32::from(v) * 0.40 + grey * 0.60) * l).round().clamp(0.0, 255.0) as u8
            }));
            self.pixels.push(255);
        }
    }
}

pub fn update_terrain(
    scene: Res<Scene>,
    time: Res<Time<Real>>,
    scale: Option<Res<UiScale>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut images: ResMut<Assets<Image>>,
    mut maps: Query<(&mut MiniMap, &mut ImageNode)>,
) {
    if lab.as_deref().is_some_and(laboratory::Laboratory::active) {
        return;
    }
    let side = texture_side(scale.as_ref().map_or(1.0, |s| s.0));
    let key = TerrainKey {
        generation: scene.generation,
        side,
        revision: scene.sim.world.mutation_epoch(),
        rail_sig: minimap_rail_signature(&scene.sim),
    };
    for (mut map, mut image) in &mut maps {
        let has_texture = map.published.is_some();
        if let Some(pixels) = map.refresh(&scene.sim, key, time.elapsed()) {
            let texture = Image::new(
                Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                pixels,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            if has_texture && images.contains(&image.image) {
                *images.get_mut(&image.image).unwrap() = texture;
            } else {
                image.image = images.add(texture);
            }
        }
    }
}

pub fn input(
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: Option<ResMut<Panel>>,
    mut mouse: Option<ResMut<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    maps: Query<(&Interaction, &bevy::ui::RelativeCursorPosition), With<MiniMap>>,
    mut dragging: Local<bool>,
    mut consumed: Local<bool>,
) {
    let size = scene.sim.size();
    let lmb_pressed = mouse.as_ref().is_some_and(|m| m.pressed(MouseButton::Left));
    let lmb_just = mouse
        .as_ref()
        .is_some_and(|m| m.just_pressed(MouseButton::Left));
    let rmb_just = mouse
        .as_ref()
        .is_some_and(|m| m.just_pressed(MouseButton::Right));
    let shift = keys
        .as_ref()
        .is_some_and(|k| k.pressed(KeyCode::ShiftLeft) || k.pressed(KeyCode::ShiftRight));
    if !lmb_pressed && !maps.iter().any(|(i, _)| *i == Interaction::Pressed) {
        *dragging = false;
    }
    // A point selected on the radar belongs to the armed Base. Swallow
    // this press and its entire drag, but preserve ordinary camera panning.
    if *consumed {
        if lmb_pressed || maps.iter().any(|(hit,_)| *hit==Interaction::Pressed) {
            return;
        }
        *consumed=false;
    }
    for (interaction, cursor) in &maps {
        if (lmb_just || rmb_just) && cursor.cursor_over() {
            if let Some(p) = panel.as_deref_mut().filter(|p|p.ground_move && p.colony_aim.is_some()) {
                let arm = p.colony_aim;
                p.clear_ground_modes();
                *dragging = false;
                *consumed = lmb_just;
                if let Some(m) = mouse.as_mut() {
                    m.clear_just_pressed(MouseButton::Left);
                    m.clear_just_pressed(MouseButton::Right);
                }
                if let (Some(uv),Some(id))=(cursor.normalized,colony::guide::selected(&scene,&edit)) {
                    if arm==Some((scene.generation,id)) {
                        workbench::issue_colony_direction(&mut scene,&[id],order_point(uv,size));
                    }
                }
                return;
            }
        }
        if rmb_just && cursor.cursor_over() {
            if let Some(uv) = cursor.normalized {
                let goal = order_point(uv,size);
                workbench::issue_minimap_move_order(
                    &mut scene,
                    &edit,
                    panel.as_deref_mut(),
                    goal,
                    shift,
                );
                if let Some(m) = mouse.as_mut() {
                    m.clear_just_pressed(MouseButton::Right);
                }
            }
            continue;
        }
        let over_press = cursor.cursor_over() && (*interaction == Interaction::Pressed || lmb_just);
        if over_press {
            *dragging = true;
        }
        if over_press || (*dragging && lmb_pressed && cursor.cursor_over()) {
            if let Some(uv) = cursor.normalized {
                let gun_at = scene.sim.gun.at;
                let dest = destination(uv, size);
                edit.pan_to_world(scene.generation, &mut scene.view, dest, gun_at, size);
            }
        }
    }
}

pub fn refresh_markers(
    mut commands: Commands,
    snapshot: Res<super::super::ui_snapshot::UiSnapshot>,
    edit: Res<Workshop>,
    panel: Res<Panel>,
    mut maps: Query<(Entity, &mut MiniMap)>,
    mut labels: Query<(&RadarLabel, &mut Text, &mut TextColor)>,
    mut markers: Query<(
        &Marker,
        &mut Node,
        &mut BackgroundColor,
        Option<&mut BorderColor>,
        Option<&mut Outline>,
        Option<&mut ZIndex>,
    )>,
) {
    for (label, mut text, mut color) in &mut labels {
        let (caption,ink) = match (snapshot.survey.active(), label.0) {
            (true,0) => ("РОСТ",theme::CYAN),
            (true,1) if snapshot.survey.dots[colony::guide::SECTORS..colony::guide::SECTORS + colony::guide::ORE]
                .iter().any(Option::is_some) => ("РУДА",theme::LAVENDER),
            (true,1) => ("РУДА",theme::MUTED),
            (true,_) if snapshot.survey.dots[colony::guide::DOTS-1].is_some() => ("МЕТКА",Color::WHITE),
            (false,0) => ("РАДАР",theme::INSTRUMENT),
            _ => ("",theme::INSTRUMENT),
        };
        if text.0 != caption {text.0=caption.into();}
        if color.0 != ink {color.0=ink;}
    }
    // Lazily grow the marker UI node pool only when live unit count exceeds initial pool.
    if let Some(view) = snapshot.view.as_ref() {
        let want = view.units.len().min(modding::range::MAX_RANGE_UNITS);
        for (map_entity, mut map) in &mut maps {
            if want > map.marker_cap {
                let start = map.marker_cap;
                let end = want.min(modding::range::MAX_RANGE_UNITS);
                commands.entity(map_entity).with_children(|p| {
                    for i in start..end {
                        p.spawn((
                            Marker(i),
                            ZIndex(0),
                            Outline::new(px(0), px(1), theme::CYAN),
                            FocusPolicy::Pass,
                            Pickable::IGNORE,
                            Node {
                                display: Display::None,
                                position_type: PositionType::Absolute,
                                width: px(4),
                                height: px(4),
                                border: UiRect::ZERO,
                                ..default()
                            },
                            BackgroundColor(theme::CYAN),
                            BorderColor::all(Color::NONE),
                        ));
                    }
                });
                map.marker_cap = end;
            }
        }
    }
    let waypoint_id = modding::range::MAX_RANGE_UNITS + 1;
    for (Marker(i), mut node, mut color, border, outline, z_index) in &mut markers {
        let visual = snapshot.view.as_ref().and_then(|view| {
            let x = |v: f32| percent(100.0 * v / view.size[0] as f32);
            let z = |v: f32| percent(100.0 * v / view.size[2] as f32);
            let dark = Color::srgba(0.012, 0.028, 0.044, 0.92);
            if *i >= SURVEY_START {
                let index=*i-SURVEY_START;
                let [a,b]=snapshot.survey.dots.get(index).copied().flatten()?;
                let (width,round,fill,edge)=if index<colony::guide::SECTORS {
                    (4.,true,theme::CYAN,dark)
                } else if index+1==colony::guide::DOTS {
                    (11.,true,Color::NONE,Color::WHITE)
                } else {
                    (5.,false,theme::LAVENDER,dark)
                };
                return Some((x(a as f32),z(b as f32),width,round,false,fill,edge));
            }
            if *i == waypoint_id {
                let p = snapshot.expedition.map(|e| e.goal)
                    .or_else(|| panel.mission.as_ref()?.waypoint().map(|(p, _)| p))?;
                return Some((x(p[0] as f32), z(p[1] as f32), 7.0, false, false, theme::ACCENT, dark));
            }
            let gun = *i == modding::range::MAX_RANGE_UNITS;
            let unit = if gun { (!view.battle).then_some(&view.gun) } else { view.units.get(*i) }?;
            if !unit.status.alive { return None; }
            let allied = gun || unit.allied;
            let selected = edit.selected_units.contains(i)
                || (edit.selected_units.is_empty() && edit.controlled == Some(*i));
            let command = matches!(unit.kind, RangeUnitKind::Base | RangeUnitKind::Commander);
            let width = if command { 9.0 } else if unit.kind.emplacement() { 6.0 } else { 5.0 };
            let width = if selected { width + 2.0 } else { width };
            let fill = if selected { Color::WHITE } else if allied { theme::CYAN } else { theme::DANGER };
            let stroke = if selected { theme::CYAN } else { dark };
            Some((x(unit.position[0].to_f64_lossy() as f32), z(unit.position[2].to_f64_lossy() as f32),
                width, allied, selected, fill, stroke))
        });
        let Some((left, top, width, round, selected, fill, stroke)) = visual else {
            if node.display != Display::None { node.display = Display::None; }
            continue;
        };
        if node.display != Display::Flex { node.display = Display::Flex; }
        if node.left != left || node.top != top {
            node.left = left;
            node.top = top;
        }
        let size = px(width);
        let margin = UiRect { left: px(-width * 0.5), top: px(-width * 0.5), ..default() };
        let radius = if round { BorderRadius::all(percent(50)) } else { BorderRadius::ZERO };
        let edge = if stroke == Color::NONE { UiRect::ZERO } else { UiRect::all(px(1)) };
        if node.width != size || node.height != size || node.margin != margin
            || node.border_radius != radius || node.border != edge {
            node.width = size;
            node.height = size;
            node.margin = margin;
            node.border_radius = radius;
            node.border = edge;
        }
        color.set_if_neq(BackgroundColor(fill));
        if let Some(mut border) = border { border.set_if_neq(BorderColor::all(stroke)); }
        if let Some(mut outline) = outline {
            let waypoint = *i == waypoint_id;
            let width = px(if selected || waypoint { 1 } else { 0 });
            if outline.width != width { outline.width = width; }
            let ink = if waypoint { theme::ACCENT } else { theme::CYAN };
            if outline.color != ink { outline.color = ink; }
        }
        if let Some(mut z) = z_index {
            let layer=if *i == SURVEY_START+colony::guide::DOTS-1 {3}
                else if selected {2}
                else {i32::from(*i == waypoint_id)};
            z.set_if_neq(ZIndex(layer));
        }
    }
}

fn order_point(uv: Vec2, size: [u32;3]) -> [i32;2] {
    let dest=destination(uv,size);
    [
        (dest.x.round() as i32).clamp(0, size[0].saturating_sub(1) as i32),
        (dest.y.round() as i32).clamp(0, size[2].saturating_sub(1) as i32),
    ]
}

fn destination(cursor: Vec2, size: [u32; 3]) -> Vec2 {
    (cursor + Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::ONE)
        * Vec2::new(size[0] as f32, size[2] as f32)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn terrain_fixture() -> BlastRange {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [640, 256, 640];
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.units.clear();
        layout.gun = [64, 16, 64];
        layout.target = [560, 16, 560];
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3], max: [640, 256, 640], material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3], max: [640, 16, 640], material: 1,
            },
        ];
        BlastRange::with_layout(config(false, false), layout).unwrap()
    }

    fn terrain_key(sim: &BlastRange) -> TerrainKey {
        TerrainKey { generation: 1, side: 16, revision: sim.world.mutation_epoch(), rail_sig: minimap_rail_signature(sim) }
    }

    #[test]
    fn committed_terrain_edit_refreshes_pixels_after_cooldown_in_bounded_rows() {
        let mut sim = terrain_fixture();
        let mut map = MiniMap::default();
        let before = map.refresh(&sim, terrain_key(&sim), Duration::ZERO).unwrap();
        // Dig down the sample column at the midpoint of the first pixel.
        for y in 0..16 {
            sim.world.queue_dig(19, y, 19);
        }
        sim.world.flush();
        let edited = terrain_key(&sim);
        assert!(edited.revision > map.published.unwrap().revision);
        let due = TERRAIN_REFRESH_COOLDOWN;
        assert!(map.refresh(&sim, edited, due - Duration::from_millis(1)).is_none());
        assert!(map.pending.is_none());
        let frames = (edited.side * 3).div_ceil(TERRAIN_ROWS_PER_FRAME);
        for _ in 1..frames {
            assert!(map.refresh(&sim, edited, due).is_none());
        }
        let after = map.refresh(&sim, edited, due).unwrap();
        assert_ne!(before, after);
        assert_eq!(map.published.unwrap().revision, edited.revision);
    }

    #[test]
    fn unchanged_terrain_never_starts_another_sweep() {
        let mut sim = terrain_fixture();
        let mut map = MiniMap::default();
        let key = terrain_key(&sim);
        assert!(map.refresh(&sim, key, Duration::ZERO).is_some());
        for second in 1..10 {
            sim.world.flush(); // A flush without voxel mutations does not dirty the map.
            assert!(map.refresh(&sim, terrain_key(&sim), Duration::from_secs(second)).is_none());
            assert!(map.pending.is_none());
        }
    }

    #[test]
    fn burst_edits_share_one_sweep_and_edits_during_it_schedule_one_follow_up() {
        let mut sim = terrain_fixture();
        let mut map = MiniMap::default();
        let initial = terrain_key(&sim);
        assert!(map.refresh(&sim, initial, Duration::ZERO).is_some());
        for x in 12..20 {
            let y = sim.world.column_ceiling(x, 19) - 1;
            sim.world.queue_dig(x, y, 19);
            sim.world.flush();
            assert!(map.refresh(&sim, terrain_key(&sim), Duration::from_millis(x.into())).is_none());
            assert!(map.pending.is_none());
        }
        let first = terrain_key(&sim);
        assert!(first.revision > initial.revision);
        let due = TERRAIN_REFRESH_COOLDOWN;
        assert!(map.refresh(&sim, first, due).is_none());
        let y = sim.world.column_ceiling(20, 19) - 1;
        sim.world.queue_dig(20, y, 19);
        sim.world.flush();
        let latest = terrain_key(&sim);
        assert!(latest.revision > first.revision);
        let frames = (first.side * 3).div_ceil(TERRAIN_ROWS_PER_FRAME);
        for _ in 2..frames {
            assert!(map.refresh(&sim, latest, due).is_none());
        }
        assert!(map.refresh(&sim, latest, due).is_some());
        assert_eq!(map.published.unwrap().revision, first.revision);
        assert!(map.refresh(&sim, latest, due).is_none());
        assert!(map.pending.is_none());
        for _ in 1..frames {
            assert!(map.refresh(&sim, latest, due * 2).is_none());
        }
        assert!(map.refresh(&sim, latest, due * 2).is_some());
        assert!(map.refresh(&sim, latest, due * 3).is_none());
        assert!(map.pending.is_none());
    }

    #[test]
    fn detached_markers_follow_publication_and_hide_removed_generation_slots() {
        use super::super::super::ui_snapshot::UiSnapshot;
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let view = sim_core::blast::read_model::View::new(&sim, 4);
        let pos = view.units[0].position;
        let size = view.size;
        drop(sim);
        let mut app = App::new();
        app.insert_resource(UiSnapshot {
            view: Some(view),
            ..default()
        })
        .insert_resource(Workshop::new(None, false))
        .insert_resource(Panel::new(false, false))
        .add_systems(Update, refresh_markers);
        let marker = app
            .world_mut()
            .spawn((Marker(0), Node::default(), BackgroundColor::default()))
            .id();
        let waypoint = app
            .world_mut()
            .spawn((
                Marker(modding::range::MAX_RANGE_UNITS + 1),
                Node::default(),
                BackgroundColor::default(),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::None
        );
        let node_tick = |app: &App, entity: Entity| {
            app.world().entity(entity).get_ref::<Node>().unwrap().last_changed()
        };
        let before = (node_tick(&app, marker), node_tick(&app, waypoint));
        app.update();
        assert_eq!(before, (node_tick(&app, marker), node_tick(&app, waypoint)));

        app.world_mut().resource_mut::<Panel>().mission = modding::range_skirmish::stock(6)
            .unwrap()
            .mission
            .map(MissionRun::new);
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::Flex
        );
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().left,
            percent(100.0 * 4700.0 / size[0] as f32)
        );
        app.world_mut().resource_mut::<Panel>().mission = None;
        app.update();
        assert_eq!(
            app.world().get::<Node>(waypoint).unwrap().display,
            Display::None
        );
        let node = app.world().get::<Node>(marker).unwrap();
        assert_eq!(node.display, Display::Flex);
        assert_eq!(
            node.left,
            percent(100.0 * pos[0].to_f64_lossy() as f32 / size[0] as f32)
        );
        {
            let mut snapshot = app.world_mut().resource_mut::<UiSnapshot>();
            let view = snapshot.view.as_mut().unwrap();
            view.generation += 1;
            view.units.clear();
        }
        app.update();
        assert_eq!(
            app.world().get::<Node>(marker).unwrap().display,
            Display::None
        );
    }

    #[test]
    fn minimap_cursor_maps_centre_and_corners_to_world() {
        let size = [10000, 192, 8000];
        assert_eq!(destination(Vec2::ZERO, size), Vec2::new(5000.0, 4000.0));
        assert_eq!(destination(Vec2::splat(-0.5), size), Vec2::ZERO);
        assert_eq!(
            destination(Vec2::splat(0.5), size),
            Vec2::new(10000.0, 8000.0)
        );
        assert_eq!(
            destination(Vec2::new(2.0, -1.0), size),
            Vec2::new(10000.0, 0.0)
        );
    }

    #[test]
    fn camera_footprint_follows_orbit_and_clips_to_the_map() {
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: 100.0,
            },
            ..OrthographicProjection::default_3d()
        });
        let transform = Transform::from_xyz(500.0, 400.0, 800.0)
            .looking_at(Vec3::new(500.0, 16.0, 500.0), Vec3::Y);
        let corners =
            ground_footprint(&transform, &projection, Vec2::new(800.0, 600.0), 16.0).unwrap();
        let centre = corners.iter().copied().sum::<Vec2>() / 4.0;
        assert!((centre - Vec2::new(500.0, 500.0)).length() < 0.01);
        let rotated = Transform::from_xyz(800.0, 400.0, 500.0)
            .looking_at(Vec3::new(500.0, 16.0, 500.0), Vec3::Y);
        let rotated_corners =
            ground_footprint(&rotated, &projection, Vec2::new(800.0, 600.0), 16.0).unwrap();
        assert!((corners[0] - rotated_corners[0]).length() > 10.0);

        let clipped = clip_to_map([
            Vec2::new(-1.0, -1.0),
            Vec2::new(2.0, -1.0),
            Vec2::new(2.0, 2.0),
            Vec2::new(-1.0, 2.0),
        ]);
        assert_eq!(clipped.len(), 4);
        assert!(clipped
            .iter()
            .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)));
        let map: Vec<_> = clipped.iter().map(|p| *p * MAP_PIXELS).collect();
        for heading in [Vec2::X, -Vec2::Y, Vec2::new(-1.0, 1.0).normalize()] {
            let [left, tip, right] = heading_chevron(&map, heading).unwrap();
            assert!((tip - (left + right) * 0.5).normalize().dot(heading) > 0.99);
            assert!(tip.min_element() >= 0.0 && tip.max_element() <= MAP_PIXELS);
        }
        assert!(heading_chevron(&[], Vec2::X).is_none());
    }

    #[test]
    fn minimap_texture_scales_with_ui_scale_and_markers_center_by_role_without_yellow() {
        use super::super::super::ui_snapshot::UiSnapshot;
        assert_eq!(texture_side(0.75), 142);
        assert_eq!(texture_side(1.0), 142);
        assert_eq!(texture_side(1.5), 213);
        assert_eq!(texture_side(2.0), 284);
        assert_eq!(texture_side(4.0), 284);

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [900, 16, 900];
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
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: false,
                at: [340, 16, 260],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [520, 16, 480],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let view = sim_core::blast::read_model::View::new(&sim, 1);
        drop(sim);

        let mut edit = Workshop::new(Some(layout), false);
        edit.selected_units = vec![0];
        edit.controlled = Some(0);
        let mut app = App::new();
        app.insert_resource(UiSnapshot {
            view: Some(view),
            ..default()
        })
        .insert_resource(edit)
        .insert_resource(Panel::new(false, false))
        .add_systems(Update, refresh_markers);
        let m0 = app
            .world_mut()
            .spawn((
                Marker(0),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
                Outline::default(),
                ZIndex(0),
            ))
            .id();
        let m1 = app
            .world_mut()
            .spawn((
                Marker(1),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
            ))
            .id();
        let m2 = app
            .world_mut()
            .spawn((
                Marker(2),
                Node::default(),
                BackgroundColor::default(),
                BorderColor::all(Color::NONE),
            ))
            .id();
        app.update();

        // The selected mobile unit gets an enlarged ring around its centered marker.
        let n0 = app.world().get::<Node>(m0).unwrap();
        assert_eq!((n0.width, n0.height), (px(7.0), px(7.0)));
        assert_eq!((n0.margin.left, n0.margin.top), (px(-3.5), px(-3.5)));
        assert_eq!(app.world().get::<BackgroundColor>(m0).unwrap().0, Color::WHITE);
        assert_eq!(*app.world().get::<BorderColor>(m0).unwrap(), BorderColor::all(theme::CYAN));

        assert_eq!(app.world().get::<ZIndex>(m0).unwrap().0, 2);
        assert_eq!(app.world().get::<Outline>(m0).unwrap().width, px(1));

        // Enemy building TurretT1: 6x6, centered (-3, -3), DANGER fill.
        let n1 = app.world().get::<Node>(m1).unwrap();
        assert_eq!((n1.width, n1.height), (px(6.0), px(6.0)));
        assert_eq!((n1.margin.left, n1.margin.top), (px(-3.0), px(-3.0)));
        assert_eq!(app.world().get::<BackgroundColor>(m1).unwrap().0, theme::DANGER);

        // Allied Base: 9x9, centered (-4.5, -4.5), CYAN fill + 1px border.
        let n2 = app.world().get::<Node>(m2).unwrap();
        assert_eq!((n2.width, n2.height), (px(9.0), px(9.0)));
        assert_eq!((n2.margin.left, n2.margin.top), (px(-4.5), px(-4.5)));
        assert_eq!(app.world().get::<BackgroundColor>(m2).unwrap().0, theme::CYAN);
        assert_eq!(n2.border.left, px(1.0));
    }

    #[test]
    fn minimap_lmb_preserves_zoom_and_rmb_issues_move_and_queued_orders() {
        use sim_core::blast::battle::Order;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        layout.size = [640, 256, 640];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [560, 16, 560];
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 256, 640],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 16, 640],
                material: 1,
            },
        ];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [540, 16, 540],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        edit.zoom = 0.45;
        edit.selected_units = vec![0];
        edit.controlled = Some(0);
        let mut app = hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, input);
        let map = app
            .world_mut()
            .spawn((
                MiniMap {
                    marker_cap: INITIAL_MARKER_POOL,
                    ..default()
                },
                Interaction::Pressed,
                bevy::ui::RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::ZERO),
                },
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().resource::<Workshop>().zoom,
            0.45,
            "minimap LMB must preserve the player's current zoom"
        );

        // RMB issues canonical Move order to map centre (320, 320).
        *app.world_mut().get_mut::<Interaction>(map).unwrap() = Interaction::Hovered;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert_eq!(
            app.world().resource::<Scene>().sim.battle.actors[0].order,
            Order::Move
        );
        assert_eq!(
            app.world().resource::<Scene>().sim.units[0].motion.destination,
            Some([320, 320])
        );

        // Shift+RMB queues an additional waypoint via Command::QueueOrder.
        app.world_mut()
            .get_mut::<bevy::ui::RelativeCursorPosition>(map)
            .unwrap()
            .normalized = Some(Vec2::new(0.25, 0.25));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        {
            let mut m = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            m.reset_all();
            m.press(MouseButton::Right);
        }
        app.update();
        assert_eq!(
            app.world().resource::<Scene>().sim.order_queue(0).len(),
            2,
            "Shift+RMB on minimap must append a second move waypoint to the active order"
        );
    }
}
