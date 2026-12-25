//! Publish camera-independent rendering choices before extraction, including paused F3.
use super::*;
use bevy::camera::Exposure;
use bevy::light::{AtmosphereEnvironmentMapLight, SunDisk};
use bevy::post_process::bloom::Bloom;
use bevy::render::view::ColorGrading;
use render::ground_survey::{GroundSurvey, MAX_BYTES};
use render::world_light::Mood;
use std::sync::{Arc, OnceLock};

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
    let explicit = custom.and_then(|cfg| cfg.0.as_ref());
    let builtin = built_in();
    let candidate = |p: &&Arc<GroundSurvey>| p.size == [map.size[0], map.size[2]];
    let mut choices = explicit
        .into_iter()
        .chain([builtin])
        .filter(candidate)
        .peekable();
    choices.peek()?;
    let key = modding::ground_survey::terrain_key(map);
    choices.find(|pack| pack.key == key).cloned()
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
            Option<&mut Bloom>,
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
    let active = *mood != Mood::Legacy
        && scene
            .sim
            .layout
            .as_ref()
            .is_some_and(world_bindings::proving_ground);
    let was_active = last.is_some_and(|(_, _, enabled)| enabled);
    *last = Some((scene.generation, *mood, active));
    if !active && !was_active && !mood_changed {
        return;
    }
    if mood_changed {
        // Keep `look::scene()` aligned with the stock (non-PG) mood so transitions
        // out of `--look legacy` recover `haze_metres_per_voxel`, bloom, and vignette
        // without leaking Proving Ground sun angles into other scenes.
        let mut scratch = render::gas::GasParams::default();
        look::override_scene(Some(mood.for_site(look::scene(), &mut scratch, false)));
    }
    let sc = mood.for_site(look::scene(), &mut gas.params, active);
    for (mut sun, mut pose) in &mut suns {
        sun.color = Color::srgb(sc.sun_srgb[0], sc.sun_srgb[1], sc.sun_srgb[2]);
        sun.illuminance = sc.sun_lux;
        pose.look_to(-gas.params.sun.truncate(), Vec3::Y);
    }
    for (mut exposure, mut sky, mut grade, bloom) in &mut cameras {
        exposure.ev100 = sc.ev100;
        sky.intensity = sc.sky_ibl;
        *grade = presentation::grading(sc.grade);
        if let Some(mut bloom) = bloom {
            bloom.intensity = sc.bloom;
            bloom.prefilter.threshold = if sc.tonemap == look::Tonemap::AgX {
                1.75
            } else {
                1.80
            };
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
    p.world_quality.z = if !modern {
        0.0
    } else if p.world_quality.x > 0.5
        && scene
            .sim
            .layout
            .as_ref()
            .is_some_and(world_bindings::proving_ground)
    {
        2.0
    } else {
        1.0
    };
}

#[cfg(test)]
mod tests {
    use super::*;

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
        map.units.clear();
        assert!(Arc::ptr_eq(&first, &select_survey(&map, None).unwrap()));
        map.heightfield.as_mut().unwrap().heights[0] += 1;
        assert!(select_survey(&map, None).is_none());
    }

    #[test]
    fn sync_lighting_updates_sun_and_exposure_on_non_proving_ground_maps() {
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
                GasCamera,
            ))
            .id();
        app.add_systems(Update, sync_lighting);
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
        let actual_gas = app.world().resource::<GasInput>();
        assert!((sun.illuminance - expected.sun_lux).abs() < 1.0);
        assert!((exp.ev100 - expected.ev100).abs() < 1e-4);
        assert!((sky.intensity - expected.sky_ibl).abs() < 1e-4);
        assert!((actual_gas.params.sun - expected_gas.sun).length() < 1e-4);
    }
}
