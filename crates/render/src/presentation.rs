//! Bevy adapter for the established `look` palette and camera effects.
//! Voxel ray passes can participate by publishing depth and normal prepasses.
use crate::{look, occlusion::Occlusion};
use bevy::anti_alias::{contrast_adaptive_sharpening::ContrastAdaptiveSharpening, smaa::Smaa};
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::camera::{CameraMainTextureUsages, Exposure};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::{Atmosphere, AtmosphereEnvironmentMapLight, CascadeShadowConfigBuilder, SunDisk};
use bevy::math::cubic_splines::LinearSpline;
use bevy::pbr::{
    AtmosphereSettings, ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel,
};
use bevy::post_process::auto_exposure::{AutoExposure, AutoExposureCompensationCurve};
use bevy::post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter};
use bevy::post_process::dof::{DepthOfField, DepthOfFieldMode};
use bevy::post_process::effect_stack::Vignette;
use bevy::prelude::*;
use bevy::render::render_resource::TextureUsages;
use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};

/// Bounded tactical auto-exposure configuration (`mood_ev100 + [-0.65, +0.75] EV`)
/// with asymmetric eye adaptation (`speed_brighten > speed_darken`).
///
/// Bevy's `AutoExposure` meters already-exposed linear HDR (`log2(luminance)`),
/// adding `compensation - avg_log2_lum` onto `ColorGrading::global.exposure`.
/// Centering the metering range around `REF_LOG2_LUMINANCE = log2(0.18)` keeps
/// calibrated middle-grey scenes at `0.0` EV shift while bounding dynamic shifts
/// strictly inside `[EV_MIN_OFFSET, EV_MAX_OFFSET] = [-0.65, +0.75]` EV.
///
/// Disabled by default so deterministic golden captures and calibrated viewers
/// stay bit-stable unless explicitly opted in.
#[derive(Component, Clone, Debug)]
pub struct TacticalAutoExposure {
    pub enabled: bool,
    pub base_ev100: f32,
    pub ev_min_offset: f32,
    pub ev_max_offset: f32,
    pub speed_brighten: f32,
    pub speed_darken: f32,
    pub filter: std::ops::RangeInclusive<f32>,
    cached_curve: Option<Handle<AutoExposureCompensationCurve>>,
    cached_curve_key: Option<(u32, u32)>,
}

impl PartialEq for TacticalAutoExposure {
    fn eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.base_ev100 == other.base_ev100
            && self.ev_min_offset == other.ev_min_offset
            && self.ev_max_offset == other.ev_max_offset
            && self.speed_brighten == other.speed_brighten
            && self.speed_darken == other.speed_darken
            && self.filter == other.filter
    }
}

impl TacticalAutoExposure {
    pub const EV_MIN_OFFSET: f32 = -0.65;
    pub const EV_MAX_OFFSET: f32 = 0.75;
    /// `0.18_f32.log2()`: neutral middle-grey anchor in exposed linear HDR.
    pub const REF_LOG2_LUMINANCE: f32 = -2.473_931_2;
    pub const SPEED_BRIGHTEN: f32 = 2.8;
    pub const SPEED_DARKEN: f32 = 0.9;

    pub fn for_ev100(base_ev100: f32) -> Self {
        Self {
            enabled: false,
            base_ev100,
            ev_min_offset: Self::EV_MIN_OFFSET,
            ev_max_offset: Self::EV_MAX_OFFSET,
            speed_brighten: Self::SPEED_BRIGHTEN,
            speed_darken: Self::SPEED_DARKEN,
            filter: 0.15..=0.88,
            cached_curve: None,
            cached_curve_key: None,
        }
    }

    pub fn set_base_ev100(&mut self, base_ev100: f32) {
        self.base_ev100 = base_ev100;
    }

    /// Physical EV100 envelope (`mood_ev100 + [-0.65, +0.75] EV`).
    pub fn ev100_range(&self) -> std::ops::RangeInclusive<f32> {
        (self.base_ev100 + self.ev_min_offset)..=(self.base_ev100 + self.ev_max_offset)
    }

