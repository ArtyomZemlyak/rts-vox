//! Light the terrain, fragments and forward materials with the same HDR sky
//! the player sees. Feed Bevy's existing irradiance and roughness filters.
//! No new light, material path or per-frame CPU image processing.
use super::{GasCamera, GasInput};
use bevy::{
    asset::RenderAssetUsages,
    camera::Exposure,
    light::{AtmosphereEnvironmentMapLight, EnvironmentMapLight, GeneratedEnvironmentMapLight},
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_asset::RenderAssets,
        render_resource::{
            binding_types::{sampler, texture_2d, texture_storage_2d_array, uniform_buffer},
            AddressMode, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            CachedComputePipelineId, ComputePassDescriptor, ComputePipelineDescriptor, Extent3d,
            FilterMode, MipmapFilterMode, PipelineCache, Sampler, SamplerBindingType,
            SamplerDescriptor, ShaderStages, ShaderType, StorageTextureAccess, Texture,
            TextureAspect, TextureDataOrder, TextureDescriptor, TextureDimension, TextureFormat,
            TextureId, TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor,
            TextureViewDimension, UniformBuffer,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue},
        texture::GpuImage,
        Render, RenderApp, RenderStartup, RenderSystems,
    },
    shader::Shader,
};
use render::world_light::Mood;
use std::f32::consts::{FRAC_PI_2, TAU};

/// Shader slot counts for `range_probe.wgsl` (asserted in tests).
#[cfg(test)]
pub(super) const GPU_PROBE_SAMPLED_TEXTURES: usize = 1;
#[cfg(test)]
pub(super) const GPU_PROBE_STORAGE_BUFFERS: usize = 0;

/// Face orientation from Bevy's sample_cube_dir, with the same Z inversion
/// as the PBR and terrain lookups from a right-handed world.
fn direction(face: u32, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1., -v, u),
        1 => Vec3::new(-1., -v, -u),
        2 => Vec3::new(u, 1., -v),
        3 => Vec3::new(u, -1., v),
        4 => Vec3::new(u, -v, -1.),
        5 => Vec3::new(-u, -v, 1.),
        _ => unreachable!(),
    }
    .normalize()
}

fn log_sky(uv: Vec2) -> Vec2 {
    const W: usize = 4096;
    const H: usize = 1024;
    let sky = render::gas::RANGE_SKY;
    let p = uv * Vec2::new(W as f32, H as f32) - Vec2::splat(0.5);
    let cell = p.floor();
    let f = p - cell;
    let row = |v: usize| {
        let at = |u: usize| {
            let i = 2 * ((v.min(H - 1) * W) + (u & (W - 1)));
            Vec2::new(sky[i] as f32, sky[i + 1] as f32)
        };
        let x = (cell.x as i32).rem_euclid(W as i32) as usize;
        at(x).lerp(at(x + 1), f.x)
    };
    row(cell.y as usize).lerp(row(cell.y as usize + 1), f.y) / 255.
}

#[derive(Clone, Copy)]
struct Dome {
    sun: Vec3,
    dusk: f32,
    altitude: f32,
}

impl Dome {
    fn new(sun: Vec3) -> Self {
        Self {
            sun,
            dusk: 1. - smooth(0.16, 0.37, sun.y),
            altitude: sun.y.clamp(0.01, 0.99).asin(),
        }
    }

    /// Match range_sky in gas_draw.wgsl up to the distant haze. The
    /// directional light owns the solar disc and its shadow map.
    fn upper(self, rd: Vec3) -> Vec3 {
        let azimuth =
            (rd.x * self.sun.z - rd.z * self.sun.x).atan2(rd.x * self.sun.x + rd.z * self.sun.z);
        let e = rd.y.clamp(0., 1.).asin();
        let k = self.altitude;
        let lat = if e > k {
            0.660 + (FRAC_PI_2 - 0.660) * (e - k) / (FRAC_PI_2 - k)
        } else {
            0.660 * e / k
        };
        let sample = log_sky(Vec2::new(
            0.59949 + azimuth / TAU,
            (1. - lat / FRAC_PI_2).clamp(0.0005, 0.9995),
        ));
        let light = (sample.x * 6. - 4.).exp2();
        let blue = ((0.505 - sample.y) * 4.5).clamp(-0.23, 1.);
        let sky = Vec3::new(1. - 0.69 * blue, 1. - 0.12 * blue, 1. + 1.33 * blue) * light;
        let tint = Vec3::new(1.08, 1.04, 1.).lerp(
            Vec3::new(1.42, 0.76, 0.57),
            self.dusk * (1. - blue.clamp(0., 1.)),
        );
        let haze = rd.dot(self.sun).clamp(0., 1.).powi(16);
        sky * tint * (1.92 - 0.79 * self.dusk) + Vec3::new(1.6, 0.58, 0.17) * self.dusk * haze
    }

    // Irradiance / pi on an unobstructed horizontal receiver. Equal-area
    // disc samples map to cosine-distributed directions on the hemisphere.
    fn up(self) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for i in 0..2048 {
            let r = ((i as f32 + 0.5) / 2048.).sqrt();
            let (s, c) = (2.3999631 * i as f32).sin_cos();
            sum += self.upper(Vec3::new(c * r, (1. - r * r).sqrt(), s * r));
        }
        sum / 2048.
    }
}

