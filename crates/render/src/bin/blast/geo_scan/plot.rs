//! Two bounded ImageNodes, one texture upload per chart change. Both axes X
//! share sample centres. The chart north matches the radar (negative Z).
use super::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

type Rgb = [u8; 3];
const PITCH: usize = 8;
const THIRD: usize = 64;
const INK: Rgb = [8, 20, 29];
const LINE: Rgb = [88, 136, 151];
const WHITE: Rgb = [242, 253, 255];
const CYAN: Rgb = [124, 219, 237];

struct Raster {
    w: usize,
    h: usize,
    pixels: Vec<u8>,
}

impl Raster {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            pixels: [INK[0], INK[1], INK[2], 255].repeat(w * h),
        }
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: Rgb) {
        for row in y..(y + h).min(self.h) {
            let from = (row * self.w + x.min(self.w)) * 4;
            let to = (row * self.w + (x + w).min(self.w)) * 4;
            for pixel in self.pixels[from..to].chunks_exact_mut(4) {
                pixel[..3].copy_from_slice(&rgb);
            }
        }
    }

    fn image(self) -> Image {
        let mut image = Image::new(
            Extent3d {
                width: self.w as u32,
                height: self.h as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            self.pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = bevy::image::ImageSampler::nearest();
        image
    }

    fn bracket(&mut self, x: usize, y: usize) {
        for (r, color) in [(12, INK), (10, WHITE)] {
            for dx in [0, 2 * r] {
                for dy in [0, 2 * r] {
                    let x0 = (x + dx).saturating_sub(r);
                    let y0 = (y + dy).saturating_sub(r);
                    self.rect(
                        x0.saturating_sub(if dx == 0 { 0 } else { 6 }),
                        y0,
                        8,
                        2,
                        color,
                    );
                    self.rect(
                        x0,
                        y0.saturating_sub(if dy == 0 { 0 } else { 6 }),
                        2,
                        8,
                        color,
                    );
                }
            }
        }
    }
}

fn shade(rgb: Rgb, strength: f32) -> Rgb {
    std::array::from_fn(|i| (INK[i] as f32 * (1.0 - strength) + rgb[i] as f32 * strength) as u8)
}

fn ore(mat: u16) -> Rgb {
    stratum_rgb(mat).map(|v| (v * 255.0).round() as u8)
}

fn signal(view: View, col: &Column) -> f32 {
    let edge = (view.grid.side / 2) as f32 * view.grid.step as f32;
    1.0 - 0.65 * smoothstep(view.clear, edge, col.dist)
}

fn plan(view: View) -> Raster {
    let grid = view.grid;
    let size = grid.side * PITCH;
    let mut image = Raster::new(size, size);
    for i in 0..grid.columns.len() {
        let x = i % grid.side * PITCH;
        let y = i / grid.side * PITCH;
        let Some(col) = view.visible(i) else {
            // No data is visually distinct from rock without a coherent seam.
            image.rect(x + 3, y + 3, 2, 2, [25, 45, 54]);
            continue;
        };
        let strength = signal(view, col);
        let mut stripes = [[0; 3]; 3];
        let mut n = 0;
        for (mat, bed) in view.beds(i, *col) {
            if view.slice.includes(grid.layers(col.surface, bed)) {
                stripes[n] = shade(ore(mat), strength);
                n += 1;
            }
        }
        let base = shade([37, 61, 72], strength);
        image.rect(x, y, PITCH - 1, PITCH - 1, base);
        // Share the square in true top-to-bottom order. No brightest-layer
        // winner obscures the smaller seam underneath it.
        for (j, color) in stripes.iter().take(n).enumerate() {
            let from = j * PITCH / n;
            let to = (j + 1) * PITCH / n;
            image.rect(x, y + from, PITCH - 1, to - from, *color);
        }
    }
    let center = size / 2;
    let core = view.clear / grid.step as f32 * PITCH as f32;
    for i in 0..180 {
        if i % 3 == 2 {
            continue;
        }
        let a = i as f32 * std::f32::consts::TAU / 180.0;
        image.rect(
            (center as f32 + core * a.cos()) as usize,
            (center as f32 + core * a.sin()) as usize,
            2,
            2,
            CYAN,
        );
    }
    let y = view.row() * PITCH + PITCH / 2;
    for x in (0..size).step_by(12) {
        image.rect(x, y - 2, 8, 4, INK);
        image.rect(x, y - 1, 8, 2, WHITE);
    }
    // The beacon stays fixed at the plan centre as the probe moves.
    image.rect(center - 5, center - 5, 10, 10, INK);
    image.rect(center - 3, center - 3, 6, 6, CYAN);
    if let Some(i) = view.focus {
        image.bracket(i % grid.side * PITCH + PITCH / 2, y);
    }
    image
}

fn section(view: View) -> Raster {
    let grid = view.grid;
    let size = grid.side * PITCH;
    let mut image = Raster::new(size, THIRD * 3);
    let at = |depth: i32| depth.max(0) as usize * THIRD / grid.interval as usize;
    for x in 0..grid.side {
        let i = view.row() * grid.side + x;
        let Some(col) = view.visible(i) else { continue };
        let left = x * PITCH;
        let strength = signal(view, col);
        let bottom = at(col.surface).min(image.h);
        image.rect(left, 0, PITCH - 1, bottom, shade([39, 62, 73], strength));
        for (mat, bed) in view.beds(i, *col) {
            let top = at(col.surface - bed.y_hi);
            let base = at(col.surface - bed.y_lo);
            for y in top..base.max(top + 1) {
                let active = view.slice == Slice::All || Slice::LEVELS[y / THIRD] == view.slice;
                let rgb = shade(ore(mat), strength * if active { 1.0 } else { 0.28 });
                image.rect(left, y, PITCH, 1, rgb);
            }
        }
        image.rect(left, 0, PITCH, 2, CYAN);
    }
    for i in 1..3 {
        for x in (0..size).step_by(10) {
            image.rect(x, i * THIRD, 6, 2, LINE);
        }
    }
    if view.slice != Slice::All {
        let start = (view.slice as usize - 1) * THIRD;
        for y in [start, start + THIRD - 2] {
            image.rect(0, y, size, 2, CYAN);
        }
    }
    if let Some(i) = view.focus {
        let x = i % grid.side * PITCH;
        for pos in [x, x + PITCH] {
            image.rect(pos.saturating_sub(1), 0, 3, image.h, INK);
            image.rect(pos, 0, 2, image.h, WHITE);
        }
    }
    image
}

pub(super) fn render(view: View, chart: Chart) -> Image {
    match chart {
        Chart::Plan => plan(view),
        Chart::Section => section(view),
    }
    .image()
}
