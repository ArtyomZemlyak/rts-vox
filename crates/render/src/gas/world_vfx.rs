//! World VFX binary pack loader (`WFX1 v1`, `assets/packs/world_vfx.vpak`):
//! - Section 0: 2D BC5_UNORM water capillary micro-ripple normal map (`water_side^2`)
//! - Section 1: 2D BC7_UNORM seamless lacy seafoam mask (`water_side^2`)
//! - Section 2: Raw `Rg8Unorm` 3D tileable Perlin-Worley (`R`) + Curl (`G`) volume (`noise3d_side^3 * 2` B)
//!
//! Validates header, section bounds, trailer SHA-256, and KTX2 BC5/BC7 streams, with
//! software non-BC expansion and a deterministic procedural fallback (`64x64` water +
//! `16^3` `Rg8Unorm` volume) for headless/CI runs and missing/corrupt packs.

use super::terrain_pbr::sha256;
use crate::model::polygon::bc;
use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use std::path::{Path, PathBuf};

pub const MAGIC: &[u8; 4] = b"WFX1";
pub const VERSION: u32 = 1;
pub const HEADER_BYTES: usize = 32;
pub const SECTION_COUNT: usize = 3;
pub const DIR_BYTES: usize = SECTION_COUNT * 8;
pub const TRAILER_BYTES: usize = 32;
const ENV_WORLD_VFX_VPAK: &str = "RTS_VOX_WORLD_VFX_VPAK";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldVfxError {
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadWaterSide(u32),
    BadNoise3dSide(u32),
    BadFlags(u32),
    BadReserved,
    BadSectionBounds(usize),
    BadSha256,
    InvalidKtx2(&'static str),
    BadNoise3dLength { expected: usize, actual: usize },
}

/// Decoded `WFX1 v1` (or deterministic procedural fallback) payload ready for GPU upload.
pub struct WorldVfxPack {
    pub water_side: u32,
    pub noise3d_side: u32,
    pub water_normal: Image,
    pub water_foam: Image,
    pub curl_worley_3d: Box<[u8]>,
    pub loaded: bool,
}

/// GPU-resident `WFX1` textures (`water_normal`, `water_foam`, `curl_worley_3d`) and
/// shared linear-repeat sampler bound into `composite_layout()` (`29..=32`) and
/// `plume_half_layout()` (`31..=32`).
pub struct WorldVfxGpu {
    _water_normal: Texture,
    pub water_normal_view: TextureView,
    _water_foam: Texture,
    pub water_foam_view: TextureView,
    _curl_worley_3d: Texture,
    pub curl_worley_3d_view: TextureView,
    pub sampler: Sampler,
    pub loaded: bool,
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn hash3(x: u32, y: u32, z: u32, salt: u32) -> f32 {
    let mut h = x
        .wrapping_mul(73_856_093)
        ^ y.wrapping_mul(19_349_663)
        ^ z.wrapping_mul(83_492_791)
        ^ salt.wrapping_mul(2_654_435_761);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn periodic_worley_2d(u: f32, v: f32, period: u32, salt: u32) -> (f32, f32) {
    let px = u * period as f32;
    let py = v * period as f32;
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let mut d1 = f32::INFINITY;
    let mut d2 = f32::INFINITY;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = (ix + dx).rem_euclid(period as i32) as u32;
            let cy = (iy + dy).rem_euclid(period as i32) as u32;
            let jx = (ix + dx) as f32 + 0.15 + 0.70 * hash3(cx, cy, 0, salt);
            let jy = (iy + dy) as f32 + 0.15 + 0.70 * hash3(cx, cy, 1, salt);
            let dist = ((px - jx).powi(2) + (py - jy).powi(2)).sqrt();
            if dist < d1 {
                d2 = d1;
                d1 = dist;
            } else if dist < d2 {
                d2 = dist;
            }
        }
    }
    (d1, d2)
}

fn periodic_worley_3d(u: f32, v: f32, w: f32, period: u32, salt: u32) -> f32 {
    let px = u * period as f32;
    let py = v * period as f32;
    let pz = w * period as f32;
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let iz = pz.floor() as i32;
    let mut best = f32::INFINITY;
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let cx = (ix + dx).rem_euclid(period as i32) as u32;
                let cy = (iy + dy).rem_euclid(period as i32) as u32;
                let cz = (iz + dz).rem_euclid(period as i32) as u32;
                let jx = (ix + dx) as f32 + 0.15 + 0.70 * hash3(cx, cy, cz, salt);
                let jy = (iy + dy) as f32 + 0.15 + 0.70 * hash3(cx, cy, cz, salt ^ 17);
                let jz = (iz + dz) as f32 + 0.15 + 0.70 * hash3(cx, cy, cz, salt ^ 53);
                let dist = ((px - jx).powi(2) + (py - jy).powi(2) + (pz - jz).powi(2)).sqrt();
                best = best.min(dist);
            }
        }
    }
    (1.0 - best).clamp(0.0, 1.0)
}

