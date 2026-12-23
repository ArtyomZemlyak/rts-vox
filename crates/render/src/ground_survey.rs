//! Visual ground payload shared by the renderer and the offline pack checker.
//! Keep this reader independent of Bevy, filesystem access and simulation state.
//! X increases along a row and Z between rows. All distances are decimetres.
use modding::{
    ground_survey::{checksum, terrain_key, PITCH},
    range::RangeLayout,
};
use std::borrow::Cow;

pub const LAYERS: u32 = 8;
pub const HEADER: usize = 80;
pub const MAX_BYTES: usize = HEADER + 1024 * 1024 * LAYERS as usize * 4;
const MAGIC: &[u8; 8] = b"RTSVGS03";
const OPTICS_MAGIC: &[u8; 8] = b"RTSVGS02";
const LEGACY_MAGIC: &[u8; 8] = b"RTSVGS01";

#[derive(Debug)]
pub struct GroundSurvey {
    bytes: Cow<'static, [u8]>,
    layers: u32,
    pub key: u64,
    pub size: [u32; 2],
    /// Elevation and azimuth in radians. Attenuation is valid only for
    /// the actual sun direction for which each channel was baked.
    pub suns: [[f32; 2]; 2],
    /// Optional three-lane training apron (centre X, start Z, spacing, length).
    pub apron: [f32; 4],
}

impl GroundSurvey {
    pub fn decode(bytes: Cow<'static, [u8]>) -> Result<Self, String> {
        if bytes.len() < HEADER {
            return Err("truncated ground survey header".into());
        }
        let layers = match &bytes[..8] {
            v if v == MAGIC => LAYERS,
            v if v == OPTICS_MAGIC => 7,
            v if v == LEGACY_MAGIC => 6,
            _ => return Err("unsupported ground survey version".into()),
        };
        let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let long = |i| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let size = [word(8), word(12)];
        if size
            .iter()
            .any(|&v| !(128..=16384).contains(&v) || v % PITCH != 0)
            || word(16) != PITCH
            || word(20) != layers
            || long(24) != 0
        {
            return Err("ground survey size, pitch, layer count or flags invalid".into());
        }
        let [nx, nz] = size.map(|v| v / PITCH);
        if bytes.len() != HEADER + (nx * nz * layers * 4) as usize {
            return Err("ground survey payload size mismatch".into());
        }
        let key = long(32);
        if long(40) != checksum([&bytes[..40], &bytes[48..]]) {
            return Err("ground survey checksum mismatch".into());
        }
        let suns = [48, 56].map(|i| [f32::from_bits(word(i)), f32::from_bits(word(i + 4))]);
        if suns.iter().any(|&[e, a]| {
            !(0.0..=std::f32::consts::FRAC_PI_2).contains(&e)
                || !a.is_finite()
                || a.abs() > std::f32::consts::TAU
        }) {
            return Err("ground survey contains invalid sun angles".into());
        }
        let apron = [64, 68, 72, 76].map(|i| f32::from_bits(word(i)));
        if apron != [0.0; 4]
            && (!apron.iter().all(|v| v.is_finite())
                || !(1.0..=size[0] as f32).contains(&apron[2])
                || !(1.0..=size[1] as f32).contains(&apron[3])
                || apron[0] < apron[2]
                || apron[0] + apron[2] > size[0] as f32
                || apron[1] < 0.0
                || apron[1] + apron[3] > size[1] as f32)
        {
            return Err("invalid ground survey apron".into());
        }
        Ok(Self {
            apron,
            layers,
            bytes,
            key,
            size,
            suns,
        })
    }

    pub fn validate_for(&self, map: &RangeLayout) -> Result<(), String> {
        if self.size != [map.size[0], map.size[2]] || self.key != terrain_key(map) {
            return Err("ground survey does not match terrain, regenerate it for this map".into());
        }
        Ok(())
    }

    pub fn grid(&self) -> [u32; 2] {
        self.size.map(|v| v / PITCH)
    }
    pub fn layers(&self) -> u32 {
        self.layers
    }

    pub fn pixels(&self) -> &[u8] {
        &self.bytes[HEADER..]
    }

    pub fn channel(&self, x: i32, z: i32, layer: u32, index: usize) -> f32 {
        self.cell(x, z, layer)
            .and_then(|v| v.get(index).copied())
            .unwrap_or(0) as f32
            / 255.
    }

    /// Linear, clamp-to-edge sampling at the centre of a world voxel,
    /// matching survey_at in the shader. Use cell for packed height bytes.
    pub fn filtered(&self, x: i32, z: i32, layer: u32, channel: usize) -> f32 {
        if x as u32 >= self.size[0]
            || z as u32 >= self.size[1]
            || layer >= self.layers
            || channel >= 4
        {
            return 0.;
        }
        let [nx, nz] = self.grid();
        let axis = |p: i32, n: u32| {
            let at = ((p as f32 + 0.5) / PITCH as f32 - 0.5).clamp(0., n as f32 - 1.);
            let lo = at as u32;
            (lo, (lo + 1).min(n - 1), at - lo as f32)
        };
        let (x0, x1, dx) = axis(x, nx);
        let (z0, z1, dz) = axis(z, nz);
        let value = |x, z| {
            let base = ((layer * nz + z) * nx + x) as usize;
            self.pixels()[base * 4 + channel] as f32
        };
        let row = |z| value(x0, z) * (1. - dx) + value(x1, z) * dx;
        (row(z0) * (1. - dz) + row(z1) * dz) / 255.
    }

