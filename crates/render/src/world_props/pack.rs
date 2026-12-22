use super::{surface, vpak};
use crate::world_light::Mood;
use bevy::{
    asset::RenderAssetUsages,
    mesh::VertexAttributeValues,
    prelude::*,
    render::render_resource::{Face, PrimitiveTopology},
};
use std::collections::BTreeMap;

pub const SHAPES: &[u8] = include_bytes!("../../../../data/asset-studio/world/mesh.bin");
pub const MAPS: [&[u8]; 9] = [
    include_bytes!("../../../../data/asset-studio/world/alpine.bin"),
    include_bytes!("../../../../data/asset-studio/world/quarries.bin"),
    include_bytes!("../../../../data/asset-studio/world/kamenets.bin"),
    include_bytes!("../../../../data/asset-studio/world/km.bin"),
    include_bytes!("../../../../data/asset-studio/world/ore-junction.bin"),
    include_bytes!("../../../../data/asset-studio/world/wind-ridge.bin"),
    include_bytes!("../../../../data/asset-studio/world/basalt-rift.bin"),
    include_bytes!("../../../../data/asset-studio/world/caldera.bin"),
    include_bytes!("../../../../data/asset-studio/world/proving-ground-v2.bin"),
];

/// `WKM3` per-mesh material flags (`mat_flags: u8`).
pub const MAT_FLAG_ALPHA_MASK: u8 = 1 << 0;
pub const MAT_FLAG_EMISSIVE_WINDOW: u8 = 1 << 1;
pub const MAT_FLAG_NO_CAST_SHADOW: u8 = 1 << 2;
pub const MAT_FLAGS_KNOWN: u8 =
    MAT_FLAG_ALPHA_MASK | MAT_FLAG_EMISSIVE_WINDOW | MAT_FLAG_NO_CAST_SHADOW;

/// Sentinel `surface_id` in `WKM3` that falls back to `surface::kind_for_mesh(name)`.
pub const SURFACE_ID_INFER: u8 = 255;

#[derive(serde::Deserialize)]
pub struct Kit {
    pub schema: String,
    pub ground: i32,
    pub blocks: Vec<[i32; 7]>,
    pub kinds: Vec<String>,
}

/// Decoded world-kit mesh, PBR material, and runtime shadow/window metadata.
pub struct MeshEntry {
    pub mesh: Mesh,
    pub material: StandardMaterial,
    pub surface: surface::SurfaceKind,
    pub cast_shadow: bool,
    pub is_window: bool,
    pub alpha_mask: bool,
}

pub type Library = BTreeMap<String, MeshEntry>;

/// Calibrated interior window glow scaled to the active photometric `Mood`.
/// Dusk warms villages and hangars cleanly against twilight; Golden/Overcast stay subtle.
pub fn window_emissive_for_mood(mood: Mood) -> LinearRgba {
    match mood {
        Mood::Dusk => LinearRgba::rgb(2.40, 1.55, 0.72),
        Mood::Overcast => LinearRgba::rgb(0.68, 0.48, 0.24),
        Mood::Golden => LinearRgba::rgb(0.42, 0.30, 0.16),
        Mood::Legacy => LinearRgba::BLACK,
    }
}

/// Number of pre-baked woodland foliage botanical tone variants sharing the same `FoliageCards` PBR textures.
pub const FOLIAGE_TONE_COUNT: usize = 6;

/// 6 natural botanical tint multipliers for woodland foliage (`pine`, `pine_mid`,
/// `pine_far`, and `shrub`), sharing the exact same `FoliageCards` PBR textures (0 extra VRAM).
pub const FOLIAGE_TONE_TINTS: [[f32; 3]; FOLIAGE_TONE_COUNT] = [
    [0.86, 0.93, 0.91], // 0: deep blue-spruce
    [1.00, 1.00, 1.00], // 1: sunlit highland pine
    [1.05, 1.01, 0.85], // 2: alpine olive
    [1.12, 0.97, 0.79], // 3: sun-warmed conifer
    [0.80, 0.88, 0.81], // 4: mossy-dark old-growth fir
    [0.93, 0.99, 0.88], // 5: fresh young conifer
];

/// Deterministic 6-tone woodland foliage variant index from integer world-cell `(x, z)`.
#[inline]
pub const fn foliage_tone_index(x: i32, z: i32) -> usize {
    let mut h = (x as u32).wrapping_mul(73_856_093) ^ (z as u32).wrapping_mul(19_349_663);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    (h % FOLIAGE_TONE_COUNT as u32) as usize
}