fn periodic_value_3d(u: f32, v: f32, w: f32, period: u32, salt: u32) -> f32 {
    let px = u * period as f32;
    let py = v * period as f32;
    let pz = w * period as f32;
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let iz = pz.floor() as i32;
    let fx = px - ix as f32;
    let fy = py - iy as f32;
    let fz = pz - iz as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sz = fz * fz * (3.0 - 2.0 * fz);
    let at = |dx: i32, dy: i32, dz: i32| {
        let cx = (ix + dx).rem_euclid(period as i32) as u32;
        let cy = (iy + dy).rem_euclid(period as i32) as u32;
        let cz = (iz + dz).rem_euclid(period as i32) as u32;
        hash3(cx, cy, cz, salt)
    };
    let c00 = at(0, 0, 0) * (1.0 - sx) + at(1, 0, 0) * sx;
    let c10 = at(0, 1, 0) * (1.0 - sx) + at(1, 1, 0) * sx;
    let c01 = at(0, 0, 1) * (1.0 - sx) + at(1, 0, 1) * sx;
    let c11 = at(0, 1, 1) * (1.0 - sx) + at(1, 1, 1) * sx;
    let c0 = c00 * (1.0 - sy) + c10 * sy;
    let c1 = c01 * (1.0 - sy) + c11 * sy;
    c0 * (1.0 - sz) + c1 * sz
}

