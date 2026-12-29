//! Photometric inputs shared by Bevy and the exposed-linear custom passes.
use crate::look::{Grade, Scene, Section, Tonemap};
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Resource)]
pub enum Mood {
    Legacy,
    #[default]
    Golden,
    Overcast,
    Dusk,
}

/// Integrate the sky-hemisphere + ground-bounce radiance model matching Bevy's
/// `Atmosphere::earth` + `AtmosphereEnvironmentMapLight` into Sloan's 7-`Vec4`
/// L2 Spherical Harmonics irradiance representation (`E(n) / pi`).
pub fn compute_sky_sh(
    mood: Mood,
    sun_dir: Vec3,
    key_rgb: Vec3,
    sky_fill: Vec3,
    sky_ibl: f32,
) -> [Vec4; 7] {
    if mood == Mood::Legacy {
        return [Vec4::ZERO; 7];
    }
    const SAMPLES: usize = 64;
    const GOLDEN_ANGLE: f32 = 2.39996323; // pi * (3 - sqrt(5))
    const Y00: f32 = 0.28209479;
    const Y1: f32 = 0.48860251;
    const Y2: f32 = 1.09254843;
    const Y20: f32 = 0.31539157;
    const Y22: f32 = 0.54627422;

    let sun = sun_dir.normalize_or_zero();
    // Calibrate zenith, horizon, solar Mie scatter, and ground bounce to the
    // active mood's photometric `sky_fill` so terrain and PBR unit IBL agree.
    let (zenith_mul, horizon_mul, mie_gain, ground_tint) = match mood {
        Mood::Golden => (
            Vec3::new(0.74, 0.88, 1.18),
            Vec3::new(1.38, 1.24, 1.04),
            0.34,
            Vec3::new(0.24, 0.20, 0.14),
        ),
        Mood::Overcast => (
            Vec3::new(0.96, 1.00, 1.06),
            Vec3::new(1.06, 1.05, 1.04),
            0.08,
            Vec3::new(0.22, 0.22, 0.21),
        ),
        Mood::Dusk => (
            // Lift twilight grazing horizon so dark metallic hulls never crush.
            Vec3::new(0.68, 0.82, 1.24),
            Vec3::new(1.52, 1.26, 1.14),
            0.46,
            Vec3::new(0.22, 0.17, 0.15),
        ),
        Mood::Legacy => unreachable!(),
    };
    let ibl_norm = (sky_ibl / 1.45).clamp(0.75, 1.40);
    let mut coeffs = [Vec3::ZERO; 9];
    let weight = 4.0 * std::f32::consts::PI / SAMPLES as f32;

    for i in 0..SAMPLES {
        let y = 1.0 - (2.0 * (i as f32 + 0.5)) / SAMPLES as f32;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let phi = GOLDEN_ANGLE * i as f32;
        let d = Vec3::new(r * phi.cos(), y, r * phi.sin());

        let radiance = if d.y >= 0.0 {
            let zenith_t = d.y.powf(0.62);
            let base = sky_fill * horizon_mul.lerp(zenith_mul, zenith_t);
            let cos_sun = d.dot(sun).clamp(-1.0, 1.0);
            let mie = (0.5 * cos_sun + 0.5).powi(3) * (1.0 - 0.55 * zenith_t);
            (base + key_rgb * (sky_fill.y * mie_gain * mie)) * ibl_norm
        } else {
            let down_t = (-d.y).clamp(0.0, 1.0);
            let horizon = sky_fill * horizon_mul * 0.82;
            let ground = sky_fill * ground_tint * (1.1 + 0.5 * sun.y.max(0.0));
            horizon.lerp(ground, down_t.sqrt()) * ibl_norm
        };

        let basis = [
            Y00,
            Y1 * d.y,
            Y1 * d.z,
            Y1 * d.x,
            Y2 * d.x * d.y,
            Y2 * d.y * d.z,
            Y20 * (3.0 * d.z * d.z - 1.0),
            Y2 * d.x * d.z,
            Y22 * (d.x * d.x - d.y * d.y),
        ];
        for k in 0..9 {
            coeffs[k] += radiance * (basis[k] * weight);
        }
    }

    // Fold cosine-lobe convolution (A0/pi=1, A1/pi=2/3, A2/pi=1/4) and basis constants.
    let c0 = Y00;
    let c1 = Y1 * (2.0 / 3.0);
    let c2 = Y2 * 0.25;
    let c3 = Y20 * 0.25;
    let c4 = Y22 * 0.25;

    // Normalize overall upward irradiance to match `sky_fill` photometrically so
    // terrain ambient matches existing exposure without blowing out highlights.
    let raw_up = c0 * coeffs[0] + c1 * coeffs[1] - c3 * coeffs[6] - c4 * coeffs[8];
    let target_luma = sky_fill.dot(Vec3::new(0.2126, 0.7152, 0.0722)).max(1e-4);
    let raw_luma = raw_up.dot(Vec3::new(0.2126, 0.7152, 0.0722)).max(1e-4);
    let norm = (target_luma / raw_luma).clamp(0.45, 2.2);
    for c in &mut coeffs {
        *c *= norm;
    }

    let ch = |c: usize| {
        Vec4::new(
            c1 * coeffs[3][c],
            c1 * coeffs[1][c],
            c1 * coeffs[2][c],
            c0 * coeffs[0][c] - c3 * coeffs[6][c],
        )
    };
    let q = |c: usize| {
        Vec4::new(
            c2 * coeffs[4][c],
            c2 * coeffs[5][c],
            3.0 * c3 * coeffs[6][c],
            c2 * coeffs[7][c],
        )
    };
    [
        ch(0),
        ch(1),
        ch(2),
        q(0),
        q(1),
        q(2),
        Vec4::new(c4 * coeffs[8].x, c4 * coeffs[8].y, c4 * coeffs[8].z, 1.0),
    ]
}