/// True for woodland canopy/understory props that share the 6-tone `FoliageCards` palette.
#[inline]
pub fn is_woodland_foliage_kind(kind: &str) -> bool {
    matches!(kind, "pine" | "pine_mid" | "pine_far" | "shrub")
}

/// Build 6 pre-baked `StandardMaterial` variants from a base `FoliageCards` material,
/// sharing every texture handle while applying subtle natural botanical tints.
pub fn foliage_tone_materials(base: &StandardMaterial) -> [StandardMaterial; FOLIAGE_TONE_COUNT] {
    let base_lin = base.base_color.to_linear();
    FOLIAGE_TONE_TINTS.map(|[r, g, b]| {
        let mut m = base.clone();
        m.base_color = Color::LinearRgba(LinearRgba::new(
            base_lin.red * r,
            base_lin.green * g,
            base_lin.blue * b,
            base_lin.alpha,
        ));
        m
    })
}

fn fallback_uv(p: [f32; 3], n: [f32; 3]) -> [f32; 2] {
    let [ax, ay, az] = n.map(f32::abs);
    if ay >= ax && ay >= az {
        [p[0] * 2.0, p[2] * 2.0]
    } else if ax >= az {
        [p[2] * 2.0, p[1] * 2.0]
    } else {
        [p[0] * 2.0, p[1] * 2.0]
    }
}

fn compute_tangents(positions: &[[f32; 3]], normals: &[[f32; 3]], uvs: &[[f32; 2]]) -> Vec<[f32; 4]> {
    let count = positions.len();
    let mut tan1 = vec![Vec3::ZERO; count];
    let mut tan2 = vec![Vec3::ZERO; count];
    for i in (0..count).step_by(3) {
        let (p0, p1, p2) = (
            Vec3::from(positions[i]),
            Vec3::from(positions[i + 1]),
            Vec3::from(positions[i + 2]),
        );
        let (uv0, uv1, uv2) = (
            Vec2::from(uvs[i]),
            Vec2::from(uvs[i + 1]),
            Vec2::from(uvs[i + 2]),
        );
        let dp1 = p1 - p0;
        let dp2 = p2 - p0;
        let du1 = uv1.x - uv0.x;
        let dv1 = uv1.y - uv0.y;
        let du2 = uv2.x - uv0.x;
        let dv2 = uv2.y - uv0.y;
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() > 1e-8 {
            let inv = 1.0 / det;
            let sdir = (dp1 * dv2 - dp2 * dv1) * inv;
            let tdir = (dp2 * du1 - dp1 * du2) * inv;
            for k in 0..3 {
                tan1[i + k] += sdir;
                tan2[i + k] += tdir;
            }
        }
    }
    (0..count)
        .map(|i| {
            let n = Vec3::from(normals[i]).normalize_or_zero();
            let t_raw = tan1[i] - n * n.dot(tan1[i]);
            if t_raw.length_squared() > 1e-8 {
                let t = t_raw.normalize();
                let sign = if n.cross(t).dot(tan2[i]) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                [t.x, t.y, t.z, sign]
            } else {
                let up = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                let t = up.cross(n).normalize_or_zero();
                [t.x, t.y, t.z, 1.0]
            }
        })
        .collect()
}

fn read_f32(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().unwrap())
}

fn decode_vertices(payload: &[u8], count: usize, stride: usize) -> Option<Mesh> {
    let mut positions = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let mut colors = Vec::with_capacity(count);
    for v in payload.chunks_exact(stride) {
        let vec3 = |i| [i, i + 4, i + 8].map(|j| read_f32(&v[j..j + 4]));
        let (p, n) = (vec3(0), vec3(12));
        if !p.iter().all(|x| x.is_finite() && x.abs() <= 2.0)
            || !n.iter().all(|x| x.is_finite())
            || !(0.998..=1.002).contains(&Vec3::from(n).length_squared())
        {
            return None;
        }
        let (uv, rgb_off) = if stride == 36 {
            let uv = [read_f32(&v[24..28]), read_f32(&v[28..32])];
            if !uv.iter().all(|x| x.is_finite() && x.abs() <= 32.0) {
                return None;
            }
            (uv, 32)
        } else {
            (fallback_uv(p, n), 24)
        };
        positions.push(p);
        normals.push(n);
        uvs.push(uv);
        colors.push(
            LinearRgba::from(Color::srgb_u8(v[rgb_off + 2], v[rgb_off + 1], v[rgb_off]))
                .to_f32_array(),
        );
    }
    let tangents = compute_tangents(&positions, &normals, &uvs);
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    Some(mesh)
}

