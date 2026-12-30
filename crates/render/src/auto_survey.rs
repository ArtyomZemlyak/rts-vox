//! Fast map-agnostic 14-layer `GroundSurvey` (`RTSVGS05`) synthesizer from any
//! authoritative `RangeLayout`.
//!
//! Uses `sim_core::blast::RangeTerrain::survey_layout` directly on the 1.6 m
//! (`PITCH = 16` dm) grid without allocating a voxel world or mutating sim
//! state. Produces surface normals, packed 16-bit heights, road verge and
//! track distances, riparian moisture, 2-sun horizon self-shadowing, 8-azimuth
//! sky openness, bent sky normals, diffuse valley bounce transfer, and clear
//! water optical extinction in `< 100 ms` on `10000 x 10000` (`625 x 625`) maps.

mod ecology;
mod hinterland;

use crate::ground_survey::{GroundSurvey, HEADER, LAYERS, MAX_BYTES};
use bevy::math::{Vec2, Vec3};
use modding::{
    ground_survey::{terrain_key, PITCH},
    range::RangeLayout,
};
use sim_core::blast::{road_contains, road_grade, RangeTerrain, ROAD_GRADE_SHOULDER};
use std::f32::consts::{FRAC_PI_2, SQRT_2, TAU};

/// Stock non-Proving-Ground modern `Mood::Golden` and `Mood::Dusk` sun angles
/// (`[elevation, azimuth]` in radians, matching `world_light.rs`).
pub const STOCK_SUNS: [[f32; 2]; 2] = [[0.42, -2.24], [0.19, -2.60]];

/// Proving Ground v2 `Mood::Golden` and `Mood::Dusk` sun angles.
pub const RANGE_SUNS: [[f32; 2]; 2] = [[0.448, -1.18], [0.245, -0.75]];

fn range_pad_surface(x: u32, z: u32, road: bool) -> u16 {
    if road {
        return 6;
    }
    const CELL: u32 = 80;
    let (gx, gz, u, v) = (x / CELL, z / CELL, x % CELL, z % CELL);
    let sample = |a: u32, b: u32| {
        let n = a.wrapping_mul(73_856_093) ^ b.wrapping_mul(19_349_663);
        (n ^ n >> 11 ^ n >> 21) & 255
    };
    let blend = sample(gx, gz) * (CELL - u) * (CELL - v)
        + sample(gx + 1, gz) * u * (CELL - v)
        + sample(gx, gz + 1) * (CELL - u) * v
        + sample(gx + 1, gz + 1) * u * v;
    let fine = (x / 20).wrapping_mul(83_492_791) ^ (z / 20).wrapping_mul(53_422_681);
    if blend / (CELL * CELL) + fine % 17 < 102 {
        7
    } else {
        8
    }
}

fn foundation_tuning() -> &'static modding::foundation::Foundation {
    static T: std::sync::OnceLock<modding::foundation::Foundation> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        modding::foundation::Foundation::from_ron(include_str!(
            "../../../data/range-foundation.ron"
        ))
        .expect("foundation tuning")
    })
}

fn foundation_blocks(layout: &RangeLayout) -> Vec<modding::range::RangeBlock> {
    let t = foundation_tuning();
    layout
        .units
        .iter()
        .map(|u| (u.kind, u.at))
        .chain((!layout.battle).then_some((layout.gun_kind, layout.gun)))
        .filter(|(kind, _)| kind.emplacement())
        .map(|(kind, at)| {
            let unit = sim_core::blast::RangeUnit::of_kind(kind, at);
            let shape = unit.motion.probe_shape(&unit.body);
            let half =
                std::array::from_fn::<_, 2, _>(|a| shape.half[a].max(shape.support[a]) + t.margin);
            modding::range::RangeBlock {
                min: [at[0] - half[0], (at[1] - t.depth).max(0), at[2] - half[1]],
                max: [at[0] + half[0] + 1, at[1], at[2] + half[1] + 1],
                material: t.material,
            }
        })
        .collect()
}

#[inline(always)]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) * (1.0 / (edge1 - edge0))).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[inline(always)]
fn point_segment_dist(px: f32, pz: f32, a: [i32; 2], b: [i32; 2]) -> f32 {
    let (ax, az) = (a[0] as f32, a[1] as f32);
    let (dx, dz) = (b[0] as f32 - ax, b[1] as f32 - az);
    let len2 = dx * dx + dz * dz;
    if len2 <= 1e-6 {
        return ((px - ax).powi(2) + (pz - az).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (pz - az) * dz) / len2).clamp(0.0, 1.0);
    let (qx, qz) = (ax + t * dx, az + t * dz);
    ((px - qx).powi(2) + (pz - qz).powi(2)).sqrt()
}

/// Topological 1D-lerp horizon shadow sweep across the heightfield in `O(nx * nz)`.
fn compute_sun_visibility(heights: &[f32], nx: usize, nz: usize, sun_angles: [f32; 2]) -> Vec<f32> {
    let n = nx * nz;
    let sun = -Vec3::from(crate::look::sun_dir_at(sun_angles[0], sun_angles[1]));
    let sh = (sun.x * sun.x + sun.z * sun.z).sqrt();
    if sh < 1e-4 || sun.y <= 0.005 || nx < 2 || nz < 2 {
        return vec![1.0; n];
    }

    let mut vis = vec![1.0f32; n];
    let pitch = PITCH as f32;

    if sun.x.abs() >= sun.z.abs() {
        // Outer loop over X uses only a 1-column L1-resident envelope (`nz` floats).
        let dz = sun.z / sun.x.abs();
        let drop = (1.0 + dz * dz).sqrt() * pitch * (sun.y / sh);
        let mut prev_col = vec![0.0f32; nz];
        let mut cur_col = vec![0.0f32; nz];
        let step_x_pos = sun.x >= 0.0;
        let first_x = if step_x_pos { nx - 1 } else { 0 };
        for iz in 0..nz {
            prev_col[iz] = heights[iz * nx + first_x];
        }
        for step in 1..nx {
            let ix = if step_x_pos { nx - 1 - step } else { step };
            for iz in 0..nz {
                let idx = iz * nx + ix;
                let h0 = heights[idx];
                let uz = iz as f32 + dz;
                if uz < 0.0 || uz > (nz - 1) as f32 {
                    cur_col[iz] = h0;
                    continue;
                }
                let z0 = (uz as usize).min(nz - 1);
                let z1 = (z0 + 1).min(nz - 1);
                let fz = uz - z0 as f32;
                let upstream = prev_col[z0] + (prev_col[z1] - prev_col[z0]) * fz - drop;
                if upstream > h0 {
                    cur_col[iz] = upstream;
                    vis[idx] = 1.0 - smoothstep(1.5, 14.0, upstream - h0);
                } else {
                    cur_col[iz] = h0;
                }
            }
            std::mem::swap(&mut prev_col, &mut cur_col);
        }
    } else {
        // Outer loop over Z uses only a 1-row L1-resident envelope (`nx` floats).
        let dx = sun.x / sun.z.abs();
        let drop = (1.0 + dx * dx).sqrt() * pitch * (sun.y / sh);
        let mut prev_row = vec![0.0f32; nx];
        let mut cur_row = vec![0.0f32; nx];
        let step_z_pos = sun.z >= 0.0;
        let first_z = if step_z_pos { nz - 1 } else { 0 };
        prev_row.copy_from_slice(&heights[first_z * nx..(first_z + 1) * nx]);
        for step in 1..nz {
            let iz = if step_z_pos { nz - 1 - step } else { step };
            let row_base = iz * nx;
            for ix in 0..nx {
                let h0 = heights[row_base + ix];
                let ux = ix as f32 + dx;
                if ux < 0.0 || ux > (nx - 1) as f32 {
                    cur_row[ix] = h0;
                    continue;
                }
                let x0 = (ux as usize).min(nx - 1);
                let x1 = (x0 + 1).min(nx - 1);
                let fx = ux - x0 as f32;
                let upstream = prev_row[x0] + (prev_row[x1] - prev_row[x0]) * fx - drop;
                if upstream > h0 {
                    cur_row[ix] = upstream;
                    vis[row_base + ix] = 1.0 - smoothstep(1.5, 14.0, upstream - h0);
                } else {
                    cur_row[ix] = h0;
                }
            }
            std::mem::swap(&mut prev_row, &mut cur_row);
        }
    }
    vis
}

#[inline(always)]
fn eval_cos2(h0: f32, u0: f32, u1: f32, u2: f32) -> f32 {
    if u2 > h0 {
        0.32 * (1.0 - smoothstep(0.0, 28.0, u2 - h0) * 0.62)
    } else if u1 > h0 {
        0.67 - 0.35 * smoothstep(0.0, 18.0, u1 - h0)
    } else if u0 > h0 {
        1.0 - 0.33 * smoothstep(0.0, 14.0, u0 - h0)
    } else {
        1.0
    }
}

