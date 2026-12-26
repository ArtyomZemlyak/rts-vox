//! Deterministic, integer-only geological strata and localized ore lenses for
//! `RangeTerrain` (`ADR-100`, `08-worldgen.md`).
//!
//! No floating-point arithmetic is permitted here (`CLAUDE.md`). Column
//! profiles evaluate horizontal folding and finite regional lens weights once
//! per `(x, z)` column, then fill arbitrary vertical slices via contiguous
//! interval assignments that match per-voxel `at(y)` queries bit-for-bit.
use serde::{Deserialize, Serialize};

pub const MAT_OVERBURDEN: u16 = 1;
pub const MAT_BEDROCK: u16 = 6;
pub const MAT_ORE_FERRITE: u16 = 17;
pub const MAT_ORE_RICH: u16 = 18;
pub const MAT_ORE_ENERGY: u16 = 19;

pub const STRATA_MATERIALS: [u16; 5] = [
    MAT_OVERBURDEN,
    MAT_BEDROCK,
    MAT_ORE_FERRITE,
    MAT_ORE_RICH,
    MAT_ORE_ENERGY,
];

fn default_true() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}

/// Geological strata and localized ore-vein parameters of a `RangeLayout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RangeStrata {
    pub seed: u32,
    /// Point-symmetric folding across `(size[0] / 2, size[2] / 2)` so opposite
    /// 1v1 starting sectors receive comparable ore bodies and bench outcrops.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub symmetric: bool,
    /// Overburden soil thickness below undisturbed level ground, world cells.
    /// Thins automatically inside deep canyon cuts to expose seams on benches.
    pub overburden: u16,
    /// Vertical cycle thickness of recurring bedrock/seam beds, world cells.
    pub bed_period: u16,
    /// Bed dip per 1,000 horizontal world cells along X and Z.
    pub tilt_x_milli: i16,
    pub tilt_z_milli: i16,
    /// Horizontal wavelength and vertical amplitude of bed folding, world cells.
    pub fold_period: u16,
    pub fold_amp: u16,
    /// Horizontal scale of finite regional ore lenses, world cells.
    pub lens_period: u16,
    /// Maximum thickness and lens threshold (`0..=240`) of Ferrite (`17`) seams.
    pub ferrite_band: u16,
    pub ferrite_cutoff: u8,
    /// Maximum thickness and lens threshold (`0..=240`) of Energy (`19`) seams.
    pub energy_band: u16,
    pub energy_cutoff: u8,
    /// Depth below `ground_level`, thickness and threshold of Rich (`18`) veins.
    pub rich_depth: u16,
    pub rich_band: u16,
    pub rich_cutoff: u8,
}

impl RangeStrata {
    /// Balanced stock geology for 1 km battle maps and open-pit quarries.
    pub const fn stock_for_seed(seed: u32) -> Self {
        Self {
            seed,
            symmetric: true,
            overburden: 16,
            bed_period: 56,
            tilt_x_milli: 18,
            tilt_z_milli: -14,
            fold_period: 640,
            fold_amp: 22,
            lens_period: 720,
            ferrite_band: 14,
            ferrite_cutoff: 108,
            energy_band: 10,
            energy_cutoff: 124,
            rich_depth: 104,
            rich_band: 16,
            rich_cutoff: 132,
        }
    }

    pub fn valid(&self) -> bool {
        let half = self.bed_period / 2;
        (24..=256).contains(&self.bed_period)
            && self.overburden <= 128
            && (-250..=250).contains(&self.tilt_x_milli)
            && (-250..=250).contains(&self.tilt_z_milli)
            && (64..=4096).contains(&self.fold_period)
            && self.fold_amp <= 128
            && (64..=4096).contains(&self.lens_period)
            && self.ferrite_band <= half
            && self.energy_band <= self.bed_period - half
            && self.ferrite_cutoff <= 240
            && self.energy_cutoff <= 240
            && self.rich_cutoff <= 240
            && (8..=512).contains(&self.rich_depth)
            && self.rich_band <= 64
    }

