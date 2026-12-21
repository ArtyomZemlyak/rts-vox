//! Procedural seamless mipmapped PBR detail textures for world-kit props.
//! Keeps world-kit assets self-contained, crisp under 16x anisotropic filtering,
//! and independent of optional `foundry` crates.
use crate::{look, tex};
use bevy::image::Image;

const SIDE: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SurfaceKind {
    Stucco,
    Masonry,
    RoofTile,
    MetalSeam,
    AsphaltDeck,
    FoliageBark,
    RockGranite,
}

impl SurfaceKind {
    pub const ALL: [Self; 7] = [
        Self::Stucco,
        Self::Masonry,
        Self::RoofTile,
        Self::MetalSeam,
        Self::AsphaltDeck,
        Self::FoliageBark,
        Self::RockGranite,
    ];
}

pub fn kind_for_mesh(name: &str) -> SurfaceKind {
    match name {
        "wall" | "wall_plain" | "hangar" | "hangar_plain" => SurfaceKind::Stucco,
        "masonry" | "masonry_plain" | "brick" | "stone" | "chimney" | "pier" | "window"
        | "door" => SurfaceKind::Masonry,
        "roof" | "gable_roof" | "hip_roof" => SurfaceKind::RoofTile,
        "zinc" | "gable_zinc" | "hip_zinc" | "rail" | "frame" => SurfaceKind::MetalSeam,
        "deck" | "deck_center" | "deck_line" | "deck_edge" => SurfaceKind::AsphaltDeck,
        "pine" | "pine_mid" | "pine_far" | "shrub" | "grass" => SurfaceKind::FoliageBark,
        _ => SurfaceKind::RockGranite,
    }
}

pub struct SurfaceSet {
    pub albedo: Image,
    pub normal: Image,
    pub orm: Image,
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
                        next[dst + 3] = 255;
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

/// Sample height, neutral albedo detail `[r, g, b]` around `~0.92`, AO `[0..1]`, and roughness factor `[0..1]`.
fn eval_surface(kind: SurfaceKind, x: usize, y: usize) -> (f32, [f32; 3], f32, f32) {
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
            (h * 0.55, [lum * 1.01, lum, lum * 0.98], ao, rough)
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
            (h * 0.95, [lum * 1.01, lum, lum * 0.98], ao, rough)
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
            (h * 0.95, [lum * 1.02, lum * 0.99, lum * 0.97], ao, rough)
        }
        SurfaceKind::MetalSeam => {
            let seams = 8.0f32;
            let sx = (u * seams).fract();
            let rib = 1.0 - ((sx - 0.5).abs() / 0.07).clamp(0.0, 1.0);
            let brush = value_noise(u, v, 16, 64, 401);
            let wear = fbm(u, v, 12, 409);
            let h = 0.72 * rib + 0.18 * brush + 0.10 * wear;
            let ao = (0.74 + 0.18 * (1.0 - (rib * (1.0 - rib) * 4.0)) + 0.08 * wear).clamp(0.0, 1.0);
            let lum = 0.88 + 0.09 * rib + 0.07 * brush - 0.05 * (1.0 - wear);
            let rough = (0.78 + 0.18 * (1.0 - wear) - 0.10 * rib).clamp(0.35, 1.0);
            (h * 0.75, [lum * 0.98, lum, lum * 1.02], ao, rough)
        }
        SurfaceKind::AsphaltDeck => {
            let grit = value_noise(u, v, 64, 64, 503);
            let meso = fbm(u, v, 16, 509);
            let track = ((u * std::f32::consts::TAU * 2.0).cos()).abs();
            let h = 0.62 * grit + 0.38 * meso;
            let ao = (0.76 + 0.24 * h).clamp(0.0, 1.0);
            let lum = 0.84 + 0.14 * grit + 0.06 * meso - 0.04 * track;
            let rough = (0.94 - 0.14 * track + 0.08 * (0.5 - grit)).clamp(0.55, 1.0);
            (h * 0.65, [lum, lum, lum * 1.01], ao, rough)
        }
        SurfaceKind::FoliageBark => {
            if x < SIDE / 2 {
                // Left half [0..0.5): Furrowed vertical conifer bark
                let bu = (x as f32 + 0.5) / (SIDE as f32 * 0.5);
                let furrow = (bu * std::f32::consts::TAU * 7.0
                    + 2.2 * value_noise(bu, v, 8, 8, 601))
                .cos()
                    * 0.5
                    + 0.5;
                let plate = value_noise(bu, v, 12, 24, 607);
                let h = 0.66 * furrow + 0.34 * plate;
                let ao = (0.52 + 0.48 * h).clamp(0.0, 1.0);
                let lum = 0.74 + 0.24 * furrow + 0.08 * plate;
                let rough = (0.96 - 0.10 * furrow).clamp(0.65, 1.0);
                (h * 0.90, [lum * 1.03, lum * 0.99, lum * 0.95], ao, rough)
            } else {
                // Right half [0.5..1.0): Radiating conifer needle sprays & leaf veins
                let nu = ((x - SIDE / 2) as f32 + 0.5) / (SIDE as f32 * 0.5);
                let fan = ((nu - 0.5) * 26.0 + (v * 9.0).sin() * 1.6).cos() * 0.5 + 0.5;
                let sprig = value_noise(nu, v, 24, 32, 613);
                let clump = fbm(nu, v, 10, 619);
                let h = 0.54 * fan + 0.28 * sprig + 0.18 * clump;
                let ao = (0.56 + 0.44 * h).clamp(0.0, 1.0);
                let lum = 0.78 + 0.18 * fan + 0.10 * clump;
                let rough = (0.88 - 0.14 * fan + 0.08 * sprig).clamp(0.55, 1.0);
                (h * 0.85, [lum * 0.96, lum * 1.03, lum * 0.95], ao, rough)
            }
        }
        SurfaceKind::RockGranite => {
            let strata = ((v * 5.0 + u * 2.0 + 1.4 * fbm(u, v, 8, 701)) * std::f32::consts::TAU)
                .sin()
                * 0.5
                + 0.5;
            let grain = value_noise(u, v, 48, 48, 709);
            let crack_raw = (fbm(u, v, 12, 719) - 0.48).abs() * 8.0;
            let crack = crack_raw.clamp(0.0, 1.0);
            let h = (0.46 * strata + 0.34 * grain + 0.20 * fbm(u, v, 16, 727)) * (0.45 + 0.55 * crack);
            let ao = (0.54 + 0.34 * crack + 0.12 * h).clamp(0.0, 1.0);
            let lum = (0.82 + 0.14 * grain + 0.08 * strata) * (0.76 + 0.24 * crack);
            let rough = (0.94 - 0.12 * grain + 0.08 * (1.0 - crack)).clamp(0.55, 1.0);
            (h * 0.95, [lum * 1.01, lum, lum * 0.98], ao, rough)
        }
    }
}

