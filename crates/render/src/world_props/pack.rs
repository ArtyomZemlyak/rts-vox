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
pub const PROVING_GROUND: &[u8] = include_bytes!("../../../../data/asset-studio/world/proving-ground-v2.bin");
pub const MAPS: [&[u8]; 9] = [
    include_bytes!("../../../../data/asset-studio/world/alpine.bin"),
    include_bytes!("../../../../data/asset-studio/world/quarries.bin"),
    include_bytes!("../../../../data/asset-studio/world/kamenets.bin"),
    include_bytes!("../../../../data/asset-studio/world/km.bin"),
    include_bytes!("../../../../data/asset-studio/world/ore-junction.bin"),
    include_bytes!("../../../../data/asset-studio/world/wind-ridge.bin"),
    include_bytes!("../../../../data/asset-studio/world/basalt-rift.bin"),
    include_bytes!("../../../../data/asset-studio/world/caldera.bin"),
    PROVING_GROUND,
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

/// Number of pre-baked architectural weathering variants sharing the exact same PBR textures (0 extra VRAM).
pub const ARCH_WEATHER_COUNT: usize = 4;

/// 4 subtle architectural weathering variants (`[r, g, b]` linear albedo tint multiplier +
/// `±0.06` perceptual roughness offset) for `RoofTile`, `MetalSeam`, `HangarTrim`, `Stucco`,
/// and `Masonry` so neighboring buildings break up uniform repetition with zero extra VRAM.
pub const ARCH_WEATHER_VARIANTS: [([f32; 3], f32); ARCH_WEATHER_COUNT] = [
    ([1.00, 1.00, 1.00], 0.00),  // 0: neutral weathered baseline
    ([1.04, 1.01, 0.95], -0.05), // 1: sun-warmed / dry cured
    ([0.93, 0.94, 0.96], 0.06),  // 2: cool damp / overcast aged
    ([0.96, 0.93, 0.88], 0.04),  // 3: warm dust / soot patinated
];

/// True for architectural surface families that receive 4-variant deterministic weathering.
#[inline]
pub const fn is_weathered_arch_surface(surface: surface::SurfaceKind) -> bool {
    matches!(
        surface,
        surface::SurfaceKind::RoofTile
            | surface::SurfaceKind::MetalSeam
            | surface::SurfaceKind::HangarTrim
            | surface::SurfaceKind::Stucco
            | surface::SurfaceKind::Masonry
    )
}

/// Deterministic 4-variant architectural weathering index keyed by building origin `(x, z)`.
#[inline]
pub const fn arch_weather_index(x: i32, z: i32) -> usize {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (z as u32).wrapping_mul(0x85eb_ca77);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h % ARCH_WEATHER_COUNT as u32) as usize
}

