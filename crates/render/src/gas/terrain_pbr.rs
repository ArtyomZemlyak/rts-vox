//! Scanned CC0 terrain PBR `D2Array` loader (`TPBR` v1 `.vpak`) with SHA-256 verification,
//! `bc.rs` KTX2 validation, software non-BC expansion, and safe headless/missing-pack fallback.

use crate::model::polygon::bc;
use bevy::prelude::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use std::path::{Path, PathBuf};

pub const MAGIC: &[u8; 4] = b"TPBR";
pub const VERSION: u32 = 1;
pub const HEADER_BYTES: usize = 48;
pub const TRAILER_BYTES: usize = 32;
pub const LAYER_COUNT: u32 = 12;
pub const MACRO_LAYERS: u32 = 2;

/// Parsed and validated `TPBR` v1 payload ready for GPU upload.
pub struct ParsedTerrainPbr {
    pub tile_size: u32,
    pub macro_size: u32,
    pub albedo_h: Image,
    pub normal: Image,
    pub rough_ao: Image,
    pub macro_tread: Image,
}

/// GPU-resident terrain PBR `D2Array` textures and 16x anisotropic repeat sampler.
#[derive(Resource)]
pub struct TerrainPbrGpu {
    _albedo_h: Texture,
    pub albedo_h_view: TextureView,
    _normal: Texture,
    pub normal_view: TextureView,
    _rough_ao: Texture,
    pub rough_ao_view: TextureView,
    _macro_tread: Texture,
    pub macro_tread_view: TextureView,
    pub sampler: Sampler,
    pub loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadLayerCount(u32),
    BadTileSize(u32),
    BadMacroSize(u32),
    BadFlags(u32),
    BadReserved(u64),
    LengthMismatch,
    BadSha256,
    InvalidKtx2(&'static str),
}

/// Pure-Rust FIPS 180-4 SHA-256 (zero external Cargo dependencies).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let compress = |h: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    };

    let mut chunks = data.chunks_exact(64);
    for chunk in &mut chunks {
        compress(&mut h, chunk.try_into().unwrap());
    }
    let rem = chunks.remainder();
    let mut pad = [0u8; 128];
    pad[..rem.len()].copy_from_slice(rem);
    pad[rem.len()] = 0x80;
    let total_blocks = if rem.len() < 56 { 1 } else { 2 };
    let bit_len = (data.len() as u64).wrapping_mul(8);
    pad[total_blocks * 64 - 8..total_blocks * 64].copy_from_slice(&bit_len.to_be_bytes());
    for b in 0..total_blocks {
        compress(&mut h, pad[b * 64..(b + 1) * 64].try_into().unwrap());
    }
    let mut out = [0u8; 32];
    for (i, word) in h.into_iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn read_u64(bytes: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap())
}

