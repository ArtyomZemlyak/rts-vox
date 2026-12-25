//! Fast map-agnostic 14-layer `GroundSurvey` (`RTSVGS05`) synthesizer from any
//! authoritative `RangeLayout`.
//!
//! Uses `sim_core::blast::RangeTerrain::survey_layout` directly on the 1.6 m
//! (`PITCH = 16` dm) grid without allocating a voxel world or mutating sim
//! state. Produces surface normals, packed 16-bit heights, road verge and
//! track distances, riparian moisture, 2-sun horizon self-shadowing, 8-azimuth
//! sky openness, bent sky normals, diffuse valley bounce transfer, and clear
//! water optical extinction in `< 100 ms` on `10000 x 10000` (`625 x 625`) maps.

use crate::ground_survey::{GroundSurvey, HEADER, LAYERS, MAX_BYTES};
use bevy::math::{Vec2, Vec3};
use modding::{
    ground_survey::{checksum, terrain_key, PITCH},
    range::RangeLayout,
};
use sim_core::blast::RangeTerrain;
use std::f32::consts::{FRAC_PI_2, SQRT_2, TAU};

/// Stock non-Proving-Ground modern `Mood::Golden` and `Mood::Dusk` sun angles
/// (`[elevation, azimuth]` in radians, matching `world_light.rs`).
pub const STOCK_SUNS: [[f32; 2]; 2] = [[0.42, -2.24], [0.19, -2.60]];

/// Proving Ground v2 `Mood::Golden` and `Mood::Dusk` sun angles.
pub const RANGE_SUNS: [[f32; 2]; 2] = [[0.448, -1.18], [0.245, -0.75]];

