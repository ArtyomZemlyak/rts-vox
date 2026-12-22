//! Scanned CC0 + Nano Banana world-props PBR pack loader (`WPK3` v1 `.vpak`) with
//! SHA-256 verification, `bc.rs` KTX2 validation (BC7 sRGB/UNORM + BC7 RGBA alpha cutout
//! + BC5 normals), software non-BC expansion, and graceful 128px procedural fallback.

use super::surface::{self, SurfaceKind, SurfaceSet};
use crate::gas::terrain_pbr::sha256;
use crate::model::polygon::bc;
use bevy::{
    asset::RenderAssetUsages,
    image::{ktx2_buffer_to_image, CompressedImageFormats, Image},
    render::render_resource::TextureFormat,
};
use std::path::{Path, PathBuf};

pub const MAGIC: &[u8; 4] = b"WPK3";
pub const VERSION: u32 = 1;
pub const LEGACY_SURFACE_COUNT: u32 = SurfaceKind::LEGACY_COUNT as u32;
pub const SURFACE_COUNT: u32 = SurfaceKind::COUNT as u32;
pub const HEADER_BYTES: usize = 32;
pub const ENTRY_BYTES: usize = 24;
pub const LEGACY_TABLE_BYTES: usize = SurfaceKind::LEGACY_COUNT * ENTRY_BYTES;
pub const TABLE_BYTES: usize = SurfaceKind::COUNT * ENTRY_BYTES;
pub const TRAILER_BYTES: usize = 32;

/// Surface table flags.
pub const FLAG_HAS_ALPHA_CUTOUT: u32 = 1 << 0;
pub const FLAG_EMISSIVE_INTERIOR: u32 = 1 << 1;
pub const FLAGS_KNOWN: u32 = FLAG_HAS_ALPHA_CUTOUT | FLAG_EMISSIVE_INTERIOR;

/// One decoded surface entry from `WPK3` v1.
pub struct ParsedSurface {
    pub kind: SurfaceKind,
    pub side: u32,
    pub flags: u32,
    pub set: SurfaceSet,
}

