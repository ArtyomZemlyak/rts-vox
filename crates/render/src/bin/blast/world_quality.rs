//! Publish camera-independent rendering choices before extraction, including paused F3.
use super::*;
use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{AtmosphereEnvironmentMapLight, SunDisk};
use bevy::post_process::bloom::Bloom;
use bevy::post_process::effect_stack::Vignette;
use bevy::render::view::ColorGrading;
use render::ground_survey::{GroundSurvey, MAX_BYTES};
use render::world_light::Mood;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

const AUTO_SURVEY_CACHE_CAP: usize = 2;
type SurveyCacheKey = ([u32; 2], u64, bool);

#[derive(Resource, Default)]
pub(super) struct SurveyOverride(Option<Arc<GroundSurvey>>);

impl SurveyOverride {
    /// Only the command line may name an external file. Reject the wrong
    /// scene before paying for simulation initialization or a native window.
    pub(super) fn load(path: Option<&str>, layout: Option<&RangeLayout>) -> Result<Self, String> {
        use std::io::Read;
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let map = layout.ok_or("--ground-survey requires a map")?;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{path}: {e}"))?;
        let pack = GroundSurvey::decode(bytes.into())?;
        pack.validate_for(map)?;
        eprintln!(
            "Loaded ground survey {:016x} {:?} from {path}",
            pack.key,
            pack.grid()
        );
        Ok(Self(Some(Arc::new(pack))))
    }
}

pub(super) fn built_in() -> &'static Arc<GroundSurvey> {
    static PACK: OnceLock<Arc<GroundSurvey>> = OnceLock::new();
    PACK.get_or_init(|| {
        let bytes = include_bytes!("../../../../../data/asset-studio/world/range-ground.bin");
        Arc::new(GroundSurvey::decode(bytes.as_slice().into()).expect("built-in ground survey"))
    })
}

fn select_survey(map: &RangeLayout, custom: Option<&SurveyOverride>) -> Option<Arc<GroundSurvey>> {
    // Re-check at a scene change, including workshop edits and restored saves.
    let horizontal = [map.size[0], map.size[2]];
    if horizontal.iter().any(|&v| {
        !(128..=16384).contains(&v) || v % modding::ground_survey::PITCH != 0
    }) {
        return None;
    }
    let key = modding::ground_survey::terrain_key(map);
    let explicit = custom.and_then(|cfg| cfg.0.as_ref());
    let builtin = built_in();
    if let Some(found) = explicit
        .into_iter()
        .chain([builtin])
        .find(|pack| pack.size == horizontal && pack.key == key)
    {
        return Some(Arc::clone(found));
    }

    static CACHE: OnceLock<Mutex<VecDeque<(SurveyCacheKey, Arc<GroundSurvey>)>>> = OnceLock::new();
    let active_pg_suns = world_bindings::proving_ground(map);
    let cache_key = (horizontal, key, active_pg_suns);
    let cache = CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(AUTO_SURVEY_CACHE_CAP)));
    if let Ok(mut guard) = cache.lock() {
        if let Some(pos) = guard.iter().position(|(k, _)| *k == cache_key) {
            let entry = guard.remove(pos).unwrap();
            let hit = Arc::clone(&entry.1);
            guard.push_front(entry);
            return Some(hit);
        }
    }
    let suns = if active_pg_suns {
        render::auto_survey::RANGE_SUNS
    } else {
        render::auto_survey::STOCK_SUNS
    };
    let synthesized = Arc::new(render::auto_survey::landscape_with_suns(map, suns).ok()?);
    if let Ok(mut guard) = cache.lock() {
        if let Some(pos) = guard.iter().position(|(k, _)| *k == cache_key) {
            let entry = guard.remove(pos).unwrap();
            let hit = Arc::clone(&entry.1);
            guard.push_front(entry);
            return Some(hit);
        }
        if guard.len() >= AUTO_SURVEY_CACHE_CAP {
            guard.pop_back();
        }
        guard.push_front((cache_key, Arc::clone(&synthesized)));
    }
    Some(synthesized)
}

/// select_survey already validated the full layout key and dimensions at
/// scene entry. Reuse them here. A block prefix, sun pair or apron can
/// survive a height edit and cannot identify a fixed placement.
pub(super) fn reference_terrain(pack: &GroundSurvey) -> bool {
    let original = built_in();
    pack.size == original.size && pack.key == original.key
}

