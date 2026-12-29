//! 6-level reverse-Z Hi-Z depth pyramid, pre-lighting XeGTAO + octahedral bent normals
//! + 8-step sun-aligned contact shadows, half-res 4-mip `prev_hdr_color` for 150 m water
//! Hi-Z SSR, and 1-time packed `water_norm_foam` (`Rgba8Unorm`) keeping `water_layout <= 16/16`.

use super::{temporal, GasCamera, GasInput, Pipeline};
use crate::occlusion::Occlusion;
use bevy::core_pipeline::prepass::{PreviousViewData, ViewPrepassTextures};
use bevy::core_pipeline::FullscreenShader;
use bevy::prelude::*;
use bevy::render::camera::{ExtractedCamera, TemporalJitter};
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::ExtractedView;
use bevy::shader::Shader;
use std::sync::Arc;

pub(crate) const HIZ_MAX_MIPS: u32 = 6;
pub(crate) const PREV_HDR_MAX_MIPS: u32 = 4;

#[derive(Clone, Copy, Default, ShaderType)]
pub(crate) struct PrelightAoUniform {
    pub view_from_clip: Mat4,
    pub clip_from_view: Mat4,
    pub view_from_world: Mat4,
    pub world_from_view: Mat4,
    pub sun_dir_world: Vec4,
    pub params: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
pub(crate) struct WaterSsrUniform {
    pub prev_clip_from_world: Mat4,
    pub ssr_params: Vec4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PrevHdrSceneKey {
    pub terrain_valid: bool,
    pub terrain_dims_bits: [u32; 3],
    pub distant_bounds_bits: [u32; 3],
    pub mood_tier: u8,
    pub survey_ptr: usize,
}

impl PrevHdrSceneKey {
    pub(crate) fn from_input(input: Option<&GasInput>) -> Self {
        let Some(g) = input else {
            return Self {
                terrain_valid: true,
                terrain_dims_bits: [0; 3],
                distant_bounds_bits: [0; 3],
                mood_tier: 1,
                survey_ptr: 0,
            };
        };
        Self {
            terrain_valid: g.terrain_valid,
            terrain_dims_bits: [
                g.params.terrain.x.to_bits(),
                g.params.terrain.y.to_bits(),
                g.params.terrain.z.to_bits(),
            ],
            distant_bounds_bits: [
                g.params.distant_bounds.x.to_bits(),
                g.params.distant_bounds.y.to_bits(),
                g.params.distant_bounds.z.to_bits(),
            ],
            mood_tier: g.params.world_quality.z.round().clamp(0.0, 255.0) as u8,
            survey_ptr: g
                .ground_survey
                .as_ref()
                .map_or(0, |s| Arc::as_ptr(s) as usize),
        }
    }
}

#[derive(Resource)]
pub(crate) struct HizShaders {
    pub build: Handle<Shader>,
    pub prelight_ao: Handle<Shader>,
}

/// Per-view Hi-Z pyramid, pre-lighting XeGTAO + bent normal + contact shadow target,
/// and half-res 4-mip `prev_hdr_color` history for 150 m water Hi-Z SSR.
#[derive(Component)]
pub(crate) struct ViewPrelightAo {
    pub size: Extent3d,
    pub hiz_base_size: Extent3d,
    pub hiz_mip_count: u32,
    _hiz_tex: Texture,
    pub hiz_view: TextureView,
    hiz_mip_views: Vec<TextureView>,
    pub hiz_valid: bool,
    _prelight_ao_tex: Texture,
    pub prelight_ao_view: TextureView,
    pub prelight_ao_valid: bool,
    pub prelight_ao_enabled: bool,
    _prev_hdr_base_size: Extent3d,
    pub prev_hdr_mip_count: u32,
    pub prev_hdr_format: TextureFormat,
    _prev_hdr_tex: Texture,
    pub prev_hdr_view: TextureView,
    prev_hdr_mip_views: Vec<TextureView>,
    pub prev_clip_from_world: Mat4,
    pub curr_unjittered_clip_from_world: Mat4,
    pub prev_is_ortho: Option<bool>,
    pub prev_scene_key: Option<PrevHdrSceneKey>,
    pub prev_hdr_valid: bool,
    pub ao_uniform_offset: u32,
    pub ssr_uniform_offset: u32,
    cached_mip0_group: Option<([TextureViewId; 2], BindGroup)>,
    cached_down_groups: Vec<Option<([TextureViewId; 2], BindGroup)>>,
    cached_ao_group: Option<([TextureViewId; 3], BufferId, BindGroup)>,
    cached_prev_hdr_mip0_groups: [Option<(TextureViewId, BindGroup)>; 2],
    prev_hdr_mip0_cursor: usize,
    cached_prev_hdr_down_groups: Vec<BindGroup>,
}

pub(crate) fn mip_count_for(width: u32, height: u32, max_mips: u32) -> u32 {
    let max_dim = width.max(height).max(1);
    (max_dim.ilog2() + 1).min(max_mips.max(1))
}

pub(crate) fn half_extents(full: Extent3d) -> Extent3d {
    Extent3d {
        width: full.width.div_ceil(2).max(1),
        height: full.height.div_ceil(2).max(1),
        depth_or_array_layers: 1,
    }
}

pub(crate) fn mip_extent(base: Extent3d, mip: u32) -> Extent3d {
    Extent3d {
        width: (base.width >> mip).max(1),
        height: (base.height >> mip).max(1),
        depth_or_array_layers: 1,
    }
}

/// Match `ViewPrepassTextures.size` (`physical_target_size` first, falling back to
/// `physical_viewport_size` and `view.viewport`) so sub-viewport cameras never thrash
/// Hi-Z / prelight-AO / `prev_hdr_color` allocations between `prepare` and `Prepass`.
pub(crate) fn view_target_extent(
    physical_target_size: Option<UVec2>,
    physical_viewport_size: Option<UVec2>,
    view_viewport: UVec4,
) -> Extent3d {
    let dims = physical_target_size
        .or(physical_viewport_size)
        .unwrap_or_else(|| view_viewport.zw().max(UVec2::ONE));
    Extent3d {
        width: dims.x.max(1),
        height: dims.y.max(1),
        depth_or_array_layers: 1,
    }
}

/// Decide whether `prev_hdr_color` history remains valid across frames.
/// Resets on projection-mode flip (ortho <-> perspective), missing or discontinuous
/// `PreviousViewData` (camera cut/teleport/zoom jump), or scene/mood change.
pub(crate) fn prev_hdr_history_continuous(
    prev_scene_key: Option<PrevHdrSceneKey>,
    curr_scene_key: PrevHdrSceneKey,
    prev_is_ortho: Option<bool>,
    curr_clip_from_view: Mat4,
    curr_world_from_view: Mat4,
    prev_view: Option<&PreviousViewData>,
) -> bool {
    if !curr_scene_key.terrain_valid || prev_scene_key != Some(curr_scene_key) {
        return false;
    }
    let curr_is_ortho = curr_clip_from_view.w_axis.w.abs() > 0.5;
    if prev_is_ortho != Some(curr_is_ortho) {
        return false;
    }
    let Some(prev) = prev_view else {
        return false;
    };
    let prev_data_ortho = prev.clip_from_view.w_axis.w.abs() > 0.5;
    if prev_data_ortho != curr_is_ortho {
        return false;
    }
    let prev_world = prev.view_from_world.inverse();
    if !prev_world.is_finite() || !curr_world_from_view.is_finite() {
        return false;
    }
    let prev_fwd = (-prev_world.z_axis.truncate()).normalize_or_zero();
    let curr_fwd = (-curr_world_from_view.z_axis.truncate()).normalize_or_zero();
    let prev_up = prev_world.y_axis.truncate().normalize_or_zero();
    let curr_up = curr_world_from_view.y_axis.truncate().normalize_or_zero();
    if prev_fwd.dot(curr_fwd) < 0.85 || prev_up.dot(curr_up) < 0.85 {
        return false;
    }
    let jump = (curr_world_from_view.w_axis.truncate() - prev_world.w_axis.truncate()).length();
    if curr_is_ortho {
        let curr_span = 2.0 / curr_clip_from_view.y_axis.y.abs().max(1e-6);
        let prev_span = 2.0 / prev.clip_from_view.y_axis.y.abs().max(1e-6);
        let zoom_ratio = (curr_span / prev_span).max(prev_span / curr_span);
        if zoom_ratio > 1.5 || jump > curr_span.max(50.0) * 0.45 {
            return false;
        }
    } else {
        let curr_y = curr_clip_from_view.y_axis.y.abs().max(1e-6);
        let prev_y = prev.clip_from_view.y_axis.y.abs().max(1e-6);
        let fov_ratio = (curr_y / prev_y).max(prev_y / curr_y);
        if fov_ratio > 1.5 || jump > 250.0 {
            return false;
        }
    }
    true
}

impl ViewPrelightAo {
    pub(crate) fn new(
        device: &RenderDevice,
        prev_hdr_format: TextureFormat,
        size: Extent3d,
    ) -> Self {
        let size = Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        };
        let hiz_base_size = half_extents(size);
        let hiz_mip_count = mip_count_for(hiz_base_size.width, hiz_base_size.height, HIZ_MAX_MIPS);
        let hiz_tex = device.create_texture(&TextureDescriptor {
            label: Some("hiz reverse-z max-depth pyramid"),
            size: hiz_base_size,
            mip_level_count: hiz_mip_count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let hiz_view = hiz_tex.create_view(&TextureViewDescriptor {
            label: Some("hiz pyramid full view"),
            dimension: Some(TextureViewDimension::D2),
            base_mip_level: 0,
            mip_level_count: Some(hiz_mip_count),
            ..default()
        });
        let hiz_mip_views = (0..hiz_mip_count)
            .map(|mip| {
                hiz_tex.create_view(&TextureViewDescriptor {
                    label: Some("hiz pyramid single mip"),
                    dimension: Some(TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..default()
                })
            })
            .collect();

        let prelight_ao_tex = device.create_texture(&TextureDescriptor {
            label: Some("prelight xegtao bent-normal contact"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let prelight_ao_view = prelight_ao_tex.create_view(&TextureViewDescriptor {
            label: Some("prelight ao contact view"),
            dimension: Some(TextureViewDimension::D2),
            ..default()
        });

        let prev_hdr_base_size = half_extents(size);
        let prev_hdr_mip_count = mip_count_for(
            prev_hdr_base_size.width,
            prev_hdr_base_size.height,
            PREV_HDR_MAX_MIPS,
        );
        let prev_hdr_tex = device.create_texture(&TextureDescriptor {
            label: Some("water ssr prev_hdr_color"),
            size: prev_hdr_base_size,
            mip_level_count: prev_hdr_mip_count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: prev_hdr_format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let prev_hdr_view = prev_hdr_tex.create_view(&TextureViewDescriptor {
            label: Some("prev_hdr_color full view"),
            dimension: Some(TextureViewDimension::D2),
            base_mip_level: 0,
            mip_level_count: Some(prev_hdr_mip_count),
            ..default()
        });
        let prev_hdr_mip_views = (0..prev_hdr_mip_count)
            .map(|mip| {
                prev_hdr_tex.create_view(&TextureViewDescriptor {
                    label: Some("prev_hdr_color mip view"),
                    dimension: Some(TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..default()
                })
            })
            .collect();

        Self {
            size,
            hiz_base_size,
            hiz_mip_count,
            _hiz_tex: hiz_tex,
            hiz_view,
            hiz_mip_views,
            hiz_valid: false,
            _prelight_ao_tex: prelight_ao_tex,
            prelight_ao_view,
            prelight_ao_valid: false,
            prelight_ao_enabled: false,
            _prev_hdr_base_size: prev_hdr_base_size,
            prev_hdr_mip_count,
            prev_hdr_format,
            _prev_hdr_tex: prev_hdr_tex,
            prev_hdr_view,
            prev_hdr_mip_views,
            prev_clip_from_world: Mat4::IDENTITY,
            curr_unjittered_clip_from_world: Mat4::IDENTITY,
            prev_is_ortho: None,
            prev_scene_key: None,
            prev_hdr_valid: false,
            ao_uniform_offset: 0,
            ssr_uniform_offset: 0,
            cached_mip0_group: None,
            cached_down_groups: vec![None; hiz_mip_count.saturating_sub(1) as usize],
            cached_ao_group: None,
            cached_prev_hdr_mip0_groups: [None, None],
            prev_hdr_mip0_cursor: 0,
            cached_prev_hdr_down_groups: Vec::new(),
        }
    }

    pub(crate) fn resize_if_needed(&mut self, device: &RenderDevice, size: Extent3d) {
        let wanted = Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        };
        if self.size != wanted {
            let ao_offset = self.ao_uniform_offset;
            let ssr_offset = self.ssr_uniform_offset;
            let ao_enabled = self.prelight_ao_enabled;
            let curr_unjittered = self.curr_unjittered_clip_from_world;
            let prev_is_ortho = self.prev_is_ortho;
            let prev_scene_key = self.prev_scene_key;
            *self = Self::new(device, self.prev_hdr_format, wanted);
            self.ao_uniform_offset = ao_offset;
            self.ssr_uniform_offset = ssr_offset;
            self.prelight_ao_enabled = ao_enabled;
            self.curr_unjittered_clip_from_world = curr_unjittered;
            self.prev_is_ortho = prev_is_ortho;
            self.prev_scene_key = prev_scene_key;
        }
    }
}

#[derive(Resource)]
pub(crate) struct HizPipeline {
    hiz_mip0_layout: BindGroupLayoutDescriptor,
    hiz_mip0_pipe: CachedComputePipelineId,
    hiz_down_layout: BindGroupLayoutDescriptor,
    hiz_down_pipe: CachedComputePipelineId,
    prelight_ao_layout: BindGroupLayoutDescriptor,
    prelight_ao_pipe: CachedComputePipelineId,
    prev_hdr_layout: BindGroupLayoutDescriptor,
    prev_hdr_pipe: CachedRenderPipelineId,
    pub prev_hdr_format: TextureFormat,
    water_pack_layout: BindGroupLayoutDescriptor,
    water_pack_pipe: CachedRenderPipelineId,
    water_mip_pipe: CachedRenderPipelineId,
    linear_clamp: Sampler,
    linear_repeat: Sampler,
    ao_uniforms: DynamicUniformBuffer<PrelightAoUniform>,
    pub water_ssr_uniforms: DynamicUniformBuffer<WaterSsrUniform>,
    _water_norm_foam_tex: Texture,
    pub water_norm_foam_view: TextureView,
    water_norm_foam_mip_views: Vec<TextureView>,
    water_norm_foam_size: u32,
    water_norm_foam_packed: bool,
}

fn create_neutral_water_norm_foam(
    device: &RenderDevice,
    queue: &RenderQueue,
) -> (Texture, TextureView, Vec<TextureView>) {
    // Neutral flat normal `(128/255 * 2 - 1 ~= 0, 0)` and zero foam so Frame 0 before
    // `water_pack_pipe` finishes compiling never decodes a `(-1, -1)` tilted normal.
    let neutral_rgba: [u8; 4] = [128, 128, 0, 255];
    let tex = device.create_texture_with_data(
        queue,
        &TextureDescriptor {
            label: Some("water_norm_foam neutral fallback"),
            size: Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::MipMajor,
        &neutral_rgba,
    );
    let full = tex.create_view(&TextureViewDescriptor {
        label: Some("water_norm_foam neutral view"),
        dimension: Some(TextureViewDimension::D2),
        base_mip_level: 0,
        mip_level_count: Some(1),
        ..default()
    });
    let mip0 = tex.create_view(&TextureViewDescriptor {
        label: Some("water_norm_foam neutral mip0"),
        dimension: Some(TextureViewDimension::D2),
        base_mip_level: 0,
        mip_level_count: Some(1),
        ..default()
    });
    (tex, full, vec![mip0])
}

fn create_water_norm_foam(device: &RenderDevice, side: u32) -> (Texture, TextureView, Vec<TextureView>) {
    let side = side.max(1);
    let mips = side.ilog2() + 1;
    let tex = device.create_texture(&TextureDescriptor {
        label: Some("water_norm_foam Rgba8Unorm"),
        size: Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let full = tex.create_view(&TextureViewDescriptor {
        label: Some("water_norm_foam full view"),
        dimension: Some(TextureViewDimension::D2),
        base_mip_level: 0,
        mip_level_count: Some(mips),
        ..default()
    });
    let mip_views = (0..mips)
        .map(|mip| {
            tex.create_view(&TextureViewDescriptor {
                label: Some("water_norm_foam mip view"),
                dimension: Some(TextureViewDimension::D2),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..default()
            })
        })
        .collect();
    (tex, full, mip_views)
}

pub(crate) fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shaders: Res<HizShaders>,
    fullscreen: Res<FullscreenShader>,
) {
    let hiz_mip0_layout = BindGroupLayoutDescriptor::new(
        "hiz build mip0",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, texture_depth_2d()),
                (
                    1,
                    texture_storage_2d(TextureFormat::R32Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        ),
    );
    let hiz_mip0_pipe = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("hiz build mip0".into()),
        layout: vec![hiz_mip0_layout.clone()],
        shader: shaders.build.clone(),
        entry_point: Some("build_mip0".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let hiz_down_layout = BindGroupLayoutDescriptor::new(
        "hiz downsample mip",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (
                    1,
                    texture_storage_2d(TextureFormat::R32Float, StorageTextureAccess::WriteOnly),
                ),
                (2, texture_2d(TextureSampleType::Float { filterable: false })),
            ),
        ),
    );
    let hiz_down_pipe = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("hiz downsample mip".into()),
        layout: vec![hiz_down_layout.clone()],
        shader: shaders.build.clone(),
        entry_point: Some("downsample_mip".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let prelight_ao_layout = BindGroupLayoutDescriptor::new(
        "prelight xegtao contact",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, uniform_buffer::<PrelightAoUniform>(true)),
                (1, texture_depth_2d()),
                (2, texture_2d(TextureSampleType::Float { filterable: true })),
                (
                    3,
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        ),
    );
    let prelight_ao_pipe = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("prelight xegtao contact".into()),
        layout: vec![prelight_ao_layout.clone()],
        shader: shaders.prelight_ao.clone(),
        entry_point: Some("main".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let prev_hdr_format = if device
        .features()
        .contains(WgpuFeatures::RG11B10UFLOAT_RENDERABLE)
    {
        TextureFormat::Rg11b10Ufloat
    } else {
        TextureFormat::Rgba16Float
    };
    let prev_hdr_layout = BindGroupLayoutDescriptor::new(
        "prev_hdr_color downsample",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (3, texture_2d(TextureSampleType::Float { filterable: true })),
                (4, sampler(SamplerBindingType::Filtering)),
            ),
        ),
    );
    let prev_hdr_pipe = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("prev_hdr_color downsample".into()),
        layout: vec![prev_hdr_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shaders.build.clone(),
            entry_point: Some("fs_prev_hdr_downsample".into()),
            targets: vec![Some(ColorTargetState {
                format: prev_hdr_format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });

    let water_pack_layout = BindGroupLayoutDescriptor::new(
        "water_norm_foam pack",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (4, sampler(SamplerBindingType::Filtering)),
                (5, texture_2d(TextureSampleType::Float { filterable: true })),
                (6, texture_2d(TextureSampleType::Float { filterable: true })),
            ),
        ),
    );
    let water_pack_pipe = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("water_norm_foam pack".into()),
        layout: vec![water_pack_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shaders.build.clone(),
            entry_point: Some("fs_pack_water_norm_foam".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });
    let water_mip_pipe = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("water_norm_foam mip downsample".into()),
        layout: vec![prev_hdr_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shaders.build.clone(),
            entry_point: Some("fs_water_mip_downsample".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });

    let linear_clamp = device.create_sampler(&SamplerDescriptor {
        label: Some("hiz prev_hdr linear clamp"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        ..default()
    });
    let linear_repeat = device.create_sampler(&SamplerDescriptor {
        label: Some("water_norm_foam linear repeat"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        address_mode_w: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        ..default()
    });

    let mut water_ssr_uniforms = DynamicUniformBuffer::default();
    water_ssr_uniforms.push(&WaterSsrUniform::default());
    water_ssr_uniforms.write_buffer(&device, &queue);

    let (water_norm_foam_tex, water_norm_foam_view, water_norm_foam_mip_views) =
        create_neutral_water_norm_foam(&device, &queue);

    commands.insert_resource(HizPipeline {
        hiz_mip0_layout,
        hiz_mip0_pipe,
        hiz_down_layout,
        hiz_down_pipe,
        prelight_ao_layout,
        prelight_ao_pipe,
        prev_hdr_layout,
        prev_hdr_pipe,
        prev_hdr_format,
        water_pack_layout,
        water_pack_pipe,
        water_mip_pipe,
        linear_clamp,
        linear_repeat,
        ao_uniforms: DynamicUniformBuffer::default(),
        water_ssr_uniforms,
        _water_norm_foam_tex: water_norm_foam_tex,
        water_norm_foam_view,
        water_norm_foam_mip_views,
        water_norm_foam_size: 1,
        water_norm_foam_packed: false,
    });
}

#[allow(clippy::type_complexity)]
pub(crate) fn prepare(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut hiz: ResMut<HizPipeline>,
    input: Option<Res<GasInput>>,
    mut views: Query<
        (
            Entity,
            &ExtractedView,
            &ExtractedCamera,
            Option<&TemporalJitter>,
            Option<&PreviousViewData>,
            Option<&Occlusion>,
            Option<&mut ViewPrelightAo>,
        ),
        With<GasCamera>,
    >,
) {
    hiz.ao_uniforms.clear();
    hiz.water_ssr_uniforms.clear();
    // Slot 0 acts as a safe fallback for any view rendered without `ViewPrelightAo`.
    hiz.water_ssr_uniforms.push(&WaterSsrUniform::default());

    let sun_vec = input
        .as_ref()
        .map_or(Vec4::new(-0.55, 0.6, -0.55, 1.5), |g| g.params.sun);
    let sun_dir = sun_vec.truncate().normalize_or_zero();
    let sun_active = if sun_vec.w > 0.0 && sun_dir.y > 0.01 {
        sun_vec.w
    } else {
        0.0
    };
    let modern = input
        .as_ref()
        .map_or(1.0, |g| if g.params.world_quality.z > 0.5 { 1.0 } else { 0.0 });
    let scene_key = PrevHdrSceneKey::from_input(input.as_deref());

    for (entity, view, camera, jitter, previous, occlusion, existing) in &mut views {
        let clip_from_view = temporal::sampled_projection(view, jitter);
        let world_from_view = view.world_from_view.to_matrix();
        let view_from_world = world_from_view.inverse();
        let unjittered_clip_from_world = view.clip_from_view * view_from_world;
        let is_ortho = view.clip_from_view.w_axis.w.abs() > 0.5;
        let radius = occlusion.map_or(0.0, |o| if o.radius > 0.0 { o.radius } else { 0.0 });
        let strength = occlusion.map_or(0.0, |o| if o.radius > 0.0 { o.strength } else { 0.0 });
        let ao_enabled = strength > 0.0 && modern >= 0.5;
        let u = PrelightAoUniform {
            view_from_clip: clip_from_view.inverse(),
            clip_from_view,
            view_from_world,
            world_from_view,
            sun_dir_world: sun_dir.extend(sun_active),
            params: Vec4::new(if radius > 0.0 { radius } else { 6.5 }, strength, 7.0, modern),
        };
        let ao_offset = hiz.ao_uniforms.push(&u);
        let size = view_target_extent(
            camera.physical_target_size,
            camera.physical_viewport_size,
            view.viewport,
        );
        if let Some(mut existing) = existing {
            existing.resize_if_needed(&device, size);
            if existing.prev_hdr_valid
                && !prev_hdr_history_continuous(
                    existing.prev_scene_key,
                    scene_key,
                    existing.prev_is_ortho,
                    view.clip_from_view,
                    world_from_view,
                    previous,
                )
            {
                existing.prev_hdr_valid = false;
            }
            if !ao_enabled {
                existing.prelight_ao_valid = false;
            }
            let prev_clip = if existing.prev_hdr_valid {
                previous.map_or(existing.prev_clip_from_world, |p| p.clip_from_world)
            } else {
                unjittered_clip_from_world
            };
            let ssr_u = WaterSsrUniform {
                prev_clip_from_world: prev_clip,
                ssr_params: Vec4::new(
                    if existing.prev_hdr_valid { 1.0 } else { 0.0 },
                    existing.hiz_mip_count.saturating_sub(1) as f32,
                    existing.prev_hdr_mip_count.saturating_sub(1) as f32,
                    0.0,
                ),
            };
            let ssr_offset = hiz.water_ssr_uniforms.push(&ssr_u);
            existing.ao_uniform_offset = ao_offset;
            existing.ssr_uniform_offset = ssr_offset;
            existing.prelight_ao_enabled = ao_enabled;
            existing.curr_unjittered_clip_from_world = unjittered_clip_from_world;
            existing.prev_is_ortho = Some(is_ortho);
            existing.prev_scene_key = Some(scene_key);
        } else {
            let mut created = ViewPrelightAo::new(&device, hiz.prev_hdr_format, size);
            let ssr_u = WaterSsrUniform {
                prev_clip_from_world: unjittered_clip_from_world,
                ssr_params: Vec4::new(
                    0.0,
                    created.hiz_mip_count.saturating_sub(1) as f32,
                    created.prev_hdr_mip_count.saturating_sub(1) as f32,
                    0.0,
                ),
            };
            let ssr_offset = hiz.water_ssr_uniforms.push(&ssr_u);
            created.ao_uniform_offset = ao_offset;
            created.ssr_uniform_offset = ssr_offset;
            created.prelight_ao_enabled = ao_enabled;
            created.curr_unjittered_clip_from_world = unjittered_clip_from_world;
            created.prev_is_ortho = Some(is_ortho);
            created.prev_scene_key = Some(scene_key);
            commands.entity(entity).insert(created);
        }
    }
    hiz.ao_uniforms.write_buffer(&device, &queue);
    hiz.water_ssr_uniforms.write_buffer(&device, &queue);
}

/// Runs in `Core3dSystems::Prepass.after(GasSystems::TerrainPrepass)`:
/// builds the 6-level reverse-Z max-depth Hi-Z pyramid from the full combined
/// `prepass.depth` (meshes + GPU debris + terrain), then computes full-res
/// pre-lighting XeGTAO + octahedral bent normals + 8-step sun contact shadows.
pub(crate) fn build_hiz_and_prelight_ao(
    view: ViewQuery<(&ViewPrepassTextures, &mut ViewPrelightAo), With<GasCamera>>,
    hiz: Res<HizPipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (prepass, mut view_hiz) = view.into_inner();
    let Some(depth) = prepass.depth_view() else {
        view_hiz.hiz_valid = false;
        view_hiz.prelight_ao_valid = false;
        return;
    };

    view_hiz.resize_if_needed(ctx.render_device(), prepass.size);
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();

    // 1. Build 6-level reverse-Z max-depth Hi-Z pyramid (1/2..1/64).
    if let (Some(mip0_pipe), Some(down_pipe)) = (
        cache.get_compute_pipeline(hiz.hiz_mip0_pipe),
        cache.get_compute_pipeline(hiz.hiz_down_pipe),
    ) {
        let hiz_span = diagnostics.time_span(ctx.command_encoder(), "hiz-build");
        let mip0_key = [depth.id(), view_hiz.hiz_mip_views[0].id()];
        if view_hiz
            .cached_mip0_group
            .as_ref()
            .is_none_or(|(k, _)| *k != mip0_key)
        {
            let bg = ctx.render_device().create_bind_group(
                "hiz build mip0",
                &cache.get_bind_group_layout(&hiz.hiz_mip0_layout),
                &BindGroupEntries::with_indices(((0, depth), (1, &view_hiz.hiz_mip_views[0]))),
            );
            view_hiz.cached_mip0_group = Some((mip0_key, bg));
        }
        {
            let (_, group) = view_hiz.cached_mip0_group.as_ref().expect("hiz mip0 bg");
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("hiz build mip0"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(mip0_pipe);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(
                view_hiz.hiz_base_size.width.div_ceil(8),
                view_hiz.hiz_base_size.height.div_ceil(8),
                1,
            );
        }

        let mip_count = view_hiz.hiz_mip_count;
        for mip in 1..mip_count {
            let idx = (mip - 1) as usize;
            let down_key = [
                view_hiz.hiz_mip_views[idx].id(),
                view_hiz.hiz_mip_views[mip as usize].id(),
            ];
            if view_hiz.cached_down_groups[idx]
                .as_ref()
                .is_none_or(|(k, _)| *k != down_key)
            {
                let bg = ctx.render_device().create_bind_group(
                    "hiz downsample mip",
                    &cache.get_bind_group_layout(&hiz.hiz_down_layout),
                    &BindGroupEntries::with_indices((
                        (1, &view_hiz.hiz_mip_views[mip as usize]),
                        (2, &view_hiz.hiz_mip_views[idx]),
                    )),
                );
                view_hiz.cached_down_groups[idx] = Some((down_key, bg));
            }
            let ext = mip_extent(view_hiz.hiz_base_size, mip);
            let (_, group) = view_hiz.cached_down_groups[idx]
                .as_ref()
                .expect("hiz down bg");
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("hiz downsample mip"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(down_pipe);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(ext.width.div_ceil(8), ext.height.div_ceil(8), 1);
        }
        hiz_span.end(ctx.command_encoder());
        view_hiz.hiz_valid = true;
    } else {
        view_hiz.hiz_valid = false;
    }

    // 2. Pre-lighting XeGTAO + octahedral bent normals + 8-step sun contact shadows.
    if !view_hiz.prelight_ao_enabled {
        view_hiz.prelight_ao_valid = false;
        return;
    }
    let (Some(normals), Some(ao_pipe), Some(ao_buf), Some(ao_binding)) = (
        prepass.normal_view(),
        cache.get_compute_pipeline(hiz.prelight_ao_pipe),
        hiz.ao_uniforms.buffer(),
        hiz.ao_uniforms.binding(),
    ) else {
        view_hiz.prelight_ao_valid = false;
        return;
    };

    let ao_span = diagnostics.time_span(ctx.command_encoder(), "prelight-xegtao");
    let ao_tex_key = [depth.id(), normals.id(), view_hiz.prelight_ao_view.id()];
    let ao_buf_id = ao_buf.id();
    if view_hiz
        .cached_ao_group
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != ao_tex_key || *bk != ao_buf_id)
    {
        let bg = ctx.render_device().create_bind_group(
            "prelight xegtao contact",
            &cache.get_bind_group_layout(&hiz.prelight_ao_layout),
            &BindGroupEntries::with_indices((
                (0, ao_binding),
                (1, depth),
                (2, normals),
                (3, &view_hiz.prelight_ao_view),
            )),
        );
        view_hiz.cached_ao_group = Some((ao_tex_key, ao_buf_id, bg));
    }
    {
        let (_, _, group) = view_hiz.cached_ao_group.as_ref().expect("prelight ao bg");
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("prelight xegtao contact"),
                timestamp_writes: None,
            });
        pass.set_pipeline(ao_pipe);
        pass.set_bind_group(0, group, &[view_hiz.ao_uniform_offset]);
        pass.dispatch_workgroups(
            view_hiz.size.width.div_ceil(8),
            view_hiz.size.height.div_ceil(8),
            1,
        );
    }
    ao_span.end(ctx.command_encoder());
    view_hiz.prelight_ao_valid = true;
}

/// 1-time GPU pack of `world_vfx.water_normal` (RG) + `world_vfx.water_foam` (B)
/// into a single uncompressed `Rgba8Unorm` mipmapped texture so `water_layout` fits
/// strictly within `16/16` sampled textures with zero BC7 normal block loss.
pub(super) fn ensure_water_norm_foam(
    ctx: &mut RenderContext,
    cache: &PipelineCache,
    hiz: &mut HizPipeline,
    pipeline: &Pipeline,
) {
    if hiz.water_norm_foam_packed {
        return;
    }
    let (Some(pack_pipe), Some(mip_pipe)) = (
        cache.get_render_pipeline(hiz.water_pack_pipe),
        cache.get_render_pipeline(hiz.water_mip_pipe),
    ) else {
        return;
    };
    let target_side = pipeline
        .world_vfx
        .water_normal_view
        .texture()
        .size()
        .width
        .clamp(16, 4096);
    if hiz.water_norm_foam_size != target_side {
        let (tex, view, mips) = create_water_norm_foam(ctx.render_device(), target_side);
        hiz._water_norm_foam_tex = tex;
        hiz.water_norm_foam_view = view;
        hiz.water_norm_foam_mip_views = mips;
        hiz.water_norm_foam_size = target_side;
    }

    let pack_bg = ctx.render_device().create_bind_group(
        "water_norm_foam pack",
        &cache.get_bind_group_layout(&hiz.water_pack_layout),
        &BindGroupEntries::with_indices((
            (4, &pipeline.world_vfx.sampler),
            (5, &pipeline.world_vfx.water_normal_view),
            (6, &pipeline.world_vfx.water_foam_view),
        )),
    );
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("water_norm_foam pack mip0"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &hiz.water_norm_foam_mip_views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(pack_pipe);
        pass.set_bind_group(0, &pack_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    let mip_layout = cache.get_bind_group_layout(&hiz.prev_hdr_layout);
    for mip in 1..hiz.water_norm_foam_mip_views.len() {
        let bg = ctx.render_device().create_bind_group(
            "water_norm_foam mip",
            &mip_layout,
            &BindGroupEntries::with_indices((
                (3, &hiz.water_norm_foam_mip_views[mip - 1]),
                (4, &hiz.linear_repeat),
            )),
        );
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("water_norm_foam mip"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &hiz.water_norm_foam_mip_views[mip],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(mip_pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
    hiz.water_norm_foam_packed = true;
}

/// Downsample post-composite HDR into the half-res 4-mip `prev_hdr_color` pyramid
/// at the end of `GasSystems::Composite` and snapshot `prev_clip_from_world`.
pub(crate) fn update_prev_hdr(
    ctx: &mut RenderContext,
    cache: &PipelineCache,
    hiz: &HizPipeline,
    view_hiz: &mut ViewPrelightAo,
    post_composite_view: &TextureView,
    current_clip_from_world: Mat4,
) {
    let Some(down_pipe) = cache.get_render_pipeline(hiz.prev_hdr_pipe) else {
        return;
    };
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "prev-hdr-mips");

    let layout = cache.get_bind_group_layout(&hiz.prev_hdr_layout);
    let src_id = post_composite_view.id();
    let slot_idx = if let Some(pos) = view_hiz
        .cached_prev_hdr_mip0_groups
        .iter()
        .position(|s| s.as_ref().is_some_and(|(id, _)| *id == src_id))
    {
        pos
    } else {
        let idx = view_hiz.prev_hdr_mip0_cursor & 1;
        view_hiz.prev_hdr_mip0_cursor = view_hiz.prev_hdr_mip0_cursor.wrapping_add(1);
        let bg = ctx.render_device().create_bind_group(
            "prev_hdr_color mip0",
            &layout,
            &BindGroupEntries::with_indices(((3, post_composite_view), (4, &hiz.linear_clamp))),
        );
        view_hiz.cached_prev_hdr_mip0_groups[idx] = Some((src_id, bg));
        idx
    };
    {
        let (_, mip0_bg) = view_hiz.cached_prev_hdr_mip0_groups[slot_idx]
            .as_ref()
            .expect("prev_hdr mip0 bg");
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("prev_hdr_color mip0"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view_hiz.prev_hdr_mip_views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(down_pipe);
        pass.set_bind_group(0, mip0_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    let extra_mips = view_hiz.prev_hdr_mip_count.saturating_sub(1) as usize;
    if view_hiz.cached_prev_hdr_down_groups.len() != extra_mips {
        view_hiz.cached_prev_hdr_down_groups.clear();
        for mip in 1..view_hiz.prev_hdr_mip_count as usize {
            let bg = ctx.render_device().create_bind_group(
                "prev_hdr_color down",
                &layout,
                &BindGroupEntries::with_indices((
                    (3, &view_hiz.prev_hdr_mip_views[mip - 1]),
                    (4, &hiz.linear_clamp),
                )),
            );
            view_hiz.cached_prev_hdr_down_groups.push(bg);
        }
    }
    for (idx, bg) in view_hiz.cached_prev_hdr_down_groups.iter().enumerate() {
        let mip = idx + 1;
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("prev_hdr_color downsample"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view_hiz.prev_hdr_mip_views[mip],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(down_pipe);
        pass.set_bind_group(0, bg, &[]);
        pass.draw(0..3, 0..1);
    }

    view_hiz.prev_clip_from_world = current_clip_from_world;
    view_hiz.prev_hdr_valid = true;
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn hiz_and_prelight_ao_wgsl_validate_cleanly_in_naga_with_zero_signed_mod_or_imports() {
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        for (i, (name, src)) in [
            ("hiz_build.wgsl", include_str!("../hiz_build.wgsl")),
            ("prelight_ao.wgsl", include_str!("../prelight_ao.wgsl")),
        ]
        .into_iter()
        .enumerate()
        {
            for (line_no, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                assert!(
                    !code.trim_start().starts_with('#'),
                    "{name}:{line_no} contains forbidden directive"
                );
                assert!(
                    !code.contains('%'),
                    "{name}:{line_no} contains forbidden modulo op: `{code}`"
                );
            }
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7410_0000 + i as u128),
            };
            let mut shader = Shader::from_wgsl(src.to_owned(), name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache
                .get(i, id, &[])
                .unwrap_or_else(|e| panic!("{name} failed Naga validation: {e:?}"));
        }
    }

    #[test]
    fn hiz_pyramid_mip_chain_and_vram_budgets_match_1440p_and_odd_sizes() {
        let size_1440p = Extent3d {
            width: 2560,
            height: 1440,
            depth_or_array_layers: 1,
        };
        let base = half_extents(size_1440p);
        assert_eq!((base.width, base.height), (1280, 720));
        let hiz_mips = mip_count_for(base.width, base.height, HIZ_MAX_MIPS);
        assert_eq!(hiz_mips, 6);
        let hiz_bytes: u64 = (0..hiz_mips)
            .map(|m| {
                let e = mip_extent(base, m);
                u64::from(e.width) * u64::from(e.height) * 4
            })
            .sum();
        let hiz_mib = hiz_bytes as f64 / (1024.0 * 1024.0);
        assert!(
            (4.5..=5.1).contains(&hiz_mib),
            "1440p 6-level R32Float Hi-Z expected ~4.9 MiB, got {hiz_mib:.2} MiB"
        );

        let hdr_mips = mip_count_for(base.width, base.height, PREV_HDR_MAX_MIPS);
        assert_eq!(hdr_mips, 4);
        let hdr_bytes: u64 = (0..hdr_mips)
            .map(|m| {
                let e = mip_extent(base, m);
                u64::from(e.width) * u64::from(e.height) * 4
            })
            .sum();
        let hdr_mib = hdr_bytes as f64 / (1024.0 * 1024.0);
        assert!(
            (4.4..=5.0).contains(&hdr_mib),
            "1440p 4-mip Rg11b10Ufloat prev_hdr_color expected ~4.7-4.8 MiB, got {hdr_mib:.2} MiB"
        );

        // Tiny / odd viewport dimensions clamp mip count safely.
        assert_eq!(mip_count_for(1, 1, HIZ_MAX_MIPS), 1);
        assert_eq!(mip_count_for(1366 / 2, 768 / 2, HIZ_MAX_MIPS), 6);
        assert_eq!(PrelightAoUniform::min_size().get(), 4 * 64 + 2 * 16);
        assert_eq!(WaterSsrUniform::min_size().get(), 64 + 16);
    }

    #[test]
    fn xegtao_reconstructs_the_ray_at_the_loaded_depth_texel_on_a_slope() {
        // Reverse-Z is loaded, never filtered. An off-axis tap at +1.54
        // selects the texel at +2. Its depth came from the centre ray.
        let src = include_str!("../prelight_ao.wgsl");
        assert!(src.contains("view_pos_from_depth(center, z) - view_pos"));
        assert!(src.contains("height <= 0.002 * dlen"));
        assert_eq!(src.matches("horizon_delta(uv_").count(), 2);
        assert_eq!(src.matches("horizon_cos(delta, nv,").count(), 2);
        let tap = 1.54_f32;
        let loaded = tap.round();
        for sign in [-1., 1.] {
            let n = Vec3::new(-sign * 0.6, 0., 0.8);
            // Match the Rgb10a2Unorm normal prepass, including the
            // nonzero bin on an axis perpendicular to the plane.
            let encoded = ((n * 0.5 + Vec3::splat(0.5)) * 1023.).round();
            let packed = (encoded * (2. / 1023.) - Vec3::ONE).normalize();
            let blocks = |d: Vec3| d.length() > 0.05 && packed.dot(d) > 0.002 * d.length();
            for perspective in [false, true] {
                let depth = 120.0_f32;
                // Plane equation relative to the receiver at (0, 0, -depth).
                let rise = -n.x / n.z * sign * loaded;
                let scale = if perspective { depth / (depth + rise) } else { 1. };
                let delta = |x: f32| Vec3::new(sign * x * scale, 0., rise * scale);
                assert!(blocks(delta(tap)), "the mismatched ray invents a lip");
                assert!(!blocks(delta(loaded)), "an open slope must see the sky");
                assert!(blocks(delta(loaded) + Vec3::Z), "a real step still occludes");
                assert!(!blocks(Vec3::ZERO), "a missing depth is neutral");
            }
        }
    }

    #[test]
    fn xegtao_tangent_filter_keeps_steep_faces_and_splits_steps_at_every_zoom() {
        let src = include_str!("../prelight_ao.wgsl");
        assert!(src.contains("let gap = max(abs(dot(zn_meta.yzw, delta)), abs(dot(n_zn.yzw, delta)))"));
        assert!(!src.contains("abs(zn_meta.x) * 0.012"));
        let smooth = |q: f32| {
            let t = q.clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let horizon = |n: Vec3, d: Vec3| smooth((n.dot(d) / d.length() - 0.002) / 0.0155);
        for degrees in [0_f32, 45., 75., 80.] {
            let (sn, cs) = degrees.to_radians().sin_cos();
            let n = Vec3::new(0., sn, cs);
            let encoded = ((n * 0.5 + Vec3::splat(0.5)) * 1023.).round();
            let packed = (encoded * (2. / 1023.) - Vec3::ONE).normalize();
            // A snapped side tap lies across the slope, even when its nominal
            // slice points uphill. Also perturb beyond one 10-bit bin.
            assert_eq!(horizon(packed, Vec3::X), 0.);
            assert!(horizon((n + Vec3::X * 0.005).normalize(), Vec3::X) < 0.11);
            assert!(horizon(packed, Vec3::X + Vec3::Z) > 0.99);

            for depth in [80_f32, 8000.] {
                for perspective in [false, true] {
                    let px = 2. / 1080.;
                    let pitch = if perspective { px * depth } else { 1. };
                    let tilt = if perspective { 0.15 } else { 0. };
                    let dz = -sn * pitch / (cs + sn * (tilt - if perspective { px } else { 0. }));
                    let delta = |z: f32| {
                        let y = if perspective { px * (depth - z) } else { 1. };
                        Vec3::new(0., y + tilt * z, z)
                    };
                    let weight = |d: Vec3| {
                        let gap = packed.dot(d).abs().max(n.dot(d).abs());
                        let eps = 0.002 * d.length() + depth * f32::EPSILON;
                        1. - smooth((gap - eps) / (0.5 * pitch).clamp(0.03, 0.35))
                    };
                    assert!(weight(delta(dz)) > 0.999);
                    assert_eq!(weight(delta(dz + 6.)), 0.);
                    assert_eq!(weight(delta(dz - 20.)), 0.);
                }
            }
        }
    }

    #[test]
    fn xegtao_horizon_integral_and_octahedral_bent_normal_are_exact_and_nan_free() {
        let half_pi = std::f32::consts::FRAC_PI_2;
        let integrate_arc = |h: f32, n: f32| (-((2.0 * h - n).cos()) + n.cos() + 2.0 * h * n.sin()) * 0.25;
        for deg in -89..=89 {
            let n = (deg as f32).to_radians();
            let max_arc = (n.cos() + n * n.sin()).max(1.0);
            // Open sky (no occluders) must yield exact 1.000 visibility at every grazing angle.
            let h1_open = (n + half_pi).clamp((n - half_pi).max(0.0), n + half_pi);
            let h2_open = (n - half_pi).clamp(n - half_pi, (n + half_pi).min(0.0));
            let vis_open = ((integrate_arc(h1_open, n) + integrate_arc(h2_open, n)) / max_arc).clamp(0.0, 1.0);
            assert!(
                (vis_open - 1.0).abs() < 1e-5,
                "open-sky XeGTAO visibility drifted at {deg} deg: {vis_open}"
            );
            // Fully occluded must yield 0.000 visibility.
            let vis_closed = ((integrate_arc(0.0, n) + integrate_arc(0.0, n)) / max_arc).clamp(0.0, 1.0);
            assert!(vis_closed.abs() < 1e-5, "fully occluded XeGTAO non-zero at {deg} deg: {vis_closed}");
        }

        // Octahedral encode/decode round-trip over the unit sphere.
        let oct_encode = |n: Vec3| -> Vec2 {
            let n = n.normalize();
            let inv_l1 = 1.0 / (n.x.abs() + n.y.abs() + n.z.abs()).max(1e-6);
            let mut p = Vec2::new(n.x * inv_l1, n.y * inv_l1);
            if n.z < 0.0 {
                let sx = if p.x >= 0.0 { 1.0 } else { -1.0 };
                let sy = if p.y >= 0.0 { 1.0 } else { -1.0 };
                p = Vec2::new((1.0 - p.y.abs()) * sx, (1.0 - p.x.abs()) * sy);
            }
            p.clamp(Vec2::splat(-1.0), Vec2::splat(1.0))
        };
        let oct_decode = |e: Vec2| -> Vec3 {
            let mut v = Vec3::new(e.x, e.y, 1.0 - e.x.abs() - e.y.abs());
            if v.z < 0.0 {
                let sx = if v.x >= 0.0 { 1.0 } else { -1.0 };
                let sy = if v.y >= 0.0 { 1.0 } else { -1.0 };
                v = Vec3::new((1.0 - v.y.abs()) * sx, (1.0 - v.x.abs()) * sy, v.z);
            }
            v.normalize()
        };
        for iy in -4..=4 {
            for ix in -4..=4 {
                for iz in -4..=4 {
                    if ix == 0 && iy == 0 && iz == 0 {
                        continue;
                    }
                    let n = Vec3::new(ix as f32, iy as f32, iz as f32).normalize();
                    let rt = oct_decode(oct_encode(n));
                    assert!(
                        n.dot(rt) > 0.9999,
                        "oct round-trip mismatch for {n:?} -> {rt:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn conservative_npot_hiz_downsample_covers_1080p_1440p_1366_and_odd_viewports() {
        // Exact CPU mirror of `build_mip0` and `downsample_mip` in `hiz_build.wgsl`.
        let build_mip0 = |src_w: usize, src_h: usize, src: &[f32]| -> (usize, usize, Vec<f32>) {
            let dst_w = src_w.div_ceil(2).max(1);
            let dst_h = src_h.div_ceil(2).max(1);
            let mut dst = vec![0.0_f32; dst_w * dst_h];
            for y in 0..dst_h {
                let y0 = (y * src_h) / dst_h;
                let y1 = ((y + 1) * src_h - 1) / dst_h;
                for x in 0..dst_w {
                    let x0 = (x * src_w) / dst_w;
                    let x1 = ((x + 1) * src_w - 1) / dst_w;
                    let mut d = 0.0_f32;
                    for sy in y0..=y1 {
                        for sx in x0..=x1 {
                            d = d.max(src[sy.min(src_h - 1) * src_w + sx.min(src_w - 1)]);
                        }
                    }
                    dst[y * dst_w + x] = d;
                }
            }
            (dst_w, dst_h, dst)
        };
        let downsample_mip = |src_w: usize, src_h: usize, src: &[f32]| -> (usize, usize, Vec<f32>) {
            let dst_w = (src_w >> 1).max(1);
            let dst_h = (src_h >> 1).max(1);
            let mut dst = vec![0.0_f32; dst_w * dst_h];
            let odd_x = (src_w & 1) != 0;
            let odd_y = (src_h & 1) != 0;
            for y in 0..dst_h {
                let by = y * 2;
                let extra_y = odd_y && by + 2 < src_h;
                for x in 0..dst_w {
                    let bx = x * 2;
                    let extra_x = odd_x && bx + 2 < src_w;
                    let load = |sx: usize, sy: usize| {
                        src[sy.min(src_h - 1) * src_w + sx.min(src_w - 1)]
                    };
                    let mut d = load(bx, by)
                        .max(load(bx + 1, by))
                        .max(load(bx, by + 1))
                        .max(load(bx + 1, by + 1));
                    if extra_x {
                        d = d.max(load(bx + 2, by)).max(load(bx + 2, by + 1));
                    }
                    if extra_y {
                        d = d.max(load(bx, by + 2)).max(load(bx + 1, by + 2));
                    }
                    if extra_x && extra_y {
                        d = d.max(load(bx + 2, by + 2));
                    }
                    dst[y * dst_w + x] = d;
                }
            }
            (dst_w, dst_h, dst)
        };

        // Verify exact 1080p odd mip chain: 960x540 -> 480x270 -> 240x135 -> 120x67 -> 60x33 -> 30x16.
        let base_1080 = half_extents(Extent3d {
            width: 1920,
            height: 1080,
            depth_or_array_layers: 1,
        });
        let chain_1080: Vec<(u32, u32)> = (0..HIZ_MAX_MIPS)
            .map(|m| {
                let e = mip_extent(base_1080, m);
                (e.width, e.height)
            })
            .collect();
        assert_eq!(
            chain_1080,
            vec![
                (960, 540),
                (480, 270),
                (240, 135),
                (120, 67),
                (60, 33),
                (30, 16)
            ]
        );

        // Test 1D conservative coverage across EVERY resolution & odd chain (exact interval overlap):
        // 1920, 1080 (135->67->33->16), 1440 (45->22), 1366 (683->341->170->85->42->21), 1921, 1081, 127, 73.
        for &(full_w, full_h) in &[
            (1920usize, 1080usize),
            (2560, 1440),
            (1366, 768),
            (1921, 1081),
            (127, 73),
        ] {
            let mips = mip_count_for(
                full_w.div_ceil(2) as u32,
                full_h.div_ceil(2) as u32,
                HIZ_MAX_MIPS,
            ) as usize;
            // Check horizontal and vertical 1D projections exhaustively via separable 1-row/1-col grids.
            for (axis_len, is_x) in [(full_w, true), (full_h, false)] {
                // Sample a dense set of occluder indices spanning start, interior odd cells, and end.
                let step = (axis_len / 64).max(1);
                let mut indices: Vec<usize> = (0..axis_len).step_by(step).collect();
                for tail in axis_len.saturating_sub(16)..axis_len {
                    indices.push(tail);
                }
                indices.sort_unstable();
                indices.dedup();
                for occ in indices {
                    let (w0, h0) = if is_x { (axis_len, 1) } else { (1, axis_len) };
                    let mut src = vec![0.0_f32; w0 * h0];
                    src[occ] = 0.9;
                    let (mut cw, mut ch, mut cur) = build_mip0(w0, h0, &src);
                    for mip in 0..mips {
                        let grid = if is_x { cw } else { ch };
                        // Exact rational overlap of open intervals `(occ/axis_len, (occ+1)/axis_len)`
                        // and `(cell/grid, (cell+1)/grid)`.
                        let cell_lo = (occ * grid) / axis_len;
                        let cell_hi = (((occ + 1) * grid - 1) / axis_len).min(grid - 1);
                        for cell in cell_lo..=cell_hi {
                            assert!(
                                cur[cell] >= 0.9,
                                "missed occluder at axis_len={axis_len} occ={occ} mip={mip} grid={grid} cell={cell}"
                            );
                        }
                        if mip + 1 < mips {
                            (cw, ch, cur) = downsample_mip(cw, ch, &cur);
                        }
                    }
                }
            }
        }

        // Guard WGSL source against reintroducing the `gid + 1u == dst_dims` NPOT bug
        // and verify full-res depth + periodic water mip entry point.
        let build_wgsl = include_str!("../hiz_build.wgsl");
        assert!(!build_wgsl.contains("gid.x + 1u == dst_dims.x"));
        assert!(!build_wgsl.contains("gid.y + 1u == dst_dims.y"));
        assert!(build_wgsl.contains("fn fs_water_mip_downsample("));
        assert!(build_wgsl.contains("fract(in.uv"));

        let ao_wgsl = include_str!("../prelight_ao.wgsl");
        assert!(!ao_wgsl.contains("hiz_tex"), "prelight_ao must sample full-res depth_tex, not MAX hiz_tex");
        assert!(ao_wgsl.contains("fn sample_depth_full("));
        assert!(ao_wgsl.contains("clamp(dot(proj_u, view_dir), 0.0, 1.0)"));
        assert!(ao_wgsl.contains("if cfg.params.y <= 0.0 || cfg.params.w < 0.5"));
    }

    #[test]
    fn xegtao_grazing_and_backfacing_normals_never_violate_clamp_bounds() {
        let half_pi = 1.57079637_f32;
        for step in -100..=100 {
            let raw_dot = step as f32 * 0.01;
            let cos_n = raw_dot.clamp(0.0, 1.0);
            for sign in [-1.0_f32, 1.0] {
                let n_angle = (sign * cos_n.acos()).clamp(-half_pi, half_pi);
                let h1_lo = (n_angle - half_pi).max(0.0);
                let h1_hi = n_angle + half_pi;
                let h2_lo = n_angle - half_pi;
                let h2_hi = (n_angle + half_pi).min(0.0);
                assert!(
                    h1_lo <= h1_hi && h2_lo <= h2_hi,
                    "invalid clamp bounds for dot={raw_dot} sign={sign}: h1=[{h1_lo}, {h1_hi}], h2=[{h2_lo}, {h2_hi}]"
                );
                let h1 = 0.7_f32.clamp(h1_lo, h1_hi);
                let h2 = (-0.7_f32).clamp(h2_lo, h2_hi);
                assert!(h1.is_finite() && h2.is_finite());
            }
        }
    }

    #[test]
    fn view_target_extent_matches_prepass_on_sub_viewports_and_prev_hdr_resets_on_cuts() {
        // Sub-viewport camera: physical_target_size (2560x1440) wins over sub-viewport (1280x720).
        let sub = view_target_extent(
            Some(UVec2::new(2560, 1440)),
            Some(UVec2::new(1280, 720)),
            UVec4::new(0, 0, 1280, 720),
        );
        assert_eq!((sub.width, sub.height), (2560, 1440));
        let fallback_vp = view_target_extent(None, Some(UVec2::new(1920, 1080)), UVec4::new(0, 0, 640, 480));
        assert_eq!((fallback_vp.width, fallback_vp.height), (1920, 1080));

        let ortho_proj = Mat4::orthographic_rh(-600.0, 600.0, -337.5, 337.5, 20000.0, 0.1);
        let persp_proj = Mat4::perspective_infinite_reverse_rh(0.75, 16.0 / 9.0, 0.15);
        let world_a = Transform::from_xyz(100.0, 200.0, 300.0)
            .looking_at(Vec3::new(100.0, 0.0, 100.0), Vec3::Y)
            .to_matrix();
        let world_pan = Transform::from_xyz(110.0, 200.0, 305.0)
            .looking_at(Vec3::new(110.0, 0.0, 105.0), Vec3::Y)
            .to_matrix();
        let world_cut = Transform::from_xyz(900.0, 200.0, 900.0)
            .looking_at(Vec3::new(900.0, 0.0, 700.0), Vec3::Y)
            .to_matrix();
        let make_prev = |proj: Mat4, world: Mat4| {
            let vfw = world.inverse();
            PreviousViewData {
                view_from_world: vfw,
                clip_from_world: proj * vfw,
                clip_from_view: proj,
                world_from_clip: (proj * vfw).inverse(),
                view_from_clip: proj.inverse(),
            }
        };
        let scene_a = PrevHdrSceneKey {
            terrain_valid: true,
            terrain_dims_bits: [384.0_f32.to_bits(), 192.0_f32.to_bits(), 384.0_f32.to_bits()],
            distant_bounds_bits: [0; 3],
            mood_tier: 1,
            survey_ptr: 0x1000,
        };
        let prev_ortho = make_prev(ortho_proj, world_a);

        // Smooth ortho pan preserves history.
        assert!(prev_hdr_history_continuous(
            Some(scene_a),
            scene_a,
            Some(true),
            ortho_proj,
            world_pan,
            Some(&prev_ortho),
        ));
        // Missing PreviousViewData invalidates history.
        assert!(!prev_hdr_history_continuous(
            Some(scene_a),
            scene_a,
            Some(true),
            ortho_proj,
            world_pan,
            None,
        ));
        // Ortho -> Perspective projection flip invalidates history even at identical look-at pivot.
        assert!(!prev_hdr_history_continuous(
            Some(scene_a),
            scene_a,
            Some(true),
            persp_proj,
            world_a,
            Some(&prev_ortho),
        ));
        // Camera teleport / cut invalidates history.
        assert!(!prev_hdr_history_continuous(
            Some(scene_a),
            scene_a,
            Some(true),
            ortho_proj,
            world_cut,
            Some(&prev_ortho),
        ));
        // Scene/map change or invalid terrain invalidates history.
        let mut scene_b = scene_a;
        scene_b.survey_ptr = 0x2000;
        assert!(!prev_hdr_history_continuous(
            Some(scene_a),
            scene_b,
            Some(true),
            ortho_proj,
            world_pan,
            Some(&prev_ortho),
        ));
        let mut scene_invalid = scene_a;
        scene_invalid.terrain_valid = false;
        assert!(!prev_hdr_history_continuous(
            Some(scene_invalid),
            scene_invalid,
            Some(true),
            ortho_proj,
            world_pan,
            Some(&prev_ortho),
        ));
    }
}
