//! Lossless QOI (Quite OK Image) decoder and mipmap pyramid builder for VXM2 PBR textures.
//!
//! Zero external dependencies: keeps `crates/render` pinned deps unchanged while
//! compressing embedded 2K albedo/normal/ORM/emissive maps 3-6x smaller than raw RGBA.
use crate::look;

pub const MAX_DIM: u32 = 4096;
const QOI_MAGIC: &[u8; 4] = b"qoif";
const QOI_END: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QoiImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MipMode {
    /// sRGB color channels (albedo, emissive): box-filtered in linear light, encoded back to sRGB.
    SrgbColor,
    /// Linear data channels (ORM: R=AO, G=Roughness, B=Metallic): direct box filter.
    LinearData,
    /// Tangent-space normal map in [0..255]: averaged in [-1, 1] and renormalized per mip.
    NormalMap,
}

/// Fast header validation without decoding pixels. Requires square power-of-two dimensions.
pub fn validate_header(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 14 + 8 || bytes.get(..4) != Some(QOI_MAGIC.as_slice()) {
        return None;
    }
    let width = u32::from_be_bytes(bytes[4..8].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    let channels = bytes[12];
    let colorspace = bytes[13];
    if width < 16
        || width > MAX_DIM
        || width != height
        || !width.is_power_of_two()
        || !matches!(channels, 3 | 4)
        || colorspace > 1
    {
        return None;
    }
    Some((width, height))
}

/// Validate a complete QOI stream (header, opcodes, exact pixel count, and end
/// marker) without allocating an RGBA output buffer.
pub fn validate_stream(bytes: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = validate_header(bytes)?;
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let _out_len = pixel_count.checked_mul(4)?;
    let end_start = bytes.len().checked_sub(8)?;
    if bytes.get(end_start..)? != QOI_END {
        return None;
    }
    let stream = &bytes[14..end_start];
    let mut at = 0usize;
    let mut pixels = 0usize;
    while pixels < pixel_count {
        if at >= stream.len() {
            return None;
        }
        let b1 = stream[at];
        at += 1;
        if b1 == 0xFE {
            at = at.checked_add(3)?;
            if at > stream.len() {
                return None;
            }
            pixels += 1;
        } else if b1 == 0xFF {
            at = at.checked_add(4)?;
            if at > stream.len() {
                return None;
            }
            pixels += 1;
        } else {
            match b1 >> 6 {
                0 | 1 => {
                    pixels += 1;
                }
                2 => {
                    at = at.checked_add(1)?;
                    if at > stream.len() {
                        return None;
                    }
                    pixels += 1;
                }
                _ => {
                    let count = ((b1 & 0x3F) as usize) + 1;
                    pixels = pixels.checked_add(count)?;
                    if pixels > pixel_count {
                        return None;
                    }
                }
            }
        }
    }
    if pixels != pixel_count || at != stream.len() {
        return None;
    }
    Some((width, height))
}

/// Decode a QOI byte stream into tightly packed RGBA8 pixels.
pub fn decode(bytes: &[u8]) -> Option<QoiImage> {
    let (width, height) = validate_header(bytes)?;
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let out_len = pixel_count.checked_mul(4)?;
    let end_start = bytes.len().checked_sub(8)?;
    if bytes.get(end_start..)? != QOI_END {
        return None;
    }
    let stream = &bytes[14..end_start];

    let mut index = [[0u8; 4]; 64];
    let mut px = [0u8, 0u8, 0u8, 255u8];
    let mut rgba = Vec::with_capacity(out_len);
    let mut at = 0usize;
    let mut run = 0usize;

    for _ in 0..pixel_count {
        if run > 0 {
            run -= 1;
        } else if at < stream.len() {
            let b1 = stream[at];
            at += 1;
            if b1 == 0xFE {
                if at + 3 > stream.len() {
                    return None;
                }
                px[0] = stream[at];
                px[1] = stream[at + 1];
                px[2] = stream[at + 2];
                at += 3;
            } else if b1 == 0xFF {
                if at + 4 > stream.len() {
                    return None;
                }
                px = [stream[at], stream[at + 1], stream[at + 2], stream[at + 3]];
                at += 4;
            } else {
                match b1 >> 6 {
                    0 => {
                        px = index[(b1 & 0x3F) as usize];
                    }
                    1 => {
                        let dr = ((b1 >> 4) & 0x03).wrapping_sub(2);
                        let dg = ((b1 >> 2) & 0x03).wrapping_sub(2);
                        let db = (b1 & 0x03).wrapping_sub(2);
                        px[0] = px[0].wrapping_add(dr);
                        px[1] = px[1].wrapping_add(dg);
                        px[2] = px[2].wrapping_add(db);
                    }
                    2 => {
                        if at >= stream.len() {
                            return None;
                        }
                        let b2 = stream[at];
                        at += 1;
                        let vg = (b1 & 0x3F).wrapping_sub(32);
                        let dr = vg.wrapping_add(((b2 >> 4) & 0x0F).wrapping_sub(8));
                        let db = vg.wrapping_add((b2 & 0x0F).wrapping_sub(8));
                        px[0] = px[0].wrapping_add(dr);
                        px[1] = px[1].wrapping_add(vg);
                        px[2] = px[2].wrapping_add(db);
                    }
                    _ => {
                        run = (b1 & 0x3F) as usize;
                    }
                }
            }
            let h = ((px[0] as usize)
                .wrapping_mul(3)
                .wrapping_add((px[1] as usize).wrapping_mul(5))
                .wrapping_add((px[2] as usize).wrapping_mul(7))
                .wrapping_add((px[3] as usize).wrapping_mul(11)))
                & 63;
            index[h] = px;
        } else {
            return None;
        }
        rgba.extend_from_slice(&px);
    }

    if run != 0 || at != stream.len() {
        return None;
    }

    Some(QoiImage {
        width,
        height,
        rgba,
    })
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

/// Build a complete power-of-two mipmap chain (`look::Tile`) ready for `crate::tex::tile_image`.
pub fn build_tile(img: QoiImage, mode: MipMode) -> look::Tile {
    debug_assert_eq!(img.width, img.height);
    debug_assert!(img.width.is_power_of_two());
    let size = img.width;
    let level0_len = (size as usize) * (size as usize) * 4;
    debug_assert_eq!(img.rgba.len(), level0_len);
    let total_pixels = ((4 * (size as usize) * (size as usize)) - 1) / 3;
    let mut out = img.rgba;
    out.resize(total_pixels * 4, 0);

    let mut prev_start = 0usize;
    let mut w = size as usize;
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
                match mode {
                    MipMode::SrgbColor => {
                        for c in 0..3 {
                            let avg = 0.25
                                * (srgb_to_lin(prev[p00 + c])
                                    + srgb_to_lin(prev[p10 + c])
                                    + srgb_to_lin(prev[p01 + c])
                                    + srgb_to_lin(prev[p11 + c]));
                            next[dst + c] = lin_to_srgb(avg);
                        }
                        let a = (u16::from(prev[p00 + 3])
                            + u16::from(prev[p10 + 3])
                            + u16::from(prev[p01 + 3])
                            + u16::from(prev[p11 + 3])
                            + 2)
                            / 4;
                        next[dst + 3] = a as u8;
                    }
                    MipMode::LinearData => {
                        for c in 0..4 {
                            let avg = (u16::from(prev[p00 + c])
                                + u16::from(prev[p10 + c])
                                + u16::from(prev[p01 + c])
                                + u16::from(prev[p11 + c])
                                + 2)
                                / 4;
                            next[dst + c] = avg as u8;
                        }
                    }
                    MipMode::NormalMap => {
                        let mut nx = 0.0f32;
                        let mut ny = 0.0f32;
                        let mut nz = 0.0f32;
                        for idx in [p00, p10, p01, p11] {
                            nx += f32::from(prev[idx]) / 127.5 - 1.0;
                            ny += f32::from(prev[idx + 1]) / 127.5 - 1.0;
                            nz += f32::from(prev[idx + 2]) / 127.5 - 1.0;
                        }
                        let len = (nx * nx + ny * ny + nz * nz).sqrt();
                        if len > 1e-6 {
                            nx /= len;
                            ny /= len;
                            nz /= len;
                        } else {
                            nx = 0.0;
                            ny = 0.0;
                            nz = 1.0;
                        }
                        next[dst] = ((nx + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 1] = ((ny + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 2] = ((nz + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                        next[dst + 3] = 255;
                    }
                }
            }
        }
        prev_start = next_start;
        w = nw;
        mips += 1;
    }
    debug_assert_eq!(prev_start + w * w * 4, out.len());

    look::Tile {
        size,
        mips,
        rgba: out,
    }
}

/// Retain raw moments across levels. Never feed corrected roughness or a
/// renormalized parent back into the next level. The first reduction reads
/// directly from the source, so scratch is at most one quarter plane.
pub fn normal_orm(
    normal: Option<QoiImage>,
    orm: Option<QoiImage>,
    roughness: f32,
    _metallic: f32,
) -> (Option<look::Tile>, Option<look::Tile>) {
    use bevy::math::{Vec3, Vec4};
    let compatible = normal.as_ref().zip(orm.as_ref()).is_some_and(|(n, o)| {
        n.width == o.width && n.height == o.height && roughness.is_finite() && roughness > 0.
    });
    let mut normals = normal.map(|n| {
        build_tile(
            n,
            if compatible {
                MipMode::LinearData
            } else {
                MipMode::NormalMap
            },
        )
    });
    let mut data = orm.map(|o| build_tile(o, MipMode::LinearData));
    if compatible {
        let n = normals.as_mut().unwrap();
        let o = data.as_mut().unwrap();
        let mut side = n.size as usize;
        let mut moments = vec![Vec4::ZERO; side * side / 4];
        let mut dst = side * side * 4;
        while side > 1 {
            for y in 0..side / 2 {
                for x in 0..side / 2 {
                    let i = (2 * y) * side + 2 * x;
                    let mut sum = Vec4::ZERO;
                    for k in [i, i + 1, i + side, i + side + 1] {
                        sum += if side == n.size as usize {
                            let a = 4 * k;
                            let v = Vec3::new(
                                n.rgba[a] as f32,
                                n.rgba[a + 1] as f32,
                                n.rgba[a + 2] as f32,
                            ) / 127.5
                                - Vec3::ONE;
                            v.normalize_or(Vec3::Z)
                                .extend(((o.rgba[a + 1] as f32 / 255.) * roughness).min(1.).powi(4))
                        } else {
                            moments[k]
                        };
                    }
                    let mean = sum * 0.25;
                    moments[y * (side / 2) + x] = mean;
                    let mu = mean.truncate();
                    let v = if mu.length_squared() < 1e-12 { Vec3::Z } else { mu.normalize() };
                    n.rgba[dst..dst + 3]
                        .copy_from_slice(&v.to_array().map(|f| ((f + 1.) * 127.5).round() as u8));
                    n.rgba[dst + 3] = 255;
                    // Filter in shader roughness space, then undo the material multiplier.
                    let variance = (0.25 * (1. - mu.length())).clamp(0., 0.05);
                    let r = (mean.w + variance).sqrt().sqrt().clamp(0.089, 1.);
                    o.rgba[dst + 1] = ((r / roughness).min(1.) * 255.).round() as u8;
                    dst += 4;
                }
            }
            side /= 2;
        }
    }
    (normals, data)
}

#[cfg(test)]
mod variance_tests {
    use super::*;
    fn map(px: [u8; 4], side: u32) -> QoiImage {
        QoiImage {
            width: side,
            height: side,
            rgba: px.repeat((side * side) as usize),
        }
    }
    #[test]
    fn dispersion_survives_reduction_without_compounding_or_modifying_other_channels() {
        let mut n = map([255, 128, 128, 255], 4);
        for px in n.rgba.chunks_exact_mut(4).step_by(2) {
            px.copy_from_slice(&[0, 127, 127, 255]);
        }
        let mut o = map([20, 64, 78, 211], 4);
        o.rgba[0] = 255;
        let baseline = build_tile(o.clone(), MipMode::LinearData);
        let (normal, orm) = normal_orm(Some(n.clone()), Some(o.clone()), 1., 1.);
        let (a, b) = (normal.unwrap().rgba, orm.unwrap().rgba);
        assert_eq!(&a[..64], n.rgba);
        assert_eq!(&b[..64], o.rgba);
        for i in 64..b.len() {
            if i % 4 == 1 {
                assert_eq!(b[i], 123);
            } else {
                assert_eq!(b[i], baseline.rgba[i]);
            }
        }
        assert_eq!(&a[80..], [128, 128, 255, 255]);
    }
    #[test]
    fn dispersion_respects_roughness_scale_and_is_independent_of_metallicity() {
        let mut n = map([255, 128, 128, 255], 2);
        n.rgba[..8].copy_from_slice(&[0, 127, 127, 255].repeat(2));
        for metallic in [0., 0.5, 1.] {
            let (_, orm) = normal_orm(Some(n.clone()), Some(map([0, 64, 0, 255], 2)), 0.5, metallic);
            assert_eq!(orm.unwrap().rgba[17], 241);
        }
    }

    #[test]
    fn flat_maps_and_legacy_fallback() {
        let n = map([128, 128, 255, 255], 4);
        for (size, r, m) in [(2, 1., 1.), (4, 0.5, 1.), (4, 1., 0.5), (4, 1., 1.)] {
            let o = map([44, 119, 99, 255], size);
            let (a, b) = normal_orm(Some(n.clone()), Some(o.clone()), r, m);
            assert_eq!(
                a.unwrap().rgba,
                build_tile(n.clone(), MipMode::NormalMap).rgba
            );
            assert_eq!(b.unwrap().rgba, build_tile(o, MipMode::LinearData).rgba);
        }
        assert!(normal_orm(None, Some(n.clone()), 1., 1.).0.is_none());
        assert!(normal_orm(Some(n), None, 1., 1.).1.is_none());
    }
}

#[cfg(test)]
pub(crate) fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width as usize) * (height as usize) * 4);
    let mut out = Vec::with_capacity(rgba.len() / 2 + 32);
    out.extend_from_slice(QOI_MAGIC);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.push(4);
    out.push(0);

    let mut index = [[0u8; 4]; 64];
    let mut prev = [0u8, 0u8, 0u8, 255u8];
    let mut run = 0u8;
    let total = (width as usize) * (height as usize);
    for (i, chunk) in rgba.chunks_exact(4).enumerate() {
        let px = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if px == prev {
            run += 1;
            if run == 62 || i + 1 == total {
                out.push(0xC0 | (run - 1));
                run = 0;
            }
            continue;
        }
        if run > 0 {
            out.push(0xC0 | (run - 1));
            run = 0;
        }
        let h = ((px[0] as usize) * 3
            + (px[1] as usize) * 5
            + (px[2] as usize) * 7
            + (px[3] as usize) * 11)
            & 63;
        if index[h] == px {
            out.push(h as u8);
        } else {
            index[h] = px;
            if px[3] == prev[3] {
                let vr = px[0].wrapping_sub(prev[0]) as i8;
                let vg = px[1].wrapping_sub(prev[1]) as i8;
                let vb = px[2].wrapping_sub(prev[2]) as i8;
                let vgr = vr.wrapping_sub(vg);
                let vgb = vb.wrapping_sub(vg);
                if (-2..=1).contains(&vr) && (-2..=1).contains(&vg) && (-2..=1).contains(&vb) {
                    out.push(
                        0x40 | (((vr + 2) as u8) << 4) | (((vg + 2) as u8) << 2) | ((vb + 2) as u8),
                    );
                } else if (-32..=31).contains(&vg)
                    && (-8..=7).contains(&vgr)
                    && (-8..=7).contains(&vgb)
                {
                    out.push(0x80 | ((vg + 32) as u8));
                    out.push((((vgr + 8) as u8) << 4) | ((vgb + 8) as u8));
                } else {
                    out.push(0xFE);
                    out.extend_from_slice(&px[..3]);
                }
            } else {
                out.push(0xFF);
                out.extend_from_slice(&px);
            }
        }
        prev = px;
    }
    out.extend_from_slice(&QOI_END);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qoi_roundtrip_all_opcodes_and_mip_pyramid() {
        let size = 16u32;
        let mut rgba = Vec::with_capacity((size * size * 4) as usize);
        for y in 0..size {
            for x in 0..size {
                let px = if y < 4 {
                    [120, 140, 160, 255] // RUN
                } else if y < 8 {
                    [
                        120u8.wrapping_add((x & 1) as u8),
                        140u8.wrapping_add(((x >> 1) & 1) as u8),
                        160,
                        255,
                    ] // DIFF / INDEX
                } else if y < 12 {
                    [
                        (100 + x * 3) as u8,
                        (110 + x * 2) as u8,
                        (105 + x * 2) as u8,
                        255,
                    ] // LUMA
                } else {
                    [
                        (x * 16) as u8,
                        (y * 16) as u8,
                        220,
                        if x % 2 == 0 { 255 } else { 180 },
                    ]
                };
                rgba.extend_from_slice(&px);
            }
        }
        let encoded = encode_rgba(size, size, &rgba);
        let decoded = decode(&encoded).expect("valid QOI must decode");
        assert_eq!(decoded.width, size);
        assert_eq!(decoded.height, size);
        assert_eq!(decoded.rgba, rgba);

        let tile = build_tile(decoded, MipMode::SrgbColor);
        assert_eq!(tile.size, 16);
        assert_eq!(tile.mips, 5);
        assert_eq!(tile.rgba.len(), (256 + 64 + 16 + 4 + 1) * 4);

        let ntile = build_tile(
            QoiImage {
                width: 16,
                height: 16,
                rgba: [128u8, 128, 255, 255].repeat(256),
            },
            MipMode::NormalMap,
        );
        let last = &ntile.rgba[ntile.rgba.len() - 4..];
        assert_eq!(last, &[128, 128, 255, 255]);
    }

    #[test]
    fn qoi_rejects_malformed_and_non_pow2() {
        assert!(decode(b"bad").is_none());
        assert!(validate_stream(b"bad").is_none());
        let valid = encode_rgba(16, 16, &[0u8; 16 * 16 * 4]);
        assert_eq!(validate_stream(&valid), Some((16, 16)));

        let mut bad_dim = valid.clone();
        bad_dim[4..8].copy_from_slice(&12u32.to_be_bytes());
        assert!(decode(&bad_dim).is_none());
        assert!(validate_stream(&bad_dim).is_none());

        // Bad end marker
        let mut bad_end = valid.clone();
        *bad_end.last_mut().unwrap() = 2;
        assert!(validate_stream(&bad_end).is_none());
        assert!(decode(&bad_end).is_none());

        // Truncated stream (valid header + end marker, missing pixel opcodes)
        let mut truncated = Vec::new();
        truncated.extend_from_slice(&valid[..14]);
        truncated.push(0xFE);
        truncated.extend_from_slice(&[1, 2, 3]);
        truncated.extend_from_slice(&QOI_END);
        assert!(validate_stream(&truncated).is_none());
        assert!(decode(&truncated).is_none());

        // Extra trailing opcode byte before QOI_END
        let mut extra = valid[..valid.len() - 8].to_vec();
        extra.push(0x00);
        extra.extend_from_slice(&QOI_END);
        assert!(validate_stream(&extra).is_none());
        assert!(decode(&extra).is_none());

        // RUN overshoot (5 runs of 62 = 310 > 256 pixels)
        let mut overshoot = valid[..14].to_vec();
        overshoot.extend_from_slice(&[0xC0 | 61; 5]);
        overshoot.extend_from_slice(&QOI_END);
        assert!(validate_stream(&overshoot).is_none());
        assert!(decode(&overshoot).is_none());
    }
}