/// Parse, SHA-256 verify, and validate a `TPBR` v1 `.vpak` binary buffer.
pub fn parse(bytes: &[u8]) -> Result<ParsedTerrainPbr, ParseError> {
    if bytes.len() < HEADER_BYTES + TRAILER_BYTES {
        return Err(ParseError::TooShort);
    }
    if &bytes[0..4] != MAGIC {
        return Err(ParseError::BadMagic);
    }
    let version = read_u32(bytes, 4);
    if version != VERSION {
        return Err(ParseError::BadVersion(version));
    }
    let layer_count = read_u32(bytes, 8);
    if layer_count != LAYER_COUNT {
        return Err(ParseError::BadLayerCount(layer_count));
    }
    let tile_size = read_u32(bytes, 12);
    if !tile_size.is_power_of_two() || !(16..=2048).contains(&tile_size) {
        return Err(ParseError::BadTileSize(tile_size));
    }
    let macro_size = read_u32(bytes, 16);
    if !macro_size.is_power_of_two() || !(16..=1024).contains(&macro_size) {
        return Err(ParseError::BadMacroSize(macro_size));
    }
    let flags = read_u32(bytes, 20);
    if flags != 0 {
        return Err(ParseError::BadFlags(flags));
    }
    let len_albedo_h = read_u32(bytes, 24) as usize;
    let len_normal = read_u32(bytes, 28) as usize;
    let len_rough_ao = read_u32(bytes, 32) as usize;
    let len_macro_tread = read_u32(bytes, 36) as usize;
    let reserved = read_u64(bytes, 40);
    if reserved != 0 {
        return Err(ParseError::BadReserved(reserved));
    }
    let payload_end = HEADER_BYTES
        .checked_add(len_albedo_h)
        .and_then(|v| v.checked_add(len_normal))
        .and_then(|v| v.checked_add(len_rough_ao))
        .and_then(|v| v.checked_add(len_macro_tread))
        .ok_or(ParseError::LengthMismatch)?;
    if payload_end + TRAILER_BYTES != bytes.len() {
        return Err(ParseError::LengthMismatch);
    }
    let digest = sha256(&bytes[..payload_end]);
    if digest != bytes[payload_end..payload_end + TRAILER_BYTES] {
        return Err(ParseError::BadSha256);
    }
    let mut at = HEADER_BYTES;
    let s_albedo = &bytes[at..at + len_albedo_h];
    at += len_albedo_h;
    let s_normal = &bytes[at..at + len_normal];
    at += len_normal;
    let s_rough = &bytes[at..at + len_rough_ao];
    at += len_rough_ao;
    let s_macro = &bytes[at..at + len_macro_tread];

    // Enforce exact expected Vulkan format & resolution per slot before decoding.
    bc::valid_array(s_albedo, 146, tile_size, LAYER_COUNT)
        .ok_or(ParseError::InvalidKtx2("albedo_h header/mip"))?;
    bc::valid_array(s_normal, 141, tile_size, LAYER_COUNT)
        .ok_or(ParseError::InvalidKtx2("normal header/mip"))?;
    bc::valid_array(s_rough, 145, tile_size, LAYER_COUNT)
        .ok_or(ParseError::InvalidKtx2("rough_ao header/mip"))?;
    bc::valid_array(s_macro, 145, macro_size, MACRO_LAYERS)
        .ok_or(ParseError::InvalidKtx2("macro_tread header/mip"))?;

    let albedo_h = bc::decode_array(s_albedo, LAYER_COUNT, true, true)
        .ok_or(ParseError::InvalidKtx2("albedo_h decode"))?;
    let normal = bc::decode_array(s_normal, LAYER_COUNT, false, false)
        .ok_or(ParseError::InvalidKtx2("normal decode"))?;
    let rough_ao = bc::decode_array(s_rough, LAYER_COUNT, false, true)
        .ok_or(ParseError::InvalidKtx2("rough_ao decode"))?;
    let macro_tread = bc::decode_array(s_macro, MACRO_LAYERS, false, true)
        .ok_or(ParseError::InvalidKtx2("macro_tread decode"))?;

    Ok(ParsedTerrainPbr {
        tile_size,
        macro_size,
        albedo_h,
        normal,
        rough_ao,
        macro_tread,
    })
}

