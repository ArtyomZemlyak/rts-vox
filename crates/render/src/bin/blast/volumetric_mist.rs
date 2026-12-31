//! Cloud-synced half-resolution temporal volumetric valley mist & god-rays
//! with depth-aware bilateral upsampling. Scheduled in `Core3d` after
//! `GasSystems::SkyBackground` / `GasSystems::Composite` and before
//! `EarlyPostProcess` (TAA) / `Bloom` / `Tonemapping` / `Upscaling`.

use super::super::{GasCamera, GasInput, Scene};
use bevy::{
    core_pipeline::{
        prepass::PreviousViewData, tonemapping::tonemapping, Core3d, Core3dSystems,
        FullscreenShader,
    },
    pbr::{GpuLights, LightMeta, ShadowSamplers, ViewLightsUniformOffset, ViewShadowBindings},
    post_process::bloom::bloom,
    prelude::*,
    render::{
        camera::{ExtractedCamera, TemporalJitter},
        diagnostic::RecordDiagnostics,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::{
            binding_types::{
                sampler, texture_2d, texture_2d_array, texture_3d, texture_depth_2d,
                texture_storage_2d, texture_storage_3d, uniform_buffer,
            },
            AddressMode, BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
            BindGroupLayoutEntries, BufferId, CachedComputePipelineId, CachedRenderPipelineId,
            Canonical, ColorTargetState, ColorWrites, ComputePassDescriptor,
            ComputePipelineDescriptor, DynamicUniformBuffer, Extent3d, FilterMode, FragmentState,
            MipmapFilterMode, Operations, PipelineCache, RenderPassColorAttachment,
            RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, Sampler,
            SamplerBindingType, SamplerDescriptor, SamplerId, ShaderStages, ShaderType, Specializer,
            SpecializerKey, StorageTextureAccess, Texture, TextureDataOrder, TextureDescriptor,
            TextureDimension, TextureFormat, TextureSampleType, TextureUsages, TextureView,
            TextureViewDescriptor, TextureViewDimension, TextureViewId, Variants,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{ExtractedView, ViewDepthTexture, ViewTarget},
        Render, RenderApp, RenderStartup, RenderSystems,
    },
    shader::Shader,
};
use render::{
    gas::{clouds, GasParams, GasSystems},
    world_light::Mood,
};

#[path = "volumetric_mist/basins.rs"]
mod basins;

/// Shader binding slot counts for `volumetric_mist.wgsl` (asserted in tests).
#[cfg(test)]
pub(super) const RAYMARCH_SAMPLED_TEXTURES: usize = 7;
#[cfg(test)]
pub(super) const RAYMARCH_STORAGE_BUFFERS: usize = 0;
#[cfg(test)]
pub(super) const UPSAMPLE_SAMPLED_TEXTURES: usize = 6;
#[cfg(test)]
pub(super) const UPSAMPLE_STORAGE_BUFFERS: usize = 0;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct MistProfile {
    pub enabled: bool,
    pub base_density: f32,
    pub scale_height_dm: f32,
    pub max_opacity: f32,
    pub hg_g: f32,
    pub god_ray_gain: f32,
    pub ambient_gain: f32,
    pub wisp_amp: f32,
    pub cloud_contrast: f32,
    pub near_clear_dm: f32,
    pub max_march_dm: f32,
}

/// Compute mood-calibrated volumetric mist parameters.
/// Cleanly disables on `Mood::Legacy`, diagnostic overlays (`look.y != 0`),
/// and studio pack mode (`terrain_wrap.w < 0`), while scaling gently on
/// close-up orthographic tactical views so unit silhouettes remain razor sharp.
pub(super) fn mist_profile(
    mood: Mood,
    params: &GasParams,
    is_ortho: bool,
    ortho_span_dm: f32,
) -> MistProfile {
    let legacy = mood == Mood::Legacy
        || (params.look.y as u32) != 0
        || params.world_quality.x < 0.5
        || params.world_quality.z < 0.5
        || params.terrain_wrap.w < -0.5;
    if legacy {
        return MistProfile::default();
    }

    let (base_density, scale_height_dm, max_opacity, hg_g, god_ray_gain, ambient_gain, wisp_amp) =
        match mood {
            Mood::Golden => (0.00013, 96.0, 0.34, 0.72, 0.24, 0.20, 0.28),
            Mood::Dusk => (0.00023, 118.0, 0.44, 0.76, 0.36, 0.26, 0.32),
            Mood::Overcast => (0.00019, 112.0, 0.38, 0.42, 0.08, 0.28, 0.34),
            Mood::Legacy => unreachable!(),
        };

    // Dry / high-clarity scenes without cloud shadows keep minimal god-ray contrast.
    let cloud_contrast = if matches!(mood, Mood::Golden | Mood::Dusk)
        && params.key_rgb.w > 0.01
        && params.sun.y > 0.08
    {
        (params.key_rgb.w * 2.2).clamp(0.25, 0.92)
    } else {
        0.0
    };

    // Scale gently for close-up tactical orthographic micro so units stay ultra crisp.
    let ortho_scale = if is_ortho {
        let t = ((ortho_span_dm - 120.0) / 480.0).clamp(0.0, 1.0);
        0.22 + 0.78 * (t * t * (3.0 - 2.0 * t))
    } else {
        1.0
    };

    MistProfile {
        enabled: true,
        base_density: base_density * ortho_scale,
        scale_height_dm,
        max_opacity: max_opacity * (0.45 + 0.55 * ortho_scale),
        hg_g,
        god_ray_gain,
        ambient_gain,
        wisp_amp,
        cloud_contrast,
        near_clear_dm: if is_ortho { 180.0 } else { 150.0 },
        max_march_dm: if is_ortho { 2800.0 } else { 4400.0 },
    }
}

/// Match `range_clouds::active_pivot` so volumetric god-rays lock onto the exact
/// projected cloud shadow deck across PG and non-PG maps.
pub(super) fn mist_cloud_pivot(p: &GasParams, world_size: [u32; 3], ground_y: f32) -> Vec3 {
    if p.reference_layout() {
        return clouds::PIVOT;
    }
    if p.distant.w >= 0.5 && p.distant_bounds.x > 0.0 && p.distant_bounds.z > 0.0 {
        Vec3::new(p.distant_bounds.x * 0.5, ground_y, p.distant_bounds.z * 0.5)
    } else if p.terrain.x > 0.0 && p.terrain.z > 0.0 {
        Vec3::new(
            p.terrain_origin.x + p.terrain.x * 0.5,
            ground_y,
            p.terrain_origin.z + p.terrain.z * 0.5,
        )
    } else {
        let size = if world_size[0] > 0 && world_size[2] > 0 {
            world_size
        } else {
            modding::range::stock_size()
        };
        clouds::map_pivot(size, ground_y)
    }
}

/// Mirror `gas::hiz::prev_hdr_history_continuous` so volumetric mist history
/// resets cleanly on camera cuts, teleports, orientation snaps, FOV/ortho zoom
/// jumps, projection switches, or scene/mood changes in both SMAA and TAA modes.
pub(super) fn mist_history_continuous(
    prev_scene_sig: Option<(u64, Mood, bool)>,
    curr_scene_sig: (u64, Mood, bool),
    curr_clip_from_view: Mat4,
    curr_world_from_view: Mat4,
    prev_clip_from_view: Option<Mat4>,
    prev_world_from_view: Option<Mat4>,
) -> bool {
    if prev_scene_sig != Some(curr_scene_sig) {
        return false;
    }
    let (Some(prev_clip), Some(prev_world)) = (prev_clip_from_view, prev_world_from_view) else {
        return false;
    };
    if !prev_world.is_finite() || !curr_world_from_view.is_finite() {
        return false;
    }
    let curr_is_ortho = curr_clip_from_view.w_axis.w.abs() > 0.5;
    let prev_is_ortho = prev_clip.w_axis.w.abs() > 0.5;
    if prev_is_ortho != curr_is_ortho {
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
        let prev_span = 2.0 / prev_clip.y_axis.y.abs().max(1e-6);
        let zoom_ratio = (curr_span / prev_span).max(prev_span / curr_span);
        if zoom_ratio > 1.5 || jump > curr_span.max(50.0) * 0.45 {
            return false;
        }
    } else {
        let curr_y = curr_clip_from_view.y_axis.y.abs().max(1e-6);
        let prev_y = prev_clip.y_axis.y.abs().max(1e-6);
        let fov_ratio = (curr_y / prev_y).max(prev_y / curr_y);
        if fov_ratio > 1.5 || jump > 250.0 {
            return false;
        }
    }
    true
}

/// CPU helper mirroring WGSL exponential height attenuation for unit verification.
#[cfg(test)]
#[inline]
pub(super) fn valley_height_attenuation(y_dm: f32, valley_y_dm: f32, scale_height_dm: f32) -> f32 {
    let alt = (y_dm - valley_y_dm).max(0.0);
    (-alt / scale_height_dm.max(12.0)).exp()
}

/// CPU mirror of WGSL normalized Henyey-Greenstein phase function (isotropic = 1.0).
#[cfg(test)]
#[inline]
pub(super) fn hg_phase_norm(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = (1.0 + g2 - 2.0 * g * cos_theta).max(0.002);
    (1.0 - g2) / (denom * denom.sqrt())
}

#[derive(Resource, Clone, Copy, ExtractResource)]
pub(super) struct VolumetricMistContext {
    pub mood: Mood,
    pub generation: u64,
    pub ground_y: f32,
    pub world_size: [u32; 3],
    pub density_enabled: bool,
}

impl Default for VolumetricMistContext {
    fn default() -> Self {
        Self {
            mood: Mood::default(),
            generation: 0,
            ground_y: 0.0,
            world_size: [0; 3],
            density_enabled: mist_density_enabled(),
        }
    }
}

fn mist_density_enabled() -> bool {
    // Allow optical/capture runs (RTS_MIST=0 / RTS_MIST_DENSITY=0) to disable
    // volumetric mist density while keeping the shared local-exposure pass active.
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RTS_MIST").as_deref() != Ok("0")
            && std::env::var("RTS_MIST_DENSITY").as_deref() != Ok("0")
    })
}