/// CPU mirror of WGSL `eval_sky_sh(n)` for unit verification.
pub fn eval_sky_sh(sh: &[Vec4; 7], n: Vec3) -> Vec3 {
    let v = n.extend(1.0);
    let q = Vec4::new(n.x * n.y, n.y * n.z, n.z * n.z, n.z * n.x);
    let c1 = n.x * n.x - n.y * n.y;
    Vec3::new(
        sh[0].dot(v) + sh[3].dot(q) + sh[6].x * c1,
        sh[1].dot(v) + sh[4].dot(q) + sh[6].y * c1,
        sh[2].dot(v) + sh[5].dot(q) + sh[6].z * c1,
    )
    .max(Vec3::ZERO)
}

impl Mood {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "legacy" => Self::Legacy,
            "dramatic" | "golden" => Self::Golden,
            "overcast" | "storm" => Self::Overcast,
            "dusk" => Self::Dusk,
            _ => return None,
        })
    }

    /// Tangent of the effective solar/sky-lobe angular half-width used by orthographic
    /// blocker-search PCSS (`mesh_shadows.wgsl` and Bevy cascade sampling): crisp contact
    /// hardening in `Golden`, wider warm penumbra at low `Dusk`, and broad soft overcast penumbra.
    pub fn sun_angular_tan(self) -> f32 {
        match self {
            Self::Legacy => 0.012,
            Self::Golden => 0.016,
            Self::Dusk => 0.026,
            Self::Overcast => 0.058,
        }
    }

    pub fn apply(self, s: Scene, gas: &mut crate::gas::GasParams) -> Scene {
        self.for_site(s, gas, false)
    }

    /// Keep mesh and voxel photometry in lockstep. This range faces north:
    /// the daytime key rakes across the three lanes, and the low evening
    /// sun falls into the saddle beyond the tower.
    pub fn for_site(self, s: Scene, gas: &mut crate::gas::GasParams, range: bool) -> Scene {
        self.for_survey(s, gas, if range {
            crate::auto_survey::RANGE_SUNS
        } else {
            crate::auto_survey::STOCK_SUNS
        })
    }

    /// A validated survey carries both directional solutions. Only the
    /// established range pair has its own calibrated exposure and palette.
    pub fn for_survey(
        self,
        mut s: Scene,
        gas: &mut crate::gas::GasParams,
        suns: [[f32; 2]; 2],
    ) -> Scene {
        let range = suns == crate::auto_survey::RANGE_SUNS;
        let (e, a, lux, ev, ibl, rgb, sun_srgb, fill, cloud) = match self {
            Self::Legacy => {
                gas.sun = (-Vec3::from(crate::look::sun_dir_at(s.sun_elevation, s.sun_azimuth)))
                    .extend(1.8);
                gas.sky = Vec4::new(0.28, 0.38, 0.50, 0.00048);
                gas.key_rgb = Vec4::new(1.0, 0.89, 0.74, 0.0);
                gas.terrain_pbr.y = 0.0;
                gas.sky_sh = [Vec4::ZERO; 7];
                return s;
            }
            Self::Golden if range => (
                suns[0][0],
                suns[0][1],
                109000.,
                12.03,
                1.96,
                [1., 0.806, 0.588],
                [1., 0.909, 0.792],
                [0.275, 0.355, 0.506],
                0.29,
            ),
            Self::Dusk if range => (
                suns[1][0],
                suns[1][1],
                47700.,
                11.43,
                2.46,
                [1., 0.69, 0.39],
                [1., 0.855, 0.691],
                [0.313, 0.395, 0.579],
                0.30,
            ),
            Self::Golden => (
                suns[0][0],
                suns[0][1],
                92000.,
                13.00,
                1.08,
                [1., 0.91, 0.79],
                [1., 0.97, 0.93],
                [0.180, 0.245, 0.348],
                0.22,
            ),
            Self::Overcast => (
                0.63,
                -2.12,
                38000.,
                12.40,
                2.55,
                [0.90, 0.94, 1.],
                [0.93, 0.96, 1.],
                [0.220, 0.265, 0.340],
                0.42,
            ),
            Self::Dusk => (
                suns[1][0],
                suns[1][1],
                33000.,
                11.40,
                0.98,
                [1., 0.80, 0.56],
                [1., 0.92, 0.82],
                [0.132, 0.175, 0.290],
                0.24,
            ),
        };
        s.sun_elevation = e;
        s.sun_azimuth = a;
        s.sun_lux = lux;
        s.ev100 = ev;
        s.sky_ibl = ibl;
        // Physical voxel scale (1 voxel = 0.10 m); Bevy Atmosphere is the sole aerial
        // perspective owner in modern moods (gas.sky.w == 0.0 disables duplicate analytic haze).
        s.haze_metres_per_voxel = 0.10;
        s.sun_srgb = sun_srgb;
        s.tonemap = Tonemap::AgX;
        s.vignette.intensity = s.vignette.intensity.min(0.20);
        s.vignette.radius = s.vignette.radius.max(0.88);
        s.vignette.smoothness = s.vignette.smoothness.max(0.58);
        // Unified zero-black continuous gamma AgX grade across ALL 9 battle maps.
        // Bevy grades exposed linear light before AgX; a sectional contrast pivot at
        // linear 0.5 (`contrast > 1.0`) clips weak skylight (`< 0.015`) straight to black.
        // A uniform continuous gamma with `contrast = 1.0`, `gain = 1.0`, `lift = 0.0`
        // preserves true zero at black and smooth shadow detail on every map.
        let response = Section {
            gamma: match self {
                Self::Dusk => 1.132,
                Self::Overcast => 1.040,
                Self::Golden => 1.043,
                Self::Legacy => 1.0,
            },
            ..Section::NEUTRAL
        };
        s.grade = Grade {
            post_saturation: match self {
                Self::Dusk => 1.045,
                Self::Overcast => 1.04,
                Self::Golden => 1.06,
                Self::Legacy => 1.0,
            },
            shadows: response,
            midtones: response,
            highlights: response,
            ..Grade::NEUTRAL
        };
        s.bloom = 0.038;
        s.dof_f_stops = 0.0;
        // Match Bevy's exposed Lambert response to the same incident lux.
        let key = lux * bevy::camera::Exposure { ev100: ev }.exposure() / std::f32::consts::PI;
        let sun_dir = -Vec3::from(crate::look::sun_dir_at(e, a));
        gas.sun = sun_dir.extend(key);
        gas.sky = Vec3::from(fill).extend(0.0);
        gas.key_rgb = Vec3::from(rgb).extend(cloud);
        gas.terrain_pbr.y = match self {
            Self::Overcast => 0.58,
            Self::Dusk => 0.88,
            Self::Golden => 0.85,
            Self::Legacy => 0.0,
        };
        gas.sky_sh = compute_sky_sh(self, sun_dir, Vec3::from(rgb), Vec3::from(fill), ibl);
        s
    }
}