    pub fn cell(&self, x: i32, z: i32, layer: u32) -> Option<[u8; 4]> {
        if x as u32 >= self.size[0] || z as u32 >= self.size[1] || layer >= self.layers {
            return None;
        }
        let [nx, nz] = self.grid();
        let i = (((layer * nz + z as u32 / PITCH) * nx + x as u32 / PITCH) * 4) as usize;
        Some(self.pixels()[i..i + 4].try_into().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(b: &mut [u8]) {
        let integrity = checksum([&b[..40], &b[48..]]);
        b[40..48].copy_from_slice(&integrity.to_le_bytes());
    }

    fn miniature() -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER + 8 * 12 * (LAYERS as usize) * 4];
        bytes[..8].copy_from_slice(MAGIC);
        for (i, n) in [192, 128, PITCH, LAYERS].into_iter().enumerate() {
            bytes[8 + i * 4..12 + i * 4].copy_from_slice(&n.to_le_bytes());
        }
        let stride = 8 * 12 * 4;
        let end = HEADER + 6 * stride;
        bytes[end + stride..end + stride + 4].copy_from_slice(&[11, 34, 157, 176]);
        bytes[end - 4..end].copy_from_slice(&[35, 40, 45, 50]);
        bytes[end..end + 4].copy_from_slice(&[70, 42, 34, 128]);
        seal(&mut bytes);
        bytes
    }

    #[test]
    fn rectangular_fields_have_no_wrapped_texels() {
        let p = GroundSurvey::decode(miniature().into()).unwrap();
        assert_eq!(p.grid(), [12, 8]);
        assert_eq!(p.cell(191, 127, 5), Some([35, 40, 45, 50]));
        assert_eq!(p.cell(176, 112, 5), Some([35, 40, 45, 50]));
        assert_eq!(p.cell(176, 112, 4), Some([0; 4]));
        assert_eq!(p.cell(-1, 0, 0), None);
        assert_eq!(p.cell(0, 128, 0), None);
        assert_eq!(p.cell(192, 127, 5), None);
        assert_eq!(p.cell(191, 127, 8), None);
        assert_eq!(p.cell(0, 0, 6), Some([70, 42, 34, 128]));
        assert_eq!(p.cell(0, 0, 7), Some([11, 34, 157, 176]));
    }

    #[test]
    fn optical_pack_keeps_the_medium_without_aliasing_traffic() {
        let mut b = miniature();
        b[..8].copy_from_slice(OPTICS_MAGIC);
        b[20..24].copy_from_slice(&7u32.to_le_bytes());
        b.truncate(HEADER + 8 * 12 * 7 * 4);
        seal(&mut b);
        let old = GroundSurvey::decode(b.into()).unwrap();
        assert_eq!(old.layers(), 7);
        assert_eq!(old.cell(0, 0, 6), Some([70, 42, 34, 128]));
        assert_eq!(old.cell(0, 0, 7), None);
    }

    #[test]
    fn old_pack_keeps_its_layers_and_cannot_alias_the_optical_channels() {
        let mut b = miniature();
        b[..8].copy_from_slice(LEGACY_MAGIC);
        seal(&mut b);
        assert!(GroundSurvey::decode(b.clone().into()).is_err());
        b[20..24].copy_from_slice(&6u32.to_le_bytes());
        b.truncate(HEADER + 8 * 12 * 6 * 4);
        seal(&mut b);
        let old = GroundSurvey::decode(b.into()).unwrap();
        assert_eq!(old.layers(), 6);
        assert_eq!(old.cell(191, 127, 5), Some([35, 40, 45, 50]));
        assert_eq!(old.cell(0, 0, 6), None);
        assert_eq!(old.filtered(0, 0, 6, 0), 0.);
        assert_eq!(old.pixels().len(), 8 * 12 * 6 * 4);
    }

    #[test]
    fn filtered_samples_share_the_renderers_texel_centres() {
        let p = GroundSurvey::decode(miniature().into()).unwrap();
        let raw = 50. / 255.;
        assert_eq!(p.filtered(191, 127, 5, 3), raw);
        assert!((p.filtered(176, 112, 5, 3) - raw * (8.5f32 / 16.).powi(2)).abs() < 1e-6);
        assert_eq!(p.filtered(0, 0, 5, 3), 0.);
        assert_eq!(p.filtered(-1, 0, 5, 3), 0.);
        assert_eq!(p.filtered(191, 127, 5, 4), 0.);
    }

    #[test]
    fn reject_invalid_size_payload_and_lighting_metadata() {
        let original = miniature();
        for n in [0, 7, 64, HEADER - 1, HEADER, original.len() - 1] {
            assert!(GroundSurvey::decode(original[..n].to_vec().into()).is_err());
        }
        for i in [3, 10, 20, 28, 35, 49, 78, HEADER, original.len() - 1] {
            let mut b = original.clone();
            b[i] ^= 0x80;
            assert!(GroundSurvey::decode(b.into()).is_err(), "byte {i}");
        }
        for (i, v) in [
            (8, u32::MAX),
            (12, 127),
            (16, 0),
            (20, 9),
            (24, 1),
            (48, f32::NAN.to_bits()),
            (52, f32::INFINITY.to_bits()),
            (72, 0.5f32.to_bits()),
        ] {
            let mut b = original.clone();
            b[i..i + 4].copy_from_slice(&v.to_le_bytes());
            seal(&mut b);
            assert!(GroundSurvey::decode(b.into()).is_err(), "word at byte {i}");
        }
    }
}