pub(super) fn resolve_pass_activity(
    mood: Mood,
    params: &GasParams,
    is_ortho: bool,
    ortho_span_dm: f32,
    density_enabled: bool,
) -> (MistProfile, f32, bool) {
    let prof = mist_profile(mood, params, is_ortho, ortho_span_dm);
    let mist_active = density_enabled && prof.enabled;
    // Local exposure runs whenever the modern tier-2 optical path is active,
    // even if mist density itself is disabled (`mist_cfg.z == 0.0`).
    let exposure_active = mood != Mood::Legacy
        && (params.look.y as u32) == 0
        && params.world_quality.x >= 0.5
        && params.world_quality.z > 1.5
        && params.terrain_wrap.w >= -0.5;
    let pass_active = mist_active || exposure_active;
    let mist_cfg_z = if mist_active { 1.0 } else { 0.0 };
    (prof, mist_cfg_z, pass_active)
}

fn sync_mist_context(
    scene: Option<Res<Scene>>,
    mood: Option<Res<Mood>>,
    gas: Option<Res<GasInput>>,
    mut ctx: ResMut<VolumetricMistContext>,
) {
    let (Some(scene), Some(mood), Some(gas)) = (scene, mood, gas) else {
        return;
    };
    let ground_y = if gas.params.terrain_wrap.w > 0.5 {
        gas.params.terrain_wrap.w - 1.0
    } else {
        scene.sim.ground_level() as f32
    };
    ctx.mood = *mood;
    ctx.generation = scene.generation;
    ctx.ground_y = ground_y;
    ctx.world_size = scene.sim.size();
}

#[derive(Clone, Copy, Default, ShaderType)]
struct VolumetricMistUniform {
    world_from_clip: Mat4,
    prev_clip_from_world: Mat4,
    camera: Vec4,
    forward: Vec4, // xyz: shadow cascade depth axis, w: wet-layer response
    sun: Vec4,
    key_rgb: Vec4,
    sky: Vec4,
    cloud_pivot: Vec4,
    valley_cfg: Vec4,
    march_cfg: Vec4,
    mist_cfg: Vec4,
    scatter_cfg: Vec4,
    temporal_cfg: Vec4,
    basin_uv: Vec4,
}

#[derive(Resource)]
struct VolumetricMistShader(Handle<Shader>);

struct UpsampleSpecializer;

#[derive(PartialEq, Eq, Hash, Clone, Copy, SpecializerKey)]
struct UpsampleKey {
    target_format: TextureFormat,
}

impl Specializer<RenderPipeline> for UpsampleSpecializer {
    type Key = UpsampleKey;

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

#[derive(PartialEq, Eq)]
struct MarchBindings {
    textures: [TextureViewId; 10],
    uniforms: [BufferId; 2],
    shadow_sampler: SamplerId,
}

#[derive(Component)]
struct ViewVolumetricMist {
    full_size: Extent3d,
    half_size: Extent3d,
    _mist_tex: [Texture; 2],
    mist_views: [TextureView; 2],
    _depth_tex: [Texture; 2],
    depth_views: [TextureView; 2],
    _meter: Texture,
    meter_view: TextureView,
    read_idx: usize,
    frame_index: u32,
    history_valid: bool,
    enabled: bool,
    prev_sampled_clip_from_world: Mat4,
    prev_clip_from_view: Option<Mat4>,
    prev_world_from_view: Option<Mat4>,
    prev_scene_sig: Option<(u64, Mood, bool)>,
    uniform_offset: u32,
    upsample_pipe: CachedRenderPipelineId,
    cached_raymarch_bg: [Option<(MarchBindings, BindGroup)>; 2],
    cached_upsample_bg: [Option<([TextureViewId; 6], BufferId, BindGroup)>; 2],
}

/// One group of half-size mist rays covers sixteen full-resolution pixels
/// on each axis. The eight range slices are rebuilt for each frame.
fn exposure_extent(full: Extent3d) -> Extent3d {
    Extent3d {
        width: full.width.max(1).div_ceil(16),
        height: full.height.max(1).div_ceil(16),
        depth_or_array_layers: 8,
    }
}

impl ViewVolumetricMist {
    fn new(
        device: &RenderDevice,
        full_size: Extent3d,
        upsample_pipe: CachedRenderPipelineId,
    ) -> Self {
        let full_size = Extent3d {
            width: full_size.width.max(1),
            height: full_size.height.max(1),
            depth_or_array_layers: 1,
        };
        let half_size = Extent3d {
            width: full_size.width.div_ceil(2).max(1),
            height: full_size.height.div_ceil(2).max(1),
            depth_or_array_layers: 1,
        };
        let make_pair = |label: &'static str, format: TextureFormat| {
            let mk = || {
                let t = device.create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: half_size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                    view_formats: &[],
                });
                let v = t.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2),
                    ..default()
                });
                (t, v)
            };
            let (t0, v0) = mk();
            let (t1, v1) = mk();
            ([t0, t1], [v0, v1])
        };
        let (mist_tex, mist_views) = make_pair("volumetric_mist_half", TextureFormat::Rgba16Float);
        let (depth_tex, depth_views) =
            make_pair("volumetric_mist_depth_half", TextureFormat::R32Float);
        let meter = device.create_texture(&TextureDescriptor {
            label: Some("scene_exposure_grid"),
            size: exposure_extent(full_size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let meter_view = meter.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D3),
            ..default()
        });
        Self {
            full_size,
            half_size,
            _mist_tex: mist_tex,
            mist_views,
            _depth_tex: depth_tex,
            depth_views,
            _meter: meter,
            meter_view,
            read_idx: 0,
            frame_index: 0,
            history_valid: false,
            enabled: false,
            prev_sampled_clip_from_world: Mat4::IDENTITY,
            prev_clip_from_view: None,
            prev_world_from_view: None,
            prev_scene_sig: None,
            uniform_offset: 0,
            upsample_pipe,
            cached_raymarch_bg: [None, None],
            cached_upsample_bg: [None, None],
        }
    }

    fn resize_if_needed(&mut self, device: &RenderDevice, full_size: Extent3d) {
        let wanted = Extent3d {
            width: full_size.width.max(1),
            height: full_size.height.max(1),
            depth_or_array_layers: 1,
        };
        if self.full_size != wanted {
            let pipe = self.upsample_pipe;
            *self = Self::new(device, wanted, pipe);
        }
    }
}