/// L1-cache-resident 8-azimuth horizon envelope sweep (`O(nx * nz)` with only
/// `3 * nx` floats of working memory instead of full-grid envelope allocations).
fn compute_sky_openness_and_bend(
    heights: &[f32],
    nx: usize,
    nz: usize,
) -> (Vec<f32>, Vec<Vec2>) {
    let n = nx * nz;
    let mut open_sum = vec![0.0f32; n];
    let mut bend_sum = vec![Vec2::ZERO; n];
    if nx == 0 || nz == 0 {
        return (open_sum, bend_sum);
    }

    let step_card = PITCH as f32;
    let (dc0, dc1, dc2) = (step_card * 0.25, step_card * 0.70, step_card * 1.45);

    // 1. +X and -X horizontal scanlines: purely register-resident!
    for iz in 0..nz {
        let row = iz * nx;
        // +Xhorizon (sweep right-to-left)
        let mut e0 = heights[row + nx - 1];
        let mut e1 = e0;
        let mut e2 = e0;
        open_sum[row + nx - 1] += 1.0;
        bend_sum[row + nx - 1].x += 1.0;
        for ix in (0..nx - 1).rev() {
            let idx = row + ix;
            let h0 = heights[idx];
            let (u0, u1, u2) = (e0 - dc0, e1 - dc1, e2 - dc2);
            e0 = h0.max(u0);
            e1 = h0.max(u1);
            e2 = h0.max(u2);
            let c2 = eval_cos2(h0, u0, u1, u2);
            open_sum[idx] += c2;
            bend_sum[idx].x += c2;
        }
        // -X horizon (sweep left-to-right)
        e0 = heights[row];
        e1 = e0;
        e2 = e0;
        open_sum[row] += 1.0;
        bend_sum[row].x -= 1.0;
        for ix in 1..nx {
            let idx = row + ix;
            let h0 = heights[idx];
            let (u0, u1, u2) = (e0 - dc0, e1 - dc1, e2 - dc2);
            e0 = h0.max(u0);
            e1 = h0.max(u1);
            e2 = h0.max(u2);
            let c2 = eval_cos2(h0, u0, u1, u2);
            open_sum[idx] += c2;
            bend_sum[idx].x -= c2;
        }
    }

    // 2. Vertical & diagonal sweeps using a single 1-row L1 buffer (`[f32; 3]` per X).
    let mut prev = vec![[0.0f32; 3]; nx];
    let mut curr = vec![[0.0f32; 3]; nx];
    let step_diag = PITCH as f32 * SQRT_2;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;

    for (sx, sz) in [(0isize, 1isize), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
        let diag = sx != 0;
        let (d0, d1, d2) = if diag {
            (step_diag * 0.25, step_diag * 0.70, step_diag * 1.45)
        } else {
            (dc0, dc1, dc2)
        };
        let dir2 = if diag {
            Vec2::new(sx as f32 * inv_sqrt2, sz as f32 * inv_sqrt2)
        } else {
            Vec2::new(0.0, sz as f32)
        };
        let first_z = if sz > 0 { nz - 1 } else { 0 };
        let base0 = first_z * nx;
        for ix in 0..nx {
            let h0 = heights[base0 + ix];
            prev[ix] = [h0, h0, h0];
            open_sum[base0 + ix] += 1.0;
            bend_sum[base0 + ix] += dir2;
        }
        for step in 1..nz {
            let iz = if sz > 0 { nz - 1 - step } else { step };
            let row = iz * nx;
            for ix in 0..nx {
                let idx = row + ix;
                let h0 = heights[idx];
                let ux = ix as isize + sx;
                if ux < 0 || ux >= nx as isize {
                    curr[ix] = [h0, h0, h0];
                    open_sum[idx] += 1.0;
                    bend_sum[idx] += dir2;
                    continue;
                }
                let p = prev[ux as usize];
                let (u0, u1, u2) = (p[0] - d0, p[1] - d1, p[2] - d2);
                curr[ix] = [h0.max(u0), h0.max(u1), h0.max(u2)];
                let c2 = eval_cos2(h0, u0, u1, u2);
                open_sum[idx] += c2;
                bend_sum[idx] += dir2 * c2;
            }
            std::mem::swap(&mut prev, &mut curr);
        }
    }

    for i in 0..n {
        open_sum[i] = (open_sum[i] * 0.125).clamp(0.12, 1.0);
        bend_sum[i] *= 0.125;
    }
    (open_sum, bend_sum)
}

fn spread_shore_reach(reach: &mut [f32], heights: &[f32], nx: usize) {
    let n = reach.len();
    let loss = |at: usize, nb: usize, dist: f32| {
        0.062 * dist + 0.018 * (heights[at] - heights[nb]).max(0.0)
    };
    for reverse in [false, true] {
        let index = |i: usize| if reverse { n - 1 - i } else { i };
        for cell in 0..n {
            let at = index(cell);
            let col = cell % nx;
            let mut best = reach[at];
            let mut visit = |neighbour: usize, dist: f32| {
                let j = index(neighbour);
                best = best.max(reach[j] - loss(at, j, dist));
            };
            if col > 0 {
                visit(cell - 1, 1.0);
            }
            if cell >= nx {
                visit(cell - nx, 1.0);
                if col > 0 {
                    visit(cell - nx - 1, SQRT_2);
                }
                if col + 1 < nx {
                    visit(cell - nx + 1, SQRT_2);
                }
            }
            reach[at] = best;
        }
    }
}

