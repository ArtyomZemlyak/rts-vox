//! Shared material maps in physical local coordinates. Generated once per
//! finish, with mipmaps; damage meshes retain the same surface coordinates.
use crate::{
    geom::MeshBuf,
    look::{self, Finish, Look, Tile},
};
use bevy::prelude::*;
use std::f32::consts::TAU;

const PERIOD_METRES: f32 = 1.6;
const PERIOD_MM: f32 = PERIOD_METRES * 1000.0;

#[inline]
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    smooth((x - edge0) / (edge1 - edge0))
}

#[inline]
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(73_856_093)
        ^ (y as u32).wrapping_mul(19_349_663)
        ^ seed.wrapping_mul(83_492_791);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 65_535) as f32 / 65_535.0
}

fn noise2(u: f32, v: f32, nu: i32, nv: i32, seed: u32) -> f32 {
    let (x, y) = (u * nu as f32, v * nv as f32);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (a, b) = (smooth(x - ix as f32), smooth(y - iy as f32));
    let h = |gx: i32, gy: i32| hash(gx.rem_euclid(nu), gy.rem_euclid(nv), seed);
    let top = h(ix, iy) * (1.0 - a) + h(ix + 1, iy) * a;
    let bot = h(ix, iy + 1) * (1.0 - a) + h(ix + 1, iy + 1) * a;
    top * (1.0 - b) + bot * b
}

#[inline]
fn grid_dist(t: f32, freq: i32) -> f32 {
    let f = (t * freq as f32).rem_euclid(1.0);
    f.min(1.0 - f) / freq as f32
}

struct PanelGrid {
    d_seam: f32,
    lu: f32,
    lv: f32,
    id: f32,
}

/// Staggered industrial panel layout with exact 1.0 periodicity in both U and V.
fn staggered_panels(u: f32, v: f32, cols: i32, rows: i32, seed: u32) -> PanelGrid {
    let y = v * rows as f32;
    let ry = (y.floor() as i32).rem_euclid(rows);
    let lv = y - y.floor();
    let shift = if ry % 2 == 1 { 0.5 / cols as f32 } else { 0.0 };
    let su = (u + shift).rem_euclid(1.0);
    let x = su * cols as f32;
    let cx = (x.floor() as i32).rem_euclid(cols);
    let lu = x - x.floor();
    let du = lu.min(1.0 - lu) / cols as f32;
    let dv = lv.min(1.0 - lv) / rows as f32;
    PanelGrid {
        d_seam: du.min(dv),
        lu,
        lv,
        id: hash(cx, ry, seed),
    }
}

/// Recessed fastener/rivet ring positioned along panel borders. Returns
/// `(height_mm, ao_loss, lip_highlight)`.
fn panel_rivet(lu: f32, lv: f32, cols: i32, rows: i32, per_edge: i32) -> (f32, f32, f32) {
    let inset_u = 0.085;
    let inset_v = 0.085;
    // Snap to nearest candidate along the 4 inner border strips.
    let step = 1.0 / per_edge as f32;
    let snap = |t: f32| {
        let k = (t / step - 0.5).round().clamp(0.0, (per_edge - 1) as f32);
        (k + 0.5) * step
    };
    let su = snap(lu);
    let sv = snap(lv);
    let candidates = [
        (su, inset_v),
        (su, 1.0 - inset_v),
        (inset_u, sv),
        (1.0 - inset_u, sv),
    ];
    let mut best_sq = f32::INFINITY;
    for (ru, rv) in candidates {
        let du = (lu - ru) / cols as f32;
        let dv = (lv - rv) / rows as f32;
        let d2 = du * du + dv * dv;
        if d2 < best_sq {
            best_sq = d2;
        }
    }
    let d = best_sq.sqrt();
    let r = 0.0095; // ~15 mm fastener radius
    if d >= r * 1.8 {
        return (0.0, 0.0, 0.0);
    }
    let dome = (1.0 - smoothstep(0.0, r * 0.78, d)) * 3.4;
    let collar =
        smoothstep(r * 0.62, r * 0.95, d) * (1.0 - smoothstep(r * 1.05, r * 1.55, d));
    let height = dome - collar * 2.6;
    let ao_loss = collar * 0.38;
    let lip = (1.0 - smoothstep(0.0, r * 0.55, d)) * 0.50;
    (height, ao_loss, lip)
}

#[derive(Clone, Copy)]
struct Sample {
    albedo: [f32; 3],
    ao: f32,
    rough: f32,
    metal: f32,
    /// Surface height in physical millimetres.
    height: f32,
}

#[cfg(test)]
fn sample(f: Finish, u: f32, v: f32) -> Sample {
    sample_of(look::active(), f, u, v)
}