/// Horizon from the same world-space lighting as the projected ground.
/// Matches the clear-sky branch of horizon_sky_radiance in gas_draw.wgsl.
/// This term is already photometric, unlike the relative HDR panorama.
fn horizon(d: Vec3, gas: &render::gas::GasParams) -> Vec3 {
    let sun = gas.sun.truncate();
    let dir = Vec3::new(d.x, 0.14, d.z).normalize();
    let sh = render::world_light::eval_sky_sh(&gas.sky_sh, dir);
    let dusk = 1. - smooth(0.16, 0.36, sun.y);
    let cos = dir.dot(sun);
    let broad = (cos * 0.5 + 0.5).clamp(0., 1.).powi(3);
    let tight = cos.max(0.).powi(8);
    let haze = Vec3::new(0.075, 0.082, 0.095).lerp(Vec3::new(0.135, 0.088, 0.062), dusk);
    let mie = (0.22 + 0.06 * dusk) * broad + (0.38 + 0.10 * dusk) * tight;
    sh * (2.12 + 0.40 * smooth(0.14, 0.45, sun.y))
        + haze
        + gas.key_rgb.truncate() * (mie * (gas.sun.w / 3.).clamp(0.35, 1.35))
}

fn smooth(low: f32, high: f32, t: f32) -> f32 {
    let x = ((t - low) / (high - low)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Approximate the lower hemisphere outside local GI. A grazing ray
/// sees more inward-facing valley slopes and a ray straight down sees
/// the floor. Facing the sun, the far wall is in shade. Facing away it
/// returns sunlight to the backs of silhouettes. No second direct sun.
fn terrain(d: Vec3, sun: Vec3, key: Vec3, sky: Vec3) -> Vec3 {
    let n = Vec3::new(-d.x * 0.86, 1., -d.z * 0.86).normalize();
    let up = 0.5 + 0.5 * n.y;
    Vec3::new(0.21, 0.177, 0.141) * (key * n.dot(sun).max(0.) + sky * up)
}

#[derive(Clone, Copy)]
struct OvercastDeck {
    sun: Vec3,
    key: Vec3,
    sky_fill: Vec3,
    slate: Vec3,
    luma: f32,
    transmitted: Vec3,
}

impl OvercastDeck {
    fn new(gas: &render::gas::GasParams) -> Self {
        let sky_fill = gas.sky.truncate();
        let luma = sky_fill.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let slate = sky_fill.lerp(Vec3::new(0.95, 0.99, 1.05) * luma, 0.35);
        let key = gas.key_rgb.truncate();
        Self {
            sun: gas.sun.truncate(),
            key,
            sky_fill,
            slate,
            luma,
            transmitted: key * (gas.sun.w * 0.22),
        }
    }

    fn glow(self, cos_sun: f32, atten: f32) -> Vec3 {
        let half = (0.5 * cos_sun + 0.5).clamp(0., 1.);
        let broad = half * half;
        let core = broad * broad * half;
        self.key * (self.luma * (0.15 * broad + 0.11 * core) * atten)
    }

    fn upper(self, d: Vec3) -> Vec3 {
        let y = d.y.max(0.);
        let elev = y * (1.35 - 0.35 * y);
        let layer = 1. + 0.028 * (d.x * 1.7 + d.z * 1.3).sin() * y * (1. - 0.35 * y);
        let deck = self.slate * (1.34 + 0.54 * elev) * layer;
        let atten = 0.65 + 0.35 * smooth(0., 0.35, y);
        deck + self.glow(d.dot(self.sun).clamp(-1., 1.), atten)
    }

    fn horizon_at(self, d: Vec3) -> Vec3 {
        let h_cos = (d.x * self.sun.x + d.z * self.sun.z).clamp(-1., 1.);
        self.slate * 1.34 + self.glow(h_cos, 0.65)
    }

    fn up(self) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for i in 0..2048 {
            let r = ((i as f32 + 0.5) / 2048.).sqrt();
            let (s, c) = (2.3999631 * i as f32).sin_cos();
            sum += self.upper(Vec3::new(c * r, (1. - r * r).sqrt(), s * r));
        }
        sum / 2048.
    }

    fn radiance(self, d: Vec3, sky_up: Vec3) -> Vec3 {
        if d.y >= 0. {
            return self.upper(d);
        }
        let n = Vec3::new(-d.x * 0.65, 1., -d.z * 0.65).normalize();
        let up = 0.5 + 0.5 * n.y;
        let bounce_tint = Vec3::new(0.22, 0.22, 0.21);
        let base_bounce = self.sky_fill * bounce_tint * (1.15 + 0.45 * self.sun.y.max(0.));
        let slope_return =
            bounce_tint * (sky_up * (0.38 * up) + self.transmitted * n.dot(self.sun).max(0.));
        (base_bounce + slope_return).lerp(self.horizon_at(d), 1. - smooth(0., 0.65, -d.y))
    }
}

fn empty_cubemap(size: u32) -> Image {
    let mut image = Image::new_fill(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        TextureDimension::D2,
        &[0; 8],
        TextureFormat::Rgba16Float,
        // The generator can request dimensions on a subsequent frame.
        RenderAssetUsages::all(),
    );
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING
        | TextureUsages::STORAGE_BINDING
        | TextureUsages::COPY_SRC
        | TextureUsages::COPY_DST;
    image
}

/// Allocate an uninitialized GPU-writable `Rgba16Float` cubemap for compute
/// synthesis without running the CPU per-texel fill loop.
fn empty_gpu_cubemap(size: u32) -> Image {
    let mut image = empty_cubemap(size);
    image.data = None;
    image
}

/// GPU uniform layout mirroring `RangeProbeUniform` in `range_probe.wgsl`.
#[derive(Clone, Copy, Default, ShaderType)]
pub(super) struct RangeProbeUniform {
    pub sun: Vec4,
    pub key_rgb: Vec4,
    pub sky_fill: Vec4,
    pub sky_up: Vec4,
    pub transmitted: Vec4,
    pub overcast_slate: Vec4,
    pub params: Vec4,
    pub sky_sh: [Vec4; 7],
}

impl RangeProbeUniform {
    pub(super) fn build(size: u32, mood: Mood) -> Self {
        let mut gas = render::gas::GasParams::default();
        let sc = mood.for_site(render::look::scene(), &mut gas, true);
        let scale = 1. / (Exposure { ev100: sc.ev100 }.exposure() * sc.sky_ibl);
        if mood == Mood::Overcast {
            let deck = OvercastDeck::new(&gas);
            let sky_up = deck.up();
            return Self {
                sun: deck.sun.extend(gas.sun.w),
                key_rgb: deck.key.extend(scale),
                sky_fill: deck.sky_fill.extend(0.0),
                sky_up: sky_up.extend(0.0),
                transmitted: deck.transmitted.extend(0.0),
                overcast_slate: deck.slate.extend(deck.luma),
                params: Vec4::new(size.max(1) as f32, 1.0, 0.0, 0.0),
                sky_sh: gas.sky_sh,
            };
        }
        let dusk_mood = mood == Mood::Dusk;
        let sky = Dome::new(gas.sun.truncate());
        let gain = if dusk_mood { 0.46 } else { 0.70 };
        let transmitted = gas.key_rgb.truncate() * gas.sun.w * if dusk_mood { 0.71 } else { 0.85 };
        let sky_up = sky.up() * gain;
        Self {
            sun: sky.sun.extend(gas.sun.w),
            key_rgb: gas.key_rgb.truncate().extend(scale),
            sky_fill: gas.sky.truncate().extend(gain),
            sky_up: sky_up.extend(sky.dusk),
            transmitted: transmitted.extend(sky.altitude),
            overcast_slate: Vec4::ZERO,
            params: Vec4::new(size.max(1) as f32, 0.0, 0.0, 0.0),
            sky_sh: gas.sky_sh,
        }
    }
}

/// Marker resource inserted by `RangeProbeGpuPlugin` so `synchronize` knows GPU
/// compute cubemap synthesis is available (headless tests keep CPU fallback).
#[derive(Resource, Default)]
pub(super) struct RangeProbeGpuEnabled;

/// MainWorld -> RenderWorld request for GPU cubemap synthesis on mood/size change.
#[derive(Resource, Clone, Default, ExtractResource)]
pub(super) struct RangeProbeGpuRequest {
    pub revision: u64,
    pub size: u32,
    pub target: Option<Handle<Image>>,
    pub uniform: RangeProbeUniform,
}

#[derive(Resource)]
struct RangeProbeShader(Handle<Shader>);

#[derive(Resource)]
struct RangeProbeGpuPipeline {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedComputePipelineId,
    sampler: Sampler,
    uniform_buf: UniformBuffer<RangeProbeUniform>,
    range_sky_tex: Option<(Texture, TextureView)>,
    last_synthesized: Option<(u64, TextureId)>,
}

fn init_gpu_probe_pipeline(
    mut commands: Commands,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    shader: Res<RangeProbeShader>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "range_probe_gpu_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, uniform_buffer::<RangeProbeUniform>(false)),
                (1, texture_2d(TextureSampleType::Float { filterable: true })),
                (2, sampler(SamplerBindingType::Filtering)),
                (
                    3,
                    texture_storage_2d_array(
                        TextureFormat::Rgba16Float,
                        StorageTextureAccess::WriteOnly,
                    ),
                ),
            ),
        ),
    );
    let pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("range_probe_gpu_synthesize".into()),
        layout: vec![layout.clone()],
        shader: shader.0.clone(),
        entry_point: Some("synthesize_probe".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let sky_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("range_probe_sky_sampler"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Nearest,
        ..default()
    });
    commands.insert_resource(RangeProbeGpuPipeline {
        layout,
        pipeline,
        sampler: sky_sampler,
        uniform_buf: UniformBuffer::default(),
        range_sky_tex: None,
        last_synthesized: None,
    });
}

