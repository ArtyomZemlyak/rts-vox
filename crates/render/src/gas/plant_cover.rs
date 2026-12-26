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

/// On open terrain the root shadow follows the actual first leaf fan. Fallen
/// material is displaced down the local slope. Positions, widths and grade are
/// in world decimetres and use the exact same seed and field as the cards.
#[derive(Clone, Copy)]
pub struct Fan {
    pub across: bevy::math::Vec2,
    pub grade: bevy::math::Vec2,
}

struct Drift {
    across: bevy::math::Vec2,
    flow: bevy::math::Vec2,
    stretch: f32,
    shift: f32,
    curl: f32,
}

impl Drift {
    fn new(fan: Fan) -> Self {
        let across = fan.across.try_normalize().unwrap_or(bevy::math::Vec2::X);
        let slope = fan.grade.length().clamp(0., 0.9);
        let flow = (across * 0.12 - fan.grade)
            .try_normalize()
            .unwrap_or(across);
        Self {
            across,
            flow,
            stretch: 1.17 + 0.32 * slope,
            shift: 0.36 * slope,
            curl: 0.35 * flow.perp_dot(across),
        }
    }

    /// The two radii are independent. An area-preserving stretch and a
    /// transverse shear redistribute litter without adding more on slopes.
    fn distances(&self, x: f32, z: f32, inv_fringe: f32) -> (f32, f32) {
        let delta = bevy::math::Vec2::new(x, z);
        let major = delta.dot(self.across);
        let minor = delta.perp_dot(self.across);
        let u = (delta.dot(self.flow) * inv_fringe - self.shift) / self.stretch;
        let v = self.flow.perp_dot(delta) * inv_fringe * self.stretch + self.curl * u * u;
        (major * major * 0.64 + minor * minor * 1.5625, u * u + v * v)
    }
}

pub struct Bed<'a> {
    corner: [i32; 2],
    pixels: &'a mut [u8],
}