    #[inline]
    pub fn column_profile(
        &self,
        x: u32,
        z: u32,
        surface_y: u32,
        ground_level: i32,
        map_size: [u32; 3],
        mountain: bool,
    ) -> StrataColumn {
        let (nx, nz) = (map_size[0].max(1), map_size[2].max(1));
        let (cx, cz) = if self.symmetric
            && (u64::from(z) * 2 > u64::from(nz - 1)
                || (u64::from(z) * 2 == u64::from(nz - 1) && u64::from(x) * 2 > u64::from(nx - 1)))
        {
            (nx - 1 - x.min(nx - 1), nz - 1 - z.min(nz - 1))
        } else {
            (x, z)
        };

        let overburden_top = surface_y.saturating_sub(1);
        let canyon_cut = if !mountain && (surface_y as i32) < ground_level {
            (ground_level - surface_y as i32).max(0)
        } else {
            0
        };
        let local_ob = if mountain || self.overburden == 0 {
            0
        } else if canyon_cut > 0 {
            u32::from(self.overburden).saturating_sub((canyon_cut as u32) / 2)
        } else {
            u32::from(self.overburden)
        };
        let overburden_bot = if local_ob == 0 || overburden_top <= 1 {
            overburden_top
        } else {
            overburden_top.saturating_sub(local_ob).max(1)
        };

        let tilt = (i64::from(cx) * i64::from(self.tilt_x_milli)
            + i64::from(cz) * i64::from(self.tilt_z_milli))
            / 1000;
        let fold = if self.fold_amp == 0 {
            0
        } else {
            smooth_noise2(
                cx,
                cz,
                u32::from(self.fold_period),
                u32::from(self.fold_amp) * 2,
                self.seed ^ 0x517A_F01D,
            ) as i32
                - i32::from(self.fold_amp)
        };
        // Tectonic fault uplift + signed fault throw along canyon cuts shift deeper
        // seams upward and create contrasting ore outcrops across opposite canyon walls.
        let canyon_uplift = (canyon_cut / 3).min(24);
        let fault_throw = if canyon_cut >= 8 {
            let f_val = smooth_noise2(
                cx.wrapping_add(419),
                cz.wrapping_add(733),
                u32::from(self.fold_period).max(256),
                200,
                self.seed ^ 0xFA01_7B10,
            ) as i32
                - 100;
            let throw_cap = (canyon_cut / 2).min(16);
            (f_val * throw_cap / 40).clamp(-throw_cap, throw_cap)
        } else {
            0
        };
        let bed_shift = tilt as i32 + fold - canyon_uplift + fault_throw;

        let lens_p = u32::from(self.lens_period);
        let ferrite_thick = lens_thickness(
            cx,
            cz,
            lens_p,
            self.ferrite_band,
            self.ferrite_cutoff,
            self.seed ^ 0xFE22_17E5,
        );
        let energy_p = (lens_p * 5 / 4).max(64);
        let energy_thick = lens_thickness(
            cx.wrapping_add(317),
            cz.wrapping_add(571),
            energy_p,
            self.energy_band,
            self.energy_cutoff,
            self.seed ^ 0xE9E2_6719,
        );
        let rich_p = (lens_p * 3 / 4).max(64);
        let rich_thick = lens_thickness(
            cx.wrapping_add(149),
            cz.wrapping_add(283),
            rich_p,
            self.rich_band,
            self.rich_cutoff,
            self.seed ^ 0x71C4_DEEB,
        );

        let (rich_lo, rich_hi) = if rich_thick > 0 && ground_level > 16 {
            let center =
                (ground_level - i32::from(self.rich_depth) + fold / 2 + canyon_uplift / 2).max(6)
                    as u32;
            let lo = center.saturating_sub(rich_thick / 2).max(2);
            let hi = (lo + rich_thick).min(overburden_bot);
            if lo < hi {
                (lo, hi)
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };

        // Shallow alluvial Ferrite (`17`) placer pockets on deep canyon floors (`canyon_cut >= 20`).
        let (placer_lo, placer_hi) = if canyon_cut >= 20 && overburden_bot > 2 {
            let placer_p = (lens_p / 2).max(96);
            let placer_thick = lens_thickness(
                cx.wrapping_add(613),
                cz.wrapping_add(197),
                placer_p,
                6,
                136,
                self.seed ^ 0x91AC_E217,
            );
            if placer_thick > 0 {
                let hi = overburden_bot;
                let lo = hi.saturating_sub(placer_thick).max(2).max(rich_hi);
                if lo < hi {
                    (lo, hi)
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };

        StrataColumn {
            overburden_bot,
            overburden_top,
            bed_period: u32::from(self.bed_period),
            bed_shift,
            ferrite_thick,
            energy_thick,
            rich_lo,
            rich_hi,
            placer_lo,
            placer_hi,
        }
    }

    #[inline]
    pub fn material_at(
        &self,
        x: u32,
        y: u32,
        z: u32,
        surface_y: u32,
        ground_level: i32,
        map_size: [u32; 3],
        mountain: bool,
    ) -> u16 {
        self.column_profile(x, z, surface_y, ground_level, map_size, mountain)
            .at(y)
    }
}

/// Precomputed vertical intervals of one `(x, z)` column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrataColumn {
    overburden_bot: u32,
    overburden_top: u32,
    bed_period: u32,
    bed_shift: i32,
    ferrite_thick: u32,
    energy_thick: u32,
    rich_lo: u32,
    rich_hi: u32,
    placer_lo: u32,
    placer_hi: u32,
}

impl StrataColumn {
    #[inline]
    pub fn at(&self, y: u32) -> u16 {
        if y >= self.overburden_bot && y < self.overburden_top {
            return MAT_OVERBURDEN;
        }
        if y >= self.placer_lo && y < self.placer_hi {
            return MAT_ORE_FERRITE;
        }
        if y >= self.rich_lo && y < self.rich_hi {
            return MAT_ORE_RICH;
        }
        let p = self.bed_period as i32;
        let by = (y as i32 + self.bed_shift).rem_euclid(p) as u32;
        if self.ferrite_thick > 0 && by < self.ferrite_thick {
            return MAT_ORE_FERRITE;
        }
        let e_off = self.bed_period / 2;
        if self.energy_thick > 0 && by >= e_off && by < e_off + self.energy_thick {
            return MAT_ORE_ENERGY;
        }
        MAT_BEDROCK
    }

    /// Fill `out` (`y in y0 .. y0 + out.len()`) with exact bit-for-bit parity
    /// against `self.at(y)`.
    #[inline]
    pub fn fill_range(&self, y0: u32, out: &mut [u16]) {
        if out.is_empty() {
            return;
        }
        out.fill(MAT_BEDROCK);
        let y0_i = y0 as i32;
        let len = out.len() as i32;
        let y1_i = y0_i + len;
        let fill_span = |buf: &mut [u16], lo: i32, hi: i32, mat: u16| {
            let a = (lo - y0_i).clamp(0, len) as usize;
            let b = (hi - y0_i).clamp(0, len) as usize;
            if a < b {
                buf[a..b].fill(mat);
            }
        };

        if self.ferrite_thick > 0 || self.energy_thick > 0 {
            let p = self.bed_period as i32;
            let k_start = (y0_i + self.bed_shift).div_euclid(p);
            let k_end = (y1_i - 1 + self.bed_shift).div_euclid(p);
            let e_off = (self.bed_period / 2) as i32;
            for k in k_start..=k_end {
                let base = k * p - self.bed_shift;
                if self.ferrite_thick > 0 {
                    fill_span(out, base, base + self.ferrite_thick as i32, MAT_ORE_FERRITE);
                }
                if self.energy_thick > 0 {
                    let e0 = base + e_off;
                    fill_span(out, e0, e0 + self.energy_thick as i32, MAT_ORE_ENERGY);
                }
            }
        }
        if self.rich_lo < self.rich_hi {
            fill_span(out, self.rich_lo as i32, self.rich_hi as i32, MAT_ORE_RICH);
        }
        if self.placer_lo < self.placer_hi {
            fill_span(out, self.placer_lo as i32, self.placer_hi as i32, MAT_ORE_FERRITE);
        }
        if self.overburden_bot < self.overburden_top {
            fill_span(
                out,
                self.overburden_bot as i32,
                self.overburden_top as i32,
                MAT_OVERBURDEN,
            );
        }
    }

    /// Exact `[overburden, bedrock, ferrite, rich, energy]` voxel counts across
    /// `y in y_lo .. y_hi` without iterating individual voxels.
    #[inline]
    pub fn count_range(&self, y_lo: u32, y_hi: u32) -> [u32; 5] {
        if y_lo >= y_hi {
            return [0; 5];
        }
        let (lo, hi) = (y_lo as i32, y_hi as i32);
        let overlap =
            |a0: i32, a1: i32, b0: i32, b1: i32| -> u32 { (a1.min(b1) - a0.max(b0)).max(0) as u32 };
        let (ob0, ob1) = (self.overburden_bot as i32, self.overburden_top as i32);
        let (r0, r1) = (self.rich_lo as i32, self.rich_hi as i32);
        let (p0, p1) = (self.placer_lo as i32, self.placer_hi as i32);
        let ob = if ob0 < ob1 {
            overlap(lo, hi, ob0, ob1)
        } else {
            0
        };
        let rich = if r0 < r1 {
            overlap(lo, hi, r0, r1)
        } else {
            0
        };
        let placer = if p0 < p1 {
            overlap(lo, hi, p0, p1)
        } else {
            0
        };
        let mut ferrite = placer;
        let mut energy = 0u32;
        if self.ferrite_thick > 0 || self.energy_thick > 0 {
            let p = self.bed_period as i32;
            let k_start = (lo + self.bed_shift).div_euclid(p);
            let k_end = (hi - 1 + self.bed_shift).div_euclid(p);
            let e_off = (self.bed_period / 2) as i32;
            let unmasked = |s0: i32, s1: i32| -> u32 {
                let c0 = s0.max(lo);
                let c1 = s1.min(hi);
                if c0 >= c1 {
                    return 0;
                }
                let raw = (c1 - c0) as u32;
                let mask_ob = if ob0 < ob1 {
                    overlap(c0, c1, ob0, ob1)
                } else {
                    0
                };
                let mask_r = if r0 < r1 { overlap(c0, c1, r0, r1) } else { 0 };
                let mask_p = if p0 < p1 { overlap(c0, c1, p0, p1) } else { 0 };
                raw.saturating_sub(mask_ob + mask_r + mask_p)
            };
            for k in k_start..=k_end {
                let base = k * p - self.bed_shift;
                if self.ferrite_thick > 0 {
                    ferrite += unmasked(base, base + self.ferrite_thick as i32);
                }
                if self.energy_thick > 0 {
                    let e0 = base + e_off;
                    energy += unmasked(e0, e0 + self.energy_thick as i32);
                }
            }
        }
        let total = y_hi - y_lo;
        let bedrock = total.saturating_sub(ob + rich + ferrite + energy);
        [ob, bedrock, ferrite, rich, energy]
    }

    /// Lowest `y` in `y_lo .. y_hi` containing an ore stratum (`17..=19`), plus
    /// the highest-priority ore material present (`18 > 17 > 19`).
    #[inline]
    pub fn deepest_ore_y(&self, y_lo: u32, y_hi: u32) -> Option<(u32, u16)> {
        let counts = self.count_range(y_lo, y_hi);
        let best = if counts[3] > 0 {
            MAT_ORE_RICH
        } else if counts[2] > 0 {
            MAT_ORE_FERRITE
        } else if counts[4] > 0 {
            MAT_ORE_ENERGY
        } else {
            return None;
        };
        for y in y_lo..y_hi {
            if matches!(
                self.at(y),
                MAT_ORE_FERRITE | MAT_ORE_RICH | MAT_ORE_ENERGY
            ) {
                return Some((y, best));
            }
        }
        None
    }
}

#[inline]
fn lens_thickness(x: u32, z: u32, period: u32, max_band: u16, cutoff: u8, seed: u32) -> u32 {
    if max_band == 0 {
        return 0;
    }
    let val = smooth_noise2(x, z, period, 255, seed);
    let cut = u32::from(cutoff);
    if val <= cut {
        return 0;
    }
    let band = u32::from(max_band);
    let span = (255 - cut).max(1);
    (((val - cut) * band + span - 1) / span).clamp(1, band)
}

/// Order-independent cubic-Hermite 2D integer value noise in `0..=range`.
#[inline]
fn smooth_noise2(x: u32, z: u32, period: u32, range: u32, seed: u32) -> u32 {
    if range == 0 {
        return 0;
    }
    let p = period.max(8);
    let (gx, gz) = (x / p, z / p);
    let (ux, uz) = (u64::from(x % p), u64::from(z % p));
    let pu = u64::from(p);
    let smooth = |t: u64| (t * t * (3 * pu - 2 * t)) / (pu * pu);
    let (fx, fz) = (smooth(ux), smooth(uz));
    let hash = |ix: u32, iz: u32| -> u64 {
        let mut h = u64::from(ix).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ u64::from(iz).wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ u64::from(seed).wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 30;
        h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 27;
        h & 0xFFFF
    };
    let a = hash(gx, gz);
    let b = hash(gx.wrapping_add(1), gz);
    let c = hash(gx, gz.wrapping_add(1));
    let d = hash(gx.wrapping_add(1), gz.wrapping_add(1));
    let top = a * (pu - fx) + b * fx;
    let bot = c * (pu - fx) + d * fx;
    let interp = (top * (pu - fz) + bot * fz) / (pu * pu);
    ((interp * u64::from(range)) / 0xFFFF) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_fill_matches_per_voxel_queries_and_preserves_point_symmetry() {
        let strata = RangeStrata::stock_for_seed(0xC0DE_2026);
        assert!(strata.valid());
        let size = [10_000, 1152, 10_000];
        let gl = 256;
        let mut seen = [0u64; 32];
        for (x, z, surface_y, mountain) in [
            (1350, 1450, 256, false),
            (2450, 3200, 192, false),
            (2800, 3500, 96, false),
            (4999, 5000, 256, false),
            (6200, 1200, 520, true),
            (720, 4100, 140, false),
            (3100, 6800, 256, false),
        ] {
            let col = strata.column_profile(x, z, surface_y, gl, size, mountain);
            let mut full = vec![0u16; surface_y.saturating_sub(1) as usize];
            col.fill_range(0, &mut full);
            for (y, &m) in full.iter().enumerate() {
                assert_eq!(m, col.at(y as u32), "mismatch at ({x}, {y}, {z})");
                seen[m as usize] += 1;
            }
            // Partial sub-slices at arbitrary offsets must also match exactly.
            for (y0, len) in [(0u32, 32usize), (17, 63), (95, 80), (180, 75)] {
                let mut part = vec![0u16; len];
                col.fill_range(y0, &mut part);
                let mut ref_counts = [0u32; 5];
                let mut ref_deepest = None;
                for (dy, &m) in part.iter().enumerate() {
                    let y = y0 + dy as u32;
                    assert_eq!(m, col.at(y));
                    match m {
                        MAT_OVERBURDEN => ref_counts[0] += 1,
                        MAT_BEDROCK => ref_counts[1] += 1,
                        MAT_ORE_FERRITE => {
                            ref_counts[2] += 1;
                            ref_deepest.get_or_insert(y);
                        }
                        MAT_ORE_RICH => {
                            ref_counts[3] += 1;
                            ref_deepest.get_or_insert(y);
                        }
                        MAT_ORE_ENERGY => {
                            ref_counts[4] += 1;
                            ref_deepest.get_or_insert(y);
                        }
                        _ => unreachable!(),
                    }
                }
                assert_eq!(col.count_range(y0, y0 + len as u32), ref_counts);
                assert_eq!(
                    col.deepest_ore_y(y0, y0 + len as u32).map(|(y, _)| y),
                    ref_deepest
                );
            }
            // 180-degree opposite point on a symmetric map gets identical geology.
            let mx = size[0] - 1 - x;
            let mz = size[2] - 1 - z;
            let mirror = strata.column_profile(mx, mz, surface_y, gl, size, mountain);
            assert_eq!(col, mirror, "point symmetry broken for ({x},{z})");
        }
        // Across a grid survey, all strata types (1, 6, 17, 18, 19) appear in finite lenses.
        for gx in (200..9800).step_by(240) {
            for gz in (200..9800).step_by(240) {
                let col = strata.column_profile(gx, gz, 256, gl, size, false);
                for y in (4..255).step_by(5) {
                    seen[col.at(y) as usize] += 1;
                }
            }
        }
        for mat in STRATA_MATERIALS {
            assert!(seen[mat as usize] > 0, "missing generated stratum {mat}");
        }
    }

    #[test]
    fn deep_canyon_benches_thin_overburden_and_invalid_bounds_are_rejected() {
        let strata = RangeStrata::stock_for_seed(77);
        let size = [10_000, 1152, 10_000];
        let plain = strata.column_profile(2000, 2000, 256, 256, size, false);
        assert_eq!(plain.at(254), MAT_OVERBURDEN);
        // Deep canyon bench (`surface_y = 160`, 9.6 m below `ground_level = 256`) strips overburden.
        let bench = strata.column_profile(2000, 2000, 160, 256, size, false);
        assert_ne!(bench.at(158), MAT_OVERBURDEN);

        let mut bad = strata;
        bad.ferrite_band = bad.bed_period / 2 + 1;
        assert!(!bad.valid());
        bad = strata;
        bad.bed_period = 12;
        assert!(!bad.valid());
    }

    #[test]
    fn twenty_seeds_preserve_1v1_ore_symmetry_and_expose_canyon_seams() {
        let size = [10_000, 1152, 10_000];
        let gl = 256;
        for idx in 0..20u32 {
            let seed = 0x5EED_0000_u32.wrapping_add(idx.wrapping_mul(0x9E37_79B9));
            let strata = RangeStrata::stock_for_seed(seed);
            assert!(strata.valid());

            let mut south_west = [0u64; 5];
            let mut north_east = [0u64; 5];
            let mut canyon_outcrops = 0u64;
            let mut placer_voxels = 0u64;

            // Sample paired 2.4 km x 2.4 km starting basins around `(1800, 1800)` and its 180° twin.
            for dx in (600..3000u32).step_by(200) {
                for dz in (600..3000u32).step_by(200) {
                    let c1 = strata
                        .column_profile(dx, dz, gl as u32, gl, size, false)
                        .count_range(1, gl as u32 - 1);
                    let c2 = strata
                        .column_profile(size[0] - 1 - dx, size[2] - 1 - dz, gl as u32, gl, size, false)
                        .count_range(1, gl as u32 - 1);
                    for b in 0..5 {
                        south_west[b] += u64::from(c1[b]);
                        north_east[b] += u64::from(c2[b]);
                    }
                    // Verify canyon fault uplift, fault throw, and alluvial placer pockets along a 6.4 m canyon floor.
                    let canyon_col = strata.column_profile(dx, dz, (gl - 64) as u32, gl, size, false);
                    let canyon_mirror = strata.column_profile(
                        size[0] - 1 - dx,
                        size[2] - 1 - dz,
                        (gl - 64) as u32,
                        gl,
                        size,
                        false,
                    );
                    assert_eq!(canyon_col, canyon_mirror);
                    placer_voxels += u64::from(canyon_col.placer_hi.saturating_sub(canyon_col.placer_lo));
                    let top_seams = canyon_col.count_range((gl - 88) as u32, (gl - 65) as u32);
                    canyon_outcrops += u64::from(top_seams[2] + top_seams[4]);
                }
            }
            assert_eq!(
                south_west, north_east,
                "1v1 starting basin ore totals diverged on seed {idx} ({seed:#x})"
            );
            assert!(
                south_west[2] > 0 && south_west[3] > 0 && south_west[4] > 0,
                "seed {idx} ({seed:#x}) lacked one of Ferrite/Rich/Energy seams in starting basin: {south_west:?}"
            );
            assert!(
                canyon_outcrops > 0 && placer_voxels > 0,
                "seed {idx} ({seed:#x}) lacked canyon-bench outcrops ({canyon_outcrops}) or alluvial placers ({placer_voxels})"
            );
        }
    }
}