#[test]
fn range_retains_low_skylight_without_a_lift_at_black() {
    for range in [false, true] {
        for mood in [Mood::Golden, Mood::Overcast, Mood::Dusk] {
            let mut gas = crate::gas::GasParams::default();
            let grade = mood.for_site(crate::look::scene(), &mut gas, range).grade;
            // Sectional grading operates on linear light, before the AgX curve.
            // A black offset or linear-0.5 contrast pivot crushes weak skylight on non-PG maps.
            for s in [grade.shadows, grade.midtones, grade.highlights] {
                let response = |v: f32| {
                    let linear = (0.5 + (v - 0.5) * s.contrast) * s.gain + s.lift;
                    linear.max(0.0).powf(1.0 / s.gamma)
                };
                assert_eq!(response(0.0), 0.0, "{mood:?} range={range}");
                assert!(response(0.0005) > 0.0, "{mood:?} range={range} crushed 0.0005");
                assert!(response(0.003) > response(0.0005), "{mood:?} range={range}");
                assert!((response(1.0) - 1.0).abs() < 1e-6, "{mood:?} range={range}");
                assert_eq!(s.contrast, 1.0, "{mood:?} range={range} must not use linear-0.5 contrast");
                assert_eq!(s.gain, 1.0);
                assert_eq!(s.lift, 0.0);
                assert_eq!(s.gamma, grade.shadows.gamma);
                assert_eq!(s.gain, grade.shadows.gain);
                assert_eq!(s.contrast, grade.shadows.contrast);
                assert_eq!(s.lift, grade.shadows.lift);
            }
        }
    }
    assert!(Mood::Legacy.sun_angular_tan() < Mood::Golden.sun_angular_tan());
    assert!(Mood::Golden.sun_angular_tan() < Mood::Dusk.sun_angular_tan());
    assert!(Mood::Dusk.sun_angular_tan() < Mood::Overcast.sun_angular_tan());
}

