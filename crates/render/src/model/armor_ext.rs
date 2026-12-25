//! Render-only forward PBR adapter (`ArmorExt v2`). Base material ownership stays in the atlas.
use super::polygon::qoi;
use bevy::{
    asset::{RenderAssetUsages, uuid_handle},
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::{render_resource::AsBindGroup, storage::ShaderBuffer},
    shader::{ShaderRef, ValidateShader},
};

const SHADER: Handle<Shader> = uuid_handle!("e84bc830-8407-4ee3-bc77-544ec93dae91");
pub const DEFAULT_DETAIL_SCALE: f32 = 0.45;
pub const SHIELD_IMPACT_IDLE: Vec4 = Vec4::new(0.0, 0.0, 0.0, -1.0);
/// Opaque-unit `impact` sentinel for turrets and elevated articulated child segments (`SegFrame`):
/// sets `hull_base_y = -64.0` (`w = -1.0` idle) so upper turrets, gun barrels, and raised limbs
/// never pick up false lower-hull ground mud (`P2-2`).
pub const NO_GROUND_MUD_IMPACT: Vec4 = Vec4::new(0.0, 0.0, -64.0, -1.0);
/// `MeshTag(1)` slot in `@binding(109)` shared kinematics `ShaderBuffer` carrying [`NO_GROUND_MUD_IMPACT`].
pub const NO_GROUND_MUD_TAG: u32 = 1;
/// Base `MeshTag` index (`2 + unit_id`) for live grounded vehicles in `@binding(109)` `kinematics`.
pub const VEHICLE_KINEMATICS_TAG_BASE: u32 = 2;
/// Pre-sized default kinematics storage capacity (`8,192` Vec4 slots = `128 KiB`), covering
/// `5,000+` fleet units with zero buffer reallocations or material bind-group rebuilds.
pub const DEFAULT_KINEMATICS_CAPACITY: usize = 8192;
pub type ArmorMaterial = ExtendedMaterial<StandardMaterial, ArmorExt>;

/// Compute the per-unit `MeshTag` slot (`2 + unit_id`) into the shared kinematics `ShaderBuffer`.
#[inline]
pub fn vehicle_kinematics_tag(unit_id: usize) -> u32 {
    u32::try_from(unit_id)
        .ok()
        .and_then(|id| id.checked_add(VEHICLE_KINEMATICS_TAG_BASE))
        .unwrap_or(u32::MAX)
}

/// Build the initial `Vec<Vec4>` table for `@binding(109) kinematics` (`slot 0 = idle`,
/// `slot 1 = NO_GROUND_MUD_IMPACT`, `slots 2.. = SHIELD_IMPACT_IDLE`).
pub fn default_kinematics_slots(capacity: usize) -> Vec<Vec4> {
    let len = capacity.max(VEHICLE_KINEMATICS_TAG_BASE as usize);
    let mut slots = vec![SHIELD_IMPACT_IDLE; len];
    slots[NO_GROUND_MUD_TAG as usize] = NO_GROUND_MUD_IMPACT;
    slots
}

/// Serialize `slots` into raw WGSL `array<vec4<f32>>` storage bytes (16 LE bytes per `Vec4`).
pub fn encode_kinematics_bytes(slots: &[Vec4]) -> Vec<u8> {
    let mut bytes = vec![0u8; slots.len() * 16];
    for (i, &v) in slots.iter().enumerate() {
        write_kinematics_slot(&mut bytes, i, v);
    }
    bytes
}

/// Allocate a shared GPU kinematics [`ShaderBuffer`] initialized to [`default_kinematics_slots`].
pub fn default_kinematics_buffer(capacity: usize) -> ShaderBuffer {
    let slots = default_kinematics_slots(capacity);
    ShaderBuffer::new(
        &encode_kinematics_bytes(&slots),
        RenderAssetUsages::default(),
    )
}