fn decode_wkm1_or_wkm2(mut src: &[u8], stride: usize) -> Option<Library> {
    let mut library = Library::default();
    while !src.is_empty() {
        let header = src.get(..32)?;
        let name = std::str::from_utf8(&header[..16])
            .ok()?
            .trim_end_matches('\0');
        let [rough, metal, transmission] = [16, 20, 24].map(|i| read_f32(&header[i..i + 4]));
        let count = u32::from_le_bytes(header[28..].try_into().ok()?) as usize;
        if count == 0
            || count > 100_000
            || !count.is_multiple_of(3)
            || name.is_empty()
            || library.contains_key(name)
            || ![rough, metal, transmission]
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return None;
        }
        let payload_end = 32usize.checked_add(count.checked_mul(stride)?)?;
        let mesh = decode_vertices(src.get(32..payload_end)?, count, stride)?;
        // Only open grass blades are two-sided in WKM1/WKM2; closed pine/shrub volumes keep backface culling.
        let two_sided = name == "grass";
        let material = StandardMaterial {
            perceptual_roughness: rough,
            metallic: metal,
            diffuse_transmission: transmission,
            double_sided: two_sided,
            cull_mode: (!two_sided).then_some(Face::Back),
            ..default()
        };
        library.insert(
            name.to_owned(),
            MeshEntry {
                mesh,
                material,
                surface: surface::kind_for_mesh(name),
                cast_shadow: name != "grass",
                is_window: false,
                alpha_mask: false,
            },
        );
        src = &src[payload_end..];
    }
    (!library.is_empty()).then_some(library)
}

/// Upgrade legacy baked `WKM3` surface IDs for horizontal paving & concrete pads:
/// older `mesh.bin` builds encoded `"stone"` and `"pier"` as `Masonry` (1, `Bricks105`)
/// and `"deck*"` as `AsphaltDeck` (4). Keep vertical masonry walls on `Masonry` and
/// preserve any explicit new `PavingCobble` (11) / `ConcretePad` (12) IDs unchanged.
fn remap_legacy_surface(name: &str, surface: surface::SurfaceKind) -> surface::SurfaceKind {
    match (name, surface) {
        ("stone", surface::SurfaceKind::Masonry) => surface::SurfaceKind::PavingCobble,
        ("pier", surface::SurfaceKind::Masonry) => surface::SurfaceKind::ConcretePad,
        (
            "deck" | "deck_center" | "deck_line" | "deck_edge",
            surface::SurfaceKind::AsphaltDeck,
        ) => surface::SurfaceKind::ConcretePad,
        _ => surface,
    }
}

fn decode_wkm3_stream(mut src: &[u8], expected_meshes: Option<usize>) -> Option<Library> {
    const STRIDE: usize = 36;
    let mut library = Library::default();
    while !src.is_empty() {
        let name_len = u16::from_le_bytes(src.get(..2)?.try_into().ok()?) as usize;
        if name_len == 0 || name_len > 64 {
            return None;
        }
        let name_end = 2usize.checked_add(name_len)?;
        let name = std::str::from_utf8(src.get(2..name_end)?).ok()?;
        if name.is_empty()
            || name.chars().any(char::is_control)
            || library.contains_key(name)
        {
            return None;
        }
        let meta_end = name_end.checked_add(14)?;
        let meta = src.get(name_end..meta_end)?;
        let rough = read_f32(&meta[0..4]);
        let metal = read_f32(&meta[4..8]);
        let surface_id = meta[8];
        let mat_flags = meta[9];
        let count = u32::from_le_bytes(meta[10..14].try_into().ok()?) as usize;

        if count == 0
            || count > 100_000
            || !count.is_multiple_of(3)
            || (mat_flags & !MAT_FLAGS_KNOWN) != 0
            || ![rough, metal]
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return None;
        }
        let raw_surface = if surface_id == SURFACE_ID_INFER {
            surface::kind_for_mesh(name)
        } else {
            surface::SurfaceKind::from_id(surface_id)?
        };
        let surface_kind = remap_legacy_surface(name, raw_surface);
        let payload_end = meta_end.checked_add(count.checked_mul(STRIDE)?)?;
        let mesh = decode_vertices(src.get(meta_end..payload_end)?, count, STRIDE)?;

        let alpha_mask = (mat_flags & MAT_FLAG_ALPHA_MASK) != 0;
        let is_window = (mat_flags & MAT_FLAG_EMISSIVE_WINDOW) != 0;
        let cast_shadow = (mat_flags & MAT_FLAG_NO_CAST_SHADOW) == 0;

        let mut material = StandardMaterial {
            perceptual_roughness: if is_window { 0.08 } else { rough },
            metallic: metal,
            double_sided: alpha_mask,
            cull_mode: (!alpha_mask).then_some(Face::Back),
            alpha_mode: if alpha_mask {
                AlphaMode::Mask(0.42)
            } else {
                AlphaMode::Opaque
            },
            ..default()
        };
        if is_window {
            material.reflectance = 0.90;
        }

        library.insert(
            name.to_owned(),
            MeshEntry {
                mesh,
                material,
                surface: surface_kind,
                cast_shadow,
                is_window,
                alpha_mask,
            },
        );
        src = &src[payload_end..];
    }
    if let Some(expected) = expected_meshes {
        if library.len() != expected {
            return None;
        }
    }
    (!library.is_empty()).then_some(library)
}

