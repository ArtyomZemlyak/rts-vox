//! Fixed screen-space selected-unit inspector chrome and reference-grade technical unit icons.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

/// Restyle a fallback image if no template mesh is available (e.g. headless unit tests).
pub(super) fn hologram_thumbnail(mut image: Image) -> Image {
    let width = image.texture_descriptor.size.width as usize;
    let height = image.texture_descriptor.size.height as usize;
    let Some(data) = image.data.as_mut() else {
        return image;
    };
    if width == 0 || height == 0 || data.len() != width * height * 4 {
        return image;
    }
    let source = data.clone();
    let occupied: Vec<_> = source.chunks_exact(4).map(|p| p[3] != 0).collect();
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if !occupied[i] {
                data[i * 4 + 3] = 0;
                continue;
            }
            let edge = [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ]
            .into_iter()
            .any(|(nx, ny)| nx >= width || ny >= height || !occupied[ny * width + nx]);
            let l = (u16::from(source[i * 4])
                + u16::from(source[i * 4 + 1])
                + u16::from(source[i * 4 + 2]))
                / 3;
            let base = 0.30 + 0.48 * (f32::from(l) / 255.0);
            let rgba = if edge {
                [224, 237, 250, source[i * 4 + 3]]
            } else {
                [
                    (base * 0.92 * 255.0).clamp(0.0, 255.0) as u8,
                    (base * 0.97 * 255.0).clamp(0.0, 255.0) as u8,
                    ((base + 0.04).min(1.0) * 255.0).clamp(0.0, 255.0) as u8,
                    source[i * 4 + 3],
                ]
            };
            data[i * 4..i * 4 + 4].copy_from_slice(&rgba);
        }
    }
    image.sampler = bevy::image::ImageSampler::linear();
    image
}

/// Render supersampled technical schematic & side-profile icons directly from the cached unit mesh:
/// returns `(dock_technical_icon, roster_silhouette_icon)`. Runs once per unit kind and caches in `Catalog`.
pub(super) fn render_unit_icons(
    kind: RangeUnitKind,
    templates: &workbench::ghost::Templates,
) -> Option<(Image, Image)> {
    let (_, mesh) = templates.0.iter().find(|(k, _)| *k == kind)?;
    if mesh.pos.is_empty() || mesh.idx.len() < 3 {
        return None;
    }
    // Isotropic 2x canvases matching target HUD containers:
    // dock/inspector/queue (`72x38`, `60x32`, `48x26`, `34x18`) -> 144x76;
    // roster strip (`44x30`) -> 88x60.
    let dock = rasterize_icon(mesh, kind, false, 144, 76);
    let profile = rasterize_icon(mesh, kind, true, 88, 60);
    Some((dock, profile))
}

fn measure_occupancy_coverage(
    mesh: &render::geom::MeshBuf,
    projected: &[Vec3],
    centre: Vec3,
    scale: f32,
    w: usize,
    h: usize,
) -> f32 {
    if w == 0 || h == 0 {
        return 0.0;
    }
    let half_w = w as f32 * 0.5;
    let half_h = h as f32 * 0.5;
    let mut occupied = vec![false; w * h];
    let cross = |u: Vec3, v: Vec3, s: Vec3| (v.x - u.x) * (s.y - u.y) - (v.y - u.y) * (s.x - u.x);
    for tri in mesh.idx.chunks_exact(3) {
        let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let map = |q: Vec3| {
            let v = q - centre;
            Vec3::new(v.x * scale + half_w, v.y * scale + half_h, v.z)
        };
        let [p, q, r] = [map(projected[a]), map(projected[b]), map(projected[c])];
        let area = cross(p, q, r);
        if area.abs() < 1e-4 {
            continue;
        }
        let min = p.min(q).min(r);
        let max = p.max(q).max(r);
        let y0 = min.y.floor().max(0.0) as usize;
        let y1 = max.y.ceil().min((h - 1) as f32) as usize;
        let x0 = min.x.floor().max(0.0) as usize;
        let x1 = max.x.ceil().min((w - 1) as f32) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                if occupied[y * w + x] {
                    continue;
                }
                let s = Vec3::new(x as f32 + 0.5, y as f32 + 0.5, 0.0);
                let w0 = cross(q, r, s) / area;
                let w1 = cross(r, p, s) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -0.001 && w1 >= -0.001 && w2 >= -0.001 {
                    occupied[y * w + x] = true;
                }
            }
        }
    }
    let filled = occupied.into_iter().filter(|&b| b).count();
    filled as f32 / (w * h) as f32
}