fn candidate_paths() -> Vec<PathBuf> {
    let rel = Path::new("assets").join("packs").join("terrain_pbr.vpak");
    let mut paths = Vec::with_capacity(6);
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
                paths.push(Path::new(trimmed).join("packs").join("terrain_pbr.vpak"));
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

fn load_from_disk() -> Option<(PathBuf, ParsedTerrainPbr)> {
    for path in candidate_paths() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match parse(&bytes) {
            Ok(parsed) => return Some((path, parsed)),
            Err(err) => {
                bevy::log::warn!(
                    "Ignoring invalid terrain PBR pack at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    None
}

// The standard TPBR file is shared by every map. Append the local layers in
// memory before the optional software expansion, without changing that ABI.
// BC5 and BC7 both occupy exactly one byte per padded texel in a 4x4 block.
const RANGE_SIDE: u32 = 1024;
const RANGE_LAYERS: u32 = 8;
const RANGE_MAPS: [&[u8]; 3] = [
    include_bytes!("../../../../data/asset-studio/world/range-earth-color.ktx2"),
    include_bytes!("../../../../data/asset-studio/world/range-earth-normal.ktx2"),
    include_bytes!("../../../../data/asset-studio/world/range-earth-surface.ktx2"),
];

/// An explicit, per-process material preview. Validate the complete candidate
/// and base before opening a window. Store the resulting images rather than
/// paths so a concurrent artist edit cannot replace bytes after validation.
#[derive(Resource)]
pub struct MaterialPreview {
    pack: Option<(PathBuf, ParsedTerrainPbr)>,
    signature: String,
}

fn signature(data: &[u8]) -> String {
    sha256(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let read = || -> std::io::Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::other("expected a file"));
        }
        let mut bytes = Vec::new();
        file.take(max + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(std::io::Error::other("file too large"));
        }
        Ok(bytes)
    };
    read().map_err(|e| format!("{}: {e}", path.display()))
}

const MAP_NAMES: [&str; 3] = [
    "range-earth-color.ktx2",
    "range-earth-normal.ktx2",
    "range-earth-surface.ktx2",
];

fn checked_maps<'a>(manifest: &[u8], maps: [&'a [u8]; 3]) -> Result<[&'a [u8]; 3], String> {
    let report: serde_json::Value = serde_json::from_slice(manifest).map_err(|e| e.to_string())?;
    if report["schema"] != "earth-candidate/1"
        || report["outputs"].as_object().is_none_or(|o| o.len() != 3)
    {
        return Err("expected earth-candidate/1 with exactly three outputs".into());
    }
    for (name, bytes) in MAP_NAMES.into_iter().zip(maps) {
        if report["outputs"][name] != signature(bytes) {
            return Err(format!("candidate hash mismatch: {name}"));
        }
    }
    Ok(maps)
}

impl MaterialPreview {
    pub fn load(folder: &Path) -> Result<Self, String> {
        let manifest = limited(&folder.join("candidate.json"), 256 * 1024)?;
        // Fixed relative names only. Never follow filenames from the report.
        let [color, normal, surface] =
            MAP_NAMES.map(|name| limited(&folder.join(name), 16 * 1024 * 1024));
        let (color, normal, surface) = (color?, normal?, surface?);
        let maps = checked_maps(&manifest, [&color, &normal, &surface])?;
        let (path, mut pack) = load_from_disk().ok_or("no valid base terrain_pbr.vpak")?;
        append_maps(&mut pack, maps).ok_or("invalid or incompatible terrain arrays")?;
        Ok(Self {
            pack: Some((path, pack)),
            signature: signature(&manifest),
        })
    }
}

fn append_range_layers(pack: &mut ParsedTerrainPbr) -> Option<()> {
    append_maps(pack, RANGE_MAPS)
}

fn append_maps(pack: &mut ParsedTerrainPbr, maps: [&[u8]; 3]) -> Option<()> {
    if pack.tile_size != RANGE_SIDE {
        return None;
    }
    let decode = |index: usize, vk| {
        let bytes = maps[index];
        bc::valid_array(bytes, vk, RANGE_SIDE, RANGE_LAYERS)?;
        bc::decode_array(bytes, RANGE_LAYERS, vk == 146, vk != 141)
    };
    // Finish validating the entire set before changing any of the arrays.
    let extras = [decode(0, 146)?, decode(1, 141)?, decode(2, 145)?];
    let targets = [&mut pack.albedo_h, &mut pack.normal, &mut pack.rough_ao];
    for (dst, src) in targets.into_iter().zip(extras) {
        let original = dst.data.as_deref().expect("decoded TPBR");
        let extra = src.data.as_deref().expect("decoded range surface");
        let mut bytes = Vec::with_capacity(original.len() + extra.len());
        let (mut base, mut local) = (0, 0);
        for level in 0..dst.texture_descriptor.mip_level_count {
            let area = (RANGE_SIDE >> level).max(4).pow(2) as usize;
            let a = base + area * LAYER_COUNT as usize;
            let b = local + area * RANGE_LAYERS as usize;
            bytes.extend_from_slice(&original[base..a]);
            bytes.extend_from_slice(&extra[local..b]);
            (base, local) = (a, b);
        }
        dst.data = Some(bytes);
        dst.texture_descriptor.size.depth_or_array_layers += RANGE_LAYERS;
    }
    Some(())
}