/// Fast direct column sampler for layouts without stock procedural noise
/// (`!map.procedural_relief`), avoiding `map.clone()` and `TreeCache` setup on
/// `10000 x 10000` battle maps. Natural columns match `RangeTerrain::survey_layout`
/// bit for bit (ramps, road shoulders, zones, rock uplift, heightfield materials,
/// tree habitat). Columns under foundations or non-water blocks walk the same
/// voxel precedence as `RangeTerrain::at` (foundations, then blocks latest first)
/// and report the actual exposed top, so air-carved base pads read as the pad.
fn sample_columns_fast(map: &RangeLayout, nx: usize, nz: usize) -> Vec<[u16; 4]> {
    if map.procedural_relief || map.course.is_some() || !map.authored_surface && !map.battle {
        return RangeTerrain::survey_layout(map.clone());
    }
    let n = nx * nz;
    let ground_lvl = map.ground_level;
    let ground_u = ground_lvl.max(0) as u32;
    let max_world_y = map.size[1] as i32;
    let pitch_i = PITCH as i32;
    let half_p = pitch_i / 2;

    // Bin horizontal features into 128 dm (8-survey-cell) tiles, the same tile as
    // `RangeTerrain`'s broad phase, so per-cell candidate lists stay short.
    const BIN: i32 = 128;
    let bx_n = (map.size[0].div_ceil(BIN as u32).max(1) as usize) + 1;
    let bz_n = (map.size[2].div_ceil(BIN as u32).max(1) as usize) + 1;
    let b_count = bx_n * bz_n;

    #[derive(Clone, Default)]
    struct CellBin {
        foundations: Vec<usize>,
        zones: Vec<usize>,
        mounds: Vec<usize>,
        peaks: Vec<usize>,
        ridges: Vec<usize>,
        canyons: Vec<usize>,
        necks: Vec<usize>,
        ramps: Vec<usize>,
        roads: Vec<(usize, usize)>,
        blocks: Vec<usize>,
    }
    let empty_bin = CellBin::default();
    let mut bins = vec![CellBin::default(); b_count];
    let mut add_box = |lo: [i32; 2], hi: [i32; 2], mut f: Box<dyn FnMut(&mut CellBin)>| {
        if hi[0] <= 0 || hi[1] <= 0 || hi[0] <= lo[0] || hi[1] <= lo[1] {
            return;
        }
        let x0 = (lo[0].max(0) / BIN) as usize;
        let x1 = ((hi[0] - 1).max(0) / BIN) as usize;
        let z0 = (lo[1].max(0) / BIN) as usize;
        let z1 = ((hi[1] - 1).max(0) / BIN) as usize;
        if x0 >= bx_n || z0 >= bz_n {
            return;
        }
        for bz in z0..=z1.min(bz_n - 1) {
            for bx in x0..=x1.min(bx_n - 1) {
                f(&mut bins[bz * bx_n + bx]);
            }
        }
    };
    let foundations = foundation_blocks(map);
    for (i, fnd) in foundations.iter().enumerate() {
        add_box(
            [fnd.min[0], fnd.min[2]],
            [fnd.max[0], fnd.max[2]],
            Box::new(move |b| b.foundations.push(i)),
        );
    }
    for (i, z) in map.zones.iter().enumerate() {
        add_box(z.min, z.max, Box::new(move |b| b.zones.push(i)));
    }
    for (i, m) in map.mounds.iter().enumerate() {
        add_box(
            [m.min[0], m.min[2]],
            [m.max[0], m.max[2]],
            Box::new(move |b| b.mounds.push(i)),
        );
    }
    let peak_bounds: Vec<([i32; 2], [i32; 2])> = map.peaks.iter().map(|p| p.bounds()).collect();
    let ridge_bounds: Vec<([i32; 2], [i32; 2])> = map.ridges.iter().map(|r| r.bounds()).collect();
    let canyon_bounds: Vec<([i32; 2], [i32; 2])> = map.canyons.iter().map(|c| c.bounds()).collect();
    for (i, &(lo, hi)) in peak_bounds.iter().enumerate() {
        add_box(lo, hi, Box::new(move |b| b.peaks.push(i)));
    }
    for (i, &(lo, hi)) in ridge_bounds.iter().enumerate() {
        add_box(lo, hi, Box::new(move |b| b.ridges.push(i)));
    }
    for (i, &(lo, hi)) in canyon_bounds.iter().enumerate() {
        add_box(lo, hi, Box::new(move |b| b.canyons.push(i)));
    }
    for (i, nk) in map.necks.iter().enumerate() {
        let (lo, hi) = nk.bounds();
        add_box(lo, hi, Box::new(move |b| b.necks.push(i)));
    }
    for (i, rp) in map.canyon_ramps.iter().enumerate() {
        let (lo, hi) = rp.bounds();
        add_box(lo, hi, Box::new(move |b| b.ramps.push(i)));
    }
    for (i, road) in map.roads.iter().enumerate() {
        let pad = road.width / 2 + ROAD_GRADE_SHOULDER;
        for (seg_i, seg) in road.points.windows(2).enumerate() {
            let lo = [
                seg[0][0].min(seg[1][0]) - pad,
                seg[0][1].min(seg[1][1]) - pad,
            ];
            let hi = [
                seg[0][0].max(seg[1][0]) + pad + 1,
                seg[0][1].max(seg[1][1]) + pad + 1,
            ];
            add_box(lo, hi, Box::new(move |b| b.roads.push((i, seg_i))));
        }
    }
    for (i, blk) in map.blocks.iter().enumerate() {
        add_box(
            [blk.min[0], blk.min[2]],
            [blk.max[0], blk.max[2]],
            Box::new(move |b| b.blocks.push(i)),
        );
    }

    let bin_at = |x: i32, z: i32| -> &CellBin {
        if x < 0 || z < 0 {
            return &empty_bin;
        }
        let bx = (x / BIN) as usize;
        let bz = (z / BIN) as usize;
        if bx >= bx_n || bz >= bz_n {
            &empty_bin
        } else {
            &bins[bz * bx_n + bx]
        }
    };
    let road_at_bin = |bin: &CellBin, x: u32, z: u32, margin: i32| -> bool {
        bin.roads.iter().any(|&(ri, si)| {
            let road = &map.roads[ri];
            road_contains(
                x,
                z,
                road.points[si],
                road.points[si + 1],
                (road.width / 2 + margin) as i128,
            )
        })
    };
    let road_ground_bin = |bin: &CellBin, x: i32, z: i32, natural: u32| -> u32 {
        if natural <= ground_u {
            return natural;
        }
        let rise = natural - ground_u;
        let mut grade = rise;
        for &(ri, si) in &bin.roads {
            let road = &map.roads[ri];
            let (a, b) = (road.points[si], road.points[si + 1]);
            if let Some(g) = road_grade(x, z, a, b, road.width / 2, rise) {
                grade = grade.min(g);
            }
        }
        ground_u + grade
    };
    let canyon_floor_bin = |bin: &CellBin, x: i32, z: i32| -> Option<i32> {
        if bin.necks.iter().any(|&ni| map.necks[ni].contains(x, z)) {
            return None;
        }
        let mut floor: Option<i32> = None;
        for &ci in &bin.canyons {
            let (lo, hi) = canyon_bounds[ci];
            if x < lo[0] || x >= hi[0] || z < lo[1] || z >= hi[1] {
                continue;
            }
            if let Some(cf) = map.canyons[ci].floor(x, z, ground_lvl) {
                floor = Some(floor.map_or(cf, |old| old.min(cf)));
            }
        }
        floor
    };
    let canyon_ramp_bin = |bin: &CellBin, x: i32, z: i32| -> Option<i32> {
        bin.ramps
            .iter()
            .filter_map(|&ri| map.canyon_ramps[ri].height(x, z))
            .max()
    };
    let tree_cell_exists = |cx: u32, cz: u32| -> bool {
        let Some(site) = modding::range::TreeSite::in_cell(Some(map), cx, cz) else {
            return false;
        };
        let (tx, tz) = (site.x, site.z);
        let (tx_i, tz_i) = (tx as i32, tz as i32);
        if (tx_i >= map.clear_min[0] - 10
            && tx_i < map.clear_max[0] + 10
            && tz_i >= map.clear_min[1] - 10
            && tz_i < map.clear_max[1] + 10)
            || ((328..425).contains(&tx) && (273..332).contains(&tz))
            || (tx < 448 && (298..=386).contains(&tz))
        {
            return false;
        }
        let t_bin = bin_at(tx_i, tz_i);
        !road_at_bin(t_bin, tx, tz, 10)
            && canyon_floor_bin(t_bin, tx_i, tz_i).is_none()
            && canyon_ramp_bin(t_bin, tx_i, tz_i).is_none()
    };

    // Tree habitat is constant across each 28 x 28 lattice cell (as in `RangeTerrain::with_tree_cache`).
    let tree_w = map.size[0].div_ceil(28) as usize;
    let tree_h = map.size[2].div_ceil(28) as usize;
    let tree_rows = |cz0: usize, cz1: usize| -> Vec<bool> {
        let mut out = Vec::with_capacity((cz1 - cz0) * tree_w);
        for cz in cz0..cz1 {
            for cx in 0..tree_w {
                out.push(tree_cell_exists(cx as u32, cz as u32));
            }
        }
        out
    };
    let tree_cells: Vec<bool> = if tree_w * tree_h >= 4096 && tree_h >= 2 {
        split_rows(tree_h, tree_rows)
    } else {
        tree_rows(0, tree_h)
    };

    let stock = !map.authored_surface;
    let eval_rows = |z_start: usize, z_end: usize| -> Vec<[u16; 4]> {
        let mut chunk = Vec::with_capacity((z_end - z_start) * nx);
        let mut spill_spans: Vec<(i32, i32, u16)> = Vec::new();
        for iz in z_start..z_end {
            let wz = iz as i32 * pitch_i + half_p;
            let z_u = wz as u32;
            let bz = (wz / BIN) as usize;
            for ix in 0..nx {
                let wx = ix as i32 * pitch_i + half_p;
                let x_u = wx as u32;
                let bin = &bins[bz * bx_n + (wx / BIN) as usize];

                let on_road = road_at_bin(bin, x_u, z_u, 0);

                let base_hf = map
                    .heightfield
                    .as_ref()
                    .and_then(|hf| hf.height(wx, wz))
                    .unwrap_or(ground_lvl);

                let mut mound_h = base_hf;
                // Highest rock-forming feature (rock mounds, peaks, ridges) at this column.
                let mut rock_h = i32::MIN;
                for &mi in &bin.mounds {
                    if let Some(mh) = map.mound_height(mi, wx, wz) {
                        mound_h = mound_h.max(mh);
                        if map.rock_mounds.contains(&(mi as u16)) {
                            rock_h = rock_h.max(mh);
                        }
                    }
                }
                for &pi in &bin.peaks {
                    let (lo, hi) = peak_bounds[pi];
                    if wx >= lo[0] && wx < hi[0] && wz >= lo[1] && wz < hi[1] {
                        if let Some(ph) = map.peaks[pi].height(wx, wz, ground_lvl) {
                            mound_h = mound_h.max(ph);
                            rock_h = rock_h.max(ph);
                        }
                    }
                }
                for &ri in &bin.ridges {
                    let (lo, hi) = ridge_bounds[ri];
                    if wx >= lo[0] && wx < hi[0] && wz >= lo[1] && wz < hi[1] {
                        if let Some(rh) = map.ridges[ri].height(wx, wz, ground_lvl) {
                            mound_h = mound_h.max(rh);
                            rock_h = rock_h.max(rh);
                        }
                    }
                }
                let mound_u = mound_h.max(0) as u32;

                let mut zone_h: Option<i32> = None;
                let mut in_unleveled_zone = false;
                for &zi in &bin.zones {
                    let z = &map.zones[zi];
                    if !z.contains([wx, wz], 0) {
                        continue;
                    }
                    if let Some(lvl) = z.level {
                        zone_h = Some(lvl);
                        break;
                    }
                    in_unleveled_zone = true;
                }
                if zone_h.is_none() && in_unleveled_zone {
                    zone_h = Some(road_ground_bin(bin, wx, wz, mound_u) as i32);
                }

                let (c_ground, mountain, lane) = if let Some(zh) = zone_h {
                    (zh.max(0) as u32, false, false)
                } else {
                    let layout_pad = stock
                        && wx >= map.clear_min[0]
                        && wx < map.clear_max[0]
                        && wz >= map.clear_min[1]
                        && wz < map.clear_max[1];
                    let unit_pad =
                        stock && (337..415).contains(&x_u) && (282..322).contains(&z_u);
                    let stock_flat = layout_pad
                        || unit_pad
                        || (stock && x_u < 448 && (298..387).contains(&z_u));
                    let cg = if stock_flat {
                        ground_u
                    } else {
                        road_ground_bin(bin, wx, wz, mound_u)
                    };
                    let cg_i = cg as i32;
                    // Ungraded columns (the common case) compare against the tracked maximum;
                    // only a road-graded or flattened column needs the exact per-feature probe.
                    let is_mtn = cg > ground_u
                        && if cg_i == mound_h {
                            rock_h == cg_i
                        } else {
                            rock_h >= cg_i
                                && (bin.mounds.iter().any(|&mi| {
                                    map.rock_mounds.contains(&(mi as u16))
                                        && map.mound_height(mi, wx, wz) == Some(cg_i)
                                }) || bin.peaks.iter().any(|&pi| {
                                    let (lo, hi) = peak_bounds[pi];
                                    wx >= lo[0]
                                        && wx < hi[0]
                                        && wz >= lo[1]
                                        && wz < hi[1]
                                        && map.peaks[pi].height(wx, wz, ground_lvl) == Some(cg_i)
                                }) || bin.ridges.iter().any(|&ri| {
                                    let (lo, hi) = ridge_bounds[ri];
                                    wx >= lo[0]
                                        && wx < hi[0]
                                        && wz >= lo[1]
                                        && wz < hi[1]
                                        && map.ridges[ri].height(wx, wz, ground_lvl) == Some(cg_i)
                                }))
                        };
                    let ln = stock && (322..351).contains(&z_u) && x_u < 414;
                    (cg, is_mtn, ln)
                };

                let cut = canyon_floor_bin(bin, wx, wz);
                let ramp = canyon_ramp_bin(bin, wx, wz);

                let natural_h: i32 = if let Some(rh) = ramp {
                    rh.max(0)
                } else if let Some(cf) = cut {
                    (c_ground as i32).min(cf.max(0))
                } else {
                    c_ground as i32
                };

                let natural_mat_at = |y: i32| -> u16 {
                    if let Some(rh) = ramp {
                        return if y >= rh {
                            0
                        } else if y + 1 == rh {
                            8
                        } else {
                            6
                        };
                    }
                    if cut.is_some_and(|cf| y >= cf) {
                        return 0;
                    }
                    if let Some(zh) = zone_h {
                        return if y < zh {
                            if y == zh - 1 {
                                range_pad_surface(x_u, z_u, on_road)
                            } else {
                                map.subsoil_material
                            }
                        } else {
                            0
                        };
                    }
                    if (y as u32) < c_ground {
                        let cg_i = c_ground as i32;
                        if y + 1 == cg_i {
                            if lane || on_road {
                                8
                            } else if mountain {
                                6
                            } else if let Some(hf_mat) = map
                                .heightfield
                                .as_ref()
                                .filter(|hf| hf.height(wx, wz) == Some(cg_i))
                                .and_then(|hf| hf.material(wx, wz))
                            {
                                hf_mat
                            } else {
                                7
                            }
                        } else if mountain && y >= ground_lvl {
                            6
                        } else {
                            map.subsoil_material
                        }
                    } else {
                        0
                    }
                };

                let mut inline_spans = [(0i32, 0i32, 0u16); 16];
                let mut span_len = 0usize;
                spill_spans.clear();
                let mut push_span = |span: (i32, i32, u16)| {
                    if spill_spans.is_empty() {
                        if span_len < inline_spans.len() {
                            inline_spans[span_len] = span;
                            span_len += 1;
                        } else {
                            spill_spans.extend_from_slice(&inline_spans);
                            spill_spans.push(span);
                        }
                    } else {
                        spill_spans.push(span);
                    }
                };
                for &fi in bin.foundations.iter().rev() {
                    let b = &foundations[fi];
                    if wx >= b.min[0]
                        && wx < b.max[0]
                        && wz >= b.min[2]
                        && wz < b.max[2]
                        && b.max[1] > b.min[1]
                    {
                        push_span((b.min[1], b.max[1], b.material));
                    }
                }
                for &bi in bin.blocks.iter().rev() {
                    let b = &map.blocks[bi];
                    if b.material != modding::water::MATERIAL && b.max[1] > b.min[1] {
                        for span in map.block_runs(b, wx, wz) {
                            push_span(span);
                        }
                    }
                }
                let spans: &[(i32, i32, u16)] = if spill_spans.is_empty() {
                    &inline_spans[..span_len]
                } else {
                    &spill_spans
                };

                let (h, mat) = if spans.is_empty() {
                    let m = if natural_h > 0 {
                        natural_mat_at(natural_h - 1)
                    } else {
                        0
                    };
                    (natural_h, m)
                } else {
                    let voxel_mat_at = |y: i32| -> u16 {
                        for &(lo, hi, m) in spans {
                            if y >= lo && y < hi {
                                return m;
                            }
                        }
                        if y >= 0 && y < natural_h {
                            natural_mat_at(y)
                        } else {
                            0
                        }
                    };
                    let mut h = natural_h;
                    while h > 0 && voxel_mat_at(h - 1) == 0 {
                        h -= 1;
                    }
                    while h < max_world_y && !matches!(voxel_mat_at(h), 0 | 4 | 5) {
                        h += 1;
                    }
                    let m = if h > 0 { voxel_mat_at(h - 1) } else { 0 };
                    (h, m)
                };

                let mut water_top: u16 = 0;
                for &bi in &bin.blocks {
                    let b = &map.blocks[bi];
                    if b.material == modding::water::MATERIAL
                        && b.max[1] > h
                        && b.contains([wx, b.min[1], wz])
                    {
                        water_top = water_top.max(b.max[1] as u16);
                    }
                }

                let in_forest = zone_h.is_none()
                    && tree_cells[(z_u / 28) as usize * tree_w + (x_u / 28) as usize];
                let flags = u16::from(in_forest) | (u16::from(on_road) << 1);
                chunk.push([h.max(0) as u16, mat, water_top, flags]);
            }
        }
        chunk
    };

    if n >= 16_384 && nz >= 4 {
        split_rows(nz, eval_rows)
    } else {
        eval_rows(0, nz)
    }
}