    /// Active exposed linear `log2(luminance)` envelope around `0.18` middle grey.
    pub fn log2_luminance_range(&self) -> std::ops::RangeInclusive<f32> {
        (Self::REF_LOG2_LUMINANCE + self.ev_min_offset)
            ..=(Self::REF_LOG2_LUMINANCE + self.ev_max_offset)
    }

    /// Histogram metering range passed to Bevy's `AutoExposure`.
    /// Always includes `0.0` so Bevy's `prepare_buffers` initializes GPU exposure
    /// state to `0.0f32.clamp(min_log_lum, max_log_lum) == 0.0` EV (avoiding a
    /// `-1.724` EV dark flash on enable), while the piecewise-linear compensation
    /// curve clamps the EV shift strictly to `[-ev_max_offset, -ev_min_offset]`.
    pub fn bevy_metering_range(&self) -> std::ops::RangeInclusive<f32> {
        let active = self.log2_luminance_range();
        active.start().min(0.0)..=active.end().max(0.0)
    }

    /// CPU mirror of Bevy's `auto_exposure.wgsl` target exposure shift (in EV) for a
    /// uniform exposed-linear scene luminance.
    pub fn exposure_shift_for_luminance(&self, linear_luma: f32) -> f32 {
        let range = self.log2_luminance_range();
        let avg_log2 = linear_luma
            .max(1e-6)
            .log2()
            .clamp(*range.start(), *range.end());
        Self::REF_LOG2_LUMINANCE - avg_log2
    }

    fn build_compensation_curve(&self) -> Option<AutoExposureCompensationCurve> {
        let active = self.log2_luminance_range();
        let lo = *active.start();
        let hi = *active.end();
        let range = self.bevy_metering_range();
        let range_lo = *range.start();
        let range_hi = *range.end();
        let mut pts = Vec::with_capacity(4);
        if range_lo < lo - 1e-5 {
            pts.push(Vec2::new(range_lo, range_lo - self.ev_min_offset));
        }
        pts.push(Vec2::new(lo, Self::REF_LOG2_LUMINANCE));
        pts.push(Vec2::new(hi, Self::REF_LOG2_LUMINANCE));
        if range_hi > hi + 1e-5 {
            pts.push(Vec2::new(range_hi, range_hi - self.ev_max_offset));
        }
        AutoExposureCompensationCurve::from_curve(LinearSpline::new(pts)).ok()
    }

    fn build_auto_exposure(&self, compensation_curve: Handle<AutoExposureCompensationCurve>) -> AutoExposure {
        AutoExposure {
            range: self.bevy_metering_range(),
            filter: self.filter.clone(),
            speed_brighten: self.speed_brighten,
            speed_darken: self.speed_darken,
            exponential_transition_distance: 0.6,
            compensation_curve,
            ..default()
        }
    }

    /// Build the Bevy `AutoExposure` component with a clamped compensation curve
    /// so calibrated `0.18` scenes produce `0.0` EV shift and GPU initial state starts at `0.0` EV.
    pub fn to_bevy_auto_exposure(
        &self,
        curves: &mut Assets<AutoExposureCompensationCurve>,
    ) -> AutoExposure {
        let compensation_curve = self
            .build_compensation_curve()
            .map(|curve| curves.add(curve))
            .unwrap_or_default();
        self.build_auto_exposure(compensation_curve)
    }

    /// Cached variant used by `sync_tactical_auto_exposure`: allocates at most one
    /// `AutoExposureCompensationCurve` asset per camera and updates it in place.
    pub fn to_bevy_auto_exposure_cached(
        &mut self,
        curves: &mut Assets<AutoExposureCompensationCurve>,
    ) -> AutoExposure {
        let key = (self.ev_min_offset.to_bits(), self.ev_max_offset.to_bits());
        let handle = if let Some(existing) = self.cached_curve.clone() {
            let needs_rebuild =
                self.cached_curve_key != Some(key) || curves.get(&existing).is_none();
            if needs_rebuild {
                let mut pending = self.build_compensation_curve();
                let updated = {
                    if let Some(mut slot) = curves.get_mut(&existing) {
                        if let Some(curve) = pending.take() {
                            *slot = curve;
                        }
                        true
                    } else {
                        false
                    }
                };
                if updated {
                    self.cached_curve_key = Some(key);
                    existing
                } else if let Some(curve) = pending {
                    let next = curves.add(curve);
                    self.cached_curve = Some(next.clone());
                    self.cached_curve_key = Some(key);
                    next
                } else {
                    existing
                }
            } else {
                existing
            }
        } else {
            let next = self
                .build_compensation_curve()
                .map(|curve| curves.add(curve))
                .unwrap_or_default();
            self.cached_curve = Some(next.clone());
            self.cached_curve_key = Some(key);
            next
        };
        self.build_auto_exposure(handle)
    }
}