pub(super) fn rasterize_icon(
    mesh: &render::geom::MeshBuf,
    kind: RangeUnitKind,
    pure_silhouette: bool,
    out_w: usize,
    out_h: usize,
) -> Image {
    let (sw, sh) = (out_w * 2, out_h * 2);
    let emplacement = kind.emplacement();
    let walker_stance = matches!(kind, RangeUnitKind::Strider | RangeUnitKind::Spider
        | RangeUnitKind::Walker04 | RangeUnitKind::RazlomT3 | RangeUnitKind::Commander
        | RangeUnitKind::SkobaDrone);
    let tracked_view = match kind {
        // Expose the turret on the tank, the broad upper hull on Skat, and the full gun in profile.
        RangeUnitKind::EclipseT1 => Some((43.0, 34.0)),
        RangeUnitKind::AegisVortexT1 => Some((35.0, 28.0)),
        RangeUnitKind::BehemothT3 => Some((23.0, 17.0)),
        RangeUnitKind::NimbusT4 => Some((35.0, 33.0)),
        RangeUnitKind::Tank => Some((31.0_f32, 17.0_f32)),
        RangeUnitKind::EidolonTank => Some((49.0, 33.0)),
        RangeUnitKind::KupelT4 if !pure_silhouette => Some((36.0, 26.0)),
        RangeUnitKind::Artillery => Some((5.0, 6.0)),
        _ => None,
    };
    let (right, front) = if let Some((yaw, pitch)) = tracked_view {
        let (sy, cy) = yaw.to_radians().sin_cos();
        let (sp, cp) = pitch.to_radians().sin_cos();
        (Vec3::new(cy, 0.0, -sy), Vec3::new(sy * cp, sp, cy * cp))
    } else if emplacement {
        if pure_silhouette {
            (
                Vec3::new(0.875, 0.0, -0.485),
                Vec3::new(0.466, 0.276, 0.840).normalize(),
            )
        } else {
            (
                Vec3::new(0.829, 0.0, -0.559),
                Vec3::new(0.518, 0.365, 0.774).normalize(),
            )
        }
    } else if walker_stance {
        // 32 deg 3/4 stance separates twin/multi-leg walker limbs & shoulder pods cleanly.
        (
            Vec3::new(0.848, 0.0, -0.530),
            Vec3::new(0.516, 0.220, 0.828).normalize(),
        )
    } else if pure_silhouette {
        // Near-pure side elevation facing +X (right) for crisp roster identification.
        (
            Vec3::new(0.990, 0.0, -0.139),
            Vec3::new(0.138, 0.088, 0.986).normalize(),
        )
    } else {
        // Technical side-elevation with slight 13 deg 3D reveal for dock/inspector schematics.
        (
            Vec3::new(0.974, 0.0, -0.225),
            Vec3::new(0.222, 0.145, 0.964).normalize(),
        )
    };
    let up = front.cross(right).normalize();
    let project = |p: Vec3| Vec3::new(p.dot(right), -p.dot(up), p.dot(front));

    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut wy_lo = f32::INFINITY;
    let mut wy_hi = f32::NEG_INFINITY;
    let mut projected = Vec::with_capacity(mesh.pos.len());
    for &raw in &mesh.pos {
        let p = Vec3::from(raw);
        wy_lo = wy_lo.min(p.y);
        wy_hi = wy_hi.max(p.y);
        let q = project(p);
        lo = lo.min(q);
        hi = hi.max(q);
        projected.push(q);
    }
    let span = (hi - lo).max(Vec3::splat(0.001));
    let wy_span = (wy_hi - wy_lo).max(0.001);
    let centre = (lo + hi) * 0.5;

    // Class-proportioned inner framing + optical coverage normalization:
    // walkers use tight `pad_y = 4` (`2px` per-side margin) so tall chassis stand full-height,
    // while dense vehicles/buildings leave breathing room around their silhouettes.
    let (pad_x_out, pad_y_out) = if walker_stance {
        (4.0, 4.0)
    } else if emplacement {
        (if pure_silhouette { 8.0 } else { 12.0 }, 6.0)
    } else {
        (if pure_silhouette { 10.0 } else { 16.0 }, 6.0)
    };
    // Hard safety ceiling guarantees >= 2px transparent margin on all four output edges.
    let max_scale_out = ((out_w as f32 - 5.0).max(1.0) / span.x)
        .min((out_h as f32 - 5.0).max(1.0) / span.y);
    let base_scale_out = ((out_w as f32 - pad_x_out).max(1.0) / span.x)
        .min((out_h as f32 - pad_y_out).max(1.0) / span.y)
        .min(max_scale_out);

    let coverage = measure_occupancy_coverage(mesh, &projected, centre, base_scale_out, out_w, out_h);
    let target_coverage = if pure_silhouette {
        0.35
    } else if emplacement {
        0.38
    } else {
        0.36
    };
    let optical_factor = (target_coverage / coverage.max(0.05)).sqrt().clamp(0.72, 1.38);
    let scale_out = (base_scale_out * optical_factor)
        .clamp(base_scale_out * 0.68, max_scale_out);
    let scale = scale_out * 2.0;
    let centre_y = if tracked_view.is_some() {
        sh as f32 - 6.0 - span.y * scale * 0.5
    } else {
        sh as f32 * 0.5
    };

    let screen: Vec<Vec3> = projected
        .iter()
        .map(|&q| {
            let v = q - centre;
            Vec3::new(
                v.x * scale + sw as f32 * 0.5,
                v.y * scale + centre_y,
                v.z,
            )
        })
        .collect();

    let count = sw * sh;
    let mut depths = vec![f32::NEG_INFINITY; count];
    let mut normals = vec![Vec3::ZERO; count];
    let mut heights = vec![0.0_f32; count];
    let cross = |u: Vec3, v: Vec3, w: Vec3| (v.x - u.x) * (w.y - u.y) - (v.y - u.y) * (w.x - u.x);

    for tri in mesh.idx.chunks_exact(3) {
        let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let [p, q, r] = [screen[a], screen[b], screen[c]];
        let area = cross(p, q, r);
        if area.abs() < 1e-4 {
            continue;
        }
        let pa = Vec3::from(mesh.pos[a]);
        let pb = Vec3::from(mesh.pos[b]);
        let pc = Vec3::from(mesh.pos[c]);
        let face_n = mesh
            .nrm
            .get(a)
            .copied()
            .map(Vec3::from)
            .filter(|n| n.length_squared() > 0.2)
            .unwrap_or_else(|| (pb - pa).cross(pc - pa).normalize_or_zero());
        let min = p.min(q).min(r);
        let max = p.max(q).max(r);
        let y0 = min.y.floor().max(0.0) as usize;
        let y1 = max.y.ceil().min((sh - 1) as f32) as usize;
        let x0 = min.x.floor().max(0.0) as usize;
        let x1 = max.x.ceil().min((sw - 1) as f32) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let s = Vec3::new(x as f32 + 0.5, y as f32 + 0.5, 0.0);
                let w0 = cross(q, r, s) / area;
                let w1 = cross(r, p, s) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -0.001 || w1 < -0.001 || w2 < -0.001 {
                    continue;
                }
                let d = w0 * p.z + w1 * q.z + w2 * r.z;
                let idx = y * sw + x;
                if d > depths[idx] {
                    depths[idx] = d;
                    normals[idx] = face_n;
                    let wy = w0 * pa.y + w1 * pb.y + w2 * pc.y;
                    heights[idx] = ((wy - wy_lo) / wy_span).clamp(0.0, 1.0);
                }
            }
        }
    }

    let key_dir = Vec3::new(0.34, 0.80, 0.49).normalize();
    let depth_step = span.z * if emplacement { 0.062 } else { 0.074 };
    let mut hi_rgba = vec![[0u8; 4]; count];
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;

    for y in 0..sh {
        for x in 0..sw {
            let i = y * sw + x;
            let d = depths[i];
            if !d.is_finite() {
                continue;
            }
            let n = normals[i];
            let wy = heights[i];
            let cardinal = [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ];
            let mut silhouette = false;
            let mut groove = false;
            let mut ridge = false;
            for (nx, ny) in cardinal {
                if nx >= sw || ny >= sh || !depths[ny * sw + nx].is_finite() {
                    silhouette = true;
                } else {
                    let nd = depths[ny * sw + nx];
                    let nn = normals[ny * sw + nx];
                    if nd - d > depth_step {
                        groove = true;
                    } else if d - nd > depth_step || n.dot(nn) < 0.52 {
                        ridge = true;
                    }
                }
            }
            if !silhouette {
                for (dx, dy) in [(-1isize, -1isize), (1, -1), (-1, 1), (1, 1)] {
                    let nx = x.wrapping_add_signed(dx);
                    let ny = y.wrapping_add_signed(dy);
                    if nx >= sw || ny >= sh || !depths[ny * sw + nx].is_finite() {
                        silhouette = true;
                        break;
                    }
                }
            }
            // Second hi-res ring (~1px contour after 2x2 downsample) only on thick hull regions
            // where the opposite side is solid, preserving internal plasticity on thin legs/barrels.
            let mut soft_silhouette = false;
            if !silhouette && !groove && !pure_silhouette {
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx2 = x.wrapping_add_signed(dx * 2);
                    let ny2 = y.wrapping_add_signed(dy * 2);
                    let bx = x.wrapping_add_signed(-dx);
                    let by = y.wrapping_add_signed(-dy);
                    let opp_solid = bx < sw && by < sh && depths[by * sw + bx].is_finite();
                    if opp_solid && (nx2 >= sw || ny2 >= sh || !depths[ny2 * sw + nx2].is_finite()) {
                        soft_silhouette = true;
                        break;
                    }
                }
            }

            let key = n.dot(key_dir).clamp(-0.2, 1.0);
            let shade = (0.42 + 0.44 * key.max(0.0) + 0.18 * wy).clamp(0.0, 1.0);

            hi_rgba[i] = if pure_silhouette {
                if silhouette {
                    // Bright crisp 0.94 silhouette rim.
                    [to_u8(0.91), to_u8(0.95), to_u8(0.99), 255]
                } else if groove {
                    // Deep graphite seam separating legs, turret ring and gun barrel.
                    [to_u8(0.04), to_u8(0.07), to_u8(0.11), 252]
                } else {
                    // Broad tonal separation preserves turret/leg structure at dock size.
                    let lum = (0.28 + 0.58 * shade).clamp(0.28, 0.86);
                    let v = if ridge { (lum + 0.10).min(0.94) } else { lum };
                    [
                        to_u8(v * 0.93),
                        to_u8(v * 0.97),
                        to_u8((v + 0.03).min(1.0)),
                        255,
                    ]
                }
            } else if silhouette {
                [to_u8(0.90), to_u8(0.95), to_u8(0.99), 255]
            } else if groove {
                [to_u8(0.12), to_u8(0.15), to_u8(0.18), 255]
            } else {
                let base = 0.30 + 0.62 * shade;
                let rim = if n.y > 0.55 { 0.08 } else { 0.0 };
                let body = [
                    (base * 0.92 + rim).min(1.0),
                    (base * 0.97 + rim).min(1.0),
                    (base + 0.04 + rim).min(1.0),
                ];
                // Strictly 1px hi-res monochrome structural datum line at wy ~ 0.22 (zero amber/cyan).
                let pinstripe = !emplacement
                    && n.y.abs() < 0.45
                    && key > 0.25
                    && y > 0
                    && depths[(y - 1) * sw + x].is_finite()
                    && heights[(y - 1) * sw + x] >= 0.22
                    && wy < 0.22
                    && (heights[(y - 1) * sw + x] - wy) < 0.08;
                let rgb = if soft_silhouette {
                    [
                        0.20 * 0.88 + 0.80 * body[0],
                        0.20 * 0.93 + 0.80 * body[1],
                        0.20 * 0.98 + 0.80 * body[2],
                    ]
                } else if pinstripe {
                    body.map(|c| (c + 0.20).min(1.0))
                } else if ridge {
                    body.map(|c| (c + 0.22).min(1.0))
                } else {
                    body
                };
                [to_u8(rgb[0]), to_u8(rgb[1]), to_u8(rgb[2]), 255]
            };
        }
    }

    // 2x2 premultiplied-alpha box downsample for crisp anti-aliased edges and barrels.
    let mut pixels = vec![0u8; out_w * out_h * 4];
    for oy in 0..out_h {
        for ox in 0..out_w {
            let mut r_sum = 0u32;
            let mut g_sum = 0u32;
            let mut b_sum = 0u32;
            let mut a_sum = 0u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let p = hi_rgba[(oy * 2 + dy) * sw + (ox * 2 + dx)];
                    let a = u32::from(p[3]);
                    r_sum += u32::from(p[0]) * a;
                    g_sum += u32::from(p[1]) * a;
                    b_sum += u32::from(p[2]) * a;
                    a_sum += a;
                }
            }
            let k = (oy * out_w + ox) * 4;
            if a_sum > 0 {
                pixels[k] = (r_sum / a_sum).min(255) as u8;
                pixels[k + 1] = (g_sum / a_sum).min(255) as u8;
                pixels[k + 2] = (b_sum / a_sum).min(255) as u8;
                pixels[k + 3] = (a_sum / 4).min(255) as u8;
            }
        }
    }

    let mut image = Image::new(
        Extent3d {
            width: out_w as u32,
            height: out_h as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = bevy::image::ImageSampler::linear();
    image
}

fn divider(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Node {
            width: px(1),
            height: px(14),
            flex_shrink: 0.,
            ..default()
        },
        BackgroundColor(panel::theme::FRAME),
        Pickable::IGNORE,
    ));
}