impl Bed<'_> {
    /// R = tight, soft occlusion. G = wider transition to broken straw.
    /// All samples at texel centres, including the pair across a seam.
    pub fn root(&mut self, base: [i32; 3], radius: f32, woody: bool) {
        self.stamp(base, radius, woody, None::<fn() -> Fan>);
    }

    pub fn slope_root(
        &mut self,
        base: [i32; 3],
        radius: f32,
        woody: bool,
        fan: impl FnOnce() -> Fan,
    ) {
        self.stamp(base, radius, woody, Some(fan));
    }

    fn stamp(
        &mut self,
        [x, _, z]: [i32; 3],
        radius: f32,
        woody: bool,
        fan: Option<impl FnOnce() -> Fan>,
    ) {
        let [ox, oz] = self.corner;
        let scale = 1. / PITCH as f32;
        // Express both centre and texel in the same page-local coordinate
        // system. No noise based on page index or order of installation.
        let x = ((x - ox) as f32 + 0.5) * scale;
        let z = ((z - oz) as f32 + 0.5) * scale;
        let (contact, fringe) = match (fan.is_some(), woody) {
            (false, _) => (
                (1.42 * radius + 1.6).clamp(4.5, 23.),
                (2.31 * radius + 5.9).clamp(8., 39.),
            ),
            (true, true) => (
                (1.04 * radius + 1.6).clamp(4.5, 20.),
                (1.80 * radius + 4.2).clamp(8., 32.),
            ),
            (true, false) => (
                (0.74 * radius + 1.6).clamp(4., 13.),
                (1.32 * radius + 4.).clamp(7., 22.),
            ),
        };
        let contact = contact * scale;
        let fringe = fringe * scale;
        // At most stretch + shift + |curl| radii. Reject neighbouring pages
        // before texture lookups and trigonometry, then tighten the bounds.
        let reach = if fan.is_some() { fringe * 2.14 } else { fringe };
        let n = N as f32;
        if x < -reach || z < -reach || x > n + reach || z > n + reach {
            return;
        }
        let drift = fan.map(|make| Drift::new(make()));
        let span = |v: f32, component: usize| {
            let (centre, extent) = if let Some(d) = &drift {
                let along = d.flow[component];
                let across = d.flow[1 - component];
                let a = along * d.stretch;
                let b = across / d.stretch;
                let size = (a * a + b * b).sqrt() + (across * d.curl).abs();
                let offset = along * fringe * d.shift;
                (
                    v + offset,
                    (fringe * size).max(1.25 * contact + offset.abs()),
                )
            } else {
                (v, fringe)
            };
            (centre - extent).max(0.) as usize..(centre + extent).ceil().min(n) as usize
        };
        let (shade, litter) = if woody { (240., 174.) } else { (142., 130.) };
        let core = 1. / (contact * contact);
        let edge = 1. / (fringe * fringe);
        let inv_fringe = 1. / fringe;
        let columns = span(x, 0);
        for j in span(z, 1) {
            let dz = j as f32 + 0.5 - z;
            for i in columns.clone() {
                let dx = i as f32 + 0.5 - x;
                let (d2, edge_d2) = if let Some(d) = &drift {
                    d.distances(dx, dz, inv_fringe)
                } else {
                    let d2 = dx * dx + dz * dz;
                    (d2, d2 * edge)
                };
                let f = (1. - edge_d2).max(0.);
                let c = (1. - d2 * core).max(0.);
                if f <= 0. && c <= 0. {
                    continue;
                }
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
    fn litter_flows_downhill_but_contact_stays_on_the_stem_and_damage_clears_all_pages() {
        use bevy::math::Vec2;
        let mut v = PlantCover::new([640, 640]);
        let draw = |v: &mut PlantCover, cell, grade| {
            v.repaint(&[[0, 0]], |tile, bed| {
                if tile == [0, 0] {
                    bed.slope_root([cell, 33, cell], 15., true, || Fan {
                        across: Vec2::Y,
                        grade,
                    });
                }
            });
        };
        let width = 2 * N;
        let sample = |data: &[u8], x: usize, z: usize| {
            let at = 2 * (width * z + x);
            [data[at], data[at + 1]]
        };
        draw(&mut v, 319, Vec2::new(-0.74, 0.));
        let seam = v.packed();
        let mut mass = [0.; 2];
        let mut moment = [0.; 2];
        for z in 0..width {
            for x in 0..width {
                let pixel = sample(&seam, x, z);
                for i in 0..2 {
                    let level = f32::from(pixel[i]);
                    mass[i] += level;
                    moment[i] += level * ((x as f32 + 0.5) * 4. - 319.5);
                }
            }
        }
        assert!((moment[0] / mass[0]).abs() < 0.3);
        assert!(moment[1] / mass[1] > 6., "litter should collect downslope");
        assert!(v.pages.iter().all(|p| p.iter().any(|&v| v != 0)));
        assert!(sample(&seam, 79, 76)[0] > sample(&seam, 76, 79)[0]);
        let mut control = PlantCover::new([640, 640]);
        draw(&mut control, 159, Vec2::new(-0.74, 0.));
        let centred = control.packed();
        for j in 20..60 {
            for i in 20..60 {
                assert_eq!(sample(&centred, i, j), sample(&seam, i + 40, j + 40));
            }
        }
        draw(&mut control, 159, Vec2::ZERO);
        let flat: f32 = control.packed().chunks_exact(2).map(|p| p[1] as f32).sum();
        assert!((flat / mass[1] - 1.).abs() < 0.03);
        v.repaint(&[[0, 0]], |_, _| {});
        assert!(v.packed().iter().all(|&x| x == 0));
    }

    #[test]
    fn far_page_never_projects_a_root_and_overlapping_fans_survive_reevaluation() {
        use bevy::math::Vec2;
        let mut cover = PlantCover::new([640, 320]);
        let mut prepared = 0;
        cover.repaint(&[[0, 0]], |source, bed| {
            if source == [0, 0] {
                bed.slope_root([72, 20, 72], 6., false, || {
                    prepared += 1;
                    Fan {
                        across: Vec2::X,
                        grade: Vec2::new(0.12, 0.),
                    }
                });
            }
        });
        assert_eq!(prepared, 1);
        let before = cover.packed();
        let extra = |source, bed: &mut Bed<'_>| {
            if source == [0, 0] {
                for axis in [Vec2::Y, Vec2::X] {
                    bed.slope_root([72, 20, 72], 6., false, || Fan {
                        across: axis,
                        grade: Vec2::new(0.12, 0.),
                    });
                }
            }
        };
        cover.repaint(&[[0, 0]], extra);
        let after = cover.clone();
        let data = after.packed();
        assert!(before
            .chunks_exact(2)
            .zip(data.chunks_exact(2))
            .any(|(a, b)| b[1] > a[1]));
        cover.repaint(&[[0, 0]], extra);
        assert!(cover
            .pages
            .iter()
            .zip(&after.pages)
            .all(|(a, b)| Arc::ptr_eq(a, b)));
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
