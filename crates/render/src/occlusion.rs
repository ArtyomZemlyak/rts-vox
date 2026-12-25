//! Щелевое затенение по вокселям — постпроцесс по глубине и нормалям
//! (ADR-235).
//!
//! Щелевое затенение Bevy до воксельных щелей не достаёт: радиус
//! у него зашит в шейдере — семь сантиметров при ребре мира 10 см, —
//! а расширить его без shader defs нельзя, и они запрещены
//! (`CLAUDE.md`). Воронка, подножие обрыва и щель между машиной
//! и землёй лежат на масштабе в несколько вокселей; этот проход
//! берёт радиус из `look` и затемняет ровно их.
//!
//! Устройство то же, что у обводки (`render::edge`): полноэкранный
//! проход по образцу `bevy_core_pipeline::fullscreen_material`,
//! с глубиной и нормалями префасса в наборе привязок. Отличие одно:
//! матрицы вида приходят не из главного мира, а из `ExtractedView`,
//! поэтому юниформ собирается в рендер-мире своей системой.
//!
//! Идёт **до** тонмаппинга и до свечения: затенение — это свет,
//! а не краска, и умножать им надо линейный кадр.
//!
//! **Числа живут в `look`, а не здесь** (ADR-175).

use bevy::asset::Assets;
use bevy::core_pipeline::core_3d::{main_opaque_pass_3d, main_transparent_pass_3d};
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass, ViewPrepassTextures};
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::pbr::main_transmissive_pass_3d;
use bevy::post_process::bloom::bloom;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_depth_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BufferId,
    CachedRenderPipelineId, Canonical, ColorTargetState, ColorWrites, DynamicUniformBuffer,
    FragmentState, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor,
    ShaderStages, ShaderType, Specializer, SpecializerKey, TextureFormat, TextureSampleType,
    TextureViewId, Variants,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::FallbackImage;
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;

/// Настройки затенения на камере. Без компонента проход не выполняется.
#[derive(Component, Clone, Copy, ExtractComponent)]
#[require(DepthPrepass, NormalPrepass)]
pub struct Occlusion {
    /// Радиус полусферы выборок, мировые единицы (воксели мира).
    pub radius: f32,
    /// Сила затемнения, 0..1.
    pub strength: f32,
    /// Смещение по глубине против самозатенения, мировые единицы.
    pub bias: f32,
    /// Степень кривой: больше — тень собирается в самой щели.
    pub power: f32,
}

/// Юниформ прохода. Порядок полей — порядок в `occlusion.wgsl`;
/// матрицы первыми, потому что выравниваются на шестнадцать байт.
#[derive(ShaderType, Clone, Copy)]
struct OcclusionUniform {
    view_from_clip: Mat4,
    clip_from_view: Mat4,
    view_from_world: Mat4,
    radius: f32,
    strength: f32,
    bias: f32,
    power: f32,
}

/// Юниформы всех видов кадра одним буфером, по смещению на вид.
#[derive(Resource, Default)]
struct OcclusionUniforms(DynamicUniformBuffer<OcclusionUniform>);

/// Смещение вида в буфере юниформов.
#[derive(Component)]
struct OcclusionOffset(u32);

/// Проход затенения. Ставится окном рядом с остальными плагинами.
pub struct OcclusionPlugin;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Contact;

pub(crate) fn contact_order(
) -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::schedule::InternedSystemSet> {
    Contact
        .in_set(Core3dSystems::MainPass)
        .after(main_opaque_pass_3d)
        .before(crate::gas::GasSystems::Water)
        .before(crate::gas::GasSystems::SkyBackground)
        .before(main_transmissive_pass_3d)
        .before(main_transparent_pass_3d)
        .before(crate::gas::GasSystems::Composite)
        .before(Core3dSystems::EarlyPostProcess)
}

