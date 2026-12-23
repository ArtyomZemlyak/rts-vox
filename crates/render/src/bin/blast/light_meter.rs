//! Opt-in exposure check. All three paths see the same lights, sky, occluder,
//! GI, fog, colour grade and output device. No edits to the simulation.
use super::*;

use render::fragment_gpu::{FragmentGpuInput, GpuFragmentSlot};

const METER_MATERIAL: u16 = u16::MAX;
const CHIPS: [f32; 3] = [0.06, 0.18, 0.54];

#[derive(Resource)]
pub(super) struct LightMeter(Vec3);

impl LightMeter {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split(',');
        let mut field = || fields.next()?.parse::<u16>().ok().map(f32::from);
        let p = Vec3::new(field()?, field()?, field()?);
        (fields.next().is_none() && p.x >= 96. && p.z >= 48.).then_some(Self(p))
    }
}

// A third set of neutral samples through the real meshlet culler and
// fragment shader. Only occupy an empty, paused diagnostic scene. Retire
// just these samples if gameplay resumes, even when a slot is already reused.
fn fragment_chips(gpu: &mut FragmentGpuInput, centre: Vec3, enable: bool) {
    if !enable {
        if gpu
            .cpu_mirror()
            .iter()
            .take(18)
            .any(|s| s.material() == METER_MATERIAL)
        {
            gpu.begin_sync();
            for index in 0..18 {
                if gpu
                    .cpu_mirror()
                    .get(index)
                    .is_some_and(|s| s.material() == METER_MATERIAL)
                {
                    gpu.set_slot(index as u32, GpuFragmentSlot::FREE);
                }
            }
        }
        return;
    }
    if gpu.high_water() != 0 {
        return;
    }
    gpu.begin_sync();
    let (mesh, radius) = gpu.mega_mesh.ensure_shape(0, 1, 0);
    // The existing box mesh has local bounds ±0.49. Bury all but the top
    // 12 mm to make the visible plane coplanar with the mesh chips.
    let scale = 16. / 0.98;
    for (column, grey) in CHIPS.into_iter().enumerate() {
        let colour = gpu.palette.intern([grey, grey, grey, 1.]);
        for row in 0..6 {
            let at = centre + Vec3::new(-56. - 16. * column as f32, -7.88, 16. * row as f32 - 40.);
            gpu.set_slot(
                (column * 6 + row) as u32,
                GpuFragmentSlot {
                    pos_scale: at.extend(scale).to_array(),
                    rot_curr: Quat::IDENTITY.to_array(),
                    meta: [
                        mesh,
                        u32::from(colour) | u32::from(METER_MATERIAL) << 16,
                        u32::MAX,
                        (radius * scale).to_bits(),
                    ],
                },
            );
        }
    }
}

pub(super) fn publish(
    meter: Res<LightMeter>,
    mut commands: Commands,
    mut gas: ResMut<GasInput>,
    scene: Res<Scene>,
    mut gpu: ResMut<FragmentGpuInput>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut initialized: Local<bool>,
) {
    fragment_chips(
        &mut gpu,
        meter.0,
        scene.paused && scene.sim.matter.debris.fragments.is_empty(),
    );
    if *initialized {
        return;
    }
    let sun = gas.params.sun.truncate();
    if sun.y <= 0. {
        return;
    }
    *initialized = true;
    let centre = meter.0;
    let width = 48.;
    gas.params.light_meter = centre.extend(width);
    // View towards +Z. Positive X (the left half of the target) is
    // shaded by gas_draw. The three chips to the right use StandardMaterial.
    let chip = meshes.add(Cuboid::new(width / 3., 0.1, width * 2.));
    for (i, grey) in CHIPS.into_iter().enumerate() {
        let material = materials.add(StandardMaterial {
            base_color: Color::linear_rgb(grey, grey, grey),
            perceptual_roughness: 0.9,
            reflectance: 0.,
            ..default()
        });
        let offset = Vec3::new(-(i as f32 + 0.5) * width / 3., 0.07, 0.);
        commands.spawn((
            Mesh3d(chip.clone()),
            MeshMaterial3d(material),
            Transform::from_translation(centre + offset),
            bevy::light::NotShadowCaster,
        ));
    }
    // Project the shadow of a real occluder onto +Z. Move the blocker
    // far enough sideways to leave the target visible from above.
    let flag = centre - Vec3::X * (0.5 * width)
        + Vec3::Z * (width * 0.6)
        + sun * (width * 5. / sun.xz().length().max(0.1));
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(width * 3.5, 0.3, width * 1.2))),
        MeshMaterial3d(materials.add(StandardMaterial::default())),
        Transform::from_translation(flag),
    ));
    println!("LIGHT_METER centre={centre:?} sun={sun:?} flag={flag:?}");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments_are_diagnostic_only_and_do_not_retire_new_occupants() {
        let mut gpu = FragmentGpuInput::default();
        fragment_chips(&mut gpu, Vec3::ZERO, true);
        assert_eq!(gpu.high_water(), 18);
        let first = gpu.cpu_mirror()[0];
        let last = gpu.cpu_mirror()[17];
        assert_eq!(first.material(), METER_MATERIAL);
        assert_eq!(first.pos_scale[0], -56.);
        assert_eq!(last.pos_scale[0], -88.);
        assert_eq!(gpu.palette.colours()[last.colour_id() as usize][0], 0.54);
        let mut live = first;
        live.meta[1] = 3 << 16;
        gpu.begin_sync();
        gpu.set_slot(2, live);
        fragment_chips(&mut gpu, Vec3::ZERO, false);
        assert_eq!(gpu.cpu_mirror()[2], live);
        assert_eq!(gpu.cpu_mirror().iter().filter(|s| s.is_live()).count(), 1);
        fragment_chips(&mut gpu, Vec3::ZERO, true);
        assert_eq!(gpu.cpu_mirror()[2], live);
    }

    #[test]
    fn meter_requires_three_in_bounds_coordinates() {
        assert!(LightMeter::parse("5560,272,3350").is_some());
        for bad in [
            "5560,272",
            "0,272,3350",
            "5560,-1,3350",
            "100,0,100,4",
            "nan,272,3350",
        ] {
            assert!(LightMeter::parse(bad).is_none());
        }
    }
}