fn build_rgba8_mip_image(side: u32, base_rgba: Vec<u8>) -> Image {
    let mip_level_count = side.ilog2() + 1;
    let mut data = Vec::with_capacity(base_rgba.len() * 4 / 3 + 16);
    data.extend_from_slice(&base_rgba);
    let mut prev = base_rgba;
    let mut cur_side = side as usize;
    for _ in 1..mip_level_count {
        let next_side = (cur_side / 2).max(1);
        let mut next = vec![0u8; next_side * next_side * 4];
        for y in 0..next_side {
            for x in 0..next_side {
                let mut sum = [0u32; 4];
                for dy in 0..2 {
                    let sy = (y * 2 + dy).min(cur_side - 1);
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(cur_side - 1);
                        let idx = (sy * cur_side + sx) * 4;
                        for c in 0..4 {
                            sum[c] += u32::from(prev[idx + c]);
                        }
                    }
                }
                let dst = (y * next_side + x) * 4;
                for c in 0..4 {
                    next[dst + c] = ((sum[c] + 2) / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        prev = next;
        cur_side = next_side;
    }
    let mut img = Image::new_uninit(
        Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.texture_descriptor.mip_level_count = mip_level_count;
    img.data_order = TextureDataOrder::MipMajor;
    img.data = Some(data);
    img
}

impl WorldVfxPack {
    /// Parse, SHA-256 verify, and decode a `WFX1 v1` `.vpak` binary buffer.
    pub fn parse(bytes: &[u8]) -> Result<Self, WorldVfxError> {
        let min_len = HEADER_BYTES + DIR_BYTES + TRAILER_BYTES;
        if bytes.len() < min_len {
            return Err(WorldVfxError::TooShort);
        }
        if &bytes[0..4] != MAGIC {
            return Err(WorldVfxError::BadMagic);
        }
        let version = read_u32(bytes, 4);
        if version != VERSION {
            return Err(WorldVfxError::BadVersion(version));
        }
        let water_side = read_u32(bytes, 8);
        if !water_side.is_power_of_two() || !(16..=4096).contains(&water_side) {
            return Err(WorldVfxError::BadWaterSide(water_side));
        }
        let noise3d_side = read_u32(bytes, 12);
        if !noise3d_side.is_power_of_two() || !(8..=128).contains(&noise3d_side) {
            return Err(WorldVfxError::BadNoise3dSide(noise3d_side));
        }
        let flags = read_u32(bytes, 16);
        if flags != 0 {
            return Err(WorldVfxError::BadFlags(flags));
        }
        if read_u32(bytes, 20) != 0 || bytes[24..32].iter().any(|&b| b != 0) {
            return Err(WorldVfxError::BadReserved);
        }

        let dir_end = HEADER_BYTES + DIR_BYTES;
        let payload_end = bytes.len() - TRAILER_BYTES;
        let mut sections = [(0usize, 0usize); SECTION_COUNT];
        for (i, slot) in sections.iter_mut().enumerate() {
            let base = HEADER_BYTES + i * 8;
            let off = read_u32(bytes, base) as usize;
            let len = read_u32(bytes, base + 4) as usize;
            let end = off
                .checked_add(len)
                .ok_or(WorldVfxError::BadSectionBounds(i))?;
            if off < dir_end || len == 0 || end > payload_end {
                return Err(WorldVfxError::BadSectionBounds(i));
            }
            *slot = (off, end);
        }

        if sha256(&bytes[..payload_end]) != bytes[payload_end..] {
            return Err(WorldVfxError::BadSha256);
        }

        let water_normal = bc::decode_2d(
            &bytes[sections[0].0..sections[0].1],
            141,
            water_side,
            false,
            false,
        )
        .ok_or(WorldVfxError::InvalidKtx2("water_normal BC5 decode"))?;
        let water_foam = bc::decode_2d(
            &bytes[sections[1].0..sections[1].1],
            145,
            water_side,
            false,
            true,
        )
        .ok_or(WorldVfxError::InvalidKtx2("water_foam BC7 decode"))?;

        let raw_3d = &bytes[sections[2].0..sections[2].1];
        let expected_3d = (noise3d_side as usize)
            .checked_mul(noise3d_side as usize)
            .and_then(|v| v.checked_mul(noise3d_side as usize))
            .and_then(|v| v.checked_mul(2))
            .ok_or(WorldVfxError::BadNoise3dSide(noise3d_side))?;
        if raw_3d.len() != expected_3d {
            return Err(WorldVfxError::BadNoise3dLength {
                expected: expected_3d,
                actual: raw_3d.len(),
            });
        }

        Ok(Self {
            water_side,
            noise3d_side,
            water_normal,
            water_foam,
            curl_worley_3d: Box::<[u8]>::from(raw_3d),
            loaded: true,
        })
    }

    /// Deterministic procedural fallback (`64x64` water capillary normal & cellular foam +
    /// `16x16x16` `Rg8Unorm` 3D Curl-Worley volume) for headless/CI tests and missing packs.
    pub fn fallback() -> Self {
        const WATER_SIDE: u32 = 64;
        const NOISE3D_SIDE: u32 = 16;
        const TAU: f32 = std::f32::consts::TAU;

        // Seamless multi-frequency capillary wave normal map (64x64 RGBA8).
        let w_side = WATER_SIDE as usize;
        let mut heights = vec![0.0f32; w_side * w_side];
        for y in 0..w_side {
            let v = (y as f32 + 0.5) / w_side as f32;
            for x in 0..w_side {
                let u = (x as f32 + 0.5) / w_side as f32;
                let h = 0.42 * (TAU * (2.0 * u + 1.0 * v)).sin()
                    + 0.30 * (TAU * (3.0 * u - 2.0 * v + 0.21)).sin()
                    + 0.18 * (TAU * (5.0 * u + 4.0 * v + 0.47)).cos()
                    + 0.10 * (TAU * (7.0 * u - 6.0 * v + 0.13)).sin();
                heights[y * w_side + x] = h;
            }
        }
        let mut normal_rgba = Vec::with_capacity(w_side * w_side * 4);
        for y in 0..w_side {
            let ym = (y + w_side - 1) % w_side;
            let yp = (y + 1) % w_side;
            for x in 0..w_side {
                let xm = (x + w_side - 1) % w_side;
                let xp = (x + 1) % w_side;
                let dx = (heights[y * w_side + xp] - heights[y * w_side + xm]) * 0.72;
                let dy = (heights[yp * w_side + x] - heights[ym * w_side + x]) * 0.72;
                let n = Vec3::new(-dx, -dy, 1.0).normalize();
                normal_rgba.extend_from_slice(&[
                    ((n.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    ((n.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    ((n.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]);
            }
        }
        let water_normal = build_rgba8_mip_image(WATER_SIDE, normal_rgba);

        // Seamless lacy cellular seafoam mask (64x64 RGBA8).
        let mut foam_rgba = Vec::with_capacity(w_side * w_side * 4);
        for y in 0..w_side {
            let v = (y as f32 + 0.5) / w_side as f32;
            for x in 0..w_side {
                let u = (x as f32 + 0.5) / w_side as f32;
                let (d1a, d2a) = periodic_worley_2d(u, v, 6, 11);
                let (d1b, d2b) = periodic_worley_2d(u, v, 12, 29);
                let web_a = (1.0 - ((d2a - d1a) * 3.8).clamp(0.0, 1.0)).powi(2);
                let web_b = (1.0 - ((d2b - d1b) * 3.4).clamp(0.0, 1.0)).powi(2);
                let foam = (web_a * 0.68 + web_b * 0.44).clamp(0.0, 1.0);
                let byte = (foam * 255.0).round() as u8;
                foam_rgba.extend_from_slice(&[byte, byte, byte, 255]);
            }
        }
        let water_foam = build_rgba8_mip_image(WATER_SIDE, foam_rgba);

        // Tileable 16^3 Rg8Unorm volume: R = Perlin-Worley cauliflower lobes, G = curl filaments.
        let n3 = NOISE3D_SIDE as usize;
        let mut vol = Vec::with_capacity(n3 * n3 * n3 * 2);
        for z in 0..n3 {
            let w = (z as f32 + 0.5) / n3 as f32;
            for y in 0..n3 {
                let v = (y as f32 + 0.5) / n3 as f32;
                for x in 0..n3 {
                    let u = (x as f32 + 0.5) / n3 as f32;
                    let w_lo = periodic_worley_3d(u, v, w, 4, 101);
                    let w_hi = periodic_worley_3d(u, v, w, 8, 211);
                    let p_lo = periodic_value_3d(u, v, w, 4, 307);
                    let cauliflower = (0.52 * w_lo + 0.28 * w_hi + 0.20 * p_lo).clamp(0.0, 1.0);

                    let eps = 1.0 / (n3 as f32);
                    let gx = periodic_value_3d(u + eps, v, w, 8, 401)
                        - periodic_value_3d(u - eps, v, w, 8, 401);
                    let gy = periodic_value_3d(u, v + eps, w, 8, 409)
                        - periodic_value_3d(u, v - eps, w, 8, 409);
                    let gz = periodic_value_3d(u, v, w + eps, 8, 419)
                        - periodic_value_3d(u, v, w - eps, 8, 419);
                    let curl = ((gx.abs() + gy.abs() + gz.abs()) * 1.35).clamp(0.0, 1.0);
                    vol.push((cauliflower * 255.0).round() as u8);
                    vol.push((curl * 255.0).round() as u8);
                }
            }
        }

        Self {
            water_side: WATER_SIDE,
            noise3d_side: NOISE3D_SIDE,
            water_normal,
            water_foam,
            curl_worley_3d: vol.into_boxed_slice(),
            loaded: false,
        }
    }
}

fn candidate_paths() -> Vec<PathBuf> {
    let rel = Path::new("assets").join("packs").join("world_vfx.vpak");
    let mut paths = Vec::with_capacity(8);
    if let Ok(explicit) = std::env::var(ENV_WORLD_VFX_VPAK) {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            paths.push(PathBuf::from(trimmed));
        }
    }
    paths.push(rel.clone());
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(&rel));
            paths.push(dir.join("..").join("..").join(&rel));
        }
    }
    for var in ["RTS_VOX_ASSET_CACHE", "RTS_VOX_ASSET_DIR"] {
        if let Ok(root) = std::env::var(var) {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                paths.push(Path::new(trimmed).join("packs").join("world_vfx.vpak"));
            }
        }
    }
    paths.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join(&rel),
    );
    paths
}

fn load_from_disk() -> Option<(PathBuf, WorldVfxPack)> {
    for path in candidate_paths() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match WorldVfxPack::parse(&bytes) {
            Ok(parsed) => return Some((path, parsed)),
            Err(err) => {
                bevy::log::error!(
                    "Rejecting invalid world VFX pack at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    None
}

fn upload_d2(
    device: &RenderDevice,
    queue: &RenderQueue,
    label: &'static str,
    mut image: Image,
) -> (Texture, TextureView) {
    if !device
        .features()
        .contains(WgpuFeatures::TEXTURE_COMPRESSION_BC)
    {
        bc::expand(&mut image);
    }
    let data = image.data.as_deref().expect("world VFX 2D image bytes");
    let desc = TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: image.texture_descriptor.size.width,
            height: image.texture_descriptor.size.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: image.texture_descriptor.mip_level_count,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: image.texture_descriptor.format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let tex = device.create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, data);
    let view = tex.create_view(&TextureViewDescriptor {
        label: Some(label),
        dimension: Some(TextureViewDimension::D2),
        ..default()
    });
    (tex, view)
}

fn upload_d3_rg8(
    device: &RenderDevice,
    queue: &RenderQueue,
    label: &'static str,
    side: u32,
    raw: &[u8],
) -> (Texture, TextureView) {
    let desc = TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: side,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rg8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let tex = device.create_texture_with_data(queue, &desc, TextureDataOrder::LayerMajor, raw);
    let view = tex.create_view(&TextureViewDescriptor {
        label: Some(label),
        dimension: Some(TextureViewDimension::D3),
        ..default()
    });
    (tex, view)
}

impl WorldVfxGpu {
    /// Load `assets/packs/world_vfx.vpak` (`WFX1 v1`) if present and valid; otherwise
    /// upload the deterministic procedural fallback (`loaded = false`).
    pub fn load(device: &RenderDevice, queue: &RenderQueue) -> Self {
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("world vfx linear repeat"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            address_mode_w: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..default()
        });
        let pack = match load_from_disk() {
            Some((path, parsed)) => {
                bevy::log::info!(
                    "Loaded world VFX pack {} (water {}x{}, curl_worley_3d {}^3)",
                    path.display(),
                    parsed.water_side,
                    parsed.water_side,
                    parsed.noise3d_side
                );
                parsed
            }
            None => WorldVfxPack::fallback(),
        };
        let loaded = pack.loaded;
        let (water_normal, water_normal_view) =
            upload_d2(device, queue, "world vfx water_normal", pack.water_normal);
        let (water_foam, water_foam_view) =
            upload_d2(device, queue, "world vfx water_foam", pack.water_foam);
        let (curl_worley_3d, curl_worley_3d_view) = upload_d3_rg8(
            device,
            queue,
            "world vfx curl_worley_3d",
            pack.noise3d_side,
            &pack.curl_worley_3d,
        );
        Self {
            _water_normal: water_normal,
            water_normal_view,
            _water_foam: water_foam,
            water_foam_view,
            _curl_worley_3d: curl_worley_3d,
            curl_worley_3d_view,
            sampler,
            loaded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zstd_raw_frame(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 32);
        out.extend_from_slice(b"\x28\xb5\x2f\xfd");
        out.push(0x80 | 0x20);
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        let mut pos = 0;
        while pos < raw.len() {
            let chunk = (raw.len() - pos).min(128 * 1024);
            let last = u32::from(pos + chunk == raw.len());
            let hdr = ((chunk as u32) << 3) | last;
            out.push((hdr & 0xff) as u8);
            out.push(((hdr >> 8) & 0xff) as u8);
            out.push(((hdr >> 16) & 0xff) as u8);
            out.extend_from_slice(&raw[pos..pos + chunk]);
            pos += chunk;
        }
        out
    }

    fn synth_ktx2_2d(vk: u32, side: u32, block: [u8; 16]) -> Vec<u8> {
        let count = side.ilog2() + 1;
        let dfd_off = 80 + 24 * count;
        let dfd_len = if vk == 141 { 60u32 } else { 44u32 };
        let mut dfd = [0u8; 60];
        dfd[0] = dfd_len as u8;
        dfd[8] = 2;
        dfd[10] = dfd_len as u8 - 4;
        dfd[12..17].copy_from_slice(&[
            if vk == 141 { 132 } else { 134 },
            1,
            if vk == 146 { 2 } else { 1 },
            0,
            3,
        ]);
        dfd[17] = 3;
        dfd[20] = 16;
        dfd[30] = if vk == 141 { 63 } else { 127 };
        dfd[40..44].fill(255);
        if vk == 141 {
            dfd[44..48].copy_from_slice(&[64, 0, 63, 1]);
            dfd[56..].fill(255);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
        let hdr = [
            vk, 1, side, side, 0, 0, 1, count, 2, dfd_off, dfd_len, 0, 0, 0, 0, 0, 0,
        ];
        for w in hdr {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let mut frames = Vec::with_capacity(count as usize);
        for level in (0..count as usize).rev() {
            let s = (side as usize >> level).max(4);
            let nblocks = (s / 4) * (s / 4);
            let mut raw = Vec::with_capacity(nblocks * 16);
            for _ in 0..nblocks {
                raw.extend_from_slice(&block);
            }
            frames.push((level, zstd_raw_frame(&raw), raw.len()));
        }
        let mut offset = (dfd_off + dfd_len) as u64;
        let mut index = vec![[0u64; 3]; count as usize];
        for (level, frame, raw_len) in &frames {
            index[*level] = [offset, frame.len() as u64, *raw_len as u64];
            offset += frame.len() as u64;
        }
        for entry in index {
            for field in entry {
                out.extend_from_slice(&field.to_le_bytes());
            }
        }
        out.extend_from_slice(&dfd[..dfd_len as usize]);
        for (_, frame, _) in frames {
            out.extend_from_slice(&frame);
        }
        out
    }

    fn build_wfx1(water_side: u32, noise3d_side: u32, noise_raw: &[u8]) -> Vec<u8> {
        let mut bc5 = [128u8; 16];
        bc5[2..8].fill(0);
        bc5[10..16].fill(0);
        let mut mode6 = [0u8; 16];
        mode6[0] = 0x40;

        let s0 = synth_ktx2_2d(141, water_side, bc5);
        let s1 = synth_ktx2_2d(145, water_side, mode6);
        let s2 = noise_raw;

        let dir_end = HEADER_BYTES + DIR_BYTES;
        let off0 = dir_end as u32;
        let off1 = off0 + s0.len() as u32;
        let off2 = off1 + s1.len() as u32;

        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&VERSION.to_le_bytes());
        blob.extend_from_slice(&water_side.to_le_bytes());
        blob.extend_from_slice(&noise3d_side.to_le_bytes());
        blob.extend_from_slice(&0u32.to_le_bytes());
        blob.extend_from_slice(&0u32.to_le_bytes());
        blob.extend_from_slice(&[0u8; 8]);
        assert_eq!(blob.len(), HEADER_BYTES);

        for (off, len) in [
            (off0, s0.len() as u32),
            (off1, s1.len() as u32),
            (off2, s2.len() as u32),
        ] {
            blob.extend_from_slice(&off.to_le_bytes());
            blob.extend_from_slice(&len.to_le_bytes());
        }
        assert_eq!(blob.len(), dir_end);
        blob.extend_from_slice(&s0);
        blob.extend_from_slice(&s1);
        blob.extend_from_slice(s2);
        let digest = sha256(&blob);
        blob.extend_from_slice(&digest);
        blob
    }

    #[test]
    fn world_vfx_wfx1_roundtrip_corruption_and_fallback() {
        let noise_raw: Vec<u8> = (0..(8 * 8 * 8 * 2)).map(|i| (i * 37 % 251) as u8).collect();
        let blob = build_wfx1(16, 8, &noise_raw);
        let parsed = WorldVfxPack::parse(&blob).expect("valid WFX1 v1");
        assert!(parsed.loaded);
        assert_eq!(parsed.water_side, 16);
        assert_eq!(parsed.noise3d_side, 8);
        assert_eq!(
            parsed.water_normal.texture_descriptor.format,
            TextureFormat::Bc5RgUnorm
        );
        assert_eq!(
            parsed.water_foam.texture_descriptor.format,
            TextureFormat::Bc7RgbaUnorm
        );
        assert_eq!(&*parsed.curl_worley_3d, noise_raw.as_slice());

        // Software BC expansion works cleanly for non-BC adapters.
        let mut expanded_n = parsed.water_normal;
        let mut expanded_f = parsed.water_foam;
        bc::expand(&mut expanded_n);
        bc::expand(&mut expanded_f);
        assert_eq!(expanded_n.texture_descriptor.format, TextureFormat::Rgba8Unorm);
        assert_eq!(expanded_f.texture_descriptor.format, TextureFormat::Rgba8Unorm);

        // Corrupt payload byte -> SHA-256 failure.
        let mut bad_sha = blob.clone();
        bad_sha[HEADER_BYTES + DIR_BYTES + 4] ^= 0x01;
        assert_eq!(WorldVfxPack::parse(&bad_sha).err(), Some(WorldVfxError::BadSha256));

        // Corrupt magic / version / flags / reserved.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(WorldVfxPack::parse(&bad_magic).err(), Some(WorldVfxError::BadMagic));

        let mut bad_ver = blob.clone();
        bad_ver[4] = 2;
        assert_eq!(
            WorldVfxPack::parse(&bad_ver).err(),
            Some(WorldVfxError::BadVersion(2))
        );

        let mut bad_flags = blob.clone();
        bad_flags[16] = 1;
        assert_eq!(
            WorldVfxPack::parse(&bad_flags).err(),
            Some(WorldVfxError::BadFlags(1))
        );

        let mut bad_res = blob.clone();
        bad_res[25] = 7;
        assert_eq!(
            WorldVfxPack::parse(&bad_res).err(),
            Some(WorldVfxError::BadReserved)
        );

        // Truncated pack rejected cleanly.
        assert_eq!(
            WorldVfxPack::parse(&blob[..HEADER_BYTES]).err(),
            Some(WorldVfxError::TooShort)
        );
        assert!(WorldVfxPack::parse(&blob[..blob.len() - 1]).is_err());

        // Wrong 3D volume length rejected even with valid SHA-256.
        let bad_3d = build_wfx1(16, 8, &noise_raw[..noise_raw.len() - 2]);
        assert_eq!(
            WorldVfxPack::parse(&bad_3d).err(),
            Some(WorldVfxError::BadNoise3dLength {
                expected: 8 * 8 * 8 * 2,
                actual: 8 * 8 * 8 * 2 - 2,
            })
        );

        // Procedural fallback: 64x64 water + 16^3 Rg8Unorm volume, deterministic & non-flat.
        let fb_a = WorldVfxPack::fallback();
        let fb_b = WorldVfxPack::fallback();
        assert!(!fb_a.loaded);
        assert_eq!(fb_a.water_side, 64);
        assert_eq!(fb_a.noise3d_side, 16);
        assert_eq!(fb_a.water_normal.width(), 64);
        assert_eq!(fb_a.water_foam.width(), 64);
        assert_eq!(fb_a.curl_worley_3d.len(), 16 * 16 * 16 * 2);
        assert_eq!(fb_a.curl_worley_3d, fb_b.curl_worley_3d);
        assert_eq!(fb_a.water_normal.data, fb_b.water_normal.data);
        assert_eq!(fb_a.water_foam.data, fb_b.water_foam.data);
        let min_r = fb_a.curl_worley_3d.iter().step_by(2).copied().min().unwrap();
        let max_r = fb_a.curl_worley_3d.iter().step_by(2).copied().max().unwrap();
        assert!(max_r > min_r + 20, "fallback 3D Worley channel must have contrast: {min_r}..{max_r}");
    }
}
