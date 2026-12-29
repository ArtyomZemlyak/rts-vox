//! Read-only chunk surfaces of authoritative finite-volume water.
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use super::*;
use render::gas::WaterPublication;
use bevy::platform::collections::{HashMap, HashSet};
use sim_core::blast::water::{Water, MESH_SIDE};
use std::collections::{BTreeMap, BTreeSet};
type Chunk = [u32; 3];
type Region = [u32; 3];
/// Group `4x4x4` water chunks (`32^3` world voxels) per draw call so splashes
/// only re-merge and upload their local region instead of the entire lake.
const REGION_CHUNKS_SHIFT: u32 = 2;
const FRAME_CHUNK_BUDGET: usize = 64;
const FRAME_QUAD_BUDGET: usize = 4096;
// Share initial construction with the ordinary startup frames. Live views
// may spend a little longer on meshing, but never drain a whole large lake
// synchronously. Automated captures retain deterministic per-frame budgets.
const STARTUP_MESH_TIME: std::time::Duration = std::time::Duration::from_millis(3);
const STARTUP_BATCHES: usize = 8;
const WAVE_MAP_SIDE: usize = 128;
const WAVE_MAP_MIPS: u32 = 4;
const WAVE_UV_SCALE: f32 = 1.0 / 24.0;
#[inline]
fn region_of(chunk: Chunk) -> Region {
    [
        chunk[0] >> REGION_CHUNKS_SHIFT,
        chunk[1] >> REGION_CHUNKS_SHIFT,
        chunk[2] >> REGION_CHUNKS_SHIFT,
    ]
}
#[derive(Component)]
pub struct Surface;
struct RegionBatch {
    entity: Entity,
    mesh: Handle<Mesh>,
    empty: bool,
}
enum ChunkSurf {
    Full(MeshBuf),
    Optical(Vec<[f32; 4]>),
}
impl ChunkSurf {
    #[inline]
    fn quad_count(&self) -> usize {
        match self {
            Self::Full(b) => b.pos.len() / 4,
            Self::Optical(c) => c.len() / 4,
        }
    }
}
#[derive(Default)]
pub struct Cache {
    generation: Option<u64>,
    water_revision: u64,
    has_pending: bool,
    paused: bool,
    optical: bool,
    switching: bool,
    /// Unvisited chunks present at generation or view change. A moving
    /// shoreline may dirty an already sampled chunk on every physics tick.
    /// Such edits stay on the normal refresh queue, never extend this set.
    first_surface: HashSet<Chunk>,
    cursor: Option<Chunk>,
    chunks: HashMap<Chunk, (u64, ChunkSurf)>,
    region_chunks: BTreeMap<Region, BTreeSet<Chunk>>,
    seen_chunks: HashSet<Chunk>,
    pending_scratch: Vec<(Chunk, u64)>,
    removed_scratch: Vec<Chunk>,
    regions: BTreeMap<Region, RegionBatch>,
    material: Option<Handle<StandardMaterial>>,
    wave_normal_map: Option<Handle<Image>>,
    wave_step: Option<i32>,
    wave_slopes: Vec<[f32; 2]>,
    metric_material: Option<Handle<StandardMaterial>>,
    metric: u8,
    metric_tick: u32,
    section: Option<(usize, i32, bool)>,
}

#[inline]
pub(super) fn water_sim_time(scene: &Scene) -> f32 {
    fire::timeline::seconds(scene.sim.tick, scene.visual_fraction())
}

/// First liquid cell reachable from a hull or spray probe. Read the live
/// occupancy, including edited bridge spans. A newly placed solid can
/// still contain water while the bounded displacement queue catches up.
#[inline]
pub(super) fn exposed_water_cell(
    world: &voxel::World,
    water: &Water,
    pos: Vec3,
    up: i32,
    down: i32,
) -> Option<IVec3> {
    if water.is_empty() {
        return None;
    }
    let q = pos.floor().as_ivec3();
    for dy in (-down..=up).rev() {
        let p = q + IVec3::Y * dy;
        if p.min_element() < 0 {
            break;
        }
        let [x, y, z] = p.as_uvec3().to_array();
        if world.solid(x, y, z) {
            return None;
        }
        if water.amount([x, y, z]) > 0 {
            return Some(p);
        }
    }
    None
}

/// Blast proximity uses the entire column, including covered water.
#[inline]
pub(super) fn has_water_in_column(water: &Water, pos: Vec3, up: i32, down: i32) -> bool {
    if water.is_empty() {
        return false;
    }
    let q = pos.floor().as_ivec3();
    for dy in -down..=up {
        let p = q + IVec3::Y * dy;
        if p.min_element() >= 0 && water.amount(p.as_uvec3().to_array()) > 0 {
            return true;
        }
    }
    false
}

/// Multi-frequency crossing gravity + capillary wave normal pyramid (`128..16`).
/// Driven strictly by simulation time so water ripples freeze 100% on pause.
fn fill_wave_normal_pyramid(sim_time: f32, out: &mut Vec<u8>, slopes: &mut Vec<[f32; 2]>) {
    // `(freq_u, freq_v, temporal_speed, slope_amp)` with integer tile frequencies
    // so the normal map wraps seamlessly across `ImageAddressMode::Repeat`.
    const TRAINS: [(i32, i32, f32, f32); 6] = [
        (2, 1, 1.35, 0.135),
        (-1, 3, 1.85, 0.115),
        (4, -2, 2.55, 0.085),
        (3, 5, -2.95, 0.068),
        (-6, 4, 3.80, 0.048),
        (7, -8, -4.60, 0.034),
    ];
    let inv_n = std::f32::consts::TAU / WAVE_MAP_SIDE as f32;
    let mut cos_u = [[0.0f32; WAVE_MAP_SIDE]; TRAINS.len()];
    let mut sin_u = [[0.0f32; WAVE_MAP_SIDE]; TRAINS.len()];
    let mut cos_v = [[0.0f32; WAVE_MAP_SIDE]; TRAINS.len()];
    let mut sin_v = [[0.0f32; WAVE_MAP_SIDE]; TRAINS.len()];
    for (ti, &(ku, kv, speed, _)) in TRAINS.iter().enumerate() {
        let wt = sim_time * speed;
        for i in 0..WAVE_MAP_SIDE {
            let au = i as f32 * (ku as f32 * inv_n) + wt;
            let av = i as f32 * (kv as f32 * inv_n);
            cos_u[ti][i] = au.cos();
            sin_u[ti][i] = au.sin();
            cos_v[ti][i] = av.cos();
            sin_v[ti][i] = av.sin();
        }
    }

    let mut total_bytes = 0usize;
    let mut s = WAVE_MAP_SIDE;
    for _ in 0..WAVE_MAP_MIPS {
        total_bytes += s * s * 4;
        s >>= 1;
    }
    out.clear();
    out.reserve(total_bytes);
    slopes.clear();
    slopes.reserve(WAVE_MAP_SIDE * WAVE_MAP_SIDE);

    for y in 0..WAVE_MAP_SIDE {
        for x in 0..WAVE_MAP_SIDE {
            let mut dx = 0.0f32;
            let mut dz = 0.0f32;
            for (ti, &(ku, kv, _, amp)) in TRAINS.iter().enumerate() {
                // cos(au + av) = cos(au)*cos(av) - sin(au)*sin(av)
                let c = cos_u[ti][x] * cos_v[ti][y] - sin_u[ti][x] * sin_v[ti][y];
                // Steepened trochoidal harmonic sin(2*(au + av)) -> 2*sin*cos derivative
                let s = sin_u[ti][x] * cos_v[ti][y] + cos_u[ti][x] * sin_v[ti][y];
                let d_wave = (c + 0.36 * (c * c - s * s)) * amp;
                dx += d_wave * (ku as f32 * 0.28);
                dz += d_wave * (kv as f32 * 0.28);
            }
            slopes.push([dx, dz]);
            let inv_len = (dx * dx + dz * dz + 1.0).sqrt().recip();
            let nx = (-dx * inv_len * 0.5 + 0.5).clamp(0.0, 1.0);
            let ny = (-dz * inv_len * 0.5 + 0.5).clamp(0.0, 1.0);
            let nz = (inv_len * 0.5 + 0.5).clamp(0.5, 1.0);
            out.extend_from_slice(&[
                (nx * 255.0).round() as u8,
                (ny * 255.0).round() as u8,
                (nz * 255.0).round() as u8,
                255,
            ]);
        }
    }

    let mut side = WAVE_MAP_SIDE;
    for _ in 1..WAVE_MAP_MIPS {
        let next_side = side >> 1;
        // Compact in place. Each output precedes all unread source blocks.
        for y in 0..next_side {
            for x in 0..next_side {
                let s00 = slopes[(y * 2) * side + (x * 2)];
                let s10 = slopes[(y * 2) * side + (x * 2 + 1)];
                let s01 = slopes[(y * 2 + 1) * side + (x * 2)];
                let s11 = slopes[(y * 2 + 1) * side + (x * 2 + 1)];
                let dx = (s00[0] + s10[0] + s01[0] + s11[0]) * 0.25;
                let dz = (s00[1] + s10[1] + s01[1] + s11[1]) * 0.25;
                slopes[y * next_side + x] = [dx, dz];
                let inv_len = (dx * dx + dz * dz + 1.0).sqrt().recip();
                let nx = (-dx * inv_len * 0.5 + 0.5).clamp(0.0, 1.0);
                let ny = (-dz * inv_len * 0.5 + 0.5).clamp(0.0, 1.0);
                let nz = (inv_len * 0.5 + 0.5).clamp(0.5, 1.0);
                out.extend_from_slice(&[
                    (nx * 255.0).round() as u8,
                    (ny * 255.0).round() as u8,
                    (nz * 255.0).round() as u8,
                    255,
                ]);
            }
        }
        side = next_side;
    }
}