#[derive(Resource)]
struct VolumetricMistGpu {
    raymarch_layout: BindGroupLayoutDescriptor,
    raymarch_pipe: CachedComputePipelineId,
    upsample_layout: BindGroupLayoutDescriptor,
    upsample_variants: Variants<RenderPipeline, UpsampleSpecializer>,
    linear_clamp: Sampler,
    _cloud_tex: Texture,
    cloud_view: TextureView,
    basins: basins::Basins,
    uniforms: DynamicUniformBuffer<VolumetricMistUniform>,
}

fn init_volumetric_mist_gpu(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shader: Res<VolumetricMistShader>,
    fullscreen: Res<FullscreenShader>,
) {
    let raymarch_layout = BindGroupLayoutDescriptor::new(
        "volumetric_mist_raymarch_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, uniform_buffer::<VolumetricMistUniform>(true)),
                (1, texture_depth_2d()),
                (2, texture_2d(TextureSampleType::Float { filterable: true })),
                (3, texture_2d(TextureSampleType::Float { filterable: false })),
                (4, texture_2d(TextureSampleType::Float { filterable: true })),
                (5, sampler(SamplerBindingType::Filtering)),
                (
                    6,
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
                (
                    7,
                    texture_storage_2d(TextureFormat::R32Float, StorageTextureAccess::WriteOnly),
                ),
                (8, texture_2d(TextureSampleType::Float { filterable: true })),
                (9, texture_2d_array(TextureSampleType::Depth)),
                (10, sampler(SamplerBindingType::Comparison)),
                (11, uniform_buffer::<GpuLights>(true)),
                (12, texture_2d(TextureSampleType::Float { filterable: true })),
                (
                    17,
                    texture_storage_3d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        ),
    );
    let raymarch_pipe = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("volumetric_mist_raymarch".into()),
        layout: vec![raymarch_layout.clone()],
        shader: shader.0.clone(),
        entry_point: Some("raymarch_mist".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let upsample_layout = BindGroupLayoutDescriptor::new(
        "volumetric_mist_upsample_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (12, texture_2d(TextureSampleType::Float { filterable: false })),
                (13, texture_depth_2d()),
                (14, texture_2d(TextureSampleType::Float { filterable: false })),
                (15, texture_2d(TextureSampleType::Float { filterable: false })),
                (16, uniform_buffer::<VolumetricMistUniform>(true)),
                (18, texture_3d(TextureSampleType::Float { filterable: true })),
                (5, sampler(SamplerBindingType::Filtering)),
                (8, texture_2d(TextureSampleType::Float { filterable: true })),
            ),
        ),
    );
    let upsample_desc = RenderPipelineDescriptor {
        label: Some("volumetric_mist_upsample".into()),
        layout: vec![upsample_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            entry_point: Some("upsample_mist".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    };

    let linear_clamp = device.create_sampler(&SamplerDescriptor {
        label: Some("volumetric_mist_linear_clamp"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Nearest,
        ..default()
    });

    // Upload the exact same periodic R8 cloud transmission mask used by `clouds.rs`
    // so volumetric sun shafts remain locked to ground cloud shadows.
    let cookie = clouds::cookie();
    let cloud_tex = device.create_texture_with_data(
        &queue,
        &TextureDescriptor {
            label: Some("volumetric_mist_cloud_deck"),
            size: cookie.texture_descriptor.size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::MipMajor,
        cookie.data.as_deref().unwrap_or(&[255]),
    );
    let cloud_view = cloud_tex.create_view(&TextureViewDescriptor::default());

    commands.insert_resource(VolumetricMistGpu {
        raymarch_layout,
        raymarch_pipe,
        upsample_layout,
        upsample_variants: Variants::new(UpsampleSpecializer, upsample_desc),
        linear_clamp,
        _cloud_tex: cloud_tex,
        cloud_view,
        basins: basins::Basins::new(&device, &queue, None),
        uniforms: DynamicUniformBuffer::default(),
    });
}

fn temporal_settings(quality: f32, history: bool, frame: u32, reference: bool) -> Vec4 {
    // An optical A/B still raymarches the mist. A fixed sample phase with
    // no history avoids both drift and carry-over from the first trajectory.
    if reference {
        Vec4::new(0.0, 0.16, 0.0, quality)
    } else {
        Vec4::new(if history { 1.0 } else { 0.0 }, 0.16, (frame & 63) as f32, quality)
    }
}

// Only the low, surveyed aerosol uses this response. The value is fixed
// before the first history sample and cannot change between camera views.
fn wet_response(enabled: bool, quality: f32, basin_uv: Vec4) -> f32 {
    if enabled && quality > 1.5 && basin_uv.x > 0.0 {
        0.125
    } else {
        0.0
    }
}

fn mist_depth_enabled() -> bool {
    // Saturate the *additional* surveyed moisture, including its incident
    // solar attenuation. The dry haze, dust and maps without basins are
    // independent. Set RTS_MIST_DEPTH=0 for a reference capture.
    static DEPTH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEPTH.get_or_init(|| std::env::var("RTS_MIST_DEPTH").as_deref() != Ok("0"))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare_volumetric_mist(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    gas: Option<Res<GasInput>>,
    mist_ctx: Option<Res<VolumetricMistContext>>,
    gpu: Option<ResMut<VolumetricMistGpu>>,
    mut views: Query<
        (
            Entity,
            &ExtractedView,
            &ExtractedCamera,
            Option<&TemporalJitter>,
            Option<&PreviousViewData>,
            Option<&mut ViewVolumetricMist>,
        ),
        With<GasCamera>,
    >,
) -> Result<(), BevyError> {
    let (Some(gas), Some(mist_ctx), Some(mut gpu)) = (gas, mist_ctx, gpu) else {
        return Ok(());
    };
    let changed = gpu.basins.sync(&device, &queue, &gas);
    let basin_uv = gpu.basins.uv;
    gpu.uniforms.clear();
    let params = &gas.params;
    let wet = wet_response(mist_depth_enabled(), params.world_quality.z, basin_uv);
    let pivot = mist_cloud_pivot(params, mist_ctx.world_size, mist_ctx.ground_y);
    let sun_dir = params.sun.truncate().normalize_or_zero();
    let sun_vis = if params.sun.w > 0.01 && sun_dir.y > 0.02 {
        ((sun_dir.y - 0.02) / 0.14).clamp(0.0, 1.0)
    } else {
        0.0
    };

    for (entity, view, camera, jitter, prev_view, existing) in &mut views {
        let mut sampled_proj = view.clip_from_view;
        if let Some(j) = jitter {
            let sz = view.viewport.zw().max(UVec2::ONE).as_vec2();
            j.jitter_projection(&mut sampled_proj, sz);
        }
        let world_from_view = view.world_from_view.to_matrix();
        let view_from_world = world_from_view.inverse();
        let forward = (-world_from_view.z_axis.truncate()).normalize_or_zero().extend(wet);
        // The depth stored by this pass came from the jittered projection.
        // Match that exact pixel lattice when reading the next frame.
        let sampled_clip_from_world = sampled_proj * view_from_world;
        let world_from_clip = world_from_view * sampled_proj.inverse();
        let is_ortho = view.clip_from_view.w_axis.w.abs() > 0.5;
        let ortho_span = if is_ortho {
            2.0 / view.clip_from_view.y_axis.y.abs().max(1e-5)
        } else {
            0.0
        };
        let (prof, mist_cfg_z, pass_active) = resolve_pass_activity(
            mist_ctx.mood,
            params,
            is_ortho,
            ortho_span,
            mist_ctx.density_enabled,
        );
        let dims = camera
            .physical_target_size
            .or(camera.physical_viewport_size)
            .unwrap_or_else(|| view.viewport.zw().max(UVec2::ONE));
        let full_size = Extent3d {
            width: dims.x.max(1),
            height: dims.y.max(1),
            depth_or_array_layers: 1,
        };
        let upsample_pipe = gpu.upsample_variants.specialize(
            &cache,
            UpsampleKey {
                target_format: view.target_format,
            },
        )?;

        let scene_sig = (mist_ctx.generation, mist_ctx.mood, is_ortho);
        let (history_valid, prev_clip, frame_idx) = if let Some(mut v) = existing {
            v.resize_if_needed(&device, full_size);
            v.upsample_pipe = upsample_pipe;
            v.enabled = pass_active;
            let prev_clip_mat = prev_view
                .map(|p| p.clip_from_view)
                .or(v.prev_clip_from_view);
            let prev_world_mat = prev_view
                .map(|p| p.view_from_world.inverse())
                .or(v.prev_world_from_view);
            let continuous = v.history_valid && !changed
                && mist_history_continuous(
                    v.prev_scene_sig,
                    scene_sig,
                    view.clip_from_view,
                    world_from_view,
                    prev_clip_mat,
                    prev_world_mat,
                );
            // Only a completed draw makes this matrix a valid history.
            // Skipped frames (including a pipeline reload) leave it invalid.
            v.history_valid = false;
            let prev_c = if continuous {
                v.prev_sampled_clip_from_world
            } else {
                sampled_clip_from_world
            };
            v.prev_scene_sig = Some(scene_sig);
            v.prev_sampled_clip_from_world = sampled_clip_from_world;
            v.prev_clip_from_view = Some(view.clip_from_view);
            v.prev_world_from_view = Some(world_from_view);
            v.frame_index = v.frame_index.wrapping_add(1);
            let fi = v.frame_index;
            let u = VolumetricMistUniform {
                world_from_clip,
                prev_clip_from_world: prev_c,
                camera: view.world_from_view.translation().extend(params.world_quality.y),
                forward,
                sun: params.sun,
                key_rgb: params.key_rgb,
                sky: params.sky,
                cloud_pivot: pivot.extend(prof.cloud_contrast),
                valley_cfg: Vec4::new(
                    mist_ctx.ground_y,
                    prof.scale_height_dm,
                    prof.wisp_amp,
                    if is_ortho { 1.0 } else { 0.0 },
                ),
                march_cfg: Vec4::new(
                    prof.max_march_dm,
                    prof.near_clear_dm,
                    full_size.width as f32,
                    full_size.height as f32,
                ),
                mist_cfg: Vec4::new(
                    prof.base_density,
                    prof.max_opacity,
                    mist_cfg_z,
                    1.0,
                ),
                scatter_cfg: Vec4::new(prof.hg_g, prof.god_ray_gain, prof.ambient_gain, sun_vis),
                basin_uv,
                temporal_cfg: temporal_settings(
                    params.world_quality.z, continuous, fi, gas.optical_reference,
                ),
            };
            v.uniform_offset = gpu.uniforms.push(&u);
            continue;
        } else {
            (false, sampled_clip_from_world, 0u32)
        };

        let mut created = ViewVolumetricMist::new(&device, full_size, upsample_pipe);
        created.enabled = pass_active;
        created.prev_scene_sig = Some(scene_sig);
        created.prev_sampled_clip_from_world = sampled_clip_from_world;
        created.prev_clip_from_view = Some(view.clip_from_view);
        created.prev_world_from_view = Some(world_from_view);
        let u = VolumetricMistUniform {
            world_from_clip,
            prev_clip_from_world: prev_clip,
            camera: view.world_from_view.translation().extend(params.world_quality.y),
            forward,
            sun: params.sun,
            key_rgb: params.key_rgb,
            sky: params.sky,
            cloud_pivot: pivot.extend(prof.cloud_contrast),
            valley_cfg: Vec4::new(
                mist_ctx.ground_y,
                prof.scale_height_dm,
                prof.wisp_amp,
                if is_ortho { 1.0 } else { 0.0 },
            ),
            march_cfg: Vec4::new(
                prof.max_march_dm,
                prof.near_clear_dm,
                full_size.width as f32,
                full_size.height as f32,
            ),
            mist_cfg: Vec4::new(
                prof.base_density,
                prof.max_opacity,
                mist_cfg_z,
                1.0,
            ),
            scatter_cfg: Vec4::new(prof.hg_g, prof.god_ray_gain, prof.ambient_gain, sun_vis),
            basin_uv,
            temporal_cfg: temporal_settings(
                params.world_quality.z, history_valid, frame_idx, gas.optical_reference,
            ),
        };
        created.uniform_offset = gpu.uniforms.push(&u);
        commands.entity(entity).insert(created);
    }

    gpu.uniforms.write_buffer(&device, &queue);
    Ok(())
}

fn draw_volumetric_mist(
    view: ViewQuery<
        (
            &ViewTarget,
            &ViewDepthTexture,
            &mut ViewVolumetricMist,
            &ViewShadowBindings,
            &ViewLightsUniformOffset,
        ),
        With<GasCamera>,
    >,
    lights: Res<LightMeta>,
    samplers: Res<ShadowSamplers>,
    gpu: Option<Res<VolumetricMistGpu>>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let Some(gpu) = gpu else {
        return;
    };
    let (target, view_depth, mut vm, shadows, offset) = view.into_inner();
    if !vm.enabled {
        vm.history_valid = false;
        return;
    }
    if !view_depth
        .texture
        .usage()
        .contains(TextureUsages::TEXTURE_BINDING)
    {
        return;
    }
    let (Some(raymarch_pipe), Some(upsample_pipe), Some(u_binding), Some(u_buf)) = (
        cache.get_compute_pipeline(gpu.raymarch_pipe),
        cache.get_render_pipeline(vm.upsample_pipe),
        gpu.uniforms.binding(),
        gpu.uniforms.buffer(),
    ) else {
        return;
    };
    let (Some(shadow_binding), Some(shadow_buffer)) =
        (lights.view_gpu_lights.binding(), lights.view_gpu_lights.buffer())
    else {
        vm.history_valid = false;
        return;
    };
    let shadow_map = &shadows.directional_light_depth_texture_view;
    let shadow_sampler = &samplers.directional_light_comparison_sampler;
    let u_buf_id = u_buf.id();

    let read_i = vm.read_idx;
    let write_i = 1 - read_i;
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "volumetric-mist");

    // 1. The source must be the same HDR image for both passes. Acquire it
    // only after all fallible resource and pipeline checks.
    let post = target.post_process_write();
    let key = MarchBindings {
        textures: [
            view_depth.view().id(),
            vm.mist_views[read_i].id(),
            vm.depth_views[read_i].id(),
            gpu.cloud_view.id(),
            gpu.basins.view.id(),
            vm.mist_views[write_i].id(),
            vm.depth_views[write_i].id(),
            shadow_map.id(),
            post.source.id(),
            vm.meter_view.id(),
        ],
        uniforms: [u_buf_id, shadow_buffer.id()],
        shadow_sampler: shadow_sampler.id(),
    };
    if vm.cached_raymarch_bg[read_i]
        .as_ref()
        .is_none_or(|(cached, _)| *cached != key)
    {
        let bg = ctx.render_device().create_bind_group(
            "volumetric_mist_raymarch_bg",
            &cache.get_bind_group_layout(&gpu.raymarch_layout),
            &BindGroupEntries::with_indices((
                (0, u_binding.clone()),
                (1, view_depth.view()),
                (2, &vm.mist_views[read_i]),
                (3, &vm.depth_views[read_i]),
                (4, &gpu.cloud_view),
                (5, &gpu.linear_clamp),
                (6, &vm.mist_views[write_i]),
                (7, &vm.depth_views[write_i]),
                (8, &gpu.basins.view),
                (9, shadow_map),
                (10, shadow_sampler),
                (11, shadow_binding),
                (12, post.source),
                (17, &vm.meter_view),
            )),
        );
        vm.cached_raymarch_bg[read_i] = Some((key, bg));
    }
    let rm_bg = &vm.cached_raymarch_bg[read_i].as_ref().unwrap().1;
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("volumetric_mist_raymarch"),
                timestamp_writes: None,
            });
        pass.set_pipeline(raymarch_pipe);
        pass.set_bind_group(0, rm_bg, &[vm.uniform_offset, offset.offset]);
        pass.dispatch_workgroups(
            vm.half_size.width.div_ceil(8),
            vm.half_size.height.div_ceil(8),
            1,
        );
    }

    // 2. Depth-aware bilateral upsample and local exposure in scene-linear HDR.
    let up_tex_key = [
        post.source.id(),
        vm.meter_view.id(),
        gpu.basins.view.id(),
        view_depth.view().id(),
        vm.mist_views[write_i].id(),
        vm.depth_views[write_i].id(),
    ];
    if vm.cached_upsample_bg[write_i]
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != up_tex_key || *bk != u_buf_id)
    {
        let bg = ctx.render_device().create_bind_group(
            "volumetric_mist_upsample_bg",
            &cache.get_bind_group_layout(&gpu.upsample_layout),
            &BindGroupEntries::with_indices((
                (12, post.source),
                (13, view_depth.view()),
                (14, &vm.mist_views[write_i]),
                (15, &vm.depth_views[write_i]),
                (16, u_binding),
                (18, &vm.meter_view),
                (5, &gpu.linear_clamp),
                (8, &gpu.basins.view),
            )),
        );
        vm.cached_upsample_bg[write_i] = Some((up_tex_key, u_buf_id, bg));
    }
    let up_bg = &vm.cached_upsample_bg[write_i].as_ref().unwrap().2;
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("volumetric_mist_upsample"),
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
        pass.set_pipeline(upsample_pipe);
        pass.set_bind_group(0, up_bg, &[vm.uniform_offset]);
        pass.draw(0..3, 0..1);
    }

    vm.read_idx = write_i;
    vm.history_valid = true;
    span.end(ctx.command_encoder());
}