pub(crate) fn order_contact_before_sky_passes(schedule: &mut Schedule) {
    use bevy::ecs::schedule::{IntoSystemSet, NodeId};
    let sets = &schedule.graph().system_sets;
    let (Some(opaque_key), Some(transparent_key), Some(contact_key)) = (
        sets.get_key(main_opaque_pass_3d.into_system_set().intern()),
        sets.get_key(main_transparent_pass_3d.into_system_set().intern()),
        sets.get_key(Contact.intern()),
    ) else {
        return;
    };
    let water_key = sets.get_key(crate::gas::GasSystems::Water.intern());
    let sky_bg_key = sets.get_key(crate::gas::GasSystems::SkyBackground.intern());
    let transmissive_set = main_transmissive_pass_3d.into_system_set().intern();
    let transmissive_key = sets.get_key(transmissive_set);
    let hier = schedule.graph().hierarchy().graph();
    let dep = schedule.graph().dependency().graph();
    let sky_sets: Vec<_> = schedule
        .graph()
        .systems
        .iter()
        .filter_map(|(key, sys, _)| {
            let node = NodeId::System(key);
            if hier.contains_edge(NodeId::Set(contact_key), node)
                || water_key.is_some_and(|wk| hier.contains_edge(NodeId::Set(wk), node))
                || sky_bg_key.is_some_and(|sk| hier.contains_edge(NodeId::Set(sk), node))
                || transmissive_key.is_some_and(|tk| hier.contains_edge(NodeId::Set(tk), node))
                || !dep.contains_edge(NodeId::Set(opaque_key), node)
                || !dep.contains_edge(node, NodeId::Set(transparent_key))
            {
                return None;
            }
            sys.default_system_sets()
                .into_iter()
                .find(|set| set.system_type().is_some() && *set != transmissive_set)
        })
        .collect();
    for sky_set in sky_sets {
        schedule.configure_sets(Contact.before(sky_set));
    }
}

/// Шейдер прохода. Встроен в двоичный файл: каталога ассетов
/// у окон проекта нет.
#[derive(Resource)]
struct OcclusionShader(Handle<Shader>);

impl Plugin for OcclusionPlugin {
    fn build(&self, app: &mut App) {
        let shader = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wgsl(
                include_str!("occlusion.wgsl"),
                "render/src/occlusion.wgsl",
            ));
        app.add_plugins(ExtractComponentPlugin::<Occlusion>::default());
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(OcclusionShader(shader))
            .init_resource::<OcclusionUniforms>()
            .add_systems(RenderStartup, init_pipeline)
            .add_systems(
                Render,
                (
                    prepare_pipeline.in_set(RenderSystems::Prepare),
                    prepare_uniforms.in_set(RenderSystems::PrepareResources),
                ),
            )
            .configure_sets(Core3d, contact_order())
            .add_systems(
                Core3d,
                draw_occlusion.in_set(Contact).before(bloom),
            );
    }

    fn cleanup(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app.edit_schedule(Core3d, order_contact_before_sky_passes);
    }
}

type OcclusionBindKey = ([TextureViewId; 4], BufferId);

#[derive(Resource)]
struct OcclusionPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    variants: Variants<RenderPipeline, OcclusionSpecializer>,
    cached_groups: [Option<(OcclusionBindKey, BindGroup)>; 4],
    cache_cursor: usize,
}

struct OcclusionSpecializer;

/// Формат цели вида — единственное, чем отличаются варианты конвейера.
#[derive(PartialEq, Eq, Hash, Clone, Copy, SpecializerKey)]
struct OcclusionKey {
    target_format: TextureFormat,
}

impl Specializer<RenderPipeline> for OcclusionSpecializer {
    type Key = OcclusionKey;