/// Synchronize Bevy's `AutoExposure` component from `TacticalAutoExposure` when enabled.
pub fn sync_tactical_auto_exposure(
    mut commands: Commands,
    mut curves: Option<ResMut<Assets<AutoExposureCompensationCurve>>>,
    mut cameras: Query<
        (Entity, &mut TacticalAutoExposure, Option<&mut AutoExposure>),
        Changed<TacticalAutoExposure>,
    >,
) {
    for (entity, mut cfg, existing) in &mut cameras {
        if !cfg.enabled {
            if existing.is_some() {
                commands.entity(entity).remove::<AutoExposure>();
            }
            continue;
        }
        let Some(curves) = curves.as_deref_mut() else {
            continue;
        };
        let next = cfg
            .bypass_change_detection()
            .to_bevy_auto_exposure_cached(curves);
        if let Some(mut ae) = existing {
            *ae = next;
        } else {
            commands.entity(entity).insert(next);
        }
    }
}

fn rgb(c: [f32; 3]) -> Color {
    Color::srgb(c[0], c[1], c[2])
}
fn section(s: look::Section) -> ColorGradingSection {
    ColorGradingSection {
        saturation: s.saturation,
        contrast: s.contrast,
        gamma: s.gamma,
        gain: s.gain,
        lift: s.lift,
    }
}
/// Перевод набора `look` в компонент Bevy.
///
/// Публичный, потому что стенды строят свой грейд поверх общей камеры:
/// без него они собирали компонент литералом и молча теряли поля, которых
/// в литерале не оказалось (ADR-268).
pub fn grading(g: look::Grade) -> ColorGrading {
    ColorGrading {
        global: ColorGradingGlobal {
            exposure: g.exposure,
            temperature: g.temperature,
            tint: g.tint,
            hue: 0.0,
            post_saturation: g.post_saturation,
            midtones_range: g.midtones_range.0..g.midtones_range.1,
        },
        shadows: section(g.shadows),
        midtones: section(g.midtones),
        highlights: section(g.highlights),
    }
}
pub fn tonemapping(t: look::Tonemap) -> Tonemapping {
    match t {
        look::Tonemap::Aces => Tonemapping::AcesFitted,
        look::Tonemap::AgX => Tonemapping::AgX,
        look::Tonemap::Tony => Tonemapping::TonyMcMapface,
        look::Tonemap::Filmic => Tonemapping::BlenderFilmic,
    }
}