fn ensure_range_sky_view<'a>(
    slot: &'a mut Option<(Texture, TextureView)>,
    device: &RenderDevice,
    queue: &RenderQueue,
) -> &'a TextureView {
    let (_, view) = slot.get_or_insert_with(|| {
        let tex = device.create_texture_with_data(
            queue,
            &TextureDescriptor {
                label: Some("range_probe_sky_lut"),
                size: Extent3d {
                    width: 4096,
                    height: 1024,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rg8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            },
            TextureDataOrder::MipMajor,
            render::gas::RANGE_SKY,
        );
        let view = tex.create_view(&TextureViewDescriptor::default());
        (tex, view)
    });
    view
}

/// Dispatch GPU cubemap synthesis only when `(revision, target)` changes,
/// running strictly before Bevy's `downsampling_system` so IBL filtering sees
/// the fresh HDR sky probe on the very same frame (`< 0.1 ms`).
fn synthesize_gpu_probe(
    request: Option<Res<RangeProbeGpuRequest>>,
    gpu_state: Option<ResMut<RangeProbeGpuPipeline>>,
    images: Res<RenderAssets<GpuImage>>,
    cache: Res<PipelineCache>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
) {
    let (Some(request), Some(mut state)) = (request, gpu_state) else {
        return;
    };
    let Some(handle) = request.target.as_ref() else {
        return;
    };
    let Some(gpu_image) = images.get(handle) else {
        return;
    };
    if !gpu_image
        .texture
        .usage()
        .contains(TextureUsages::STORAGE_BINDING)
    {
        return;
    }
    let tex_id = gpu_image.texture.id();
    if state.last_synthesized == Some((request.revision, tex_id)) {
        return;
    }
    let Some(compute_pipeline) = cache.get_compute_pipeline(state.pipeline) else {
        return;
    };

    let device = ctx.render_device().clone();
    state.uniform_buf.set(request.uniform);
    state.uniform_buf.write_buffer(&device, &queue);

    let layout = cache.get_bind_group_layout(&state.layout);
    let out_view = gpu_image.texture.create_view(&TextureViewDescriptor {
        label: Some("range_probe_gpu_out_cube"),
        format: Some(TextureFormat::Rgba16Float),
        dimension: Some(TextureViewDimension::D2Array),
        aspect: TextureAspect::All,
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(6),
        usage: Some(TextureUsages::STORAGE_BINDING),
    });
    let bg = {
        let RangeProbeGpuPipeline {
            sampler,
            uniform_buf,
            range_sky_tex,
            ..
        } = &mut *state;
        let Some(u_binding) = uniform_buf.binding() else {
            return;
        };
        let sky_view = ensure_range_sky_view(range_sky_tex, &device, &queue);
        device.create_bind_group(
            "range_probe_gpu_bg",
            &layout,
            &BindGroupEntries::with_indices((
                (0, u_binding),
                (1, sky_view),
                (2, &*sampler),
                (3, &out_view),
            )),
        )
    };

    let size = request.size.max(1);
    let wg = size.div_ceil(8);
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "range-probe-gpu");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("range_probe_gpu_synthesize"),
                timestamp_writes: None,
            });
        pass.set_pipeline(compute_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(wg, wg, 6);
    }
    span.end(ctx.command_encoder());
    state.last_synthesized = Some((request.revision, tex_id));
}