fn surface_quality(modern: bool, visible: bool, pack: Option<&GroundSurvey>) -> f32 {
    use render::gas::GasParams;
    if !modern {
        return GasParams::SURFACE_LEGACY;
    }
    match pack.filter(|_| visible) {
        Some(pack) if reference_terrain(pack) => GasParams::SURFACE_REFERENCE,
        Some(pack) if pack.layers() >= render::ground_survey::SCREE_LAYERS => GasParams::SURFACE_LANDSCAPE,
        _ => GasParams::SURFACE_STANDARD,
    }
}

fn survey_uniforms(pack: &GroundSurvey, sun: Vec3) -> (Vec4, Vec4) {
    // Only use a mask near its captured direction. A change in azimuth matters
    // just as much as elevation. Fade out over the first degree of motion.
    let mut weights = pack.suns.map(|[el, az]| {
        let axis = -Vec3::from(look::sun_dir_at(el, az));
        ((sun.dot(axis) - 0.99985) / 0.00014).clamp(0.0, 1.0)
    });
    let gain = (weights[0] + weights[1]).max(1.0);
    weights.iter_mut().for_each(|v| *v /= gain);
    let [x, z] = pack.size.map(|v| 1.0 / v as f32);
    (
        Vec4::new(x, z, weights[0], weights[1]),
        Vec4::from_array(pack.apron),
    )
}

/// Apply local lighting on map entry and restore the stock mood on exit,
/// including for sessions started in the menu. Keeping the scene override
/// unchanged avoids leaking the range sun into other labs and previews.
pub fn sync_lighting(
    scene: Res<Scene>,
    mood: Res<Mood>,
    mut gas: ResMut<GasInput>,
    custom: Option<Res<SurveyOverride>>,
    mut last: Local<Option<(u64, Mood, bool)>>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), With<SunDisk>>,
    mut cameras: Query<
        (
            &mut Exposure,
            &mut AtmosphereEnvironmentMapLight,
            &mut ColorGrading,
            Option<&mut Tonemapping>,
            Option<&mut Bloom>,
            Option<&mut Vignette>,
            Option<&mut presentation::TacticalAutoExposure>,
        ),
        With<GasCamera>,
    >,
) {
    if last.is_some_and(|(generation, prev, _)| generation == scene.generation && prev == *mood) {
        return;
    }
    if last.is_none_or(|(generation, _, _)| generation != scene.generation) {
        gas.ground_survey = scene
            .sim
            .layout
            .as_ref()
            .and_then(|map| select_survey(map, custom.as_deref()));
    }
    let mood_changed = last.is_some_and(|(_, prev, _)| prev != *mood);
    let directions = gas.ground_survey.as_ref().map_or(render::auto_survey::STOCK_SUNS, |s| s.suns);
    let active = *mood != Mood::Legacy && directions != render::auto_survey::STOCK_SUNS;
    let was_active = last.is_some_and(|(_, _, enabled)| enabled);
    *last = Some((scene.generation, *mood, active));
    if !active && !was_active && !mood_changed {
        return;
    }
    if mood_changed {
        // Keep `look::scene()` aligned with the stock (non-PG) mood so transitions
        // out of `--look legacy` recover `haze_metres_per_voxel`, bloom, and vignette
        // without leaking Proving Ground sun angles into other scenes.
        if *mood == Mood::Legacy {
            look::override_scene(None);
        } else {
            let mut scratch = render::gas::GasParams::default();
            look::override_scene(Some(mood.for_site(look::scene(), &mut scratch, false)));
        }
    }
    let sc = mood.for_survey(look::scene(), &mut gas.params, directions);
    for (mut sun, mut pose) in &mut suns {
        sun.color = Color::srgb(sc.sun_srgb[0], sc.sun_srgb[1], sc.sun_srgb[2]);
        sun.illuminance = sc.sun_lux;
        pose.look_to(-gas.params.sun.truncate(), Vec3::Y);
    }
    for (mut exposure, mut sky, mut grade, tonemap, bloom, vignette, tactical_ae) in &mut cameras {
        exposure.ev100 = sc.ev100;
        sky.intensity = sc.sky_ibl;
        *grade = presentation::grading(sc.grade);
        if let Some(mut tonemap) = tonemap {
            let desired = presentation::tonemapping(sc.tonemap);
            if *tonemap != desired {
                *tonemap = desired;
            }
        }
        if let Some(mut ae) = tactical_ae {
            ae.set_base_ev100(sc.ev100);
            if *mood == Mood::Legacy {
                ae.enabled = false;
            }
        }
        if let Some(mut bloom) = bloom {
            bloom.intensity = sc.bloom;
            bloom.prefilter.threshold = if sc.tonemap == look::Tonemap::AgX {
                1.75
            } else {
                1.80
            };
        }
        if let Some(mut vignette) = vignette {
            vignette.intensity = sc.vignette.intensity;
            vignette.radius = sc.vignette.radius;
            vignette.smoothness = sc.vignette.smoothness;
            vignette.roundness = sc.vignette.roundness;
            vignette.color = Color::srgb(
                sc.vignette.srgb[0],
                sc.vignette.srgb[1],
                sc.vignette.srgb[2],
            );
        }
    }
}

