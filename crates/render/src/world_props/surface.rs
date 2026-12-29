//! Procedural seamless mipmapped PBR detail textures for world-kit props.
//! Keeps world-kit assets self-contained, crisp under 16x anisotropic filtering,
//! and provides a 128px fallback when `assets/packs/world_props_pbr.vpak` is absent.
use crate::{look, tex};
use bevy::image::Image;

pub const SIDE: usize = 128;

// WKM3 shares one 2×2 chart between branches, shrubs and tufts. Take
// just the 64..1 mip tail of a registered small-leaf spray at compile
// time. No embedded second 512px image, file I/O or RGBA decompression.
const SPRAY_BYTES: usize = (SIDE * SIDE - 1) / 3 * 4;
static SPRAY: [u8; SPRAY_BYTES] = *include_bytes!(
    "../../../../data/asset-studio/world/range-leaves.rgba"
)
.last_chunk::<SPRAY_BYTES>()
.unwrap();

fn foliage_mips() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((4 * SIDE * SIDE - 1) / 3 * 4);
    let mut src = SPRAY.as_slice();
    let mut areas = [0u32; 4];
    let mut n = SIDE / 2;
    while n >= 2 {
        let (mip, rest) = src.split_at(4 * n * n);
        src = rest;
        let at = |x: usize, y: usize| -> [u8; 4] {
            let p = 4 * (y * n + x);
            mip[p..p + 4].try_into().unwrap()
        };
        for y in 0..2 * n {
            for x in 0..2 * n {
                let u = x % n;
                let v = y % n;
                let chart = (y / n) * 2 + x / n;
                // nature._uv starts at the stem (v=0), the photograph
                // starts at the tip. Match both tuft and bent bough UVs.
                let root = at(u, n - 1 - v);
                let pixel = match chart {
                    0 => root,
                    1 => at(n - 1 - u, n - 1 - v),
                    2 => {
                        // Upward-facing whorl, two crossing sprays.
                        let cross = at(v, u);
                        if cross[3] > root[3] {
                            cross
                        } else {
                            root
                        }
                    }
                    _ => {
                        // Narrow lower twig. Keep the dilated edge RGB
                        // outside the stem, without inventing alpha.
                        let q = (3 * u + 1) / 2;
                        let mut twig = at(q.saturating_sub(n / 4).min(n - 1), n - 1 - v);
                        if q < n / 4 || q >= n + n / 4 {
                            twig[3] = 0;
                        }
                        twig
                    }
                };
                if n == SIDE / 2 && pixel[3] >= 108 {
                    areas[chart] += 1;
                }
                rgba.extend_from_slice(&pixel);
            }
        }
        n /= 2;
    }
    // The source 1×1 alpha barely passes Mask(0.42). Repeating it across
    // an atlas turns every subpixel card opaque. Use area coverage instead.
    let pixels = (SIDE * SIDE / 4) as u32;
    let alpha = |hits: u32| ((255 * hits + pixels / 2) / pixels) as u8;
    for count in areas.into_iter().chain([areas.iter().sum::<u32>() / 4]) {
        rgba.extend_from_slice(&[src[0], src[1], src[2], alpha(count)]);
    }
    rgba
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SurfaceKind {
    Stucco = 0,
    Masonry = 1,
    RoofTile = 2,
    MetalSeam = 3,
    AsphaltDeck = 4,
    Bark = 5,
    FoliageCards = 6,
    RockGranite = 7,
    WindowInterior = 8,
    Rubble = 9,
    HangarTrim = 10,
    PavingCobble = 11,
    ConcretePad = 12,
}

impl SurfaceKind {
    /// Legacy `WPK3` v1 surface count before `PavingCobble` (11) and `ConcretePad` (12).
    pub const LEGACY_COUNT: usize = 11;
    pub const COUNT: usize = 13;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Stucco,
        Self::Masonry,
        Self::RoofTile,
        Self::MetalSeam,
        Self::AsphaltDeck,
        Self::Bark,
        Self::FoliageCards,
        Self::RockGranite,
        Self::WindowInterior,
        Self::Rubble,
        Self::HangarTrim,
        Self::PavingCobble,
        Self::ConcretePad,
    ];

    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Stucco),
            1 => Some(Self::Masonry),
            2 => Some(Self::RoofTile),
            3 => Some(Self::MetalSeam),
            4 => Some(Self::AsphaltDeck),
            5 => Some(Self::Bark),
            6 => Some(Self::FoliageCards),
            7 => Some(Self::RockGranite),
            8 => Some(Self::WindowInterior),
            9 => Some(Self::Rubble),
            10 => Some(Self::HangarTrim),
            11 => Some(Self::PavingCobble),
            12 => Some(Self::ConcretePad),
            _ => None,
        }
    }
}

pub fn kind_for_mesh(name: &str) -> SurfaceKind {
    match name {
        "wall" | "wall_plain" => SurfaceKind::Stucco,
        "hangar" | "hangar_plain" | "frame" | "door" => SurfaceKind::HangarTrim,
        "masonry" | "masonry_plain" | "brick" | "chimney" => SurfaceKind::Masonry,
        "stone" | "paving" | "cobble" | "plaza" => SurfaceKind::PavingCobble,
        n if n.starts_with("paving") || n.starts_with("cobble") => SurfaceKind::PavingCobble,
        "deck" | "deck_center" | "deck_line" | "deck_edge" | "pier" | "pad" | "apron" => {
            SurfaceKind::ConcretePad
        }
        n if n.starts_with("concrete_pad") || n.starts_with("pad_") => SurfaceKind::ConcretePad,
        "asphalt" | "road" => SurfaceKind::AsphaltDeck,
        n if n.starts_with("asphalt") || n.starts_with("road") => SurfaceKind::AsphaltDeck,
        "window" => SurfaceKind::WindowInterior,
        n if n.starts_with("window_")
            || n.starts_with("wall_windows")
            || n.starts_with("masonry_windows") =>
        {
            SurfaceKind::WindowInterior
        }
        "roof" | "gable_roof" | "hip_roof" => SurfaceKind::RoofTile,
        "zinc" | "gable_zinc" | "hip_zinc" | "rail" => SurfaceKind::MetalSeam,
        "pine_trunk" | "pine_stump" => SurfaceKind::Bark,
        "pine" | "pine_mid" | "pine_far" | "shrub" | "grass" => SurfaceKind::FoliageCards,
        n if n.starts_with("rubble") => SurfaceKind::Rubble,
        _ => SurfaceKind::RockGranite,
    }
}