pub fn decode(bytes: &[u8]) -> Option<Library> {
    if let Some(rest) = bytes.strip_prefix(b"WKM3") {
        // Primary WKM3 layout streams per-mesh headers immediately after `b"WKM3"`, matching `WKM2`.
        if let Some(lib) = decode_wkm3_stream(rest, None) {
            return Some(lib);
        }
        // Tolerate an explicit leading `u32` mesh count only when bytes `6..8` are NUL (`count in 1..=256`).
        if rest.len() > 4 && rest[2] == 0 && rest[3] == 0 {
            let count = u32::from_le_bytes(rest[..4].try_into().ok()?) as usize;
            if (1..=256).contains(&count) {
                return decode_wkm3_stream(&rest[4..], Some(count));
            }
        }
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(b"WKM2") {
        return decode_wkm1_or_wkm2(rest, 36);
    }
    if let Some(rest) = bytes.strip_prefix(b"WKM1") {
        return decode_wkm1_or_wkm2(rest, 28);
    }
    None
}

/// Built-in facade casement window-pane variants synthesized in code so village
/// `wall` and `masonry` bays glow warm amber at `Mood::Dusk` with zero `.vpak`
/// or `WKM3` binary format changes.
pub const WALL_WINDOW_VARIANTS: [&str; 4] = [
    "wall_windows",
    "wall_windows_1",
    "wall_windows_2",
    "wall_windows_3",
];

pub const MASONRY_WINDOW_VARIANTS: [&str; 2] = ["masonry_windows", "masonry_windows_1"];

fn push_window_pane_quad(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    uvs: &mut Vec<[f32; 2]>,
    colors: &mut Vec<[f32; 4]>,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    z: f32,
    front_pos_z: bool,
    cell: (u8, u8),
) {
    let u0 = f32::from(cell.0) * 0.25 + 0.008;
    let u1 = f32::from(cell.0 + 1) * 0.25 - 0.008;
    let v0 = f32::from(cell.1) * 0.25 + 0.008;
    let v1 = f32::from(cell.1 + 1) * 0.25 - 0.008;
    let (n, quad_pos, quad_uv) = if front_pos_z {
        (
            [0.0, 0.0, 1.0],
            [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]],
            [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
        )
    } else {
        (
            [0.0, 0.0, -1.0],
            [[x1, y0, z], [x0, y0, z], [x0, y1, z], [x1, y1, z]],
            [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
        )
    };
    for idx in [0usize, 1, 2, 0, 2, 3] {
        positions.push(quad_pos[idx]);
        normals.push(n);
        uvs.push(quad_uv[idx]);
        colors.push([1.0, 1.0, 1.0, 1.0]);
    }
}

fn build_facade_window_entry(
    front_cells: [(u8, u8); 2],
    back_cells: Option<[(u8, u8); 2]>,
) -> MeshEntry {
    // Matches the exact casement glass insets of `wall` and `masonry` in `mesh.bin`
    // (`wx in {0.125, 0.605}`, `w = 0.27`, `win_y = 0.34`, `win_h = 0.42`, glass inset
    // `8%..92%` in X and `7%..92%` in Y). Placed at `z = 1.0165` so the pane sits cleanly
    // in front of the `z = 1.015` dark glass box and behind the `z = 1.019..1.020` mullions.
    const PANES: [(f32, f32); 2] = [(0.1466, 0.3734), (0.6266, 0.8534)];
    const Y0: f32 = 0.3694;
    const Y1: f32 = 0.7264;
    const FRONT_Z: f32 = 1.0165;
    const BACK_Z: f32 = -0.0215;

    let quad_count = if back_cells.is_some() { 4 } else { 2 };
    let vcap = quad_count * 6;
    let mut positions = Vec::with_capacity(vcap);
    let mut normals = Vec::with_capacity(vcap);
    let mut uvs = Vec::with_capacity(vcap);
    let mut colors = Vec::with_capacity(vcap);

    for (&(x0, x1), &cell) in PANES.iter().zip(front_cells.iter()) {
        push_window_pane_quad(
            &mut positions,
            &mut normals,
            &mut uvs,
            &mut colors,
            x0,
            x1,
            Y0,
            Y1,
            FRONT_Z,
            true,
            cell,
        );
    }
    if let Some(back) = back_cells {
        for (&(x0, x1), &cell) in PANES.iter().zip(back.iter()) {
            push_window_pane_quad(
                &mut positions,
                &mut normals,
                &mut uvs,
                &mut colors,
                x0,
                x1,
                Y0,
                Y1,
                BACK_Z,
                false,
                cell,
            );
        }
    }

    let tangents = compute_tangents(&positions, &normals, &uvs);
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);

    let material = StandardMaterial {
        perceptual_roughness: 0.08,
        metallic: 0.10,
        reflectance: 0.90,
        double_sided: false,
        cull_mode: Some(Face::Back),
        alpha_mode: AlphaMode::Opaque,
        ..default()
    };

    MeshEntry {
        mesh,
        material,
        surface: surface::SurfaceKind::WindowInterior,
        cast_shadow: false,
        is_window: true,
        alpha_mask: false,
    }
}

/// Insert built-in `wall_windows*` and `masonry_windows*` companion meshes into a decoded
/// `Library` before `attach_surfaces` / `attach_surface_sets` so village house facades
/// receive `WindowInterior` textures and warm `Mood::Dusk` glow without changing `.vpak`/`WKM3`.
pub fn insert_facade_windows(library: &mut Library) {
    let wall_specs: [(&str, [(u8, u8); 2]); 4] = [
        (WALL_WINDOW_VARIANTS[0], [(0, 0), (2, 2)]),
        (WALL_WINDOW_VARIANTS[1], [(1, 0), (3, 0)]),
        (WALL_WINDOW_VARIANTS[2], [(0, 2), (2, 0)]),
        (WALL_WINDOW_VARIANTS[3], [(3, 2), (1, 3)]),
    ];
    for (name, cells) in wall_specs {
        library
            .entry(name.to_owned())
            .or_insert_with(|| build_facade_window_entry(cells, None));
    }

    let masonry_specs: [(&str, [(u8, u8); 2], [(u8, u8); 2]); 2] = [
        (MASONRY_WINDOW_VARIANTS[0], [(2, 0), (0, 2)], [(1, 0), (3, 2)]),
        (MASONRY_WINDOW_VARIANTS[1], [(3, 0), (1, 2)], [(0, 0), (2, 2)]),
    ];
    for (name, front, back) in masonry_specs {
        library
            .entry(name.to_owned())
            .or_insert_with(|| build_facade_window_entry(front, Some(back)));
    }
}

/// Bind an explicit array of all `SurfaceKind::COUNT` PBR surface sets (either from `WPK3` v1 or procedural fallback)
/// across all decoded materials, including `WindowInterior` emissive textures scaled by `mood`.
pub fn attach_surface_sets(
    library: &mut Library,
    sets: [surface::SurfaceSet; surface::SurfaceKind::COUNT],
    images: &mut Assets<Image>,
    mood: Mood,
) {
    let bank: Vec<(Handle<Image>, Handle<Image>, Handle<Image>, Option<Handle<Image>>)> = sets
        .into_iter()
        .map(|set| {
            let albedo = images.add(set.albedo);
            let normal = images.add(set.normal);
            let orm = images.add(set.orm);
            let emissive = set.emissive.map(|img| images.add(img));
            (albedo, normal, orm, emissive)
        })
        .collect();

    let win_glow = window_emissive_for_mood(mood);
    for entry in library.values_mut() {
        let (albedo, normal, orm, emissive) = &bank[entry.surface as usize];
        entry.material.base_color_texture = Some(albedo.clone());
        entry.material.normal_map_texture = Some(normal.clone());
        entry.material.metallic_roughness_texture = Some(orm.clone());
        entry.material.occlusion_texture = Some(orm.clone());
        if entry.is_window {
            entry.material.emissive_texture = emissive.clone();
            entry.material.emissive = if emissive.is_some() {
                win_glow
            } else {
                LinearRgba::BLACK
            };
        }
    }
}

/// Load `assets/packs/world_props_pbr.vpak` (`WPK3` v1) with graceful 128px procedural fallback,
/// and bind all `SurfaceKind::COUNT` PBR surface sets across the decoded mesh library.
/// Returns `true` when loaded from `.vpak`, `false` when using the 128px procedural fallback.
pub fn attach_surfaces(
    library: &mut Library,
    images: &mut Assets<Image>,
    hardware_bc: bool,
    mood: Mood,
) -> bool {
    let (sets, from_vpak) = vpak::load_surfaces(hardware_bc);
    attach_surface_sets(library, sets, images, mood);
    from_vpak
}

pub fn mesh_triangles(mesh: &Mesh) -> usize {
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => v.len() / 3,
        _ => 0,
    }
}