/// Overwrite a single 16-byte `vec4<f32>` slot inside `ShaderBuffer.data` in-place.
#[inline]
pub fn write_kinematics_slot(bytes: &mut [u8], slot: usize, value: Vec4) {
    let base = slot * 16;
    if let Some(dst) = bytes.get_mut(base..base + 16) {
        dst[0..4].copy_from_slice(&value.x.to_le_bytes());
        dst[4..8].copy_from_slice(&value.y.to_le_bytes());
        dst[8..12].copy_from_slice(&value.z.to_le_bytes());
        dst[12..16].copy_from_slice(&value.w.to_le_bytes());
    }
}

/// Read back a 16-byte `vec4<f32>` slot from `ShaderBuffer.data`.
#[inline]
pub fn read_kinematics_slot(bytes: &[u8], slot: usize) -> Option<Vec4> {
    let base = slot.checked_mul(16)?;
    let src = bytes.get(base..base + 16)?;
    Some(Vec4::new(
        f32::from_le_bytes(src[0..4].try_into().ok()?),
        f32::from_le_bytes(src[4..8].try_into().ok()?),
        f32::from_le_bytes(src[8..12].try_into().ok()?),
        f32::from_le_bytes(src[12..16].try_into().ok()?),
    ))
}

/// Pack opaque-unit living vehicle kinematics into the shared `@binding(108)` `impact`
/// uniform slot (`layered_mode < 1.5`, zero extra shader bindings).
///
/// - `x = track_distance`: accumulated track travel distance in world units (`10 units = 1 m`)
/// - `y = load_heat`: normalized engine load / exhaust crevice warmth `[0.0, 1.0]`
/// - `z = hull_base_y`: local chassis bottom `y` reference (`0.0` default)
/// - `w = 1.0`: kinematics-active flag (`< 0.0` idle leaves static units at zero scroll/heat
///   while preserving the vertical lower-hull mud/field-dust weathering gradient)
pub fn vehicle_kinematics(track_distance: f32, load_heat: f32, hull_base_y: f32) -> Vec4 {
    let dist = if track_distance.is_finite() {
        track_distance
    } else {
        0.0
    };
    let heat = if load_heat.is_finite() {
        load_heat.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let base_y = if hull_base_y.is_finite() {
        hull_base_y
    } else {
        0.0
    };
    Vec4::new(dist, heat, base_y, 1.0)
}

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
    /// Dual-purpose uniform fallback slot:
    /// - When `layered_mode >= 1.5` (`Surface::Energy` shield): `xyz` = world position of the
    ///   freshest blast/hit, `w` = simulation-time age in seconds (`< 0.0` idle, `[0.0, 0.75]` active).
    /// - When `layered_mode < 1.5` (opaque units) and `MeshTag == 0`: fallback kinematics/mud reference.
    #[uniform(108)]
    pub impact: Vec4,
    /// Shared per-instance kinematics storage buffer indexed by Bevy 0.19 `MeshTag` so all
    /// vehicles of an archetype share ONE `Handle<ArmorMaterial>` for GPU instancing / MDI batching.
    #[storage(109, read_only)]
    pub kinematics: Handle<ShaderBuffer>,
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
        app.init_asset::<ShaderBuffer>();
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
        assert!( correction.contains("min(p.specular_occlusion, visibility)") || shader.contains("min(p.specular_occlusion, visibility)") );
        assert!(!correction.contains("textureSample"));
        assert!(lighting.contains("apply_pbr_lighting(p)"));
        assert!(
            lighting.contains("(1.0 - p.material.metallic)"),
            "WorldSky hemisphere diffuse bounce must weight albedo by (1.0 - p.material.metallic)"
        );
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
    fn armor_ext_living_vehicle_weathering_uses_shared_kinematics_storage_and_meshtag() {
        let shader = include_str!("armor_ext.wgsl");
        // 10 bindings total (`100..=108` textures/uniforms + `109` shared read-only kinematics storage buffer).
        assert_eq!(shader.matches("@binding(").count(), 10);
        assert!(shader.contains("@binding(109) var<storage, read> kinematics: array<vec4<f32>>;"));
        assert!(!shader.contains("@binding(110)"));
        assert!(shader.contains("get_tag(instance_index)"));
        assert!(shader.contains("fn resolve_opaque_impact("));
        assert!(!shader.contains('%'));
        assert!(!shader.contains("normalize("));

        // Lower-hull mud/field-dust gradient, track scroll & vent warmth helpers exist and
        // are wired in both VXM1 (layered_mode == 1.0) and VXM2 (layered_mode == 0.0) branches.
        assert!(shader.contains("fn compute_lower_hull_mud("));
        assert!(shader.contains("fn compute_track_scroll("));
        assert!(shader.contains("fn compute_vent_warmth("));
        let (before_vxm2, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        let (_, vxm1_branch) = before_vxm2.split_once("} else if params.y >= 0.5 {").unwrap();
        for (name, branch) in [("VXM1", vxm1_branch), ("VXM2", vxm2_branch)] {
            assert!(
                branch.contains("resolve_opaque_impact(in.instance_index)"),
                "{name} missing MeshTag kinematics lookup"
            );
            assert!(
                branch.contains("compute_lower_hull_mud("),
                "{name} missing lower-hull mud gradient"
            );
            assert!(
                branch.contains("compute_track_scroll("),
                "{name} missing track belt scroll"
            );
            assert!(
                branch.contains("compute_vent_warmth("),
                "{name} missing engine-vent warmth"
            );
            assert!(
                branch.contains(".w >= 0.0"),
                "{name} missing idle w guard"
            );
        }

        // `vehicle_kinematics` and storage buffer slot codecs pack/read finite clamped fields cleanly.
        assert!(SHIELD_IMPACT_IDLE.w < 0.0);
        let kin = vehicle_kinematics(42.5, 1.4, -0.5);
        assert_eq!(kin, Vec4::new(42.5, 1.0, -0.5, 1.0));
        let sanitized = vehicle_kinematics(f32::NAN, f32::NEG_INFINITY, f32::INFINITY);
        assert_eq!(sanitized, Vec4::new(0.0, 0.0, 0.0, 1.0));

        let mut buf = default_kinematics_buffer(8);
        let bytes = buf.data.as_mut().expect("kinematics buffer bytes");
        assert_eq!(read_kinematics_slot(bytes, 0), Some(SHIELD_IMPACT_IDLE));
        assert_eq!(
            read_kinematics_slot(bytes, NO_GROUND_MUD_TAG as usize),
            Some(NO_GROUND_MUD_IMPACT)
        );
        let tag0 = vehicle_kinematics_tag(0) as usize;
        assert_eq!(read_kinematics_slot(bytes, tag0), Some(SHIELD_IMPACT_IDLE));
        write_kinematics_slot(bytes, tag0, kin);
        assert_eq!(read_kinematics_slot(bytes, tag0), Some(kin));
    }

    #[test]
    fn armor_ext_no_ground_mud_impact_gates_turrets_and_elevated_segments_unconditionally() {
        let shader = include_str!("armor_ext.wgsl");
        // Both VXM1 and VXM2 branches read `kin_impact.z` directly as `hull_base_y` so
        // `NO_GROUND_MUD_TAG` (`z = -64.0`, `w = -1.0`) suppresses lower-hull mud
        // without activating track scroll or engine-vent heat.
        assert_eq!(SHIELD_IMPACT_IDLE, Vec4::new(0.0, 0.0, 0.0, -1.0));
        assert_eq!(NO_GROUND_MUD_IMPACT, Vec4::new(0.0, 0.0, -64.0, -1.0));
        assert!(NO_GROUND_MUD_IMPACT.w < 0.0);
        assert!(NO_GROUND_MUD_IMPACT.z <= -64.0);
        assert!(!shader.contains("select(0.0, impact.z, kin_active"));
        assert!(!shader.contains("select(0.0, kin_impact.z, kin_active"));

        let (before_vxm2, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        let (_, vxm1_branch) = before_vxm2.split_once("} else if params.y >= 0.5 {").unwrap();
        assert!(
            vxm1_branch.contains("let hull_base_y = kin_impact.z;"),
            "VXM1 must read hull_base_y unconditionally from kin_impact.z"
        );
        assert!(
            vxm2_branch.contains("let hull_base_y2 = kin_impact2.z;"),
            "VXM2 must read hull_base_y2 unconditionally from kin_impact2.z"
        );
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
    fn armor_plugin_orders_prepare_erased_assets_after_gpu_shader_buffer() {
        use bevy::{
            app::SubApp,
            ecs::schedule::{IntoSystemSet, NodeId},
            render::{
                Render, RenderApp,
                erased_render_asset::prepare_erased_assets,
                render_asset::{RenderAssetBytesPerFrameLimiter, RenderAssetPlugin, prepare_assets},
                storage::GpuShaderBuffer,
            },
        };

        let mut app = App::new();
        app.add_plugins(AssetPlugin::default())
            .init_asset::<Shader>();
        let mut render_app = SubApp::new();
        render_app.init_resource::<RenderAssetBytesPerFrameLimiter>();
        render_app.init_schedule(Render);
        app.insert_sub_app(RenderApp, render_app);
        app.add_plugins((
            RenderAssetPlugin::<GpuShaderBuffer>::default(),
            ArmorPlugin,
        ));
        app.finish();
        app.cleanup();

        let render_sub = app.sub_app_mut(RenderApp);
        render_sub.world_mut().schedule_scope(Render, |_world, schedule| {
            let sets = &schedule.graph().system_sets;
            let buf_set = sets
                .get_key(prepare_assets::<GpuShaderBuffer>.into_system_set().intern())
                .expect("prepare_assets::<GpuShaderBuffer> set");
            let armor_set = sets
                .get_key(
                    prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>>
                        .into_system_set()
                        .intern(),
                )
                .expect("prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>> set");
            let hier = schedule.graph().hierarchy().graph();
            let armor_systems: Vec<_> = schedule
                .graph()
                .systems
                .iter()
                .filter_map(|(k, _, _)| {
                    hier.contains_edge(NodeId::Set(armor_set), NodeId::System(k))
                        .then_some(k)
                })
                .collect();
            assert_eq!(
                armor_systems.len(),
                1,
                "prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>> must be registered once"
            );
            let dep = schedule.graph().dependency().graph();
            assert!(
                dep.contains_edge(NodeId::Set(buf_set), NodeId::System(armor_systems[0]))
                    || dep.contains_edge(NodeId::Set(buf_set), NodeId::Set(armor_set)),
                "ArmorMaterial prepare_erased_assets must be ordered strictly after prepare_assets::<GpuShaderBuffer>"
            );
        });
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
        let mut kin_buf = default_kinematics_buffer(32);
        write_kinematics_slot(
            kin_buf.data.as_mut().unwrap(),
            vehicle_kinematics_tag(0) as usize,
            vehicle_kinematics(24.0, 0.65, 0.0),
        );
        let kinematics = world
            .resource_mut::<Assets<ShaderBuffer>>()
            .add(kin_buf);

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
                    kinematics: kinematics.clone(),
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
                    impact: vehicle_kinematics(18.5, 0.75, 0.0),
                    kinematics: kinematics.clone(),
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
                    kinematics,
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
            MeshMaterial3d(layered_material.clone()),
            Transform::from_xyz(-0.4, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(layered_material),
            bevy::mesh::MeshTag(vehicle_kinematics_tag(0)),
            Transform::from_xyz(-0.4, 0.9, 0.0),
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