const MAGIC: &[u8; 8] = b"RTSVGS05";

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
/// `10000 x 10000` battle maps while preserving exact relief/canyon/road/water parity.
fn sample_columns_fast(map: &RangeLayout, nx: usize, nz: usize) -> Vec<[u16; 4]> {
    if map.procedural_relief || map.course.is_some() || !map.authored_surface && !map.battle {
        return RangeTerrain::survey_layout(map.clone());
    }
    let n = nx * nz;
    let ground_lvl = map.ground_level;
    let pitch_i = PITCH as i32;
    let half_p = pitch_i / 2;

    // Bin horizontal features into coarse 640 dm (40-survey-cell) tiles so per-cell queries are O(1).
    const BIN: i32 = 640;
    let bx_n = map.size[0].div_ceil(BIN as u32).max(1) as usize;
    let bz_n = map.size[2].div_ceil(BIN as u32).max(1) as usize;
    let b_count = bx_n * bz_n;

    #[derive(Clone, Default)]
    struct CellBin {
        zones: Vec<usize>,
        mounds: Vec<usize>,
        peaks: Vec<usize>,
        ridges: Vec<usize>,
        canyons: Vec<usize>,
        necks: Vec<usize>,
        ramps: Vec<usize>,
        roads: Vec<(usize, usize)>,
        blocks: Vec<usize>,
        forests: Vec<usize>,
    }
    let mut bins = vec![CellBin::default(); b_count];
    let mut add_box = |lo: [i32; 2], hi: [i32; 2], mut f: Box<dyn FnMut(&mut CellBin)>| {
        let x0 = (lo[0].max(0) / BIN) as usize;
        let x1 = ((hi[0] - 1).max(0) / BIN) as usize;
        let z0 = (lo[1].max(0) / BIN) as usize;
        let z1 = ((hi[1] - 1).max(0) / BIN) as usize;
        for bz in z0.min(bz_n - 1)..=z1.min(bz_n - 1) {
            for bx in x0.min(bx_n - 1)..=x1.min(bx_n - 1) {
                f(&mut bins[bz * bx_n + bx]);
            }
        }
    };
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
        let pad = road.width / 2 + 128;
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
    if let Some(regions) = &map.forest_regions {
        for (i, f) in regions.iter().enumerate() {
            add_box(f.min, f.max, Box::new(move |b| b.forests.push(i)));
        }
    }

    let stock = !map.authored_surface;
    let eval_rows = |z_start: usize, z_end: usize| -> Vec<[u16; 4]> {
        let mut chunk = Vec::with_capacity((z_end - z_start) * nx);
        for iz in z_start..z_end {
            let wz = iz as i32 * pitch_i + half_p;
            let bz = ((wz / BIN) as usize).min(bz_n - 1);
            for ix in 0..nx {
                let wx = ix as i32 * pitch_i + half_p;
                let bin = &bins[bz * bx_n + ((wx / BIN) as usize).min(bx_n - 1)];

                let mut on_road = false;
                let mut min_road_dist_outside = f32::INFINITY;
                for &(ri, si) in &bin.roads {
                    let road = &map.roads[ri];
                    let hw = road.width as f32 * 0.5;
                    let d = point_segment_dist(
                        wx as f32,
                        wz as f32,
                        road.points[si],
                        road.points[si + 1],
                    );
                    if d <= hw {
                        on_road = true;
                    }
                    min_road_dist_outside = min_road_dist_outside.min((d - hw).max(0.0));
                }

                let mut zone_lvl = None;
                for &zi in &bin.zones {
                    let z = &map.zones[zi];
                    if z.contains([wx, wz], 0) {
                        if let Some(lvl) = z.level {
                            zone_lvl = Some(lvl);
                        }
                    }
                }

                let base_hf = map
                    .heightfield
                    .as_ref()
                    .and_then(|hf| hf.height(wx, wz))
                    .unwrap_or(ground_lvl);

                let mut mound_h = base_hf;
                let mut is_rock_uplift = false;
                for &mi in &bin.mounds {
                    if let Some(mh) = map.mounds[mi].height(wx, wz) {
                        if mh >= mound_h {
                            if mh > ground_lvl && map.rock_mounds.contains(&(mi as u16)) {
                                is_rock_uplift = true;
                            }
                            mound_h = mh;
                        }
                    }
                }
                for &pi in &bin.peaks {
                    let (lo, hi) = peak_bounds[pi];
                    if wx < lo[0] || wx >= hi[0] || wz < lo[1] || wz >= hi[1] {
                        continue;
                    }
                    if let Some(ph) = map.peaks[pi].height(wx, wz, ground_lvl) {
                        if ph >= mound_h {
                            if ph > ground_lvl {
                                is_rock_uplift = true;
                            }
                            mound_h = ph;
                        }
                    }
                }
                for &ri in &bin.ridges {
                    let (lo, hi) = ridge_bounds[ri];
                    if wx < lo[0] || wx >= hi[0] || wz < lo[1] || wz >= hi[1] {
                        continue;
                    }
                    if let Some(rh) = map.ridges[ri].height(wx, wz, ground_lvl) {
                        if rh >= mound_h {
                            if rh > ground_lvl {
                                is_rock_uplift = true;
                            }
                            mound_h = rh;
                        }
                    }
                }

                let layout_pad = stock
                    && wx >= map.clear_min[0]
                    && wx < map.clear_max[0]
                    && wz >= map.clear_min[1]
                    && wz < map.clear_max[1];

                let mut h = if let Some(zl) = zone_lvl {
                    zl
                } else if layout_pad {
                    ground_lvl
                } else if mound_h > ground_lvl && min_road_dist_outside < 96.0 {
                    let t = (min_road_dist_outside / 96.0).clamp(0.0, 1.0);
                    let t = t * t * (3.0 - 2.0 * t);
                    ground_lvl + ((mound_h - ground_lvl) as f32 * t).round() as i32
                } else {
                    mound_h
                };

                let in_neck = bin.necks.iter().any(|&ni| map.necks[ni].contains(wx, wz));
                let mut canyon_cut = false;
                if !in_neck {
                    let mut floor: Option<i32> = None;
                    for &ci in &bin.canyons {
                        let (lo, hi) = canyon_bounds[ci];
                        if wx < lo[0] || wx >= hi[0] || wz < lo[1] || wz >= hi[1] {
                            continue;
                        }
                        if let Some(cf) = map.canyons[ci].floor(wx, wz, ground_lvl) {
                            floor = Some(floor.map_or(cf, |old| old.min(cf)));
                        }
                    }
                    if let Some(cf) = floor {
                        if cf < h {
                            h = cf;
                            canyon_cut = true;
                        }
                    }
                }
                if let Some(rh) = bin
                    .ramps
                    .iter()
                    .filter_map(|&ri| map.canyon_ramps[ri].height(wx, wz))
                    .max()
                {
                    h = h.max(rh);
                }

                let mut mat: u16 = if let Some(hf_mat) = map
                    .heightfield
                    .as_ref()
                    .filter(|hf| hf.height(wx, wz) == Some(h))
                    .and_then(|hf| hf.material(wx, wz))
                {
                    hf_mat
                } else if on_road || zone_lvl.is_some() || layout_pad {
                    8
                } else if is_rock_uplift || canyon_cut {
                    6
                } else {
                    7
                };

                let mut water_top: u16 = 0;
                for &bi in &bin.blocks {
                    let b = &map.blocks[bi];
                    if wx >= b.min[0] && wx < b.max[0] && wz >= b.min[2] && wz < b.max[2] {
                        if b.material == modding::water::MATERIAL {
                            if b.max[1] > h {
                                water_top = water_top.max(b.max[1] as u16);
                            }
                        } else if b.material == 0 {
                            if b.min[1] < h && b.max[1] >= h {
                                h = b.min[1].max(1);
                            }
                        } else if !matches!(b.material, 4 | 5)
                            && b.max[1] > b.min[1]
                            && b.min[1] <= h
                            && b.max[1] >= h
                        {
                            h = h.max(b.max[1]);
                            mat = b.material;
                        }
                    }
                }

                let in_forest = if let Some(regions) = &map.forest_regions {
                    !on_road
                        && !layout_pad
                        && zone_lvl.is_none()
                        && water_top <= h as u16
                        && bin.forests.iter().any(|&fi| regions[fi].contains(wx, wz))
                } else {
                    false
                };

                let flags = u16::from(in_forest) | (u16::from(on_road) << 1);
                chunk.push([h.max(1) as u16, mat, water_top, flags]);
            }
        }
        chunk
    };

    if n >= 16_384 && nz >= 4 {
        let mid = nz / 2;
        let (mut top, bottom) = std::thread::scope(|s| {
            let h1 = s.spawn(|| eval_rows(0, mid));
            let bottom = eval_rows(mid, nz);
            (h1.join().expect("auto_survey worker"), bottom)
        });
        top.extend_from_slice(&bottom);
        top
    } else {
        eval_rows(0, nz)
    }
}

