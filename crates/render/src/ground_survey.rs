//! Visual ground payload shared by the renderer and the offline pack checker.
//! Keep this reader independent of Bevy, filesystem access and simulation state.
//! X increases along a row and Z between rows. All distances are decimetres.
use modding::{
    ground_survey::{PITCH, checksum, terrain_key},
    range::RangeLayout,
};
use std::borrow::Cow;

// The headless sampler imports this file by path from sim-cli as well.
#[path = "ground_survey/clip.rs"]
mod clip;

// Surface masks 0..7, diffuse transfer 8..10, outlying terrain 11,
// service routes and compacted work surfaces 12, fine exterior strips 13.
// V5 is still the base format, including runtime-generated maps. Only an
// authored backdrop adds the 14..16 horizon and optional 16..18 return planes.
pub const LAYERS: u32 = 14;
pub const HORIZON_LAYERS: u32 = 16;
const HORIZON_MAGIC: &[u8; 8] = b"RTSVGS06";
pub const RETURN_LAYERS: u32 = 18;
const RETURN_MAGIC: &[u8; 8] = b"RTSVGS07";
pub const RIDGE_LAYERS: u32 = 22;
const RIDGE_MAGIC: &[u8; 8] = b"RTSVGS08";
/// A ground-space RGBA field for woodland succession, seeps, shingle and sage.
pub const FLOODPLAIN_LAYERS: u32 = RIDGE_LAYERS + 1;
const FLOODPLAIN_MAGIC: &[u8; 8] = b"RTSVGS09";
/// Optional ground-space RGBA field for exposed walls, fresh breaks,
/// coarse scree and the finer fraction deposited farther down each draw.
pub const SCREE_LAYERS: u32 = FLOODPLAIN_LAYERS + 1;
const SCREE_MAGIC: &[u8; 8] = b"RTSVGS10";
pub const HEADER: usize = 80;
pub const MAX_BYTES: usize = HEADER + 1024 * 1024 * SCREE_LAYERS as usize * 4;
const MAGIC: &[u8; 8] = b"RTSVGS05";
const EXTERIOR_MAGIC: &[u8; 8] = b"RTSVGS04";
const TRACK_MAGIC: &[u8; 8] = b"RTSVGS03";
const OPTICS_MAGIC: &[u8; 8] = b"RTSVGS02";
const LEGACY_MAGIC: &[u8; 8] = b"RTSVGS01";

