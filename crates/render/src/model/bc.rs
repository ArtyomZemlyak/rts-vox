//! VXM2 v2 has a fixed layout. Check the index and frame sizes before
//! handing any bytes to Bevy's KTX2 reader. Only opaque BC7 mode 6 is legal.
#[path = "bc/frame.rs"]
mod frame;
use bevy::{
    asset::RenderAssetUsages,
    image::{ktx2_buffer_to_image, CompressedImageFormats},
    prelude::Image,
    render::render_resource::TextureFormat,
};

pub fn valid(bytes: &[u8], vk: u32, side: u32) -> Option<()> {
    if !matches!(vk, 141 | 145 | 146) || !side.is_power_of_two() || !(4..=4096).contains(&side) {
        return None;
    }
    let count = side.ilog2() + 1;
    let dfd = 80 + 24 * count;
    let len = if vk == 141 { 60 } else { 44 };
    let expected = [
        vk, 1, side, side, 0, 0, 1, count, 2, dfd, len, 0, 0, 0, 0, 0, 0,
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
    for level in (0..count).rev() {
        let start = 80 + 24 * level as usize;
        let mut fields = bytes
            .get(start..start + 24)?
            .chunks_exact(8)
            .map(|w| usize::try_from(u64::from_le_bytes(w.try_into().unwrap())).ok());
        let offset = fields.next()??;
        let size = fields.next()??;
        let raw = fields.next()??;
        if offset != at || raw != (side as usize >> level).max(4).pow(2) {
            return None;
        }
        at = at.checked_add(size)?;
        let frame = bytes.get(offset..at)?;
        if frame.get(..4)? != b"\x28\xb5\x2f\xfd" || frame[4..].is_empty() {
            return None;
        }
        // Dictionary-free zstd with checksum and explicit content size.
        let descriptor = frame[4];
        if descriptor & 31 != 4 {
            return None;
        }
        let single = descriptor & 32 != 0;
        let n = match descriptor >> 6 {
            0 if single => 1,
            1 => 2,
            2 => 4,
            _ => return None,
        };
        let pos = if single { 5 } else { 6 };
        if !single && frame.get(5)? >> 3 > 14 {
            return None;
        }
        let mut declared = [0; 4];
        declared[..n].copy_from_slice(frame.get(pos..pos + n)?);
        if u32::from_le_bytes(declared) as usize + if n == 2 { 256 } else { 0 } != raw
            || !frame::fits(frame.get(pos + n..)?, raw)
        {
            return None;
        }
    }
    (at == bytes.len()).then_some(())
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
    if data.len() != expected {
        return None;
    }
    let normal = image.texture_descriptor.format == TextureFormat::Bc5RgUnorm;
    if data.chunks_exact(16).any(|b| {
        if normal {
            !normal_block(b)
        } else {
            b[0] & 127 != 64 || b[6] & 254 != 254 || b[7] != 255 || b[8] & 1 == 0
        }
    }) {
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
    std::array::from_fn(|c| {
        let pair = bits >> (7 + 14 * c);
        let a = (pair as u32 & 127) * 2 + 1;
        let b = ((pair >> 7) as u32 & 127) * 2 + 1;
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
    let mut blocks = src.chunks_exact(16);
    let mut rgba = Vec::new();
    for level in 0..image.texture_descriptor.mip_level_count {
        let side = (image.width() as usize >> level).max(1);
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
    image.data = Some(rgba);
    image.texture_descriptor.format = format;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "foundry")]
    use crate::model::polygon::pbr_mesh;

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

    #[cfg(feature = "foundry")]
    #[test]
    fn v2_validates_mips_and_expands_without_bc() {
        let mut bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/asset-studio/foundry/EclipseT1/model.vxm"
        ))
        .unwrap();
        assert_eq!(bytes[4], 2);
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