/// Build 4 pre-baked `StandardMaterial` architectural weathering variants from a base material,
/// sharing 100% of texture handles (0 extra VRAM) while applying subtle albedo tint and
/// `±0.06` perceptual roughness offsets.
pub fn arch_weather_materials(base: &StandardMaterial) -> [StandardMaterial; ARCH_WEATHER_COUNT] {
    let base_lin = base.base_color.to_linear();
    ARCH_WEATHER_VARIANTS.map(|([r, g, b], rough_off)| {
        let mut m = base.clone();
        m.base_color = Color::LinearRgba(LinearRgba::new(
            base_lin.red * r,
            base_lin.green * g,
            base_lin.blue * b,
            base_lin.alpha,
        ));
        m.perceptual_roughness = (base.perceptual_roughness + rough_off).clamp(0.08, 1.0);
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

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArchVertexWeathering {
    None,
    WallPlinthAndEave,
    RoofEaveToRidge,
}

fn arch_vertex_weathering_mode(
    name: &str,
    surface: surface::SurfaceKind,
    is_window: bool,
    alpha_mask: bool,
) -> ArchVertexWeathering {
    if is_window || alpha_mask {
        return ArchVertexWeathering::None;
    }
    match surface {
        surface::SurfaceKind::Stucco | surface::SurfaceKind::Masonry => {
            ArchVertexWeathering::WallPlinthAndEave
        }
        surface::SurfaceKind::HangarTrim => {
            if name.contains("roof") || name == "frame" {
                ArchVertexWeathering::RoofEaveToRidge
            } else {
                ArchVertexWeathering::WallPlinthAndEave
            }
        }
        surface::SurfaceKind::RoofTile => ArchVertexWeathering::RoofEaveToRidge,
        surface::SurfaceKind::MetalSeam => {
            if name == "rail" {
                ArchVertexWeathering::None
            } else {
                ArchVertexWeathering::RoofEaveToRidge
            }
        }
        _ => ArchVertexWeathering::None,
    }
}

/// Bake vertical architectural vertex-color weathering into `Mesh::ATTRIBUTE_COLOR`
/// (multiplied with existing linear vertex colors, strictly clamped to `[0.0, 1.0]`):
/// - Wall/facade/masonry/stucco/hangar meshes: bottom plinth ground-contact grime & rising-damp
///   AO skirt (`ny in 0.0..0.28`) + upper roofline eave shadow (`ny in 0.84..1.0`).
/// - Roof meshes (`RoofTile`, `MetalSeam`, `HangarTrim` roofs/trims): eave-to-ridge weathering
///   gradient (`~0.80` mossy/sooty eaves -> `1.02` sunlit weathered ridge, clamped `<= 1.0`).
/// - Leaves `FoliageCards`, `WindowInterior`, and emissive window meshes untouched.
fn bake_architectural_vertex_weathering(
    mesh: &mut Mesh,
    name: &str,
    surface: surface::SurfaceKind,
    is_window: bool,
    alpha_mask: bool,
) {
    let mode = arch_vertex_weathering_mode(name, surface, is_window, alpha_mask);
    if mode == ArchVertexWeathering::None {
        return;
    }
    let positions: Vec<[f32; 3]> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => v.clone(),
        _ => return,
    };
    if positions.is_empty() {
        return;
    }
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in &positions {
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let y_span = max_y - min_y;
    if !y_span.is_finite() || y_span < 1e-4 {
        return;
    }
    let Some(VertexAttributeValues::Float32x4(colors)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
    else {
        return;
    };
    if colors.len() != positions.len() {
        return;
    }

    match mode {
        ArchVertexWeathering::None => {}
        ArchVertexWeathering::WallPlinthAndEave => {
            for (p, col) in positions.iter().zip(colors.iter_mut()) {
                let ny = ((p[1] - min_y) / y_span).clamp(0.0, 1.0);
                // Organic horizontal modulation from (p[0], p[2]) so rising damp is never ruler-flat.
                let wave = (0.5
                    + 0.28 * (p[0] * 11.3 + p[2] * 7.9).sin()
                    + 0.22 * (p[0] * 23.1 - p[2] * 17.3).cos())
                .clamp(0.0, 1.0);
                let plinth_top = 0.23 + 0.07 * wave;
                let plinth_t = smoothstep(0.0, plinth_top, ny);
                let damp_var = 1.0 - (1.0 - plinth_t) * 0.05 * (1.0 - wave);
                // Warm dark earth grime & rising-damp AO at base (0.62..1.0).
                let plinth_r = (0.70 + 0.30 * plinth_t) * damp_var;
                let plinth_g = (0.66 + 0.34 * plinth_t) * damp_var;
                let plinth_b = (0.60 + 0.40 * plinth_t) * damp_var;
                // Subtle upper roofline eave shadow (0.85..1.0 over ny in 0.84..1.0).
                let eave_t = smoothstep(0.84, 1.0, ny);
                let eave_r = 1.0 - 0.14 * eave_t;
                let eave_g = 1.0 - 0.145 * eave_t;
                let eave_b = 1.0 - 0.13 * eave_t;

                col[0] = (col[0] * plinth_r * eave_r).clamp(0.0, 1.0);
                col[1] = (col[1] * plinth_g * eave_g).clamp(0.0, 1.0);
                col[2] = (col[2] * plinth_b * eave_b).clamp(0.0, 1.0);
            }
        }
        ArchVertexWeathering::RoofEaveToRidge => {
            for (p, col) in positions.iter().zip(colors.iter_mut()) {
                let ny = ((p[1] - min_y) / y_span).clamp(0.0, 1.0);
                let wave = (0.5
                    + 0.30 * (p[0] * 9.7 + p[2] * 13.3).sin()
                    + 0.20 * (p[0] * 19.1 - p[2] * 11.7).cos())
                .clamp(0.0, 1.0);
                let grad = smoothstep(0.0, 1.0, ny);
                let moss = (1.0 - grad) * 0.04 * (wave - 0.5);
                // Darker mossy/sooty eaves (~0.80) -> sunlit weathered ridge (~1.02, clamped <= 1.0).
                let r_mul = (0.79 + 0.23 * grad - moss).clamp(0.76, 1.02);
                let g_mul = (0.81 + 0.21 * grad + moss * 0.5).clamp(0.78, 1.02);
                let b_mul = (0.78 + 0.22 * grad - moss).clamp(0.75, 1.02);

                col[0] = (col[0] * r_mul).clamp(0.0, 1.0);
                col[1] = (col[1] * g_mul).clamp(0.0, 1.0);
                col[2] = (col[2] * b_mul).clamp(0.0, 1.0);
            }
        }
    }
}

/// Read a named subset from a trusted, built-in, uncounted WKM3 library.
/// Only selected records allocate meshes. External packs must go through
/// `decode` so every vertex and every duplicate name is still checked.
pub fn decode_builtin_subset(bytes: &[u8], names: &[&str]) -> Option<Library> {
    decode_wkm3_stream(bytes.strip_prefix(b"WKM3")?, Some(names.len()), Some(names))
}

fn decode_wkm3_stream(
    mut src: &[u8],
    expected_meshes: Option<usize>,
    selected: Option<&[&str]>,
) -> Option<Library> {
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
        let payload = src.get(meta_end..payload_end)?;
        if selected.is_some_and(|names| !names.contains(&name)) {
            src = &src[payload_end..];
            continue;
        }
        let mut mesh = decode_vertices(payload, count, STRIDE)?;

        let alpha_mask = (mat_flags & MAT_FLAG_ALPHA_MASK) != 0;
        let is_window = (mat_flags & MAT_FLAG_EMISSIVE_WINDOW) != 0;
        let cast_shadow = (mat_flags & MAT_FLAG_NO_CAST_SHADOW) == 0;
        bake_architectural_vertex_weathering(&mut mesh, name, surface_kind, is_window, alpha_mask);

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
        if let Some(lib) = decode_wkm3_stream(rest, None, None) {
            return Some(lib);
        }
        // Tolerate an explicit leading `u32` mesh count only when bytes `6..8` are NUL (`count in 1..=256`).
        if rest.len() > 4 && rest[2] == 0 && rest[3] == 0 {
            let count = u32::from_le_bytes(rest[..4].try_into().ok()?) as usize;
            if (1..=256).contains(&count) {
                return decode_wkm3_stream(&rest[4..], Some(count), None);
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
/// `wall`, `masonry`, and standalone `window` bays (Proving Ground watchtower, hangars,
/// Alpine houses) glow warm amber at `Mood::Dusk` with rich per-window interior variety
/// and zero `.vpak` or `WKM3` binary format changes.
pub const WALL_WINDOW_VARIANTS: [&str; 6] = [
    "wall_windows",
    "wall_windows_1",
    "wall_windows_2",
    "wall_windows_3",
    "wall_windows_4",
    "wall_windows_5",
];

pub const MASONRY_WINDOW_VARIANTS: [&str; 4] = [
    "masonry_windows",
    "masonry_windows_1",
    "masonry_windows_2",
    "masonry_windows_3",
];

/// Standalone `"window"` mesh variants sharing the exact same `WindowInterior` material
/// and texture set (0 extra VRAM) while assigning distinct 4x4 interior atlas tiles,
/// horizontal flips, and curtain/dimming vertex-color shading across adjacent windows.
pub const WINDOW_INTERIOR_VARIANTS: [&str; 6] = [
    "window",
    "window_1",
    "window_2",
    "window_3",
    "window_4",
    "window_5",
];

#[derive(Clone, Copy)]
struct WindowPaneSpec {
    cell: (u8, u8),
    flip_u: bool,
    top_tint: [f32; 3],
    bot_tint: [f32; 3],
}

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
    spec: WindowPaneSpec,
) {
    let raw_u0 = f32::from(spec.cell.0) * 0.25 + 0.008;
    let raw_u1 = f32::from(spec.cell.0 + 1) * 0.25 - 0.008;
    let (u0, u1) = if spec.flip_u {
        (raw_u1, raw_u0)
    } else {
        (raw_u0, raw_u1)
    };
    let v0 = f32::from(spec.cell.1) * 0.25 + 0.008;
    let v1 = f32::from(spec.cell.1 + 1) * 0.25 - 0.008;
    let bot_c = [spec.bot_tint[0], spec.bot_tint[1], spec.bot_tint[2], 1.0];
    let top_c = [spec.top_tint[0], spec.top_tint[1], spec.top_tint[2], 1.0];
    let quad_col = [bot_c, bot_c, top_c, top_c];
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
        colors.push(quad_col[idx]);
    }
}

fn build_facade_window_entry(
    front_panes: [WindowPaneSpec; 2],
    back_panes: Option<[WindowPaneSpec; 2]>,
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

    let quad_count = if back_panes.is_some() { 4 } else { 2 };
    let vcap = quad_count * 6;
    let mut positions = Vec::with_capacity(vcap);
    let mut normals = Vec::with_capacity(vcap);
    let mut uvs = Vec::with_capacity(vcap);
    let mut colors = Vec::with_capacity(vcap);

    for (&(x0, x1), &spec) in PANES.iter().zip(front_panes.iter()) {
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
            spec,
        );
    }
    if let Some(back) = back_panes {
        for (&(x0, x1), &spec) in PANES.iter().zip(back.iter()) {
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
                spec,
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

/// Clone the standalone `"window"` mesh from `mesh.bin` and remap its front/back glass-pane
/// quads (keeping frame & mullion quads intact) to a distinct 4x4 interior atlas cell,
/// optional horizontal U flip, and subtle top-to-bottom curtain/dimming vertex-color shading.
fn build_standalone_window_variant(
    base: &MeshEntry,
    front: WindowPaneSpec,
    back: WindowPaneSpec,
) -> Option<MeshEntry> {
    let positions = match base.mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => v.clone(),
        _ => return None,
    };
    let normals = match base.mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(v)) => v.clone(),
        _ => return None,
    };
    let mut uvs = match base.mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(v)) => v.clone(),
        _ => return None,
    };
    let mut colors = match base.mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(v)) => v.clone(),
        _ => return None,
    };
    if positions.len() != normals.len()
        || positions.len() != uvs.len()
        || positions.len() != colors.len()
        || !positions.len().is_multiple_of(6)
    {
        return None;
    }

    for q in (0..positions.len()).step_by(6) {
        let slice_uv = &uvs[q..q + 6];
        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for &[u, v] in slice_uv {
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        // Frame/mullion quads sample a tiny dark metal swatch (~0.03 UV span); glass-pane
        // quads span a full 1/4x1/4 interior atlas cell (~0.238 UV span).
        let u_span = max_u - min_u;
        let v_span = max_v - min_v;
        if u_span < 0.15 || v_span < 0.15 {
            continue;
        }
        let spec = if normals[q][2] >= 0.0 { front } else { back };
        let dst_u0 = f32::from(spec.cell.0) * 0.25 + 0.008;
        let dst_u1 = f32::from(spec.cell.0 + 1) * 0.25 - 0.008;
        let dst_v0 = f32::from(spec.cell.1) * 0.25 + 0.008;
        let dst_v1 = f32::from(spec.cell.1 + 1) * 0.25 - 0.008;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in &positions[q..q + 6] {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        let y_span = (max_y - min_y).max(1e-4);
        for k in 0..6 {
            let tu = ((uvs[q + k][0] - min_u) / u_span).clamp(0.0, 1.0);
            let tv = ((uvs[q + k][1] - min_v) / v_span).clamp(0.0, 1.0);
            let u_mapped = if spec.flip_u {
                dst_u1 + (dst_u0 - dst_u1) * tu
            } else {
                dst_u0 + (dst_u1 - dst_u0) * tu
            };
            let v_mapped = dst_v0 + (dst_v1 - dst_v0) * tv;
            uvs[q + k] = [u_mapped, v_mapped];

            let ty = ((positions[q + k][1] - min_y) / y_span).clamp(0.0, 1.0);
            for c in 0..3 {
                let tint = spec.bot_tint[c] + (spec.top_tint[c] - spec.bot_tint[c]) * ty;
                colors[q + k][c] = (colors[q + k][c] * tint).clamp(0.0, 1.0);
            }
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

    Some(MeshEntry {
        mesh,
        material: base.material.clone(),
        surface: base.surface,
        cast_shadow: base.cast_shadow,
        is_window: base.is_window,
        alpha_mask: base.alpha_mask,
    })
}

/// Insert built-in `wall_windows*`, `masonry_windows*`, and diverse standalone `window_*`
/// companion meshes into a decoded `Library` before `attach_surfaces` / `attach_surface_sets`
/// so Alpine houses, watchtowers, and hangars show varied room interiors and warm `Mood::Dusk`
/// glow with zero `.vpak`/`WKM3` binary format changes.
pub fn insert_facade_windows(library: &mut Library) {
    const fn pane(
        cell: (u8, u8),
        flip_u: bool,
        top_tint: [f32; 3],
        bot_tint: [f32; 3],
    ) -> WindowPaneSpec {
        WindowPaneSpec {
            cell,
            flip_u,
            top_tint,
            bot_tint,
        }
    }

    let wall_specs: [(&str, [WindowPaneSpec; 2]); 6] = [
        (
            WALL_WINDOW_VARIANTS[0],
            [
                pane((0, 0), false, [0.94, 0.92, 0.88], [1.00, 0.98, 0.94]),
                pane((2, 2), true, [0.74, 0.76, 0.80], [0.86, 0.86, 0.88]),
            ],
        ),
        (
            WALL_WINDOW_VARIANTS[1],
            [
                pane((1, 0), true, [0.76, 0.74, 0.70], [0.96, 0.93, 0.88]),
                pane((3, 0), false, [0.92, 0.89, 0.82], [0.98, 0.95, 0.90]),
            ],
        ),
        (
            WALL_WINDOW_VARIANTS[2],
            [
                pane((0, 2), false, [0.72, 0.77, 0.82], [0.84, 0.88, 0.92]),
                pane((2, 0), true, [0.96, 0.94, 0.88], [1.00, 0.98, 0.94]),
            ],
        ),
        (
            WALL_WINDOW_VARIANTS[3],
            [
                pane((3, 2), true, [0.84, 0.80, 0.74], [0.94, 0.90, 0.84]),
                pane((1, 3), false, [0.64, 0.66, 0.70], [0.76, 0.78, 0.82]),
            ],
        ),
        (
            WALL_WINDOW_VARIANTS[4],
            [
                pane((1, 1), false, [0.82, 0.88, 0.94], [0.92, 0.95, 0.98]),
                pane((3, 1), true, [0.70, 0.72, 0.74], [0.88, 0.86, 0.82]),
            ],
        ),
        (
            WALL_WINDOW_VARIANTS[5],
            [
                pane((2, 1), true, [0.78, 0.74, 0.68], [0.90, 0.86, 0.80]),
                pane((0, 3), false, [0.66, 0.68, 0.72], [0.80, 0.80, 0.82]),
            ],
        ),
    ];
    for (name, panes) in wall_specs {
        library
            .entry(name.to_owned())
            .or_insert_with(|| build_facade_window_entry(panes, None));
    }

    let masonry_specs: [(&str, [WindowPaneSpec; 2], [WindowPaneSpec; 2]); 4] = [
        (
            MASONRY_WINDOW_VARIANTS[0],
            [
                pane((2, 0), false, [0.92, 0.90, 0.86], [0.99, 0.97, 0.92]),
                pane((0, 2), true, [0.76, 0.78, 0.82], [0.88, 0.88, 0.90]),
            ],
            [
                pane((1, 0), true, [0.82, 0.80, 0.76], [0.94, 0.91, 0.86]),
                pane((3, 2), false, [0.86, 0.82, 0.76], [0.96, 0.92, 0.86]),
            ],
        ),
        (
            MASONRY_WINDOW_VARIANTS[1],
            [
                pane((3, 0), true, [0.80, 0.78, 0.74], [0.96, 0.92, 0.86]),
                pane((1, 2), false, [0.74, 0.79, 0.85], [0.86, 0.90, 0.94]),
            ],
            [
                pane((0, 0), false, [0.94, 0.92, 0.88], [1.00, 0.98, 0.94]),
                pane((2, 2), true, [0.68, 0.70, 0.74], [0.82, 0.82, 0.84]),
            ],
        ),
        (
            MASONRY_WINDOW_VARIANTS[2],
            [
                pane((1, 1), false, [0.80, 0.86, 0.92], [0.92, 0.94, 0.98]),
                pane((3, 3), true, [0.64, 0.66, 0.70], [0.78, 0.78, 0.80]),
            ],
            [
                pane((2, 1), true, [0.84, 0.80, 0.74], [0.94, 0.90, 0.84]),
                pane((0, 3), false, [0.66, 0.68, 0.72], [0.80, 0.80, 0.82]),
            ],
        ),
        (
            MASONRY_WINDOW_VARIANTS[3],
            [
                pane((0, 1), true, [0.74, 0.78, 0.82], [0.90, 0.92, 0.94]),
                pane((2, 3), false, [0.68, 0.68, 0.70], [0.82, 0.80, 0.78]),
            ],
            [
                pane((3, 1), false, [0.78, 0.82, 0.86], [0.90, 0.92, 0.94]),
                pane((1, 3), true, [0.62, 0.64, 0.68], [0.76, 0.78, 0.80]),
            ],
        ),
    ];
    for (name, front, back) in masonry_specs {
        library
            .entry(name.to_owned())
            .or_insert_with(|| build_facade_window_entry(front, Some(back)));
    }

    let standalone_specs: [(&str, WindowPaneSpec, WindowPaneSpec); 5] = [
        (
            WINDOW_INTERIOR_VARIANTS[1],
            pane((0, 0), true, [0.82, 0.80, 0.74], [0.98, 0.95, 0.90]),
            pane((3, 0), false, [0.86, 0.84, 0.78], [0.96, 0.93, 0.88]),
        ),
        (
            WINDOW_INTERIOR_VARIANTS[2],
            pane((1, 2), false, [0.74, 0.80, 0.86], [0.88, 0.92, 0.96]),
            pane((0, 2), true, [0.76, 0.80, 0.84], [0.90, 0.92, 0.94]),
        ),
        (
            WINDOW_INTERIOR_VARIANTS[3],
            pane((3, 1), true, [0.70, 0.68, 0.64], [0.94, 0.90, 0.84]),
            pane((2, 2), false, [0.74, 0.74, 0.76], [0.90, 0.88, 0.86]),
        ),
        (
            WINDOW_INTERIOR_VARIANTS[4],
            pane((0, 3), false, [0.62, 0.64, 0.68], [0.78, 0.78, 0.82]),
            pane((1, 0), true, [0.80, 0.78, 0.72], [0.94, 0.90, 0.84]),
        ),
        (
            WINDOW_INTERIOR_VARIANTS[5],
            pane((2, 1), true, [0.90, 0.86, 0.78], [1.00, 0.97, 0.90]),
            pane((3, 2), true, [0.84, 0.80, 0.74], [0.96, 0.92, 0.86]),
        ),
    ];
    let mut extras = Vec::new();
    if let Some(base_window) = library.get("window") {
        for (name, front, back) in standalone_specs {
            if !library.contains_key(name) {
                if let Some(entry) = build_standalone_window_variant(base_window, front, back) {
                    extras.push((name.to_owned(), entry));
                }
            }
        }
    }
    for (name, entry) in extras {
        library.insert(name, entry);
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

#[test]
fn world_props_wkm3_plinth_and_roof_vertex_weathering_bounds_and_exclusions() {
    // Wall quad with bottom (y=0.0), mid (y=0.5), and top roofline (y=1.0) vertices in pure white.
    let wall_verts = [
        ([0.1f32, 0.0, 0.2], [0.0, 0.0, 1.0], [0.0, 0.0], 0x00ff_ffff),
        ([0.8, 0.0, 0.7], [0.0, 0.0, 1.0], [1.0, 0.0], 0x00ff_ffff),
        ([0.5, 0.5, 0.5], [0.0, 0.0, 1.0], [0.5, 0.5], 0x00ff_ffff),
        ([0.5, 0.5, 0.5], [0.0, 0.0, 1.0], [0.5, 0.5], 0x00ff_ffff),
        ([0.2, 1.0, 0.3], [0.0, 0.0, 1.0], [0.2, 1.0], 0x00ff_ffff),
        ([0.9, 1.0, 0.4], [0.0, 0.0, 1.0], [0.9, 1.0], 0x00ff_ffff),
    ];
    // Roof vertices in mid-bright gray (linear ~0.52) so ridge lift `1.02` is measurable and <= 1.0.
    let roof_verts = [
        ([0.1f32, 0.0, 0.2], [0.0, 1.0, 0.0], [0.0, 0.0], 0x00c0_c0c0),
        ([0.9, 0.0, 0.8], [0.0, 1.0, 0.0], [1.0, 0.0], 0x00c0_c0c0),
        ([0.5, 1.0, 0.5], [0.0, 1.0, 0.0], [0.5, 1.0], 0x00c0_c0c0),
    ];
    let mut wkm3 = Vec::from(&b"WKM3"[..]);
    encode_wkm3_entry(&mut wkm3, "wall", 0.85, 0.0, 0, 0, &wall_verts);
    encode_wkm3_entry(&mut wkm3, "masonry", 0.88, 0.0, 1, 0, &wall_verts);
    encode_wkm3_entry(&mut wkm3, "hangar", 0.72, 0.2, 10, 0, &wall_verts);
    encode_wkm3_entry(&mut wkm3, "roof", 0.80, 0.0, 2, 0, &roof_verts);
    encode_wkm3_entry(&mut wkm3, "zinc", 0.50, 0.7, 3, 0, &roof_verts);
    encode_wkm3_entry(&mut wkm3, "hangar_roof", 0.60, 0.3, 10, 0, &roof_verts);
    encode_wkm3_entry(&mut wkm3, "pine", 0.78, 0.0, 6, MAT_FLAG_ALPHA_MASK, &wall_verts);
    encode_wkm3_entry(
        &mut wkm3,
        "window",
        0.10,
        0.1,
        8,
        MAT_FLAG_EMISSIVE_WINDOW,
        &wall_verts,
    );
    encode_wkm3_entry(&mut wkm3, "rail", 0.40, 0.8, 3, 0, &wall_verts);

    let lib = decode(&wkm3).expect("valid WKM3");

    for wall_name in ["wall", "masonry", "hangar"] {
        let Some(VertexAttributeValues::Float32x4(cols)) =
            lib[wall_name].mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("{wall_name} missing COLOR");
        };
        for c in cols {
            assert!(
                c.iter().all(|v| (0.0..=1.0).contains(v)),
                "{wall_name} color out of [0,1]: {c:?}"
            );
        }
        // Bottom plinth vertices darkened warmly (R > B, luma in 0.62..0.72) and modulated horizontally.
        assert!(cols[0][0] > cols[0][2], "{wall_name} plinth must be warm earth tinted");
        assert!(
            (0.58..=0.74).contains(&cols[0][1]),
            "{wall_name} plinth base green out of bounds: {:?}",
            cols[0]
        );
        assert!(
            (cols[0][0] - cols[1][0]).abs() > 1e-4,
            "{wall_name} plinth must show organic horizontal modulation"
        );
        // Mid-wall untouched (1.0).
        assert!((cols[2][0] - 1.0).abs() < 1e-5 && (cols[2][1] - 1.0).abs() < 1e-5);
        // Upper roofline eave shadow in 0.84..0.90.
        assert!(
            (0.84..=0.90).contains(&cols[4][0]) && (0.84..=0.90).contains(&cols[4][1]),
            "{wall_name} upper eave shadow out of bounds: {:?}",
            cols[4]
        );
    }

    for roof_name in ["roof", "zinc", "hangar_roof"] {
        let Some(VertexAttributeValues::Float32x4(cols)) =
            lib[roof_name].mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("{roof_name} missing COLOR");
        };
        for c in cols {
            assert!(
                c.iter().all(|v| (0.0..=1.0).contains(v)),
                "{roof_name} color out of [0,1]: {c:?}"
            );
        }
        // Eaves darker (~0.80) than sunlit weathered ridge (~1.02 clamped <= 1.0).
        assert!(
            cols[0][0] < cols[2][0] * 0.85,
            "{roof_name} eaves must be darker than ridge: eave={:?} ridge={:?}",
            cols[0],
            cols[2]
        );
    }

    // FoliageCards, emissive window meshes, and rails stay completely untouched (all 1.0).
    for excluded in ["pine", "window", "rail"] {
        let Some(VertexAttributeValues::Float32x4(cols)) =
            lib[excluded].mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("{excluded} missing COLOR");
        };
        for c in cols {
            assert!(
                (c[0] - 1.0).abs() < 1e-5 && (c[1] - 1.0).abs() < 1e-5 && (c[2] - 1.0).abs() < 1e-5,
                "{excluded} must NOT receive wall plinth darkening: {c:?}"
            );
        }
    }
}

#[test]
fn world_props_arch_four_variant_materials_share_textures_and_hash_deterministically() {
    let mut lib = decode(SHAPES).expect("builtin SHAPES");
    let mut images = Assets::<Image>::default();
    let sets = surface::SurfaceKind::ALL.map(surface::build_surface);
    attach_surface_sets(&mut lib, sets, &mut images, Mood::Golden);

    for (mesh_name, expected_surface) in [
        ("roof", surface::SurfaceKind::RoofTile),
        ("zinc", surface::SurfaceKind::MetalSeam),
        ("hangar", surface::SurfaceKind::HangarTrim),
        ("wall", surface::SurfaceKind::Stucco),
        ("masonry", surface::SurfaceKind::Masonry),
    ] {
        let entry = &lib[mesh_name];
        assert_eq!(entry.surface, expected_surface);
        assert!(is_weathered_arch_surface(entry.surface));
        let variants = arch_weather_materials(&entry.material);
        assert_eq!(variants.len(), ARCH_WEATHER_COUNT);
        assert_eq!(ARCH_WEATHER_COUNT, 4);
        for (i, mat) in variants.iter().enumerate() {
            assert_eq!(mat.base_color_texture, entry.material.base_color_texture);
            assert_eq!(mat.normal_map_texture, entry.material.normal_map_texture);
            assert_eq!(
                mat.metallic_roughness_texture,
                entry.material.metallic_roughness_texture
            );
            assert_eq!(mat.occlusion_texture, entry.material.occlusion_texture);
            let lin = mat.base_color.to_linear();
            let (tint, rough_off) = ARCH_WEATHER_VARIANTS[i];
            assert!((lin.red - tint[0]).abs() < 1e-5);
            assert!((lin.green - tint[1]).abs() < 1e-5);
            assert!((lin.blue - tint[2]).abs() < 1e-5);
            let expected_rough = (entry.material.perceptual_roughness + rough_off).clamp(0.08, 1.0);
            assert!((mat.perceptual_roughness - expected_rough).abs() < 1e-5);
        }
    }
    assert!(!is_weathered_arch_surface(surface::SurfaceKind::FoliageCards));
    assert!(!is_weathered_arch_surface(surface::SurfaceKind::WindowInterior));

    let mut seen = [false; ARCH_WEATHER_COUNT];
    for z in -12..20 {
        for x in -12..20 {
            let idx = arch_weather_index(x * 64, z * 64);
            assert!(idx < ARCH_WEATHER_COUNT);
            assert_eq!(idx, arch_weather_index(x * 64, z * 64));
            seen[idx] = true;
        }
    }
    assert!(seen.iter().all(|&v| v), "hash must cover all 4 arch variants");
}

#[test]
fn world_props_multi_window_interior_variants_have_distinct_uvs_flips_and_curtain_shading() {
    let mut lib = decode(SHAPES).expect("builtin SHAPES");
    insert_facade_windows(&mut lib);

    // Verify all 6 standalone `window` variants exist, preserve exact triangle count,
    // and assign distinct front glass-pane UV cells & curtain/dimming shading.
    let base_tris = mesh_triangles(&lib["window"].mesh);
    let mut front_uv_signatures = std::collections::BTreeSet::new();
    for name in WINDOW_INTERIOR_VARIANTS {
        let entry = lib.get(name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(entry.surface, surface::SurfaceKind::WindowInterior);
        assert!(entry.is_window);
        assert_eq!(mesh_triangles(&entry.mesh), base_tris);
        let Some(VertexAttributeValues::Float32x2(uvs)) = entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("{name} missing UV_0");
        };
        assert!(uvs.iter().all(|[u, v]| (0.0..=1.0).contains(u) && (0.0..=1.0).contains(v)));
        // Quad 36 is the front glass pane (vertices 216..222) in `mesh.bin`.
        let q36 = &uvs[216..222];
        let sig: Vec<(i32, i32)> = q36
            .iter()
            .map(|&[u, v]| ((u * 1000.0).round() as i32, (v * 1000.0).round() as i32))
            .collect();
        front_uv_signatures.insert(sig);
    }
    assert_eq!(
        front_uv_signatures.len(),
        WINDOW_INTERIOR_VARIANTS.len(),
        "every standalone window variant must have a unique interior UV layout"
    );

    // Verify all 6 wall_windows and 4 masonry_windows variants differ in UV/color between
    // left and right panes of the same bay AND across variants.
    let mut facade_sigs = std::collections::BTreeSet::new();
    for name in WALL_WINDOW_VARIANTS
        .iter()
        .chain(MASONRY_WINDOW_VARIANTS.iter())
    {
        let entry = &lib[*name];
        let Some(VertexAttributeValues::Float32x2(uvs)) = entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("{name} missing UV_0");
        };
        let Some(VertexAttributeValues::Float32x4(cols)) =
            entry.mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("{name} missing COLOR");
        };
        // Pane 0 (verts 0..6) vs Pane 1 (verts 6..12) on the same bay must never share the same cell.
        let p0_center = (uvs[0][0] + uvs[2][0]) * 0.5;
        let p1_center = (uvs[6][0] + uvs[8][0]) * 0.5;
        let p0_vc = (uvs[0][1] + uvs[2][1]) * 0.5;
        let p1_vc = (uvs[6][1] + uvs[8][1]) * 0.5;
        assert!(
            (p0_center - p1_center).abs() > 0.10 || (p0_vc - p1_vc).abs() > 0.10,
            "{name} left & right panes must sample different atlas cells"
        );
        // Subtle curtain/dimming variation: all channels strictly in [0.55, 1.0].
        assert!(cols
            .iter()
            .all(|c| (0.55..=1.0).contains(&c[0]) && (0.55..=1.0).contains(&c[1]) && (0.55..=1.0).contains(&c[2])));
        let sig: Vec<(i32, i32)> = uvs[..12]
            .iter()
            .map(|&[u, v]| ((u * 1000.0).round() as i32, (v * 1000.0).round() as i32))
            .collect();
        facade_sigs.insert(sig);
    }
    assert_eq!(
        facade_sigs.len(),
        WALL_WINDOW_VARIANTS.len() + MASONRY_WINDOW_VARIANTS.len(),
        "every wall/masonry window variant must have a unique interior pair"
    );
}