/// Evaluate `rows(start, end)` over `0..count` on up to four scoped workers
/// (bounded, independent of the logical CPU count) and concatenate in row order.
fn split_rows<T: Send>(count: usize, rows: impl Fn(usize, usize) -> Vec<T> + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 4)
        .min(count.max(1));
    if workers <= 1 {
        return rows(0, count);
    }
    let per = count.div_ceil(workers);
    let rows = &rows;
    let mut parts: Vec<Vec<T>> = std::thread::scope(|s| {
        let handles: Vec<_> = (1..workers)
            .map(|w| {
                let (a, b) = ((w * per).min(count), ((w + 1) * per).min(count));
                s.spawn(move || rows(a, b))
            })
            .collect();
        let mut parts = vec![rows(0, per.min(count))];
        parts.extend(handles.into_iter().map(|h| h.join().expect("auto_survey worker")));
        parts
    });
    let mut out = std::mem::take(&mut parts[0]);
    for part in parts.into_iter().skip(1) {
        out.extend(part);
    }
    out
}

/// Synthesize a complete 14-layer `GroundSurvey` (`RTSVGS05`) for `map` using
/// stock non-PG `Mood::Golden` and `Mood::Dusk` sun directions.
pub fn synthesize(map: &RangeLayout) -> Result<GroundSurvey, String> {
    synthesize_with_suns(map, STOCK_SUNS)
}

/// Synthesize a complete 14-layer `GroundSurvey` (`RTSVGS05`) for `map` with
/// explicit `[elevation, azimuth]` sun directions (radians).
pub fn synthesize_with_suns(map: &RangeLayout, suns: [[f32; 2]; 2]) -> Result<GroundSurvey, String> {
    build(map, suns, false)
}

/// Display fallback for maps without a matching authored backdrop. Keep the
/// interior-only sampler available to terrain tools and headless checks.
pub fn landscape_with_suns(map: &RangeLayout, suns: [[f32; 2]; 2]) -> Result<GroundSurvey, String> {
    build(map, suns, true)
}