pub fn publish(scene: Res<Scene>, mood: Res<Mood>, mut gas: ResMut<GasInput>) {
    let gas = &mut *gas;
    let p = &mut gas.params;
    let modern = *mood != Mood::Legacy;
    // Decouple F3 unit model mode (`PolygonModels`) from world rendering so
    // switching units to Classic voxels keeps 3D WKM3 props, PBR terrain,
    // optical water, village/combat lights, and heat-haze intact (`NEW-P1-06`).
    p.world_quality.x = if modern && p.look.y == 0.0 && p.section.truncate().length_squared() < 0.5
    {
        1.0
    } else {
        0.0
    };
    p.world_quality.y = water::water_sim_time(&scene);
    (p.survey_grid, p.survey_apron) = gas
        .ground_survey
        .as_ref()
        .filter(|_| p.world_quality.x > 0.5)
        .map_or((Vec4::ZERO, Vec4::ZERO), |pack| {
            survey_uniforms(pack, p.sun.truncate())
        });
    p.world_quality.z = surface_quality(modern, p.world_quality.x > 0.5, gas.ground_survey.as_deref());
    if gas.terrain_valid {
        let world = &scene.sim.world;
        let surveyed = gas.ground_survey.as_ref().is_some_and(|s| s.size == [world.nx, world.nz]);
        // The compact range may have no layout and therefore no survey.
        // Its RangeTerrain generator still supplies the original cap for
        // every column. Probe capability only for the unsurveyed fallback.
        let generated = !surveyed && modern && world.touched_chunks() != 0
            && world.soil_height(0, 0).is_some();
        gas.ground_history.sync(world, scene.generation, gas.window, surveyed || generated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `look::override_scene` is process-global; serialize the tests that change it.
    static LOOK_OVERRIDE: Mutex<()> = Mutex::new(());

    #[test]
    fn the_sun_direction_and_terrain_decide_whether_to_use_baked_shadows() {
        let pack = built_in();
        for (index, [e, a]) in pack.suns.into_iter().enumerate() {
            let dir = |e, a| -Vec3::from(look::sun_dir_at(e, a));
            let (on, _) = survey_uniforms(pack, dir(e, a));
            assert!(on[2 + index] > 0.999);
            assert_eq!(on[3 - index], 0.0);
            let (rotated, _) = survey_uniforms(pack, dir(e, a + 1.0));
            assert_eq!(rotated.z + rotated.w, 0.0);
            let (overcast, _) = survey_uniforms(pack, dir(0.63, -2.12));
            assert_eq!(overcast.z + overcast.w, 0.0);
        }
        let mut map = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap();
        let first = select_survey(&map, None).unwrap();
        assert!(Arc::ptr_eq(&first, built_in()));
        map.units.clear();
        assert!(Arc::ptr_eq(&first, &select_survey(&map, None).unwrap()));
        // Mutating PG v2 terrain rejects `built_in()` and falls back to cached `auto_survey` with PG suns.
        map.heightfield.as_mut().unwrap().heights[0] += 1;
        let edited = select_survey(&map, None).unwrap();
        assert!(!Arc::ptr_eq(&first, &edited));
        assert_eq!(edited.suns, render::auto_survey::RANGE_SUNS);
        edited.validate_for(&map).unwrap();
        assert!(reference_terrain(&first));
        assert!(world_bindings::proving_ground(&map)); // Same blocks, different physical terrain.
        assert!(!reference_terrain(&edited));
        assert!(Arc::ptr_eq(&edited, &select_survey(&map, None).unwrap()));

        // Non-PG battle maps (e.g. Alpine Pass) synthesize a cached 14-layer survey with stock suns.
        let mut alpine = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-alpine-pass.ron"
        ))
        .unwrap();
        let alpine_survey = select_survey(&alpine, None).unwrap();
        assert_eq!(alpine_survey.suns, render::auto_survey::STOCK_SUNS);
        alpine_survey.validate_for(&alpine).unwrap();
        assert!(alpine_survey.exterior.is_some());
        assert_eq!(surface_quality(true, true, Some(&alpine_survey)), render::gas::GasParams::SURFACE_STANDARD);
        alpine.units.clear();
        assert!(Arc::ptr_eq(
            &alpine_survey,
            &select_survey(&alpine, None).unwrap()
        ));
    }

    #[test]
    fn a_sun_pair_and_apron_do_not_identify_a_layout() {
        use render::gas::GasParams;
        let source = built_in();
        use render::ground_survey::{HEADER, SCREE_LAYERS};
        let mut bytes = vec![0; HEADER + 8*8*4*SCREE_LAYERS as usize];
        bytes[..8].copy_from_slice(b"RTSVGS10");
        for (slot, n) in [128u32, 128, 16, SCREE_LAYERS].into_iter().enumerate() {
            bytes[8+slot*4..12+slot*4].copy_from_slice(&n.to_le_bytes());
        }
        bytes[32..40].copy_from_slice(&(source.key ^ 1).to_le_bytes());
        for (slot, n) in [64f32, 20., 15., 31.].into_iter().enumerate() {
            bytes[64+slot*4..68+slot*4].copy_from_slice(&n.to_le_bytes());
        }
        let sum = modding::ground_survey::checksum([&bytes[..40], &bytes[48..]]);
        bytes[40..48].copy_from_slice(&sum.to_le_bytes());
        let mut variant = GroundSurvey::decode(bytes.into()).unwrap();
        assert!(!reference_terrain(&variant));
        assert_eq!(surface_quality(true, true, Some(source)), GasParams::SURFACE_REFERENCE);
        assert_eq!(surface_quality(false, true, Some(source)), GasParams::SURFACE_LEGACY);
        assert_eq!(surface_quality(true, false, Some(source)), GasParams::SURFACE_STANDARD);
        assert_eq!(surface_quality(true, true, Some(&variant)), GasParams::SURFACE_LANDSCAPE);
        for pair in [render::auto_survey::RANGE_SUNS, render::auto_survey::STOCK_SUNS, [[0.32, 0.72], [0.24, -1.62]]] {
            variant.suns = pair;
            for (i, mood) in [Mood::Golden, Mood::Dusk].into_iter().enumerate() {
                let mut p = GasParams::default();
                let scene = mood.for_survey(look::scene(), &mut p, pair);
                assert_eq!([scene.sun_elevation, scene.sun_azimuth], pair[i]);
                let (weights, _) = survey_uniforms(&variant, p.sun.truncate());
                assert!(weights[2+i] > 0.999 && weights[3-i] == 0.0);
                assert!(p.sky_sh.iter().all(|v| v.is_finite()));
            }
        }
    }

    #[test]
    fn sync_lighting_updates_sun_and_exposure_on_non_proving_ground_maps() {
        let _guard = LOOK_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        let mut gas = GasInput::default();
        let initial = Mood::Golden.apply(look::scene(), &mut gas.params);
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-alpine-pass.ron"
        ))
        .unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let scene = Scene {
            sim,
            generation: 0,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        app.insert_resource(scene);
        app.insert_resource(Mood::Golden);
        app.insert_resource(gas);
        let sun_entity = app
            .world_mut()
            .spawn((
                DirectionalLight {
                    illuminance: initial.sun_lux,
                    ..default()
                },
                Transform::default(),
                SunDisk::default(),
            ))
            .id();
        let cam_entity = app
            .world_mut()
            .spawn((
                Exposure {
                    ev100: initial.ev100,
                },
                AtmosphereEnvironmentMapLight {
                    intensity: initial.sky_ibl,
                    ..default()
                },
                presentation::grading(initial.grade),
                presentation::TacticalAutoExposure::for_ev100(initial.ev100),
                GasCamera,
            ))
            .id();
        app.add_systems(Update, (sync_lighting, publish).chain());
        app.update();

        *app.world_mut().resource_mut::<Mood>() = Mood::Dusk;
        app.update();

        let mut expected_gas = render::gas::GasParams::default();
        let expected = Mood::Dusk.for_site(look::scene(), &mut expected_gas, false);
        let sun = app.world().get::<DirectionalLight>(sun_entity).unwrap();
        let exp = app.world().get::<Exposure>(cam_entity).unwrap();
        let sky = app
            .world()
            .get::<AtmosphereEnvironmentMapLight>(cam_entity)
            .unwrap();
        let grade = app.world().get::<ColorGrading>(cam_entity).unwrap();
        let tactical_ae = app
            .world()
            .get::<presentation::TacticalAutoExposure>(cam_entity)
            .unwrap();
        let actual_gas = app.world().resource::<GasInput>();
        assert!((sun.illuminance - expected.sun_lux).abs() < 1.0);
        assert!((exp.ev100 - expected.ev100).abs() < 1e-4);
        assert!((sky.intensity - expected.sky_ibl).abs() < 1e-4);
        assert_eq!(grade.shadows.contrast, 1.0, "non-PG maps must use unified zero-black AgX grade");
        assert_eq!(grade.shadows.gamma, grade.midtones.gamma);
        assert_eq!(grade.midtones.gamma, grade.highlights.gamma);
        assert!((tactical_ae.base_ev100 - expected.ev100).abs() < 1e-4);
        assert!(
            (*tactical_ae.ev100_range().start() - (expected.ev100 - 0.65)).abs() < 1e-4
                && (*tactical_ae.ev100_range().end() - (expected.ev100 + 0.75)).abs() < 1e-4
        );
        assert!(!tactical_ae.enabled);
        assert!((actual_gas.params.sun - expected_gas.sun).length() < 1e-4);
        assert!(actual_gas.ground_survey.is_some());
        assert_eq!(actual_gas.params.world_quality.z, 1.0);
        assert!(actual_gas.params.survey_grid.x > 0.0);
        assert!(actual_gas.params.survey_grid.w > 0.999);
        look::override_scene(None);
    }

    #[test]
    fn sync_lighting_updates_vignette_when_leaving_and_reentering_legacy_look() {
        let _guard = LOOK_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
        look::override_scene(None);
        let mut app = App::new();
        let mut gas = GasInput::default();
        let legacy_sc = Mood::Legacy.apply(look::scene(), &mut gas.params);
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-cover.ron"
        ))
        .unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let scene = Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        app.insert_resource(scene);
        app.insert_resource(Mood::Legacy);
        app.insert_resource(gas);
        let cam_entity = app
            .world_mut()
            .spawn((
                Exposure {
                    ev100: legacy_sc.ev100,
                },
                AtmosphereEnvironmentMapLight {
                    intensity: legacy_sc.sky_ibl,
                    ..default()
                },
                presentation::grading(legacy_sc.grade),
                presentation::tonemapping(legacy_sc.tonemap),
                Vignette {
                    intensity: 0.70,
                    radius: 0.70,
                    smoothness: 0.50,
                    roundness: 1.0,
                    color: Color::srgb(0.05, 0.02, 0.01),
                    ..default()
                },
                GasCamera,
            ))
            .id();
        app.add_systems(Update, sync_lighting);
        app.update();
        assert_eq!(
            *app.world().get::<Tonemapping>(cam_entity).unwrap(),
            presentation::tonemapping(legacy_sc.tonemap)
        );

        // Transition out of `--look legacy` into `Mood::Golden`.
        *app.world_mut().resource_mut::<Mood>() = Mood::Golden;
        app.update();

        let mut scratch = render::gas::GasParams::default();
        let expected_golden =
            Mood::Golden.for_site(look::scene_of(look::active()), &mut scratch, false);
        assert_eq!(
            *app.world().get::<Tonemapping>(cam_entity).unwrap(),
            Tonemapping::AgX,
            "leaving Mood::Legacy must switch Tonemapping to AgX"
        );
        let vig = app.world().get::<Vignette>(cam_entity).unwrap();
        assert!((vig.intensity - expected_golden.vignette.intensity).abs() < 1e-5);
        assert!(vig.intensity <= 0.20 + 1e-5);
        assert!((vig.radius - expected_golden.vignette.radius).abs() < 1e-5);
        assert!(vig.radius >= 0.88 - 1e-5);
        assert!((vig.smoothness - expected_golden.vignette.smoothness).abs() < 1e-5);
        assert!((vig.roundness - expected_golden.vignette.roundness).abs() < 1e-5);
        assert_eq!(
            vig.color,
            Color::srgb(
                expected_golden.vignette.srgb[0],
                expected_golden.vignette.srgb[1],
                expected_golden.vignette.srgb[2],
            )
        );

        // Transition back to `Mood::Legacy` restores the preset vignette and tonemapping.
        *app.world_mut().resource_mut::<Mood>() = Mood::Legacy;
        app.update();
        let base_sc = look::scene_of(look::active());
        let base_vig = base_sc.vignette;
        assert_eq!(
            *app.world().get::<Tonemapping>(cam_entity).unwrap(),
            presentation::tonemapping(base_sc.tonemap),
            "returning to Mood::Legacy must restore preset Tonemapping"
        );
        let vig_back = app.world().get::<Vignette>(cam_entity).unwrap();
        assert!((vig_back.intensity - base_vig.intensity).abs() < 1e-5);
        assert!((vig_back.radius - base_vig.radius).abs() < 1e-5);
        assert!((vig_back.smoothness - base_vig.smoothness).abs() < 1e-5);
        look::override_scene(None);
    }
}
