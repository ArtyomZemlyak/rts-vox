//! Render-only forward PBR adapter (`ArmorExt v2`). Base material ownership stays in the atlas.
use super::polygon::qoi;
use bevy::{
    asset::uuid_handle,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::{ShaderRef, ValidateShader},
};

const SHADER: Handle<Shader> = uuid_handle!("e84bc830-8407-4ee3-bc77-544ec93dae91");
pub const DEFAULT_DETAIL_SCALE: f32 = 0.45;
pub const SHIELD_IMPACT_IDLE: Vec4 = Vec4::new(0.0, 0.0, 0.0, -1.0);
pub type ArmorMaterial = ExtendedMaterial<StandardMaterial, ArmorExt>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct ArmorExt {
    #[texture(100)]
    #[sampler(101)]
    pub grain: Handle<Image>,
    /// `x = cavity_enabled`, `y = layered_mode` (`0.0` = VXM2 legacy, `1.0` = VXM1 Faction PBR Array,
    /// `2.0` = Holographic `Surface::Energy` shield), `z = burned_mode` (`0.0` = live, `1.0` = charred wreck),
    /// `w = detail_scale` (default `0.45` tiles/m) or simulation-time seconds when `layered_mode == 2.0`.
    #[uniform(102)]
    pub params: Vec4,
    #[texture(103, dimension = "2d_array")]
    pub faction_albedo: Handle<Image>,
    #[texture(104, dimension = "2d_array")]
    pub faction_normal: Handle<Image>,
    #[texture(105, dimension = "2d_array")]
    pub faction_orm: Handle<Image>,
    #[texture(106)]
    #[sampler(107)]
    pub faction_grime: Handle<Image>,
    /// Live shield impact ripple source: `xyz` = world position of the freshest blast/hit near an
    /// active `Surface::Energy` shield, `w` = simulation-time age in seconds (`< 0.0` when idle,
    /// active window `[0.0, 0.75]`).
    #[uniform(108)]
    pub impact: Vec4,
}