/// Synthesize a complete 14-layer `GroundSurvey` (`RTSVGS05`) for `map` using
/// stock non-PG `Mood::Golden` and `Mood::Dusk` sun directions.
pub fn synthesize(map: &RangeLayout) -> Result<GroundSurvey, String> {
    synthesize_with_suns(map, STOCK_SUNS)
}

/// Synthesize a complete 14-layer `GroundSurvey` (`RTSVGS05`) for `map` with
/// explicit `[elevation, azimuth]` sun directions (radians).
pub fn synthesize_with_suns(map: &RangeLayout, suns: [[f32; 2]; 2]) -> Result<GroundSurvey, String> {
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

    let mut bytes = vec![0u8; total_bytes];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..12].copy_from_slice(&size[0].to_le_bytes());
    bytes[12..16].copy_from_slice(&size[1].to_le_bytes());
    bytes[16..20].copy_from_slice(&PITCH.to_le_bytes());
    bytes[20..24].copy_from_slice(&LAYERS.to_le_bytes());
    bytes[24..32].copy_from_slice(&0u64.to_le_bytes());
    let key = terrain_key(map);
    bytes[32..40].copy_from_slice(&key.to_le_bytes());
    for (slot, &[el, az]) in [48usize, 56].into_iter().zip(&suns) {
        bytes[slot..slot + 4].copy_from_slice(&el.to_bits().to_le_bytes());
        bytes[slot + 4..slot + 8].copy_from_slice(&az.to_bits().to_le_bytes());
    }

    // Split planes into contiguous mutable slices so all 11 active plane writes stay cache-friendly.
    let (
        p0_slice,
        rest,
    ) = bytes[HEADER..].split_at_mut(plane_bytes);
    let (p1_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p2_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p3_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p4_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p5_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p6_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p7_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p8_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p9_slice, rest) = rest.split_at_mut(plane_bytes);
    let (p10_slice, _p11_to_13) = rest.split_at_mut(plane_bytes);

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
                let scree = (upper_rock * smoothstep(0.58, 0.94, nrm.y) * (1.0 - sh_reach * 0.6))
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
                    (0.18 + 0.56 * sh_reach + 0.24 * conc.max(0.0) + 0.12 * forest - 0.16 * rock)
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
                        + 0.16 * moisture * (1.0 - rock))
                        .clamp(0.0, 1.0)
                };

                let wash = (conc.max(0.0) * 0.52 + 0.44 * sh_reach * nrm.y).clamp(0.0, 1.0);
                let fringe = if submerged {
                    0.25
                } else {
                    (sh_reach * nrm.y * 0.92).clamp(0.0, 1.0)
                };
                let wind_shelter = (0.5 + 0.36 * conc + 0.14 * forest).clamp(0.12, 0.96);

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

    let integrity = checksum([&bytes[..40], &bytes[48..]]);
    bytes[40..48].copy_from_slice(&integrity.to_le_bytes());
    Ok(GroundSurvey::from_sealed_v5(
        bytes,
        key,
        size,
        suns,
        [0.0; 4],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::{RangeBlock, RangeCanyon, RangeForest, RangeMound, RangeRoad};

    #[test]
    fn synthesizes_valid_14_layer_pack_for_alpine_pass_within_budget() {
        let map =
            RangeLayout::from_ron(include_str!("../../../data/range-alpine-pass.ron")).unwrap();
        let t0 = std::time::Instant::now();
        let survey = synthesize(&map).expect("Alpine Pass auto-survey");
        let elapsed = t0.elapsed();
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
        raw_header[..8].copy_from_slice(MAGIC);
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
}