fn build(map: &RangeLayout, suns: [[f32; 2]; 2], surroundings: bool) -> Result<GroundSurvey, String> {
    let size = [map.size[0], map.size[2]];
    if size
        .iter()
        .any(|&v| !(128..=16384).contains(&v) || v % PITCH != 0)
    {
        return Err("map horizontal dimensions must be multiples of 16 in 128..=16384".into());
    }
    if suns.iter().any(|&[e, a]| {
        !(0.0..=FRAC_PI_2).contains(&e) || !a.is_finite() || a.abs() > TAU
    }) {
        return Err("invalid auto-survey sun angles".into());
    }
    let [nx, nz] = size.map(|v| (v / PITCH) as usize);
    let n = nx * nz;
    let plane_bytes = n * 4;
    let total_bytes = HEADER + plane_bytes * LAYERS as usize;
    if total_bytes > MAX_BYTES {
        return Err("auto-survey exceeds MAX_BYTES".into());
    }

    let cols = sample_columns_fast(map, nx, nz);
    if cols.len() != n {
        return Err("survey_layout cell count mismatch".into());
    }

    let mut heights = Vec::with_capacity(n);
    let mut shore = Vec::with_capacity(n);
    for &c in &cols {
        heights.push(f32::from(c[0]));
        let submerged = c[2] > c[0] || c[1] == modding::water::MATERIAL;
        shore.push(if submerged { 1.0 } else { 0.0 });
    }
    spread_shore_reach(&mut shore, &heights, nx);

    // Road verge signed distance & track centreline distance (bounded to segment AABBs).
    let mut verge_signed = vec![80.0f32; n];
    let mut track_centre = vec![96.0f32; n];
    let pitch_i = PITCH as i32;
    for road in &map.roads {
        let half_w = road.width as f32 * 0.5;
        let reach = road.width / 2 + 96;
        for seg in road.points.windows(2) {
            let (a, b) = (seg[0], seg[1]);
            let min_x = ((a[0].min(b[0]) - reach).max(0) / pitch_i) as usize;
            let max_x = (((a[0].max(b[0]) + reach).max(0) / pitch_i) as usize).min(nx - 1);
            let min_z = ((a[1].min(b[1]) - reach).max(0) / pitch_i) as usize;
            let max_z = (((a[1].max(b[1]) + reach).max(0) / pitch_i) as usize).min(nz - 1);
            for iz in min_z..=max_z {
                let wz = (iz * PITCH as usize + (PITCH / 2) as usize) as f32;
                for ix in min_x..=max_x {
                    let wx = (ix * PITCH as usize + (PITCH / 2) as usize) as f32;
                    let d = point_segment_dist(wx, wz, a, b);
                    let idx = iz * nx + ix;
                    track_centre[idx] = track_centre[idx].min(d);
                    verge_signed[idx] = verge_signed[idx].min(d - half_w);
                }
            }
        }
    }
    for (idx, &c) in cols.iter().enumerate() {
        if (c[3] & 2) != 0 {
            verge_signed[idx] = verge_signed[idx].min(-8.0);
            track_centre[idx] = track_centre[idx].min(8.0);
        }
    }

    let ((sun_vis_0, sun_vis_1), (openness, sky_bend)) = if n >= 16_384 {
        std::thread::scope(|s| {
            let h_suns = s.spawn(|| {
                (
                    compute_sun_visibility(&heights, nx, nz, suns[0]),
                    compute_sun_visibility(&heights, nx, nz, suns[1]),
                )
            });
            let open_bend = compute_sky_openness_and_bend(&heights, nx, nz);
            (h_suns.join().expect("auto_survey sun worker"), open_bend)
        })
    } else {
        (
            (
                compute_sun_visibility(&heights, nx, nz, suns[0]),
                compute_sun_visibility(&heights, nx, nz, suns[1]),
            ),
            compute_sky_openness_and_bend(&heights, nx, nz),
        )
    };

    let h_at = |x: isize, z: isize| -> f32 {
        let cx = x.clamp(0, nx as isize - 1) as usize;
        let cz = z.clamp(0, nz as isize - 1) as usize;
        heights[cz * nx + cx]
    };
    let mut normals = vec![Vec3::Y; n];
    let mut concavity = vec![0.0f32; n];
    let mut rock_mask = vec![0.0f32; n];
    let mut forest_raw = vec![0.0f32; n];

    let inv_sobel = 1.0 / (8.0 * PITCH as f32);
    for iz in 0..nz {
        let z = iz as isize;
        for ix in 0..nx {
            let x = ix as isize;
            let idx = iz * nx + ix;
            let gx = (h_at(x + 1, z - 1) + 2.0 * h_at(x + 1, z) + h_at(x + 1, z + 1)
                - h_at(x - 1, z - 1)
                - 2.0 * h_at(x - 1, z)
                - h_at(x - 1, z + 1))
                * inv_sobel;
            let gz = (h_at(x - 1, z + 1) + 2.0 * h_at(x, z + 1) + h_at(x + 1, z + 1)
                - h_at(x - 1, z - 1)
                - 2.0 * h_at(x, z - 1)
                - h_at(x + 1, z - 1))
                * inv_sobel;
            let nrm = Vec3::new(-gx, 1.0, -gz).normalize();
            normals[idx] = nrm;

            let h0 = heights[idx];
            let ring1 =
                0.25 * (h_at(x - 1, z) + h_at(x + 1, z) + h_at(x, z - 1) + h_at(x, z + 1));
            let ring3 =
                0.25 * (h_at(x - 3, z) + h_at(x + 3, z) + h_at(x, z - 3) + h_at(x, z + 3));
            concavity[idx] = ((0.45 * (ring1 - h0) + 0.55 * (ring3 - h0)) / 18.0).clamp(-1.0, 1.0);

            let mat = cols[idx][1];
            let slope = 1.0 - nrm.y;
            let slope_rock = smoothstep(0.08, 0.36, slope);
            rock_mask[idx] = if mat == 6 {
                (0.72 + 0.28 * smoothstep(0.02, 0.20, slope)).clamp(0.0, 1.0)
            } else {
                slope_rock
            };
            if (cols[idx][3] & 1) != 0 || matches!(mat, 4 | 5) {
                forest_raw[idx] = 1.0;
            }
        }
    }

    // No serialized envelope is needed between two in-process owners.
    // External packs still go through GroundSurvey::decode and checksum.
    let key = terrain_key(map);
    let mut pixels = vec![0u8; plane_bytes * LAYERS as usize];
    let (p0_slice, rest) = pixels.split_at_mut(plane_bytes);
    let (p1_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p2_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p3_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p4_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p5_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p6_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p7_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p8_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p9_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p10_slice, exterior) = rest.split_at_mut(plane_bytes);

    // Borrow a quarter of the unfilled exterior plane during packing. No
    // persistent layer, allocation or write to the physical height field.
    let run = &mut exterior[..n];
    ecology::runoff(run, nx, &cols, &normals, &rock_mask, &verge_signed);

    let datum = map.ground_level as f32;
    let sqrt_soil = Vec3::new(0.19f32.sqrt(), 0.16f32.sqrt(), 0.12f32.sqrt());
    let sqrt_veg = Vec3::new(0.11f32.sqrt(), 0.15f32.sqrt(), 0.08f32.sqrt());
    let pack_rows = |z_start: usize,
                         z_end: usize,
                         p0: &mut [u8],
                         p1: &mut [u8],
                         p2: &mut [u8],
                         p3: &mut [u8],
                         p4: &mut [u8],
                         p5: &mut [u8],
                         p6: &mut [u8],
                         p7: &mut [u8],
                         p8: &mut [u8],
                         p9: &mut [u8],
                         p10: &mut [u8]| {
        for iz in z_start..z_end {
            let z0 = iz.saturating_sub(1);
            let z1 = (iz + 1).min(nz - 1);
            for ix in 0..nx {
                let idx = iz * nx + ix;
                let off = (iz - z_start) * nx * 4 + ix * 4;
                let col = cols[idx];
                let mat = col[1];
                let submerged = col[2] > col[0] || mat == modding::water::MATERIAL;
                let nrm = normals[idx];
                let slope = 1.0 - nrm.y;
                let conc = concavity[idx];
                let sh_reach = shore[idx];
                let open = openness[idx];

                let x0 = ix.saturating_sub(1);
                let x1 = (ix + 1).min(nx - 1);
                let mut forest_sum = 0.0f32;
                let mut upper_rock = 0.0f32;
                let mut count = 0.0f32;
                let h_here_plus = heights[idx] + 4.0;
                for nz_i in z0..=z1 {
                    let r_base = nz_i * nx;
                    for nx_i in x0..=x1 {
                        let nidx = r_base + nx_i;
                        forest_sum += forest_raw[nidx];
                        if heights[nidx] > h_here_plus {
                            upper_rock = upper_rock.max(rock_mask[nidx]);
                        }
                        count += 1.0;
                    }
                }
                let forest = (forest_sum / count).clamp(0.0, 1.0);
                // Coarse debris stops first. Finer soil stores moisture on
                // flatter ground beyond it. Leave open water, bank reach,
                // wash (also used by margin()), and road geometry alone.
                let (grit, fines) = ecology::deposit(run[idx], nrm.y, sh_reach, conc, open);
                let scree = (upper_rock.max(grit) * smoothstep(0.58, 0.94, nrm.y) * (1.0 - sh_reach * 0.6))
                    .clamp(0.0, 1.0);

                let is_hard_pad = matches!(mat, 2 | 3 | 12);
                let road_field = ((verge_signed[idx] + 64.0) * (1.0 / 144.0)).clamp(0.0, 1.0);
                let on_road = 1.0 - smoothstep(0.38, 0.52, road_field);
                let track_field = (track_centre[idx] * (1.0 / 96.0)).clamp(0.0, 1.0);
                let watercourse = (conc.max(0.0) * 0.80 * nrm.y + 0.52 * sh_reach).clamp(0.0, 1.0);
                let doline = (0.5 + 0.38 * conc).clamp(0.0, 1.0);

                let rock = rock_mask[idx];
                let moisture = if submerged {
                    1.0
                } else {
                    (0.18 + 0.56 * sh_reach + 0.24 * conc.max(0.0) + 0.12 * forest
                        - 0.16 * rock + 0.30 * fines)
                        .clamp(0.04, 1.0)
                };
                let base_turf = match mat {
                    7 => 0.78,
                    1 | 10 => 0.44,
                    8 => 0.16,
                    _ => 0.0,
                };
                let turf = if is_hard_pad || submerged {
                    0.0
                } else {
                    (base_turf * (1.0 - 0.85 * rock) * (1.0 - 0.90 * on_road)
                        + 0.16 * moisture * (1.0 - rock)
                        + base_turf * (0.14 * fines - 0.40 * grit))
                        .clamp(0.0, 1.0)
                };

                let wash = (conc.max(0.0) * 0.52 + 0.44 * sh_reach * nrm.y).clamp(0.0, 1.0);
                let fringe = if submerged {
                    0.25
                } else {
                    (sh_reach * nrm.y * 0.92).clamp(0.0, 1.0)
                };
                let wind_shelter =
                    (0.5 + 0.36 * conc + 0.14 * forest + 0.13 * fines).clamp(0.12, 0.96);

                let traffic = if is_hard_pad { 0.0 } else { 1.0 };
                let bank = (smoothstep(0.05, 0.28, slope) * (1.0 - rock) * (1.0 - sh_reach * 0.5))
                    .clamp(0.0, 1.0);
                let hard_pad = if is_hard_pad { 1.0 } else { 0.0 };
                let oxidation =
                    (0.24 + 0.26 * rock + 0.14 * smoothstep(0.0, 180.0, heights[idx] - datum))
                        .clamp(0.0, 0.85);

                let enclosed = (1.0 - open).clamp(0.0, 0.88);
                let sqrt_albedo =
                    sqrt_soil.lerp(sqrt_veg, (turf * 0.65 + forest * 0.35).clamp(0.0, 1.0));
                let s0 = sun_vis_0[idx];
                let s1 = sun_vis_1[idx];
                let base_sun = enclosed * 0.34 * (0.35 + 0.65 * open);
                let (sky_gain_sqrt, sun0_gain_sqrt, sun1_gain_sqrt) = if enclosed <= 1e-5 {
                    (0.0, 0.0, 0.0)
                } else {
                    (
                        (enclosed * (0.42 + 0.58 * open)).sqrt(),
                        (base_sun * (0.35 + 0.65 * (1.0 - 0.5 * s0))).sqrt(),
                        (base_sun * (0.35 + 0.65 * (1.0 - 0.5 * s1))).sqrt(),
                    )
                };

                let mut bent = Vec2::new(nrm.x, nrm.z) + sky_bend[idx] * (0.55 * enclosed);
                if bent.length_squared() > 0.92 {
                    bent = bent.normalize() * 0.959;
                }

                let h_bytes = col[0].to_le_bytes();
                p0[off..off + 4].copy_from_slice(&[
                    to_u8(nrm.x * 0.5 + 0.5),
                    to_u8(nrm.z * 0.5 + 0.5),
                    h_bytes[0],
                    h_bytes[1],
                ]);
                p1[off..off + 4].copy_from_slice(&[
                    to_u8(road_field),
                    to_u8(track_field),
                    to_u8(watercourse),
                    to_u8(doline),
                ]);
                p2[off..off + 4].copy_from_slice(&[
                    to_u8(turf),
                    to_u8(rock),
                    to_u8(moisture),
                    to_u8(open),
                ]);
                p3[off..off + 4].copy_from_slice(&[
                    to_u8(s0),
                    to_u8(s1),
                    to_u8(sh_reach),
                    to_u8(wash),
                ]);
                p4[off..off + 4].copy_from_slice(&[
                    to_u8(forest),
                    to_u8(scree),
                    to_u8(fringe),
                    to_u8(wind_shelter),
                ]);
                p5[off..off + 4].copy_from_slice(&[
                    to_u8(traffic),
                    to_u8(bank),
                    to_u8(hard_pad),
                    to_u8(oxidation),
                ]);
                let silt = (wash * 0.14).clamp(0.0, 0.18);
                p6[off..off + 4].copy_from_slice(&[45, 18, 13, to_u8(silt)]);
                p7[off..off + 4].copy_from_slice(&[128, 128, 128, 0]);
                let bs = sqrt_albedo * sky_gain_sqrt;
                p8[off..off + 4].copy_from_slice(&[
                    to_u8(bs.x),
                    to_u8(bs.y),
                    to_u8(bs.z),
                    to_u8(open),
                ]);
                let b0 = sqrt_albedo * sun0_gain_sqrt;
                p9[off..off + 4].copy_from_slice(&[
                    to_u8(b0.x),
                    to_u8(b0.y),
                    to_u8(b0.z),
                    to_u8(bent.x * 0.5 + 0.5),
                ]);
                let b1 = sqrt_albedo * sun1_gain_sqrt;
                p10[off..off + 4].copy_from_slice(&[
                    to_u8(b1.x),
                    to_u8(b1.y),
                    to_u8(b1.z),
                    to_u8(bent.y * 0.5 + 0.5),
                ]);
            }
        }
    };

    if n >= 16_384 && nz >= 4 {
        let mid = nz / 2;
        let split_b = mid * nx * 4;
        let (p0_a, p0_b) = p0_slice.split_at_mut(split_b);
        let (p1_a, p1_b) = p1_slice.split_at_mut(split_b);
        let (p2_a, p2_b) = p2_slice.split_at_mut(split_b);
        let (p3_a, p3_b) = p3_slice.split_at_mut(split_b);
        let (p4_a, p4_b) = p4_slice.split_at_mut(split_b);
        let (p5_a, p5_b) = p5_slice.split_at_mut(split_b);
        let (p6_a, p6_b) = p6_slice.split_at_mut(split_b);
        let (p7_a, p7_b) = p7_slice.split_at_mut(split_b);
        let (p8_a, p8_b) = p8_slice.split_at_mut(split_b);
        let (p9_a, p9_b) = p9_slice.split_at_mut(split_b);
        let (p10_a, p10_b) = p10_slice.split_at_mut(split_b);
        let pack_ref = &pack_rows;
        std::thread::scope(|s| {
            let h = s.spawn(move || {
                pack_ref(
                    0, mid, p0_a, p1_a, p2_a, p3_a, p4_a, p5_a, p6_a, p7_a, p8_a, p9_a, p10_a,
                );
            });
            pack_ref(
                mid, nz, p0_b, p1_b, p2_b, p3_b, p4_b, p5_b, p6_b, p7_b, p8_b, p9_b, p10_b,
            );
            h.join().expect("auto_survey pack worker");
        });
    } else {
        pack_rows(
            0, nz, p0_slice, p1_slice, p2_slice, p3_slice, p4_slice, p5_slice, p6_slice, p7_slice,
            p8_slice, p9_slice, p10_slice,
        );
    }

    run.fill(0);
    let bounds = (surroundings && map.ground_level > 0).then(|| {
        hinterland::pack(
            &mut pixels, &heights, &cols, nx, nz, map.ground_level as f32, key,
        )
    });
    let mut survey = GroundSurvey::from_runtime_planes(pixels, key, size, suns);
    survey.exterior = bounds;
    Ok(survey)
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::ground_survey::checksum;
    use modding::range::{RangeBlock, RangeCanyon, RangeForest, RangeMound, RangeRoad};

    #[test]
    fn synthesizes_valid_14_layer_pack_for_alpine_pass_within_budget() {
        let map =
            RangeLayout::from_ron(include_str!("../../../data/range-alpine-pass.ron")).unwrap();
        // Best of three runs: the first pays one-time unit-template and thread
        // start-up costs, and a loaded build host adds scheduling noise.
        let mut elapsed = std::time::Duration::MAX;
        let mut survey = None;
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            let pack = synthesize(&map).expect("Alpine Pass auto-survey");
            elapsed = elapsed.min(t0.elapsed());
            if let Some(prev) = &survey {
                let prev: &GroundSurvey = prev;
                assert_eq!(prev.pixels(), pack.pixels(), "auto_survey must be deterministic");
            }
            survey = Some(pack);
        }
        let survey = survey.unwrap();
        eprintln!(
            "AUTO_SURVEY alpine-pass {:?} key={:016x} elapsed={:.2}ms",
            survey.grid(),
            survey.key,
            elapsed.as_secs_f64() * 1000.0
        );
        assert!(
            elapsed.as_millis() < 100,
            "auto_survey exceeded 100 ms budget: {elapsed:?}"
        );
        assert_eq!(survey.grid(), [625, 625]);
        assert_eq!(survey.layers(), LAYERS);
        assert_eq!(survey.exterior, None);
        assert_eq!(survey.suns, STOCK_SUNS);
        survey.validate_for(&map).unwrap();

        // Check non-degenerate relief, normals, rock slopes, and horizon shadows on Alpine Pass.
        let mut min_h = u16::MAX;
        let mut max_h = 0u16;
        let mut shaded_dusk = 0usize;
        let mut sunlit_dusk = 0usize;
        let mut rocky_cells = 0usize;
        for z in (8..10000).step_by(64) {
            for x in (8..10000).step_by(64) {
                let c0 = survey.cell(x, z, 0).unwrap();
                let h = u16::from_le_bytes([c0[2], c0[3]]);
                min_h = min_h.min(h);
                max_h = max_h.max(h);
                if survey.channel(x, z, 2, 1) > 0.45 {
                    rocky_cells += 1;
                }
                let dusk_vis = survey.channel(x, z, 3, 1);
                if dusk_vis < 0.35 {
                    shaded_dusk += 1;
                } else if dusk_vis > 0.90 {
                    sunlit_dusk += 1;
                }
                assert_eq!(survey.service_wear(x, z), 0.0);
            }
        }
        assert!(
            max_h > min_h + 200,
            "expected Alpine Pass relief: {min_h}..{max_h}"
        );
        assert!(rocky_cells > 50, "expected rocky Alpine slopes: {rocky_cells}");
        assert!(
            shaded_dusk > 50 && sunlit_dusk > 50,
            "expected both Dusk mountain shadows and sunlit crests: shaded={shaded_dusk} sunlit={sunlit_dusk}"
        );
    }

    #[test]
    fn synthesizes_normals_horizon_shadows_roads_pads_water_and_forest_channels() {
        let mut map =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        map.procedural_relief = false;
        map.course = None;
        map = map.with_ground_level(112).unwrap();
        map.blocks.clear();
        // Steep ridge mound in Z=48..256 (outside stock Z=298..387 firing lane & clearing).
        map.mounds = vec![RangeMound {
            min: [80, 112, 48],
            max: [240, 184, 256],
        }];
        map.rock_mounds = vec![0];
        // Deep canyon cut on the east side for sky-openness & valley bounce checks.
        map.canyons = vec![RangeCanyon {
            depth: 80,
            terrace: 24,
            seed: 7,
            points: vec![[512, 120, 24], [512, 520, 24]],
        }];
        // Road down the centre, flush concrete pad, water pool, and forest stand.
        map.roads = vec![RangeRoad {
            width: 48,
            points: vec![[320, 64], [320, 576]],
        }];
        map.blocks.push(RangeBlock {
            min: [64, 108, 448],
            max: [144, 112, 528],
            material: 2,
        });
        map.blocks.push(RangeBlock {
            min: [368, 112, 64],
            max: [432, 120, 128],
            material: modding::water::MATERIAL,
        });
        map.forest_regions = Some(vec![RangeForest {
            min: [368, 432],
            max: [448, 512],
            density: 100,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: Some([20, 28]),
        }]);
        map.validate().unwrap();

        let suns = [[0.18, -std::f32::consts::FRAC_PI_2], [0.45, 0.0]];
        let pack = synthesize_with_suns(&map, suns).unwrap();
        // Verify full binary RTSVGS05 header + FNV-1a checksum round-trips through GroundSurvey::decode!
        let mut raw_header = vec![0u8; HEADER + pack.pixels().len()];
        raw_header[..8].copy_from_slice(b"RTSVGS05");
        raw_header[8..12].copy_from_slice(&pack.size[0].to_le_bytes());
        raw_header[12..16].copy_from_slice(&pack.size[1].to_le_bytes());
        raw_header[16..20].copy_from_slice(&PITCH.to_le_bytes());
        raw_header[20..24].copy_from_slice(&LAYERS.to_le_bytes());
        raw_header[32..40].copy_from_slice(&pack.key.to_le_bytes());
        for (slot, &[el, az]) in [48usize, 56].into_iter().zip(&pack.suns) {
            raw_header[slot..slot + 4].copy_from_slice(&el.to_bits().to_le_bytes());
            raw_header[slot + 4..slot + 8].copy_from_slice(&az.to_bits().to_le_bytes());
        }
        raw_header[HEADER..].copy_from_slice(pack.pixels());
        let integrity = checksum([&raw_header[..40], &raw_header[48..]]);
        raw_header[40..48].copy_from_slice(&integrity.to_le_bytes());
        let decoded = GroundSurvey::decode(raw_header.into()).unwrap();
        decoded.validate_for(&map).unwrap();
        assert_eq!(pack.pixels(), decoded.pixels());
        // No pending runoff data in a portable pack, even for the ridge above.
        let [nx, nz] = pack.grid();
        let n = (nx * nz) as usize;
        assert_eq!(pack.pixels().len(), 14 * 4 * n);
        assert!(pack.pixels()[11 * 4 * n..].iter().all(|&b| b == 0));
        assert_eq!(pack.layers(), decoded.layers());
        assert_eq!(pack.suns, decoded.suns);
        assert_eq!(pack.apron, decoded.apron);
        assert_eq!(pack.exterior, decoded.exterior);
        assert_eq!(pack.cell(160, 152, 0), decoded.cell(160, 152, 0));

        // 1. Mound crest height > base datum, and opposite flanks have opposite X normal tilt.
        let crest = pack.cell(160, 152, 0).unwrap();
        let crest_h = u16::from_le_bytes([crest[2], crest[3]]);
        assert!(crest_h > 150, "expected raised mound height, got {crest_h}");
        let west_nx = pack.channel(120, 152, 0, 0) * 2.0 - 1.0;
        let east_nx = pack.channel(200, 152, 0, 0) * 2.0 - 1.0;
        assert!(
            west_nx < -0.10 && east_nx > 0.10,
            "mound flanks must tilt outward: west_nx={west_nx}, east_nx={east_nx}"
        );

        // 2. Low sun casts a directional shadow on the leeward side of the mound while lighting the sunward side.
        let sun0_dir = -Vec3::from(crate::look::sun_dir_at(suns[0][0], suns[0][1]));
        let (sunward_x, leeward_x) = if sun0_dir.x < 0.0 {
            (112, 248)
        } else {
            (208, 72)
        };
        assert!(pack.channel(sunward_x, 152, 3, 0) > 0.85);
        assert!(pack.channel(leeward_x, 152, 3, 0) < 0.35);

        // 3. Canyon floor has reduced sky openness & non-zero sqrt(linear) sky bounce compared to open flat ground.
        let open_plain = pack.channel(272, 100, 2, 3);
        let canyon_open = pack.channel(512, 220, 2, 3);
        assert!(
            canyon_open + 0.15 < open_plain,
            "canyon floor must have lower sky openness: {canyon_open} vs {open_plain}"
        );
        assert!(pack.channel(512, 220, 8, 0) > pack.channel(272, 100, 8, 0));

        // 4. Road centreline has `field.x < 0.42` (clears scrub), far open ground has `field.x > 0.90`,
        // and concrete pad has `land.z > 0.9` & zero turf.
        assert!(pack.filtered(320, 220, 1, 0) < 0.40);
        assert!(pack.filtered(40, 80, 1, 0) > 0.90);
        assert!(pack.filtered(104, 488, 5, 2) > 0.95);
        assert_eq!(pack.channel(104, 488, 2, 0), 0.0);

        // 5. Water pool & bank carry high shore/moisture reach and clear-water optical extinction baseline.
        assert!(pack.channel(400, 96, 3, 2) > 0.95);
        assert!(pack.channel(360, 96, 2, 2) > pack.channel(272, 500, 2, 2));
        let medium = pack.cell(400, 96, 6).unwrap();
        assert_eq!([medium[0], medium[1], medium[2]], [45, 18, 13]);

        // 6. Forest stand sets forest litter channel (layer 4, channel 0).
        assert!(pack.channel(408, 472, 4, 0) > 0.40);
        assert_eq!(pack.channel(272, 96, 4, 0), 0.0);
    }

    #[test]
    fn sample_columns_fast_matches_survey_layout_across_ramps_shoulders_zones_and_foundations() {
        use modding::range::{
            RangeCanyonRamp, RangeHeightfield, RangeUnitDef, RangeUnitKind, RangeZone,
        };

        let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
            .unwrap()
            .with_ground_level(112)
            .unwrap();
        map.procedural_relief = false;
        map.course = None;
        map.authored_surface = true;
        map.battle = true;
        map.blocks.clear();
        map.units.clear();

        // Heightfield with non-default surface material (10 = sand) and an elevated eastern plateau (160).
        let mut heights = vec![112i32; 40 * 40];
        let materials = vec![10u16; 40 * 40];
        for gz in 0..40usize {
            for gx in 24..40usize {
                heights[gz * 40 + gx] = 160;
            }
        }
        map.heightfield = Some(RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights,
            materials,
            interpolated: false,
            relief: Vec::new(),
        });

        // Hillside mound + rock uplift mound to test road shoulder grading and rock_mound vs heightfield precedence.
        map.mounds = vec![
            RangeMound {
                min: [32, 112, 32],
                max: [256, 196, 256],
            },
            RangeMound {
                min: [32, 112, 272],
                max: [176, 172, 384],
            },
        ];
        map.rock_mounds = vec![1];

        // Diagonal & cardinal road crossing both the mound shoulder and the sand heightfield.
        map.roads = vec![RangeRoad {
            width: 32,
            points: vec![[40, 144], [240, 144], [360, 240]],
        }];

        // Descending canyon ramp cutting directly down from 160 to 64 through the eastern plateau.
        map.canyon_ramps = vec![RangeCanyonRamp {
            points: vec![[488, 64, 32, 160], [488, 336, 32, 64]],
        }];

        // Zone 0: `level: None` inside a forest region (must apply pad_surface and clear forest bit).
        // Zones 1 & 2: overlapping `Some(level)` zones (first match 128 must beat second match 148).
        map.zones = vec![
            RangeZone {
                name: "unleveled".into(),
                scenario: None,
                min: [208, 416],
                max: [320, 528],
                spawn: [256, 112, 464],
                target: [280, 112, 464],
                level: None,
            },
            RangeZone {
                name: "first_leveled".into(),
                scenario: None,
                min: [400, 416],
                max: [544, 544],
                spawn: [464, 128, 464],
                target: [496, 128, 464],
                level: Some(128),
            },
            RangeZone {
                name: "second_leveled".into(),
                scenario: None,
                min: [448, 448],
                max: [592, 592],
                spawn: [520, 148, 520],
                target: [552, 148, 520],
                level: Some(148),
            },
        ];

        map.forest_regions = Some(vec![RangeForest {
            min: [192, 400],
            max: [368, 576],
            density: 100,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: Some([22, 30]),
        }]);

        // Stationary emplacement generating an `index.foundations` block at ground_level,
        // plus overlapping flush blocks testing `.rev()` last-writer priority and foundation priority.
        map.units = vec![RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            at: [88, 112, 488],
            allied: true,
            weapon: None,
        }];
        map.blocks = vec![
            RangeBlock {
                min: [64, 96, 464],
                max: [128, 112, 528],
                material: 3,
            },
            RangeBlock {
                min: [96, 96, 464],
                max: [160, 112, 528],
                material: 12,
            },
        ];

        let fast = sample_columns_fast(&map, 40, 40);
        let expected = RangeTerrain::survey_layout(map.clone());
        assert_eq!(fast.len(), expected.len());
        for (idx, (&got, &exp)) in fast.iter().zip(&expected).enumerate() {
            let ix = idx % 40;
            let iz = idx / 40;
            assert_eq!(
                got,
                exp,
                "cell ({ix}, {iz}) world ({}, {}) diverged: fast={got:?} vs sim={exp:?}",
                ix * 16 + 8,
                iz * 16 + 8
            );
        }

        let mut scattered = map.clone();
        scattered.scattered_forest = true;
        let resampled = sample_columns_fast(&scattered, 40, 40);
        assert!(fast.iter().zip(&resampled).any(|(a,b)| (a[3]^b[3]) & 1 != 0));
        assert_eq!(resampled, RangeTerrain::survey_layout(scattered));

        // Spot-check specific invariants:
        // 1. Descending ramp cuts below 160 plateau and sets material 8.
        let ramp_idx = (200 / 16) * 40 + (488 / 16);
        assert!(fast[ramp_idx][0] < 130, "descending ramp height={}", fast[ramp_idx][0]);
        assert_eq!(fast[ramp_idx][1], 8);
        // 2. Overlapping `Some(level)` zone uses first matching level (128), not last (148).
        let overlap_zone_idx = (488 / 16) * 40 + (488 / 16);
        assert_eq!(fast[overlap_zone_idx][0], 128);
        // 3. `level: None` zone clears forest flag (`flags & 1 == 0`).
        let unleveled_zone_idx = (472 / 16) * 40 + (264 / 16);
        assert_eq!(fast[unleveled_zone_idx][3] & 1, 0);
        // 4. Foundation takes priority over `blocks[0]` (`material: 3`) at `(88, 488)`.
        let fnd_idx = (488 / 16) * 40 + (88 / 16);
        assert_eq!(fast[fnd_idx][1], foundation_tuning().material);
        // 5. Later block (`material: 12`) overrides earlier block (`material: 3`) at `(104, 488)` outside foundation.
        let rev_blk_idx = (520 / 16) * 40 + (152 / 16);
        assert_eq!(fast[rev_blk_idx][1], 12);

        // Also verify 625x625 parity against `RangeTerrain::survey_layout` on Quarries (canyons, ramps,
        // necks, roads, peaks). Columns under raised/carved blocks follow the voxel walk instead.
        let quarries =
            RangeLayout::from_ron(include_str!("../../../data/range-quarries.ron")).unwrap();
        assert_parity_outside_blocks(&quarries, 625, 625);
    }

    /// `survey_layout` reports pre-block soil height; outside any block or foundation
    /// footprint the fast sampler must agree with it bit for bit.
    fn assert_parity_outside_blocks(map: &RangeLayout, nx: usize, nz: usize) {
        let fast = sample_columns_fast(map, nx, nz);
        let expected = RangeTerrain::survey_layout(map.clone());
        assert_eq!(fast.len(), expected.len());
        let footprints: Vec<RangeBlock> = foundation_blocks(map)
            .into_iter()
            .chain(
                map.blocks
                    .iter()
                    .filter(|b| b.material != modding::water::MATERIAL)
                    .cloned(),
            )
            .collect();
        let mut compared = 0usize;
        for (idx, (&got, &exp)) in fast.iter().zip(&expected).enumerate() {
            let wx = (idx % nx) as i32 * 16 + 8;
            let wz = (idx / nx) as i32 * 16 + 8;
            if footprints
                .iter()
                .any(|b| wx >= b.min[0] && wx < b.max[0] && wz >= b.min[2] && wz < b.max[2])
            {
                continue;
            }
            compared += 1;
            assert_eq!(got, exp, "world ({wx}, {wz}) diverged: fast={got:?} sim={exp:?}");
        }
        assert!(compared * 2 > fast.len(), "too few comparable cells: {compared}");
    }

    #[test]
    fn rockbed_and_ore_lenses_fast_survey_match_simulation() {
        let mut map = modding::map_studio::plain(512,48).unwrap();
        map.authored_surface = true;
        map.rockbed = Some(modding::range::Rockbed::new(4101));
        map.ore_lenses = Some(modding::range::OreLenses::new(39101));
        map.mounds = vec![RangeMound { min: [64,48,64], max: [211,140,213] }];
        map.rock_mounds = vec![0];
        map.blocks = vec![RangeBlock { min: [268,47,250], max: [411,48,376], material: 17 }];
        map.mounds.push(RangeMound { min: [304,48,72], max: [488,143,232] });
        for massifs in [false, true] {
            map.rockbed.as_mut().unwrap().massifs = massifs;
            let fast = sample_columns_fast(&map,32,32);
            assert!(fast.iter().any(|c| c[0]>100 && c[1]==6));
            assert!(fast.iter().any(|c| c[1]==17));
            assert_eq!(fast,RangeTerrain::survey_layout(map.clone()));
        }
    }

    #[test]
    fn ore_lenses_strike_survey_samples_both_ore_and_host() {
        use modding::range::{OreLenses, OreStrike};
        let mut map = modding::map_studio::plain(512,48).unwrap();
        map.authored_surface = true;
        let mut ore = OreLenses::new(39101).retaining(70).unwrap();
        ore.strike = Some(OreStrike::X);
        map.ore_lenses = Some(ore);
        map.blocks = vec![RangeBlock { min: [64,20,64], max: [224,48,224], material: 18 }];
        let fast = sample_columns_fast(&map,32,32);
        assert!(fast.iter().any(|c| c[0]==48 && c[1]==18));
        assert!(fast.iter().any(|c| c[0]==48 && c[1]==6));
        assert_eq!(fast,RangeTerrain::survey_layout(map));
    }

    #[test]
    fn ore_lenses_fast_survey_samples_the_physical_footprint() {
        let mut map = modding::map_studio::plain(512,48).unwrap();
        map.authored_surface = true;
        map.ore_lenses = Some(modding::range::OreLenses::new(39101));
        map.blocks = vec![RangeBlock { min: [64,47,64], max: [224,48,224], material: 17 }];
        let old = RangeTerrain::survey_layout(map.clone());
        let fast = sample_columns_fast(&map,32,32);
        let mut visible = 0;
        for j in 4..14 {
            for i in 4..14 {
                let k = j*32+i;
                assert_eq!(fast[k][..2],old[k][..2]);
                visible += usize::from(old[k][1]==17);
            }
        }
        assert!((30..80).contains(&visible));
    }

    #[test]
    fn sample_columns_fast_resolves_air_carved_and_raised_blocks_in_authoritative_voxel_order() {
        use modding::explosion::ExplosionConfig;
        use modding::range::{RangeUnitDef, RangeUnitKind};
        use sim_core::blast::BlastRange;

        let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
            .unwrap()
            .with_ground_level(112)
            .unwrap();
        map.procedural_relief = false;
        map.course = None;
        map.authored_surface = true;
        map.battle = true;
        map.subsoil_material = 1;
        map.units.clear();
        map.rock_mounds.clear();
        // Authored surfaces require a heightfield: keep it flat at the datum (natural materials).
        map.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: vec![112; 40 * 40],
            materials: vec![0; 40 * 40],
            interpolated: false,
            relief: Vec::new(),
        });
        map.mounds = vec![RangeMound {
            min: [48, 112, 48],
            max: [272, 188, 272],
        }];
        map.blocks = vec![
            // Air-carved base pad (like `battle_maps::prepare`) cutting the 188-dm soil mound flat to 112.
            RangeBlock {
                min: [80, 112, 80],
                max: [240, 220, 240],
                material: 0,
            },
            // Earlier air cut `[96..160]` partially refilled by a later concrete pad `[96..136]`.
            RangeBlock {
                min: [320, 96, 80],
                max: [448, 160, 208],
                material: 0,
            },
            RangeBlock {
                min: [320, 96, 80],
                max: [384, 136, 208],
                material: 2,
            },
            // Earlier concrete block `[100..156]` carved down to `128` by a later air block `[128..170]`.
            RangeBlock {
                min: [320, 100, 320],
                max: [448, 156, 448],
                material: 3,
            },
            RangeBlock {
                min: [320, 128, 320],
                max: [448, 170, 448],
                material: 0,
            },
        ];
        // Stationary turret on a footing `y = 108` inside the air-carved region:
        // its foundation `[108 - depth .. 108)` takes priority over the `map.blocks` air cut `[96..160)`.
        map.units = vec![RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            at: [416, 108, 136],
            allied: true,
            weapon: None,
        }];

        let cols = sample_columns_fast(&map, 40, 40);
        let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let sim = BlastRange::with_layout(cfg, map).unwrap();

        for &[wx, wz, exp_h, exp_mat] in &[
            // Air-carved mound exposes subsoil `1` at `y = 111` (NOT stale pre-carved grass `7`!).
            [152u32, 152, 112, 1],
            // Air cut + later concrete refill -> height 136, material 2.
            [344, 136, 136, 2],
            // Pure air cut -> height 96, subsoil 1.
            [408, 184, 96, 1],
            // Concrete block carved by later air block -> height 128, material 3.
            [376, 376, 128, 3],
            // Foundation overriding the air block -> height 108, foundation material.
            [408, 136, 108, u32::from(foundation_tuning().material)],
        ] {
            let idx = (wz as usize / 16) * 40 + (wx as usize / 16);
            assert_eq!(u32::from(cols[idx][0]), exp_h, "height at ({wx}, {wz})");
            assert_eq!(u32::from(cols[idx][1]), exp_mat, "mat at ({wx}, {wz})");
            assert_eq!(
                u32::from(sim.world.material(wx, exp_h - 1, wz)),
                exp_mat,
                "voxel below surface at ({wx}, {wz})"
            );
            // Above `exp_h` (ignoring unit bodies, `sim.world` holds only terrain voxels) must be air.
            assert_eq!(
                sim.world.material(wx, exp_h, wz),
                0,
                "voxel at surface height must be air at ({wx}, {wz})"
            );
        }
    }
}