pub(super) struct RangeProbeGpuPlugin;

impl Plugin for RangeProbeGpuPlugin {
    fn build(&self, app: &mut App) {
        let shader = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wgsl(
                include_str!("range_probe.wgsl"),
                "render/src/bin/blast/range_probe.wgsl",
            ));
        app.init_resource::<RangeProbeGpuEnabled>()
            .init_resource::<RangeProbeGpuRequest>()
            .add_plugins(ExtractResourcePlugin::<RangeProbeGpuRequest>::default());

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(RangeProbeShader(shader))
            .add_systems(RenderStartup, init_gpu_probe_pipeline)
            .add_systems(
                Render,
                synthesize_gpu_probe
                    .after(RenderSystems::PrepareBindGroups)
                    .before(bevy::pbr::generate::downsampling_system)
                    .before(RenderSystems::Render),
            );
    }
}

fn probe(size: u32, mood: Mood) -> Image {
    let mut gas = render::gas::GasParams::default();
    let sc = mood.for_site(render::look::scene(), &mut gas, true);
    // The compressed panorama has relative radiance. Convert from the
    // exposed range palette back to incident light before Bevy filtering.
    let scale = 1. / (Exposure { ev100: sc.ev100 }.exposure() * sc.sky_ibl);
    let mut image = empty_cubemap(size);
    let coordinate = |i: u32| (2. * i as f32 + 1.) / (size as f32) - 1.;
    if mood == Mood::Overcast {
        let deck = OvercastDeck::new(&gas);
        let sky_up = deck.up();
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let d = direction(face, coordinate(x), coordinate(y));
                    let v = (deck.radiance(d, sky_up) * scale)
                        .clamp(Vec3::ZERO, Vec3::splat(65504.));
                    image
                        .set_color_at_3d(x, y, face, Color::linear_rgb(v.x, v.y, v.z))
                        .unwrap();
                }
            }
        }
        return image;
    }
    let dusk = mood == Mood::Dusk;
    let sky = Dome::new(gas.sun.truncate());
    let gain = if dusk { 0.46 } else { 0.70 };
    let transmitted = gas.key_rgb.truncate() * gas.sun.w * if dusk { 0.71 } else { 0.85 };
    let sky_up = sky.up() * gain;
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let d = direction(face, coordinate(x), coordinate(y));
                let radiance = if d.y < 0. {
                    // A long view across the basin tends to the air colour.
                    // Exponential attenuation leaves the nadir local.
                    let ground = terrain(d, sky.sun, transmitted, sky_up);
                    ground.lerp(horizon(d, &gas), (7. * d.y).exp())
                } else if d.y < 0.094 {
                    horizon(d, &gas).lerp(sky.upper(d) * gain, smooth(0., 0.094, d.y))
                } else {
                    sky.upper(d) * gain
                };
                let v = (radiance * scale).clamp(Vec3::ZERO, Vec3::splat(65504.));
                image
                    .set_color_at_3d(x, y, face, Color::linear_rgb(v.x, v.y, v.z))
                    .unwrap();
            }
        }
    }
    image
}