pub fn camera(commands: &mut Commands, entity: Entity, focus: f32) {
    let sc = look::scene();
    let g = sc.grade;
    let v = sc.vignette;
    let o = sc.occlusion;
    let tone = tonemapping(sc.tonemap);
    commands.entity(entity).insert((
        tone,
        Exposure { ev100: sc.ev100 },
        TacticalAutoExposure::for_ev100(sc.ev100),
        CameraMainTextureUsages::default().with(TextureUsages::COPY_DST),
        grading(g),
        Bloom {
            intensity: sc.bloom,
            low_frequency_boost: 0.24,
            low_frequency_boost_curvature: 0.65,
            prefilter: BloomPrefilter {
                threshold: if sc.tonemap == look::Tonemap::AgX { 1.75 } else { 1.80 },
                threshold_softness: 0.10,
            },
            composite_mode: BloomCompositeMode::EnergyConserving,
            ..Bloom::NATURAL
        },
        DepthPrepass,
        NormalPrepass,
        Occlusion {
            radius: o.radius,
            strength: o.strength,
            bias: o.bias,
            power: o.power,
        },
        Vignette {
            intensity: v.intensity,
            radius: v.radius,
            smoothness: v.smoothness,
            roundness: v.roundness,
            color: rgb(v.srgb),
            ..default()
        },
        AtmosphereSettings {
            aerial_view_lut_max_distance: sc.haze_range_m,
            ..default()
        },
        AtmosphereEnvironmentMapLight {
            intensity: sc.sky_ibl,
            size: UVec2::splat(sc.sky_ibl_size),
            ..default()
        },
    ));
    // play also uses this adapter, without GasPlugin. Initialize its
    // perspective camera once, and let blast track later pilot transitions.
    if sc.ssao && !o.on() {
        commands.entity(entity).queue(move |mut camera: EntityWorldMut| {
            if matches!(camera.get::<Projection>(), Some(Projection::Perspective(_))) {
                camera.insert(perspective_ssao(sc.ssao_thickness));
            }
        });
    }
    if sc.smaa {
        commands.entity(entity).insert((Smaa::default(), ContrastAdaptiveSharpening {
            enabled: true,
            sharpening_strength: 0.10,
            denoise: true,
        }));
    }
    if sc.dof_f_stops > 0.0 {
        commands.entity(entity).insert(DepthOfField {
            mode: DepthOfFieldMode::Gaussian,
            focal_distance: focus,
            aperture_f_stops: sc.dof_f_stops,
            max_depth: 1000.0,
            ..default()
        });
    }
}
pub fn daylight(commands: &mut Commands, mediums: &mut Assets<ScatteringMedium>, ground: f32) {
    daylight_scaled(
        commands,
        mediums,
        ground,
        look::scene().haze_metres_per_voxel,
        1280.0,
    );
}

/// The game uses physical metres; compact showcase scenes keep their art scale.
pub fn daylight_scaled(
    commands: &mut Commands,
    mediums: &mut Assets<ScatteringMedium>,
    ground: f32,
    metres: f32,
    shadow_range: f32,
) {
    let sc = look::scene();
    let k = 1.0 / metres;
    let mut earth = Atmosphere::earth(mediums.add(ScatteringMedium::earth(256, 256)));
    // Sunlit-earth bounce albedo lifts the lower IBL hemisphere so dark metallic hulls,
    // tracks, wheel wells, and shadowed facades keep crisp form instead of crushing to black.
    earth.ground_albedo = Vec3::new(0.22, 0.20, 0.17);
    let atmo = commands.spawn(earth).id();
    commands.entity(atmo).insert(GlobalTransform::from(
        Transform::from_scale(Vec3::splat(k)).with_translation(Vec3::new(
            0.0,
            ground - 6_360_000.0 * k,
            0.0,
        )),
    ));
    commands.spawn((
        DirectionalLight {
            color: rgb(sc.sun_srgb),
            illuminance: sc.sun_lux,
            shadow_maps_enabled: true,
            shadow_depth_bias: 0.04,
            shadow_normal_bias: 0.9,
            ..default()
        },
        SunDisk {
            angular_size: sc.sun_disk_size,
            intensity: sc.sun_disk_intensity,
        },
        Transform::default().looking_to(Vec3::from(look::sun_dir()), Vec3::Y),
        CascadeShadowConfigBuilder {
            num_cascades: 4,
            minimum_distance: 1.0,
            first_cascade_far_bound: 100.0,
            maximum_distance: shadow_range,
            overlap_proportion: 0.2,
        }
        .build(),
    ));
}

fn perspective_ssao(thickness: f32) -> ScreenSpaceAmbientOcclusion {
    ScreenSpaceAmbientOcclusion {
        quality_level: ScreenSpaceAmbientOcclusionQualityLevel::High,
        constant_object_thickness: thickness,
    }
}