pub struct SurfaceSet {
    pub albedo: Image,
    pub normal: Image,
    pub orm: Image,
    pub emissive: Option<Image>,
}

#[derive(Clone, Copy)]
enum MipSpace {
    Srgb,
    Linear,
    Normal,
}

fn hash2(x: i32, y: i32, period_x: i32, period_y: i32, seed: u32) -> f32 {
    let ux = x.rem_euclid(period_x) as u32;
    let uy = y.rem_euclid(period_y) as u32;
    let mut h = ux
        .wrapping_mul(0x9e37_79b1)
        .wrapping_add(uy.wrapping_mul(0x85eb_ca77))
        .wrapping_add(seed.wrapping_mul(0xc2b2_ae3d));
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h & 0xffff) as f32 / 65535.0
}

fn value_noise(u: f32, v: f32, freq_x: i32, freq_y: i32, seed: u32) -> f32 {
    let gx = u * freq_x as f32;
    let gy = v * freq_y as f32;
    let ix = gx.floor() as i32;
    let iy = gy.floor() as i32;
    let fx = gx - ix as f32;
    let fy = gy - iy as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash2(ix, iy, freq_x, freq_y, seed);
    let n10 = hash2(ix + 1, iy, freq_x, freq_y, seed);
    let n01 = hash2(ix, iy + 1, freq_x, freq_y, seed);
    let n11 = hash2(ix + 1, iy + 1, freq_x, freq_y, seed);
    let nx0 = n00 + (n10 - n00) * sx;
    let nx1 = n01 + (n11 - n01) * sx;
    nx0 + (nx1 - nx0) * sy
}

fn fbm(u: f32, v: f32, base_freq: i32, seed: u32) -> f32 {
    0.52 * value_noise(u, v, base_freq, base_freq, seed)
        + 0.30 * value_noise(u, v, base_freq * 2, base_freq * 2, seed.wrapping_add(17))
        + 0.18 * value_noise(u, v, base_freq * 4, base_freq * 4, seed.wrapping_add(43))
}