fn segment_button(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    name: &str,
    action: Action,
) {
    let key = DeckControl::Action(action);
    p.spawn((
        Part::Command(action),
        Button,
        panel::theme::Style::Pixel,
        action,
        Node {
            flex_shrink: 0.,
            height: px(26),
            padding: UiRect::axes(px(3), px(2)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        p.spawn((
            Visual::CommandLabel(key, true),
            Text::new(name),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..font.clone()
            },
            TextLayout::no_wrap(),
            TextColor(panel::theme::MUTED),
            LetterSpacing::Px(0.2),
            Pickable::IGNORE,
        ));
    });
}

fn action_button(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    name: &str,
    icon: &Handle<Image>,
    control: DeckControl,
) {
    let mut cmd = p.spawn((
        match control {
            DeckControl::Action(a) => Part::Command(a),
            DeckControl::Rally => Part::Rally,
        },
        Button,
        panel::theme::Style::Pixel,
        Node {
            flex_shrink: 0.,
            height: px(26),
            padding: UiRect::axes(px(6), px(2)),
            column_gap: px(4),
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ));
    if let DeckControl::Action(action) = control {
        cmd.insert(action);
    }
    cmd.with_children(|p| {
        p.spawn((
            Visual::CommandIcon(control),
            ImageNode {
                image: icon.clone(),
                color: panel::theme::INSTRUMENT,
                ..default()
            },
            Node {
                width: px(13),
                height: px(13),
                flex_shrink: 0.,
                ..default()
            },
            Pickable::IGNORE,
        ));
        p.spawn((
            Visual::CommandLabel(control, false),
            Text::new(name),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..font.clone()
            },
            TextLayout::no_wrap(),
            TextColor(panel::theme::TEXT),
            LetterSpacing::Px(0.2),
            Pickable::IGNORE,
        ));
    });
}

fn icon_button(
    p: &mut ChildSpawnerCommands,
    icon: &Handle<Image>,
    action: Action,
) {
    let key = DeckControl::Action(action);
    p.spawn((
        Part::Command(action),
        Button,
        panel::theme::Style::Pixel,
        action,
        Node {
            width: px(26),
            height: px(26),
            flex_shrink: 0.,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        p.spawn((
            Visual::CommandIcon(key),
            ImageNode {
                image: icon.clone(),
                color: panel::theme::INSTRUMENT,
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
    });
}

pub(super) fn build(
    commands: &mut Commands,
    camera: Entity,
    _fallback: &TextFont,
    fonts: &mut Assets<Font>,
    images: &mut Assets<Image>,
) {
    let faces = panel::theme::Fonts::load(fonts);
    let font = faces.pixel;
    let data_font = faces.data;
    let [
        icon_camera,
        icon_crosshair,
        icon_eye,
        icon_flag,
        icon_box,
        icon_hammer,
        icon_zap,
        icon_radiation,
    ] = [
        include_bytes!("../../../../../../data/ui/icons/camera.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/crosshair.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/eye.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/flag.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/box.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/hammer.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/zap.rgba").as_slice(),
        include_bytes!("../../../../../../data/ui/icons/radiation.rgba").as_slice(),
    ]
    .map(|data| {
        let mut img = Image::new(
            Extent3d {
                width: 40,
                height: 40,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data.to_vec(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        img.sampler = bevy::image::ImageSampler::linear();
        images.add(img)
    });

    commands
        .spawn((
            Part::Deck,
            panel::PanelRoot,
            panel::HitIsland,
            panel::theme::Style::Pixel,
            optical_ui::Rail,
            ui_motion::Target::panel(ui_motion::Role::Panel),
            RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            GlobalZIndex(12),
            Node {
                position_type: PositionType::Absolute,
                right: px(DOCK_RIGHT),
                bottom: px(16),
                width: px(WIDTH),
                padding: UiRect::axes(px(11), px(8)),
                border: UiRect::ZERO,
                row_gap: px(5),
                flex_direction: FlexDirection::Column,
                display: Display::None,
                ..default()
            },
            BackgroundColor(panel::theme::PANEL_GLASS.with_alpha(0.65)),
            BorderColor::all(Color::NONE),
            FocusPolicy::Block,
        ))
        .with_children(|p| {
            panel::theme::corners_sized(p, 4., panel::theme::INSTRUMENT.with_alpha(0.20));
            // Row 1: Technical unit schematic + single-line callsign & tier badge + local status.
            p.spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(8),
                    width: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
                FocusPolicy::Pass,
            ))
            .with_children(|p| {
                p.spawn((
                    Visual::UnitThumb,
                    ImageNode::default(),
                    Node {
                        width: px(60),
                        height: px(32),
                        flex_shrink: 0.,
                        display: Display::None,
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                p.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(1),
                        min_width: px(0),
                        flex_grow: 1.,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    p.spawn((
                        Node {
                            width: percent(100),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            column_gap: px(6),
                            ..default()
                        },
                        Pickable::IGNORE,
                        FocusPolicy::Pass,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            Node {
                                min_width: px(0),
                                flex_grow: 1.,
                                overflow: Overflow::clip_x(),
                                ..default()
                            },
                            Pickable::IGNORE,
                            FocusPolicy::Pass,
                        ))
                        .with_children(|p| {
                            p.spawn((
                                Caption::Title,
                                Text::new(""),
                                TextFont {
                                    font_size: FontSize::Px(15.0),
                                    ..font.clone()
                                },
                                TextLayout::no_wrap(),
                                LetterSpacing::Px(0.6),
                                TextColor(panel::theme::CYAN),
                                Pickable::IGNORE,
                            ));
                        });
                        p.spawn((
                            Node {
                                height: px(18),
                                padding: UiRect::horizontal(px(5)),
                                border: UiRect::all(px(1)),
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                flex_shrink: 0.,
                                ..default()
                            },
                            BackgroundColor(Color::NONE),
                            BorderColor::all(panel::theme::LAVENDER.with_alpha(0.45)),
                            Pickable::IGNORE,
                            FocusPolicy::Pass,
                        ))
                        .with_children(|p| {
                            p.spawn((
                                Caption::Tier,
                                Text::new(""),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..data_font.clone()
                                },
                                TextLayout::no_wrap(),
                                TextColor(panel::theme::LAVENDER),
                                Pickable::IGNORE,
                            ));
                        });
                    });
                    p.spawn((
                        Node {
                            width: percent(100),
                            min_width: px(0),
                            overflow: Overflow::clip_x(),
                            ..default()
                        },
                        Pickable::IGNORE,
                        FocusPolicy::Pass,
                    ))
                    .with_children(|p| {
                        p.spawn((
                            Caption::Status,
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(12.5),
                                ..font.clone()
                            },
                            TextLayout::no_wrap(),
                            TextColor(panel::theme::MUTED),
                            Pickable::IGNORE,
                        ));
                    });
                });
            });

            // Row 2: Core integrity bar (`ЯДРО [16x 3px pips] 100%`).
            p.spawn((
                Node {
                    width: percent(100),
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                },
                Pickable::IGNORE,
                FocusPolicy::Pass,
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new("ЯДРО"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..font.clone()
                    },
                    TextLayout::no_wrap(),
                    LetterSpacing::Px(1.4),
                    TextColor(panel::theme::MUTED),
                    Pickable::IGNORE,
                ));
                p.spawn((
                    Node {
                        column_gap: px(2),
                        flex_grow: 1.,
                        height: px(3),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    for i in 0..PIPS {
                        p.spawn((
                            Part::Pip(i),
                            Node {
                                flex_grow: 1.,
                                height: px(3),
                                ..default()
                            },
                            BackgroundColor(panel::theme::CYAN),
                            Pickable::IGNORE,
                        ));
                    }
                });
                p.spawn((
                    Node {
                        min_width: px(30),
                        justify_content: JustifyContent::FlexEnd,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    p.spawn((
                        Caption::Integrity,
                        Text::new("100%"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..panel::theme::data_font(&font)
                        },
                        TextLayout::no_wrap(),
                        TextColor(panel::theme::TEXT),
                        Pickable::IGNORE,
                    ));
                });
            });

            // Row 3: Left tactical mode segmented-control / context actions + right 26x26 view utilities.
            p.spawn((
                Node {
                    width: percent(100),
                    align_items: AlignItems::Center,
                    column_gap: px(5),
                    row_gap: px(4),
                    flex_wrap: FlexWrap::Wrap,
                    ..default()
                },
                Pickable::IGNORE,
                FocusPolicy::Pass,
            ))
            .with_children(|p| {
                // Tactical ammo segmented control (Tank / Artillery).
                p.spawn((
                    Part::Group(ControlGroup::Ammo),
                    Node {
                        align_items: AlignItems::Center,
                        height: px(26),
                        display: Display::None,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    let segments = [
                        ("По цели", Action::BattleWeapon(None)),
                        ("Фугас", Action::BattleWeapon(Some(BattleWeapon::Blast))),
                        ("ББ", Action::BattleWeapon(Some(BattleWeapon::Kinetic))),
                        ("Энергия", Action::BattleWeapon(Some(BattleWeapon::Energy))),
                        ("Огнемёт", Action::BattleWeapon(Some(BattleWeapon::Flame))),
                    ];
                    for (idx, (label, action)) in segments.into_iter().enumerate() {
                        if idx > 0 {
                            if action == Action::BattleWeapon(Some(BattleWeapon::Flame)) {
                                p.spawn((
                                    Part::CommandDivider(action),
                                    Node {
                                        width: px(1),
                                        height: px(14),
                                        flex_shrink: 0.,
                                        ..default()
                                    },
                                    BackgroundColor(panel::theme::FRAME),
                                    Pickable::IGNORE,
                                ));
                            } else {
                                divider(p);
                            }
                        }
                        segment_button(p, &font, label, action);
                    }
                });

                // Crawler mode segmented control (`Ехать | Сбор | Бурить`).
                p.spawn((
                    Part::Group(ControlGroup::CrawlerModes),
                    Node {
                        align_items: AlignItems::Center,
                        height: px(26),
                        display: Display::None,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    let segments = [
                        ("Ехать", Action::CrawlerMode(CrawlerMode::Move)),
                        ("Сбор", Action::CrawlerMode(CrawlerMode::Reclaim)),
                        ("Бурить", Action::CrawlerMode(CrawlerMode::Drill)),
                        ("Участок", Action::MiningRegionTool),
                    ];
                    for (idx, (label, action)) in segments.into_iter().enumerate() {
                        if idx > 0 {
                            divider(p);
                        }
                        segment_button(p, &font, label, action);
                    }
                });

                // Context unit actions (Factory rally & upgrade, Crawler unload & drones, Support, Nuclear launch).
                p.spawn((
                    Part::Group(ControlGroup::Actions),
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: px(4),
                        display: Display::None,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    action_button(p, &font, "Сбор", &icon_flag, DeckControl::Rally);
                    action_button(
                        p,
                        &font,
                        "Улучшить",
                        &icon_hammer,
                        DeckControl::Action(Action::UpgradeKil),
                    );
                    action_button(
                        p,
                        &font,
                        "Разгрузка",
                        &icon_box,
                        DeckControl::Action(Action::CrawlerUnload),
                    );
                    icon_button(p, &icon_hammer, Action::UpgradeCrawler);
                    action_button(
                        p,
                        &font,
                        "Саппорт",
                        &icon_zap,
                        DeckControl::Action(Action::ElectricSupport),
                    );
                    action_button(
                        p,
                        &font,
                        "Пуск",
                        &icon_radiation,
                        DeckControl::Action(Action::NuclearLaunch),
                    );
                });

                // Compact 26x26 view utilities on the right (`К юниту`, `Радиус`, `1-е лицо`).
                p.spawn((
                    Node {
                        margin: UiRect::left(Val::Auto),
                        column_gap: px(2),
                        align_items: AlignItems::Center,
                        flex_shrink: 0.,
                        ..default()
                    },
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ))
                .with_children(|p| {
                    icon_button(p, &icon_camera, Action::Own);
                    icon_button(p, &icon_crosshair, Action::Ranges);
                    icon_button(p, &icon_eye, Action::FirstPerson);
                });
            });
        });

    commands
        .spawn((
            Part::Tooltip,
            ui_motion::Target {
                role: ui_motion::Role::Tooltip,
                group: 8,
                active: None,
            },
            panel::PanelRoot,
            panel::theme::Style::Pixel,
            RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            GlobalZIndex(35),
            Node {
                position_type: PositionType::Absolute,
                right: px(DOCK_RIGHT),
                bottom: px(126),
                width: px(WIDTH),
                padding: UiRect::all(px(8)),
                border: UiRect {
                    top: px(2),
                    left: px(1),
                    right: px(1),
                    bottom: px(1),
                },
                display: Display::None,
                ..default()
            },
            BackgroundColor(panel::theme::PANEL_SHEET),
            BorderColor::all(panel::theme::CYAN.with_alpha(0.62)),
            Pickable::IGNORE,
            FocusPolicy::Pass,
        ))
        .with_children(|p| {
            panel::theme::corners(p);
            p.spawn((
                Caption::Tooltip,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(12.5),
                    ..font
                },
                TextColor(panel::theme::TEXT),
                Pickable::IGNORE,
            ));
        });
}