// Run after the final camera override. The gas and contact passes own their
// prepasses independently of the perspective-only Bevy SSAO component.
pub(crate) fn sync_ssao(
    mut commands: Commands,
    cameras: Query<(Entity, &Projection, Has<ScreenSpaceAmbientOcclusion>, Option<&Occlusion>), With<crate::gas::GasCamera>>,
) {
    let sc = look::scene();
    for (entity, projection, active, contact) in &cameras {
        let custom = contact.is_some_and(|o| o.radius > 0.0 && o.strength > 0.0);
        let enabled = sc.ssao && !custom && matches!(projection, Projection::Perspective(_));
        if enabled && !active {
            commands.entity(entity).insert(perspective_ssao(sc.ssao_thickness));
        } else if active && !enabled {
            commands.entity(entity).remove::<ScreenSpaceAmbientOcclusion>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aerial_table_reproduces_optical_length_and_has_no_jumps_at_slice_boundaries() {
        let map = include_str!("../../../patches/bevy_pbr/src/atmosphere/aerial_view_lut.wgsl");
        let read = include_str!("../../../patches/bevy_pbr/src/atmosphere/functions.wgsl");
        let sky = include_str!("../../../patches/bevy_pbr/src/atmosphere/render_sky.wgsl");
        for shader in [map, sky] {
            assert!(shader.contains("get_aerial_origin("));
        }
        assert!(map.contains("unit_length * (2.*k + 1.)"));
        assert!(map.contains("log(max(total_inscattering"));
        let host = include_str!("../../../patches/bevy_pbr/src/atmosphere/resources.rs");
        assert!(host.contains("aerial_size.depth_or_array_layers *= 2;"));
        assert!(map.contains("total_depth += sample_optical_depth;"));
        assert!(map.contains("slice_i + settings.aerial_view_lut_size.z"));
        assert!(read.contains("let radiance = exp(sample.rgb) * ramp;"));
        assert!(read.contains("exp(-tau.rgb * ramp)"));
        assert!(read.contains("let tz = n + min("));
        assert!(read.contains("if depth < 2.*n"));
        assert!(sky.contains("transmittance = column.transmittance;"));
        assert!(read.contains("min(delta.z, 0.0)"));
        assert!(!read.contains("length(p_atmo - cam_atmo)"));

        // Analytic homogeneous column, unit scattering source per metre.
        // Match the table's midpoint quadrature and the hardware LOD 0
        // interpolation of log cumulative radiance, excluding f16 rounding.
        const N: usize = 32;
        let range = 24_000.0f64;
        let unit = range / (N * N) as f64;
        for extinction in [5e-6f64, 18e-6, 52e-6, 110e-6, 240e-6] {
            let exact = |d: f64| -(-d * extinction).exp_m1() / extinction;
            let mut rows = [0.0f64; N];
            let mut radiance = 0.;
            let mut transmission = 1.;
            for (i, s) in rows.iter_mut().enumerate() {
                let step = unit * ((2 * i + 1) as f64) / 10.;
                let tau = step * extinction;
                let integral = if tau < 0.005 {
                    step * (1. - tau * (0.5 - tau / 6.))
                } else {
                    exact(step)
                };
                for _ in 0..10 {
                    radiance += transmission * integral;
                    transmission *= (-tau).exp();
                }
                let boundary = ((i + 1) * (i + 1)) as f64;
                assert!((radiance / exact(unit * boundary) - 1.).abs() < 1e-8);
                *s = radiance.ln();
            }
            let sample = |d: f64| {
                let x = d.clamp(0., range) / unit;
                let k = (x.sqrt().floor() as usize).max(1);
                let f = ((x.sqrt() / k as f64).max(1.).log2() / (1. + 1. / k as f64).log2())
                    .clamp(0., 1.);
                (rows[k - 1] + f * (rows[k.min(N - 1)] - rows[k - 1])).exp() * x.min(1.)
            };
            assert_eq!(sample(0.), 0.);
            let mut previous = 0.;
            for i in 1..=24000 {
                let d = i as f64;
                let y = sample(d);
                assert!(y > previous && (y / exact(d) - 1.).abs() < 0.003);
                previous = y;
            }
            for i in 1..=N {
                let d = unit * (i * i) as f64;
                assert!((sample(d + 0.0001) - sample(d - 0.0001)).abs() < 0.001);
            }
            assert_eq!(sample(range), sample(10. * range));
        }
    }

    #[test]
    fn aerial_rgb_optical_depth_is_monotone_and_never_blends_the_two_volumes() {
        // Approximate storage in binary16, including subnormal spacing. The
        // attenuation oracle is analytic for both constant and exponential density.
        fn rounded(x: f64) -> f64 {
            let quantum = 2.0_f64.powf((x.log2().floor() - 10.).max(-24.));
            (x / quantum).round() * quantum
        }
        let unit = 24_000.0 / (32.0 * 32.0);
        for (sigma, decay) in [
            (5e-6_f64, 0.0_f64),
            (18e-6, 0.),
            (52e-6, 0.),
            (110e-6, 0.),
            (240e-6, 0.),
            (52e-6, 1. / 1200.),
            (52e-6, 1. / 8000.),
            (52e-6, -0.06 / 1200.),
        ] {
            let mut rows = [0.; 32];
            let mut tau = 0.;
            for (i, row) in rows.iter_mut().enumerate() {
                let step = (2 * i + 1) as f64 * unit / 10.;
                for j in 0..10 {
                    let t = (i * i) as f64 * unit + step * (0.5 + j as f64);
                    tau += sigma * step * (-decay * t).exp();
                }
                *row = rounded(tau);
            }
            let mut prev = 1.;
            for d in 0..=24_000 {
                let d = d as f64;
                let x = d / unit;
                let k = (x.sqrt().floor() as usize).max(1);
                let f = ((x - (k * k) as f64) / (2 * k + 1) as f64).clamp(0., 1.);
                let z = 32. + (k as f64 - 0.5 + f).min(31.5);
                assert!((32.5..=63.5).contains(&z));
                let depth = rows[k - 1] + f * (rows[k.min(31)] - rows[k - 1]);
                let transmission = (-depth * x.min(1.)).exp();
                let exact = if decay == 0. {
                    sigma * d
                } else {
                    sigma * -(-decay * d).exp_m1() / decay
                };
                assert!(transmission <= prev);
                assert!((transmission - (-exact).exp()).abs() < 0.0004);
                prev = transmission;
            }
        }
    }

    #[test]
    fn pilot_round_trip_keeps_contact_and_prepasses() {
        let mut app = App::new();
        app.add_systems(Update, sync_ssao);
        let id = app.world_mut().spawn(crate::gas::GasCamera).id();
        camera(&mut app.world_mut().commands(), id, 100.0);
        app.world_mut().flush();
        for pilot in [false, true, false] {
            let projection = if pilot {
                Projection::Perspective(default())
            } else {
                Projection::Orthographic(OrthographicProjection::default_3d())
            };
            app.world_mut().entity_mut(id).insert(projection);
            app.update();
            let e = app.world().entity(id);
            assert_eq!(e.contains::<ScreenSpaceAmbientOcclusion>(), pilot && look::scene().ssao && !look::scene().occlusion.on());
            assert!(e.contains::<DepthPrepass>() && e.contains::<NormalPrepass>() && e.contains::<Occlusion>());
            assert_eq!(e.contains::<Smaa>(), look::scene().smaa);
            assert_eq!(e.contains::<ContrastAdaptiveSharpening>(), look::scene().smaa);
            let bloom = e.get::<Bloom>().unwrap();
            assert!(matches!(bloom.composite_mode, BloomCompositeMode::EnergyConserving));
            assert!(bloom.prefilter.threshold * (1.0 - bloom.prefilter.threshold_softness) > 1.55);
            if let Some(cas) = e.get::<ContrastAdaptiveSharpening>() {
                assert!(cas.denoise);
                assert!(cas.sharpening_strength <= 0.12);
            }
        }
    }

    #[test]
    fn daylight_atmosphere_lifts_ground_albedo_above_black_crush() {
        let mut world = World::new();
        world.init_resource::<Assets<ScatteringMedium>>();
        world.resource_scope(|world, mut mediums: Mut<Assets<ScatteringMedium>>| {
            let mut cmds = world.commands();
            daylight_scaled(&mut cmds, &mut mediums, 0.0, 1.0, 1280.0);
        });
        world.flush();
        let mut q = world.query::<&Atmosphere>();
        let atmo = q.single(&world).expect("Atmosphere spawned");
        assert!(
            (atmo.ground_albedo - Vec3::new(0.22, 0.20, 0.17)).length() < 1e-5,
            "unexpected ground_albedo: {:?}",
            atmo.ground_albedo
        );
    }

    #[test]
    fn tactical_auto_exposure_bounds_ev_shifts_and_anchors_middle_grey() {
        let mut cfg = TacticalAutoExposure::for_ev100(13.0);
        assert!(!cfg.enabled, "gated off by default for golden calibration stability");
        assert_eq!(cfg.ev100_range(), 12.35..=13.75);
        assert!(cfg.speed_brighten > cfg.speed_darken);

        // Calibrated 0.18 middle-grey scene -> 0.0 EV shift.
        assert!(cfg.exposure_shift_for_luminance(0.18).abs() < 1e-4);
        // Pitch dark scene -> clamped strictly to +0.65 EV brightening (EV100 >= mood - 0.65).
        assert!((cfg.exposure_shift_for_luminance(0.001) - 0.65).abs() < 1e-4);
        // Blinding explosion flash -> clamped strictly to -0.75 EV darkening (EV100 <= mood + 0.75).
        assert!((cfg.exposure_shift_for_luminance(12.0) - (-0.75)).abs() < 1e-4);

        // Enabling sync inserts Bevy AutoExposure; disabling removes it cleanly.
        let mut app = App::new();
        app.init_resource::<Assets<AutoExposureCompensationCurve>>();
        app.add_systems(Update, sync_tactical_auto_exposure);
        cfg.enabled = true;
        let cam = app.world_mut().spawn(cfg).id();
        app.update();
        let ae = app
            .world()
            .get::<AutoExposure>(cam)
            .expect("AutoExposure inserted when TacticalAutoExposure enabled");
        assert_eq!(ae.speed_brighten, TacticalAutoExposure::SPEED_BRIGHTEN);
        assert_eq!(ae.speed_darken, TacticalAutoExposure::SPEED_DARKEN);
        assert!((*ae.range.start() - (TacticalAutoExposure::REF_LOG2_LUMINANCE - 0.65)).abs() < 1e-5);
        assert_eq!(*ae.range.end(), 0.0);
        // Bevy's `prepare_buffers` initializes GPU exposure state to `0.0.clamp(min, max)`.
        assert_eq!(
            0.0_f32.clamp(*ae.range.start(), *ae.range.end()),
            0.0,
            "metering range must include 0.0 so Bevy auto_exposure starts at 0.0 EV without a dark flash"
        );
        let initial_handle = ae.compensation_curve.clone();
        let initial_curve_count = app
            .world()
            .resource::<Assets<AutoExposureCompensationCurve>>()
            .len();
        assert_eq!(initial_curve_count, 1);

        // Mood changes update base_ev100 without leaking new compensation curve assets.
        for ev in [12.5_f32, 11.4, 13.8, 12.1, 13.0] {
            app.world_mut()
                .get_mut::<TacticalAutoExposure>(cam)
                .unwrap()
                .set_base_ev100(ev);
            app.update();
            let cur_ae = app.world().get::<AutoExposure>(cam).unwrap();
            assert_eq!(cur_ae.compensation_curve, initial_handle);
            assert_eq!(
                app.world()
                    .resource::<Assets<AutoExposureCompensationCurve>>()
                    .len(),
                initial_curve_count,
                "mood changes must reuse the cached AutoExposureCompensationCurve handle"
            );
        }

        // Updating offset bounds mutates the cached curve asset in place (zero leak).
        {
            let mut t = app.world_mut().get_mut::<TacticalAutoExposure>(cam).unwrap();
            t.ev_min_offset = -0.50;
            t.ev_max_offset = 0.60;
        }
        app.update();
        assert_eq!(
            app.world().get::<AutoExposure>(cam).unwrap().compensation_curve,
            initial_handle
        );
        assert_eq!(
            app.world()
                .resource::<Assets<AutoExposureCompensationCurve>>()
                .len(),
            initial_curve_count
        );

        app.world_mut()
            .get_mut::<TacticalAutoExposure>(cam)
            .unwrap()
            .enabled = false;
        app.update();
        assert!(
            app.world().get::<AutoExposure>(cam).is_none(),
            "AutoExposure removed when TacticalAutoExposure disabled"
        );
        assert_eq!(tonemapping(look::Tonemap::AgX), Tonemapping::AgX);
        assert_eq!(tonemapping(look::Tonemap::Aces), Tonemapping::AcesFitted);
    }
}