fn upload_d2_array(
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
    let data = image.data.as_deref().expect("terrain PBR image bytes");
    let desc = TextureDescriptor {
        label: Some(label),
        size: image.texture_descriptor.size,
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
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    (tex, view)
}

fn synth_d2_array(
    device: &RenderDevice,
    queue: &RenderQueue,
    label: &'static str,
    format: TextureFormat,
    side: u32,
    layer_pixels: &[[u8; 4]],
) -> (Texture, TextureView) {
    let layers = layer_pixels.len() as u32;
    let mip_level_count = side.ilog2() + 1;
    let mut data = Vec::new();
    for level in 0..mip_level_count {
        let s = (side >> level).max(1) as usize;
        for px in layer_pixels {
            for _ in 0..(s * s) {
                data.extend_from_slice(px);
            }
        }
    }
    let desc = TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let tex = device.create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, &data);
    let view = tex.create_view(&TextureViewDescriptor {
        label: Some(label),
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    (tex, view)
}

impl TerrainPbrGpu {
    /// Load `assets/packs/terrain_pbr.vpak` if present and valid; otherwise synthesize
    /// clean 12-layer 16x16 + 2-layer 16x16 fallback `D2Array` textures (`loaded = false`).
    pub fn load(device: &RenderDevice, queue: &RenderQueue) -> Self {
        Self::with_preview(device, queue, None)
    }

    pub(super) fn with_preview(
        device: &RenderDevice,
        queue: &RenderQueue,
        preview: Option<ResMut<MaterialPreview>>,
    ) -> Self {
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("terrain pbr anisotropic repeat"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..default()
        });
        let mut preview_hash = None;
        let source = if let Some(mut pending) = preview {
            preview_hash = Some(pending.signature.clone());
            Some(
                pending
                    .pack
                    .take()
                    .expect("material preview consumed twice"),
            )
        } else {
            load_from_disk().map(|(path, mut parsed)| {
                if append_range_layers(&mut parsed).is_none() {
                    bevy::log::warn!(
                        "Local quarry materials unavailable, keeping the base TPBR layers"
                    );
                }
                (path, parsed)
            })
        };
        if let Some((path, parsed)) = source {
            bevy::log::info!(
                "Loaded terrain PBR pack {} ({}x{}, macro {}x{})",
                path.display(),
                parsed.tile_size,
                parsed.tile_size,
                parsed.macro_size,
                parsed.macro_size
            );
            let (albedo_h, albedo_h_view) =
                upload_d2_array(device, queue, "terrain pbr albedo_h", parsed.albedo_h);
            let (normal, normal_view) =
                upload_d2_array(device, queue, "terrain pbr normal", parsed.normal);
            let (rough_ao, rough_ao_view) =
                upload_d2_array(device, queue, "terrain pbr rough_ao", parsed.rough_ao);
            let (macro_tread, macro_tread_view) = upload_d2_array(
                device,
                queue,
                "terrain pbr macro_tread",
                parsed.macro_tread,
            );
            if let Some(hash)=preview_hash {
                println!("Loaded earth candidate {hash}");
            }
            return Self {
                _albedo_h: albedo_h,
                albedo_h_view,
                _normal: normal,
                normal_view,
                _rough_ao: rough_ao,
                rough_ao_view,
                _macro_tread: macro_tread,
                macro_tread_view,
                sampler,
                loaded: true,
            };
        }
        Self::fallback(device, queue, sampler)
    }

    fn fallback(device: &RenderDevice, queue: &RenderQueue, sampler: Sampler) -> Self {
        // Calibrated representative sRGB albedos + mid height (128) for the 12 terrain layers:
        // 0: steppe_loam, 1: meadow_turf, 2: forest_floor, 3: dry_sand,
        // 4: road_gravel, 5: weathered_road, 6: sedimentary_cliff, 7: quarry_basalt,
        // 8: wet_mud, 9: charred_ash, 10: concrete_rubble, 11: cooled_slag.
        const ALBEDO_H: [[u8; 4]; 12] = [
            [115, 92, 66, 128],
            [88, 114, 72, 128],
            [74, 62, 46, 128],
            [148, 126, 94, 128],
            [128, 114, 96, 128],
            [116, 114, 108, 128],
            [126, 120, 108, 128],
            [82, 86, 92, 128],
            [64, 52, 40, 128],
            [42, 40, 38, 128],
            [122, 116, 106, 128],
            [62, 58, 56, 128],
        ];
        const FLAT_NORMAL: [[u8; 4]; 12] = [[128, 128, 255, 255]; 12];
        const ROUGH_AO: [[u8; 4]; 12] = [
            [205, 235, 140, 255],
            [216, 230, 120, 255],
            [222, 224, 150, 255],
            [196, 240, 110, 255],
            [184, 232, 130, 255],
            [168, 236, 100, 255],
            [158, 228, 128, 255],
            [148, 224, 128, 255],
            [92, 210, 210, 255],
            [236, 200, 160, 255],
            [204, 216, 140, 255],
            [110, 216, 128, 255],
        ];
        // Layer 0: neutral macro (tint=0.5, luma=0.5, rough_offset=0.5, A=1.0).
        // Layer 1: neutral tread (normal_xy=0.5, height=0.5, rough_delta=0.5).
        const MACRO_TREAD: [[u8; 4]; 2] = [[128, 128, 128, 255], [128, 128, 128, 128]];
        let (albedo_h, albedo_h_view) = synth_d2_array(
            device,
            queue,
            "terrain pbr albedo_h fallback",
            TextureFormat::Rgba8UnormSrgb,
            16,
            &ALBEDO_H,
        );
        let (normal, normal_view) = synth_d2_array(
            device,
            queue,
            "terrain pbr normal fallback",
            TextureFormat::Rgba8Unorm,
            16,
            &FLAT_NORMAL,
        );
        let (rough_ao, rough_ao_view) = synth_d2_array(
            device,
            queue,
            "terrain pbr rough_ao fallback",
            TextureFormat::Rgba8Unorm,
            16,
            &ROUGH_AO,
        );
        let (macro_tread, macro_tread_view) = synth_d2_array(
            device,
            queue,
            "terrain pbr macro_tread fallback",
            TextureFormat::Rgba8Unorm,
            16,
            &MACRO_TREAD,
        );
        Self {
            _albedo_h: albedo_h,
            albedo_h_view,
            _normal: normal,
            normal_view,
            _rough_ao: rough_ao,
            rough_ao_view,
            _macro_tread: macro_tread,
            macro_tread_view,
            sampler,
            loaded: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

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

    fn synth_ktx2(vk: u32, side: u32, layers: u32, block: [u8; 16]) -> Vec<u8> {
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
            vk, 1, side, side, 0, layers, 1, count, 2, dfd_off, dfd_len, 0, 0, 0, 0, 0, 0,
        ];
        for w in hdr {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let mut frames = Vec::with_capacity(count as usize);
        for level in (0..count as usize).rev() {
            let s = (side as usize >> level).max(4);
            let nblocks = layers as usize * (s / 4) * (s / 4);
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

    fn build_tpbr(tile_size: u32, macro_size: u32) -> Vec<u8> {
        let mut mode6 = [0u8; 16];
        mode6[0] = 0x40; // Mode 6 with zero endpoints/alpha/P-bits
        let mut bc5 = [128u8; 16];
        bc5[2..8].fill(0);
        bc5[10..16].fill(0);

        let k_albedo = synth_ktx2(146, tile_size, 12, mode6);
        let k_normal = synth_ktx2(141, tile_size, 12, bc5);
        let k_rough = synth_ktx2(145, tile_size, 12, mode6);
        let k_macro = synth_ktx2(145, macro_size, 2, mode6);

        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&VERSION.to_le_bytes());
        blob.extend_from_slice(&LAYER_COUNT.to_le_bytes());
        blob.extend_from_slice(&tile_size.to_le_bytes());
        blob.extend_from_slice(&macro_size.to_le_bytes());
        blob.extend_from_slice(&0u32.to_le_bytes());
        blob.extend_from_slice(&(k_albedo.len() as u32).to_le_bytes());
        blob.extend_from_slice(&(k_normal.len() as u32).to_le_bytes());
        blob.extend_from_slice(&(k_rough.len() as u32).to_le_bytes());
        blob.extend_from_slice(&(k_macro.len() as u32).to_le_bytes());
        blob.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(blob.len(), HEADER_BYTES);
        blob.extend_from_slice(&k_albedo);
        blob.extend_from_slice(&k_normal);
        blob.extend_from_slice(&k_rough);
        blob.extend_from_slice(&k_macro);
        let digest = sha256(&blob);
        blob.extend_from_slice(&digest);
        blob
    }

    #[test]
    fn preview_matches_fixed_map_names_and_exact_bytes() {
        let values: [&[u8]; 3] = [b"red", b"normal", b"single source"];
        let mut report = serde_json::json!({"schema":"earth-candidate/1","outputs":{}});
        for (name, bytes) in MAP_NAMES.into_iter().zip(values) {
            report["outputs"][name] = signature(bytes).into();
        }
        let bytes = serde_json::to_vec(&report).unwrap();
        assert_eq!(checked_maps(&bytes, values).unwrap(), values);
        let mut changed = values;
        changed.swap(1, 2);
        assert!(checked_maps(&bytes, changed).is_err());
        assert!(checked_maps(b"{}", values).is_err());
        report["outputs"]["unexpected"] = signature(b"other").into();
        assert!(checked_maps(&serde_json::to_vec(&report).unwrap(), values).is_err());
    }

    #[test]
    fn local_layers_preserve_base_and_mip_order() {
        let mut small = parse(&build_tpbr(16, 16)).unwrap();
        assert_eq!(append_range_layers(&mut small), None);
        assert_eq!(small.albedo_h.texture_descriptor.size.depth_or_array_layers, LAYER_COUNT);
        let mut pack = parse(&build_tpbr(RANGE_SIDE, 16)).unwrap();
        let base = pack.albedo_h.data.clone().unwrap();
        let mut wrong = RANGE_MAPS;
        wrong[2] = RANGE_MAPS[0];
        assert_eq!(append_maps(&mut pack, wrong), None);
        assert!(pack.albedo_h.data.as_deref() == Some(base.as_slice()));
        assert_eq!(
            pack.normal.texture_descriptor.size.depth_or_array_layers,
            LAYER_COUNT
        );
        let local = bc::decode_array(RANGE_MAPS[0], RANGE_LAYERS, true, true)
            .unwrap().data.unwrap();
        append_range_layers(&mut pack).expect("all 3 local arrays must be present");
        let merged = pack.albedo_h.data.as_deref().unwrap();
        let (mut a, mut b) = (0, 0);
        for level in 0..=RANGE_SIDE.ilog2() {
            let area = (RANGE_SIDE >> level).max(4).pow(2) as usize;
            let (n, m) = (area * LAYER_COUNT as usize, area * RANGE_LAYERS as usize);
            assert_eq!(merged[a+b..a+b+n], base[a..a+n]);
            assert_eq!(merged[a+b+n..a+b+n+m], local[b..b+m]);
            a += n;
            b += m;
        }
        assert_eq!(merged.len(), a+b);
        for map in [&pack.albedo_h, &pack.normal, &pack.rough_ao] {
            assert_eq!(map.texture_descriptor.size.depth_or_array_layers, LAYER_COUNT + RANGE_LAYERS);
        }
        assert_eq!(pack.macro_tread.texture_descriptor.size.depth_or_array_layers, 2);
    }

    #[test]
    fn gravel_patch_keys_and_weights_match_across_the_diagonal_and_axis_edges() {
        const DRAW: &str = include_str!("../gas_draw.wgsl");
        // Check both the patch identities and the relief weighting. Matching
        // colours alone can hide a discontinuity in a coincident light.
        fn patches(
            cell: [i32; 2],
            f: [f32; 2],
            upper: bool,
        ) -> std::collections::BTreeMap<[i32; 2], f32> {
            let [x, y] = cell;
            let [u, v] = f;
            let (corner, bary) = if upper {
                ([x + 1, y + 1], [u + v - 1., 1. - v, 1. - u])
            } else {
                ([x, y], [1. - u - v, u, v])
            };
            let mut out = std::collections::BTreeMap::new();
            for (k, b) in [corner, [x + 1, y], [x, y + 1]].into_iter().zip(bary) {
                assert!(b >= 0.);
                let height = ((k[0] * 43 + k[1] * 17).rem_euclid(16)) as f32 / 16.;
                if b > 0. {
                    out.insert(k, b * b * (0.55 + height));
                }
            }
            let total: f32 = out.values().sum();
            assert!(total >= 0.18);
            for weight in out.values_mut() {
                *weight /= total;
            }
            out
        }
        for i in 0..=32 {
            let f = i as f32 / 32.;
            let q = [-3, 7];
            assert_eq!(
                patches(q, [f, 1. - f], false),
                patches(q, [f, 1. - f], true)
            );
            assert_eq!(patches(q, [1., f], true), patches([-2, 7], [0., f], false));
            assert_eq!(patches(q, [f, 1.], true), patches([-3, 8], [f, 0.], false));
        }
        assert!(DRAW.contains("turn*uv+shift,turn*dx,turn*dy"));
        assert!(DRAW.contains("(transpose(turn)*(chip.normal_xy*tangent))*tangent"));
        assert!(DRAW.contains("vec3(-g,vec2(1.)-f.yx)"));
        assert!(DRAW.contains("let z=base*base*(.55+vec3(a.height,b.height,c.height))"));
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn tpbr_v1_roundtrip_and_corruption_rejection() {
        let blob = build_tpbr(16, 16);
        let parsed = parse(&blob).expect("valid TPBR v1");
        assert_eq!(parsed.tile_size, 16);
        assert_eq!(parsed.macro_size, 16);
        assert_eq!(parsed.albedo_h.texture_descriptor.size.depth_or_array_layers, 12);
        assert_eq!(parsed.normal.texture_descriptor.size.depth_or_array_layers, 12);
        assert_eq!(parsed.rough_ao.texture_descriptor.size.depth_or_array_layers, 12);
        assert_eq!(parsed.macro_tread.texture_descriptor.size.depth_or_array_layers, 2);

        // Corrupt a payload byte -> SHA-256 failure.
        let mut bad_sha = blob.clone();
        bad_sha[HEADER_BYTES + 8] ^= 0x01;
        assert_eq!(parse(&bad_sha).err(), Some(ParseError::BadSha256));

        // Corrupt magic.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(parse(&bad_magic).err(), Some(ParseError::BadMagic));

        // Truncated trailer.
        assert_eq!(
            parse(&blob[..blob.len() - 1]).err(),
            Some(ParseError::LengthMismatch)
        );
    }
}