#[test]
fn golden_key_and_exposure_match_camera() {
    let mut gas = crate::gas::GasParams::default();
    let scene = Mood::Golden.apply(crate::look::scene(), &mut gas);
    let scale = scene.sun_lux * 2.0_f32.powf(-scene.ev100) / (1.2 * std::f32::consts::PI);
    assert!((gas.sun.w / scale - 1.0).abs() < 0.002);
    assert!((gas.sun.y - scene.sun_elevation.sin()).abs() < 0.001);
    assert!((gas.sun.truncate().length() - 1.0).abs() < 1e-5);
    assert_eq!(gas.sky.w, 0.0);
    // Verify balanced sunlit/shadow contrast ratios: Golden 5.2-6.0:1, Dusk 3.6-4.2:1.
    let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    for (mood, min_ratio, max_ratio) in [(Mood::Golden, 5.2_f32, 6.0_f32), (Mood::Dusk, 3.6_f32, 4.2_f32)] {
        let mut g = crate::gas::GasParams::default();
        mood.apply(crate::look::scene(), &mut g);
        let direct = luma(g.key_rgb.truncate()) * g.sun.y.max(0.0) * g.sun.w;
        let shadow = luma(eval_sky_sh(&g.sky_sh, Vec3::Y));
        let contrast = (direct + shadow) / shadow.max(1e-4);
        assert!(
            (min_ratio..=max_ratio).contains(&contrast),
            "{mood:?} contrast {contrast:.2}:1 outside [{min_ratio}, {max_ratio}]"
        );
    }
}

#[test]
fn sky_sh_matches_mood_photometry_and_lifts_dusk_grazing_fill() {
    for mood in [Mood::Golden, Mood::Overcast, Mood::Dusk] {
        let mut gas = crate::gas::GasParams::default();
        Mood::apply(mood, crate::look::scene(), &mut gas);
        assert_eq!(gas.sky_sh[6].w, 1.0);
        assert_eq!(gas.sky.w, 0.0);
        let up = eval_sky_sh(&gas.sky_sh, Vec3::Y);
        let side = eval_sky_sh(&gas.sky_sh, Vec3::X);
        let down = eval_sky_sh(&gas.sky_sh, Vec3::NEG_Y);
        assert!(up.is_finite() && side.is_finite() && down.is_finite());
        assert!(up.length() > down.length());
        let up_luma = up.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let sky_luma = gas.sky.truncate().dot(Vec3::new(0.2126, 0.7152, 0.0722));
        assert!((up_luma - sky_luma).abs() < 0.02, "{mood:?}: {up_luma} vs {sky_luma}");
        if mood == Mood::Dusk {
            let side_luma = side.dot(Vec3::new(0.2126, 0.7152, 0.0722));
            assert!(side_luma > 0.045, "Dusk grazing sky fill too dark: {side_luma}");
            assert!((gas.key_rgb.w - 0.24).abs() < 1e-5);
        } else if mood == Mood::Golden {
            assert!((gas.key_rgb.w - 0.22).abs() < 1e-5);
        } else if mood == Mood::Overcast {
            assert!((gas.key_rgb.w - 0.42).abs() < 1e-5);
        }
    }
    let mut legacy = crate::gas::GasParams::default();
    Mood::Legacy.apply(crate::look::scene(), &mut legacy);
    assert_eq!(legacy.sky_sh[6].w, 0.0);
    assert!(legacy.sky.w > 0.0);
}