fn make_wave_normal_image(sim_time: f32, slopes: &mut Vec<[f32; 2]>) -> Image {
    let mut img = Image::new_uninit(
        Extent3d {
            width: WAVE_MAP_SIDE as u32,
            height: WAVE_MAP_SIDE as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    img.texture_descriptor.mip_level_count = WAVE_MAP_MIPS;
    fill_wave_normal_pyramid(sim_time, img.data.get_or_insert_default(), slopes);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    });
    img
}

fn quad(b: &mut MeshBuf, normal: [f32; 3], corners: [[f32; 3]; 4], colour: [f32; 4]) {
    coloured_quad(b, normal, corners, [colour; 4]);
}
fn coloured_quad(
    b: &mut MeshBuf,
    normal: [f32; 3],
    corners: [[f32; 3]; 4],
    colours: [[f32; 4]; 4],
) {
    let first = b.pos.len() as u32;
    let tangent = if normal[1].abs() > 0.5 {
        [1.0, 0.0, 0.0, -normal[1].signum()]
    } else if normal[0].abs() > 0.5 {
        [0.0, 0.0, 1.0, -normal[0].signum()]
    } else {
        [1.0, 0.0, 0.0, normal[2].signum()]
    };
    let uvs = corners.map(|c| {
        if normal[1].abs() > 0.5 {
            [c[0] * WAVE_UV_SCALE, c[2] * WAVE_UV_SCALE]
        } else if normal[0].abs() > 0.5 {
            [c[2] * WAVE_UV_SCALE, c[1] * WAVE_UV_SCALE]
        } else {
            [c[0] * WAVE_UV_SCALE, c[1] * WAVE_UV_SCALE]
        }
    });
    b.pos.extend(corners);
    b.nrm.extend([normal; 4]);
    b.col.extend(colours);
    b.uv.extend(uvs);
    b.tan.extend([tangent; 4]);
    b.idx
        .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
}
// Continuous world-space tint with Beer-Lambert depth absorption and subtle shoreline meniscus.
fn top_colour_depth(x: f32, z: f32, height: f32, edge: f32, column_depth: f32) -> [f32; 4] {
    let glint = (((x * 0.095 + z * 0.061).sin() + (z * 0.11 - x * 0.043).sin()) * 0.5 + 1.0) * 0.5;
    let shallow = (1.0 - height).clamp(0.0, 1.0);
    // Depth beyond 1 cell absorbs red/green wavelengths (Beer-Lambert law), shifting
    // shallow aqua-turquoise banks into deep emerald-cerulean basins.
    let deep = 1.0 - (-0.68 * (column_depth - 1.0).max(0.0)).exp();
    let foam = edge.clamp(0.0, 1.0) * 0.18;
    let mix = |a: f32, b: f32| a + (b - a) * foam;
    let base_r = (0.105 + glint * 0.040 + shallow * 0.038) * (1.0 - 0.54 * deep);
    let base_g = (0.375 + glint * 0.058 + shallow * 0.055) * (1.0 - 0.28 * deep);
    let base_b = (0.485 + glint * 0.068 + shallow * 0.050) * (1.0 - 0.14 * deep);
    let alpha = (0.32 + height * 0.10 + deep * 0.075).clamp(0.32, 0.495);
    [
        mix(base_r, 0.48),
        mix(base_g, 0.71),
        mix(base_b, 0.77),
        alpha,
    ]
}
#[cfg(test)]
fn top_colour(x: f32, z: f32, height: f32, edge: f32) -> [f32; 4] {
    top_colour_depth(x, z, height, edge, 1.0)
}
fn water_metric(
    water: &Water,
    p: Chunk,
    mode: u8,
    mats: Option<&modding::Registry>,
) -> Option<[f32; 4]> {
    use laboratory::{metric_colour as scale, METRIC_UNKNOWN as unknown};
    if mode == 0 {
        return None;
    }
    let def = mats.and_then(|m| m.get(11));
    Some(match mode {
        1 | 7 | 8 => unknown,
        6 => water.falling_speed_at(p).map_or(unknown, |v| {
            scale((v.raw().max(0) as u64).saturating_mul(200)
                .saturating_div(fx::ONE_RAW as u64).min(u64::from(u32::MAX)) as u32, 500)
        }),
        2 => scale(100, 100),
        3 => [0.1, 0.45, 0.95, 1.0],
        4 => def.map_or(unknown, |m| scale(m.strength, 500)),
        5 => def.map_or(unknown, |m| scale(m.density, 1000)),
        9 => scale(
            water.amount(p).min(water.tuning.units_per_voxel),
            water.tuning.units_per_voxel,
        ),
        10 => {
            let id = 11u32;
            [
                0.18 + (id * 43 % 70) as f32 / 100.0,
                0.18 + (id * 67 % 70) as f32 / 100.0,
                0.18 + (id * 29 % 70) as f32 / 100.0,
                1.0,
            ]
        }
        _ => unknown,
    })
}
fn retained(p: Chunk, section: Option<(usize, i32, bool)>) -> bool {
    section.is_none_or(|(axis, at, positive)| {
        if positive {
            i64::from(p[axis]) >= i64::from(at)
        } else {
            i64::from(p[axis]) < i64::from(at)
        }
    })
}
fn surface_for(
    water: &Water,
    chunk: Chunk,
    mode: u8,
    mats: Option<&modding::Registry>,
    section: Option<(usize, i32, bool)>,
) -> MeshBuf {
    let Some((lo, hi, cells)) = water.chunk_cells(chunk) else {
        return MeshBuf::default();
    };
    let mut b = MeshBuf::default();
    let origin = chunk.map(|v| v * MESH_SIDE);
    let cap_f32 = water.tuning.units_per_voxel as f32;
    let amt = |q: Chunk| -> u32 {
        if (q[0] >> 3) == chunk[0] && (q[1] >> 3) == chunk[1] && (q[2] >> 3) == chunk[2] {
            cells[(((q[0] & 7) << 6) | ((q[2] & 7) << 3) | (q[1] & 7)) as usize]
        } else {
            water.amount(q)
        }
    };
    let h_at = |q: Chunk| -> f32 {
        let a = amt(q);
        if a == 0 {
            0.0
        } else if amt([q[0], q[1] + 1, q[2]]) > 0 {
            1.0
        } else {
            (a as f32 / cap_f32).min(1.0)
        }
    };
    for lz in lo[2]..=hi[2] {
        let z_u = origin[2] + u32::from(lz);
        for ly in lo[1]..=hi[1] {
            let y_u = origin[1] + u32::from(ly);
            for lx in lo[0]..=hi[0] {
                let x_u = origin[0] + u32::from(lx);
                let p = [x_u, y_u, z_u];
                let cell_amt =
                    cells[(usize::from(lx) << 6) | (usize::from(lz) << 3) | usize::from(ly)];
                if cell_amt == 0 || !retained(p, section) {
                    continue;
                }
                let above_amt = amt([p[0], p[1] + 1, p[2]]);
                let h = if above_amt > 0 {
                    1.0
                } else {
                    (cell_amt as f32 / cap_f32).min(1.0)
                };
                let (x, y, z) = (x_u as f32, y_u as f32, z_u as f32);
                let top = y + h;
                let metric = water_metric(water, p, mode, mats);
                let colour = metric.unwrap_or([0.10, 0.31, 0.41, 0.36]);
                if !retained([p[0], p[1] + 1, p[2]], section) || above_amt == 0 {
                    let mut col_depth = h;
                    for drop in 1..=3u32 {
                        if p[1] < drop {
                            break;
                        }
                        let below = amt([p[0], p[1] - drop, p[2]]);
                        if below == 0 {
                            break;
                        }
                        col_depth += (below as f32 / cap_f32).min(1.0);
                    }
                    let colours = metric.map(|c| [c; 4]).unwrap_or_else(|| {
                        let edge = |dx: i32, dz: i32| {
                            let qx = p[0] as i32 + dx;
                            let qz = p[2] as i32 + dz;
                            if qx < 0 || qz < 0 {
                                return 1.0;
                            }
                            ((h - h_at([qx as u32, p[1], qz as u32])) * 1.5).clamp(0.0, 1.0)
                        };
                        let (left, right, back, front) =
                            (edge(-1, 0), edge(1, 0), edge(0, -1), edge(0, 1));
                        let corner_depth = |dx1: i32, dz1: i32, dx2: i32, dz2: i32| {
                            let mut sum = col_depth;
                            let mut count = 1.0f32;
                            for (dx, dz) in [(dx1, dz1), (dx2, dz2), (dx1 + dx2, dz1 + dz2)] {
                                let qx = p[0] as i32 + dx;
                                let qz = p[2] as i32 + dz;
                                if qx < 0 || qz < 0 {
                                    continue;
                                }
                                let top_nb = h_at([qx as u32, p[1], qz as u32]);
                                if top_nb <= 0.0 {
                                    continue;
                                }
                                let mut d_nb = top_nb;
                                for drop in 1..=3u32 {
                                    if p[1] < drop {
                                        break;
                                    }
                                    let b_amt = amt([qx as u32, p[1] - drop, qz as u32]);
                                    if b_amt == 0 {
                                        break;
                                    }
                                    d_nb += (b_amt as f32 / cap_f32).min(1.0);
                                }
                                sum += d_nb;
                                count += 1.0;
                            }
                            sum / count
                        };
                        [
                            top_colour_depth(x, z, h, left.max(back), corner_depth(-1, 0, 0, -1)),
                            top_colour_depth(x, z + 1.0, h, left.max(front), corner_depth(-1, 0, 0, 1)),
                            top_colour_depth(x + 1.0, z + 1.0, h, right.max(front), corner_depth(1, 0, 0, 1)),
                            top_colour_depth(x + 1.0, z, h, right.max(back), corner_depth(1, 0, 0, -1)),
                        ]
                    });
                    coloured_quad(
                        &mut b,
                        [0.0, 1.0, 0.0],
                        [
                            [x, top, z],
                            [x, top, z + 1.0],
                            [x + 1.0, top, z + 1.0],
                            [x + 1.0, top, z],
                        ],
                        colours,
                    );
                }
                if p[1] > 0
                    && (!retained([p[0], p[1] - 1, p[2]], section)
                        || amt([p[0], p[1] - 1, p[2]]) == 0)
                {
                    quad(
                        &mut b,
                        [0.0, -1.0, 0.0],
                        [
                            [x, y, z],
                            [x + 1.0, y, z],
                            [x + 1.0, y, z + 1.0],
                            [x, y, z + 1.0],
                        ],
                        colour,
                    );
                }
                for (axis, delta) in [(0, -1), (0, 1), (2, -1), (2, 1)] {
                    let mut q = p;
                    q[axis] = (p[axis] as i32 + delta).max(0) as u32;
                    let neighbour = if q != p && retained(q, section) { h_at(q) } else { 0.0 };
                    if neighbour >= h {
                        continue;
                    }
                    let low = y + neighbour;
                    let mut normal = [0.0; 3];
                    normal[axis] = delta as f32;
                    let corners = if axis == 0 {
                        let xx = x + if delta > 0 { 1.0 } else { 0.0 };
                        [
                            [xx, low, z],
                            [xx, top, z],
                            [xx, top, z + 1.0],
                            [xx, low, z + 1.0],
                        ]
                    } else {
                        let zz = z + if delta > 0 { 1.0 } else { 0.0 };
                        [
                            [x, low, zz],
                            [x + 1.0, low, zz],
                            [x + 1.0, top, zz],
                            [x, top, zz],
                        ]
                    };
                    let upper = [0.16, 0.44, 0.55, 0.38];
                    let lower = [0.075, 0.28, 0.38, 0.48];
                    let colours = metric.map(|c| [c; 4]).unwrap_or(if axis == 0 {
                        [lower, upper, upper, lower]
                    } else {
                        [lower, lower, upper, upper]
                    });
                    coloured_quad(&mut b, normal, corners, colours);
                }
            }
        }
    }
    b
}
#[cfg(test)]
fn surface(water: &Water, chunk: Chunk) -> MeshBuf {
    surface_for(water, chunk, 0, None, None)
}
/// Fast optical-interface surface builder (`mode == 0`, `section == None`):
/// emits identical `[x, y, z, normal_y]` quad corners to `surface_for` without
/// evaluating Beer-Lambert vertex colors, `corner_depth` 48-neighbor probes, UVs, tangents, or indices.
fn surface_for_optical(water: &Water, chunk: Chunk) -> Vec<[f32; 4]> {
    let Some((lo, hi, cells)) = water.chunk_cells(chunk) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let origin = chunk.map(|v| v * MESH_SIDE);
    let cap_f32 = water.tuning.units_per_voxel as f32;
    let amt = |q: Chunk| -> u32 {
        if (q[0] >> 3) == chunk[0] && (q[1] >> 3) == chunk[1] && (q[2] >> 3) == chunk[2] {
            cells[(((q[0] & 7) << 6) | ((q[2] & 7) << 3) | (q[1] & 7)) as usize]
        } else {
            water.amount(q)
        }
    };
    let h_at = |q: Chunk| -> f32 {
        let a = amt(q);
        if a == 0 {
            0.0
        } else if amt([q[0], q[1] + 1, q[2]]) > 0 {
            1.0
        } else {
            (a as f32 / cap_f32).min(1.0)
        }
    };
    for lz in lo[2]..=hi[2] {
        let z_u = origin[2] + u32::from(lz);
        for ly in lo[1]..=hi[1] {
            let y_u = origin[1] + u32::from(ly);
            for lx in lo[0]..=hi[0] {
                let x_u = origin[0] + u32::from(lx);
                let cell_amt =
                    cells[(usize::from(lx) << 6) | (usize::from(lz) << 3) | usize::from(ly)];
                if cell_amt == 0 {
                    continue;
                }
                let p = [x_u, y_u, z_u];
                let above_amt = amt([p[0], p[1] + 1, p[2]]);
                let h = if above_amt > 0 {
                    1.0
                } else {
                    (cell_amt as f32 / cap_f32).min(1.0)
                };
                let (x, y, z) = (x_u as f32, y_u as f32, z_u as f32);
                let top = y + h;
                if above_amt == 0 {
                    out.extend_from_slice(&[
                        [x, top, z, 1.0],
                        [x, top, z + 1.0, 1.0],
                        [x + 1.0, top, z + 1.0, 1.0],
                        [x + 1.0, top, z, 1.0],
                    ]);
                }
                if p[1] > 0 && amt([p[0], p[1] - 1, p[2]]) == 0 {
                    out.extend_from_slice(&[
                        [x, y, z, -1.0],
                        [x + 1.0, y, z, -1.0],
                        [x + 1.0, y, z + 1.0, -1.0],
                        [x, y, z + 1.0, -1.0],
                    ]);
                }
                for (axis, delta) in [(0, -1), (0, 1), (2, -1), (2, 1)] {
                    let mut q = p;
                    q[axis] = (p[axis] as i32 + delta).max(0) as u32;
                    let neighbour = if q != p { h_at(q) } else { 0.0 };
                    if neighbour >= h {
                        continue;
                    }
                    let low = y + neighbour;
                    let corners = if axis == 0 {
                        let xx = x + if delta > 0 { 1.0 } else { 0.0 };
                        [
                            [xx, low, z, 0.0],
                            [xx, top, z, 0.0],
                            [xx, top, z + 1.0, 0.0],
                            [xx, low, z + 1.0, 0.0],
                        ]
                    } else {
                        let zz = z + if delta > 0 { 1.0 } else { 0.0 };
                        [
                            [x, low, zz, 0.0],
                            [x + 1.0, low, zz, 0.0],
                            [x + 1.0, top, zz, 0.0],
                            [x, top, zz, 0.0],
                        ]
                    };
                    out.extend_from_slice(&corners);
                }
            }
        }
    }
    out
}
fn merge_chunks<'a>(chunks: impl Iterator<Item = &'a MeshBuf>) -> MeshBuf {
    let mut out = MeshBuf::default();
    for b in chunks {
        if b.pos.is_empty() {
            continue;
        }
        let base = out.pos.len() as u32;
        out.pos.extend_from_slice(&b.pos);
        out.nrm.extend_from_slice(&b.nrm);
        out.col.extend_from_slice(&b.col);
        out.uv.extend_from_slice(&b.uv);
        out.tan.extend_from_slice(&b.tan);
        out.idx.extend(b.idx.iter().map(|&i| base + i));
    }
    out
}
fn merge_optical_region(
    chunks: &HashMap<Chunk, (u64, ChunkSurf)>,
    set: &BTreeSet<Chunk>,
) -> Vec<[f32; 4]> {
    let total: usize = set
        .iter()
        .filter_map(|c| chunks.get(c))
        .map(|(_, s)| s.quad_count() * 4)
        .sum();
    if total == 0 {
        return Vec::new();
    }
    let mut corners = Vec::with_capacity(total);
    for c in set {
        let Some((_, surf)) = chunks.get(c) else {
            continue;
        };
        match surf {
            ChunkSurf::Optical(opt) => corners.extend_from_slice(opt),
            ChunkSurf::Full(b) => {
                corners.extend(b.pos.iter().zip(&b.nrm).map(|(p, n)| [p[0], p[1], p[2], n[1]]));
            }
        }
    }
    corners
}
pub fn draw(
    mut commands: Commands,
    scene: Res<Scene>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut cache: Local<Cache>,
    mut gas: Option<ResMut<GasInput>>,
    mood: Option<Res<render::world_light::Mood>>,
    models: Option<Res<PolygonModels>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: Option<ResMut<Assets<Image>>>,
) {
    let section = lab.as_ref().and_then(|l| l.section_cut());
    let section_changed = cache.section != section;
    let reset = cache.generation != Some(scene.generation);
    let mode = lab.as_ref().map_or(0, |l| l.metric_mode());
    let optical = mode==0 && section.is_none() && gas.is_some()
        && mood.is_some_and(|m| *m!=render::world_light::Mood::Legacy)
        && models.is_some_and(|m| m.0);
    let switch_optics=cache.optical!=optical;
    cache.optical=optical;
    if let Some(gas)=gas.as_mut() {
        gas.water_generation = Some(scene.generation);
        if reset || !optical && !gas.water_regions.is_empty() {gas.water_regions=default();}
        gas.params.world_quality.w=if optical && !cache.switching && !gas.water_regions.is_empty() {1.0} else {0.0};
    }
    let tick = scene.sim.tick / 5;
    let metric_mode_changed = cache.metric != mode;
    let metric_tick_changed = matches!(mode, 6 | 9) && cache.metric_tick != tick;
    let metric_changed = metric_mode_changed || metric_tick_changed;
    let rev = scene.sim.water.revision();
    let sim_time = water_sim_time(&scene);
    let wanted_wave_step = (sim_time * 30.0).floor() as i32;
    if !optical && mode == 0 && !cache.regions.is_empty() && cache.wave_step != Some(wanted_wave_step) {
        if let (Some(handle), Some(imgs)) = (cache.wave_normal_map.clone(), images.as_deref_mut()) {
            if let Some(mut img) = imgs.get_mut(&handle) {
                fill_wave_normal_pyramid(sim_time, img.data.get_or_insert_default(), &mut cache.wave_slopes);
                cache.wave_step = Some(wanted_wave_step);
            }
        }
        if let Some(mat_h) = cache.material.clone() {
            if let Some(mut mat) = materials.get_mut(&mat_h) {
                mat.uv_transform = bevy::math::Affine2::from_translation(Vec2::new(
                    sim_time * 0.022,
                    sim_time * 0.015,
                ));
            }
        }
    }
    // During live updates a receipt covers one finite sweep. On entering
    // pause require a render of the final revision, even on the idle path.
    let entering_pause = scene.paused && !cache.paused;
    cache.paused = scene.paused;
    // Fast idle path: zero allocations or ECS churn when water is dormant.
    if !reset && !switch_optics && !entering_pause
        && !section_changed
        && !metric_changed
        && !cache.has_pending
        && !cache.switching
        && cache.water_revision == rev
    {
        return;
    }
    let mut dirty_regions: BTreeSet<Region> = BTreeSet::new();
    if reset {
        for batch in cache.regions.values() {
            meshes.remove(batch.mesh.id());
            commands.entity(batch.entity).despawn();
        }
        cache.regions.clear();
        cache.chunks.clear();
        cache.region_chunks.clear();
        cache.cursor = None;
        cache.generation = Some(scene.generation);
    }
    if section_changed {
        for (version, _) in cache.chunks.values_mut() {
            *version = u64::MAX;
        }
        cache.section = section;
    }
    if metric_changed {
        for (version, _) in cache.chunks.values_mut() {
            *version = u64::MAX;
        }
        cache.metric = mode;
        cache.metric_tick = tick;
    }
    if switch_optics && !optical {
        // Switching out of optical-only mode (e.g. F3 / Legacy mood): invalidate any
        // optical-only cached chunks so full vertex attributes rebuild cleanly.
        for (version, surf) in cache.chunks.values_mut() {
            if matches!(surf, ChunkSurf::Optical(_)) {
                *version = u64::MAX;
            }
        }
    }
    // Periodic metric-tick updates (modes 6/9) are ordinary refreshes.
    // A map can start dry and receive its first water later, without a
    // generation change. Only start from a genuinely empty previous cache,
    // never just because moving water replaced its previous footprint.
    let restart = reset || switch_optics || section_changed || metric_mode_changed
        || (!cache.switching && cache.chunks.is_empty());
    let Cache {
        ref mut chunks,
        ref mut region_chunks,
        ref mut seen_chunks,
        ref mut pending_scratch,
        ref mut removed_scratch,
        ref mut first_surface,
        ..
    } = *cache;
    seen_chunks.clear();
    pending_scratch.clear();
    removed_scratch.clear();
    for (p, v) in scene.sim.water.chunks() {
        seen_chunks.insert(p);
        if chunks.get(&p).map(|(cv, _)| *cv) != Some(v) {
            pending_scratch.push((p, v));
        }
    }
    for &p in chunks.keys() {
        if !seen_chunks.contains(&p) {
            removed_scratch.push(p);
        }
    }
    for &p in removed_scratch.iter() {
        chunks.remove(&p);
        let reg = region_of(p);
        if let Some(set) = region_chunks.get_mut(&reg) {
            set.remove(&p);
            if set.is_empty() {
                region_chunks.remove(&reg);
            }
        }
        dirty_regions.insert(reg);
    }
    let water_empty = seen_chunks.is_empty();
    // Prioritise one finite cohort. Even unsampled chunks that disappeared
    // must be retired; they were never inserted into the regular cache.
    let pending_total = pending_scratch.len();
    if restart {
        first_surface.clear();
        first_surface.extend(pending_scratch.iter().map(|&(p, _)| p));
    } else if !scene.paused && !first_surface.is_empty() {
        // In motion, stop after one finite sweep. On pause sample the whole
        // current queue, including new chunks and revisions of visited ones.
        pending_scratch.retain(|(p, _)| first_surface.contains(p));
    }
    cache.water_revision = rev;
    if switch_optics {
        if optical {
            for batch in cache.regions.values() {
                meshes.remove(batch.mesh.id());
                commands.entity(batch.entity).despawn();
            }
            cache.regions.clear();
        }
        dirty_regions.extend(cache.regions.keys().copied());
        dirty_regions.extend(cache.region_chunks.keys().copied());
    }
    if water_empty {
        if let Some(gas) = gas.as_mut() {
            gas.water_regions = default();
            gas.params.world_quality.w = 0.0;
            gas.water_publication = WaterPublication::Dry;
        }
        cache.has_pending = false;
        cache.switching = false;
        cache.first_surface = default();
        cache.region_chunks.clear();
        for batch in cache.regions.values() {
            meshes.remove(batch.mesh.id());
            commands.entity(batch.entity).despawn();
        }
        cache.regions.clear();
        return;
    }
    if restart {
        cache.switching = true;
        // Hide stale region geometry while rebuilding for a new section or
        // metric mode so old and new slices never mix on screen.
        for batch in cache.regions.values() {
            commands.entity(batch.entity).insert(Visibility::Hidden);
        }
    }
    let wave_map = if optical {None} else if let Some(imgs) = images.as_deref_mut() {
        if cache.wave_normal_map.is_none() {
            cache.wave_step = Some(wanted_wave_step);
            cache.wave_normal_map = Some(imgs.add(make_wave_normal_image(sim_time, &mut cache.wave_slopes)));
        }
        cache.wave_normal_map.clone()
    } else {
        None
    };
    let ordinary = cache
        .material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgba(0.92, 0.99, 1.0, 1.0),
                normal_map_texture: wave_map,
                alpha_mode: AlphaMode::Blend,
                metallic: 0.0,
                perceptual_roughness: 0.068,
                reflectance: 0.54,
                ior: 1.333,
                cull_mode: None,
                ..default()
            })
        })
        .clone();
    if let Some(mut mat)=materials.get_mut(&ordinary).filter(|_|!optical) {
        mat.normal_map_texture=cache.wave_normal_map.clone();
    }
    let material = if mode == 0 {
        ordinary
    } else {
        cache
            .metric_material
            .get_or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    unlit: true,
                    cull_mode: None,
                    ..default()
                })
            })
            .clone()
    };
    // Update one ordinary batch or a bounded startup burst into the
    // per-chunk cache, then re-merge only the touched 32^3
    // macro-regions via O(region_size) regional index instead of scanning all chunks.
    if cache.pending_scratch.len() > 1 {
        cache.pending_scratch.sort_unstable_by_key(|&(p, _)| p);
    }
    let pending_len = cache.pending_scratch.len();
    let start = cache
        .pending_scratch
        .partition_point(|(p, _)| cache.cursor.is_some_and(|c| *p <= c));
    let mut built_quads = 0usize;
    let mut processed = 0usize;
    let burst = (cache.switching && scene.out.is_none()).then(std::time::Instant::now);
    let batches = if burst.is_some() { STARTUP_BATCHES } else { 1 };
    for i in 0..pending_len.min(FRAME_CHUNK_BUDGET * batches) {
        if built_quads >= FRAME_QUAD_BUDGET * batches
            || (processed > 0 && burst.is_some_and(|t| t.elapsed() >= STARTUP_MESH_TIME))
        {
            break;
        }
        let (chunk, version) = cache.pending_scratch[(start + i) % pending_len];
        if cache.switching {
            cache.first_surface.remove(&chunk);
        }
        cache.cursor = Some(chunk);
        let surf = if optical {
            ChunkSurf::Optical(surface_for_optical(&scene.sim.water, chunk))
        } else {
            ChunkSurf::Full(surface_for(
                &scene.sim.water,
                chunk,
                mode,
                Some(&scene.sim.matter.economy.mats),
                section,
            ))
        };
        built_quads += surf.quad_count();
        let reg = region_of(chunk);
        cache.chunks.insert(chunk, (version, surf));
        cache.region_chunks.entry(reg).or_default().insert(chunk);
        dirty_regions.insert(reg);
        processed += 1;
    }
    cache.has_pending = processed < pending_total;
    // Only remaining live dirty chunks of the original set count. Removed
    // chunks (or chunks already at the right version) cannot hold this up.
    let finished_switch = cache.switching && (processed == pending_len
        || (!scene.paused && cache.first_surface.is_empty()));
    if finished_switch {
        cache.switching = false;
        cache.first_surface = default();
    }
    // A manual edit can also arrive after publication. Keep the established
    // lake visible while it updates, but never certify a partial still.
    let awaiting_surface = cache.switching || (scene.paused && cache.has_pending);
    if let Some(gas) = gas.as_mut() {
        if awaiting_surface {
            gas.water_publication = WaterPublication::Building(pending_total - processed);
        } else if !optical {
            gas.water_publication = WaterPublication::Legacy;
        }
    }
    if let Some(gas) = gas.as_mut().filter(|_| optical) {
        let edited = !dirty_regions.is_empty();
        if edited {
            let regions = Arc::make_mut(&mut gas.water_regions);
            for region in dirty_regions {
                let corners = cache
                    .region_chunks
                    .get(&region)
                    .map(|set| merge_optical_region(&cache.chunks, set))
                    .unwrap_or_default();
                if corners.is_empty() {
                    regions.remove(&region);
                } else {
                    regions.insert(region, Arc::new(corners));
                }
            }
        }
        // Upload regions incrementally as before, but expose the initial
        // surface in one frame instead of sweeping a straight cut across it.
        let wet = !cache.switching && !gas.water_regions.is_empty();
        gas.params.world_quality.w = if wet { 1.0 } else { 0.0 };
        if !awaiting_surface {
            if !wet {
                gas.water_publication = WaterPublication::Dry;
            } else if finished_switch || entering_pause || (scene.paused && edited)
                || !matches!(gas.water_publication, WaterPublication::Optical(_))
            {
                // Isolate a late receipt for an earlier edit. Camera motion,
                // optical waves and screen effects do not edit these regions.
                gas.water_publication = WaterPublication::Optical(default());
            }
        }
        return;
    }
    let visible = !cache.switching && !optical;
    for region in dirty_regions {
        let merged = cache
            .region_chunks
            .get(&region)
            .map(|set| {
                merge_chunks(set.iter().filter_map(|c| match cache.chunks.get(c) {
                    Some((_, ChunkSurf::Full(b))) => Some(b),
                    _ => None,
                }))
            })
            .unwrap_or_default();
        if merged.pos.is_empty() {
            let has_chunks = cache.region_chunks.get(&region).is_some_and(|s| !s.is_empty());
            if !has_chunks {
                if let Some(batch) = cache.regions.remove(&region) {
                    meshes.remove(batch.mesh.id());
                    commands.entity(batch.entity).despawn();
                }
            } else if let Some(batch) = cache.regions.get_mut(&region) {
                batch.empty = true;
                meshes
                    .insert(batch.mesh.id(), mesh(&MeshBuf::default()))
                    .expect("existing water region mesh");
                commands.entity(batch.entity).insert(Visibility::Hidden);
            }
            continue;
        }
        let vis = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(batch) = cache.regions.get_mut(&region) {
            batch.empty = false;
            meshes
                .insert(batch.mesh.id(), mesh(&merged))
                .expect("existing water region mesh");
            commands
                .entity(batch.entity)
                .insert((MeshMaterial3d(material.clone()), vis));
        } else {
            let handle = meshes.add(mesh(&merged));
            let entity = commands
                .spawn((
                    Surface,
                    Mesh3d(handle.clone()),
                    MeshMaterial3d(material.clone()),
                    Transform::default(),
                    vis,
                    NoFrustumCulling,
                ))
                .id();
            cache.regions.insert(
                region,
                RegionBatch {
                    entity,
                    mesh: handle,
                    empty: false,
                },
            );
        }
    }
    if finished_switch && !optical {
        for batch in cache.regions.values() {
            if !batch.empty {
                commands
                    .entity(batch.entity)
                    .insert((MeshMaterial3d(material.clone()), Visibility::Visible));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_capture_wait_is_bounded_and_never_replays_inspection_shortcuts() {
        assert!(!WaterCaptureWait::requested(false, 0, 6, 0, false));
        assert!(WaterCaptureWait::requested(true, 0, 0, 0, false));
        assert!(WaterCaptureWait::requested(true, 2, 6, 0, false));
        for frame in 0..35 {
            assert_eq!(WaterCaptureWait::requested(true, 1, 1, frame, true),
                matches!(frame, 12 | 26));
        }
        let mut gas = GasInput::default();
        let mut wait = WaterCaptureWait::default();
        assert_eq!(wait.poll(0, &gas), Ok(false)); // pre-draw, even generation zero
        gas.water_generation = Some(0);
        assert_eq!(wait.poll(0, &gas), Ok(true)); // dry
        gas.water_publication = WaterPublication::Optical(default());
        gas.params.look.y = 1.0;
        assert_eq!(wait.poll(0, &gas), Ok(true)); // diagnostic view skips optics
        gas.params.look.y = 0.0;
        for _ in 1..WATER_CAPTURE_LIMIT {
            assert_eq!(wait.poll(0, &gas), Ok(false));
        }
        assert_eq!(wait.poll(0, &gas), Err(()));
    }

    #[test]
    fn water_first_surface_handles_live_edits_f3_late_receipts_and_dry_restore() {
        let mut app = panel::hud::tests::app();
        app.insert_resource(Assets::<Mesh>::default())
            .insert_resource(Assets::<StandardMaterial>::default())
            .insert_resource(render::world_light::Mood::Golden)
            .insert_resource(PolygonModels(true))
            .add_systems(Update, draw);
        let cell = |i: usize| [4 + i as u32 / 8 * MESH_SIDE, 20, 4 + i as u32 % 8 * MESH_SIDE];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.out = Some("unused".into()); // deterministic budget, no screenshot system
            scene.paused = false; // live revisions may never come to rest
            scene.sim.water = Water::new();
            for i in 0..=FRAME_CHUNK_BUDGET {
                assert!(scene.sim.water.edit_volume(cell(i), true));
            }
        }
        app.update();
        let gas = app.world().resource::<GasInput>();
        assert!(!gas.water_regions.is_empty()); // uploads overlap CPU preparation
        assert_eq!(gas.params.world_quality.w, 0.0);
        assert!(matches!(gas.water_publication, WaterPublication::Building(1)));
        // Invalidate every already sampled chunk. New revisions cannot starve
        // the remaining one, even with more than a frame's worth of work.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for i in 0..FRAME_CHUNK_BUDGET {
                let [x, y, z] = cell(i);
                assert!(scene.sim.water.edit_volume([x + 1, y, z], true));
            }
        }
        app.update();
        let gas = app.world().resource::<GasInput>();
        assert_eq!(gas.params.world_quality.w, 1.0);
        let WaterPublication::Optical(old) = gas.water_publication.clone() else { panic!() };
        assert!(!gas.water_publication.ready_for_capture(0.0));
        old.store(true, Ordering::Release);
        app.update(); // deferred dirty revisions must not withdraw publication
        let gas = app.world().resource::<GasInput>();
        assert!(gas.water_publication.ready_for_capture(0.0));
        assert_eq!(gas.params.world_quality.w, 1.0);

        // A live receipt must not certify the final revision on pause.
        app.world_mut().resource_mut::<Scene>().paused = true;
        app.update();
        assert!(!app.world().resource::<GasInput>().water_publication.ready_for_capture(0.0));

        // Inspect F3, then restore optics. The warm Full meshes can be reused,
        // but their old optical receipt must never release a fresh request.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert!(matches!(app.world().resource::<GasInput>().water_publication,
            WaterPublication::Building(1)));
        app.update();
        assert!(matches!(app.world().resource::<GasInput>().water_publication,
            WaterPublication::Legacy));
        app.world_mut().resource_mut::<PolygonModels>().0 = true;
        app.update();
        let WaterPublication::Optical(late) =
            app.world().resource::<GasInput>().water_publication.clone() else { panic!() };
        assert!(!app.world().resource::<GasInput>().water_publication.ready_for_capture(0.0));
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.update();
        // Remove the sole not-yet-meshed chunk in the new generation.
        assert!(app.world_mut().resource_mut::<Scene>().sim.water
            .edit_volume(cell(FRAME_CHUNK_BUDGET), false));
        app.update();
        late.store(true, Ordering::Release);
        let gas = app.world().resource::<GasInput>();
        assert_eq!(gas.water_generation, Some(1));
        assert!(matches!(gas.water_publication, WaterPublication::Optical(_)));
        assert!(!gas.water_publication.ready_for_capture(0.0));
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.generation += 1;
            scene.sim.water = Water::new();
        }
        app.update();
        let gas = app.world().resource::<GasInput>();
        assert_eq!(gas.water_generation, Some(2));
        assert!(gas.water_regions.is_empty());
        assert_eq!(gas.params.world_quality.w, 0.0);
        assert!(gas.water_publication.ready_for_capture(0.0));

        // Same world, dry to wet. Grow the lake again before its first
        // sweep finishes, then invalidate a pending receipt with a small edit.
        assert!(matches!(gas.water_publication, WaterPublication::Dry));
        app.world_mut().resource_mut::<Scene>().paused = true;
        for start in [0, FRAME_CHUNK_BUDGET + 1] {
            {
                let mut scene = app.world_mut().resource_mut::<Scene>();
                for i in start..start + FRAME_CHUNK_BUDGET + 1 {
                    let x = 4 + i as u32 / 12 * MESH_SIDE;
                    let z = 4 + i as u32 % 12 * MESH_SIDE;
                    assert!(scene.sim.water.edit_volume([x, 20, z], true));
                }
            }
            app.update();
            let gas = app.world().resource::<GasInput>();
            assert!(matches!(gas.water_publication, WaterPublication::Building(_)));
            assert_eq!(gas.params.world_quality.w, 0.0);
        }
        app.update();
        let WaterPublication::Optical(old) =
            app.world().resource::<GasInput>().water_publication.clone() else { panic!() };
        assert!(app.world_mut().resource_mut::<Scene>().sim.water
            .edit_volume([5, 20, 4], true));
        app.update();
        old.store(true, Ordering::Release);
        let gas = app.world().resource::<GasInput>();
        assert_eq!(gas.params.world_quality.w, 1.0);
        assert!(!gas.water_publication.ready_for_capture(0.0));
    }

    #[test]
    fn falling_water_speed_colours_every_face_in_the_surface_and_section() {
        struct Empty;
        impl voxel::Generator for Empty { fn material(&self,_:u32,_:u32,_:u32)->u16 {0} }
        let world=voxel::World::new(64,64,64,1024,Box::new(Empty));
        let mut water=Water::new();assert!(water.edit_volume([30,50,30],true));
        for _ in 0..8 {water.step(&world,&[]);}
        let (at,_)=water.cells().next().unwrap();
        let speed=water.falling_speed_at(at).expect("falling speed must be an actual saved state");assert!(speed>fx::Fx::ZERO);
        let expected=laboratory::metric_colour((speed.raw() as u64*200/fx::ONE_RAW as u64) as u32,500);
        let chunk=at.map(|v|v/MESH_SIDE);
        for cut in [None,Some((0,at[0] as i32,true))] {
            let mesh=surface_for(&water,chunk,6,None,cut);
            assert!(!mesh.col.is_empty());assert!(mesh.col.iter().all(|c|*c==expected));
        }
    }
    #[test]
    fn section_exposes_water_interior_on_both_sides_of_every_axis() {
        let mut w = Water::new();
        for x in 2..4 {
            for y in 2..4 {
                for z in 2..4 {
                    assert!(w.edit_volume([x, y, z], true));
                }
            }
        }
        for axis in 0..3 {
            for positive in [true, false] {
                let b = surface_for(&w, [0; 3], 3, None, Some((axis, 3, positive)));
                assert!(!b.pos.is_empty());
                assert!(b.pos.iter().all(|p| if positive {
                    p[axis] >= 3.0
                } else {
                    p[axis] <= 3.0
                }));
                let mut normal = [0.0; 3];
                normal[axis] = if positive { -1.0 } else { 1.0 };
                assert!(
                    b.pos
                        .iter()
                        .zip(&b.nrm)
                        .any(|(p, n)| p[axis] == 3.0 && *n == normal),
                    "missing exposed water face on axis {axis}"
                );
                assert!(b.col.iter().all(|c| *c == [0.1, 0.45, 0.95, 1.0]));
            }
        }
        assert!(w.amount([2, 2, 2]) > 0 && w.amount([3, 3, 3]) > 0);
    }
    #[test]
    fn water_surface_metrics_cover_the_whole_mesh_and_do_not_invent_heat() {
        let mut w = Water::new();
        assert!(w.edit_volume([2, 2, 2], true));
        let phase = surface_for(&w, [0; 3], 3, None, None);
        assert!(!phase.col.is_empty());
        assert!(phase.col.iter().all(|c| *c == [0.1, 0.45, 0.95, 1.0]));
        let heat = surface_for(&w, [0; 3], 1, None, None);
        assert!(heat.col.iter().all(|c| *c == laboratory::METRIC_UNKNOWN));
        let fill = surface_for(&w, [0; 3], 9, None, None);
        assert!(fill
            .col
            .iter()
            .all(|c| *c == laboratory::metric_colour(100, 100)));
        assert!(w.amount([2, 2, 2]) > 0);
    }
    #[test]
    fn empty_water_has_no_surface_or_draw_chunks() {
        let w = Water::new();
        assert!(w.chunks().next().is_none());
        assert!(surface(&w, [0; 3]).pos.is_empty());
    }
    #[test]
    fn boundary_water_has_both_outward_faces() {
        let mut w=Water::new();
        assert!(w.edit_volume([0,2,0],true));
        let b=surface(&w,[0;3]);
        assert!(b.nrm.contains(&[-1.,0.,0.]) && b.nrm.contains(&[0.,0.,-1.]));
        assert_eq!(b.idx.len(),36);
    }
    #[test]
    fn surface_tints_are_continuous_across_chunk_edges_without_extra_faces() {
        let mut w = Water::new();
        let s = MESH_SIDE;
        for x in s - 2..=s + 1 {
            for z in 2..=4 {
                assert!(w.edit_volume([x, 2, z], true));
            }
        }
        let left = surface(&w, [0, 0, 0]);
        let right = surface(&w, [1, 0, 0]);
        let vertex = |b: &MeshBuf, p: [f32; 3]| {
            b.pos
                .iter()
                .zip(&b.nrm)
                .zip(&b.col)
                .find_map(|((pos, normal), color)| {
                    (*pos == p && *normal == [0.0, 1.0, 0.0]).then_some(*color)
                })
                .expect("top vertex")
        };
        let p = [s as f32, 3.0, 3.0];
        assert_eq!(vertex(&left, p), vertex(&right, p));
        let alone = {
            let mut water = Water::new();
            water.edit_volume([2, 2, 2], true);
            surface(&water, [0; 3])
        };
        assert_eq!(
            alone.pos.len(),
            24,
            "one cell should still use only six faces"
        );
        assert_eq!(alone.idx.len(), 36);
    }
    #[test]
    fn exposed_edge_is_subtle_and_does_not_change_opacity() {
        let middle = top_colour(20.0, 30.0, 1.0, 0.0);
        let edge = top_colour(20.0, 30.0, 1.0, 1.0);
        assert!(edge[0] > middle[0] && edge[1] > middle[1]);
        assert!(edge[1] < 0.6, "edge must not turn a whole tile white");
        assert_eq!(edge[3], middle[3]);
    }
    #[test]
    fn ordinary_water_remains_translucent_without_extra_geometry() {
        let mut w = Water::new();
        assert!(w.edit_volume([2, 2, 2], true));
        let b = surface(&w, [0; 3]);
        assert_eq!((b.pos.len(), b.idx.len()), (24, 36));
        assert!(b.col.iter().all(|c| (0.30..=0.50).contains(&c[3])));
        assert!(b.col.iter().any(|c| c[3] < 0.40));
        assert!(w.amount([2, 2, 2]) > 0);
    }
    #[test]
    fn water_surface_lifecycle_handles_last_volume_removal_and_dry_generation_without_ecs_panic() {
        let mut app = panel::hud::tests::app();
        app.insert_resource(Assets::<Mesh>::default());
        app.insert_resource(Assets::<StandardMaterial>::default());
        app.add_systems(Update, draw);

        let count_surfaces = |app: &mut App| -> (usize, usize) {
            let surfaces = app
                .world_mut()
                .query_filtered::<Entity, With<Surface>>()
                .iter(app.world())
                .count();
            let meshes = app.world().resource::<Assets<Mesh>>().len();
            (surfaces, meshes)
        };

        // 1. Initially dry -> 0 surfaces, 0 meshes.
        app.update();
        assert_eq!(count_surfaces(&mut app), (0, 0));

        // 2. Water appears -> 1 regional Surface, 1 allocated Mesh.
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .water
            .edit_volume([20, 20, 20], true));
        app.update();
        assert_eq!(count_surfaces(&mut app), (1, 1));

        // 3. Last water volume disappears -> despawns cleanly with deferred command flush (no Entity despawned panic).
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .water
            .edit_volume([20, 20, 20], false));
        app.update();
        assert_eq!(count_surfaces(&mut app), (0, 0));

        // 4. Water reappears across two regions -> 2 regional Surfaces, 2 allocated Meshes.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert!(scene.sim.water.edit_volume([20, 20, 20], true));
            assert!(scene.sim.water.edit_volume([180, 20, 180], true));
        }
        app.update();
        assert_eq!(count_surfaces(&mut app), (2, 2));

        // 5. Scene generation switch directly onto a dry map -> cleans up all regional Surfaces & Meshes in one command pass.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert!(scene.sim.water.edit_volume([20, 20, 20], false));
            assert!(scene.sim.water.edit_volume([180, 20, 180], false));
            scene.generation = scene.generation.wrapping_add(1);
        }
        app.update();
        assert_eq!(count_surfaces(&mut app), (0, 0));
    }

    #[test]
    fn wave_normal_pyramid_is_unit_length_periodic_animated_and_freezes_on_pause() {
        let mut slopes = Vec::new();
        let mut map_t1 = Vec::new();
        fill_wave_normal_pyramid(0.0, &mut map_t1, &mut slopes);
        let map_t0 = map_t1.clone();
        let allocated = (map_t1.as_ptr(), slopes.as_ptr());
        fill_wave_normal_pyramid(0.45, &mut map_t1, &mut slopes);
        assert_eq!((map_t1.as_ptr(), slopes.as_ptr()), allocated);
        // 128^2 + 64^2 + 32^2 + 16^2 = 21760 texels * 4 bytes = 87040 bytes.
        assert_eq!(map_t0.len(), 87040);
        assert_ne!(map_t0, map_t1, "wave normal map must animate across simulation time");

        for px in map_t0.chunks_exact(4) {
            let nx = (px[0] as f32 / 255.0) * 2.0 - 1.0;
            let ny = (px[1] as f32 / 255.0) * 2.0 - 1.0;
            let nz = (px[2] as f32 / 255.0) * 2.0 - 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!((len - 1.0).abs() < 0.03, "expected unit normal, got len={len}");
            assert!(nz > 0.70, "water ripples must stay upward-facing");
        }

        // The paused scene presents the completed tick, irrespective of stale alpha.
        let mut app = panel::hud::tests::app();
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.tick = 40;
            scene.paused = true;
            scene.acc = 0.025;
            scene.present_alpha = Some((scene.generation, 39, scene.acc.to_bits(), 0.65));
            let t_paused_a = water_sim_time(&scene);
            assert_eq!(t_paused_a, 40.0 / sim_core::TICKS_PER_SECOND as f32);
            scene.present_alpha = Some((scene.generation, 39, scene.acc.to_bits(), 0.15));
            let t_paused_b = water_sim_time(&scene);
            assert_eq!(t_paused_a, t_paused_b);
            scene.paused = false;
            scene.present_alpha = Some((scene.generation, 40, scene.acc.to_bits(), 0.65));
            let live = water_sim_time(&scene);
            assert!((live - 39.65 / 20.0).abs() < 1e-6);
            scene.paused = true;
            assert_eq!(live, water_sim_time(&scene));
            scene.paused = false;
            assert_eq!(live, water_sim_time(&scene));
        }
    }

    #[test]
    fn beer_lambert_depth_absorption_darkens_and_deepens_multi_cell_water() {
        let shallow = top_colour_depth(16.0, 24.0, 0.5, 0.0, 0.5);
        let deep = top_colour_depth(16.0, 24.0, 1.0, 0.0, 3.8);
        assert!(deep[0] < shallow[0] && deep[1] < shallow[1]);
        assert!(deep[3] > shallow[3], "deeper column must absorb more light");
        assert!((0.30..=0.50).contains(&shallow[3]) && (0.30..=0.50).contains(&deep[3]));
    }

    #[test]
    fn optical_surface_corners_match_full_surface_pos_and_normal_y_bit_for_bit() {
        let mut w = Water::new();
        for x in 0..=10 {
            for z in 0..=9 {
                for y in 2..=(2 + ((x + z) % 3)) {
                    assert!(w.edit_volume([x, y, z], true));
                }
            }
        }
        for chunk in [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]] {
            let full = surface_for(&w, chunk, 0, None, None);
            let expected: Vec<[f32; 4]> = full
                .pos
                .iter()
                .zip(&full.nrm)
                .map(|(p, n)| [p[0], p[1], p[2], n[1]])
                .collect();
            let optical = surface_for_optical(&w, chunk);
            assert_eq!(optical, expected, "mismatch on chunk {chunk:?}");
        }
    }
}