#[derive(Debug)]
pub struct GroundSurvey {
    bytes: Cow<'static, [u8]>,
    // Mapped files retain the verified header without copying the planes.
    // Runtime synthesis never creates a file, so its first pixel is at zero.
    first_plane: usize,
    bounds: clip::TerrainBounds,
    layers: u32,
    pub key: u64,
    pub size: [u32; 2],
    /// Bounds of the optional visual extension including the inner join.
    /// A blank last plane keeps maps without an extension on the usual sky.
    pub exterior: Option<[u16; 2]>,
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
            v if v == SCREE_MAGIC => SCREE_LAYERS,
            v if v == FLOODPLAIN_MAGIC => FLOODPLAIN_LAYERS,
            v if v == RIDGE_MAGIC => RIDGE_LAYERS,
            v if v == RETURN_MAGIC => RETURN_LAYERS,
            v if v == HORIZON_MAGIC => HORIZON_LAYERS,
            v if v == MAGIC => LAYERS,
            v if v == EXTERIOR_MAGIC => 12,
            v if v == TRACK_MAGIC => 8,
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
        let exterior = if layers >= 12 {
            let plane = (nx * nz * 4) as usize;
            let values = &bytes[HEADER + 11 * plane..HEADER + 12 * plane];
            let mut limits = [u16::MAX, 0];
            for c in values.chunks_exact(4) {
                let h = u16::from_le_bytes([c[0], c[1]]);
                limits = [limits[0].min(h), limits[1].max(h)];
            }
            if limits[1] > 0 {
                if layers >= 14 && nz / 4 >= 12 {
                    let end = HEADER + 13 * plane + (nx * (nz / 4) * 4 * 4) as usize;
                    for c in bytes[HEADER + 13 * plane..end].chunks_exact(4) {
                        let h = u16::from_le_bytes([c[0], c[1]]);
                        limits = [limits[0].min(h), limits[1].max(h)];
                    }
                }
                if layers >= RIDGE_LAYERS {
                    // The four elevation quadrants end before the interior
                    // ecology layer. Its red and green channels are not height.
                    let first = HEADER + RETURN_LAYERS as usize * plane;
                    let end = HEADER + RIDGE_LAYERS as usize * plane;
                    for c in bytes[first..end].chunks_exact(4) {
                        let h = u16::from_le_bytes([c[0], c[1]]);
                        limits = [limits[0].min(h), limits[1].max(h)];
                    }
                }
                for c in bytes[HEADER..HEADER + plane].chunks_exact(4) {
                    let h = u16::from_le_bytes([c[2], c[3]]);
                    limits = [limits[0].min(h), limits[1].max(h)];
                }
                Some(limits)
            } else {
                None
            }
        } else {
            None
        };
        let mut survey = Self {
            exterior,
            bounds: clip::TerrainBounds::default(),
            apron,
            layers,
            bytes,
            first_plane: HEADER,
            key,
            size,
            suns,
        };
        survey.bounds = clip::TerrainBounds::build(&survey);
        Ok(survey)
    }

    /// Typed output of auto_survey, never a path for external bytes.
    pub(crate) fn from_runtime_planes(
        pixels: Vec<u8>,
        key: u64,
        size: [u32; 2],
        suns: [[f32; 2]; 2],
    ) -> Self {
        let [nx, nz] = size.map(|v| v / PITCH);
        assert_eq!(pixels.len(), (nx * nz * LAYERS * 4) as usize);
        Self {
            bytes: Cow::Owned(pixels),
            first_plane: 0,
            bounds: clip::TerrainBounds::default(),
            layers: LAYERS,
            key,
            size,
            exterior: None,
            suns,
            apron: [0.0; 4],
        }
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
        &self.bytes[self.first_plane..]
    }

    pub fn channel(&self, x: i32, z: i32, layer: u32, index: usize) -> f32 {
        self.cell(x, z, layer)
            .and_then(|v| v.get(index).copied())
            .unwrap_or(0) as f32
            / 255.
    }

    /// Keep tall growth off compacted yards. A value of zero includes
    /// maps with no work surfaces and old packs lacking the optional plane.
    pub fn service_wear(&self, x: i32, z: i32) -> f32 {
        if self.layers < 13 || self.cell(x, z, 12).is_none_or(|v| v == [0; 4]) {
            return 0.;
        }
        let route_wear = ((self.filtered(x, z, 12, 0) - 0.22) * 2.5).clamp(0., 1.);
        let spur_wear = ((self.filtered(x, z, 12, 1) - 0.25) / 0.43).clamp(0., 1.);
        route_wear
            .max(spur_wear * self.filtered(x, z, 12, 2))
            .max(self.filtered(x, z, 12, 3))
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

    /// One row per survey pixel to the end of the packed exterior strips.
    /// Older atlases only have the ten rows needed to join the playable rim.
    pub(crate) fn fine_rings(&self) -> u32 {
        let rows = self.grid()[1] / 4;
        if self.layers >= 14 && rows >= 12 {
            rows - 1
        } else {
            10
        }
    }

    /// One extra row halfway between each pair of distant strips. The
    /// playable edge is still sampled at the original 1.6 m pitch.
    pub(crate) fn ridge_rate(&self) -> u32 {
        if self.layers >= RIDGE_LAYERS { 2 } else { 1 }
    }

    pub(crate) fn ridge_height(&self, u: f32, v: f32) -> f32 {
        let [nx, nz] = self.grid();
        let quadrant = |q: f32, n: u32| {
            let span = (n - 1) as f32;
            let position = (2. * (q * n as f32 - 0.5)).clamp(0., 2. * span);
            let side = u32::from(position >= span);
            ((position - span * side as f32 + 0.5) / n as f32, side)
        };
        let (x, i) = quadrant(u, nx);
        let (z, j) = quadrant(v, nz);
        self.sample_height(x, z, RETURN_LAYERS + i + 2 * j, 0)
    }

    /// Position and slopes on a triangle emitted by exterior_vertex. Sampling
    /// the coarse field directly would place a tree above an interpolated
    /// saddle. Match the diagonal and the varying spacing of the actual strip.
    /// This visual query deliberately returns None within the playable area.
    pub fn exterior_surface(&self, x: f32, z: f32) -> Option<(f32, [f32; 2])> {
        self.exterior?;
        let [w, d] = self.size.map(|v| v as f32);
        let [nx, nz] = self.grid();
        let uv = [x / w, z / d];
        let outside = uv.map(|v| (-v).max(v - 1.));
        let axis = usize::from(outside[1] > outside[0]);
        let run = outside[axis];
        if !x.is_finite() || !z.is_finite() || !(0.0..2.0).contains(&run) || run == 0. {
            return None;
        }
        let sign = if uv[axis] > 1. { 1. } else { -1. };
        let n = nx.max(nz) as f32;
        let row = run * n;
        let fine = self.fine_rings() as f32;
        let stride = 5. / self.ridge_rate() as f32;
        let r0 = if row < fine {
            row.floor()
        } else {
            fine + ((row - fine) / stride).floor() * stride
        };
        let r1 = (r0 + if r0 < fine { 1. } else { stride }).min(2. * n);
        if r0 >= r1 {
            return None;
        }
        let (a, b) = (r0 / n, r1 / n);
        let t = (row - r0) / (r1 - r0);
        let along = uv[1 - axis];
        let column = (((along + run) * n / (1. + 2. * run)).floor()).clamp(0., n - 1.);
        let left = |r| column / n * (1. + 2. * r) - r;
        let (p0, p1) = (left(a), left(b));
        let (width0, width1) = ((1. + 2. * a) / n, (1. + 2. * b) / n);
        let seam = if fine > 10. { 3. } else { 6. };
        let [inset_u, inset_v] = [0.5 / nx as f32, 0.5 / nz as f32];
        let height = |p: f32, r: f32| {
            let outer = if sign < 0. { -r } else { 1. + r };
            let [u, v] = if axis == 0 { [outer, p] } else { [p, outer] };
            let ring = (r * n).round();
            let h = if fine > 10. && ring < fine {
                let side = (if axis == 0 { 2 } else { 0 }) + usize::from(sign > 0.);
                let s = (p + r) / (1. + 2. * r);
                let tx = (s * (nx - 1) as f32 + 0.5) / nx as f32;
                let tz = (side as f32 * (fine + 1.) + ring + 0.5) / nz as f32;
                self.sample_height(tx, tz, 13, 0)
            } else if self.layers >= RIDGE_LAYERS && ring > fine {
                self.ridge_height(u * 0.2 + 0.4, v * 0.2 + 0.4)
            } else {
                self.sample_height(u * 0.2 + 0.4, v * 0.2 + 0.4, 11, 0)
            };
            let f = (r * n / seam).min(1.);
            if f >= 1. {
                return h;
            }
            let ju = u.clamp(inset_u, 1. - inset_u);
            let jv = v.clamp(inset_v, 1. - inset_v);
            let spread = (r * n) * 0.85 / n;
            let edge = if axis == 0 {
                0.5 * (self.sample_height(ju, jv - spread, 0, 2)
                    + self.sample_height(ju, jv + spread, 0, 2))
            } else {
                0.5 * (self.sample_height(ju - spread, jv, 0, 2)
                    + self.sample_height(ju + spread, jv, 0, 2))
            };
            edge + (h - edge) * (f * f * (3. - 2. * f))
        };
        let local = along - (p0 + (p1 - p0) * t);
        let h1 = height(p1, b);
        let h2 = height(p0 + width0, a);
        let (y, dx, dv) = if local <= (1. - t) * width0 {
            let h0 = height(p0, a);
            let grad = (h2 - h0) / width0;
            (
                h0 + t * (h1 - h0) + local * grad,
                grad,
                h1 - h0 - grad * (p1 - p0),
            )
        } else {
            let h3 = height(p1 + width1, b);
            let grad = (h3 - h1) / width1;
            let right = width0 + t * (width1 - width0);
            (
                h2 + t * (h3 - h2) + (local - right) * grad,
                grad,
                h3 - h2 - grad * (p1 + width1 - p0 - width0),
            )
        };
        let dy = sign * dv / (b - a);
        let slopes = if axis == 0 {
            [dy / w, dx / d]
        } else {
            [dx / w, dy / d]
        };
        Some((y, slopes))
    }

    pub(crate) fn sample_height(&self, u: f32, v: f32, layer: u32, offset: usize) -> f32 {
        let [nx, nz] = self.grid();
        let span = |u: f32, n: u32| {
            let p = (u * n as f32 - 0.5).clamp(0., n as f32 - 1.);
            let low = p as u32;
            (low, (low + 1).min(n - 1), p - low as f32)
        };
        let (x0, x1, tx) = span(u, nx);
        let (z0, z1, tz) = span(v, nz);
        let pixels = self.pixels();
        let height = |x, z| {
            let i = 4 * ((layer * nz + z) * nx + x) as usize + offset;
            f32::from(u16::from_le_bytes([pixels[i], pixels[i + 1]]))
        };
        let row = |z| height(x0, z) * (1. - tx) + height(x1, z) * tx;
        row(z0) * (1. - tz) + row(z1) * tz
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
    fn ridge_quadrants_and_intermediate_rows_match_the_terrain_strip() {
        let n = 64usize;
        let cells = n * n;
        let mut bytes = miniature();
        // Start with just the header. The old 12 × 8 palette samples
        // would otherwise fall inside the new 64 × 64 height channel.
        bytes.truncate(HEADER);
        bytes.resize(HEADER + cells * RIDGE_LAYERS as usize * 4, 0);
        bytes[..8].copy_from_slice(RIDGE_MAGIC);
        for at in [8, 12] {
            bytes[at..at + 4].copy_from_slice(&((n as u32) * PITCH).to_le_bytes());
        }
        bytes[20..24].copy_from_slice(&RIDGE_LAYERS.to_le_bytes());
        // A genuine half step: there is no way to recover the odd row
        // from the original 8 m samples alone.
        let at = |x: usize, z: usize| (1000 + 5 * x + 2 * z + 64 * (z & 1)) as u16;
        let mut high = 0;
        for z in 0..n {
            for x in 0..n {
                let mut put = |layer: usize, h: u16| {
                    let i = HEADER + (layer * cells + z * n + x) * 4;
                    bytes[i..i + 2].copy_from_slice(&h.to_le_bytes());
                    high = high.max(h);
                };
                put(11, at(x * 2, z * 2));
                for q in 0..4 {
                    put(18 + q, at(x + (q & 1) * (n - 1), z + (q >> 1) * (n - 1)));
                }
            }
        }
        seal(&mut bytes);
        let s = GroundSurvey::decode(bytes.clone().into()).unwrap();
        assert_eq!(s.exterior.unwrap()[1], high);
        bytes[..8].copy_from_slice(FLOODPLAIN_MAGIC);
        seal(&mut bytes);
        assert!(GroundSurvey::decode(bytes.clone().into()).is_err());
        bytes[20..24].copy_from_slice(&FLOODPLAIN_LAYERS.to_le_bytes());
        bytes.resize(HEADER + cells * FLOODPLAIN_LAYERS as usize * 4, 255);
        seal(&mut bytes);
        let latest = GroundSurvey::decode(bytes.clone().into()).unwrap();
        assert_eq!(latest.layers(), FLOODPLAIN_LAYERS);
        assert_eq!(latest.exterior, s.exterior);
        assert_eq!(latest.cell(3, 5, RIDGE_LAYERS), Some([255; 4]));
        let mut scree = bytes.clone();
        scree[..8].copy_from_slice(SCREE_MAGIC);
        seal(&mut scree);
        assert!(GroundSurvey::decode(scree.clone().into()).is_err());
        scree[20..24].copy_from_slice(&SCREE_LAYERS.to_le_bytes());
        seal(&mut scree);
        assert!(GroundSurvey::decode(scree.clone().into()).is_err());
        scree.resize(HEADER + cells * SCREE_LAYERS as usize * 4, 97);
        seal(&mut scree);
        let extended = GroundSurvey::decode(scree.clone().into()).unwrap();
        assert_eq!(extended.layers(), SCREE_LAYERS);
        assert_eq!(extended.cell(3, 5, RIDGE_LAYERS), Some([255; 4]));
        assert_eq!(extended.cell(3, 5, FLOODPLAIN_LAYERS), Some([97; 4]));
        assert_eq!(extended.cell(3, 5, SCREE_LAYERS), None);
        assert_eq!(extended.exterior, s.exterior);
        assert_eq!(extended.exterior_surface(512., -360.), s.exterior_surface(512., -360.));
        *scree.last_mut().unwrap() ^= 1;
        assert!(GroundSurvey::decode(scree.into()).is_err());
        assert_eq!(latest.exterior_surface(512., -360.), s.exterior_surface(512., -360.));
        *bytes.last_mut().unwrap() = 0;
        assert!(GroundSurvey::decode(bytes.into()).is_err());
        assert!(high > at(126, 126));
        for z in 0..2 * n - 1 {
            for x in [0, 1, 62, 63, 64, 125, 126] {
                let coord = |i| (i as f32 + 1.) / (2. * n as f32);
                assert_eq!(s.ridge_height(coord(x), coord(z)), f32::from(at(x, z)));
            }
        }
        // At x = 512 the middle strip vertex lies on the shared column.
        // Row 15 + 3 * 2.5 has a different height to either old neighbour.
        let height = |row: f32| s.exterior_surface(512., -16. * row).unwrap().0;
        let y = height(22.5);
        let expected = 0.8 * f32::from(at(63, 41)) + 0.2 * f32::from(at(63, 42));
        assert!((y - expected).abs() < 0.01);
        assert!((height(23.75) - (y + height(25.0)) * 0.5).abs() < 0.01);
        assert!(y > 0.5 * (height(20.) + height(25.)) + 35.);
    }

    #[test]
    fn optional_horizon_has_a_strict_layer_count_and_checksum() {
        let v5 = miniature();
        let base = GroundSurvey::decode(v5.clone().into()).unwrap();
        assert_eq!(base.layers(), LAYERS);
        let mut v6 = v5.clone();
        v6[..8].copy_from_slice(HORIZON_MAGIC);
        seal(&mut v6);
        assert!(GroundSurvey::decode(v6.clone().into()).is_err());
        v6[20..24].copy_from_slice(&HORIZON_LAYERS.to_le_bytes());
        v6.resize(HEADER + 12 * 8 * 4 * HORIZON_LAYERS as usize, 174);
        seal(&mut v6);
        let extended = GroundSurvey::decode(v6.clone().into()).unwrap();
        assert_eq!(extended.layers(), HORIZON_LAYERS);
        assert_eq!(extended.cell(3, 5, 14), Some([174; 4]));
        assert_eq!(extended.cell(3, 5, 15), Some([174; 4]));
        assert_eq!(extended.cell(3, 5, 0), base.cell(3, 5, 0));
        let mut v7 = v6.clone();
        v7[..8].copy_from_slice(RETURN_MAGIC);
        seal(&mut v7);
        assert!(GroundSurvey::decode(v7.clone().into()).is_err());
        v7[20..24].copy_from_slice(&RETURN_LAYERS.to_le_bytes());
        v7.resize(HEADER + 12 * 8 * 4 * RETURN_LAYERS as usize, 83);
        seal(&mut v7);
        let reflected = GroundSurvey::decode(v7.clone().into()).unwrap();
        assert_eq!(reflected.layers(), RETURN_LAYERS);
        assert_eq!(reflected.cell(3, 5, 15), extended.cell(3, 5, 15));
        assert_eq!(reflected.cell(3, 5, 16), Some([83; 4]));
        assert_eq!(reflected.cell(3, 5, 17), Some([83; 4]));
        let mut v8 = v7.clone();
        v8[..8].copy_from_slice(RIDGE_MAGIC);
        seal(&mut v8);
        assert!(GroundSurvey::decode(v8.clone().into()).is_err());
        v8[20..24].copy_from_slice(&RIDGE_LAYERS.to_le_bytes());
        v8.resize(HEADER + 12 * 8 * 4 * RIDGE_LAYERS as usize, 207);
        seal(&mut v8);
        let detailed = GroundSurvey::decode(v8.clone().into()).unwrap();
        assert_eq!(detailed.layers(), RIDGE_LAYERS);
        assert_eq!(detailed.cell(3, 5, 17), reflected.cell(3, 5, 17));
        assert_eq!(detailed.cell(3, 5, 21), Some([207; 4]));
        assert_eq!(detailed.ridge_rate(), 2);
        assert_eq!(reflected.ridge_rate(), 1);
        *v8.last_mut().unwrap() ^= 1;
        assert!(GroundSurvey::decode(v8.into()).is_err());
        *v7.last_mut().unwrap() ^= 1;
        assert!(GroundSurvey::decode(v7.into()).is_err());

        *v6.last_mut().unwrap() ^= 1;
        assert!(GroundSurvey::decode(v6.into()).is_err());
    }

    #[test]
    fn blank_exterior_is_disabled_and_real_bounds_include_the_seam() {
        let mut bytes = miniature();
        let stride = 12 * 8 * 4;
        bytes[HEADER + 2..HEADER + 4].copy_from_slice(&1900u16.to_le_bytes());
        seal(&mut bytes);
        assert_eq!(
            GroundSurvey::decode(bytes.clone().into()).unwrap().exterior,
            None
        );
        for layer in [0, 11] {
            for i in 0..96 {
                let at = HEADER + stride * layer + i * 4 + if layer == 0 { 2 } else { 0 };
                let y = if layer == 0 && i == 48 {
                    1900u16
                } else if layer == 11 {
                    500
                } else {
                    270
                };
                bytes[at..at + 2].copy_from_slice(&y.to_le_bytes());
            }
        }
        seal(&mut bytes);
        assert_eq!(
            GroundSurvey::decode(bytes.into()).unwrap().exterior,
            Some([270, 1900])
        );
    }

    #[test]
    fn four_fine_strips_share_radius_and_direction_with_the_terrain_vertices() {
        let n = 64;
        let cells = n * n;
        let mut bytes = miniature();
        bytes.resize(HEADER + cells * LAYERS as usize * 4, 0);
        for at in [8, 12] {
            bytes[at..at + 4].copy_from_slice(&((n as u32) * PITCH).to_le_bytes());
        }
        for id in 0..cells {
            for (layer, h, offset) in [
                (0, 270u16, 2),
                (11, 540, 0),
                (
                    13,
                    600 + ((id / n / 16) * 100 + (id / n % 16) * 4) as u16,
                    0,
                ),
            ] {
                let i = HEADER + (layer * cells + id) * 4 + offset;
                bytes[i..i + 2].copy_from_slice(&h.to_le_bytes());
            }
        }
        seal(&mut bytes);
        let s = GroundSurvey::decode(bytes.into()).unwrap();
        assert_eq!(s.fine_rings(), 15);
        assert_eq!(s.exterior, Some([270, 960]));
        for (x, z, base, grade) in [
            (500., -184., 600., [0., -0.25]),
            (820., 1208., 700., [0., 0.25]),
            (-184., 413., 800., [-0.25, 0.]),
            (1208., 317., 900., [0.25, 0.]),
        ] {
            let (y, slope) = s.exterior_surface(x, z).unwrap();
            assert!((y - base - 46.).abs() < 0.001);
            for j in 0..2 {
                assert!((slope[j] - grade[j]).abs() < 0.001);
            }
        }
        let far = s.exterior_surface(500., -240.).unwrap();
        assert!((far.0 - 540.).abs() < 0.001);
        assert!(s.exterior_surface(512., 512.).is_none());
    }

    #[test]
    fn exterior_seam_rows_and_tangential_edge_average_match_gpu_strip() {
        let prepass = include_str!("terrain_prepass.wgsl");
        assert!(prepass.contains("let seam=select(6u,3u,fine>10u);"));
        assert!(prepass.contains("let spread=f32(row)*.85/f32(n);"));

        // 1. fine > 10 (`n = 64`, `fine = 15`, `seam = 3`): row = 3 is already 100% far height,
        //    and row = 1..2 averages 2 tangential layer-0 taps at +-0.85 * row / n.
        let n = 64usize;
        let cells = n * n;
        let mut bytes = miniature();
        bytes.resize(HEADER + cells * LAYERS as usize * 4, 0);
        for at in [8, 12] {
            bytes[at..at + 4].copy_from_slice(&((n as u32) * PITCH).to_le_bytes());
        }
        for z in 0..n {
            for x in 0..n {
                let id = z * n + x;
                // Quadratic profile along X so 2-tap +-spread differs strictly from 1-tap center.
                let rim = (200 + ((x as i32 - 32).pow(2))) as u16;
                let i0 = HEADER + id * 4 + 2;
                bytes[i0..i0 + 2].copy_from_slice(&rim.to_le_bytes());
                for layer in [11usize, 13] {
                    let ih = HEADER + (layer * cells + id) * 4;
                    bytes[ih..ih + 2].copy_from_slice(&900u16.to_le_bytes());
                }
            }
        }
        seal(&mut bytes);
        let s = GroundSurvey::decode(bytes.into()).unwrap();
        assert_eq!(s.fine_rings(), 15);
        // At row = 3 (`z = -3 * 16 = -48`), wy == 1.0 -> exact far height 900.0 (not 10-row 0.216 blend).
        let (y_row3, _) = s.exterior_surface(512.0, -48.0).unwrap();
        assert!(
            (y_row3 - 900.0).abs() < 1e-3,
            "row 3 must reach 100% far height: {y_row3}"
        );
        // At row = 2 (`z = -32.0`, column vertex `x = 32/64*(1024+64)-32 = 512.0 -> u = 0.5`):
        // 1-tap center rim height at u = 0.5 (`x = 31.5`) is 200.5, while 2-tap +-2*0.85/64
        // shifts by +-1.7 texels (`+ 1.7^2 = +2.89`), and wy = smoothstep(0, 3, 2) = 20/27.
        let (y_row2, _) = s.exterior_surface(512.0, -32.0).unwrap();
        let wy2 = (2.0_f32 / 3.0).powi(2) * (3.0 - 4.0 / 3.0);
        let u0 = 0.5_f32;
        let spread2 = 2.0 * 0.85 / 64.0;
        let edge2 = 0.5
            * (s.sample_height(u0 - spread2, 0.5 / 64.0, 0, 2)
                + s.sample_height(u0 + spread2, 0.5 / 64.0, 0, 2));
        let expected_row2 = edge2 + (900.0 - edge2) * wy2;
        assert!(
            (y_row2 - expected_row2).abs() < 1e-3,
            "got {y_row2}, expected {expected_row2}"
        );
        let one_tap = s.sample_height(u0, 0.5 / 64.0, 0, 2);
        assert!(
            (edge2 - one_tap) > 2.0,
            "quadratic rim must distinguish 2-tap from 1-tap"
        );

        // 2. fine == 10 (`12x8` miniature, `n = 12`, `seam = 6`): row = 6 reaches 100% far height,
        //    while row = 3 is halfway (`wy = 0.5`).
        let mut legacy = miniature();
        let stride = 12 * 8 * 4;
        for i in 0..96 {
            let i0 = HEADER + i * 4 + 2;
            legacy[i0..i0 + 2].copy_from_slice(&200u16.to_le_bytes());
            let i11 = HEADER + stride * 11 + i * 4;
            legacy[i11..i11 + 2].copy_from_slice(&800u16.to_le_bytes());
        }
        seal(&mut legacy);
        let old = GroundSurvey::decode(legacy.into()).unwrap();
        assert_eq!(old.fine_rings(), 10);
        let (y_old6, _) = old.exterior_surface(96.0, -6.0 / 12.0 * 128.0).unwrap();
        assert!(
            (y_old6 - 800.0).abs() < 1e-3,
            "legacy row 6 must reach 100% far height: {y_old6}"
        );
        let (y_old3, _) = old.exterior_surface(96.0, -3.0 / 12.0 * 128.0).unwrap();
        assert!(
            (y_old3 - 500.0).abs() < 1e-3,
            "legacy row 3 must be 50% seam blend: {y_old3}"
        );
    }

    #[test]

    fn rectangular_ring_samples_both_triangles_and_rejects_the_map() {
        let mut bytes = miniature();
        let stride = 12 * 8 * 4;
        for i in 0..96 {
            let at = HEADER + stride * 11 + i * 4;
            let y = 3000 + 80 * (i % 12) + 160 * (i / 12);
            bytes[at..at + 2].copy_from_slice(&(y as u16).to_le_bytes());
        }
        seal(&mut bytes);
        let s = GroundSurvey::decode(bytes.into()).unwrap();
        for [x, z] in [
            [0., 0.],
            [8., 44.],
            [192., 128.],
            [f32::NAN, -12.],
            [1e30, -12.],
        ] {
            assert!(s.exterior_surface(x, z).is_none());
        }
        for [x, z] in [
            [-195., 63.],
            [-234., 81.],
            [-213., -136.],
            [407., 37.],
            [30., -132.],
            [65., -154.],
            [52., 286.],
            [61., 301.],
        ] {
            let (y, slope) = s.exterior_surface(x, z).unwrap();
            assert!((y - (3776. + x + 2. * z)).abs() < 0.01, "{x},{z}: {y}");
            assert!((slope[0] - 1.).abs() < 0.001 && (slope[1] - 2.).abs() < 0.001);
        }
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
        assert_eq!(p.cell(191, 127, 10), Some([0; 4]));
        assert_eq!(p.cell(191, 127, 11), Some([0; 4]));
        assert_eq!(p.cell(191, 127, LAYERS), None);
        assert_eq!(p.cell(0, 0, 6), Some([70, 42, 34, 128]));
        assert_eq!(p.cell(0, 0, 7), Some([11, 34, 157, 176]));
    }

    #[test]
    fn exterior_pack_retains_its_domain_without_phantom_service_roads() {
        let mut b = miniature();
        let stride = 8 * 12 * 4;
        b[HEADER + 11 * stride + 1] = 2;
        b[HEADER + 12 * stride + 3] = 255;
        seal(&mut b);
        let full = GroundSurvey::decode(Cow::Owned(b.clone())).unwrap();
        assert_eq!(full.cell(0, 0, 12).unwrap()[3], 255);

        b[..8].copy_from_slice(EXTERIOR_MAGIC);
        b[20..24].copy_from_slice(&12u32.to_le_bytes());
        b.truncate(HEADER + 12 * stride);
        seal(&mut b);
        let old = GroundSurvey::decode(Cow::Owned(b)).unwrap();
        assert_eq!(old.exterior, full.exterior);
        assert_eq!(old.cell(0, 0, 11), full.cell(0, 0, 11));
        assert_eq!(old.cell(0, 0, 12), None);
    }

    #[test]
    fn track_pack_keeps_its_channels_without_fake_light() {
        let mut b = miniature();
        b[..8].copy_from_slice(TRACK_MAGIC);
        seal(&mut b);
        assert!(GroundSurvey::decode(b.clone().into()).is_err());
        b[20..24].copy_from_slice(&8u32.to_le_bytes());
        b.truncate(HEADER + 8 * 12 * 8 * 4);
        seal(&mut b);
        let old = GroundSurvey::decode(b.into()).unwrap();
        assert_eq!(old.layers(), 8);
        assert_eq!(old.cell(0, 0, 7), Some([11, 34, 157, 176]));
        assert_eq!(old.cell(0, 0, 8), None);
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