fn sample_of(l: Look, f: Finish, u: f32, v: f32) -> Sample {
    let u = u.rem_euclid(1.0);
    let v = v.rem_euclid(1.0);
    let (base_rough, base_metal) = look::finish_surface_of(l, f);
    let (relief_scale, rough_scale, metal_scale, ao_scale) = match l {
        Look::Base => (1.00, 1.00, 1.00, 1.00),
        Look::Diorama => (1.05, 1.00, 1.00, 1.05),
        Look::Graphic => (0.35, 0.30, 0.15, 1.20),
        Look::Techno => (1.12, 1.10, 1.05, 1.05),
        Look::Vangers => (0.95, 0.90, 0.90, 1.00),
    };

    let broad = noise2(u, v, 4, 4, 11);
    let med = noise2(u, v, 12, 12, 23);
    let fine = noise2(u, v, 48, 48, 37);
    let micro = noise2(u, v, 96, 96, 53);

    let (albedo, ao_loss, d_rough, d_metal, height_mm) = match f {
        Finish::Plate => {
            let p = staggered_panels(u, v, 2, 2, 101);
            // Primary beveled armor seam (~24 mm half-width) + recessed inspection sub-seam.
            let seam = 1.0 - smoothstep(0.0, 0.015, p.d_seam);
            let bevel_lip =
                smoothstep(0.008, 0.018, p.d_seam) * (1.0 - smoothstep(0.018, 0.036, p.d_seam));
            let seam_halo = 1.0 - smoothstep(0.0, 0.042, p.d_seam);

            // Secondary pressed stiffener rib inside alternating panels.
            let rib_u = (p.lu - 0.5).abs();
            let rib_v = (p.lv - 0.5).abs();
            let rib_mask = if p.id > 0.48 {
                (1.0 - smoothstep(0.24, 0.30, rib_u)) * (1.0 - smoothstep(0.16, 0.22, rib_v))
            } else {
                0.0
            };
            let rib_edge = rib_mask * (1.0 - rib_mask) * 4.0;

            let (riv_h, riv_ao, riv_lip) = panel_rivet(p.lu, p.lv, 2, 2, 4);

            // Rolled armor plate undulation + fine mill grain.
            let rolled = noise2(u, v, 8, 32, 109);
            let hammer = noise2(u, v, 24, 24, 111);
            let undulation = (broad - 0.5) * 6.0
                + (med - 0.5) * 3.2
                + (hammer - 0.5) * 2.2
                + (rolled - 0.5) * 1.8;

            // Subtle downward grime streak below horizontal seams.
            let streak_noise = noise2(u, v, 24, 6, 113);
            let streak = (1.0 - smoothstep(0.0, 0.14, p.lv)) * (streak_noise - 0.42).max(0.0) * 1.5;

            // Focused edge-lip chip/scuff: highlights bevel edges crisply without
            // turning painted armor panels into muddy dark colored metal.
            let chip_noise = noise2(u, v, 32, 32, 127);
            let edge_wear =
                (bevel_lip * (0.45 + 0.55 * chip_noise) + rib_edge * 0.35 + riv_lip * 0.45)
                    .clamp(0.0, 1.0);

            let panel_tone = (p.id - 0.5) * 0.075;
            let base_val = (0.945 + panel_tone + (broad - 0.5) * 0.055 + (fine - 0.5) * 0.025
                - seam * 0.26
                - seam_halo * 0.045
                - streak * 0.085
                + edge_wear * 0.065)
                .clamp(0.56, 1.0);
            let temp = (p.id - 0.5) * 0.024 + streak * 0.022 - edge_wear * 0.015;
            let albedo = [
                (base_val + temp).clamp(0.54, 1.0),
                base_val,
                (base_val - temp).clamp(0.54, 1.0),
            ];
            let ao_loss =
                (seam * 0.50 + seam_halo * 0.09 + riv_ao + streak * 0.10).clamp(0.0, 0.62);
            let d_rough = (med - 0.5) * 0.10 + (micro - 0.5) * 0.05 + seam * 0.14 + streak * 0.12
                - edge_wear * 0.16;
            let d_metal = edge_wear * 0.12 - seam * 0.06 - streak * 0.05;
            let height = undulation - seam * 7.6 + rib_mask * 4.2 + riv_h;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Gun => {
            // Longitudinal CNC machining bands, recessed receiver channels & socket bolts.
            let band_d = grid_dist(v, 4);
            let cross_d = grid_dist(u, 2);
            let groove = 1.0 - smoothstep(0.0, 0.013, band_d.min(cross_d));
            let ridge =
                smoothstep(0.009, 0.019, band_d) * (1.0 - smoothstep(0.019, 0.034, band_d));
            let lathe = noise2(u, v, 6, 96, 211);
            let mill = (v * 32.0 * TAU).sin() * 0.5 + 0.5;
            let oil = smoothstep(0.56, 0.82, noise2(u, v, 8, 8, 223));

            let p = staggered_panels(u, v, 2, 4, 227);
            let (riv_h, riv_ao, _) = panel_rivet(p.lu, p.lv, 2, 4, 2);

            let scratches = ((u * 24.0 + broad * 0.25).rem_euclid(1.0) - 0.5).abs();
            let scratch = (1.0 - smoothstep(0.0, 0.045, scratches)) * (med - 0.58).max(0.0) * 2.4;

            // The dark coating scatters skylight. Rubbed machine edges
            // show more substrate and a narrower reflection. Derive both
            // from the existing relief, including on detached fragments.
            let coated = matches!(l, Look::Base | Look::Diorama);
            let wear = if coated {
                (ridge * (0.40 + 0.60 * med) + scratch * 0.8 + riv_h.max(0.0) * 0.5)
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let patina = if coated {
                (broad - 0.5) * 0.14 + (p.id - 0.5) * 0.085
            } else {
                0.0
            };
            let val = (0.92 + (broad - 0.5) * 0.08 + (lathe - 0.5) * 0.05 - groove * 0.24
                + ridge * 0.075
                + scratch * 0.09
                - oil * 0.045
                + patina
                + wear * 0.045)
                .clamp(0.55, 1.0);
            let albedo = [
                (val * 0.985).clamp(0.52, 1.0),
                val,
                (val * 1.015).clamp(0.54, 1.0),
            ];
            let ao_loss = (groove * 0.52 + riv_ao * 0.9 + (1.0 - mill) * 0.04).clamp(0.0, 0.60);
            let d_rough = (lathe - 0.5) * 0.12 + groove * 0.18 - oil * 0.11 - ridge * 0.08
                - scratch * 0.10 - wear * 0.10 + patina * 0.34;
            let d_metal = ridge * 0.05 + scratch * 0.05 - groove * 0.12 - oil * 0.06
                + wear * 0.43;
            let height = (lathe - 0.5) * 2.6 + (mill - 0.5) * 1.1 + (broad - 0.5) * 2.0
                - groove * 5.2
                + ridge * 1.2
                + riv_h * 0.85
                - scratch * 1.8;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Steel => {
            // Bare structural/mechanical steel with horizontal weld bead & brushed grain.
            let brush = noise2(u, v, 8, 84, 307);
            let cross = noise2(u, v, 48, 12, 311);
            let weld_d = grid_dist(v, 2);
            let weld_bead = 1.0 - smoothstep(0.0, 0.017, weld_d);
            let weld_ripple = 0.65 + 0.35 * (u * 28.0 * TAU).sin();
            let weld_toe =
                smoothstep(0.012, 0.022, weld_d) * (1.0 - smoothstep(0.022, 0.036, weld_d));
            let heat_zone = 1.0 - smoothstep(0.0, 0.055, weld_d);

            let seam_u = 1.0 - smoothstep(0.0, 0.010, grid_dist(u, 2));
            let scratches = ((u * 36.0 + med * 0.22).rem_euclid(1.0) - 0.5).abs();
            let scratch = (1.0 - smoothstep(0.0, 0.04, scratches)) * (med - 0.55).max(0.0) * 2.2;

            let val = (0.94 + (broad - 0.5) * 0.065 + (brush - 0.5) * 0.065 + scratch * 0.06
                - weld_toe * 0.18
                - seam_u * 0.22)
                .clamp(0.60, 1.0);
            // Subtle straw/temper heat tint around weld seam.
            let albedo = [
                (val + heat_zone * 0.022).clamp(0.58, 1.0),
                (val + heat_zone * 0.008).clamp(0.58, 1.0),
                (val - heat_zone * 0.018).clamp(0.56, 1.0),
            ];
            let ao_loss = (weld_toe * 0.42 + seam_u * 0.46 + scratch * 0.14).clamp(0.0, 0.56);
            let d_rough = (brush - 0.5) * 0.16 + (cross - 0.5) * 0.06 + weld_bead * 0.10
                + weld_toe * 0.14
                - scratch * 0.14;
            let d_metal = scratch * 0.04 - weld_toe * 0.06 - seam_u * 0.08;
            let height = (brush - 0.5) * 2.8 + (cross - 0.5) * 1.2 + (broad - 0.5) * 2.4
                + weld_bead * weld_ripple * 3.8
                - weld_toe * 2.2
                - seam_u * 4.4
                - scratch * 2.0;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Rubber => {
            // Bold heavy-duty chevron tire/track tread lugs (~267 mm pitch) with dusty channels.
            // `|u - 0.5|` is exact periodic on [0, 1), producing seamless V-chevron ribs.
            let chevron = (v + (u - 0.5).abs() * 0.5).rem_euclid(1.0);
            let tread_phase = (chevron * 6.0).rem_euclid(1.0);
            let lug_v = smoothstep(0.12, 0.28, tread_phase)
                * (1.0 - smoothstep(0.72, 0.88, tread_phase));
            let center_channel = 1.0 - smoothstep(0.0, 0.036, (u - 0.5).abs().min(u.min(1.0 - u)));
            let lug = (lug_v * (1.0 - center_channel * 0.88)).clamp(0.0, 1.0);
            let valley = 1.0 - lug;

            // Fine vulcanized rubber pebble grain & traction sipes on raised lugs.
            let sipe = (1.0 - smoothstep(0.0, 0.010, grid_dist(v, 18))) * lug;
            let pebble = (micro - 0.5) * 1.6 + (fine - 0.5) * 1.4;
            let dust = valley * (0.45 + 0.55 * med);

            let crown_val = (0.92 + (broad - 0.5) * 0.06 + (fine - 0.5) * 0.04).clamp(0.78, 1.0);
            let albedo = [
                (crown_val * (1.0 - valley * 0.18 - sipe * 0.08) + dust * 0.12).clamp(0.60, 1.0),
                (crown_val * (1.0 - valley * 0.20 - sipe * 0.08) + dust * 0.095).clamp(0.58, 1.0),
                (crown_val * (1.0 - valley * 0.22 - sipe * 0.08) + dust * 0.06).clamp(0.55, 1.0),
            ];
            let ao_loss = (valley * 0.54 + center_channel * 0.14 + sipe * 0.18).clamp(0.0, 0.62);
            // Rubber stays strictly dielectric and matte (> 0.85) everywhere.
            let d_rough = valley * 0.05 + (micro - 0.5) * 0.04 - lug * 0.03;
            let height = lug * 14.5 - sipe * 2.4 + pebble;
            (albedo, ao_loss, d_rough, 0.0, height)
        }

        Finish::Ivory => {
            // Precision ceramic-composite armor plates with crisp architectural joints.
            let p = staggered_panels(u, v, 2, 2, 401);
            let seam = 1.0 - smoothstep(0.0, 0.012, p.d_seam);
            let bevel_lip =
                smoothstep(0.007, 0.016, p.d_seam) * (1.0 - smoothstep(0.016, 0.030, p.d_seam));
            let latch = (1.0 - smoothstep(0.0, 0.045, (p.lu - 0.5).abs()))
                * (1.0 - smoothstep(0.0, 0.018, (p.lv - 0.14).abs()));

            let tone = (p.id - 0.5) * 0.045;
            let val = (0.965 + tone + (broad - 0.5) * 0.035 + (fine - 0.5) * 0.012 - seam * 0.26
                - latch * 0.14
                + bevel_lip * 0.025)
                .clamp(0.62, 1.0);
            let warm = (p.id - 0.5) * 0.016;
            let albedo = [
                (val + warm).clamp(0.62, 1.0),
                val,
                (val - warm).clamp(0.60, 1.0),
            ];
            let ao_loss = (seam * 0.48 + latch * 0.34).clamp(0.0, 0.55);
            let d_rough = (med - 0.5) * 0.07 + (micro - 0.5) * 0.025 + seam * 0.16 - bevel_lip * 0.05;
            let height = (broad - 0.5) * 2.2 + (fine - 0.5) * 0.5 - seam * 4.6 - latch * 2.8;
            (albedo, ao_loss, d_rough, 0.0, height)
        }

        Finish::Enamel => {
            // Glossy industrial baked enamel with clean stamped seams and trim rib.
            let p = staggered_panels(u, v, 2, 2, 503);
            let seam = 1.0 - smoothstep(0.0, 0.013, p.d_seam);
            let lip =
                smoothstep(0.008, 0.016, p.d_seam) * (1.0 - smoothstep(0.016, 0.030, p.d_seam));
            let trim = 1.0 - smoothstep(0.0, 0.016, (p.lv - 0.18).abs());

            let val = (0.955 + (p.id - 0.5) * 0.05 + (broad - 0.5) * 0.04 - seam * 0.24
                + lip * 0.035)
                .clamp(0.62, 1.0);
            let albedo = [val, val, val];
            let ao_loss = (seam * 0.46 + (1.0 - smoothstep(0.016, 0.032, (p.lv - 0.18).abs())) * 0.14)
                .clamp(0.0, 0.54);
            let d_rough = (med - 0.5) * 0.07 + (micro - 0.5) * 0.03 + seam * 0.18 - lip * 0.06;
            let d_metal = lip * 0.05 - seam * 0.04;
            let height = (broad - 0.5) * 2.0 + (micro - 0.5) * 0.6 - seam * 4.4 + trim * 2.4;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Copper => {
            // Tightly wound copper coils crossed by 2 clamping retention straps.
            let wire_phase = (v * 16.0).rem_euclid(1.0);
            let wire_arch = (wire_phase * std::f32::consts::PI).sin(); // 0 at valley, 1 at crest
            let valley = (1.0 - wire_arch).powf(2.2);

            let strap_d = grid_dist(u + 0.25, 2);
            let strap = 1.0 - smoothstep(0.022, 0.032, strap_d);
            let strap_edge =
                smoothstep(0.020, 0.032, strap_d) * (1.0 - smoothstep(0.032, 0.048, strap_d));

            // Tarnish/verdigris oxidation settles in wire crevices & along strap edges.
            let patina = ((valley * 0.72 + strap_edge * 0.65) * (0.55 + 0.45 * med)).clamp(0.0, 0.92);
            let draw_grain = noise2(u, v, 12, 64, 607);

            let base_v = (0.96 + (broad - 0.5) * 0.05 + (draw_grain - 0.5) * 0.04 - strap * 0.06)
                .clamp(0.75, 1.0);
            // Patina shifts grooves slightly cooler/muted while wire crests gleam bright.
            let albedo = [
                (base_v * (1.0 - patina * 0.30)).clamp(0.50, 1.0),
                (base_v * (1.0 - patina * 0.16)).clamp(0.55, 1.0),
                (base_v * (1.0 - patina * 0.12)).clamp(0.55, 1.0),
            ];
            let ao_loss = (valley * 0.48 + strap_edge * 0.40).clamp(0.0, 0.58);
            let d_rough = (draw_grain - 0.5) * 0.07 + patina * 0.42 - wire_arch * 0.05 + strap * 0.08;
            let d_metal = -patina * 0.48;
            let height = wire_arch * 5.2 * (1.0 - strap * 0.85) + strap * 4.4 - strap_edge * 1.6
                + (draw_grain - 0.5) * 0.9;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Alloy => {
            // Precision brushed aerospace alloy with crisp flush CNC panel joints.
            let brush = noise2(u, v, 6, 96, 701);
            let p = staggered_panels(u, v, 2, 2, 709);
            let seam = 1.0 - smoothstep(0.0, 0.010, p.d_seam);
            let lip =
                smoothstep(0.006, 0.013, p.d_seam) * (1.0 - smoothstep(0.013, 0.024, p.d_seam));
            let (riv_h, riv_ao, _) = panel_rivet(p.lu, p.lv, 2, 2, 3);

            let val = (0.955 + (p.id - 0.5) * 0.045 + (brush - 0.5) * 0.065 - seam * 0.22
                + lip * 0.03)
                .clamp(0.62, 1.0);
            let albedo = [val * 0.99, val, (val * 1.01).clamp(0.62, 1.0)];
            let ao_loss = (seam * 0.42 + riv_ao * 0.7).clamp(0.0, 0.52);
            let d_rough = (brush - 0.5) * 0.11 + seam * 0.14 - lip * 0.05;
            let d_metal = lip * 0.03 - seam * 0.08;
            let height = (brush - 0.5) * 2.2 + (broad - 0.5) * 1.4 - seam * 3.8 + riv_h * 0.65;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Slate => {
            // Industrial radiator louvres & composite structural deck plates.
            let frame_u = grid_dist(u, 2);
            let frame_v = grid_dist(v, 2);
            let in_vent = smoothstep(0.045, 0.062, frame_u) * smoothstep(0.045, 0.062, frame_v);
            let frame_seam = 1.0 - smoothstep(0.0, 0.012, frame_u.min(frame_v));

            // 8 angled louvre slats per tile inside each framed panel.
            let slat_phase = (v * 12.0).rem_euclid(1.0);
            let slat_slope = slat_phase; // ramp up, sharp drop at slat_phase == 1 -> 0
            let slat_shadow = 1.0 - smoothstep(0.0, 0.24, slat_phase);
            let slat_smooth = smoothstep(0.0, 0.16, slat_phase) * (1.0 - smoothstep(0.86, 1.0, slat_phase));

            let val = (0.93 + (broad - 0.5) * 0.07 + (fine - 0.5) * 0.03 - frame_seam * 0.22
                - in_vent * slat_shadow * 0.26)
                .clamp(0.55, 1.0);
            let albedo = [val * 0.98, val, (val * 1.02).clamp(0.56, 1.0)];
            let ao_loss = (frame_seam * 0.46 + in_vent * slat_shadow * 0.52).clamp(0.0, 0.62);
            let d_rough = (med - 0.5) * 0.10 + (fine - 0.5) * 0.04 + in_vent * slat_shadow * 0.14;
            let d_metal = -in_vent * slat_shadow * 0.10;
            let height = (broad - 0.5) * 2.0 + (fine - 0.5) * 0.9 - frame_seam * 4.4
                + in_vent * (slat_slope * slat_smooth * 6.2 - 3.6);
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Iris => {
            // Smooth exotic ceramic-polymer carapace with geometric stepped seam inlays.
            let p = staggered_panels(u, v, 2, 2, 809);
            let diag = grid_dist((u + v).rem_euclid(1.0), 2);
            let inlay = (1.0 - smoothstep(0.0, 0.010, p.d_seam))
                .max((1.0 - smoothstep(0.0, 0.008, diag)) * 0.75);
            let pearl = (u * 2.0 * TAU + v * 2.0 * TAU).sin() * 0.5 + 0.5;

            let val = (0.955 + (p.id - 0.5) * 0.045 + (pearl - 0.5) * 0.03 - inlay * 0.22)
                .clamp(0.64, 1.0);
            let albedo = [
                (val + (pearl - 0.5) * 0.025).clamp(0.62, 1.0),
                val,
                (val + (0.5 - pearl) * 0.025).clamp(0.62, 1.0),
            ];
            let ao_loss = (inlay * 0.44).clamp(0.0, 0.50);
            let d_rough = (med - 0.5) * 0.06 + inlay * 0.18 - (pearl - 0.5) * 0.04;
            let d_metal = -inlay * 0.04;
            let height = (broad - 0.5) * 1.4 - inlay * 3.6;
            (albedo, ao_loss, d_rough, d_metal, height)
        }

        Finish::Smoked => {
            // Armored canopy glazing: flat sleek glass panes inside crisp mullion frames.
            let du = grid_dist(u, 2);
            let dv = grid_dist(v, 2);
            let d = du.min(dv);
            let mullion = 1.0 - smoothstep(0.012, 0.022, d);
            let mullion_edge = smoothstep(0.014, 0.026, d) * (1.0 - smoothstep(0.026, 0.044, d));
            // Subtle architectural interior depth gradient per glass pane.
            let pane_v = (v * 2.0).rem_euclid(1.0);
            let depth_grad = 0.88 + 0.12 * pane_v;
            let val = (depth_grad * (1.0 - mullion * 0.34) + (broad - 0.5) * 0.03).clamp(0.55, 1.0);
            let albedo = [val * 0.96, val, (val * 1.03).clamp(0.56, 1.0)];
            let ao_loss = (mullion_edge * 0.44 + mullion * 0.22).clamp(0.0, 0.48);
            let d_rough = mullion * 0.38;
            let height = mullion * 3.0;
            (albedo, ao_loss, d_rough, 0.0, height)
        }

        Finish::Optic => {
            // Ultra-smooth precision optical sensor lens with subtle bezel trim.
            let d = grid_dist(u, 2).min(grid_dist(v, 2));
            let bezel = 1.0 - smoothstep(0.004, 0.010, d);
            let val = (0.985 - bezel * 0.12).clamp(0.80, 1.0);
            let ao_loss = bezel * 0.22;
            let d_rough = bezel * 0.04;
            let height = bezel * 1.0;
            ([val, val, val], ao_loss, d_rough, 0.0, height)
        }

        Finish::Display => {
            // Tactical console screen with crisp recessed bezel and fine scanline lattice.
            let d = grid_dist(u, 2).min(grid_dist(v, 2));
            let bezel = 1.0 - smoothstep(0.010, 0.018, d);
            let scan = 0.94 + 0.06 * (v * 32.0 * TAU).sin();
            let subgrid = 1.0 - smoothstep(0.0, 0.005, grid_dist(u, 8).min(grid_dist(v, 8)));
            let val = (scan * (1.0 - bezel * 0.28) - subgrid * 0.05).clamp(0.64, 1.0);
            let ao_loss = (bezel * 0.38 + subgrid * 0.08).clamp(0.0, 0.44);
            let d_rough = bezel * 0.22;
            let height = bezel * 2.2 - subgrid * 0.5;
            ([val, val, val], ao_loss, d_rough, 0.0, height)
        }

        Finish::Core => {
            // Armored reactor core: dark containment grid framing glowing plasma fuel cells.
            let du = grid_dist(u, 4);
            let dv = grid_dist(v, 4);
            let rib = 1.0 - smoothstep(0.010, 0.020, du.min(dv));
            let rib_edge =
                smoothstep(0.014, 0.024, du.min(dv)) * (1.0 - smoothstep(0.024, 0.038, du.min(dv)));
            let val = (1.0 - rib * 0.30).clamp(0.68, 1.0);
            let ao_loss = (rib_edge * 0.46 + rib * 0.24).clamp(0.0, 0.50);
            let d_rough = rib * 0.18 - (1.0 - rib) * 0.06;
            let height = rib * 3.2;
            ([val, val, val], ao_loss, d_rough, 0.0, height)
        }

        Finish::Energy => {
            // Plasma emitter conduit rails flanking bright longitudinal energy channels.
            let rail = 1.0 - smoothstep(0.012, 0.024, grid_dist(v, 4));
            let cap = 1.0 - smoothstep(0.008, 0.016, grid_dist(u, 2));
            let frame = rail.max(cap);
            let edge = smoothstep(0.016, 0.028, grid_dist(v, 4))
                * (1.0 - smoothstep(0.028, 0.044, grid_dist(v, 4)));
            let val = (1.0 - frame * 0.26).clamp(0.70, 1.0);
            let ao_loss = (edge * 0.42 + frame * 0.20).clamp(0.0, 0.46);
            let d_rough = frame * 0.16 - (1.0 - frame) * 0.05;
            let height = frame * 3.0;
            ([val, val, val], ao_loss, d_rough, 0.0, height)
        }
    };

    Sample {
        albedo,
        ao: (1.0 - ao_loss * ao_scale).clamp(0.28, 1.0),
        rough: (base_rough + d_rough * rough_scale).clamp(0.04, 1.0),
        metal: (base_metal + d_metal * metal_scale).clamp(0.0, 1.0),
        height: height_mm * relief_scale,
    }
}

pub fn maps(f: Finish) -> [Tile; 3] {
    maps_of(look::active(), f)
}

pub fn maps_of(l: Look, f: Finish) -> [Tile; 3] {
    let n = look::TILE as usize;
    let inv_n = 1.0 / n as f32;
    let mut grid = Vec::with_capacity(n * n);
    for y in 0..n {
        let v = (y as f32 + 0.5) * inv_n;
        for x in 0..n {
            let u = (x as f32 + 0.5) * inv_n;
            grid.push(sample_of(l, f, u, v));
        }
    }
    let idx = |u: f32, v: f32| -> (usize, usize) {
        let x = ((u * n as f32).floor() as usize).min(n - 1);
        let y = ((v * n as f32).floor() as usize).min(n - 1);
        (x, y)
    };
    let colour = look::build_tile(
        |u, v| {
            let (x, y) = idx(u, v);
            grid[y * n + x].albedo.map(srgb_to_linear)
        },
        linear_to_srgb,
    );
    let props = look::build_tile(
        |u, v| {
            let (x, y) = idx(u, v);
            let s = grid[y * n + x];
            [s.ao, s.rough, s.metal]
        },
        |v| v,
    );
    let span_mm = 2.0 * PERIOD_MM * inv_n;
    let normal = look::build_normal_tile(|u, v| {
        let (x, y) = idx(u, v);
        let xp = (x + 1) % n;
        let xm = (x + n - 1) % n;
        let yp = (y + 1) % n;
        let ym = (y + n - 1) % n;
        let dh_du = (grid[y * n + xp].height - grid[y * n + xm].height) / span_mm;
        let dh_dv = (grid[yp * n + x].height - grid[ym * n + x].height) / span_mm;
        Vec3::new(-dh_du, -dh_dv, 1.0).normalize().to_array()
    });
    [colour, props, normal]
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Balanced macro weathering for live unit meshes: avoids uniformly crushing
/// team paint into dark mud, lifts exposed armor bevels toward bare-edge
/// contrast, adds subtle lower-hull dust, and preserves dark optical lenses.
pub fn weather(buf: &mut MeshBuf, finish: usize) {
    let kind = look::FINISH_ALL.get(finish).copied().unwrap_or(Finish::Plate);
    for j in 0..buf.pos.len() {
        let n = Vec3::from(buf.nrm[j]);
        let p = Vec3::from(buf.pos[j]) - n * 0.08;
        let q = p.floor();
        let grain = (q.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
            .fract()
            .abs();
        let patch = (p.x * 0.23 + (p.z * 0.29).sin() * 1.6 + p.y * 0.17).sin();
        let bevel = (1.0 - n.abs().max_element()).clamp(0.0, 0.45);
        let dust = (1.0 - (p.y + 4.0).max(0.0) / 10.0).clamp(0.0, 1.0);

        match kind {
            Finish::Core | Finish::Energy | Finish::Display => {
                let shade = 0.98 + patch * 0.02;
                for a in 0..3 {
                    buf.col[j][a] = (buf.col[j][a] * shade).clamp(0.0, 1.0);
                }
            }
            Finish::Optic => {
                let shade = (0.94 + grain * 0.04 + patch * 0.03).clamp(0.86, 1.02);
                buf.col[j][0] *= shade * 0.045;
                buf.col[j][1] *= shade * 0.085;
                buf.col[j][2] *= shade * 0.125;
            }
            Finish::Plate => {
                let shade = (0.94 + grain * 0.04 + patch * 0.04 + n.y * 0.045).clamp(0.84, 1.06);
                for a in 0..3 {
                    buf.col[j][a] *= shade;
                }
                // Exposed upper/side armor bevels pick up subtle bare-edge catchlight.
                let edge_wear =
                    (bevel * (0.45 + 0.55 * n.y.max(0.0)) * (0.65 + grain * 0.7)).clamp(0.0, 0.14);
                let edge_mix = edge_wear * 0.55;
                for (a, steel) in [0.46, 0.48, 0.52].into_iter().enumerate() {
                    buf.col[j][a] = buf.col[j][a] * (1.0 - edge_mix) + steel * edge_mix;
                }
                // Gentle lower-hull ochre dust that preserves team color readability.
                let dust_mix = dust * 0.10;
                for (a, tint) in [0.12, 0.095, 0.065].into_iter().enumerate() {
                    buf.col[j][a] = buf.col[j][a] * (1.0 - dust_mix) + tint * dust_mix;
                }
            }
            Finish::Ivory | Finish::Enamel | Finish::Iris => {
                let shade = (0.95 + grain * 0.03 + patch * 0.03 + n.y * 0.04).clamp(0.86, 1.05);
                let dust_mix = dust * 0.05;
                for (a, tint) in [0.12, 0.095, 0.065].into_iter().enumerate() {
                    let c = buf.col[j][a] * shade;
                    buf.col[j][a] = c * (1.0 - dust_mix) + tint * dust_mix;
                }
            }
            Finish::Gun | Finish::Slate => {
                let edge_lift = 1.0 + bevel * 0.22 * (0.5 + 0.5 * n.y.max(0.0));
                let shade = (0.94 + grain * 0.04 + patch * 0.045 + n.y * 0.05).clamp(0.82, 1.07);
                for a in 0..3 {
                    buf.col[j][a] = (buf.col[j][a] * shade * edge_lift).clamp(0.0, 1.0);
                }
            }
            Finish::Steel | Finish::Alloy | Finish::Copper => {
                let shade = (0.95 + grain * 0.04 + patch * 0.04 + n.y * 0.045).clamp(0.84, 1.07);
                for a in 0..3 {
                    buf.col[j][a] = (buf.col[j][a] * shade).clamp(0.0, 1.0);
                }
            }
            Finish::Rubber => {
                let shade = (0.92 + grain * 0.05 + patch * 0.04 + n.y * 0.03).clamp(0.82, 1.04);
                let dust_mix = dust * 0.08;
                for (a, tint) in [0.10, 0.08, 0.055].into_iter().enumerate() {
                    let c = buf.col[j][a] * shade;
                    buf.col[j][a] = c * (1.0 - dust_mix) + tint * dust_mix;
                }
            }
            Finish::Smoked => {
                let shade = (0.96 + patch * 0.03 + n.y * 0.04).clamp(0.88, 1.05);
                for a in 0..3 {
                    buf.col[j][a] = (buf.col[j][a] * shade).clamp(0.0, 1.0);
                }
            }
        }
    }
}

/// Project onto each face's dominant plane, with a tangent orthogonal to its
/// actual bevel normal. Coordinates travel with the part, never with the world.
pub fn map(buf: &mut MeshBuf, start: usize, metres_per_unit: f32) {
    for i in start..buf.pos.len() {
        let n = Vec3::from_array(buf.nrm[i]);
        map_vertex(buf, i, metres_per_unit, n);
    }
}

/// Pick one projection for an entire patch. Choosing it per vertex would
/// stretch a texture across unrelated axes on the 45-degree transition.
pub(crate) fn map_quads(buf: &mut MeshBuf, first: usize, metres_per_unit: f32) {
    for start in (first..buf.pos.len()).step_by(4) {
        let normal = buf.nrm[start..start + 4]
            .iter()
            .map(|n| Vec3::from_array(*n))
            .sum();
        for i in start..start + 4 {
            map_vertex(buf, i, metres_per_unit, normal);
        }
    }
}

fn map_vertex(buf: &mut MeshBuf, i: usize, metres_per_unit: f32, plane: Vec3) {
    let n = Vec3::from_array(buf.nrm[i]);
    let an = plane.abs();
    let (u, v) = if an.x >= an.y && an.x >= an.z {
        (Vec3::Z, Vec3::Y)
    } else if an.y >= an.z {
        (Vec3::X, Vec3::Z)
    } else {
        (Vec3::X, Vec3::Y)
    };
    let pos = Vec3::from_array(buf.pos[i]) * metres_per_unit / PERIOD_METRES;
    let tangent = (u - n * n.dot(u))
        .try_normalize()
        .unwrap_or_else(|| n.any_orthonormal_vector());
    let handedness = if n.cross(tangent).dot(v) < 0.0 { -1.0 } else { 1.0 };
    buf.uv.push([pos.dot(u), pos.dot(v)]);
    buf.tan.push(tangent.extend(handedness).to_array());
}

pub fn materials(
    images: &mut Assets<Image>,
    materials: &mut Assets<StandardMaterial>,
) -> [Handle<StandardMaterial>; look::FINISHES] {
    materials_of(look::active(), images, materials)
}

pub fn materials_of(
    l: Look,
    images: &mut Assets<Image>,
    materials: &mut Assets<StandardMaterial>,
) -> [Handle<StandardMaterial>; look::FINISHES] {
    look::FINISH_ALL.map(|f| {
        let [colour, props, normal] = maps_of(l, f);
        let colour = images.add(crate::tex::tile_image(colour, true));
        let props = images.add(crate::tex::tile_image(props, false));
        let normal = images.add(crate::tex::tile_image(normal, false));
        let glow = look::finish_glow(f);
        materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(colour),
            metallic: 1.0,
            perceptual_roughness: 1.0,
            metallic_roughness_texture: Some(props.clone()),
            occlusion_texture: Some(props),
            normal_map_texture: Some(normal),
            emissive: LinearRgba::rgb(glow[0], glow[1], glow[2]),
            ..default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_tile_and_keep_dielectrics_distinct_from_bare_metal() {
        for l in look::LOOK_ALL {
            for f in look::FINISH_ALL {
                for t in [0.0, 0.2, 0.51, 0.91] {
                    let a = sample_of(l, f, 0.0, t);
                    let b = sample_of(l, f, 1.0, t);
                    assert!((a.height - b.height).abs() < 0.00001, "{l:?} {f:?} U seam");
                    assert!((a.ao - b.ao).abs() < 0.00001, "{l:?} {f:?} U ao seam");
                    let c = sample_of(l, f, t, 0.0);
                    let d = sample_of(l, f, t, 1.0);
                    assert!((c.height - d.height).abs() < 0.00001, "{l:?} {f:?} V seam");
                    assert!((c.ao - d.ao).abs() < 0.00001, "{l:?} {f:?} V ao seam");
                }
            }
        }
        assert!(sample(Finish::Rubber, 0.3, 0.4).rough > 0.85);
        assert_eq!(sample(Finish::Rubber, 0.3, 0.4).metal, 0.0);
        assert!(sample(Finish::Steel, 0.3, 0.4).metal > 0.9);
        assert!(sample(Finish::Optic, 0.3, 0.4).rough < 0.12);
    }

    #[test]
    fn normal_maps_have_legible_industrial_relief_and_orm_has_cavity_ao() {
        let n = look::TILE as usize;
        let texels = n * n;
        let stats = |f: Finish| {
            let [_colour, props, normal] = maps_of(Look::Diorama, f);
            let mut xy_sum = 0.0f64;
            let mut min_ao = 1.0f32;
            let mut max_ao = 0.0f32;
            for i in 0..texels {
                let np = &normal.rgba[i * 4..i * 4 + 4];
                let nx = np[0] as f32 / 255.0 * 2.0 - 1.0;
                let ny = np[1] as f32 / 255.0 * 2.0 - 1.0;
                let nz = np[2] as f32 / 255.0 * 2.0 - 1.0;
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                assert!((len - 1.0).abs() < 0.025, "{f:?} non-unit normal len={len}");
                assert!(nz > 0.0, "{f:?} inverted normal nz={nz}");
                xy_sum += (nx * nx + ny * ny).sqrt() as f64;

                let ao = props.rgba[i * 4] as f32 / 255.0;
                min_ao = min_ao.min(ao);
                max_ao = max_ao.max(ao);
            }
            (xy_sum / texels as f64, min_ao, max_ao)
        };

        let (plate_xy, plate_min_ao, plate_max_ao) = stats(Finish::Plate);
        assert!(
            plate_xy > 0.055,
            "Plate normal avg XY too flat: {plate_xy:.4} (old flat floor was 0.014)"
        );
        assert!(
            plate_min_ao < 0.65 && plate_max_ao > 0.95,
            "Plate micro-AO range too narrow: [{plate_min_ao:.3}, {plate_max_ao:.3}]"
        );

        let (ivory_xy, ivory_min_ao, _) = stats(Finish::Ivory);
        assert!(
            ivory_xy > 0.025,
            "Ivory normal avg XY too flat: {ivory_xy:.4} (old flat floor was 0.007)"
        );
        assert!(ivory_min_ao < 0.70, "Ivory seam AO missing: {ivory_min_ao:.3}");

        let (gun_xy, gun_min_ao, _) = stats(Finish::Gun);
        assert!(gun_xy > 0.055, "Gun normal avg XY too flat: {gun_xy:.4}");
        assert!(gun_min_ao < 0.65, "Gun cavity AO missing: {gun_min_ao:.3}");

        let (rubber_xy, rubber_min_ao, _) = stats(Finish::Rubber);
        assert!(rubber_xy > 0.12, "Rubber tread normal too weak: {rubber_xy:.4}");
        assert!(rubber_min_ao < 0.60, "Rubber tread valley AO missing: {rubber_min_ao:.3}");

        let (copper_xy, copper_min_ao, _) = stats(Finish::Copper);
        assert!(copper_xy > 0.10, "Copper coil normal too weak: {copper_xy:.4}");
        assert!(copper_min_ao < 0.65, "Copper winding AO missing: {copper_min_ao:.3}");

        let (optic_xy, _, _) = stats(Finish::Optic);
        assert!(optic_xy < 0.03, "Optic lens should remain sleek: {optic_xy:.4}");
    }

    #[test]
    fn oxide_retains_diffuse_fill_and_polished_rims_in_both_physical_looks() {
        for l in [Look::Base, Look::Diorama] {
            let mut body = 0;
            let mut worn = 0;
            for y in 0..128 {
                for x in 0..64 {
                    let u = (x as f32 + 0.5) / 64.0;
                    let v = (y as f32 + 0.5) / 128.0;
                    let s = sample_of(l, Finish::Gun, u, v);
                    if s.metal < 0.10 && s.ao > 0.8 && s.albedo[1] > 0.76 {
                        body += 1;
                    }
                    if s.metal > 0.26 && s.rough < 0.35 && s.albedo[1] > 0.90 {
                        worn += 1;
                    }
                }
            }
            assert!(body > 4096, "{l:?} lost broad diffuse response: {body}");
            assert!(worn > 32 && worn < body / 2, "{l:?} polished area: {worn}");
        }
    }

    #[test]
    fn materials_wire_shared_orm_occlusion_and_honor_look_presets() {
        let mut images = Assets::<Image>::default();
        let mut mats = Assets::<StandardMaterial>::default();
        let handles = materials_of(Look::Diorama, &mut images, &mut mats);
        for (i, h) in handles.iter().enumerate() {
            let m = mats.get(h).unwrap();
            assert!(
                m.occlusion_texture.is_some(),
                "finish {:?} missing occlusion_texture",
                look::FINISH_ALL[i]
            );
            assert_eq!(
                m.occlusion_texture, m.metallic_roughness_texture,
                "finish {:?} should share ORM handle",
                look::FINISH_ALL[i]
            );
        }

        // Graphic look must suppress metallic glare and stay matte on Plate/Steel.
        let g_plate = sample_of(Look::Graphic, Finish::Plate, 0.35, 0.35);
        let d_plate = sample_of(Look::Diorama, Finish::Plate, 0.35, 0.35);
        let t_plate = sample_of(Look::Techno, Finish::Plate, 0.35, 0.35);
        assert!(g_plate.rough > 0.85 && g_plate.metal < 0.05);
        assert!(t_plate.rough < d_plate.rough && t_plate.metal > d_plate.metal + 0.20);
        // Intact Diorama Plate remains primarily dielectric paint rather than muddy colored metal.
        assert!(d_plate.metal < 0.25);
        assert!(sample_of(Look::Diorama, Finish::Ivory, 0.35, 0.35).metal < 0.10);
    }

    #[test]
    fn weather_preserves_brightness_and_lifts_exposed_plate_bevels() {
        let mut plate = MeshBuf::default();
        plate.pos = vec![[1.0, 6.0, 1.0], [1.0, 6.0, 1.0]];
        plate.nrm = vec![[0.0, 1.0, 0.0], [0.7071, 0.7071, 0.0]];
        plate.col = vec![[0.14, 0.30, 0.40, 1.0]; 2];
        weather(&mut plate, Finish::Plate as usize);
        // Flat top plate is no longer crushed to ~0.78x.
        assert!(plate.col[0][2] > 0.34, "top plate too dark: {:?}", plate.col[0]);
        // Exposed 45-degree bevel receives subtle bare-edge lift (less saturated / slightly brighter red channel).
        assert!(
            plate.col[1][0] > plate.col[0][0],
            "exposed bevel should lift edge contrast: flat={:?} bevel={:?}",
            plate.col[0],
            plate.col[1]
        );

        let mut optic = MeshBuf::default();
        optic.pos = vec![[0.0, 4.0, 0.0]];
        optic.nrm = vec![[0.0, 0.0, 1.0]];
        optic.col = vec![[0.88, 0.92, 0.96, 1.0]];
        weather(&mut optic, Finish::Optic as usize);
        assert!(optic.col[0][2] > optic.col[0][0] && optic.col[0][2] < 0.16);
    }

    #[test]
    fn texture_scale_and_tangents_survive_body_scale_and_damage() {
        let mut b = voxel::unit::tank();
        for z in 0..10 {
            for y in 0..12 {
                for x in 0..18 {
                    b.remove(x, y, z);
                }
            }
        }
        let mut a = std::array::from_fn(|_| MeshBuf::default());
        let mut c = std::array::from_fn(|_| MeshBuf::default());
        let centre = crate::model::root_centre(&b);
        for (scale, out) in [(1.0, &mut a), (0.1, &mut c)] {
            crate::model::body_to_mesh(
                &b,
                [0.2; 3],
                scale,
                (0, usize::MAX),
                crate::model::BEVEL,
                centre,
                out,
            );
        }
        for (a, c) in a.iter().zip(&c) {
            assert_eq!(a.uv.len(), a.pos.len());
            assert_eq!(a.tan.len(), a.pos.len());
            for (u, v) in a.uv.iter().zip(&c.uv) {
                assert!((u[0] - v[0]).abs() < 0.00001 && (u[1] - v[1]).abs() < 0.00001);
            }
            for (n, t) in a.nrm.iter().zip(&a.tan) {
                let n = Vec3::from_array(*n);
                let t3 = Vec3::new(t[0], t[1], t[2]);
                assert!(n.dot(t3).abs() < 0.00001);
                assert!((t3.length_squared() - 1.0).abs() < 0.00001);
                assert_eq!(t[3].abs(), 1.0);
            }
        }
    }
}
