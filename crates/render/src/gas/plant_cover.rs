//! Contact shadow and litter from the living understory. A stamp can span
//! tile boundaries. Paint the receiving pages from surviving roots so a
//! blast can remove a stamp without erasing any of its neighbours.
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use std::collections::BTreeSet;
use std::sync::Arc;

pub const TILE: i32 = 320; // decimetres
const PITCH: i32 = 4;
const N: usize = (TILE / PITCH) as usize;
const ROW: usize = N * 2;

#[derive(Clone)]
pub struct PlantCover {
    tiles: [usize; 2],
    pages: Vec<Arc<[u8]>>,
}

fn neighbours([x, z]: [i32; 2]) -> impl Iterator<Item = [i32; 2]> {
    (z - 1..=z + 1).flat_map(move |v| (x - 1..=x + 1).map(move |u| [u, v]))
}

impl PlantCover {
    pub fn new(size: [u32; 2]) -> Self {
        let tiles = size.map(|v| v.div_ceil(TILE as u32) as usize);
        Self {
            tiles,
            pages: vec![Arc::from(vec![0; ROW * N]); tiles[0] * tiles[1]],
        }
    }

    /// The callback supplies the living roots of the specified source tile.
    /// A frame with no changes shares every page with the render world.
    pub fn repaint(&mut self, changed: &[[i32; 2]], mut visit: impl FnMut([i32; 2], &mut Bed<'_>)) {
        let [nx, nz] = self.tiles;
        for coord in changed
            .iter()
            .copied()
            .flat_map(neighbours)
            .collect::<BTreeSet<_>>()
        {
            let [x, z] = coord.map(|v| v as usize);
            if x >= nx || z >= nz {
                continue;
            }
            let mut pixels = vec![0; ROW * N];
            let mut bed = Bed {
                corner: coord.map(|v| v * TILE),
                pixels: &mut pixels,
            };
            for source in neighbours(coord) {
                visit(source, &mut bed);
            }
            let page = &mut self.pages[z * nx + x];
            if page.as_ref() != pixels.as_slice() {
                *page = pixels.into();
            }
        }
    }

    fn extent(&self) -> Extent3d {
        let [width, height] = self.tiles.map(|n| (n * N) as u32);
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        }
    }

    fn packed(&self) -> Vec<u8> {
        let width = self.tiles[0] * ROW;
        let mut pixels = vec![0; self.pages.len() * ROW * N];
        for (i, page) in self.pages.iter().enumerate() {
            let start = (i / self.tiles[0]) * N * width + (i % self.tiles[0]) * ROW;
            for (j, row) in page.chunks_exact(ROW).enumerate() {
                pixels[start + j * width..start + j * width + ROW].copy_from_slice(row);
            }
        }
        pixels
    }
}

pub struct Bed<'a> {
    corner: [i32; 2],
    pixels: &'a mut [u8],
}

impl Bed<'_> {
    /// R = tight, soft occlusion. G = wider transition to broken straw.
    /// All samples at texel centres, including the pair across a seam.
    pub fn root(&mut self, [x, _, z]: [i32; 3], radius: f32, woody: bool) {
        let [ox, oz] = self.corner;
        let scale = 1. / PITCH as f32;
        let x = ((x - ox) as f32 + 0.5) * scale;
        let z = ((z - oz) as f32 + 0.5) * scale;
        let contact = (1.42 * radius + 1.6).clamp(4.5, 23.) * scale;
        let fringe = (2.31 * radius + 5.9).clamp(8., 39.) * scale;
        let n = N as f32;
        if x < -fringe || z < -fringe || x > n + fringe || z > n + fringe {
            return;
        }
        let span = |v: f32| (v - fringe).max(0.) as usize..(v + fringe).ceil().min(n) as usize;
        let (shade, litter) = if woody { (240., 174.) } else { (142., 130.) };
        let core = 1. / (contact * contact);
        let edge = 1. / (fringe * fringe);
        for j in span(z) {
            let dz = j as f32 + 0.5 - z;
            for i in span(x) {
                let dx = i as f32 + 0.5 - x;
                let d2 = dx * dx + dz * dz;
                let f = 1. - d2 * edge;
                if f <= 0. {
                    continue;
                }
                let c = (1. - d2 * core).max(0.);
                let off = j * ROW + i * 2;
                self.pixels[off] = self.pixels[off].max((shade * c * c) as u8);
                let old = self.pixels[off + 1];
                let add = (litter * f * f) as u16;
                self.pixels[off + 1] = old + ((((255 - old) as u16) * add + 127) / 255) as u8;
            }
        }
    }
}

pub(super) struct Gpu {
    texture: Texture,
    pub(super) view: TextureView,
    installed: Option<Arc<PlantCover>>,
}