pub(super) struct VolumetricMistPlugin;

impl Plugin for VolumetricMistPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VolumetricMistContext>()
            .add_plugins(ExtractResourcePlugin::<VolumetricMistContext>::default())
            .add_systems(
                PostUpdate,
                sync_mist_context.after(super::super::world_quality::publish),
            );

        if app.get_sub_app(RenderApp).is_none()
            || !app.world().contains_resource::<Assets<Shader>>()
        {
            return;
        }
        let shader = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wgsl(
                render::gas::with_view_shadow_bindings(&render::gas::world_shader_source(
                    "bin/blast/volumetric_mist.wgsl",
                    include_str!("volumetric_mist.wgsl"),
                )),
                "render/src/bin/blast/volumetric_mist.wgsl",
            ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(VolumetricMistShader(shader))
            .add_systems(RenderStartup, init_volumetric_mist_gpu)
            .add_systems(
                Render,
                prepare_volumetric_mist.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                draw_volumetric_mist
                    .after(GasSystems::SkyBackground)
                    .after(GasSystems::Composite)
                    .after(super::super::meter_linear::CompositeCard)
                    .before(render::nuclear_volume::NuclearVolumetricSystems::Render)
                    .before(Core3dSystems::EarlyPostProcess)
                    .before(bloom)
                    .before(tonemapping),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mist_depth_saturates_only_the_surveyed_low_layer() {
        assert_eq!(wet_response(false, 2., Vec4::ONE), 0.);
        assert_eq!(wet_response(true, 1., Vec4::ONE), 0.);
        assert_eq!(wet_response(true, 2., Vec4::ZERO), 0.);
        let knee = f64::from(wet_response(true, 2., Vec4::ONE));
        let density = |humidity: f64, layer: f64, k: f64| {
            let source = 6.4 * humidity;
            0.35 + 0.18 * humidity + source / (1. + k * source) * layer
        };
        assert_eq!(density(0., 1., knee), density(0., 1., 0.));
        assert_eq!(density(1., 0., knee), density(1., 0., 0.));
        let mut last = 0.;
        for i in 0..=255 {
            let h = f64::from(i) / 255.;
            let value = density(h, 1., knee);
            assert!(value > last && value <= density(h, 1., 0.));
            last = value;
        }
        // Saturated, level 100 m Dusk sightline at mean wisp. Excludes
        // mineral dust to isolate the low-density layer under test.
        let opacity = |k| 1. - (-850. * 0.00023 * 0.47 * density(1., 1., k)).exp();
        assert!(opacity(0.) > 0.44);
        assert!((0.30..0.34).contains(&opacity(knee)));
    }

    #[test]
    fn mist_depth_solar_column_matches_numerical_inversion_area() {
        for ceiling in [26_f64, 66., 78., 118.] {
            let bottom = ceiling - 38.;
            for start in [-20_f64, 0., bottom, ceiling, ceiling + 37., ceiling + 40.] {
                let t = ((start - bottom) / 76.).clamp(0., 1.);
                let column = (bottom - start).max(0.) + 38. * (1. - t).powi(3) * (1. + t);
                let ds = (ceiling + 38. - start).max(0.) / 512.;
                let reference: f64 = (0..512).map(|i| {
                    let y = start + ds * (f64::from(i) + 0.5);
                    let x = ((y - bottom) / 76.).clamp(0., 1.);
                    ds * (1. - x * x * (3. - 2. * x))
                }).sum();
                assert!((reference - column).abs() < 0.001);
            }
        }
        let shader = include_str!("volumetric_mist.wgsl");
        assert!(shader.contains("u.forward.w, sun_inv_h"));
        assert!(shader.contains("up_u.forward.w, 0.0"));
        assert!(shader.contains("sunlight *= exp(-solar_tau)"));
        assert!(shader.contains("let steps = 16u;"));
    }

    #[test]
    fn optical_pairs_keep_rays_but_never_mix_the_previous_exposure() {
        let start = temporal_settings(2., false, 0, true);
        assert_eq!(start, Vec4::new(0., 0.16, 0., 2.));
        assert_eq!(temporal_settings(2., true, 127, true), start);
        assert_eq!(temporal_settings(2., true, 127, false), Vec4::new(1., 0.16, 63., 2.));
        assert_eq!(temporal_settings(1., false, 65, false), Vec4::new(0., 0.16, 1., 1.));
    }

    #[test]
    fn equal_density_fog_samples_cover_the_same_mass_in_both_view_directions() {
        // Independent double precision reference for the two branches of the
        // valley integral. The shader uses the same 16 samples as before.
        let cumulative = |h: f64| if h < 0. { h } else { -(-h).exp_m1() };
        for (start, end) in [(0_f32, 14_f32), (-5., 26.), (0.05, 3.), (0.44, 0.44), (-4., -1.)] {
            for (a, b) in [(start, end), (end, start)] {
                let lo = a.min(b);
                let hi = a.max(b);
                let span = hi - lo;
                let flat = hi.min(0.) - lo.min(0.);
                let mass = flat + (-lo.max(0.)).exp() - (-hi.max(0.)).exp();
                let mut last = -1.;
                for i in 0..16 {
                    let u = (i as f32 + 0.5) / 16.;
                    let weight = if b < a { 1. - u } else { u } * mass;
                    let t = if span < 0.006 || hi <= 0. {
                        u
                    } else {
                        let top = (weight - flat).max(0.) * lo.max(0.).exp();
                        let run = weight.min(flat) - (1. - top).max(1e-8).ln();
                        if a > b { 1. - run / span } else { run / span }
                    };
                    assert!(t > last && t < 1.);
                    last = t;
                    if a == b {
                        assert_eq!(u, t);
                        continue;
                    }
                    let f = cumulative(f64::from(a + t * (b - a))) - cumulative(f64::from(a));
                    let total = cumulative(f64::from(b)) - cumulative(f64::from(a));
                    assert!((f / total - f64::from(u)).abs() < 5e-6);
                }
            }
        }
    }

    #[test]
    fn a_thin_foreground_cannot_inherit_the_mountains_optical_depth() {
        let mut p = GasParams::default();
        p.world_quality = Vec4::new(1.0, 0.0, 2.0, 0.0);
        for mood in [Mood::Golden, Mood::Dusk] {
            mood.for_site(render::look::scene(), &mut p, true);
            let f = mist_profile(mood, &p, false, 0.);
            let opacity = |distance: f32, wisp: f32| {
                let extent = (distance.min(f.max_march_dm) - f.near_clear_dm).max(0.);
                let tau = extent * f.base_density * 0.47 * wisp;
                1. - (-tau).exp()
            };
            let upper = 1. + 0.5 * f.wisp_amp;
            assert_eq!(opacity(65., upper), 0.);
            assert!(opacity(225., upper) < 0.011);
            assert!(opacity(2050., 1.) > 0.1);
        }
    }

    #[test]
    fn half_rate_mist_respects_the_exact_ray_and_uses_depth_on_alternating_edges() {
        let choose = |px: [u32; 2], full: f32, taps: [f32; 4]| {
            let frac = px.map(|v| (v % 2) as f32 * 0.5);
            let [x, y] = frac;
            if x == 0. && y == 0. {
                assert_eq!(taps[0], full);
                return Some(full);
            }
            let bu = [(1. - x) * (1. - y), x * (1. - y), (1. - x) * y, x * y];
            let mut best = None;
            let (mut closest, mut weight, mut sum) = (0_f32, 0_f32, 0_f32);
            for (d, b) in taps.into_iter().zip(bu) {
                if (d <= 0.) != (full <= 0.) { continue; }
                let err = (d - full).abs() / d.max(full).max(1e-6);
                let wd = (-14. * err).exp();
                if wd > closest {
                    best = Some(d);
                    closest = wd;
                }
                weight += b * wd;
                sum += d * b * wd;
            }
            if weight > (0.125 * closest).max(1e-5) { Some(sum / weight) } else { best }
        };
        let (near, far) = (0.001, 0.0005);
        assert_eq!(choose([100, 100], near, [near, far, far, far]), Some(near));
        assert_eq!(choose([101, 100], far, [near, near, far, far]), Some(far));
        assert_eq!(choose([100, 101], far, [near, far, near, far]), Some(far));
        assert_eq!(choose([101, 101], far, [far; 4]), Some(far));
        assert_eq!(choose([101, 100], far, [0.; 4]), None);
        assert_eq!(choose([101, 100], 0., [near; 4]), None);
        let shader = include_str!("volumetric_mist.wgsl");
        assert!(shader.contains("let fp = clamp(hp * 2,"));
        assert!(shader.contains("let h_pos = vec2<f32>(px) * 0.5;"));
        assert!(shader.contains("0.125 * best_weight"));
        assert!(shader.contains("let missing = !has_match"));
        assert!(shader.contains("if tactics && sky { return vec4(0.,0.,0.,1.); }"));
        assert!(shader.contains("let dust_tau = select(mineral_tau(y, rd.y, distance, up_u.sun.y), 0.0, sky || tactics);"));
    }

    #[test]
    fn legacy_mood_and_diagnostic_look_bypass_volumetric_mist() {
        let mut p = GasParams::default();
        Mood::Golden.for_site(render::look::scene(), &mut p, true);
        p.world_quality.x = 1.0;
        p.world_quality.z = 2.0;

        assert!(mist_profile(Mood::Golden, &p, false, 0.0).enabled);
        assert!(!mist_profile(Mood::Legacy, &p, false, 0.0).enabled);

        p.look.y = 1.0;
        assert!(!mist_profile(Mood::Golden, &p, false, 0.0).enabled);
        p.look.y = 0.0;

        // Lab section cuts set world_quality.x = 0.0 while keeping world_quality.z = 1.0.
        p.world_quality.x = 0.0;
        p.world_quality.z = 1.0;
        assert!(!mist_profile(Mood::Golden, &p, false, 0.0).enabled);
        p.world_quality.x = 1.0;

        p.world_quality.z = 0.0;
        assert!(!mist_profile(Mood::Golden, &p, false, 0.0).enabled);
        p.world_quality.z = 2.0;

        // Studio pack mode (`terrain_wrap.w < 0`) cleanly bypasses valley mist.
        p.terrain_wrap.w = -1.0;
        assert!(!mist_profile(Mood::Golden, &p, false, 0.0).enabled);
    }

    #[test]
    fn exposure_only_pass_stays_active_with_zero_mist_density_when_density_disabled() {
        let mut p = GasParams::default();
        Mood::Golden.for_site(render::look::scene(), &mut p, true);
        p.world_quality = Vec4::new(1.0, 0.0, 2.0, 0.0);

        // Density enabled + tier-2 quality: both mist and exposure active.
        let (_, cfg_z_full, pass_full) = resolve_pass_activity(Mood::Golden, &p, false, 0.0, true);
        assert!(pass_full && cfg_z_full == 1.0);

        // Density disabled + tier-2 quality: pass remains enabled for local exposure with mist_cfg.z == 0.0!
        let (_, cfg_z_exp_only, pass_exp_only) =
            resolve_pass_activity(Mood::Golden, &p, false, 0.0, false);
        assert!(
            pass_exp_only && cfg_z_exp_only == 0.0,
            "exposure-only path must keep pass active with mist_cfg.z == 0.0"
        );

        // Density disabled + tier-1 quality (no tier-2 exposure): entire pass disables cleanly.
        p.world_quality.z = 1.0;
        let (_, cfg_z_tier1_off, pass_tier1_off) =
            resolve_pass_activity(Mood::Golden, &p, false, 0.0, false);
        assert!(!pass_tier1_off && cfg_z_tier1_off == 0.0);

        // Legacy mood with density disabled and tier-2 quality: entire pass disables cleanly.
        p.world_quality.z = 2.0;
        let (_, cfg_z_legacy, pass_legacy) =
            resolve_pass_activity(Mood::Legacy, &p, false, 0.0, false);
        assert!(!pass_legacy && cfg_z_legacy == 0.0);
    }

    #[test]
    fn valley_height_attenuation_and_cloud_sync_scale_cleanly_across_moods_and_ortho_zoom() {
        let mut p = GasParams::default();
        Mood::Golden.for_site(render::look::scene(), &mut p, true);
        p.world_quality = Vec4::new(1.0, 0.0, 2.0, 0.0);
        let golden = mist_profile(Mood::Golden, &p, false, 0.0);
        assert!(golden.enabled);
        assert!(golden.cloud_contrast > 0.25);
        assert!(golden.max_opacity <= 0.40);

        let mut p_dusk = GasParams::default();
        Mood::Dusk.for_site(render::look::scene(), &mut p_dusk, true);
        p_dusk.world_quality = Vec4::new(1.0, 0.0, 2.0, 0.0);
        let dusk = mist_profile(Mood::Dusk, &p_dusk, false, 0.0);
        assert!(dusk.enabled && dusk.god_ray_gain > golden.god_ray_gain);

        let mut p_over = GasParams::default();
        Mood::Overcast.for_site(render::look::scene(), &mut p_over, false);
        p_over.world_quality = Vec4::new(1.0, 0.0, 1.0, 0.0);
        let over = mist_profile(Mood::Overcast, &p_over, false, 0.0);
        assert!(over.enabled && over.cloud_contrast == 0.0 && over.god_ray_gain < golden.god_ray_gain);

        // Orthographic zoomed-in micro scales density down vs wide overview.
        let ortho_near = mist_profile(Mood::Golden, &p, true, 140.0);
        let ortho_far = mist_profile(Mood::Golden, &p, true, 900.0);
        assert!(ortho_near.base_density < ortho_far.base_density * 0.4);

        // Exponential valley height falloff pools in lowlands and clears over high ridges.
        let floor = valley_height_attenuation(272.0, 272.0, golden.scale_height_dm);
        let ridge = valley_height_attenuation(520.0, 272.0, golden.scale_height_dm);
        assert!((floor - 1.0).abs() < 1e-6);
        assert!(ridge < 0.12);

        // Forward Henyey-Greenstein phase peaks strongly toward sun vs back-scatter.
        let fwd = hg_phase_norm(0.95, golden.hg_g);
        let back = hg_phase_norm(-0.95, golden.hg_g);
        assert!(fwd > back * 25.0);
        assert!((hg_phase_norm(0.2, 0.0) - 1.0).abs() < 1e-6);

        // Cloud pivot matches PG clouds::PIVOT on tier 2 and map center on non-PG maps.
        let custom_size = [4096, 512, 6144];
        assert_eq!(mist_cloud_pivot(&p, custom_size, 272.0), clouds::PIVOT);
        p.world_quality.z = 1.0;
        p.distant = Vec4::new(625.0, 625.0, 16.0, 1.0);
        p.distant_bounds = Vec4::new(10000.0, 1024.0, 10000.0, 1.0);
        assert_eq!(
            mist_cloud_pivot(&p, custom_size, 272.0),
            Vec3::new(5000.0, 272.0, 5000.0)
        );
        // Without distant/terrain extents, fallback uses authoritative `scene.sim.size()`.
        p.distant = Vec4::ZERO;
        p.terrain = Vec4::ZERO;
        assert_eq!(
            mist_cloud_pivot(&p, custom_size, 272.0),
            Vec3::new(2048.0, 272.0, 3072.0)
        );
    }

    #[test]
    fn valley_column_and_history_use_physical_distance_at_every_zoom() {
        let mut p = GasParams::default();
        Mood::Golden.for_site(render::look::scene(), &mut p, true);
        p.world_quality = Vec4::new(1.0, 0.0, 2.0, 0.0);
        // Firing range, quarry, crossing, whole map and vertical survey.
        for [x, y, z, ax, ay, az, height] in [
            [5725.439, 961.393, 2706.433, 5563.439, 269.393, 3816.433, 590.256],
            [3635.844, 1144.615, 2998.105, 3444.643, 327.880, 4308.185, 796.846],
            [5894.032, 4174.332, -2033.550, 4888.226, -122.074, 4858.084, 6560.0],
            [6528.235, 5928.574, -5471.237, 5057.397, -354.265, 4606.727, 9850.0],
            [4813.0, 5050.0, 5231.0, 4813.0, 275.0, 5001.0, 12500.0],
        ] {
            let eye = Vec3::new(x, y, z);
            let aim = Vec3::new(ax, ay, az);
            let view = Mat4::look_at_rh(eye, aim, Vec3::Y);
            let ray = (aim - eye).normalize();
            let prof = mist_profile(Mood::Golden, &p, true, height);
            let h = prof.scale_height_dm;
            let surface = eye + ray * ((272.0 - eye.y) / ray.y);
            let column = |length: f32| (1.0 - (ray.y * length / h).exp()) * h / -ray.y;
            let path = (surface.distance(eye) - prof.near_clear_dm).min(prof.max_march_dm);
            let reference = column(path);
            assert!(reference > 95.0);
            for (near, far) in [(1.0, 20000.0), (-1.65 * height, 35000.0), (surface.distance(eye) - 1.0, 20000.0)] {
                let w = height * (8.0 / 9.0);
                let projection = Mat4::orthographic_rh(-w, w, -height * 0.5, height * 0.5, far, near);
                let m = projection * view;
                let inv = view.inverse() * projection.inverse();
                let ndc = m.project_point3(surface);
                let origin = inv.project_point3(Vec3::new(ndc.x, ndc.y, 1.0));
                let hit = inv.project_point3(ndc);
                let ro = origin + ray * (eye - origin).dot(ray);
                let distance = (hit - ro).dot(ray);
                let start = (distance - prof.max_march_dm).max(prof.near_clear_dm);
                assert!((column(distance - start) - reference).abs() < 0.01);
                // Even when the near plane moves a kilometre back, the
                // edge reconstruction and the primary integral agree.
                let dir = (-inv.z_axis.truncate()).normalize();
                let edge_ro = origin + dir * (eye - origin).dot(dir);
                let end = (hit - edge_ro).dot(dir);
                let begin = (end - prof.max_march_dm).max(prof.near_clear_dm);
                assert!((distance - start - (end - begin)).abs() < 0.03);
                let dz = (ndc.z - m.project_point3(surface + ray * 64.0).z).abs();
                let axis = inv.z_axis.truncate();
                let z = Vec3::new(m.x_axis.z, m.y_axis.z, m.z_axis.z);
                let current = axis.y.abs().max(0.2 * axis.length()) / (2.0 * h);
                let history = z.y.abs().max(0.2 * z.length()) / (z.length_squared() * 2.0 * h);
                for gain in [current, history] {
                    assert!((dz * gain - (ray.y.abs() * 64.0) / (2.0 * h)).abs() < 0.0002);
                }
            }
        }
        let src = include_str!("volumetric_mist.wgsl");
        assert!(src.contains("origin + rd * dot(u.camera.xyz - origin, rd)"));
        assert!(src.contains("origin + rd * dot(up_u.camera.xyz - origin, rd)"));
        assert!(src.contains("layer_interval(vec2(max_march"));
        assert!(src.contains("layer_interval(vec2(far"));
        assert!(src.contains("depth_error(d, ref_d, gain)"));
        assert!(src.contains("depth_error(d_full, dh, gain)"));
    }

    #[test]
    fn reprojection_never_draws_the_background_into_a_foreground_ray() {
        // A 49% sub-texel offset in both directions. The nearest depth
        // belongs to the foreground but three of four colours do not.
        let w = [0.51_f32 * 0.51, 0.49 * 0.51, 0.49 * 0.51, 0.49 * 0.49];
        let f = |d: [f32; 4]| {
            let mut accepted = 0.0;
            let mut light = 0.0;
            for (i, depth) in d.into_iter().enumerate() {
                let err = (depth - 0.8).abs() * 95.0;
                let a = ((err - 0.05) / 0.15).clamp(0.0, 1.0);
                let weight = w[i] * (1.0 - a * a * (3.0 - 2.0 * a));
                accepted += weight;
                light += weight * if i == 0 { 0.02 } else { 0.34 };
            }
            0.02 * (1.0 - accepted) + light
        };
        assert!((f([0.8, 0.79, 0.79, 0.0]) - 0.02).abs() < 1e-6);
        assert!(f([0.8; 4]) > 0.25);
        let src = include_str!("volumetric_mist.wgsl");
        assert!(src.contains("textureLoad(prev_depth, q, 0)"));
        assert!(src.contains("weight * textureLoad(prev_mist, q, 0)"));
        assert!(!src.contains("textureSampleLevel(prev_mist,"));
    }

    #[test]
    fn mist_history_resets_on_camera_cuts_teleports_and_zoom_jumps() {
        let sig_persp = (1u64, Mood::Golden, false);
        let sig_ortho = (1u64, Mood::Golden, true);
        let clip_persp = Mat4::perspective_infinite_reverse_rh(0.7, 16.0 / 9.0, 0.1);
        let clip_persp_zoom = Mat4::perspective_infinite_reverse_rh(0.3, 16.0 / 9.0, 0.1);
        let clip_ortho = Mat4::orthographic_rh(-400.0, 400.0, -225.0, 225.0, 20000.0, 0.1);
        let clip_ortho_zoom = Mat4::orthographic_rh(-1000.0, 1000.0, -562.5, 562.5, 20000.0, 0.1);
        let w0 = Mat4::from_translation(Vec3::new(1000.0, 400.0, 1000.0));
        let w_pan = Mat4::from_translation(Vec3::new(1015.0, 400.0, 1010.0));
        let w_cut = Mat4::from_translation(Vec3::new(1500.0, 400.0, 1000.0));
        let w_turn = Mat4::from_rotation_translation(
            Quat::from_rotation_y(0.9),
            Vec3::new(1000.0, 400.0, 1000.0),
        );

        // Smooth pan keeps history continuous in both perspective and ortho.
        assert!(mist_history_continuous(
            Some(sig_persp),
            sig_persp,
            clip_persp,
            w_pan,
            Some(clip_persp),
            Some(w0),
        ));
        assert!(mist_history_continuous(
            Some(sig_ortho),
            sig_ortho,
            clip_ortho,
            w_pan,
            Some(clip_ortho),
            Some(w0),
        ));

        // Teleport, orientation cut, FOV jump, ortho zoom jump, and scene change all reset.
        assert!(!mist_history_continuous(
            Some(sig_persp),
            sig_persp,
            clip_persp,
            w_cut,
            Some(clip_persp),
            Some(w0),
        ));
        assert!(!mist_history_continuous(
            Some(sig_persp),
            sig_persp,
            clip_persp,
            w_turn,
            Some(clip_persp),
            Some(w0),
        ));
        assert!(!mist_history_continuous(
            Some(sig_persp),
            sig_persp,
            clip_persp_zoom,
            w0,
            Some(clip_persp),
            Some(w0),
        ));
        assert!(!mist_history_continuous(
            Some(sig_ortho),
            sig_ortho,
            clip_ortho_zoom,
            w0,
            Some(clip_ortho),
            Some(w0),
        ));
        assert!(!mist_history_continuous(
            Some((1, Mood::Golden, false)),
            (1, Mood::Dusk, false),
            clip_persp,
            w0,
            Some(clip_persp),
            Some(w0),
        ));

        // Static-camera half-res UV formula `(prev_uv * full_f * 0.5 + 0.25) / half_dims`
        // maps exact sampled full-res pixel `fp = 2 * hp` back to texel center `(hp + 0.5) / half_dims`.
        for (full_w, hp) in [(1920u32, 137u32), (1921, 960), (1280, 0)] {
            let half_w = full_w.div_ceil(2) as f32;
            let full_f = full_w as f32;
            let fp = (hp * 2).min(full_w - 1) as f32;
            let uv = (fp + 0.5) / full_f;
            let prev_half_uv = (uv * full_f * 0.5 + 0.25) / half_w;
            let expected = (hp as f32 + 0.5) / half_w;
            assert!(
                (prev_half_uv - expected).abs() < 1e-6,
                "half-res reprojection drift for full_w={full_w}, hp={hp}: {prev_half_uv} vs {expected}"
            );
        }
    }

    #[test]
    fn exposure_grid_covers_odd_and_tiny_views_exactly_once() {
        for (w, h) in [
            (0, 0),
            (1, 7),
            (15, 17),
            (31, 32),
            (33, 63),
            (1279, 721),
            (1920, 1080),
            (3840, 2160),
            (7680, 4320),
        ] {
            let frame = Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            };
            let grid = exposure_extent(frame);
            assert_eq!(grid.depth_or_array_layers, 8);
            for (dim, groups) in [(w, grid.width), (h, grid.height)] {
                let pixels = dim.max(1);
                assert_eq!(groups, pixels.div_ceil(2).div_ceil(8));
                assert!((groups - 1) * 16 < pixels && pixels <= groups * 16);
            }
        }
        let src = include_str!("volumetric_mist.wgsl");
        let body = src.split_once("fn raymarch_mist(").unwrap().1;
        let meter = body.find("meter_tile(").unwrap();
        let exit = body.find("return;").unwrap();
        assert!(
            meter < exit,
            "all lanes have to participate in the exposure reduction"
        );
        assert!(src.contains("@workgroup_size(8, 8, 1)"));
        assert_eq!(src.matches("return exposure_meter(").count(), 3);
    }

    #[test]
    fn exposure_slices_preserve_a_uniform_field_and_reject_a_bright_neighbour() {
        // Mirror the range kernel for two equal areas. Interpolate sums
        // before division, or a distant flash would contaminate the shade.
        let slice = |target: f32, samples: &[f32]| {
            let bin = target.clamp(-4., 3.);
            let mut s = Vec2::ZERO;
            for (v, interp) in [
                (bin.floor(), 1. - (bin - bin.floor())),
                (bin.floor() + 1., bin - bin.floor()),
            ] {
                for &ev in samples {
                    let k = (1. + 0.53 * (ev - v).powi(2)).recip();
                    s += Vec2::new(ev, 1.) * (interp * k * k);
                }
            }
            s.x / s.y.max(1e-8)
        };
        for i in -28..=16 {
            let ev = i as f32 * 0.25;
            assert!((slice(ev, &[ev; 64]) - ev).abs() < 2e-5);
        }
        let edge = [-2.5, 3.5];
        assert!((slice(edge[0], &edge) - edge[0]).abs() < 0.03);
        assert!((slice(edge[1], &edge) - edge[1]).abs() < 0.04);
        let source = include_str!("volumetric_mist.wgsl");
        assert!(source.contains("const METER_ZERO: f32 = -4.;"));
        assert!(source.contains("let k = 1. / (1. + .53 * r * r);"));
    }

    #[test]
    fn volumetric_mist_wgsl_validates_in_naga_and_respects_slot_and_syntax_invariants() {
        use bevy::render::render_resource::{DownlevelFlags, WgpuFeatures};
        use bevy::shader::{ShaderCache, ValidateShader};
        let src = render::gas::with_view_shadow_bindings(include_str!("volumetric_mist.wgsl"));
        assert!(!src.contains('$'));
        assert!(src.contains("sunlight *= valley_visibility(sun_id, pos);"));
        assert!(src.contains("direct_light + sky_color"));
        assert!(src.contains("layer >= textureNumLayers(mesh_shadow_maps)"));
        assert!(!src.contains("PCSS_DISK"));
        for (line_no, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.trim_start().starts_with('#'),
                "volumetric_mist.wgsl:{line_no} contains forbidden directive"
            );
            assert!(
                !code.contains('%'),
                "volumetric_mist.wgsl:{line_no} contains forbidden modulo op: `{code}`"
            );
            assert!(
                !code.contains("normalize("),
                "volumetric_mist.wgsl:{line_no} contains unguarded normalize(): `{code}`"
            );
        }
        // A separate mineral layer must never tint the sky, orthographic
        // map view, or other scenes whose aerial light is LUT-only.
        assert!(src.contains("u.temporal_cfg.w > 1.5 && u.valley_cfg.w < 0.5"));
        assert!(src.contains("if basin && !is_sky && t_surf >"));
        assert!(src.contains("let column = basin_column("));
        assert!(src.contains("mist_fraction(path, q / f32(steps))"));
        assert!(src.contains("mist = edge_mist(px, d_full, mist, missing);"));
        assert!(src.contains("sampled_depth < 0.92 * d_full"));
        assert!(src.contains("BASIN_SCALE: f32 = 0.47;"));
        assert!(RAYMARCH_SAMPLED_TEXTURES <= 16);
        assert!(RAYMARCH_STORAGE_BUFFERS <= 8);
        assert!(UPSAMPLE_SAMPLED_TEXTURES <= 16);
        assert!(UPSAMPLE_STORAGE_BUFFERS <= 8);

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x74B3_0003),
        };
        let mut shader = Shader::from_wgsl(src.to_owned(), "volumetric_mist.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("volumetric_mist.wgsl failed Naga validation: {e:?}"));
    }
}
