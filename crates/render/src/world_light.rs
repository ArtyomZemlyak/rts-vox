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

    pub fn apply(self, mut s: Scene, gas: &mut crate::gas::GasParams) -> Scene {
        let (e, a, lux, ev, ibl, rgb, fill, sigma, cloud) = match self {
            Self::Legacy => {
                gas.sun = (-Vec3::from(crate::look::sun_dir_at(s.sun_elevation, s.sun_azimuth)))
                    .extend(1.8);
                gas.sky = Vec4::new(0.28, 0.38, 0.50, 0.00048);
                gas.key_rgb = Vec4::new(1.0, 0.89, 0.74, 0.0);
                return s;
            }
            Self::Golden => (
                0.36,
                -2.24,
                90000.,
                13.32,
                1.36,
                [1., 0.804, 0.588],
                [0.118, 0.171, 0.267],
                0.00015,
                0.16,
            ),
            Self::Overcast => (
                0.63,
                -2.12,
                24000.,
                12.8,
                1.82,
                [0.87, 0.93, 1.],
                [0.295, 0.357, 0.460],
                0.00032,
                0.52,
            ),
            Self::Dusk => (
                0.21,
                -2.60,
                18000.,
                11.55,
                1.56,
                [1., 0.608, 0.366],
                [0.124, 0.168, 0.288],
                0.00022,
                0.20,
            ),
        };
        s.sun_elevation = e;
        s.sun_azimuth = a;
        s.sun_lux = lux;
        s.ev100 = ev;
        s.sky_ibl = ibl;
        s.haze_metres_per_voxel = 0.45;
        s.sun_srgb = rgb.map(|c: f32| 1.055 * c.powf(1.0 / 2.4) - 0.055);
        s.tonemap = Tonemap::AgX;
        s.vignette.intensity = s.vignette.intensity.min(0.20);
        s.vignette.radius = s.vignette.radius.max(0.88);
        s.vignette.smoothness = s.vignette.smoothness.max(0.58);
        s.grade = Grade {
            post_saturation: if self == Self::Overcast { 1.02 } else { 1.10 },
            shadows: Section {
                contrast: 1.02,
                saturation: 1.06,
                ..Section::NEUTRAL
            },
            midtones: Section {
                contrast: 1.08,
                saturation: 1.04,
                ..Section::NEUTRAL
            },
            highlights: Section {
                contrast: 0.98,
                saturation: 0.96,
                ..Section::NEUTRAL
            },
            ..Grade::NEUTRAL
        };
        s.bloom = 0.075;
        s.dof_f_stops = 0.0;
        // Match Bevy's exposed Lambert response to the same incident lux.
        let key = lux * bevy::camera::Exposure { ev100: ev }.exposure() / std::f32::consts::PI;
        gas.sun = (-Vec3::from(crate::look::sun_dir_at(e, a))).extend(key);
        gas.sky = Vec3::from(fill).extend(sigma);
        gas.key_rgb = Vec3::from(rgb).extend(cloud);
        s
    }
}

#[test]
fn golden_key_and_exposure_match_camera() {
    let mut gas = crate::gas::GasParams::default();
    let scene = Mood::Golden.apply(crate::look::scene(), &mut gas);
    let scale = scene.sun_lux * 2.0_f32.powf(-scene.ev100) / (1.2 * std::f32::consts::PI);
    assert!((gas.sun.w / scale - 1.0).abs() < 0.002);
    assert!((gas.sun.y - 0.35227).abs() < 0.001);
    assert!((gas.sun.truncate().length() - 1.0).abs() < 1e-5);
}
