//! Source of low mist, in fixed map coordinates. A humid valley affects
//! an air column, even when its water is hidden from the camera by a hill.

use super::*;
use modding::ground_survey::PITCH;
use render::ground_survey::{GroundSurvey, FLOODPLAIN_LAYERS, RIDGE_LAYERS};
use std::sync::Arc;

const STRIDE: usize = 4;
const CELL: f32 = (PITCH as usize * STRIDE) as f32;

// The bank, floodplain and soil all describe the same water. Taking their
// sum would count one wet location several times. A dry wash alone is weak.
fn source(moisture: u8, bank: u8, wash: u8, marsh: u8) -> f32 {
    let soil = (f32::from(moisture.saturating_sub(54)) * 1.6).min(180.);
    soil.max(f32::from(bank))
        .max(f32::from(wash) * 0.55)
        .max(f32::from(marsh) * 0.89)
}

fn filter(grid: &mut [u8], width: usize, height: usize) {
    // One binomial pass along each axis. A single wet cell has a broad,
    // continuous influence, but never produces an opaque wall of mist.
    let mut tmp = vec![0u8; grid.len()];
    let smooth = |a: u8, b: u8, c: u8, d: u8, e: u8| {
        let v =
            u16::from(a) + 4 * u16::from(b) + 6 * u16::from(c) + 4 * u16::from(d) + u16::from(e);
        ((v + 8) >> 4) as u8
    };
    for z in 0..height {
        for x in 0..width {
            let at = |i: usize| grid[i.min(height - 1) * width + x];
            tmp[z * width + x] = smooth(
                at(z.saturating_sub(2)),
                at(z.saturating_sub(1)),
                at(z),
                at(z + 1),
                at(z + 2),
            );
        }
    }
    for (row, out) in tmp.chunks_exact(width).zip(grid.chunks_exact_mut(width)) {
        for (x, v) in out.iter_mut().enumerate() {
            let at = |i: usize| row[i.min(width - 1)];
            *v = smooth(
                at(x.saturating_sub(2)),
                at(x.saturating_sub(1)),
                at(x),
                at(x + 1),
                at(x + 2),
            );
        }
    }
}

fn gather(s: &GroundSurvey) -> ([usize; 2], Vec<u8>) {
    let [nx, nz] = s.grid().map(|d| d as usize);
    let [w, d] = [nx, nz].map(|n| n.div_ceil(STRIDE));
    let bytes = s.pixels();
    let stride = nx * nz * 4;
    let wetland = RIDGE_LAYERS as usize * stride;
    let mut mask = Vec::with_capacity(w * d);
    for z in 0..d {
        for x in 0..w {
            let mut sum = 0f32;
            let mut peak = 0f32;
            for dz in 0..STRIDE {
                let row = (z * STRIDE + dz).min(nz - 1) * nx;
                for dx in 0..STRIDE {
                    let i = 4 * (row + (x * STRIDE + dx).min(nx - 1));
                    let value = source(
                        bytes[i + 2 * stride + 2],
                        bytes[i + 3 * stride + 2],
                        bytes[i + 3 * stride + 3],
                        bytes[i + wetland + 1],
                    );
                    sum += value;
                    peak = peak.max(value);
                }
            }
            // Preserve narrow tributaries that only cover part of a cell.
            mask.push((0.55 * peak + 0.45 * sum / (STRIDE * STRIDE) as f32).round() as u8);
        }
    }
    filter(&mut mask, w, d);
    ([w, d], mask)
}

pub(super) struct Basins {
    map: Option<Arc<GroundSurvey>>,
    pub(super) view: TextureView,
    pub(super) uv: Vec4,
}

impl Basins {
    pub(super) fn new(
        device: &RenderDevice,
        queue: &RenderQueue,
        map: Option<&Arc<GroundSurvey>>,
    ) -> Self {
        let ([width, height], data) = match map {
            None => ([1, 1], vec![0u8]),
            Some(s) => gather(s),
        };
        let tex = device.create_texture_with_data(
            queue,
            &TextureDescriptor {
                label: Some("basin moisture"),
                size: Extent3d {
                    width: width as u32,
                    height: height as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::R8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            },
            TextureDataOrder::MipMajor,
            &data,
        );
        Self {
            map: map.cloned(),
            view: tex.create_view(&TextureViewDescriptor::default()),
            uv: map.map_or(Vec4::ZERO, |s| {
                Vec4::new(
                    1. / (width as f32 * CELL),
                    1. / (height as f32 * CELL),
                    s.size[0] as f32,
                    s.size[1] as f32,
                )
            }),
        }
    }

    pub(super) fn sync(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        gas: &GasInput,
    ) -> bool {
        let map = gas
            .ground_survey
            .as_ref()
            .filter(|s| gas.params.world_quality.z > 1.5 && s.layers() >= FLOODPLAIN_LAYERS);
        match (self.map.as_ref(), map) {
            (None, None) => return false,
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return false,
            _ => (),
        }
        *self = Self::new(device, queue, map);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn one_water_source_has_one_weight() {
        assert_eq!(source(0, 0, 0, 0), 0.);
        assert_eq!(source(255, 255, 255, 255), 255.);
        assert_eq!(source(255, 0, 0, 0), 180.);
        assert!(source(0, 0, 255, 0) < source(0, 0, 0, 255));
    }

    #[test]
    fn a_narrow_pool_fades_in_both_axes_without_tiling_the_border() {
        let mut a = vec![0; 7 * 5];
        a[14] = 255;
        filter(&mut a, 7, 5);
        assert!(a[14] > a[15] && a[15] > a[16] && a[16] > 0);
        assert_eq!(a[0], a[28]);
        assert!(a[0] < a[7] && a[7] < a[14]);
        assert!(a.chunks_exact(7).all(|row| row[3..] == [0; 4]));
        let mut single = [91u8];
        filter(&mut single, 1, 1);
        assert_eq!(single, [91u8]);
    }

    #[test]
    fn proving_ground_mist_is_local_to_low_wet_ground() {
        let file = include_bytes!("../../../../../../data/asset-studio/world/range-ground.bin");
        let s = GroundSurvey::decode(Cow::Borrowed(file)).unwrap();
        let ([w, h], data) = gather(&s);
        assert_eq!([w, h], [157, 157]);
        assert_eq!(data.len(), w * h);
        let cell = PITCH as usize * STRIDE;
        let sample = |x: usize, z: usize| data[z / cell * w + x / cell];
        let base = sample(1468, 1368);
        let near = sample(3574, 4238);
        let pond = sample(4968, 3798);
        let dry = sample(5560, 3780);
        assert!(
            near.saturating_sub(base) > 64 && pond.saturating_sub(dry) > 64,
            "base {base} lowland {near} deep {pond} range {dry}"
        );
        assert_eq!(sample(9999, 9999), data[data.len() - 1]);
    }
}