impl MaterialExtension for ArmorExt {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

pub struct ArmorPlugin;
impl Plugin for ArmorPlugin {
    fn build(&self, app: &mut App) {
        let mut shader =
            Shader::from_wgsl(include_str!("armor_ext.wgsl"), "embedded/armor_ext.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .insert(SHADER.id(), shader)
            .unwrap();
        app.add_plugins(MaterialPlugin::<ArmorMaterial>::default());
    }
}

// Integer periodic filters match scripts/aaa_micro.py, including flooring
// negative gradients. Elongated machining marks ride on a softer paint field.
fn grain() -> Vec<u8> {
    let noise: Vec<i32> = (0..512 * 512u32)
        .map(|i| {
            let h = (i + 617).wrapping_mul(0x9e3779b9);
            let h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
            ((h ^ (h >> 15)) >> 24) as i32 - 128
        })
        .collect();
    let at = |x: i32, y: i32| ((y & 511) * 512 + (x & 511)) as usize;
    let mut field = vec![0; noise.len()];
    let mut data = vec![0; noise.len() * 4];
    let code = |v: i32| (v + 128).clamp(0, 255) as u8;
    for y in 0..512 {
        for x in 0..512 {
            let i = at(x, y);
            let brush: i32 = (-8..=8).map(|k| noise[at(x + k, y)]).sum();
            let peel: i32 = (-1..=1)
                .map(|j| (-1..=1).map(|k| noise[at(x + k, y + j)]).sum::<i32>())
                .sum();
            field[i] = 2 * brush + 3 * peel + 6 * noise[i];
            data[i * 4 + 2] = code((brush + peel + 5 * noise[i]).div_euclid(10));
            data[i * 4 + 3] = code(field[i].div_euclid(24));
        }
    }
    for y in 0..512 {
        for x in 0..512 {
            let i = at(x, y) * 4;
            data[i] = code((field[at(x - 1, y)] - field[at(x + 1, y)]).div_euclid(176));
            data[i + 1] = code((field[at(x, y - 1)] - field[at(x, y + 1)]).div_euclid(176));
        }
    }
    data
}

pub fn detail_image() -> Image {
    let tile = qoi::build_tile(
        qoi::QoiImage {
            width: 512,
            height: 512,
            rgba: grain(),
        },
        qoi::MipMode::LinearData,
    );
    crate::tex::tile_image(tile, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::vpak::FactionPbrSet;
    use bevy::{
        camera::RenderTarget,
        material::descriptor::PipelineDescriptor,
        render::{
            RenderApp, RenderPlugin,
            pipelined_rendering::PipelinedRenderingPlugin,
            render_resource::{CachedPipelineState, PipelineCache, TextureFormat},
            settings::{Backends, WgpuSettings},
        },
        window::ExitCondition,
        winit::WinitPlugin,
    };

    #[test]
    fn armor_cavity_reuses_visibility_before_lighting() {
        let shader = include_str!("armor_ext.wgsl");
        let branch = shader
            .split_once("#ifndef SCREEN_SPACE_AMBIENT_OCCLUSION")
            .unwrap()
            .1;
        let (correction, lighting) = branch.split_once("#endif").unwrap();
        assert!(correction.contains("p.diffuse_occlusion.r"));
        assert!(correction.contains("min(p.specular_occlusion, visibility)"));
        assert!(!correction.contains("textureSample"));
        assert!(lighting.contains("apply_pbr_lighting(p)"));
        // Every texture read in ArmorExt v2 uses explicit gradients (`textureSampleGrad`),
        // with zero bare implicit-derivative `textureSample(` calls, and both VXM1 and
        // VXM2 branches sample `sample_grime_triplanar` for world-space weathering breakup.
        assert_eq!(shader.matches("textureSample(").count(), 0);
        assert!(shader.matches("textureSampleGrad(").count() >= 15);
        let (_, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        assert!(vxm2_branch.contains("sample_grime_triplanar("));
        assert!(vxm2_branch.contains("lp * 0.014"));
        assert!(vxm2_branch.contains("smoothstep(0.45, 0.92, abs_n.y)"));
        assert!(shader.contains("wear_fade"));
        assert!(shader.contains("spec_aa_var"));
        // Holographic Surface::Energy Fresnel + sim-time scanline + impact ripple branch (params.y >= 1.5).
        assert!(shader.contains("params.y >= 1.5"));
        assert!(shader.contains("pow(max(1.0 - ndotv, 0.0), 2.35)"));
        assert!(shader.contains("mix(0.84, 1.26, sweep)"));
        assert!(shader.contains("@binding(108) var<uniform> impact: vec4<f32>;"));
        assert!(shader.contains("exp(-band * band)"));
        // VXM1 triplanar normal perturbation stays anchored in object-local axes and rotates
        // into world space via `local_normal_to_world` before projecting onto `p.N`.
        assert!(shader.contains("layer, ln, tw,"));
        assert!(shader.contains("9, ln, tw,"));
        assert!(shader.contains("let local_normal_to_world = transpose(mat3x3<f32>("));
        assert!(shader.contains("let tan_delta = world_delta - p.N * dot(p.N, world_delta);"));
    }

    #[test]
    fn armor_ext_grain_matches_showcase() {
        let data = grain();
        assert_eq!(data.len(), 512 * 512 * 4);
        let checksum: u64 = data
            .into_iter()
            .zip(1_u64..)
            .map(|(x, i)| u64::from(x) * i)
            .sum();
        assert_eq!(checksum, 69_681_985_046_819);
    }

    #[test]
    fn armor_ext_shader_cache_naga_vulkan() {
        // Use the real forward mesh specialization, bind group layouts, shader
        // defs and imports. PipelineCache invokes ShaderCache and Naga validation
        // for BOTH opaque (layered_mode=0.0 VXM2, 1.0 VXM1) and AlphaMode::Blend
        // (layered_mode=2.0 Holographic Surface::Energy) ArmorExt pipelines, and
        // exercises live `Last`-schedule ArmorExt<->StandardMaterial Transparent3d
        // swaps alongside translucent StandardMaterial meshes via patched `bevy_pbr`.
        assert!(include_str!("../../Cargo.toml").contains("bevy = { version = \"=0.19.1\""));
        assert!(!include_str!("armor_ext.wgsl").contains('%'));
        assert!(!include_str!("armor_ext.wgsl").contains("normalize("));

        #[derive(Component)]
        struct SwapProbe;

        #[derive(Resource, Default)]
        struct SwapState {
            step: u32,
            armor_blend: Handle<ArmorMaterial>,
            std_blend: Handle<StandardMaterial>,
            std_opaque: Handle<StandardMaterial>,
        }

        fn swap_in_last(
            mut commands: Commands,
            mut state: ResMut<SwapState>,
            probes: Query<Entity, With<SwapProbe>>,
        ) {
            state.step += 1;
            let Ok(entity) = probes.single() else {
                return;
            };
            match state.step {
                6 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<ArmorMaterial>>()
                        .insert(MeshMaterial3d(state.std_opaque.clone()));
                }
                8 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(state.armor_blend.clone()));
                }
                10 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<ArmorMaterial>>()
                        .insert(MeshMaterial3d(state.std_blend.clone()));
                }
                12 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(state.armor_blend.clone()));
                }
                _ => {}
            }
        }

        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: WgpuSettings {
                        backends: Some(Backends::VULKAN),
                        ..default()
                    }
                    .into(),
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        )
        .add_plugins(ArmorPlugin)
        .init_resource::<SwapState>()
        .add_systems(Last, swap_in_last);
        while app.plugins_state() == bevy::app::PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        let mut images = world.resource_mut::<Assets<Image>>();
        let target = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let grain = images.add(detail_image());
        let fb = FactionPbrSet::fallback();
        let faction_albedo = images.add(fb.albedo);
        let faction_normal = images.add(fb.normal);
        let faction_orm = images.add(fb.orm);
        let faction_grime = images.add(fb.grime);
        let mut cube = Mesh::from(Cuboid::default());
        cube.generate_tangents().unwrap();
        let mesh = world.resource_mut::<Assets<Mesh>>().add(cube);

        let legacy_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    normal_map_texture: Some(grain.clone()),
                    ..default()
                },
                extension: ArmorExt {
                    grain: grain.clone(),
                    params: Vec4::new(1.0, 0.0, 0.0, DEFAULT_DETAIL_SCALE),
                    faction_albedo: faction_albedo.clone(),
                    faction_normal: faction_normal.clone(),
                    faction_orm: faction_orm.clone(),
                    faction_grime: faction_grime.clone(),
                    impact: SHIELD_IMPACT_IDLE,
                },
            });
        let layered_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    normal_map_texture: Some(grain.clone()),
                    ..default()
                },
                extension: ArmorExt {
                    grain: grain.clone(),
                    params: Vec4::new(1.0, 1.0, 0.0, DEFAULT_DETAIL_SCALE),
                    faction_albedo: faction_albedo.clone(),
                    faction_normal: faction_normal.clone(),
                    faction_orm: faction_orm.clone(),
                    faction_grime: faction_grime.clone(),
                    impact: SHIELD_IMPACT_IDLE,
                },
            });
        let shield_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    alpha_mode: AlphaMode::Blend,
                    base_color: Color::srgba(0.32, 0.88, 1.0, 0.54),
                    emissive: LinearRgba::rgb(0.65, 3.45, 5.40),
                    cull_mode: None,
                    double_sided: true,
                    ..default()
                },
                extension: ArmorExt {
                    grain,
                    params: Vec4::new(0.0, 2.0, 0.0, 1.25),
                    faction_albedo,
                    faction_normal,
                    faction_orm,
                    faction_grime,
                    impact: Vec4::new(0.4, 0.0, 0.0, 0.18),
                },
            });
        let std_blend = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                alpha_mode: AlphaMode::Blend,
                base_color: Color::srgba(1.0, 0.5, 0.1, 0.45),
                ..default()
            });
        let std_opaque = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                alpha_mode: AlphaMode::Opaque,
                base_color: Color::srgb(0.11, 0.14, 0.18),
                ..default()
            });
        {
            let mut st = world.resource_mut::<SwapState>();
            st.armor_blend = shield_material.clone();
            st.std_blend = std_blend.clone();
            st.std_opaque = std_opaque;
        }

        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(legacy_material),
            Transform::from_xyz(-1.2, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(layered_material),
            Transform::from_xyz(-0.4, 0.0, 0.0),
        ));
        world.spawn((
            SwapProbe,
            Mesh3d(mesh.clone()),
            MeshMaterial3d(shield_material),
            Transform::from_xyz(0.4, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(std_blend),
            Transform::from_xyz(1.2, 0.0, 0.0),
        ));
        world.spawn((
            Camera3d::default(),
            RenderTarget::Image(target.into()),
            Transform::from_xyz(0., 0., 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let mut opaque_ok = false;
        let mut blend_ok = false;
        for frame in 0..20 {
            app.update();
            let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
            for pipeline in cache.pipelines() {
                let PipelineDescriptor::RenderPipelineDescriptor(d) = &pipeline.descriptor else {
                    continue;
                };
                if d.fragment.as_ref().is_some_and(|f| f.shader == SHADER) {
                    match &pipeline.state {
                        CachedPipelineState::Ok(_) => {
                            let is_blend = d
                                .fragment
                                .as_ref()
                                .and_then(|f| f.targets.first())
                                .and_then(|t| t.as_ref())
                                .is_some_and(|t| t.blend.is_some());
                            if is_blend {
                                blend_ok = true;
                            } else {
                                opaque_ok = true;
                            }
                        }
                        CachedPipelineState::Err(e) => panic!("ArmorExt shader compilation: {e:?}"),
                        _ => (),
                    }
                }
            }
            if opaque_ok && blend_ok && frame >= 15 {
                return;
            }
        }
        panic!("no compiled opaque ({opaque_ok}) + translucent ({blend_ok}) ArmorExt pipelines");
    }
}