#[derive(Component)]
pub(super) struct Active {
    original: Handle<Image>,
    panorama: Handle<Image>,
    key: (Mood, u32),
}

/// The engine creates the source and the two targets on separate frames.
/// Leave both targets alone and swap only the input to the built-in filter.
/// Restore the live atmospheric source on leaving the range.
/// Uses GPU compute cubemap synthesis when `RangeProbeGpuPlugin` is installed,
/// falling back deterministically to CPU `probe()` for headless/unit tests.
#[allow(clippy::too_many_arguments)]
pub(super) fn synchronize(
    gas: Res<GasInput>,
    mood: Res<Mood>,
    gpu_enabled: Option<Res<RangeProbeGpuEnabled>>,
    mut gpu_req: Option<ResMut<RangeProbeGpuRequest>>,
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut cameras: Query<
        (
            Entity,
            &AtmosphereEnvironmentMapLight,
            &mut GeneratedEnvironmentMapLight,
            Option<&mut EnvironmentMapLight>,
            Option<&Active>,
        ),
        With<GasCamera>,
    >,
) {
    let use_probe = match *mood {
        Mood::Golden | Mood::Dusk => gas.params.world_quality.z > 1.5,
        Mood::Overcast => gas.params.world_quality.x > 0.5,
        Mood::Legacy => false,
    };
    let use_gpu = gpu_enabled.is_some() && gpu_req.is_some();
    for (entity, sky, mut source, filtered, active) in &mut cameras {
        if use_probe {
            let key = (*mood, sky.size.x);
            if active.is_none_or(|a| a.key != key || a.panorama != source.environment_map) {
                let original = active
                    .filter(|a| a.panorama == source.environment_map)
                    .map_or_else(|| source.environment_map.clone(), |a| a.original.clone());
                let panorama = if use_gpu {
                    let handle = images.add(empty_gpu_cubemap(key.1));
                    if let Some(req) = gpu_req.as_deref_mut() {
                        req.revision = req.revision.wrapping_add(1).max(1);
                        req.size = key.1;
                        req.target = Some(handle.clone());
                        req.uniform = RangeProbeUniform::build(key.1, key.0);
                    }
                    handle
                } else {
                    images.add(probe(key.1, key.0))
                };
                source.environment_map = panorama.clone();
                commands.entity(entity).insert(Active {
                    original,
                    panorama,
                    key,
                });
            }
        } else if let Some(active) = active {
            if source.environment_map == active.panorama {
                source.environment_map = active.original.clone();
            }
            if let Some(req) = gpu_req.as_deref_mut() {
                if req.target.as_ref() == Some(&active.panorama) {
                    req.target = None;
                }
            }
            commands.entity(entity).remove::<Active>();
        }
        if source.intensity != sky.intensity {
            source.intensity = sky.intensity;
        }
        if let Some(mut map) = filtered {
            if map.intensity != sky.intensity {
                map.intensity = sky.intensity;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_hemisphere_returns_light_from_the_lit_wall_only() {
        let d = Vec3::new(0.8, -0.6, 0.);
        let sun = Vec3::new(1., 0.24, 0.).normalize();
        let other = Vec3::new(-d.x, d.y, d.z);
        let black = Vec3::ZERO;
        assert_eq!(terrain(d, sun, Vec3::ONE, black), black);
        assert!(terrain(other, sun, Vec3::ONE, black).min_element() > 0.05);
        assert_eq!(
            terrain(d, sun, black, Vec3::ONE),
            terrain(other, sun, black, Vec3::ONE)
        );
        assert_eq!(
            terrain(Vec3::NEG_Y, sun, Vec3::ONE, black),
            terrain(
                Vec3::NEG_Y,
                Vec3::new(-sun.x, sun.y, sun.z),
                Vec3::ONE,
                black
            )
        );
    }

    #[test]
    fn only_the_generated_input_changes_and_the_live_sky_is_restored() {
        let mut app = App::new();
        app.insert_resource(Mood::Golden);
        let mut gas = GasInput::default();
        gas.params.world_quality.z = 2.;
        app.insert_resource(gas);
        let mut images = Assets::<Image>::default();
        let original = images.add(Image::default());
        let target = images.add(Image::default());
        let previous = images.add(Image::default());
        app.insert_resource(images);
        let e = app
            .world_mut()
            .spawn((
                GasCamera,
                AtmosphereEnvironmentMapLight {
                    intensity: 1.96,
                    size: UVec2::splat(32),
                    ..default()
                },
                GeneratedEnvironmentMapLight {
                    environment_map: original.clone(),
                    ..default()
                },
            ))
            .id();
        app.add_systems(Update, synchronize);
        let input = |app: &App| {
            app.world()
                .get::<GeneratedEnvironmentMapLight>(e)
                .unwrap()
                .environment_map
                .clone()
        };
        app.update();
        let first = input(&app);
        assert_ne!(first, original);
        assert!(app
            .world()
            .resource::<Assets<Image>>()
            .get(&first)
            .is_some());
        // The filtered maps may appear a frame after the input.
        app.world_mut().entity_mut(e).insert(EnvironmentMapLight {
            diffuse_map: target.clone(),
            specular_map: previous.clone(),
            ..default()
        });
        app.update();
        assert_eq!(input(&app), first);
        assert_eq!(
            app.world().get::<EnvironmentMapLight>(e).unwrap().intensity,
            1.96
        );
        *app.world_mut().resource_mut::<Mood>() = Mood::Dusk;
        app.world_mut()
            .get_mut::<AtmosphereEnvironmentMapLight>(e)
            .unwrap()
            .intensity = 2.46;
        app.update();
        let second = input(&app);
        assert_ne!(second, first);
        assert_ne!(second, original);
        let filtered = app.world().get::<EnvironmentMapLight>(e).unwrap();
        assert_eq!(filtered.intensity, 2.46);
        assert_eq!(filtered.diffuse_map, target);
        assert_eq!(filtered.specular_map, previous);
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .z = 1.;
        app.update();
        assert_eq!(input(&app), original);
        assert!(app.world().get::<Active>(e).is_none());

        // Overcast synthesizes its diffused cloud-deck probe on all modern maps (`world_quality.x > 0.5`),
        // including non-PG maps (`world_quality.z == 1.0`), and restores the live sky on Legacy/exit.
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            g.params.world_quality.x = 1.;
            g.params.world_quality.z = 1.;
        }
        *app.world_mut().resource_mut::<Mood>() = Mood::Overcast;
        app.world_mut()
            .get_mut::<AtmosphereEnvironmentMapLight>(e)
            .unwrap()
            .intensity = 2.55;
        app.update();
        let third = input(&app);
        assert_ne!(third, original);
        assert_ne!(third, first);
        assert_ne!(third, second);
        assert_eq!(
            app.world().get::<EnvironmentMapLight>(e).unwrap().intensity,
            2.55
        );

        *app.world_mut().resource_mut::<Mood>() = Mood::Legacy;
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.;
        app.update();
        assert_eq!(input(&app), original);
        assert!(app.world().get::<Active>(e).is_none());
    }

    #[test]

    fn edges_meet_with_the_same_handedness_as_both_material_paths() {
        for t in [-1., -0.25, 0., 0.87, 1.] {
            assert_eq!(direction(0, t, -1.), direction(2, 1., -t));
            assert_eq!(direction(0, 1., t), direction(5, -1., t));
            assert_eq!(direction(4, t, 1.), direction(3, t, -1.));
            assert_eq!(direction(1, -1., t), direction(5, 1., t));
        }
        assert!((log_sky(Vec2::new(0., 0.6)) - log_sky(Vec2::new(1., 0.6))).length() < 0.0001);
    }

    #[test]
    fn cosine_integral_follows_the_palette_and_cube_is_finite() {
        for (mood, elevation, azimuth, expected) in [
            (Mood::Golden, 0.448, -1.18, Vec3::new(0.558, 0.686, 1.022)),
            (Mood::Dusk, 0.245, -0.75, Vec3::new(0.386, 0.381, 0.582)),
        ] {
            let sky = Dome::new(-Vec3::from(render::look::sun_dir_at(elevation, azimuth)));
            assert!(
                (sky.up() - expected).length() < 0.045,
                "{mood:?} {:?}",
                sky.up()
            );
            let image = probe(32, mood);
            for u in 0..6 {
                for i in 0..32 {
                    for j in 0..32 {
                        let c = image.get_color_at_3d(i, j, u).unwrap().to_linear();
                        assert!(
                            c.red > 0.
                                && c.green > 0.
                                && c.blue > 0.
                                && c.red < 65504.
                                && c.green < 65504.
                                && c.blue < 65504.
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn overcast_probe_is_finite_smooth_diffused_and_calibrated_to_sky_fill() {
        let size = 32u32;
        let mut gas = render::gas::GasParams::default();
        let sc = Mood::Overcast.for_site(render::look::scene(), &mut gas, true);
        let inv_scale = Exposure { ev100: sc.ev100 }.exposure() * sc.sky_ibl;
        let image = probe(size, Mood::Overcast);
        let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let coordinate = |i: u32| (2. * i as f32 + 1.) / (size as f32) - 1.;
        let sample = |face: u32, x: u32, y: u32| -> Vec3 {
            let c = image.get_color_at_3d(x, y, face).unwrap().to_linear();
            assert!(
                c.red.is_finite()
                    && c.green.is_finite()
                    && c.blue.is_finite()
                    && c.red > 0.
                    && c.green > 0.
                    && c.blue > 0.
                    && c.red < 65504.
                    && c.green < 65504.
                    && c.blue < 65504.
            );
            Vec3::new(c.red, c.green, c.blue) * inv_scale
        };

        let mut upper_min = f32::INFINITY;
        let mut upper_max = 0_f32;
        let mut nadir_luma = 0_f32;
        let mut nadir_count = 0u32;
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let d = direction(face, coordinate(x), coordinate(y));
                    let rad = sample(face, x, y);
                    let lum = luma(rad);
                    if d.y >= 0.08 {
                        upper_min = upper_min.min(lum);
                        upper_max = upper_max.max(lum);
                    } else if d.y <= -0.85 {
                        nadir_luma += lum;
                        nadir_count += 1;
                    }
                    if x + 1 < size {
                        let nx = sample(face, x + 1, y);
                        assert!(
                            (rad - nx).length() < 0.08,
                            "overcast step x face={face} ({x},{y}): {rad:?} vs {nx:?}"
                        );
                    }
                    if y + 1 < size {
                        let ny = sample(face, x, y + 1);
                        assert!(
                            (rad - ny).length() < 0.08,
                            "overcast step y face={face} ({x},{y}): {rad:?} vs {ny:?}"
                        );
                    }
                }
            }
        }
        // Diffused overcast cloud deck must avoid harsh clear-sky sun-to-sky contrast.
        let upper_contrast = upper_max / upper_min.max(1e-4);
        assert!(
            upper_contrast < 1.85,
            "Overcast upper-hemisphere contrast too harsh: {upper_contrast:.3} ({upper_min:.3}..{upper_max:.3})"
        );
        let deck = OvercastDeck::new(&gas);
        let up = deck.up();
        let nadir_mean = nadir_luma / nadir_count.max(1) as f32;
        let sky_fill_luma = luma(gas.sky.truncate());
        assert!(luma(up) > sky_fill_luma && luma(up) < sky_fill_luma * 2.2);
        assert!(nadir_mean > 0.05 && nadir_mean < luma(up) * 0.55);
    }

    fn eval_gpu_probe_texel(u: &RangeProbeUniform, face: u32, x: u32, y: u32) -> Vec3 {
        let inv_size = 1.0 / u.params.x.max(1.0);
        let cu = (2.0 * x as f32 + 1.0) * inv_size - 1.0;
        let cv = (2.0 * y as f32 + 1.0) * inv_size - 1.0;
        let d = direction(face, cu, cv);
        let radiance = if u.params.y > 0.5 {
            let sun = u.sun.truncate();
            let glow = |cos_s: f32, atten: f32| {
                let half_c = (0.5 * cos_s + 0.5).clamp(0.0, 1.0);
                let broad = half_c * half_c;
                let core = broad * broad * half_c;
                u.key_rgb.truncate() * (u.overcast_slate.w * (0.15 * broad + 0.11 * core) * atten)
            };
            if d.y >= 0.0 {
                let y = d.y.max(0.0);
                let elev = y * (1.35 - 0.35 * y);
                let layer = 1.0 + 0.028 * (d.x * 1.7 + d.z * 1.3).sin() * y * (1.0 - 0.35 * y);
                let deck = u.overcast_slate.truncate() * (1.34 + 0.54 * elev) * layer;
                let atten = 0.65 + 0.35 * smooth(0.0, 0.35, y);
                deck + glow(d.dot(sun).clamp(-1.0, 1.0), atten)
            } else {
                let n = Vec3::new(-d.x * 0.65, 1.0, -d.z * 0.65).normalize();
                let up = 0.5 + 0.5 * n.y;
                let bounce_tint = Vec3::new(0.22, 0.22, 0.21);
                let base_bounce =
                    u.sky_fill.truncate() * bounce_tint * (1.15 + 0.45 * sun.y.max(0.0));
                let slope_return = bounce_tint
                    * (u.sky_up.truncate() * (0.38 * up)
                        + u.transmitted.truncate() * n.dot(sun).max(0.0));
                let h_cos = (d.x * sun.x + d.z * sun.z).clamp(-1.0, 1.0);
                let horizon_at = u.overcast_slate.truncate() * 1.34 + glow(h_cos, 0.65);
                (base_bounce + slope_return).lerp(horizon_at, 1.0 - smooth(0.0, 0.65, -d.y))
            }
        } else {
            let sun = u.sun.truncate();
            let gain = u.sky_fill.w;
            let clear_horizon = |dir_in: Vec3| {
                let dir = Vec3::new(dir_in.x, 0.14, dir_in.z).normalize();
                let sh = render::world_light::eval_sky_sh(&u.sky_sh, dir);
                let dusk = 1.0 - smooth(0.16, 0.36, sun.y);
                let cos_s = dir.dot(sun);
                let broad = (cos_s * 0.5 + 0.5).clamp(0.0, 1.0).powi(3);
                let tight = cos_s.max(0.0).powi(8);
                let haze = Vec3::new(0.075, 0.082, 0.095)
                    .lerp(Vec3::new(0.135, 0.088, 0.062), dusk);
                let mie = (0.22 + 0.06 * dusk) * broad + (0.38 + 0.10 * dusk) * tight;
                sh * (2.12 + 0.40 * smooth(0.14, 0.45, sun.y))
                    + haze
                    + u.key_rgb.truncate() * (mie * (u.sun.w / 3.0).clamp(0.35, 1.35))
            };
            let dome_upper = |rd: Vec3| {
                let azimuth = (rd.x * sun.z - rd.z * sun.x).atan2(rd.x * sun.x + rd.z * sun.z);
                let e = rd.y.clamp(0.0, 1.0).asin();
                let k = u.transmitted.w;
                let lat = if e > k {
                    0.660 + (FRAC_PI_2 - 0.660) * (e - k) / (FRAC_PI_2 - k)
                } else {
                    0.660 * e / k
                };
                let sample = log_sky(Vec2::new(
                    (0.59949 + azimuth / TAU).rem_euclid(1.0),
                    (1.0 - lat / FRAC_PI_2).clamp(0.0005, 0.9995),
                ));
                let light = (sample.x * 6.0 - 4.0).exp2();
                let blue = ((0.505 - sample.y) * 4.5).clamp(-0.23, 1.0);
                let sky =
                    Vec3::new(1.0 - 0.69 * blue, 1.0 - 0.12 * blue, 1.0 + 1.33 * blue) * light;
                let dusk = u.sky_up.w;
                let tint = Vec3::new(1.08, 1.04, 1.0).lerp(
                    Vec3::new(1.42, 0.76, 0.57),
                    dusk * (1.0 - blue.clamp(0.0, 1.0)),
                );
                let haze = rd.dot(sun).clamp(0.0, 1.0).powi(16);
                sky * tint * (1.92 - 0.79 * dusk) + Vec3::new(1.6, 0.58, 0.17) * dusk * haze
            };
            if d.y < 0.0 {
                let ground = terrain(d, sun, u.transmitted.truncate(), u.sky_up.truncate());
                ground.lerp(clear_horizon(d), (7.0 * d.y).exp())
            } else if d.y < 0.094 {
                clear_horizon(d).lerp(dome_upper(d) * gain, smooth(0.0, 0.094, d.y))
            } else {
                dome_upper(d) * gain
            }
        };
        (radiance * u.key_rgb.w).clamp(Vec3::ZERO, Vec3::splat(65504.0))
    }

    #[test]
    fn gpu_sky_probe_math_matches_cpu_dome_and_overcast_across_all_faces() {
        let size = 16u32;
        for mood in [Mood::Golden, Mood::Dusk, Mood::Overcast] {
            let cpu = probe(size, mood);
            let uniform = RangeProbeUniform::build(size, mood);
            let mut max_rel_err = 0.0f32;
            for face in 0..6 {
                for y in 0..size {
                    for x in 0..size {
                        let c = cpu.get_color_at_3d(x, y, face).unwrap().to_linear();
                        let cpu_v = Vec3::new(c.red, c.green, c.blue);
                        let gpu_v = eval_gpu_probe_texel(&uniform, face, x, y);
                        // Account for Rgba16Float half-precision quantization (~1e-3 relative).
                        let denom = cpu_v.max_element().max(1.0);
                        let rel = (cpu_v - gpu_v).abs().max_element() / denom;
                        max_rel_err = max_rel_err.max(rel);
                    }
                }
            }
            assert!(
                max_rel_err < 2.5e-3,
                "{mood:?} GPU vs CPU probe parity drift: {max_rel_err:.6}"
            );
        }
    }

    #[test]
    fn gpu_mode_synchronize_allocates_storage_cubemap_and_updates_request() {
        let mut app = App::new();
        app.insert_resource(Mood::Golden)
            .init_resource::<RangeProbeGpuEnabled>()
            .init_resource::<RangeProbeGpuRequest>();
        let mut gas = GasInput::default();
        gas.params.world_quality.z = 2.0;
        app.insert_resource(gas);
        let mut images = Assets::<Image>::default();
        let original = images.add(Image::default());
        app.insert_resource(images);
        let cam = app
            .world_mut()
            .spawn((
                GasCamera,
                AtmosphereEnvironmentMapLight {
                    intensity: 1.96,
                    size: UVec2::splat(64),
                    ..default()
                },
                GeneratedEnvironmentMapLight {
                    environment_map: original.clone(),
                    ..default()
                },
            ))
            .id();
        app.add_systems(Update, synchronize);
        app.update();

        let env_handle = app
            .world()
            .get::<GeneratedEnvironmentMapLight>(cam)
            .unwrap()
            .environment_map
            .clone();
        assert_ne!(env_handle, original);
        let img = app
            .world()
            .resource::<Assets<Image>>()
            .get(&env_handle)
            .unwrap();
        assert!(img.data.is_none(), "GPU probe must avoid CPU texel allocation");
        assert!(img
            .texture_descriptor
            .usage
            .contains(TextureUsages::STORAGE_BINDING));
        let req = app.world().resource::<RangeProbeGpuRequest>();
        assert_eq!(req.revision, 1);
        assert_eq!(req.size, 64);
        assert_eq!(req.target.as_ref(), Some(&env_handle));

        // Steady frame must not bump revision.
        app.update();
        assert_eq!(app.world().resource::<RangeProbeGpuRequest>().revision, 1);

        // Switching to Legacy restores live sky and clears GPU target.
        *app.world_mut().resource_mut::<Mood>() = Mood::Legacy;
        app.update();
        assert_eq!(
            app.world()
                .get::<GeneratedEnvironmentMapLight>(cam)
                .unwrap()
                .environment_map,
            original
        );
        assert!(app.world().resource::<RangeProbeGpuRequest>().target.is_none());
    }

    #[test]
    fn range_probe_wgsl_validates_in_naga_and_respects_slot_and_syntax_invariants() {
        use bevy::render::render_resource::{DownlevelFlags, WgpuFeatures};
        use bevy::shader::{ShaderCache, ValidateShader};
        let src = include_str!("range_probe.wgsl");
        for (line_no, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.trim_start().starts_with('#'),
                "range_probe.wgsl:{line_no} contains forbidden preprocessor directive"
            );
            assert!(
                !code.contains('%'),
                "range_probe.wgsl:{line_no} contains forbidden modulo op: `{code}`"
            );
            assert!(
                !code.contains("normalize("),
                "range_probe.wgsl:{line_no} contains unguarded normalize(): `{code}`"
            );
        }
        assert!(GPU_PROBE_SAMPLED_TEXTURES <= 16);
        assert!(GPU_PROBE_STORAGE_BUFFERS <= 8);
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x74B3_0001),
        };
        let mut shader = Shader::from_wgsl(src.to_owned(), "range_probe.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("range_probe.wgsl failed Naga validation: {e:?}"));
    }
}