    fn specialize(
        &self,
        key: Self::Key,
        descriptor: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<Self::Key>, BevyError> {
        descriptor.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.target_format,
                blend: None,
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}

fn init_pipeline(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    fullscreen_shader: Res<FullscreenShader>,
    shader: Res<OcclusionShader>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "occlusion_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                texture_depth_2d(),
                texture_2d(TextureSampleType::Float { filterable: true }),
                uniform_buffer::<OcclusionUniform>(true),
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        ),
    );
    let desc = RenderPipelineDescriptor {
        label: Some("occlusion_pipeline".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen_shader.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    };
    commands.insert_resource(OcclusionPipeline {
        layout,
        sampler: render_device.create_sampler(&SamplerDescriptor::default()),
        variants: Variants::new(OcclusionSpecializer, desc),
        cached_groups: std::array::from_fn(|_| None),
        cache_cursor: 0,
    });
}

/// Номер собранного конвейера для вида.
#[derive(Component)]
struct OcclusionPipelineId(CachedRenderPipelineId);

fn prepare_pipeline(
    mut commands: Commands,
    pipeline_cache: Res<PipelineCache>,
    pipeline: Option<ResMut<OcclusionPipeline>>,
    views: Query<(Entity, &ExtractedView, Option<&Occlusion>), With<ExtractedCamera>>,
) -> Result<(), BevyError> {
    let Some(mut pipeline) = pipeline else {
        return Ok(());
    };
    for (entity, view, occlusion) in &views {
        if occlusion.is_none_or(|o| o.radius <= 0.0 || o.strength <= 0.0) {
            commands.entity(entity).remove::<OcclusionPipelineId>();
            continue;
        }
        let id = pipeline.variants.specialize(
            &pipeline_cache,
            OcclusionKey {
                target_format: view.target_format,
            },
        )?;
        commands.entity(entity).insert(OcclusionPipelineId(id));
    }
    Ok(())
}

/// Юниформ на вид: матрицы из `ExtractedView` и числа с камеры.
fn prepare_uniforms(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut uniforms: ResMut<OcclusionUniforms>,
    views: Query<(Entity, &ExtractedView, &Occlusion, Option<&bevy::render::camera::TemporalJitter>)>,
) {
    uniforms.0.clear();
    for (entity, view, o, jitter) in &views {
        let clip_from_view = crate::gas::temporal::sampled_projection(view, jitter);
        let u = OcclusionUniform {
            view_from_clip: clip_from_view.inverse(),
            clip_from_view,
            view_from_world: view.world_from_view.to_matrix().inverse(),
            radius: o.radius,
            strength: o.strength,
            bias: o.bias,
            power: o.power,
        };
        let offset = uniforms.0.push(&u);
        commands.entity(entity).insert(OcclusionOffset(offset));
    }
    uniforms.0.write_buffer(&device, &queue);
}

/// Сам проход. Набор привязок собирается здесь: `post_process_write`
/// меняет источник с приёмником местами, и раньше не узнать, какая
/// из двух текстур сейчас источник.
fn draw_occlusion(
    view: ViewQuery<(
        &ViewTarget,
        &ViewPrepassTextures,
        &OcclusionOffset,
        &OcclusionPipelineId,
        Option<&crate::gas::hiz::ViewPrelightAo>,
    )>,
    pipeline: Option<ResMut<OcclusionPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    uniforms: Res<OcclusionUniforms>,
    fallback: Res<FallbackImage>,
    mut ctx: RenderContext,
) {
    let Some(mut pipeline) = pipeline else {
        return;
    };
    let (target, prepass, offset, id, prelight_ao) = view.into_inner();
    let Some(render_pipeline) = pipeline_cache.get_render_pipeline(id.0) else {
        return;
    };
    let (Some(uniform_buf), Some(binding)) = (uniforms.0.buffer(), uniforms.0.binding()) else {
        return;
    };
    let (Some(depth), Some(normal)) = (prepass.depth_view(), prepass.normal_view()) else {
        return;
    };
    let depth = depth.clone();
    let normal = normal.clone();
    let prelight_view = prelight_ao
        .filter(|v| v.prelight_ao_valid)
        .map_or(&fallback.d2.texture_view, |v| &v.prelight_ao_view);

    let post = target.post_process_write();
    let key: OcclusionBindKey = (
        [post.source.id(), depth.id(), normal.id(), prelight_view.id()],
        uniform_buf.id(),
    );
    let slot_idx = if let Some(found) = pipeline
        .cached_groups
        .iter()
        .position(|s| s.as_ref().is_some_and(|(k, _)| *k == key))
    {
        found
    } else {
        let idx = pipeline.cache_cursor & 3;
        pipeline.cache_cursor = pipeline.cache_cursor.wrapping_add(1);
        let bg = ctx.render_device().create_bind_group(
            "occlusion_bind_group",
            &pipeline_cache.get_bind_group_layout(&pipeline.layout),
            &BindGroupEntries::sequential((
                post.source,
                &pipeline.sampler,
                &depth,
                &normal,
                binding,
                prelight_view,
            )),
        );
        pipeline.cached_groups[idx] = Some((key, bg));
        idx
    };
    let (_, bind_group) = pipeline.cached_groups[slot_idx]
        .as_ref()
        .expect("cached occlusion bind group");

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "voxel-occlusion");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("occlusion_pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(render_pipeline);
    pass.set_bind_group(0, bind_group, &[offset.0]);
    pass.draw(0..3, 0..1);
    drop(pass);
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Resource, Default)]
    struct Order(Vec<u8>);

    #[test]
    fn contact_runs_after_opaque_and_before_water_sky_transparent_and_plumes() {
        let mut world = World::new();
        world.init_resource::<Order>();
        let mut schedule = Schedule::default();
        schedule.configure_sets(
            (
                Core3dSystems::Prepass,
                Core3dSystems::MainPass,
                Core3dSystems::EarlyPostProcess,
            )
                .chain(),
        );
        schedule.configure_sets(contact_order());
        let sky = |mut o: ResMut<Order>| o.0.push(4);
        schedule.add_systems((
            (|mut o: ResMut<Order>| o.0.push(6))
                .in_set(crate::gas::GasSystems::Composite)
                .after(Core3dSystems::MainPass),
            (|mut o: ResMut<Order>| o.0.push(5))
                .in_set(Core3dSystems::MainPass)
                .after(main_opaque_pass_3d)
                .after(crate::gas::GasSystems::Water)
                .before(main_transparent_pass_3d)
                .in_set(crate::gas::GasSystems::SkyBackground),
            sky.after(main_opaque_pass_3d)
                .after(crate::gas::GasSystems::Water)
                .before(crate::gas::GasSystems::SkyBackground)
                .before(main_transparent_pass_3d),
            (|mut o: ResMut<Order>| o.0.push(3))
                .in_set(Core3dSystems::MainPass)
                .in_set(crate::gas::GasSystems::Water)
                .after(main_opaque_pass_3d)
                .before(main_transparent_pass_3d),
            (|mut o: ResMut<Order>| o.0.push(2)).in_set(Contact),
            (|mut o: ResMut<Order>| o.0.push(1))
                .in_set(Core3dSystems::MainPass)
                .before(main_opaque_pass_3d)
                .before(Contact),
        ));
        order_contact_before_sky_passes(&mut schedule);
        schedule.run(&mut world);
        assert_eq!(world.resource::<Order>().0, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn occlusion_wgsl_early_outs_sky_before_prelight_ao_and_validates_in_naga() {
        use bevy::shader::{ShaderCache, ValidateShader};
        let src = include_str!("occlusion.wgsl");
        let sky_guard = src
            .find("if (depth_at(p, hi) <= 0.0)")
            .expect("sky depth early-out missing in occlusion.wgsl");
        let prelight_branch = src
            .find("if (ao_dims.x > 1 && ao_dims.y > 1)")
            .expect("prelight_ao_tex fast path missing in occlusion.wgsl");
        assert!(
            sky_guard < prelight_branch,
            "sky early-out must precede prelight_ao_tex consumption so sky is never darkened"
        );
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            bevy::render::render_resource::WgpuFeatures::empty(),
            bevy::render::render_resource::DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = bevy::asset::AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7411_0001),
        };
        let mut shader = Shader::from_wgsl(src.to_owned(), "occlusion.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("occlusion.wgsl failed Naga validation: {e:?}"));
    }
}