fn srgb_to_lin(u: u8) -> f32 {
    let x = f32::from(u) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn lin_to_srgb(x: f32) -> u8 {
    let c = x.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn build_mip_tile(level0: Vec<u8>, space: MipSpace) -> look::Tile {
    let total_pixels = ((4 * SIDE * SIDE) - 1) / 3;
    let mut out = level0;
    out.resize(total_pixels * 4, 0);
    let mut prev_start = 0usize;
    let mut w = SIDE;
    let mut mips = 1u32;
    while w > 1 {
        let prev_len = w * w * 4;
        let next_start = prev_start + prev_len;
        let nw = w / 2;
        let next_len = nw * nw * 4;
        let (head, tail) = out.split_at_mut(next_start);
        let prev = &head[prev_start..];
        let next = &mut tail[..next_len];
        for y in 0..nw {
            for x in 0..nw {
                let p00 = ((2 * y) * w + (2 * x)) * 4;
                let p10 = ((2 * y) * w + (2 * x + 1)) * 4;
                let p01 = ((2 * y + 1) * w + (2 * x)) * 4;
                let p11 = ((2 * y + 1) * w + (2 * x + 1)) * 4;
                let dst = (y * nw + x) * 4;
                match space {
                    MipSpace::Srgb => {
                        for c in 0..3 {
                            let avg = 0.25
                                * (srgb_to_lin(prev[p00 + c])
                                    + srgb_to_lin(prev[p10 + c])
                                    + srgb_to_lin(prev[p01 + c])
                                    + srgb_to_lin(prev[p11 + c]));
                            next[dst + c] = lin_to_srgb(avg);
                        }
                        let a_sum = u16::from(prev[p00 + 3])
                            + u16::from(prev[p10 + 3])
                            + u16::from(prev[p01 + 3])
                            + u16::from(prev[p11 + 3]);
                        next[dst + 3] = ((a_sum + 2) / 4) as u8;
                    }
                    MipSpace::Linear => {
                        for c in 0..4 {
                            let sum = u16::from(prev[p00 + c])
                                + u16::from(prev[p10 + c])
                                + u16::from(prev[p01 + c])
                                + u16::from(prev[p11 + c]);
                            next[dst + c] = ((sum + 2) / 4) as u8;
                        }
                    }
                    MipSpace::Normal => {
                        let mut nx = 0.0f32;
                        let mut ny = 0.0f32;
                        let mut nz = 0.0f32;
                        for idx in [p00, p10, p01, p11] {
                            nx += f32::from(prev[idx]) / 127.5 - 1.0;
                            ny += f32::from(prev[idx + 1]) / 127.5 - 1.0;
                            nz += f32::from(prev[idx + 2]) / 127.5 - 1.0;
                        }
                        let len = (nx * nx + ny * ny + nz * nz).sqrt();
                        let (ux, uy, uz) = if len > 1e-6 {
                            (nx / len, ny / len, nz / len)
                        } else {
                            (0.0, 0.0, 1.0)
                        };
                        next[dst] = ((ux + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 1] = ((uy + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 2] = ((uz + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 3] = 255;
                    }
                }
            }
        }
        prev_start = next_start;
        w = nw;
        mips += 1;
    }
    look::Tile {
        size: SIDE as u32,
        mips,
        rgba: out,
    }
}

/// Sample height, albedo detail `[r, g, b]`, AO `[0..1]`, roughness `[0..1]`, and optional emissive `[r, g, b]`.
fn eval_surface(
    kind: SurfaceKind,
    x: usize,
    y: usize,
    texel: &[u8],
) -> (f32, [f32; 3], f32, f32, [f32; 3]) {
    let u = (x as f32 + 0.5) / SIDE as f32;
    let v = (y as f32 + 0.5) / SIDE as f32;
    match kind {
        SurfaceKind::Stucco => {
            let grain = fbm(u, v, 16, 101);
            let fine = value_noise(u, v, 48, 48, 107);
            let trowel = (u * std::f32::consts::TAU * 3.0 + grain * 2.2).sin() * 0.5 + 0.5;
            let h = 0.48 * grain + 0.34 * fine + 0.18 * trowel;
            let lum = 0.88 + 0.12 * grain - 0.04 * (1.0 - fine);
            let ao = (0.86 + 0.14 * h).clamp(0.0, 1.0);
            let rough = (0.86 + 0.14 * (1.0 - trowel) + 0.06 * (0.5 - fine)).clamp(0.55, 1.0);
            (h * 0.55, [lum * 1.01, lum, lum * 0.98], ao, rough, [0.0; 3])
        }
        SurfaceKind::Masonry => {
            let rows = 8.0f32;
            let cols = 4.0f32;
            let ry = v * rows;
            let row_i = ry.floor() as i32;
            let fy = ry.fract();
            let stagger = if row_i & 1 == 1 { 0.5 } else { 0.0 };
            let rx = u * cols + stagger;
            let col_i = rx.floor() as i32;
            let fx = rx.fract();
            let joint_y = (fy.min(1.0 - fy) / 0.075).clamp(0.0, 1.0);
            let joint_x = (fx.min(1.0 - fx) / 0.045).clamp(0.0, 1.0);
            let mortar = joint_x.min(joint_y);
            let bevel = mortar * mortar * (3.0 - 2.0 * mortar);
            let block_tone = 0.88 + 0.13 * hash2(col_i, row_i, 4, 8, 211);
            let stone_grain = fbm(u, v, 20, 223);
            let h = bevel * (0.72 + 0.28 * stone_grain) + (1.0 - bevel) * 0.18 * stone_grain;
            let lum = (0.68 + 0.26 * stone_grain) * (1.0 - bevel)
                + bevel * block_tone * (0.90 + 0.12 * stone_grain);
            let ao = (0.60 + 0.40 * bevel * (0.88 + 0.12 * stone_grain)).clamp(0.0, 1.0);
            let rough = (0.98 - 0.16 * bevel + 0.08 * (0.5 - stone_grain)).clamp(0.55, 1.0);
            (h * 0.95, [lum * 1.01, lum, lum * 0.98], ao, rough, [0.0; 3])
        }
        SurfaceKind::RoofTile => {
            let rows = 8.0f32;
            let cols = 6.0f32;
            let ry = v * rows;
            let row_i = ry.floor() as i32;
            let fy = ry.fract();
            let rx = u * cols + if row_i & 1 == 1 { 0.5 } else { 0.0 };
            let col_i = rx.floor() as i32;
            let fx = rx.fract();
            let arch = (fx * std::f32::consts::PI).sin();
            let lip = (fy / 0.16).clamp(0.0, 1.0);
            let groove = (fx.min(1.0 - fx) / 0.06).clamp(0.0, 1.0);
            let grain = fbm(u, v, 24, 307);
            let tile_var = 0.90 + 0.11 * hash2(col_i, row_i, 6, 8, 313);
            let h = (0.30 * fy + 0.48 * arch * groove + 0.22 * lip) * 0.85 + 0.15 * grain;
            let ao = (0.56 + 0.30 * lip + 0.14 * groove).clamp(0.0, 1.0);
            let lum = tile_var * (0.76 + 0.22 * lip + 0.08 * grain) * (0.86 + 0.14 * groove);
            let rough = (0.84 + 0.14 * (1.0 - arch) + 0.06 * grain).clamp(0.50, 1.0);
            (
                h * 0.95,
                [lum * 1.02, lum * 0.99, lum * 0.97],
                ao,
                rough,
                [0.0; 3],
            )
        }
        SurfaceKind::MetalSeam => {
            let seams = 8.0f32;
            let sx = (u * seams).fract();
            let rib = 1.0 - ((sx - 0.5).abs() / 0.07).clamp(0.0, 1.0);
            let brush = value_noise(u, v, 16, 64, 401);
            let wear = fbm(u, v, 12, 409);
            let h = 0.72 * rib + 0.18 * brush + 0.10 * wear;
            let ao = (0.74 + 0.18 * (1.0 - (rib * (1.0 - rib) * 4.0)) + 0.08 * wear)
                .clamp(0.0, 1.0);
            let lum = 0.88 + 0.09 * rib + 0.07 * brush - 0.05 * (1.0 - wear);
            let rough = (0.78 + 0.18 * (1.0 - wear) - 0.10 * rib).clamp(0.35, 1.0);
            (
                h * 0.75,
                [lum * 0.98, lum, lum * 1.02],
                ao,
                rough,
                [0.0; 3],
            )
        }
        SurfaceKind::AsphaltDeck => {
            let grit = value_noise(u, v, 64, 64, 503);
            let meso = fbm(u, v, 16, 509);
            let track = ((u * std::f32::consts::TAU * 2.0).cos()).abs();
            let h = 0.62 * grit + 0.38 * meso;
            let ao = (0.76 + 0.24 * h).clamp(0.0, 1.0);
            let lum = 0.84 + 0.14 * grit + 0.06 * meso - 0.04 * track;
            let rough = (0.94 - 0.14 * track + 0.08 * (0.5 - grit)).clamp(0.55, 1.0);
            (h * 0.65, [lum, lum, lum * 1.01], ao, rough, [0.0; 3])
        }
        SurfaceKind::Bark => {
            let furrow =
                (u * std::f32::consts::TAU * 10.0 + 2.4 * value_noise(u, v, 8, 8, 601)).cos()
                    * 0.5
                    + 0.5;
            let plate = value_noise(u, v, 12, 24, 607);
            let grain = fbm(u, v, 16, 611);
            let h = 0.58 * furrow + 0.26 * plate + 0.16 * grain;
            let ao = (0.50 + 0.50 * h).clamp(0.0, 1.0);
            let lum = 0.72 + 0.24 * furrow + 0.08 * plate;
            let rough = (0.96 - 0.10 * furrow).clamp(0.65, 1.0);
            (
                h * 0.92,
                [lum * 1.03, lum * 0.99, lum * 0.94],
                ao,
                rough,
                [0.0; 3],
            )
        }
        SurfaceKind::FoliageCards => {
            // Follow the photographed edges and veins with a shallow relief.
            let rgb = [texel[0], texel[1], texel[2]].map(srgb_to_lin);
            let light = 0.26 * rgb[0] + 0.64 * rgb[1] + 0.10 * rgb[2];
            let coverage = f32::from(texel[3]) / 255.0;
            let grain = value_noise(u, v, 24, 32, 613);
            let h = 0.21 * coverage + 0.15 * light + 0.05 * grain;
            let ao = 1.0 - 0.22 * coverage * (1.0 - light);
            let rough = 0.89 - 0.09 * coverage - 0.08 * light;
            (h, rgb, ao, rough, [0.0; 3])
        }
        SurfaceKind::RockGranite => {
            let strata =
                ((v * 5.0 + u * 2.0 + 1.4 * fbm(u, v, 8, 701)) * std::f32::consts::TAU).sin()
                    * 0.5
                    + 0.5;
            let grain = value_noise(u, v, 48, 48, 709);
            let crack_raw = (fbm(u, v, 12, 719) - 0.48).abs() * 8.0;
            let crack = crack_raw.clamp(0.0, 1.0);
            let h =
                (0.46 * strata + 0.34 * grain + 0.20 * fbm(u, v, 16, 727)) * (0.45 + 0.55 * crack);
            let ao = (0.54 + 0.34 * crack + 0.12 * h).clamp(0.0, 1.0);
            let lum = (0.82 + 0.14 * grain + 0.08 * strata) * (0.76 + 0.24 * crack);
            let rough = (0.94 - 0.12 * grain + 0.08 * (1.0 - crack)).clamp(0.55, 1.0);
            (h * 0.95, [lum * 1.01, lum, lum * 0.98], ao, rough, [0.0; 3])
        }
        SurfaceKind::WindowInterior => {
            // 4x4 diverse interior room grid with dark mullions, per-cell drapes/blinds,
            // furniture silhouettes, and varied warm/cool lit interior depth.
            let gx = u * 4.0;
            let gy = v * 4.0;
            let cell_x = gx.floor() as i32;
            let cell_y = gy.floor() as i32;
            let fx = gx.fract();
            let fy = gy.fract();
            let frame_x = (fx.min(1.0 - fx) / 0.08).clamp(0.0, 1.0);
            let frame_y = (fy.min(1.0 - fy) / 0.08).clamp(0.0, 1.0);
            let glass = frame_x.min(frame_y);
            let grain = value_noise(u, v, 32, 32, 809);
            let room_seed = hash2(cell_x, cell_y, 4, 4, 811);
            let room_style = ((cell_x + cell_y * 3) & 3) as i32;
            // Per-cell curtain / roller-blind occlusion so adjacent atlas cells never look identical.
            let curtain_mask = match room_style {
                0 => {
                    // Left-drawn pleated curtain
                    let fold = 0.5 + 0.5 * (fx * std::f32::consts::TAU * 6.0).sin();
                    if fx < 0.28 + 0.06 * room_seed {
                        0.36 + 0.14 * fold
                    } else {
                        1.0
                    }
                }
                1 => {
                    // Upper venetian blind partially lowered
                    let blind_h = 0.24 + 0.22 * room_seed;
                    if fy < blind_h {
                        let slat = 0.5 + 0.5 * (fy * std::f32::consts::TAU * 18.0).sin();
                        0.42 + 0.16 * slat
                    } else {
                        1.0
                    }
                }
                2 => {
                    // Paired side drapes framing center glow
                    let side = fx.min(1.0 - fx);
                    if side < 0.18 + 0.05 * room_seed {
                        0.44 + 0.12 * (fx * std::f32::consts::TAU * 8.0).cos().abs()
                    } else {
                        1.0
                    }
                }
                _ => {
                    // Right-side curtain + subtle lower sill silhouette
                    if fx > 0.72 - 0.05 * room_seed {
                        0.40 + 0.12 * (fx * std::f32::consts::TAU * 7.0).sin().abs()
                    } else if fy > 0.78 && (fx - 0.35).abs() < 0.16 {
                        0.68
                    } else {
                        1.0
                    }
                }
            };
            let lit = if cell_y == 3 {
                0.08 + 0.12 * room_seed
            } else {
                0.35 + 0.65 * room_seed
            };
            let warm = cell_y != 1;
            let lamp_y = 0.26 + 0.38 * hash2(cell_x, cell_y, 4, 4, 823);
            let lamp_x = 0.25 + 0.50 * hash2(cell_x, cell_y, 4, 4, 827);
            let lamp_dist = ((fx - lamp_x) * (fx - lamp_x) + (fy - lamp_y) * (fy - lamp_y)).sqrt();
            let lamp_pool = (1.0 - (lamp_dist / 0.65).clamp(0.0, 1.0)).powf(1.3);
            let pane_lit = lit * curtain_mask * (0.72 + 0.36 * lamp_pool);
            let pane_rgb = if warm {
                [0.44 * pane_lit + 0.08, 0.34 * pane_lit + 0.08, 0.22 * pane_lit + 0.09]
            } else {
                [0.18 * pane_lit + 0.07, 0.36 * pane_lit + 0.09, 0.44 * pane_lit + 0.12]
            };
            let rgb = [
                0.14 * (1.0 - glass) + pane_rgb[0] * glass,
                0.15 * (1.0 - glass) + pane_rgb[1] * glass,
                0.17 * (1.0 - glass) + pane_rgb[2] * glass,
            ];
            let glow_mask = glass * curtain_mask * (0.48 + 0.52 * lamp_pool);
            let emissive = if warm {
                [
                    glow_mask * lit * 0.95,
                    glow_mask * lit * 0.72,
                    glow_mask * lit * 0.38,
                ]
            } else {
                [
                    glow_mask * lit * 0.32,
                    glow_mask * lit * 0.76,
                    glow_mask * lit * 0.92,
                ]
            };
            let h = (1.0 - glass) * 0.85 + glass * (0.18 + 0.14 * grain + 0.08 * (1.0 - curtain_mask));
            let ao = (0.72 + 0.28 * (1.0 - glass)).clamp(0.0, 1.0);
            let rough = (0.62 * (1.0 - glass) + 0.12 * glass + 0.04 * grain).clamp(0.08, 0.92);
            (h * 0.80, rgb, ao, rough, emissive)
        }
        SurfaceKind::Rubble => {
            let cells = 6.0f32;
            let cx = (u * cells).floor() as i32;
            let cy = (v * cells).floor() as i32;
            let fx = (u * cells).fract();
            let fy = (v * cells).fract();
            let edge = fx.min(1.0 - fx).min(fy.min(1.0 - fy));
            let chunk = (edge / 0.16).clamp(0.0, 1.0);
            let tone = 0.68 + 0.30 * hash2(cx, cy, 6, 6, 907);
            let grit = fbm(u, v, 24, 911);
            let dust = value_noise(u, v, 48, 48, 919);
            let h = chunk * (0.55 + 0.45 * grit) + (1.0 - chunk) * 0.14 * dust;
            let ao = (0.44 + 0.44 * chunk + 0.12 * grit).clamp(0.0, 1.0);
            let lum = tone * (0.76 + 0.20 * grit + 0.06 * dust) * (0.74 + 0.26 * chunk);
            let rough = (0.96 - 0.10 * chunk + 0.06 * (0.5 - dust)).clamp(0.65, 1.0);
            (
                h * 1.0,
                [lum * 1.02, lum * 0.99, lum * 0.95],
                ao,
                rough,
                [0.0; 3],
            )
        }
        SurfaceKind::HangarTrim => {
            // 5 horizontal military-industrial trim bands matching `hangar_bunker_trim.jpg`.
            let band = (v * 5.0).floor().clamp(0.0, 4.0) as i32;
            let bv = (v * 5.0).fract();
            let band_edge = (bv.min(1.0 - bv) / 0.06).clamp(0.0, 1.0);
            let grain = fbm(u, v, 20, 1009);
            let fine = value_noise(u, v, 48, 48, 1013);
            let (h_raw, lum, rough) = match band {
                0 => {
                    // Weathered concrete plinth
                    let seam = ((u * 4.0).fract().min(1.0 - (u * 4.0).fract()) / 0.05).clamp(0.0, 1.0);
                    (0.45 + 0.35 * seam * grain, 0.78 + 0.14 * grain, 0.88 - 0.08 * fine)
                }
                1 => {
                    // Armored wall panels with pilasters
                    let panel = ((u * 6.0).fract() - 0.5).abs();
                    let pilaster = (1.0 - (panel / 0.10).clamp(0.0, 1.0)).max(0.0);
                    (
                        0.40 + 0.50 * pilaster + 0.10 * fine,
                        0.82 + 0.10 * pilaster + 0.06 * grain,
                        0.66 - 0.12 * pilaster + 0.10 * (1.0 - grain),
                    )
                }
                2 => {
                    // Recessed blast shutters / louvers
                    let louver = ((bv * 10.0).fract() - 0.5).abs() * 2.0;
                    (
                        0.28 + 0.56 * louver + 0.12 * fine,
                        0.72 + 0.18 * louver + 0.06 * grain,
                        0.58 + 0.18 * (1.0 - louver),
                    )
                }
                3 => {
                    // Conduit / hazard truss strip
                    let diag = (((u * 12.0 + bv * 2.0).fract()) - 0.5).abs() * 2.0;
                    (
                        0.42 + 0.44 * diag + 0.14 * grain,
                        0.76 + 0.16 * diag,
                        0.62 + 0.16 * (1.0 - grain),
                    )
                }
                _ => {
                    // Corrugated roof with ribs & weathering
                    let rib = (u * std::f32::consts::TAU * 12.0).sin() * 0.5 + 0.5;
                    (
                        0.26 + 0.62 * rib + 0.12 * grain,
                        0.78 + 0.14 * rib - 0.06 * (1.0 - grain),
                        0.54 + 0.22 * (1.0 - rib),
                    )
                }
            };
            let h = h_raw * (0.55 + 0.45 * band_edge);
            let ao = (0.58 + 0.28 * band_edge + 0.14 * h).clamp(0.0, 1.0);
            (
                h * 0.90,
                [lum * 0.99, lum, lum * 1.01],
                ao,
                rough.clamp(0.32, 0.98),
                [0.0; 3],
            )
        }
        SurfaceKind::PavingCobble => {
            // Weathered European granite cobblestone / stone courtyard pavers.
            let rows = 8.0f32;
            let cols = 6.0f32;
            let warp_u = (fbm(u, v, 8, 1103) - 0.5) * 0.032;
            let warp_v = (fbm(u, v, 8, 1109) - 0.5) * 0.032;
            let ry = (v + warp_v) * rows;
            let row_i = ry.floor() as i32;
            let fy = ry.fract();
            let row_shift = 0.5 * ((row_i & 1) as f32) + 0.14 * (hash2(0, row_i, 1, 8, 1117) - 0.5);
            let rx = (u + warp_u) * cols + row_shift;
            let col_i = rx.floor() as i32;
            let fx = rx.fract();

            let edge_x = (fx.min(1.0 - fx) / 0.11).clamp(0.0, 1.0);
            let edge_y = (fy.min(1.0 - fy) / 0.12).clamp(0.0, 1.0);
            let stone_mask = edge_x.min(edge_y);
            let bevel = stone_mask * stone_mask * (3.0 - 2.0 * stone_mask);
            // Gently pillowed cobblestone crown.
            let dx = (fx - 0.5) * 2.0;
            let dy = (fy - 0.5) * 2.0;
            let crown = (1.0 - 0.28 * (dx * dx + dy * dy)).clamp(0.45, 1.0);

            let tone = 0.78 + 0.28 * hash2(col_i, row_i, 6, 8, 1123);
            let warm_shift = hash2(col_i, row_i, 6, 8, 1129) - 0.5;
            let grain = fbm(u, v, 24, 1151);
            let speckle = value_noise(u, v, 64, 64, 1153);
            let h = bevel * crown * (0.68 + 0.22 * grain + 0.10 * speckle)
                + (1.0 - bevel) * (0.14 + 0.12 * speckle);

            let stone_lum = 0.34 * tone * (0.86 + 0.18 * grain + 0.08 * (speckle - 0.5));
            let joint_lum = 0.18 * (0.85 + 0.25 * speckle);
            let lum = joint_lum * (1.0 - bevel) + stone_lum * bevel;
            let rgb = [
                (lum * (0.99 + 0.05 * warm_shift)).clamp(0.08, 0.72),
                (lum * (0.98 + 0.01 * warm_shift)).clamp(0.08, 0.72),
                (lum * (0.95 - 0.05 * warm_shift)).clamp(0.08, 0.72),
            ];
            let ao = (0.50 + 0.44 * bevel + 0.06 * grain).clamp(0.0, 1.0);
            let rough = (0.95 - 0.18 * bevel * crown + 0.07 * (0.5 - speckle)).clamp(0.58, 0.99);
            (h * 0.92, rgb, ao, rough, [0.0; 3])
        }
        SurfaceKind::ConcretePad => {
            // Heavy military poured-concrete firing slabs with expansion joints, aggregate & wear.
            let slabs = 2.0f32;
            let sx = u * slabs;
            let sy = v * slabs;
            let cx = sx.floor() as i32;
            let cy = sy.floor() as i32;
            let fx = sx.fract();
            let fy = sy.fract();

            let seam_x = (fx.min(1.0 - fx) / 0.028).clamp(0.0, 1.0);
            let seam_y = (fy.min(1.0 - fy) / 0.028).clamp(0.0, 1.0);
            let joint = seam_x.min(seam_y);
            let slab_mask = joint * joint * (3.0 - 2.0 * joint);

            let slab_var = 0.92 + 0.12 * hash2(cx, cy, 2, 2, 1201);
            let blotch = fbm(u, v, 8, 1213);
            let meso = fbm(u, v, 20, 1217);
            let agg = value_noise(u, v, 64, 64, 1223);
            // Subtle wear / tire-scuff bands across the apron.
            let scuff = ((u * std::f32::consts::TAU * 2.0 + 0.4 * blotch).sin() * 0.5 + 0.5)
                * (0.4 + 0.6 * meso);

            let h = slab_mask * (0.68 + 0.18 * meso + 0.14 * agg)
                + (1.0 - slab_mask) * (0.10 + 0.08 * agg);
            let pad_lum = 0.40 * slab_var * (0.86 + 0.18 * blotch + 0.08 * (agg - 0.5))
                * (1.0 - 0.10 * scuff);
            let seam_lum = 0.15 * (0.85 + 0.20 * agg);
            let lum = seam_lum * (1.0 - slab_mask) + pad_lum * slab_mask;
            let rgb = [
                (lum * 1.00).clamp(0.08, 0.78),
                (lum * 0.99).clamp(0.08, 0.78),
                (lum * 0.95).clamp(0.08, 0.78),
            ];
            let ao = (0.58 + 0.36 * slab_mask + 0.06 * meso).clamp(0.0, 1.0);
            let rough = (0.94 - 0.14 * slab_mask - 0.08 * scuff + 0.08 * (0.5 - agg))
                .clamp(0.55, 0.98);
            (h * 0.78, rgb, ao, rough, [0.0; 3])
        }
    }
}

pub fn build_surface(kind: SurfaceKind) -> SurfaceSet {
    build_surface_with_rays(kind, crate::gas::water_rays::requested())
}

fn build_surface_with_rays(kind: SurfaceKind, rays: bool) -> SurfaceSet {
    let cards = kind == SurfaceKind::FoliageCards;
    let mut heights = vec![0.0f32; SIDE * SIDE];
    let mut albedo = if cards {
        foliage_mips()
    } else {
        vec![0u8; SIDE * SIDE * 4]
    };
    let mut orm = vec![0u8; SIDE * SIDE * 4];
    let has_emissive = kind == SurfaceKind::WindowInterior;
    let mut emissive = if has_emissive {
        vec![0u8; SIDE * SIDE * 4]
    } else {
        Vec::new()
    };

    for y in 0..SIDE {
        for x in 0..SIDE {
            let idx = y * SIDE + x;
            let p = idx * 4;
            let (h, rgb, ao, rough, em) = eval_surface(kind, x, y, &albedo[p..p + 4]);
            heights[idx] = h;
            if !cards {
                albedo[p] = lin_to_srgb(rgb[0]);
                albedo[p + 1] = lin_to_srgb(rgb[1]);
                albedo[p + 2] = lin_to_srgb(rgb[2]);
                albedo[p + 3] = 255;
            }
            // glTF / Bevy StandardMaterial ORM channel contract: R = Occlusion, G = Roughness, B = Metallic
            orm[p] = (ao * 255.0).round().clamp(0.0, 255.0) as u8;
            orm[p + 1] = (rough * 255.0).round().clamp(0.0, 255.0) as u8;
            orm[p + 2] = if cards { 0 } else { 255 };
            orm[p + 3] = 255;
            if has_emissive {
                emissive[p] = lin_to_srgb(em[0]);
                emissive[p + 1] = lin_to_srgb(em[1]);
                emissive[p + 2] = lin_to_srgb(em[2]);
                emissive[p + 3] = 255;
            }
        }
    }

    let mut normal = vec![0u8; SIDE * SIDE * 4];
    let strength = match kind {
        SurfaceKind::Stucco => 1.8,
        SurfaceKind::ConcretePad => 2.1,
        SurfaceKind::AsphaltDeck => 2.2,
        SurfaceKind::WindowInterior => 2.4,
        SurfaceKind::PavingCobble => 2.6,
        _ => 2.8,
    };
    for y in 0..SIDE {
        for x in 0..SIDE {
            let xm = (x + SIDE - 1) % SIDE;
            let xp = (x + 1) % SIDE;
            let ym = (y + SIDE - 1) % SIDE;
            let yp = (y + 1) % SIDE;
            let dx = (heights[y * SIDE + xp] - heights[y * SIDE + xm]) * strength;
            let dy = (heights[yp * SIDE + x] - heights[ym * SIDE + x]) * strength;
            let nx = -dx;
            let ny = -dy;
            let nz = 1.0f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            let p = (y * SIDE + x) * 4;
            normal[p] = ((nx / len + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
            normal[p + 1] = ((ny / len + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
            normal[p + 2] = ((nz / len + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
            normal[p + 3] = 255;
        }
    }

    let color_tile = if cards {
        look::Tile {
            size: SIDE as u32,
            mips: SIDE.ilog2() + 1,
            rgba: albedo,
        }
    } else {
        build_mip_tile(albedo, MipSpace::Srgb)
    };
    let mut set = SurfaceSet {
        albedo: tex::tile_image(color_tile, true),
        normal: tex::tile_image(build_mip_tile(normal, MipSpace::Normal), false),
        orm: tex::tile_image(build_mip_tile(orm, MipSpace::Linear), false),
        emissive: has_emissive
            .then(|| tex::tile_image(build_mip_tile(emissive, MipSpace::Srgb), true)),
    };
    // Reflectors::paint may need to read the same textures again after
    // GPU extraction, e.g. when a different tree enters the ray scene.
    if rays && matches!(kind, SurfaceKind::FoliageCards | SurfaceKind::Bark) {
        for image in [&mut set.albedo, &mut set.orm] {
            image.asset_usage |= bevy::asset::RenderAssetUsages::MAIN_WORLD;
        }
    }
    set
}

#[test]
fn world_props_fallback_leaf_islands_keep_holes_and_live_stems() {
    let set = build_surface_with_rays(SurfaceKind::FoliageCards, false);
    let bytes = set.albedo.data.as_deref().unwrap();
    let mut start = 0;
    for (n, expected) in [(64usize, 896), (32, 224), (16, 56), (8, 15)] {
        let visible = |chart: usize, x: usize, y: usize| {
            let col = x + n * (chart % 2);
            let row = y + n * (chart / 2);
            bytes[start + 4 * (row * 2 * n + col) + 3] >= 108
        };
        let mut counts = [0usize; 4];
        for y in 0..n {
            for x in 0..n {
                assert_eq!(visible(0, x, y), visible(1, n - 1 - x, y));
                for (chart, count) in counts.iter_mut().enumerate() {
                    *count += usize::from(visible(chart, x, y));
                }
            }
        }
        assert_eq!(counts[0], expected);
        assert!(counts[2] >= counts[0]);
        assert!(counts.iter().all(|&hits| hits > 0 && hits < n * n / 2));
        if n == 64 {
            // v=0 touches the stem. At v=1 the tip has a clear gutter.
            let occupied = |y| (0..n).any(|x| visible(0, x, y));
            assert!((0..4).any(occupied));
            assert!(!(n - 4..n).any(occupied));
        }
        start += 16 * n * n;
    }
    assert!(bytes[bytes.len() - 20..].chunks_exact(4).all(|p| p[3] < 108));
    assert!(set.orm.data.as_deref().unwrap().chunks_exact(4).all(|p| p[2] == 0));
}

#[test]
fn world_props_fallback_retains_small_ray_inputs_without_changing_bark_alpha() {
    use bevy::asset::RenderAssetUsages as Usage;

    for kind in [SurfaceKind::FoliageCards, SurfaceKind::Bark] {
        for rays in [false, true] {
            let set = build_surface_with_rays(kind, rays);
            for image in [&set.albedo, &set.orm] {
                assert!(image.asset_usage.contains(Usage::RENDER_WORLD));
                assert_eq!(image.asset_usage.contains(Usage::MAIN_WORLD), rays);
            }
            assert!(!set.normal.asset_usage.contains(Usage::MAIN_WORLD));
            if kind == SurfaceKind::Bark {
                let data = set.albedo.data.as_deref().unwrap();
                assert!(data.chunks_exact(4).all(|p| p[3] == 255));
            }
        }
    }
}

#[test]
fn world_props_fallback_cutouts_survive_ray_sampling_on_wkm3_meshes() {
    use crate::gas::water_rays::{Coating, Surface};
    use crate::world_props::pack;
    use bevy::prelude::{AlphaMode, Vec3};
    use std::cell::Cell;

    let lib = pack::decode(pack::SHAPES).unwrap();
    let set = build_surface_with_rays(SurfaceKind::FoliageCards, true);
    let data = set.albedo.data.as_deref().unwrap();
    for name in ["pine", "pine_mid", "pine_far", "shrub", "grass"] {
        let entry = &lib[name];
        assert_eq!(entry.surface, SurfaceKind::FoliageCards);
        let AlphaMode::Mask(threshold) = entry.material.alpha_mode else {
            panic!("{name} requires a masked material");
        };
        let hits = Cell::new(0usize);
        let samples = Cell::new(0usize);
        let surface = Surface::read_cutout(
            &entry.mesh,
            threshold,
            |_| Coating::diffuse(Vec3::ONE),
            |uv| {
                // reflectors::paint::Tile selects the first mip <=128.
                let at = |v: f32| ((v.clamp(0.0, 1.0) * SIDE as f32) as usize).min(SIDE - 1);
                let p = 4 * (at(uv.y) * SIDE + at(uv.x));
                let alpha = f32::from(data[p + 3]) / 255.0;
                samples.set(samples.get() + 1);
                hits.set(hits.get() + usize::from(alpha >= threshold));
                alpha
            },
        )
        .unwrap();
        assert!(!surface.is_empty(), "{name} vanished");
        assert!(hits.get() > 0 && hits.get() < samples.get(), "{name}");
    }
}

#[test]
fn world_props_procedural_pbr_surfaces_have_full_mips_and_unit_normals() {
    assert_eq!(SurfaceKind::ALL.len(), 13);
    assert_eq!(SurfaceKind::LEGACY_COUNT, 11);
    for (i, kind) in SurfaceKind::ALL.into_iter().enumerate() {
        assert_eq!(kind as usize, i);
        assert_eq!(SurfaceKind::from_id(i as u8), Some(kind));
    }
    assert_eq!(SurfaceKind::from_id(11), Some(SurfaceKind::PavingCobble));
    assert_eq!(SurfaceKind::from_id(12), Some(SurfaceKind::ConcretePad));
    assert_eq!(SurfaceKind::from_id(13), None);
    assert_eq!(SurfaceKind::from_id(255), None);

    // Paving/concrete bug fix (`G2`): plazas & concrete pads never map to Bricks105 `Masonry`.
    assert_eq!(kind_for_mesh("stone"), SurfaceKind::PavingCobble);
    assert_eq!(kind_for_mesh("paving"), SurfaceKind::PavingCobble);
    assert_eq!(kind_for_mesh("deck"), SurfaceKind::ConcretePad);
    assert_eq!(kind_for_mesh("deck_center"), SurfaceKind::ConcretePad);
    assert_eq!(kind_for_mesh("deck_line"), SurfaceKind::ConcretePad);
    assert_eq!(kind_for_mesh("deck_edge"), SurfaceKind::ConcretePad);
    assert_eq!(kind_for_mesh("pier"), SurfaceKind::ConcretePad);
    assert_eq!(kind_for_mesh("pad"), SurfaceKind::ConcretePad);
    // Vertical brick/stucco walls stay on Masonry / Stucco.
    assert_eq!(kind_for_mesh("masonry"), SurfaceKind::Masonry);
    assert_eq!(kind_for_mesh("masonry_plain"), SurfaceKind::Masonry);
    assert_eq!(kind_for_mesh("brick"), SurfaceKind::Masonry);
    assert_eq!(kind_for_mesh("chimney"), SurfaceKind::Masonry);
    assert_eq!(kind_for_mesh("wall"), SurfaceKind::Stucco);
    assert_eq!(kind_for_mesh("wall_plain"), SurfaceKind::Stucco);

    let expected_bytes = (((4 * SIDE * SIDE) - 1) / 3) * 4;
    for kind in SurfaceKind::ALL {
        let set = build_surface(kind);
        assert_eq!(set.albedo.texture_descriptor.mip_level_count, 8);
        assert_eq!(set.normal.texture_descriptor.mip_level_count, 8);
        assert_eq!(set.orm.texture_descriptor.mip_level_count, 8);
        let a_data = set.albedo.data.as_ref().unwrap();
        let n_data = set.normal.data.as_ref().unwrap();
        let o_data = set.orm.data.as_ref().unwrap();
        assert_eq!(a_data.len(), expected_bytes);
        assert_eq!(n_data.len(), expected_bytes);
        assert_eq!(o_data.len(), expected_bytes);
        if kind == SurfaceKind::WindowInterior {
            let em = set.emissive.as_ref().expect("WindowInterior emissive");
            assert_eq!(em.texture_descriptor.mip_level_count, 8);
            assert_eq!(em.data.as_ref().unwrap().len(), expected_bytes);
        } else {
            assert!(set.emissive.is_none());
        }
        let mut non_flat = 0usize;
        for px in n_data[..SIDE * SIDE * 4].chunks_exact(4) {
            let nx = f32::from(px[0]) / 127.5 - 1.0;
            let ny = f32::from(px[1]) / 127.5 - 1.0;
            let nz = f32::from(px[2]) / 127.5 - 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!((0.97..=1.03).contains(&len));
            assert!(nz > 0.25);
            if px[0] != 128 || px[1] != 128 {
                non_flat += 1;
            }
        }
        // Genuine meso/micro surface relief across every material family (never flat plastic!).
        assert!(non_flat > SIDE * SIDE / 2, "{kind:?} normal map too flat");
    }
}