pub fn pine_lod_triangles(library: &Library) -> [usize; 3] {
    ["pine", "pine_mid", "pine_far"].map(|name| {
        library
            .get(name)
            .map_or(1, |entry| mesh_triangles(&entry.mesh).max(1))
    })
}

#[cfg(test)]
pub(crate) fn encode_wkm3_entry(
    out: &mut Vec<u8>,
    name: &str,
    rough: f32,
    metal: f32,
    surface_id: u8,
    mat_flags: u8,
    verts: &[([f32; 3], [f32; 3], [f32; 2], u32)],
) {
    let name_bytes = name.as_bytes();
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(&rough.to_le_bytes());
    out.extend_from_slice(&metal.to_le_bytes());
    out.push(surface_id);
    out.push(mat_flags);
    out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
    for &(p, n, uv, col) in verts {
        for c in p {
            out.extend_from_slice(&c.to_le_bytes());
        }
        for c in n {
            out.extend_from_slice(&c.to_le_bytes());
        }
        for c in uv {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&col.to_le_bytes());
    }
}

#[test]
fn world_props_readback_rejects_truncation_and_invalid_owners() {
    let lib = decode(SHAPES).unwrap();
    assert!(lib.len() >= 38);
    assert!(decode(&SHAPES[..SHAPES.len() - 1]).is_none());
    for (name, entry) in &lib {
        assert!(
            entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some(),
            "{name} missing UV_0"
        );
        assert!(
            entry.mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
            "{name} missing TANGENT"
        );
        assert_eq!(
            entry.material.cull_mode.is_none(),
            matches!(entry.material.alpha_mode, AlphaMode::Mask(_)) || name == "grass",
            "{name} cull_mode mismatch"
        );
    }
    let tri_weights = pine_lod_triangles(&lib);
    assert!(tri_weights[0] > tri_weights[1] && tri_weights[1] > tri_weights[2]);
    // Verify paving/concrete surface fix (`G2`) on the embedded `mesh.bin` library:
    // plazas (`stone`) use `PavingCobble`, firing aprons/piers (`deck*`/`pier`) use `ConcretePad`,
    // and vertical brick/stucco facades remain `Masonry` / `Stucco`.
    assert_eq!(lib["stone"].surface, surface::SurfaceKind::PavingCobble);
    for pad in ["deck", "deck_center", "deck_line", "deck_edge", "pier"] {
        assert_eq!(lib[pad].surface, surface::SurfaceKind::ConcretePad, "{pad}");
    }
    for brick in ["masonry", "masonry_plain", "brick", "chimney"] {
        assert_eq!(lib[brick].surface, surface::SurfaceKind::Masonry, "{brick}");
    }
    for stucco in ["wall", "wall_plain"] {
        assert_eq!(lib[stucco].surface, surface::SurfaceKind::Stucco, "{stucco}");
    }
    for bytes in MAPS {
        let kit: Kit = serde_json::from_slice(bytes).unwrap();
        assert_eq!(kit.schema, "world-kit/1");
        assert_eq!(kit.blocks.len(), kit.kinds.len());
        for (b, k) in kit.blocks.iter().zip(kit.kinds) {
            assert!(k.is_empty() || (b[6] != 0 && lib.contains_key(&k)));
        }
    }
}