/// Validated `WPK3` v1 pack holding all `SurfaceKind::COUNT` (13) world-prop PBR surfaces.
/// Legacy 11-surface `WPK3` files are upgraded transparently with 128px procedural fallback
/// textures for `PavingCobble` (11) and `ConcretePad` (12).
pub struct ParsedWorldPropsPack {
    pub vpak_surface_count: u32,
    pub surfaces: [ParsedSurface; SurfaceKind::COUNT],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadSurfaceCount(u32),
    BadFlags(u32),
    BadReserved,
    BadSurfaceSide { surface: usize, side: u32 },
    BadSurfaceFlags { surface: usize, flags: u32 },
    MissingRequiredMap { surface: usize, map: &'static str },
    LengthMismatch,
    BadSha256,
    InvalidKtx2 { surface: usize, map: &'static str },
}

#[derive(Clone, Copy)]
struct TableEntry {
    side: u32,
    flags: u32,
    len_albedo: usize,
    len_normal: usize,
    len_orm: usize,
    len_emissive: usize,
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

/// Validate and decode one single-layer 2D KTX2 map (`layerCount == 0` or `1`),
/// enforcing exact Vulkan format, resolution, full mip chain, Zstd frame bounds,
/// and BC5 unit-disc / BC7 Mode-6 block validity.
fn decode_ktx2_2d(
    bytes: &[u8],
    expected_vk: u32,
    expected_side: u32,
    srgb: bool,
    allow_alpha: bool,
) -> Option<Image> {
    if bytes.len() < 80 {
        return None;
    }
    let vk = read_u32(bytes, 12);
    let side = read_u32(bytes, 20);
    let header_layers = read_u32(bytes, 32);
    if vk != expected_vk || side != expected_side {
        return None;
    }
    let expected_format = match expected_vk {
        141 => TextureFormat::Bc5RgUnorm,
        145 => TextureFormat::Bc7RgbaUnorm,
        146 => TextureFormat::Bc7RgbaUnormSrgb,
        _ => return None,
    };

    let image = match header_layers {
        0 => {
            bc::valid(bytes, expected_vk, expected_side)?;
            if expected_vk == 141 {
                bc::decode(bytes, false)?
            } else if !allow_alpha {
                if let Some(img) = bc::decode(bytes, srgb) {
                    img
                } else {
                    decode_bc7_single_layer(bytes, expected_side, srgb, false)?
                }
            } else {
                decode_bc7_single_layer(bytes, expected_side, srgb, true)?
            }
        }
        1 => {
            bc::valid_array(bytes, expected_vk, expected_side, 1)?;
            if expected_vk == 141 {
                bc::decode_array(bytes, 1, false, false)?
            } else if allow_alpha {
                bc::decode_array(bytes, 1, srgb, true)?
            } else if let Some(img) = bc::decode_array(bytes, 1, srgb, false) {
                img
            } else {
                let img = bc::decode_array(bytes, 1, srgb, true)?;
                if !blocks_have_opaque_alpha(img.data.as_deref()?) {
                    return None;
                }
                img
            }
        }
        _ => return None,
    };

    if image.texture_descriptor.format != expected_format
        || image.width() != expected_side
        || image.height() != expected_side
    {
        return None;
    }
    Some(image)
}

/// Check that every BC7 Mode-6 block carries opaque alpha endpoints (`a0 = 127, a1 = 127`).
fn blocks_have_opaque_alpha(data: &[u8]) -> bool {
    data.chunks_exact(16)
        .all(|b| bc::valid_rgba(b) && (b[6] & 0xfe) == 0xfe && (b[7] & 0x7f) == 0x7f)
}

fn decode_bc7_single_layer(
    bytes: &[u8],
    expected_side: u32,
    srgb: bool,
    allow_alpha: bool,
) -> Option<Image> {
    let mut image = ktx2_buffer_to_image(bytes, CompressedImageFormats::BC, srgb).ok()?;
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
    image.sampler = crate::tex::tile_sampler();
    let data = image.data.as_ref()?;
    let side = expected_side as usize;
    let expected: usize = (0..image.texture_descriptor.mip_level_count)
        .map(|i| (side >> i).max(4).pow(2))
        .sum();
    if data.len() != expected {
        return None;
    }
    let valid_blocks = if allow_alpha {
        data.chunks_exact(16).all(bc::valid_rgba)
    } else {
        blocks_have_opaque_alpha(data)
    };
    if !valid_blocks {
        return None;
    }
    Some(image)
}

/// Parse, SHA-256 verify, and validate a `WPK3` v1 `.vpak` binary buffer.
/// Accepts both the current 13-surface `WPK3` layout and legacy 11-surface `WPK3` packs
/// (filling appended `PavingCobble`/`ConcretePad` slots with 128px procedural fallbacks).
pub fn parse(bytes: &[u8]) -> Result<ParsedWorldPropsPack, ParseError> {
    if bytes.len() < HEADER_BYTES + LEGACY_TABLE_BYTES + TRAILER_BYTES {
        return Err(ParseError::TooShort);
    }
    if &bytes[0..4] != MAGIC {
        return Err(ParseError::BadMagic);
    }
    let version = read_u32(bytes, 4);
    if version != VERSION {
        return Err(ParseError::BadVersion(version));
    }
    let surface_count = read_u32(bytes, 8);
    if surface_count != SURFACE_COUNT && surface_count != LEGACY_SURFACE_COUNT {
        return Err(ParseError::BadSurfaceCount(surface_count));
    }
    let count = surface_count as usize;
    let table_bytes = count * ENTRY_BYTES;
    if bytes.len() < HEADER_BYTES + table_bytes + TRAILER_BYTES {
        return Err(ParseError::TooShort);
    }
    let flags = read_u32(bytes, 12);
    if flags != 0 {
        return Err(ParseError::BadFlags(flags));
    }
    if bytes[16..32].iter().any(|&b| b != 0) {
        return Err(ParseError::BadReserved);
    }

    let mut entries = Vec::with_capacity(count);
    let mut payload_end = HEADER_BYTES + table_bytes;
    for s in 0..count {
        let base = HEADER_BYTES + s * ENTRY_BYTES;
        let side = read_u32(bytes, base);
        if !side.is_power_of_two() || !(16..=2048).contains(&side) {
            return Err(ParseError::BadSurfaceSide { surface: s, side });
        }
        let s_flags = read_u32(bytes, base + 4);
        if (s_flags & !FLAGS_KNOWN) != 0 {
            return Err(ParseError::BadSurfaceFlags {
                surface: s,
                flags: s_flags,
            });
        }
        let len_albedo = read_u32(bytes, base + 8) as usize;
        let len_normal = read_u32(bytes, base + 12) as usize;
        let len_orm = read_u32(bytes, base + 16) as usize;
        let len_emissive = read_u32(bytes, base + 20) as usize;
        if len_albedo == 0 {
            return Err(ParseError::MissingRequiredMap {
                surface: s,
                map: "albedo",
            });
        }
        if len_normal == 0 {
            return Err(ParseError::MissingRequiredMap {
                surface: s,
                map: "normal",
            });
        }
        if len_orm == 0 {
            return Err(ParseError::MissingRequiredMap {
                surface: s,
                map: "orm",
            });
        }
        if (s_flags & FLAG_EMISSIVE_INTERIOR) != 0 && len_emissive == 0 {
            return Err(ParseError::MissingRequiredMap {
                surface: s,
                map: "emissive",
            });
        }
        payload_end = payload_end
            .checked_add(len_albedo)
            .and_then(|v| v.checked_add(len_normal))
            .and_then(|v| v.checked_add(len_orm))
            .and_then(|v| v.checked_add(len_emissive))
            .ok_or(ParseError::LengthMismatch)?;
        entries.push(TableEntry {
            side,
            flags: s_flags,
            len_albedo,
            len_normal,
            len_orm,
            len_emissive,
        });
    }

    if payload_end.checked_add(TRAILER_BYTES) != Some(bytes.len()) {
        return Err(ParseError::LengthMismatch);
    }
    let digest = sha256(&bytes[..payload_end]);
    if digest != bytes[payload_end..payload_end + TRAILER_BYTES] {
        return Err(ParseError::BadSha256);
    }

    let mut at = HEADER_BYTES + table_bytes;
    let mut parsed_vec = Vec::with_capacity(SurfaceKind::COUNT);
    for (s, entry) in entries.into_iter().enumerate() {
        let kind = SurfaceKind::ALL[s];
        let s_albedo = &bytes[at..at + entry.len_albedo];
        at += entry.len_albedo;
        let s_normal = &bytes[at..at + entry.len_normal];
        at += entry.len_normal;
        let s_orm = &bytes[at..at + entry.len_orm];
        at += entry.len_orm;
        let s_emissive = &bytes[at..at + entry.len_emissive];
        at += entry.len_emissive;

        let allow_alpha = (entry.flags & FLAG_HAS_ALPHA_CUTOUT) != 0;
        let albedo = decode_ktx2_2d(s_albedo, 146, entry.side, true, allow_alpha).ok_or(
            ParseError::InvalidKtx2 {
                surface: s,
                map: "albedo",
            },
        )?;
        let normal = decode_ktx2_2d(s_normal, 141, entry.side, false, false).ok_or(
            ParseError::InvalidKtx2 {
                surface: s,
                map: "normal",
            },
        )?;
        let orm = decode_ktx2_2d(s_orm, 145, entry.side, false, false).ok_or(
            ParseError::InvalidKtx2 {
                surface: s,
                map: "orm",
            },
        )?;
        let emissive = if entry.len_emissive > 0 {
            Some(
                decode_ktx2_2d(s_emissive, 146, entry.side, true, false).ok_or(
                    ParseError::InvalidKtx2 {
                        surface: s,
                        map: "emissive",
                    },
                )?,
            )
        } else {
            None
        };

        parsed_vec.push(ParsedSurface {
            kind,
            side: entry.side,
            flags: entry.flags,
            set: SurfaceSet {
                albedo,
                normal,
                orm,
                emissive,
            },
        });
    }
    for &kind in &SurfaceKind::ALL[count..] {
        parsed_vec.push(ParsedSurface {
            kind,
            side: surface::SIDE as u32,
            flags: 0,
            set: surface::build_surface(kind),
        });
    }

    let surfaces: [ParsedSurface; SurfaceKind::COUNT] = parsed_vec
        .try_into()
        .unwrap_or_else(|_| unreachable!("exact SurfaceKind::COUNT surfaces parsed"));
    Ok(ParsedWorldPropsPack {
        vpak_surface_count: surface_count,
        surfaces,
    })
}

/// Expand BC5/BC7 GPU textures to RGBA8 on adapters lacking `TEXTURE_COMPRESSION_BC`.
pub fn expand_if_needed(set: &mut SurfaceSet, hardware_bc: bool) {
    if !hardware_bc {
        bc::expand(&mut set.albedo);
        bc::expand(&mut set.normal);
        bc::expand(&mut set.orm);
        if let Some(emissive) = &mut set.emissive {
            bc::expand(emissive);
        }
    }
}

/// Exact search order:
/// 1. `./assets/packs/world_props_pbr.vpak`
/// 2. `$RTS_VOX_ASSET_CACHE/packs/world_props_pbr.vpak` (and `$RTS_VOX_ASSET_DIR`)
/// 3. `<exe_dir>/assets/packs/world_props_pbr.vpak` (and `<exe_dir>/../../assets/packs/...`)
/// 4. `<CARGO_MANIFEST_DIR>/../../assets/packs/world_props_pbr.vpak`
pub fn candidate_paths() -> Vec<PathBuf> {
    let rel = Path::new("assets").join("packs").join("world_props_pbr.vpak");
    let mut paths = Vec::with_capacity(6);
    paths.push(rel.clone());
    for var in ["RTS_VOX_ASSET_CACHE", "RTS_VOX_ASSET_DIR"] {
        if let Ok(root) = std::env::var(var) {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                paths.push(Path::new(trimmed).join("packs").join("world_props_pbr.vpak"));
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(&rel));
            paths.push(dir.join("..").join("..").join(&rel));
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

pub fn load_from_disk() -> Option<(PathBuf, ParsedWorldPropsPack)> {
    for path in candidate_paths() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match parse(&bytes) {
            Ok(parsed) => return Some((path, parsed)),
            Err(err) => {
                bevy::log::warn!(
                    "Ignoring invalid world-props PBR pack at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    None
}

/// Load all `SurfaceKind::COUNT` world-prop PBR surfaces from `world_props_pbr.vpak` when available,
/// falling back gracefully to 128px procedural `surface.rs` textures when absent or invalid
/// (and for appended surfaces `11..13` when loading a legacy 11-surface `WPK3` pack).
/// Returns `(surfaces, loaded_from_vpak)`.
pub fn load_surfaces(hardware_bc: bool) -> ([SurfaceSet; SurfaceKind::COUNT], bool) {
    if let Some((path, parsed)) = load_from_disk() {
        bevy::log::info!(
            "Loaded world-props PBR pack {} ({}/{} vpak surfaces, hardware_bc={})",
            path.display(),
            parsed.vpak_surface_count,
            SurfaceKind::COUNT,
            hardware_bc
        );
        let sets = parsed.surfaces.map(|mut entry| {
            expand_if_needed(&mut entry.set, hardware_bc);
            entry.set
        });
        return (sets, true);
    }
    let sets = SurfaceKind::ALL.map(surface::build_surface);
    (sets, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zstd_raw_frame_checksum(raw: &[u8]) -> Vec<u8> {
        // Compute XXHash64(raw, seed=0) low 32 bits for RFC 8878 checksum trailer so `bc::valid` accepts it.
        fn xxhash64_low32(data: &[u8]) -> u32 {
            const P1: u64 = 11400714785074694791;
            const P2: u64 = 14029467366897019727;
            const P3: u64 = 1609587929392839161;
            const P4: u64 = 9650029242287828579;
            const P5: u64 = 2870177450012600261;
            let round = |acc: u64, input: u64| {
                acc.wrapping_add(input.wrapping_mul(P2))
                    .rotate_left(31)
                    .wrapping_mul(P1)
            };
            let merge_round = |mut acc: u64, val: u64| {
                acc ^= round(0, val);
                acc.wrapping_mul(P1).wrapping_add(P4)
            };
            let mut h: u64;
            let mut i = 0usize;
            if data.len() >= 32 {
                let mut v1 = P1.wrapping_add(P2);
                let mut v2 = P2;
                let mut v3 = 0u64;
                let mut v4 = 0u64.wrapping_sub(P1);
                while i + 32 <= data.len() {
                    v1 = round(v1, u64::from_le_bytes(data[i..i + 8].try_into().unwrap()));
                    v2 = round(
                        v2,
                        u64::from_le_bytes(data[i + 8..i + 16].try_into().unwrap()),
                    );
                    v3 = round(
                        v3,
                        u64::from_le_bytes(data[i + 16..i + 24].try_into().unwrap()),
                    );
                    v4 = round(
                        v4,
                        u64::from_le_bytes(data[i + 24..i + 32].try_into().unwrap()),
                    );
                    i += 32;
                }
                h = v1
                    .rotate_left(1)
                    .wrapping_add(v2.rotate_left(7))
                    .wrapping_add(v3.rotate_left(12))
                    .wrapping_add(v4.rotate_left(18));
                h = merge_round(h, v1);
                h = merge_round(h, v2);
                h = merge_round(h, v3);
                h = merge_round(h, v4);
            } else {
                h = P5;
            }
            h = h.wrapping_add(data.len() as u64);
            while i + 8 <= data.len() {
                let k1 = round(0, u64::from_le_bytes(data[i..i + 8].try_into().unwrap()));
                h ^= k1;
                h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
                i += 8;
            }
            if i + 4 <= data.len() {
                let k = u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as u64;
                h ^= k.wrapping_mul(P1);
                h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
                i += 4;
            }
            while i < data.len() {
                h ^= (data[i] as u64).wrapping_mul(P5);
                h = h.rotate_left(11).wrapping_mul(P1);
                i += 1;
            }
            h ^= h >> 33;
            h = h.wrapping_mul(P2);
            h ^= h >> 29;
            h = h.wrapping_mul(P3);
            h ^= h >> 32;
            h as u32
        }

        let mut out = Vec::with_capacity(raw.len() + 32);
        out.extend_from_slice(b"\x28\xb5\x2f\xfd");
        // Single-segment (0x20) + 4-byte FCS (0x80) + checksum (0x04) -> matches `bc::valid` strict_v2.
        out.push(0x80 | 0x20 | 0x04);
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
        out.extend_from_slice(&xxhash64_low32(raw).to_le_bytes());
        out
    }

    fn pack_mode6(e0: [u8; 4], e1: [u8; 4], p0: u8, p1: u8) -> [u8; 16] {
        let mut bits: u128 = 0x40;
        for c in 0..4 {
            bits |= u128::from(e0[c] & 127) << (7 + 14 * c);
            bits |= u128::from(e1[c] & 127) << (14 + 14 * c);
        }
        bits |= u128::from(p0 & 1) << 63;
        bits |= u128::from(p1 & 1) << 64;
        bits.to_le_bytes()
    }

    fn synth_ktx2_2d(vk: u32, side: u32, header_layers: u32, block: [u8; 16]) -> Vec<u8> {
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
            vk,
            1,
            side,
            side,
            0,
            header_layers,
            1,
            count,
            2,
            dfd_off,
            dfd_len,
            0,
            0,
            0,
            0,
            0,
            0,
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
            frames.push((level, zstd_raw_frame_checksum(&raw), raw.len()));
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

    fn build_synthetic_wpk3_with_count(side: u32, header_layers: u32, count: usize) -> Vec<u8> {
        let opaque_bc7 = pack_mode6([80, 90, 100, 127], [110, 115, 120, 127], 1, 1);
        let cutout_bc7 = pack_mode6([40, 80, 30, 0], [60, 110, 45, 127], 0, 1);
        let mut bc5 = [128u8; 16];
        bc5[2..8].fill(0);
        bc5[10..16].fill(0);

        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&VERSION.to_le_bytes());
        blob.extend_from_slice(&(count as u32).to_le_bytes());
        blob.extend_from_slice(&0u32.to_le_bytes());
        blob.extend_from_slice(&[0u8; 16]);
        assert_eq!(blob.len(), HEADER_BYTES);

        let mut payloads = Vec::with_capacity(count);
        for s in 0..count {
            let flags = match s {
                6 => FLAG_HAS_ALPHA_CUTOUT,
                8 => FLAG_EMISSIVE_INTERIOR,
                _ => 0,
            };
            let k_albedo = synth_ktx2_2d(
                146,
                side,
                header_layers,
                if flags & FLAG_HAS_ALPHA_CUTOUT != 0 {
                    cutout_bc7
                } else {
                    opaque_bc7
                },
            );
            let k_normal = synth_ktx2_2d(141, side, header_layers, bc5);
            let k_orm = synth_ktx2_2d(145, side, header_layers, opaque_bc7);
            let k_emissive = if flags & FLAG_EMISSIVE_INTERIOR != 0 {
                synth_ktx2_2d(146, side, header_layers, opaque_bc7)
            } else {
                Vec::new()
            };
            blob.extend_from_slice(&side.to_le_bytes());
            blob.extend_from_slice(&flags.to_le_bytes());
            blob.extend_from_slice(&(k_albedo.len() as u32).to_le_bytes());
            blob.extend_from_slice(&(k_normal.len() as u32).to_le_bytes());
            blob.extend_from_slice(&(k_orm.len() as u32).to_le_bytes());
            blob.extend_from_slice(&(k_emissive.len() as u32).to_le_bytes());
            payloads.push((k_albedo, k_normal, k_orm, k_emissive));
        }
        assert_eq!(blob.len(), HEADER_BYTES + count * ENTRY_BYTES);
        for (a, n, o, e) in payloads {
            blob.extend_from_slice(&a);
            blob.extend_from_slice(&n);
            blob.extend_from_slice(&o);
            blob.extend_from_slice(&e);
        }
        let digest = sha256(&blob);
        blob.extend_from_slice(&digest);
        blob
    }

    fn build_synthetic_wpk3(side: u32, header_layers: u32) -> Vec<u8> {
        build_synthetic_wpk3_with_count(side, header_layers, SurfaceKind::COUNT)
    }

    #[test]
    fn world_props_wpk3_v1_roundtrip_alpha_cutout_emissive_and_software_expand() {
        for header_layers in [0u32, 1u32] {
            let blob = build_synthetic_wpk3(16, header_layers);
            let mut parsed = parse(&blob).expect("valid 13-surface WPK3 v1");
            assert_eq!(parsed.vpak_surface_count, SURFACE_COUNT);
            assert_eq!(parsed.surfaces.len(), 13);
            assert_eq!(parsed.surfaces[6].kind, SurfaceKind::FoliageCards);
            assert_eq!(parsed.surfaces[6].flags, FLAG_HAS_ALPHA_CUTOUT);
            assert_eq!(
                parsed.surfaces[6].set.albedo.texture_descriptor.format,
                TextureFormat::Bc7RgbaUnormSrgb
            );
            assert_eq!(parsed.surfaces[8].kind, SurfaceKind::WindowInterior);
            assert_eq!(parsed.surfaces[8].flags, FLAG_EMISSIVE_INTERIOR);
            assert!(parsed.surfaces[8].set.emissive.is_some());
            assert!(parsed.surfaces[0].set.emissive.is_none());
            assert_eq!(parsed.surfaces[11].kind, SurfaceKind::PavingCobble);
            assert_eq!(parsed.surfaces[12].kind, SurfaceKind::ConcretePad);
            assert_eq!(
                parsed.surfaces[11].set.albedo.texture_descriptor.format,
                TextureFormat::Bc7RgbaUnormSrgb
            );
            assert_eq!(
                parsed.surfaces[12].set.albedo.texture_descriptor.format,
                TextureFormat::Bc7RgbaUnormSrgb
            );

            // Verify non-BC software GPU expansion preserves alpha=0 on FoliageCards cutout & expands all maps.
            expand_if_needed(&mut parsed.surfaces[6].set, false);
            assert_eq!(
                parsed.surfaces[6].set.albedo.texture_descriptor.format,
                TextureFormat::Rgba8UnormSrgb
            );
            assert_eq!(
                parsed.surfaces[6].set.normal.texture_descriptor.format,
                TextureFormat::Rgba8Unorm
            );
            assert_eq!(
                parsed.surfaces[6].set.orm.texture_descriptor.format,
                TextureFormat::Rgba8Unorm
            );
            let alpha_px = parsed.surfaces[6].set.albedo.data.as_ref().unwrap()[3];
            assert_eq!(alpha_px, 0, "BC7 RGBA cutout alpha must decode cleanly");

            expand_if_needed(&mut parsed.surfaces[8].set, false);
            assert_eq!(
                parsed.surfaces[8]
                    .set
                    .emissive
                    .as_ref()
                    .unwrap()
                    .texture_descriptor
                    .format,
                TextureFormat::Rgba8UnormSrgb
            );
        }
    }

    #[test]
    fn world_props_wpk3_legacy_11_surface_upgrades_with_procedural_paving_and_concrete() {
        let legacy_blob = build_synthetic_wpk3_with_count(16, 0, SurfaceKind::LEGACY_COUNT);
        let mut parsed = parse(&legacy_blob).expect("legacy 11-surface WPK3 must load cleanly");
        assert_eq!(parsed.vpak_surface_count, LEGACY_SURFACE_COUNT);
        assert_eq!(parsed.surfaces.len(), SurfaceKind::COUNT);
        // Existing 11 slots decoded from BC7/BC5 KTX2.
        assert_eq!(parsed.surfaces[10].kind, SurfaceKind::HangarTrim);
        assert_eq!(
            parsed.surfaces[10].set.albedo.texture_descriptor.format,
            TextureFormat::Bc7RgbaUnormSrgb
        );
        // Appended slots 11 & 12 filled gracefully with 128px procedural textures.
        assert_eq!(parsed.surfaces[11].kind, SurfaceKind::PavingCobble);
        assert_eq!(parsed.surfaces[11].side, surface::SIDE as u32);
        assert_eq!(
            parsed.surfaces[11].set.albedo.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(parsed.surfaces[12].kind, SurfaceKind::ConcretePad);
        assert_eq!(parsed.surfaces[12].side, surface::SIDE as u32);
        assert_eq!(
            parsed.surfaces[12].set.albedo.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        // Non-BC expansion is a safe no-op on procedural RGBA8 fallback slots.
        expand_if_needed(&mut parsed.surfaces[11].set, false);
        expand_if_needed(&mut parsed.surfaces[12].set, false);
        assert_eq!(
            parsed.surfaces[11].set.albedo.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(
            parsed.surfaces[12].set.albedo.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
    }

    #[test]
    fn world_props_wpk3_rejects_corrupted_sha256_magic_truncation_and_invalid_alpha() {
        let blob = build_synthetic_wpk3(16, 0);

        // Corrupted payload byte -> SHA-256 failure.
        let mut bad_sha = blob.clone();
        bad_sha[HEADER_BYTES + TABLE_BYTES + 12] ^= 0x01;
        assert_eq!(parse(&bad_sha).err(), Some(ParseError::BadSha256));

        // Corrupted magic.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(parse(&bad_magic).err(), Some(ParseError::BadMagic));

        // Bad version.
        let mut bad_ver = blob.clone();
        bad_ver[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(parse(&bad_ver).err(), Some(ParseError::BadVersion(2)));

        // Unsupported surface counts (anything other than 11 or 13) -> BadSurfaceCount.
        for bad_count in [10u32, 12u32, 14u32] {
            let mut bad_cnt = blob.clone();
            bad_cnt[8..12].copy_from_slice(&bad_count.to_le_bytes());
            assert_eq!(
                parse(&bad_cnt).err(),
                Some(ParseError::BadSurfaceCount(bad_count))
            );
        }

        // Truncated trailer.
        assert_eq!(
            parse(&blob[..blob.len() - 1]).err(),
            Some(ParseError::LengthMismatch)
        );

        // Unknown surface flag bit -> BadSurfaceFlags.
        let mut bad_flag = blob.clone();
        bad_flag[HEADER_BYTES + 4..HEADER_BYTES + 8].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            parse(&bad_flag).err(),
            Some(ParseError::BadSurfaceFlags {
                surface: 0,
                flags: 4
            })
        );

        // Cutout (variable alpha) placed on a surface WITHOUT FLAG_HAS_ALPHA_CUTOUT must be rejected!
        let mut bad_alpha = blob.clone();
        let entry6_flags_off = HEADER_BYTES + 6 * ENTRY_BYTES + 4;
        bad_alpha[entry6_flags_off..entry6_flags_off + 4].copy_from_slice(&0u32.to_le_bytes());
        let payload_end = bad_alpha.len() - TRAILER_BYTES;
        let new_sha = sha256(&bad_alpha[..payload_end]);
        bad_alpha[payload_end..].copy_from_slice(&new_sha);
        assert_eq!(
            parse(&bad_alpha).err(),
            Some(ParseError::InvalidKtx2 {
                surface: 6,
                map: "albedo"
            })
        );
    }
}
