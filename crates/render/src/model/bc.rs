//! VXM2 v2 and TPBR KTX2 validation, decoding, and software BC5/BC7 Mode-6 fallback.
//! Check the index and frame sizes before handing any bytes to Bevy's KTX2 reader.
#[path = "bc/frame.rs"]
mod frame;
use bevy::{
    asset::RenderAssetUsages,
    image::{ktx2_buffer_to_image, CompressedImageFormats},
    prelude::Image,
    render::render_resource::TextureFormat,
};

fn valid_inner(bytes: &[u8], vk: u32, side: u32, header_layers: u32, strict_v2: bool) -> Option<()> {
    let layers = header_layers.max(1);
    if !matches!(vk, 141 | 145 | 146)
        || !side.is_power_of_two()
        || !(4..=4096).contains(&side)
        || !(1..=64).contains(&layers)
    {
        return None;
    }
    let count = side.ilog2() + 1;
    let dfd = 80 + 24 * count;
    let len = if vk == 141 { 60 } else { 44 };
    let expected = [
        vk,
        1,
        side,
        side,
        0,
        header_layers,
        1,
        count,
        2,
        dfd,
        len,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    if bytes.get(..12)? != b"\xabKTX 20\xbb\r\n\x1a\n"
        || !bytes
            .get(12..80)?
            .chunks_exact(4)
            .eq(expected.iter().map(|n| n.to_le_bytes()))
    {
        return None;
    }
    // Fixed Khronos basic DFD, including transfer function and both BC5 channels.
    let mut descriptor = [0u8; 60];
    descriptor[0] = len as u8;
    descriptor[8] = 2;
    descriptor[10] = len as u8 - 4;
    descriptor[12..17].copy_from_slice(&[
        if vk == 141 { 132 } else { 134 },
        1,
        if vk == 146 { 2 } else { 1 },
        0,
        3,
    ]);
    descriptor[17] = 3;
    descriptor[20] = 16;
    descriptor[30] = if vk == 141 { 63 } else { 127 };
    descriptor[40..44].fill(255);
    if vk == 141 {
        descriptor[44..48].copy_from_slice(&[64, 0, 63, 1]);
        descriptor[56..].fill(255);
    }
    let mut at = (dfd + len) as usize;
    if bytes.get(dfd as usize..at)? != &descriptor[..len as usize] {
        return None;
    }
    let max_window = if strict_v2 { 14 } else { 15 };
    for level in (0..count).rev() {
        let start = 80 + 24 * level as usize;
        let mut fields = bytes
            .get(start..start + 24)?
            .chunks_exact(8)
            .map(|w| usize::try_from(u64::from_le_bytes(w.try_into().unwrap())).ok());
        let offset = fields.next()??;
        let size = fields.next()??;
        let raw = fields.next()??;
        let mip_expected = (layers as usize).checked_mul((side as usize >> level).max(4).pow(2))?;
        if offset != at || raw != mip_expected {
            return None;
        }
        at = at.checked_add(size)?;
        let frame = bytes.get(offset..at)?;
        if frame.get(..4)? != b"\x28\xb5\x2f\xfd" || frame[4..].is_empty() {
            return None;
        }
        // Dictionary-free zstd with optional/required checksum and bounded window.
        let descriptor = frame[4];
        if strict_v2 {
            if descriptor & 31 != 4 {
                return None;
            }
        } else if descriptor & 27 != 0 {
            return None;
        }
        let has_checksum = descriptor & 4 != 0;
        let single = descriptor & 32 != 0;
        let fcs_flag = descriptor >> 6;
        let n = match fcs_flag {
            0 if single => 1,
            0 if !strict_v2 => 0,
            1 => 2,
            2 => 4,
            _ => return None,
        };
        let pos = if single { 5 } else { 6 };
        if !single && frame.get(5)? >> 3 > max_window {
            return None;
        }
        if n > 0 {
            let mut declared = [0; 4];
            declared[..n].copy_from_slice(frame.get(pos..pos + n)?);
            if u32::from_le_bytes(declared) as usize + if n == 2 { 256 } else { 0 } != raw {
                return None;
            }
        }
        let trailer = if has_checksum { 4 } else { 0 };
        if !frame::fits_with_trailer(frame.get(pos + n..)?, raw, trailer) {
            return None;
        }
    }
    (at == bytes.len()).then_some(())
}

pub fn valid(bytes: &[u8], vk: u32, side: u32) -> Option<()> {
    valid_inner(bytes, vk, side, 0, true)
}

/// Validate a KTX2 2D texture array (`layerCount in 1..=64`, full mip chain, Zstd).
pub fn valid_array(bytes: &[u8], vk: u32, side: u32, layers: u32) -> Option<()> {
    if !(1..=64).contains(&layers) {
        return None;
    }
    valid_inner(bytes, vk, side, layers, false)
}

/// Check that a 16-byte BC7 block uses Mode 6 (7-bit RGBA + per-endpoint P-bits).
#[inline]
pub fn valid_rgba(block: &[u8]) -> bool {
    block.len() == 16 && (block[0] & 0x7f) == 0x40
}

fn validate_blocks(data: &[u8], format: TextureFormat, allow_alpha: bool) -> bool {
    let normal = format == TextureFormat::Bc5RgUnorm;
    !data.chunks_exact(16).any(|b| {
        if normal {
            !normal_block(b)
        } else if allow_alpha {
            !valid_rgba(b)
        } else {
            b[0] & 127 != 64 || b[6] & 254 != 254 || b[7] != 255 || b[8] & 1 == 0
        }
    })
}

pub fn decode(bytes: &[u8], srgb: bool) -> Option<Image> {
    // Also protect callers which did not enter via the model parser.
    let vk = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let side = u32::from_le_bytes(bytes.get(20..24)?.try_into().ok()?);
    valid(bytes, vk, side)?;
    let mut image = ktx2_buffer_to_image(bytes, CompressedImageFormats::BC, srgb).ok()?;
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
    image.sampler = crate::tex::tile_sampler();
    let data = image.data.as_ref()?;
    let side = image.width() as usize;
    let expected: usize = (0..image.texture_descriptor.mip_level_count)
        .map(|i| (side >> i).max(4).pow(2))
        .sum();
    if data.len() != expected || !validate_blocks(data, image.texture_descriptor.format, false) {
        return None;
    }
    Some(image)
}

/// Validate and decode a KTX2 2D texture array (`layerCount in 1..=64`), optionally
/// permitting variable 7-bit Mode-6 alpha and arbitrary Mode-6 P-bits.
pub fn decode_array(bytes: &[u8], layers: u32, srgb: bool, allow_alpha: bool) -> Option<Image> {
    let vk = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let side = u32::from_le_bytes(bytes.get(20..24)?.try_into().ok()?);
    valid_array(bytes, vk, side, layers)?;
    let mut image = ktx2_buffer_to_image(bytes, CompressedImageFormats::BC, srgb).ok()?;
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
    image.sampler = crate::tex::tile_sampler();
    if image.texture_descriptor.size.depth_or_array_layers != layers {
        return None;
    }
    let data = image.data.as_ref()?;
    let side = image.width() as usize;
    let expected: usize = (0..image.texture_descriptor.mip_level_count)
        .map(|i| layers as usize * (side >> i).max(4).pow(2))
        .sum();
    if data.len() != expected || !validate_blocks(data, image.texture_descriptor.format, allow_alpha)
    {
        return None;
    }
    Some(image)
}

/// Validate and decode a single 2D KTX2 map (`layerCount == 0` or `1`, full mip chain,
/// Zstd with optional checksum) enforcing exact Vulkan format, resolution, and BC5/BC7 Mode-6
/// block validity.
pub fn decode_2d(
    bytes: &[u8],
    expected_vk: u32,
    expected_side: u32,
    srgb: bool,
    allow_alpha: bool,
) -> Option<Image> {
    if bytes.len() < 80 {
        return None;
    }
    let vk = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let side = u32::from_le_bytes(bytes.get(20..24)?.try_into().ok()?);
    let header_layers = u32::from_le_bytes(bytes.get(32..36)?.try_into().ok()?);
    if vk != expected_vk || side != expected_side || header_layers > 1 {
        return None;
    }
    valid_inner(bytes, expected_vk, expected_side, header_layers, false)?;
    let expected_format = match expected_vk {
        141 => TextureFormat::Bc5RgUnorm,
        145 => TextureFormat::Bc7RgbaUnorm,
        146 => TextureFormat::Bc7RgbaUnormSrgb,
        _ => return None,
    };
    let mut image = ktx2_buffer_to_image(bytes, CompressedImageFormats::BC, srgb).ok()?;
    if image.texture_descriptor.format != expected_format
        || image.width() != expected_side
        || image.height() != expected_side
    {
        return None;
    }
    image.texture_descriptor.size.depth_or_array_layers = 1;
    image.texture_view_descriptor = None;
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
    image.sampler = crate::tex::tile_sampler();
    let data = image.data.as_ref()?;
    let side_usize = expected_side as usize;
    let expected: usize = (0..image.texture_descriptor.mip_level_count)
        .map(|i| (side_usize >> i).max(4).pow(2))
        .sum();
    if data.len() != expected || !validate_blocks(data, image.texture_descriptor.format, allow_alpha)
    {
        return None;
    }
    Some(image)
}

fn color(bits: u128, i: usize) -> [u8; 4] {
    const W: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
    let index = if i == 0 {
        (bits >> 65) & 7
    } else {
        (bits >> (64 + 4 * i)) & 15
    };
    let w = W[index as usize];
    let p0 = ((bits >> 63) & 1) as u32;
    let p1 = ((bits >> 64) & 1) as u32;
    std::array::from_fn(|c| {
        let pair = bits >> (7 + 14 * c);
        let a = ((pair as u32 & 127) << 1) | p0;
        let b = (((pair >> 7) as u32 & 127) << 1) | p1;
        ((a * (64 - w) + b * w + 32) >> 6) as u8
    })
}

fn normal_block(b: &[u8]) -> bool {
    // All interpolants lie between endpoints, except selectors 6 and 7
    // of six-value blocks. Reject those two extrema: even the nearest
    // quantised centre of the other channel lies outside the unit disc.
    let bound = |v: &[u8]| {
        if v[0] <= v[1] {
            let selectors = u64::from_le_bytes(v[..8].try_into().unwrap()) >> 16;
            if selectors != 0 && (0..16).any(|i| (selectors >> (3 * i)) & 7 >= 6) {
                return 65536;
            }
        }
        let x = (2 * i32::from(v[0]) - 255)
            .abs()
            .max((2 * i32::from(v[1]) - 255).abs());
        x * x
    };
    bound(b) + bound(&b[8..]) <= 255 * 255
}

fn normal(bits: u128, i: usize) -> [u8; 4] {
    let channel = |v: u128| {
        let a = v as u32 & 255;
        let b = (v >> 8) as u32 & 255;
        match (v >> (16 + 3 * i)) as u32 & 7 {
            0 => a,
            1 => b,
            6 if a <= b => 0,
            7 if a <= b => 255,
            k if a <= b => ((6 - k) * a + (k - 1) * b + 2) / 5,
            k => ((8 - k) * a + (k - 1) * b + 3) / 7,
        }
    };
    let (x, y) = (channel(bits), channel(bits >> 64));
    let z = (127.5_f32.powi(2) - (x as f32 - 127.5).powi(2) - (y as f32 - 127.5).powi(2))
        .max(0.)
        .sqrt();
    [x as u8, y as u8, (127.5 + z).round() as u8, 255]
}

/// Expand the same mip chain on adapters without TEXTURE_COMPRESSION_BC.
/// The final 2x2 and 1x1 levels still consume one full block in KTX2.
/// Preserves KTX2 `MipMajor` ordering across `depth_or_array_layers`.
pub fn expand(image: &mut Image) {
    let (format, pixel): (_, fn(u128, usize) -> [u8; 4]) = match image.texture_descriptor.format {
        TextureFormat::Bc5RgUnorm => (TextureFormat::Rgba8Unorm, normal),
        TextureFormat::Bc7RgbaUnorm => (TextureFormat::Rgba8Unorm, color),
        TextureFormat::Bc7RgbaUnormSrgb => (TextureFormat::Rgba8UnormSrgb, color),
        _ => return,
    };
    let Some(src) = image.data.as_ref() else {
        return;
    };
    let layers = image.texture_descriptor.size.depth_or_array_layers.max(1) as usize;
    let mut blocks = src.chunks_exact(16);
    let mut rgba = Vec::new();
    for level in 0..image.texture_descriptor.mip_level_count {
        let side = (image.width() as usize >> level).max(1);
        for _layer in 0..layers {
            let base = rgba.len();
            rgba.resize(base + 4 * side * side, 0);
            for y in (0..side).step_by(4) {
                for x in (0..side).step_by(4) {
                    let Some(block) = blocks.next() else {
                        return;
                    };
                    let Ok(bytes) = block.try_into() else {
                        return;
                    };
                    let bits = u128::from_le_bytes(bytes);
                    for j in 0..side.min(4) {
                        for i in 0..side.min(4) {
                            let at = base + 4 * ((y + j) * side + x + i);
                            rgba[at..at + 4].copy_from_slice(&pixel(bits, j * 4 + i));
                        }
                    }
                }
            }
        }
    }
    image.data = Some(rgba);
    image.texture_descriptor.format = format;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "foundry")]
    use crate::model::polygon::pbr_mesh;

    /// Pack a valid BC7 Mode 6 block with arbitrary 7-bit endpoints and P-bits.
    fn pack_mode6_block(e0: [u8; 4], e1: [u8; 4], p0: u8, p1: u8, idx: [u8; 16]) -> [u8; 16] {
        let mut bits: u128 = 0x40; // Mode 6
        for c in 0..4 {
            bits |= (u128::from(e0[c] & 127)) << (7 + 14 * c);
            bits |= (u128::from(e1[c] & 127)) << (14 + 14 * c);
        }
        bits |= (u128::from(p0 & 1)) << 63;
        bits |= (u128::from(p1 & 1)) << 64;
        bits |= (u128::from(idx[0] & 7)) << 65;
        for (i, &k) in idx.iter().enumerate().skip(1) {
            bits |= (u128::from(k & 15)) << (64 + 4 * i);
        }
        bits.to_le_bytes()
    }

    /// Encode raw bytes as a valid dictionary-free Zstd frame (Raw blocks, no checksum).
    fn zstd_raw_frame(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 32);
        out.extend_from_slice(b"\x28\xb5\x2f\xfd");
        // Single-segment (bit 5 = 32), 4-byte FCS (bits 7..6 = 2 -> 0x80), no checksum.
        out.push(0x80 | 0x20);
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        let mut pos = 0;
        while pos < raw.len() {
            let chunk = (raw.len() - pos).min(128 * 1024);
            let last = u32::from(pos + chunk == raw.len());
            let hdr = ((chunk as u32) << 3) | last; // kind=0 (Raw)
            out.push((hdr & 0xff) as u8);
            out.push(((hdr >> 8) & 0xff) as u8);
            out.push(((hdr >> 16) & 0xff) as u8);
            out.extend_from_slice(&raw[pos..pos + chunk]);
            pos += chunk;
        }
        out
    }

    /// Build a valid KTX2 D2Array (or single 2D if layers == 0) from per-mip payloads.
    fn build_ktx2_array(vk: u32, side: u32, layers: u32, mips: &[Vec<u8>]) -> Vec<u8> {
        let count = side.ilog2() + 1;
        assert_eq!(mips.len(), count as usize);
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
            frames.push((level, zstd_raw_frame(&mips[level]), mips[level].len()));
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

    #[test]
    fn six_value_and_out_of_disc_blocks() {
        let mut b = [128u8; 16];
        b[2..8].fill(0);
        b[10..].fill(0);
        assert!(normal_block(&b));
        for code in [6, 7] {
            b[2] = code;
            assert_eq!(
                normal(u128::from_le_bytes(b), 0)[0],
                if code == 6 { 0 } else { 255 }
            );
            assert!(!normal_block(&b));
        }
        assert!(!normal_block(&[255; 16]));
        assert!(valid(&[], 141, 0).is_none());
    }

    #[test]
    fn mode6_rgba_pbits_and_12_layer_d2array_roundtrip_and_rejection() {
        let layers = 12u32;
        let side = 16u32;
        let count = side.ilog2() + 1;
        // Build 12 distinct Mode-6 RGBA blocks with variable alpha and P0=0, P1=1.
        let mut mips = Vec::new();
        for level in 0..count {
            let s = (side >> level).max(4);
            let blocks_per_layer = ((s / 4) * (s / 4)) as usize;
            let mut buf = Vec::with_capacity(layers as usize * blocks_per_layer * 16);
            for layer in 0..layers {
                let e0 = [(layer * 8) as u8, 20, 40, (layer * 10) as u8];
                let e1 = [100, 110, 120, (layer * 10 + 15) as u8];
                let mut idx = [0u8; 16];
                idx[1] = 15; // endpoint 1 exact
                idx[2] = 7; // midpoint-ish
                let blk = pack_mode6_block(e0, e1, 0, 1, idx);
                assert!(valid_rgba(&blk));
                for _ in 0..blocks_per_layer {
                    buf.extend_from_slice(&blk);
                }
            }
            mips.push(buf);
        }
        let ktx = build_ktx2_array(146, side, layers, &mips);
        assert!(valid_array(&ktx, 146, side, layers).is_some());
        // Single-layer validator must reject array textures!
        assert!(valid(&ktx, 146, side).is_none());
        // Wrong layer count must fail!
        assert!(valid_array(&ktx, 146, side, 11).is_none());
        assert!(valid_array(&ktx, 146, side, 0).is_none());
        assert!(valid_array(&ktx, 146, side, 65).is_none());
        // Opaque-only decode_array must reject variable-alpha Mode 6!
        assert!(decode_array(&ktx, layers, true, false).is_none());

        // RGBA Mode-6 decode_array succeeds and expands accurately with P-bits!
        let mut image = decode_array(&ktx, layers, true, true).unwrap();
        assert_eq!(image.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
        assert_eq!(image.texture_descriptor.size.depth_or_array_layers, layers);
        expand(&mut image);
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        let data = image.data.as_ref().unwrap();
        let expected_rgba: usize = (0..count)
            .map(|lvl| {
                let s = (side as usize >> lvl).max(1);
                layers as usize * 4 * s * s
            })
            .sum();
        assert_eq!(data.len(), expected_rgba);
        // Verify pixel 0 (index 0 -> e0*2 + p0=0) and pixel 1 (index 15 -> e1*2 + p1=1) on every layer of mip 0.
        for layer in 0..layers as usize {
            let base = layer * 4 * (side as usize) * (side as usize);
            assert_eq!(
                &data[base..base + 4],
                &[(layer as u8) * 16, 40, 80, (layer as u8) * 20]
            );
            assert_eq!(
                &data[base + 4..base + 8],
                &[201, 221, 241, (layer as u8) * 20 + 31]
            );
        }

        // Bad BC7 mode (Mode 5: bit 5 set, bit 6 clear) must be rejected!
        let mut bad_mips = mips.clone();
        bad_mips[0][0] = 0x20; // Mode 5 instead of Mode 6
        assert!(!valid_rgba(&bad_mips[0][..16]));
        let bad_mode_ktx = build_ktx2_array(146, side, layers, &bad_mips);
        assert!(decode_array(&bad_mode_ktx, layers, true, true).is_none());

        // Corrupted uncompressed length in level index must be rejected!
        let mut corrupt_len = ktx.clone();
        corrupt_len[80 + 16] ^= 1;
        assert!(valid_array(&corrupt_len, 146, side, layers).is_none());
        assert!(decode_array(&corrupt_len, layers, true, true).is_none());

        // Trailing garbage byte must be rejected!
        let mut trailing = ktx.clone();
        trailing.push(0);
        assert!(valid_array(&trailing, 146, side, layers).is_none());
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn v2_validates_mips_and_expands_without_bc() {
        let mut bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/asset-studio/foundry/EclipseT1/model.vxm"
        ))
        .unwrap();
        assert!(matches!(bytes[4], 2 | 3));
        let pack = pbr_mesh::parse(&bytes, 0).unwrap();
        let tex = pack.pbr_textures().unwrap();
        let mut total = 0;
        for (src, format) in [
            (&*tex.albedo, TextureFormat::Bc7RgbaUnormSrgb),
            (tex.normal.as_deref().unwrap(), TextureFormat::Bc5RgUnorm),
            (tex.orm.as_deref().unwrap(), TextureFormat::Bc7RgbaUnorm),
            (
                tex.burned_orm.as_deref().unwrap(),
                TextureFormat::Bc7RgbaUnorm,
            ),
        ] {
            let mut image = decode(src, format.is_srgb()).unwrap();
            assert_eq!(image.texture_descriptor.format, format);
            let side = image.width() as usize;
            total += image.data.as_ref().unwrap().len();
            expand(&mut image);
            assert_eq!(
                image.texture_descriptor.format,
                if format.is_srgb() {
                    TextureFormat::Rgba8UnormSrgb
                } else {
                    TextureFormat::Rgba8Unorm
                }
            );
            let data = image.data.unwrap();
            assert_eq!(data.len(), 4 * ((4 * side * side - 1) / 3));
            assert!(data.chunks_exact(4).all(|p| p[3] == 255));
            if format == TextureFormat::Bc5RgUnorm {
                assert!(data.chunks_exact(4).all(|p| {
                    let x = i32::from(p[0]) * 2 - 255;
                    let y = i32::from(p[1]) * 2 - 255;
                    x * x + y * y <= 255 * 255 && p[2] >= 128
                }));
            }
        }
        assert_eq!(total, 3 * 22_369_648 + 5_592_432);
        let ktx = bytes.windows(4).position(|w| w == b"\xabKTX").unwrap();
        for pos in [12, 20, 40, 44, 80, 88, 96, 392 + 12, 392 + 30] {
            bytes[ktx + pos] ^= 1;
            assert!(pbr_mesh::parse(&bytes, 0).is_none());
            bytes[ktx + pos] ^= 1;
        }
    }
}