#[test]
fn world_props_legacy_wkm1_fallback_still_decodes_with_generated_uv_and_tangent() {
    let mut legacy = Vec::from(&b"WKM1"[..]);
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"wall");
    legacy.extend_from_slice(&name);
    for f in [0.85f32, 0.0, 0.0] {
        legacy.extend_from_slice(&f.to_le_bytes());
    }
    legacy.extend_from_slice(&3u32.to_le_bytes());
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            legacy.extend_from_slice(&c.to_le_bytes());
        }
        for n in [0.0f32, 0.0, 1.0] {
            legacy.extend_from_slice(&n.to_le_bytes());
        }
        legacy.extend_from_slice(&0x00ce_b79au32.to_le_bytes());
    }
    let lib = decode(&legacy).unwrap();
    let entry = &lib["wall"];
    assert_eq!(mesh_triangles(&entry.mesh), 1);
    assert!(entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
    assert!(entry.mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
    assert_eq!(entry.material.cull_mode, Some(Face::Back));
    assert_eq!(entry.surface, surface::SurfaceKind::Stucco);
    assert!(entry.cast_shadow);
    assert!(!entry.is_window);
}

#[test]
fn world_props_wkm3_roundtrip_alpha_mask_emissive_window_shadow_flags_and_rejection() {
    let tri = [
        ([0.0f32, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0], 0x00ff_ffff),
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0], 0x00ff_ffff),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0], 0x00ff_ffff),
    ];

    let mut wkm3 = Vec::from(&b"WKM3"[..]);
    encode_wkm3_entry(&mut wkm3, "pine_trunk", 0.90, 0.0, 5, 0, &tri);
    encode_wkm3_entry(&mut wkm3, "pine", 0.78, 0.0, 6, MAT_FLAG_ALPHA_MASK, &tri);
    encode_wkm3_entry(
        &mut wkm3,
        "grass",
        0.85,
        0.0,
        6,
        MAT_FLAG_ALPHA_MASK | MAT_FLAG_NO_CAST_SHADOW,
        &tri,
    );
    encode_wkm3_entry(
        &mut wkm3,
        "window",
        0.40,
        0.10,
        8,
        MAT_FLAG_EMISSIVE_WINDOW,
        &tri,
    );
    encode_wkm3_entry(
        &mut wkm3,
        "rubble_skirt_01",
        0.92,
        0.0,
        SURFACE_ID_INFER,
        0,
        &tri,
    );
    encode_wkm3_entry(&mut wkm3, "plaza_cobble", 0.88, 0.0, 11, 0, &tri);
    encode_wkm3_entry(&mut wkm3, "firing_pad", 0.86, 0.0, 12, 0, &tri);

    let mut lib = decode(&wkm3).expect("valid WKM3");
    assert_eq!(lib.len(), 7);

    let trunk = &lib["pine_trunk"];
    assert_eq!(trunk.surface, surface::SurfaceKind::Bark);
    assert_eq!(trunk.material.alpha_mode, AlphaMode::Opaque);
    assert_eq!(trunk.material.cull_mode, Some(Face::Back));
    assert!(trunk.cast_shadow);
    assert!(!trunk.alpha_mask);

    let pine = &lib["pine"];
    assert_eq!(pine.surface, surface::SurfaceKind::FoliageCards);
    assert_eq!(pine.material.alpha_mode, AlphaMode::Mask(0.42));
    assert!(pine.material.double_sided);
    assert_eq!(pine.material.cull_mode, None);
    assert!(pine.cast_shadow);
    assert!(pine.alpha_mask);

    let grass = &lib["grass"];
    assert_eq!(grass.material.alpha_mode, AlphaMode::Mask(0.42));
    assert!(grass.material.double_sided);
    assert_eq!(grass.material.cull_mode, None);
    assert!(!grass.cast_shadow);

    let win = &lib["window"];
    assert_eq!(win.surface, surface::SurfaceKind::WindowInterior);
    assert!(win.is_window);
    assert!((win.material.perceptual_roughness - 0.08).abs() < 1e-5);
    assert!((win.material.reflectance - 0.90).abs() < 1e-5);

    let rubble = &lib["rubble_skirt_01"];
    assert_eq!(rubble.surface, surface::SurfaceKind::Rubble);
    assert!(rubble.cast_shadow);

    assert_eq!(
        lib["plaza_cobble"].surface,
        surface::SurfaceKind::PavingCobble
    );
    assert_eq!(lib["firing_pad"].surface, surface::SurfaceKind::ConcretePad);

    // Attach procedural 128px surface sets with Dusk mood -> window receives emissive texture + warm Dusk glow!
    let mut images = Assets::<Image>::default();
    let sets = surface::SurfaceKind::ALL.map(surface::build_surface);
    attach_surface_sets(&mut lib, sets, &mut images, Mood::Dusk);
    let win = &lib["window"];
    assert!(win.material.emissive_texture.is_some());
    assert!(win.material.emissive.red > 2.0);
    assert!(win.material.emissive.red > win.material.emissive.blue);
    assert!(
        window_emissive_for_mood(Mood::Dusk).red > window_emissive_for_mood(Mood::Golden).red
    );
    assert_eq!(window_emissive_for_mood(Mood::Legacy), LinearRgba::BLACK);

    // Rejection checks: truncation, unknown mat_flag bit, invalid surface_id 13.
    assert!(decode(&wkm3[..wkm3.len() - 1]).is_none());

    let mut bad_flag = Vec::from(&b"WKM3"[..]);
    encode_wkm3_entry(&mut bad_flag, "bad", 0.5, 0.0, 0, 1 << 4, &tri);
    assert!(decode(&bad_flag).is_none());

    let mut bad_surface = Vec::from(&b"WKM3"[..]);
    encode_wkm3_entry(&mut bad_surface, "bad", 0.5, 0.0, 13, 0, &tri);
    assert!(decode(&bad_surface).is_none());
}