pub fn build_surface(kind: SurfaceKind) -> SurfaceSet {
    let mut heights = vec![0.0f32; SIDE * SIDE];
    let mut albedo = vec![0u8; SIDE * SIDE * 4];
    let mut orm = vec![0u8; SIDE * SIDE * 4];

    for y in 0..SIDE {
        for x in 0..SIDE {
            let idx = y * SIDE + x;
            let (h, rgb, ao, rough) = eval_surface(kind, x, y);
            heights[idx] = h;
            let p = idx * 4;
            albedo[p] = lin_to_srgb(rgb[0]);
            albedo[p + 1] = lin_to_srgb(rgb[1]);
            albedo[p + 2] = lin_to_srgb(rgb[2]);
            albedo[p + 3] = 255;
            // glTF / Bevy StandardMaterial ORM channel contract: R = Occlusion, G = Roughness, B = Metallic
            orm[p] = (ao * 255.0).round().clamp(0.0, 255.0) as u8;
            orm[p + 1] = (rough * 255.0).round().clamp(0.0, 255.0) as u8;
            orm[p + 2] = 255;
            orm[p + 3] = 255;
        }
    }

    let mut normal = vec![0u8; SIDE * SIDE * 4];
    let strength = match kind {
        SurfaceKind::Stucco => 1.8,
        SurfaceKind::AsphaltDeck => 2.2,
        _ => 2.8,
    };
    for y in 0..SIDE {
        for x in 0..SIDE {
            // Keep FoliageBark's left [0..64) and right [64..128) sub-atlases seam-isolated
            let (xm, xp) = if kind == SurfaceKind::FoliageBark {
                let base = if x < SIDE / 2 { 0 } else { SIDE / 2 };
                let half = SIDE / 2;
                let lx = x - base;
                (base + (lx + half - 1) % half, base + (lx + 1) % half)
            } else {
                ((x + SIDE - 1) % SIDE, (x + 1) % SIDE)
            };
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

    SurfaceSet {
        albedo: tex::tile_image(build_mip_tile(albedo, MipSpace::Srgb), true),
        normal: tex::tile_image(build_mip_tile(normal, MipSpace::Normal), false),
        orm: tex::tile_image(build_mip_tile(orm, MipSpace::Linear), false),
    }
}

#[test]
fn world_props_procedural_pbr_surfaces_have_full_mips_and_unit_normals() {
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