impl Gpu {
    pub(super) fn new(
        device: &RenderDevice,
        queue: &RenderQueue,
        cover: Option<&Arc<PlantCover>>,
    ) -> Self {
        let desc = TextureDescriptor {
            label: Some("understory contact and litter"),
            size: cover.map_or(
                Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                |c| c.extent(),
            ),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rg8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        };
        let pixels = cover.map_or_else(|| vec![0, 0], |c| c.packed());
        let texture =
            device.create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, &pixels);
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self {
            texture,
            view,
            installed: cover.cloned(),
        }
    }

    pub(super) fn prepare(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        next: Option<&Arc<PlantCover>>,
    ) {
        let (before, after) = match (&self.installed, next) {
            (None, None) => return,
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return,
            (Some(a), Some(b)) if a.tiles == b.tiles => (a, b),
            _ => {
                *self = Self::new(device, queue, next);
                return;
            }
        };
        for (i, (a, b)) in before.pages.iter().zip(&after.pages).enumerate() {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            let origin = Origin3d {
                x: ((i % after.tiles[0]) * N) as u32,
                y: ((i / after.tiles[0]) * N) as u32,
                z: 0,
            };
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin,
                    aspect: TextureAspect::All,
                },
                b,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW as u32),
                    rows_per_image: None,
                },
                Extent3d {
                    width: N as u32,
                    height: N as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.installed = Some(after.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(v: &PlantCover, x: usize, z: usize) -> [u8; 2] {
        let start = 2 * (z * N * v.tiles[0] + x);
        v.packed()[start..start + 2].try_into().unwrap()
    }

    #[test]
    fn corner_root_reaches_all_four_pages_and_has_no_ghost_after_damage() {
        let mut v = PlantCover::new([900, 740]);
        assert_eq!(v.tiles, [3, 3]);
        let draw = |tile: [i32; 2], b: &mut Bed<'_>| {
            if tile == [0, 0] {
                b.root([319, 27, 319], 8., true);
            }
        };
        v.repaint(&[[0, 0]], draw);
        let before = v.clone();
        let mut area = 0;
        for i in [N - 1, N] {
            for j in [N - 1, N] {
                let [r, g] = at(&v, i, j);
                assert!(r > 190 && g > 155, "gap at {i} {j} {r} {g}");
                assert_eq!(at(&v, i, j), at(&v, j, i));
                area += r as i32;
            }
        }
        assert!(area > 820);
        assert_eq!(at(&v, 0, N), [0, 0]);
        v.repaint(&[[0, 0], [0, 0]], draw);
        assert!(v
            .pages
            .iter()
            .zip(&before.pages)
            .all(|(a, b)| Arc::ptr_eq(a, b)));
        v.repaint(&[[0, 0]], |_, _| {});
        assert!(v.packed().iter().all(|&x| x == 0));
        assert_eq!(
            v.pages
                .iter()
                .zip(&before.pages)
                .filter(|(a, b)| !Arc::ptr_eq(a, b))
                .count(),
            4
        );
        assert_ne!(at(&before, N, N), [0, 0]);
    }

    #[test]
    fn clearing_one_source_preserves_overlapping_root_and_irregular_edges() {
        let mut v = PlantCover::new([968, 560]);
        let mut expected = v.clone();
        let survivor = |tile: [i32; 2], b: &mut Bed<'_>| {
            if tile == [1, 0] {
                b.root([324, 27, 100], 6., false);
            }
            if tile == [3, 1] {
                b.root([966, 41, 550], 11., true);
            }
        };
        v.repaint(&[[0, 0], [1, 0], [3, 1]], |tile, b| {
            if tile == [0, 0] {
                b.root([319, 27, 100], 9., true);
            }
            survivor(tile, b);
        });
        expected.repaint(&[[1, 0], [3, 1]], survivor);
        assert_ne!(at(&v, N - 1, 24), at(&expected, N - 1, 24));
        v.repaint(&[[0, 0]], survivor);
        assert_ne!(at(&v, N - 1, 24), [0, 0]);
        assert_ne!(at(&v, 241, 137), [0, 0]);
        assert_eq!(v.packed(), expected.packed());
    }

    #[test]
    fn blank_survey_shares_empty_storage_and_litter_extends_further_than_contact() {
        let mut v = PlantCover::new([10000, 10000]);
        assert_eq!((v.extent().width, v.extent().height), (2560, 2560));
        assert!(v.pages.iter().all(|p| Arc::ptr_eq(p, &v.pages[0])));
        v.repaint(&[[0, 0]], |tile, b| {
            if tile == [0, 0] {
                b.root([42, 6, 42], 7., true);
            }
        });
        assert!(v.pages[0][10 * ROW + 10 * 2] > 200);
        assert_eq!(v.pages[0][10 * ROW + 14 * 2], 0);
        assert!(v.pages[0][10 * ROW + 14 * 2 + 1] > 0);
        assert!(v.pages[1].iter().all(|&x| x == 0));
    }
}