#[test]
fn world_props_synthesized_facade_windows_match_casements_and_glow_at_dusk() {
    let mut lib = decode(SHAPES).expect("builtin SHAPES");
    assert!(lib.len() >= 38);
    insert_facade_windows(&mut lib);

    for name in WALL_WINDOW_VARIANTS
        .iter()
        .chain(MASONRY_WINDOW_VARIANTS.iter())
    {
        let entry = lib.get(*name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(entry.surface, surface::SurfaceKind::WindowInterior);
        assert!(entry.is_window);
        assert!(!entry.cast_shadow);
        assert!(!entry.alpha_mask);
        assert_eq!(entry.material.cull_mode, Some(Face::Back));
        let expected_tris = if name.starts_with("masonry") { 8 } else { 4 };
        assert_eq!(mesh_triangles(&entry.mesh), expected_tris);
        assert!(entry.mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
        assert!(entry.mesh.attribute(Mesh::ATTRIBUTE_COLOR).is_some());
        let Some(VertexAttributeValues::Float32x2(uvs)) = entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("{name} missing UV_0");
        };
        assert!(uvs.iter().all(|[u, v]| (0.0..=1.0).contains(u) && (0.0..=1.0).contains(v)));
    }

    let mut images = Assets::<Image>::default();
    let sets = surface::SurfaceKind::ALL.map(surface::build_surface);
    attach_surface_sets(&mut lib, sets, &mut images, Mood::Dusk);
    let ww = &lib["wall_windows"];
    assert!(ww.material.emissive_texture.is_some());
    assert_eq!(ww.material.emissive, window_emissive_for_mood(Mood::Dusk));
    assert!(ww.material.emissive.red > 2.0 && ww.material.emissive.red > ww.material.emissive.blue);
}

#[test]
fn world_props_foliage_six_tone_variants_share_textures_and_hash_deterministically() {
    let mut lib = decode(SHAPES).expect("builtin SHAPES");
    let mut images = Assets::<Image>::default();
    let sets = surface::SurfaceKind::ALL.map(surface::build_surface);
    attach_surface_sets(&mut lib, sets, &mut images, Mood::Golden);

    let pine = &lib["pine"];
    let variants = foliage_tone_materials(&pine.material);
    assert_eq!(variants.len(), FOLIAGE_TONE_COUNT);
    assert_eq!(FOLIAGE_TONE_COUNT, 6);
    for (i, mat) in variants.iter().enumerate() {
        assert_eq!(mat.base_color_texture, pine.material.base_color_texture);
        assert_eq!(mat.normal_map_texture, pine.material.normal_map_texture);
        assert_eq!(
            mat.metallic_roughness_texture,
            pine.material.metallic_roughness_texture
        );
        assert_eq!(mat.occlusion_texture, pine.material.occlusion_texture);
        let lin = mat.base_color.to_linear();
        assert!((lin.red - FOLIAGE_TONE_TINTS[i][0]).abs() < 1e-5);
        assert!((lin.green - FOLIAGE_TONE_TINTS[i][1]).abs() < 1e-5);
        assert!((lin.blue - FOLIAGE_TONE_TINTS[i][2]).abs() < 1e-5);
    }

    let mut seen = [false; FOLIAGE_TONE_COUNT];
    for z in -8..16 {
        for x in -8..16 {
            let idx = foliage_tone_index(x, z);
            assert!(idx < FOLIAGE_TONE_COUNT);
            assert_eq!(idx, foliage_tone_index(x, z));
            seen[idx] = true;
        }
    }
    assert!(seen.iter().all(|&v| v), "hash must cover all 6 botanical tones");
    for k in ["pine", "pine_mid", "pine_far", "shrub"] {
        assert!(is_woodland_foliage_kind(k));
    }
    assert!(!is_woodland_foliage_kind("grass"));
    assert!(!is_woodland_foliage_kind("pine_trunk"));
}
