//! Optional hybrid path lighting for the same opaque prepass as terrain,
//! water and mesh GI. The ordinary GI pass remains valid on every frame.
//! Only a completed trace + denoise redirects later readers.
use super::*;
use bevy::render::renderer::RenderAdapterInfo;
use std::sync::OnceLock;

const MAX_QUERIES: u64 = 450_000;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Select before creating the Bevy app so geometry extraction and device
/// selection agree about whether we need the shared ray scene.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

pub fn requested() -> bool {
    static FROM_ENV: OnceLock<bool> = OnceLock::new();
    ENABLED.load(Ordering::Relaxed)
        || *FROM_ENV.get_or_init(|| std::env::var_os("RTS_VOX_PT").is_some_and(|s| s == "1"))
}

// The render world produces this label. A command-line request by itself
// must never light the active indicator. Only publish complete status changes,
// in the same place as the matching PT_LIGHT report. No render data is read
// by the game thread, so a relaxed atomic index suffices.
const FRAME_LABELS: &[(&str, &str)] = &[
    ("", " | PT · подготовка"),
    ("tracing", " | PT вкл. · с PBR"),
    ("tracing_without_forward", " | PT вкл. · частично"),
    ("compiling", " | PT · компиляция"),
    ("incompatible_sources", " | PT выкл. · шейдеры"),
    ("unsupported_device", " | PT выкл. · устройство"),
    ("missing_scene", " | PT выкл. · нет сцены"),
    ("diagnostic_or_incomplete", " | PT выкл. · режим просмотра"),
    ("view_budget", " | PT выкл. · лимит кадра"),
    ("missed_dispatch", " | PT выкл. · нет кадра"),
];
static LAST_FRAME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn report_index(status: &str) -> usize {
    FRAME_LABELS
        .iter()
        .position(|(code, _)| *code == status)
        .unwrap_or(FRAME_LABELS.len())
}

fn publish_frame(status: &str) {
    LAST_FRAME.store(report_index(status), Ordering::Relaxed);
}

fn frame_label(enabled: bool, index: usize) -> &'static str {
    if !enabled {
        return "";
    }
    FRAME_LABELS
        .get(index)
        .map_or(" | PT выкл.", |&(_, label)| label)
}

/// Most recently encoded view. Startup and fallback have explicit names.
pub fn window_tag() -> &'static str {
    frame_label(requested(), LAST_FRAME.load(Ordering::Relaxed))
}

pub(super) struct Programs {
    trace: Handle<Shader>,
    denoise: Handle<Shader>,
}

pub(super) fn shaders(
    assets: &mut Assets<Shader>,
    common: &str,
    shadow: &str,
    gi: &str,
    sky: &str,
) -> Option<Programs> {
    if !requested() {
        return None;
    }
    let source = world_shader_source;
    let rc = source(
        "radiance_cache_update.wgsl",
        include_str!("../radiance_cache_update.wgsl"),
    );
    let pt = source("path_lighting.wgsl", include_str!("../path_lighting.wgsl"));
    let filter = source("path_filter.wgsl", include_str!("../path_filter.wgsl"));
    let Some(program) = path_source::compose(common, shadow, gi, sky, &rc, &pt) else {
        publish_frame("incompatible_sources");
        println!("PT_LIGHT disabled reason=incompatible_sources");
        return None;
    };
    Some(Programs {
        trace: assets.add(Shader::from_wgsl(program, "render/src/path_lighting.wgsl")),
        denoise: assets.add(Shader::from_wgsl(
            format!("{common}\n{gi}\n{filter}"),
            "render/src/path_filter.wgsl",
        )),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Budget {
    segments: u32,
    samples: u32,
    stride: u32,
}

impl Budget {
    // Keep the normal grid (including the existing one-bounce tier) if it
    // fits. Only try the existing UHD pitch before giving up tracing entirely.
    fn gi_dimensions(self, full: Extent3d) -> UVec2 {
        let normal = voxel_gi_dimensions(full);
        if self.bounded(normal).is_some() {
            return normal;
        }
        let coarse = UVec2::new(full.width.div_ceil(3), full.height.div_ceil(3));
        if self.bounded(coarse).is_some() { coarse } else { normal }
    }

    fn new() -> Self {
        let read = |key, default, max| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(default)
                .clamp(1, max)
        };
        Self {
            segments: read("RTS_VOX_PT_STEPS", 2, 2),
            samples: read("RTS_VOX_PT_SPP", 1, 4),
            stride: read("RTS_VOX_PT_STRIDE", 2, 4),
        }
    }

    // One lane per (possibly incomplete) tile. A receiver can query the
    // sun, each segment and its sampled light, and a separate local
    // emitter at the first hit. All later hits share one visibility ray.
    // Increase sparsity first, then reduce samples. On a wide GI target
    // the minimum two-segment workload can still exceed the cap. Retain
    // one diffuse bounce with visibility before falling back completely.
    fn cost(self, size: UVec2) -> u64 {
        u64::from(size.x.div_ceil(self.stride))
            * u64::from(size.y.div_ceil(self.stride))
            * u64::from(1 + self.samples * (2 * self.segments + 1))
    }

    // The local reflection consumes a ray and one visibility test per
    // selected receiver, even at four diffuse samples. Cycle a subset
    // of tile columns if the whole grid would exceed the original cap.
    fn gloss_period(self, size: UVec2) -> u32 {
        [1, 2, 4]
            .into_iter()
            .find(|&period| self.total_cost(size, period) <= MAX_QUERIES)
            .unwrap_or(0)
    }

    fn total_cost(self, size: UVec2, period: u32) -> u64 {
        let extra = if period > 0 {
            2 * u64::from(size.x.div_ceil(self.stride).div_ceil(period))
                * u64::from(size.y.div_ceil(self.stride))
        } else {
            0
        };
        self.cost(size) + extra
    }

    // On still geometry one glossy sample can be scheduled every
    // stride^2 * period frames. Never borrow that lifetime in motion.
    fn reflection_age(self, period: u32, history_cap: u32, age: u32) -> u32 {
        if period == 0 || history_cap == 0 {
            0
        } else if history_cap <= 3 {
            age
        } else {
            age.max(self.stride * self.stride * period)
        }
    }

    fn bounded(mut self, size: UVec2) -> Option<Self> {
        if size.min_element() == 0 || u64::from(size.x) * u64::from(size.y) > 1_280_000 {
            return None;
        }
        while self.cost(size) > MAX_QUERIES {
            if self.stride < 4 {
                self.stride += 1;
            } else if self.samples > 1 {
                self.samples -= 1;
            } else if self.segments > 1 {
                self.segments -= 1;
            } else {
                return None;
            }
        }
        Some(self)
    }
}

fn trace_layout() -> BindGroupLayoutDescriptor {
    let filtered = TextureSampleType::Float { filterable: true };
    let output = || texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly);
    let read = || storage_buffer_read_only::<Vec<u32>>(false);
    BindGroupLayoutDescriptor::new(
        "live path lighting",
        &[
            comp_entry(2, texture_depth_2d()),
            comp_entry(3, uniform_buffer::<GasParams>(false)),
            comp_entry(5, read()),
            comp_entry(6, texture_2d(filtered)),
            comp_entry(7, read()),
            comp_entry(11, uniform_buffer::<GpuLights>(true)),
            comp_entry(
                13,
                storage_buffer_read_only::<radiance_cache::GpuCombatLightBuffer>(false),
            ),
            comp_entry(15, output()),
            comp_entry(16, output()),
            comp_entry(17, output()),
            comp_entry(21, texture_2d(TextureSampleType::Uint)),
            comp_entry(24, texture_2d_array(filtered)),
            comp_entry(26, texture_2d_array(filtered)),
            comp_entry(28, sampler(SamplerBindingType::Filtering)),
            comp_entry(34, texture_2d_array(filtered)),
            comp_entry(35, texture_2d(filtered)),
            comp_entry(36, texture_cube(filtered)),
            comp_entry(37, sampler(SamplerBindingType::Filtering)),
            comp_entry(38, uniform_buffer::<WorldSky>(false)),
            comp_entry(40, texture_2d(filtered)),
            comp_entry(41, read()),
            comp_entry(42, texture_3d(filtered)),
            comp_entry(43, texture_3d(filtered)),
            comp_entry(44, sampler(SamplerBindingType::Filtering)),
            comp_entry(
                47,
                uniform_buffer::<radiance_cache::RadianceCacheParams>(false),
            ),
            comp_entry(48, uniform_buffer::<UVec4>(false)),
            comp_entry(50, texture_cube(filtered)),
        ],
    )
}

#[derive(Clone, Copy, ShaderType, Default)]
struct Reprojection {
    previous_clip: Mat4,
    previous_world: Mat4,
    // Full dimensions, maximum sample count (0 disables history), max age.
    extent: UVec4,
    // Tile span, flags (L1, forward, gloss age from bit 2), radius, samples.
    flags: UVec4,
}

fn filter_layout(temporal: bool) -> BindGroupLayoutDescriptor {
    let input = || texture_2d(TextureSampleType::Float { filterable: false });
    let output = || texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly);
    let mut entries = vec![
        comp_entry(3, uniform_buffer::<GasParams>(false)),
        comp_entry(8, input()),
        comp_entry(9, input()),
        comp_entry(10, input()),
        comp_entry(11, input()),
        comp_entry(12, input()),
        comp_entry(13, input()),
        comp_entry(15, output()),
        comp_entry(16, output()),
        // Temporal history and spatial ground reflection have disjoint
        // lifetimes at the same slot. Each pass still writes four textures.
        comp_entry(19, output()),
        comp_entry(49, uniform_buffer::<Reprojection>(false)),
    ];
    if temporal {
        entries.extend([
            comp_entry(2, texture_depth_2d()),
            comp_entry(6, input()),
            comp_entry(14, input()),
            comp_entry(
                17,
                texture_storage_2d(TextureFormat::Rgba32Float, StorageTextureAccess::WriteOnly),
            ),
            comp_entry(21, texture_2d(TextureSampleType::Uint)),
        ]);
    } else {
        entries.push(comp_entry(
            18,
            texture_storage_2d_array(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
        ));
    }
    BindGroupLayoutDescriptor::new(
        if temporal {
            "path reprojection"
        } else {
            "path spatial resolve"
        },
        &entries,
    )
}

// Float32 for depth and encoded normals. Retain the source texture for
// each view on both backends, including during a resize.
struct Field {
    _texture: Texture,
    view: TextureView,
}

struct Pair {
    sky: Field,
    bounce: Field,
}
struct Layer {
    light: Pair,
    reflection: Field,
    guide: Field,
}
struct Images {
    dims: UVec2,
    raw: Pair,
    raw_reflection: Field,
    history: [Layer; 2],
    filtered: super::IncidentLayers,
    ground_reflection: TextureView,
}
impl Images {
    fn allocate(device: &RenderDevice, dims: UVec2) -> Self {
        let field = |name: &'static str, format| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some(name),
                size: Extent3d {
                    width: dims.x,
                    height: dims.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor::default());
            Field {
                _texture: texture,
                view,
            }
        };
        let pair = || Pair {
            sky: field("path sky and sun", TextureFormat::Rgba16Float),
            bounce: field("path indirect and weight", TextureFormat::Rgba16Float),
        };
        let layer = || Layer {
            light: pair(),
            reflection: field("path glossy history", TextureFormat::Rgba16Float),
            guide: field("path depth normal material age", TextureFormat::Rgba32Float),
        };
        let (filtered, ground_reflection) = super::IncidentLayers::traced(device, dims);
        Self {
            dims,
            raw: pair(),
            raw_reflection: field("path glossy sample", TextureFormat::Rgba16Float),
            history: [layer(), layer()],
            filtered,
            ground_reflection,
        }
    }
}

// Keep topology and time separate. Reprojection handles a translating
// camera. A new level, excavation, weather cut or an interrupted chain
// must not inherit light from a previous surface at the same pixel.
#[derive(Clone, Copy, PartialEq)]
struct Epoch {
    entity: Entity,
    full_size: UVec2,
    generation: u64,
    terrain: u64,
    props: u64,
    flash: u32,
    parked: bool,
    rc_mode: (bool, bool),
    sun: Vec4,
    key: Vec4,
    sky: Vec4,
    environment: Vec4,
    probe_from_world: Mat4,
}

struct Previous {
    epoch: Epoch,
    occupancy_revision: u64,
    geometry: water_rays::Scene,
    combat: bool,
    clip: Mat4,
    world: Mat4,
    index: u32,
}
impl Previous {
    fn history(&self, epoch: Epoch, input: &GasInput, combat: bool, cycle: u32) -> (u32, u32) {
        if self.epoch != epoch {
            return (0, 0);
        }
        // New light sources and transforms invalidate the old irradiance
        // earlier than the geometry. Restrict shadow trails to a few frames.
        if self.combat || combat {
            return (2, 2);
        }
        if self.occupancy_revision != input.occupancy_revision
            || !self.geometry.same_snapshot(&input.water_objects)
        {
            return (3, 3);
        }
        (20, 2 * cycle)
    }
}

/// Only one GasCamera owns the uniform buffers and the resolve target.
/// Clear its marker *before* all render passes. Even when every terrain
/// pipeline is warming, a reused view cannot consume the previous frame.
pub(super) fn prepare_surfaces(
    mut commands: Commands,
    mut pipeline: ResMut<Pipeline>,
    layouts: Option<Res<bevy::pbr::MeshPipelineViewLayouts>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    views: Query<
        (Entity, &ViewPrepassTextures, &Msaa),
        (
            With<GasCamera>,
            With<DepthPrepass>,
            With<NormalPrepass>,
            Without<bevy::core_pipeline::prepass::DeferredPrepass>,
        ),
    >,
    attached: Query<(Entity, &bevy::pbr::SurfaceLighting)>,
) {
    let Some(pt) = &mut pipeline.paths else {
        return;
    };
    let slot = views
        .single()
        .ok()
        .filter(|(_, _, msaa)| **msaa == Msaa::Off)
        .filter(|_| layouts.as_ref().is_some_and(|l| l.uses_surface_lighting()))
        .map(|(entity, tex, _)| (entity, pt.gi_dimensions(tex.size)))
        .filter(|(_, dims)| pt.budget.bounded(*dims).is_some());
    for (entity, _) in &attached {
        if slot.map(|x| x.0) != Some(entity) {
            commands
                .entity(entity)
                .remove::<bevy::pbr::SurfaceLighting>();
        }
    }
    let Some((entity, dims)) = slot else {
        pt.surface = None;
        return;
    };
    if pt
        .surface
        .as_ref()
        .is_none_or(|(e, size, _)| *e != entity || *size != dims)
    {
        pt.surface = Some((entity, dims, Field::surface(&device, dims)));
    }
    let field = &pt.surface.as_ref().unwrap().2;
    queue.write_texture(
        TexelCopyTextureInfo {
            texture: &field._texture,
            mip_level: 0,
            origin: Origin3d { x: 0, y: 0, z: 2 },
            aspect: TextureAspect::All,
        },
        &[0u8; 8],
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    if !attached
        .get(entity)
        .is_ok_and(|(_, v)| v.0.id() == field.view.id())
    {
        commands
            .entity(entity)
            .insert(bevy::pbr::SurfaceLighting(field.view.clone()));
    }
}

impl Field {
    fn surface(device: &RenderDevice, size: UVec2) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("path lighting at the forward BRDF"),
            size: Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 4,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::STORAGE_BINDING
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });
        Self {
            _texture: texture,
            view,
        }
    }
}

struct Kernel {
    layout: BindGroupLayoutDescriptor,
    id: CachedComputePipelineId,
}

pub(super) struct Pass {
    budget: Budget,
    trace: Kernel,
    temporal: Kernel,
    spatial: Kernel,
    state: UniformBuffer<UVec4>,
    reprojection: UniformBuffer<Reprojection>,
    images: Option<Images>,
    surface: Option<(Entity, UVec2, Field)>,
    dummy: Field,
    lane_clock: u32,
    log_capture_phase: bool,
    previous: Option<Previous>,
    dispatched: bool,
    status: Option<&'static str>,
}

impl Pass {
    pub(super) fn gi_dimensions(&self, full: Extent3d) -> UVec2 {
        self.budget.gi_dimensions(full)
    }

    pub(super) fn new(
        device: &RenderDevice,
        adapter: &RenderAdapterInfo,
        cache: &PipelineCache,
        programs: Option<&Programs>,
    ) -> Option<Self> {
        let programs = programs?;
        let limits = device.limits();
        if !water_rays::supported(device, adapter)
            || limits.max_storage_textures_per_shader_stage < 4
            || limits.max_sampled_textures_per_shader_stage < 12
            || limits.max_uniform_buffers_per_shader_stage < 5
            || limits.max_bindings_per_bind_group < 51
        {
            publish_frame("unsupported_device");
            println!("PT_LIGHT disabled reason=unsupported_device");
            return None;
        }
        let kernel = |name: &'static str,
                      entry: &'static str,
                      shader: &Handle<Shader>,
                      layout: BindGroupLayoutDescriptor,
                      ray: bool| {
            let mut layouts = vec![layout.clone()];
            if ray {
                layouts.push(water_rays::layout(water_rays::surface_stages()));
            }
            let id = cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(name.into()),
                layout: layouts,
                shader: shader.clone(),
                entry_point: Some(entry.into()),
                ..default()
            });
            Kernel { layout, id }
        };
        Some(Self {
            budget: Budget::new(),
            trace: kernel(
                "trace opaque indirect",
                path_source::ENTRY,
                &programs.trace,
                trace_layout(),
                true,
            ),
            temporal: kernel(
                "reproject paths",
                "accumulate",
                &programs.denoise,
                filter_layout(true),
                false,
            ),
            spatial: kernel(
                "resolve paths",
                "resolve",
                &programs.denoise,
                filter_layout(false),
                false,
            ),
            state: default(),
            reprojection: default(),
            images: None,
            surface: None,
            dummy: Field::surface(device, UVec2::ONE),
            lane_clock: 0,
            log_capture_phase: std::env::var("RTS_VOX_CAPTURE_SERIAL").as_deref() == Ok("1")
                && std::env::var("RTS_VOX_CAPTURE_VERIFY_STATE").as_deref() == Ok("1"),
            previous: None,
            dispatched: false,
            status: None,
        })
    }

    pub(super) fn begin_frame(&mut self) {
        if !self.dispatched {
            // ShadeTerrain can be absent while the view or its depth
            // prepass is unavailable. Do not retain a stale "active" log.
            if matches!(self.status, Some("tracing" | "tracing_without_forward")) {
                self.fallback("missed_dispatch");
            }
            self.previous = None;
        }
        self.dispatched = false;
    }

    fn fallback(&mut self, reason: &'static str) {
        if self.status != Some(reason) {
            publish_frame(reason);
            println!("PT_LIGHT fallback reason={reason}");
        }
        self.status = Some(reason);
        self.previous = None;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode(
    ctx: &mut RenderContext,
    pipeline: &mut Pipeline,
    rc: &radiance_cache::RadianceCache,
    input: &GasInput,
    cache: &PipelineCache,
    queue: &RenderQueue,
    lights: &LightMeta,
    offset: &ViewLightsUniformOffset,
    entity: Entity,
    depth: &TextureView,
    normals: &TextureView,
    transmission: &TextureView,
    irradiance: &TextureView,
    radiance: &TextureView,
    pbr: &terrain_pbr::TerrainPbrGpu,
) {
    let Some(pt) = pipeline.paths.as_mut() else {
        return;
    };
    let targets = pipeline.half_targets.as_mut().expect("prepared GI targets");
    targets.filtered = None;
    let p = pipeline.uniform.get();
    // A second view would see the last write to a shared queue uniform.
    if pt.dispatched {
        return;
    }
    if !input.terrain_valid
        || p.look.y != 0.
        || p.world_quality.x < 0.5
        || p.section.truncate().length_squared() > 0.5
    {
        pt.fallback("diagnostic_or_incomplete");
        return;
    }
    let Some(scene) = pipeline.ray_water.as_ref().and_then(|rt| rt.path_binding()) else {
        pt.fallback("missing_scene");
        return;
    };
    let (Some(trace), Some(temporal), Some(spatial)) = (
        cache.get_compute_pipeline(pt.trace.id),
        cache.get_compute_pipeline(pt.temporal.id),
        cache.get_compute_pipeline(pt.spatial.id),
    ) else {
        pt.fallback("compiling");
        return;
    };
    let dims = targets.gi_dims;
    let Some(budget) = pt.budget.bounded(dims) else {
        pt.fallback("view_budget");
        return;
    };
    let device = ctx.render_device();
    let size = UVec2::new(targets.full_size.width, targets.full_size.height);
    if pt.images.as_ref().is_none_or(|t| t.dims != dims) {
        pt.images = Some(Images::allocate(device, dims));
        pt.previous = None;
        pt.status = None;
    }
    let img = pt.images.as_ref().expect("path targets");
    let flags = rc.params_uniform.get().frame_flags;
    let epoch = Epoch {
        entity,
        full_size: size,
        generation: input.combat_lights.generation,
        terrain: input.static_terrain_revision,
        props: input.prop_revision,
        flash: input.combat_lights.spike_counter,
        parked: input.distant_only,
        rc_mode: (flags.x != 0, flags.w != 0),
        sun: p.sun,
        key: p.key_rgb,
        sky: p.sky,
        environment: pipeline.terrain_sky.get().info,
        probe_from_world: pipeline.terrain_sky.get().probe_from_world,
    };
    let combat = rc.active_combat_lights != 0;
    let (cap, age) = pt.previous.as_ref().map_or((0, 0), |last| {
        last.history(epoch, input, combat, budget.stride * budget.stride)
    });
    let index = pt
        .previous
        .as_ref()
        .filter(|_| cap > 0)
        .map_or(0, |t| t.index.wrapping_add(1));
    let prev = pt.previous.as_ref();
    let dest = &img.history[(index & 1) as usize];
    let history = &img.history[((index ^ 1) & 1) as usize];
    let forward = pt
        .surface
        .as_ref()
        .filter(|(owner, size, _)| *owner == entity && *size == dims);
    let output = forward.map_or(&pt.dummy, |(_, _, f)| f);
    // A terrain receiver uses the third filtered layer even on a view
    // without the optional Bevy mesh binding. It shares the same ray cap.
    let period = budget.gloss_period(dims);
    // A light flash resets history but must not pin the same active lane.
    pt.state.set(UVec4::new(
        pt.lane_clock,
        budget.segments,
        budget.samples | (period << 8),
        budget.stride,
    ));
    pt.state.write_buffer(device, queue);
    pt.reprojection.set(Reprojection {
        previous_clip: prev.map_or(p.clip_from_world, |old| old.clip),
        previous_world: prev.map_or(p.world_from_clip, |old| old.world),
        extent: UVec4::new(size.x, size.y, cap, age),
        flags: UVec4::new(
            budget.stride,
            (flags.w & 1)
                | (u32::from(forward.is_some()) << 1)
                | (budget.reflection_age(period, cap, age) << 2),
            2,
            budget.samples,
        ),
    });
    pt.reprojection.write_buffer(device, queue);

    let ray_group = device.create_bind_group(
        "opaque path lighting",
        &cache.get_bind_group_layout(&pt.trace.layout),
        &[
            bg_entry(2, depth),
            bg_entry(3, pipeline.uniform.binding().unwrap()),
            bg_entry(5, pipeline.terrain.as_entire_binding()),
            bg_entry(6, normals),
            bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
            bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
            bg_entry(13, rc.combat_lights_buf.as_entire_binding()),
            bg_entry(15, &img.raw.sky.view),
            bg_entry(16, &img.raw.bounce.view),
            bg_entry(17, &img.raw_reflection.view),
            bg_entry(21, &targets.surface_id),
            bg_entry(24, &pbr.albedo_h_view),
            bg_entry(26, &pbr.rough_ao_view),
            bg_entry(28, &pbr.sampler),
            bg_entry(34, &pipeline.range_ground),
            bg_entry(35, transmission),
            bg_entry(36, irradiance),
            bg_entry(37, &pipeline.sky_filter),
            bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
            bg_entry(40, &pipeline.clouds.0),
            bg_entry(41, pipeline.distant_mip.buffer.as_entire_binding()),
            bg_entry(42, &rc.l0_curr_view),
            bg_entry(43, &rc.l1_curr_view),
            bg_entry(44, &rc.toroidal_sampler),
            bg_entry(47, rc.params_uniform.binding().unwrap()),
            bg_entry(48, pt.state.binding().unwrap()),
            bg_entry(50, radiance),
        ],
    );
    let temporal_group = device.create_bind_group(
        "path temporal reuse",
        &cache.get_bind_group_layout(&pt.temporal.layout),
        &[
            bg_entry(2, depth),
            bg_entry(3, pipeline.uniform.binding().unwrap()),
            bg_entry(6, normals),
            bg_entry(8, &img.raw.sky.view),
            bg_entry(9, &img.raw.bounce.view),
            bg_entry(10, &history.light.sky.view),
            bg_entry(11, &history.light.bounce.view),
            bg_entry(12, &history.guide.view),
            bg_entry(13, &history.reflection.view),
            bg_entry(14, &img.raw_reflection.view),
            bg_entry(15, &dest.light.sky.view),
            bg_entry(16, &dest.light.bounce.view),
            bg_entry(17, &dest.guide.view),
            bg_entry(19, &dest.reflection.view),
            bg_entry(21, &targets.surface_id),
            bg_entry(49, pt.reprojection.binding().unwrap()),
        ],
    );
    let spatial_group = device.create_bind_group(
        "path spatial resolve",
        &cache.get_bind_group_layout(&pt.spatial.layout),
        &[
            bg_entry(3, pipeline.uniform.binding().unwrap()),
            bg_entry(8, &targets.gi.sky),
            bg_entry(9, &targets.gi.bounce),
            bg_entry(10, &dest.light.sky.view),
            bg_entry(11, &dest.light.bounce.view),
            bg_entry(12, &dest.guide.view),
            bg_entry(13, &dest.reflection.view),
            bg_entry(15, &img.filtered.sky),
            bg_entry(16, &img.filtered.bounce),
            bg_entry(18, &output.view),
            bg_entry(19, &img.ground_reflection),
            bg_entry(49, pt.reprojection.binding().unwrap()),
        ],
    );
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    for (name, kernel, group, ray) in [
        ("path-trace", trace, &ray_group, true),
        ("path-reproject", temporal, &temporal_group, false),
        ("path-resolve", spatial, &spatial_group, false),
    ] {
        let span = diagnostics.time_span(ctx.command_encoder(), name);
        {
            let mut compute = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some(name),
                    timestamp_writes: None,
                });
            compute.set_pipeline(kernel);
            if ray {
                compute.set_bind_group(0, group, &[offset.offset]);
                compute.set_bind_group(1, scene, &[]);
            } else {
                compute.set_bind_group(0, group, &[]);
            }
            compute.dispatch_workgroups(dims.x.div_ceil(8), dims.y.div_ceil(8), 1);
        }
        span.end(ctx.command_encoder());
    }
    targets.filtered = Some(img.filtered.both.clone());
    pt.previous = Some(Previous {
        epoch,
        occupancy_revision: input.occupancy_revision,
        geometry: input.water_objects.clone(),
        combat,
        clip: p.clip_from_world,
        world: p.world_from_clip,
        index,
    });
    if pt.log_capture_phase {
        // One marker per successful encode, using the same clock as
        // path_state.x. A held view can still trace a different lane.
        println!(
            "CAPTURE_PT clock={} index={index} cap={cap} age={age} stride={} gloss={period}",
            pt.lane_clock, budget.stride,
        );
    }
    pt.lane_clock = pt.lane_clock.wrapping_add(1);
    pt.dispatched = true;
    let active = if forward.is_some() {
        "tracing"
    } else {
        "tracing_without_forward"
    };
    if pt.status != Some(active) {
        println!(
            "PT_LIGHT pass=path_trace+temporal+spatial size={}x{} steps={} spp={} stride={} query_ceiling={} forward_pbr={} gloss_period={} requested_steps={} requested_spp={} requested_stride={} reduced_steps={}",
            dims.x, dims.y, budget.segments, budget.samples, budget.stride,
            budget.total_cost(dims, period), forward.is_some(), period, pt.budget.segments,
            pt.budget.samples, pt.budget.stride, budget.segments < pt.budget.segments,
        );
        publish_frame(active);
        pt.status = Some(active);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_lighting_title_distinguishes_requested_active_partial_and_fallback() {
        let active = report_index("tracing");
        let partial = report_index("tracing_without_forward");
        let ready = frame_label(true, active);
        assert_eq!(frame_label(false, active), "");
        assert!(ready.contains("с PBR"));
        assert!(frame_label(true, partial).contains("частично"));
        assert!(frame_label(true, 0).contains("подготовка"));
        for (id, &(reason, _)) in FRAME_LABELS.iter().enumerate() {
            assert_eq!(report_index(reason), id);
            if matches!(reason, "tracing" | "tracing_without_forward") {
                continue;
            }
            let label = frame_label(true, id);
            assert_ne!(label, ready);
            assert_ne!(label, frame_label(true, partial));
        }
        for reason in ["missed_dispatch", "unsupported_device", "unknown_reason"] {
            assert!(frame_label(true, report_index(reason)).contains("выкл."));
        }
    }

    #[test]
    fn path_and_water_groups_fit_their_declared_stage_budgets() {
        use bevy::render::render_resource::{BindingType, BufferBindingType};
        let shared = ShaderStages::COMPUTE | ShaderStages::FRAGMENT;
        let rays = water_rays::layout(shared);
        assert!(rays.entries.iter().all(|e| e.visibility == shared));
        // Match wgpu's per-stage accounting across groups. A 2d-array
        // texture is one binding. A binding array needs a separate limit.
        let count = |stage: ShaderStages, groups: &[&BindGroupLayoutDescriptor]| {
            let mut n = [0u32; 6];
            for group in groups {
                for entry in group.entries.iter() {
                    assert!(entry.binding < 51 && entry.count.is_none());
                    assert!(entry.visibility.contains(stage));
                    let slot = match entry.ty {
                        BindingType::Texture { .. } => 0,
                        BindingType::StorageTexture { .. } => 1,
                        BindingType::Buffer { ty: BufferBindingType::Storage { .. }, .. } => 2,
                        BindingType::Buffer { ty: BufferBindingType::Uniform, .. } => 3,
                        BindingType::Sampler(_) => 4,
                        BindingType::AccelerationStructure { .. } => 5,
                        _ => panic!("unexpected binding {}", entry.binding),
                    };
                    n[slot] += 1;
                }
            }
            n
        };
        let compute = ShaderStages::COMPUTE;
        let fragment = ShaderStages::FRAGMENT;
        assert_eq!(count(compute, &[&trace_layout(), &rays]), [12, 3, 5, 5, 3, 1]);
        assert_eq!(count(compute, &[&filter_layout(true)]), [10, 4, 0, 2, 0, 0]);
        assert_eq!(count(compute, &[&filter_layout(false)]), [6, 4, 0, 2, 0, 0]);
        // Gas regions (binding 14) carry locally shadowed impacts into the water pass.
        let water = water_layout();
        assert!(water.entries.iter().any(|e| e.binding == 14
            && matches!(e.ty, BindingType::Buffer { ty: BufferBindingType::Uniform, .. })));
        assert_eq!(count(fragment, &[&water, &rays]), [16, 0, 5, 5, 3, 1]);
        assert_eq!(count(fragment, &[&terrain_colour_layout()]), [16, 0, 6, 3, 3, 0]);
    }

    #[test]
    fn path_lighting_filter_shader_reaches_only_its_declared_resources() {
        let src = concat!(
            include_str!("../terrain_common.wgsl"),
            "\n",
            include_str!("../terrain_surface.wgsl"),
            "\n",
            include_str!("../voxel_gi_common.wgsl"),
            "\n",
            include_str!("../path_filter.wgsl")
        );
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        assert_eq!(module.entry_points.len(), 2);
        for (i, entry) in module.entry_points.iter().enumerate() {
            assert_eq!(entry.workgroup_size, [8, 8, 1]);
            assert_eq!(entry.stage, naga::ShaderStage::Compute);
            let uses = info.get_entry_point(i);
            let mut used = Vec::new();
            for (id, var) in module.global_variables.iter() {
                if uses[id].is_empty() {
                    continue;
                }
                let Some(slot) = &var.binding else {
                    continue;
                };
                assert_eq!(slot.group, 0);
                if slot.binding == 49 {
                    let naga::TypeInner::Struct { span, .. } = module.types[var.ty].inner else {
                        panic!()
                    };
                    assert_eq!(u64::from(span), Reprojection::min_size().get());
                }
                used.push(slot.binding);
            }
            used.sort_unstable();
            let temporal = match entry.name.as_str() {
                "accumulate" => true,
                "resolve" => false,
                _ => panic!(),
            };
            let mut declared: Vec<u32> = filter_layout(temporal)
                .entries
                .iter()
                .map(|e| e.binding)
                .collect();
            declared.sort_unstable();
            assert_eq!(used, declared);
        }
    }

    #[test]
    fn path_lighting_wide_grid_uses_uhd_pitch_only_before_a_full_fallback() {
        let b = Budget { segments: 2, samples: 1, stride: 2 };
        let full = |width, height| Extent3d { width, height, depth_or_array_layers: 1 };
        for (w, h, ceiling) in [(3840, 1600, 343_040), (5120, 1440, 409_920)] {
            let size = full(w, h);
            assert!(b.bounded(voxel_gi_dimensions(size)).is_none());
            let grid = b.gi_dimensions(size);
            let active = b.bounded(grid).unwrap();
            assert_eq!(active.segments, 2);
            assert_eq!(active.total_cost(grid, active.gloss_period(grid)), ceiling);
            assert!(ceiling <= MAX_QUERIES);
        }
        for (w, h) in [(3841, 1601), (1441, 5121)] {
            let grid = b.gi_dimensions(full(w, h));
            assert!(b.bounded(grid).is_some());
            // Mirror gi_pitch and check coverage of both odd edges.
            assert!(w > 2 * grid.x || h > 2 * grid.y);
            for (n, cells) in [(w, grid.x), (h, grid.y)] {
                assert!((cells - 1) * 3 < n && n <= cells * 3);
            }
        }
        for (w, h) in [(1920, 1080), (3440, 1440), (3840, 2160), (7680, 2160)] {
            let size = full(w, h);
            assert_eq!(b.gi_dimensions(size), voxel_gi_dimensions(size));
        }
        assert!(b.bounded(b.gi_dimensions(full(7680, 2160))).is_none());
    }

    #[test]
    fn path_lighting_wide_target_keeps_a_real_bounce_within_the_existing_cap() {
        let requested = Budget { segments: 2, samples: 1, stride: 2 };
        let wide = UVec2::new(1720, 720);
        let uhd = UVec2::new(1280, 720);
        let edge = UVec2::new(1500, 800);
        let exact = requested.bounded(edge).unwrap();
        assert_eq!(exact.segments, 2);
        assert_eq!(exact.cost(edge), MAX_QUERIES);
        assert_eq!(exact.gloss_period(edge), 0);
        let actual = requested.bounded(wide).unwrap();
        assert_eq!(actual, Budget { segments: 1, samples: 1, stride: 4 });
        assert_eq!(actual.gloss_period(wide), 2);
        assert_eq!(actual.total_cost(wide, 2), 387_000);
        assert_eq!(requested.bounded(uhd).unwrap().segments, 2);
        assert_eq!(requested.bounded(UVec2::new(1600, 750)).unwrap().segments, 1);
        assert!(requested.bounded(UVec2::new(1720, 745)).is_none());
        assert_eq!(requested.bounded(wide).unwrap(), actual);
    }

    #[test]
    fn path_lighting_budget_bounds_odd_tiles_and_resize() {
        for segments in 1..=2 {
            for samples in 1..=4 {
                for stride in 1..=4 {
                    let b = Budget {
                        segments,
                        samples,
                        stride,
                    };
                    for size in [
                        UVec2::ONE,
                        UVec2::new(768, 432),
                        UVec2::new(961, 541),
                        UVec2::new(1280, 720),
                        UVec2::new(1201, 966),
                    ] {
                        let actual = b.bounded(size).expect("native resolution");
                        assert!(actual.stride >= stride && actual.stride <= 4);
                        assert!(actual.samples <= samples && actual.samples >= 1);
                        assert_eq!(actual.segments, segments);
                        let period = actual.gloss_period(size);
                        assert!(actual.total_cost(size, period) <= 450_000);
                        assert!([0, 1, 2, 4].contains(&period));
                    }
                    assert!(b.bounded(UVec2::MAX).is_none());
                    assert!(b.bounded(UVec2::ZERO).is_none());
                }
            }
        }
    }

    #[test]
    fn path_lighting_specular_budget_includes_the_edge_tile_and_its_shadow() {
        let base = Budget {
            segments: 2,
            samples: 1,
            stride: 2,
        };
        for size in [UVec2::new(960, 540), UVec2::new(1280, 720)] {
            let b = base.bounded(size).unwrap();
            assert_eq!(b.gloss_period(size), 2);
            assert!(b.total_cost(size, 1) > MAX_QUERIES);
            assert_eq!(b.total_cost(size, 2), 403200);
        }
        let small = UVec2::new(641, 361);
        let b = base.bounded(small).unwrap();
        assert_eq!(b.total_cost(small, 2) - b.cost(small), 2 * 161 * 181);
        for x in 1u32..=53 {
            for y in 1..=23 {
                for period in [1, 2, 4] {
                    let mut visits = vec![0; x as usize];
                    for frame in 0..period {
                        for row in 0..y {
                            let mut extra = 0;
                            for col in 0..x {
                                if (col + row + frame) & (period - 1) == 0 {
                                    extra += 1;
                                    visits[col as usize] += 1;
                                }
                            }
                            assert!(extra <= x.div_ceil(period));
                        }
                    }
                    assert!(visits.into_iter().all(|n| n == y));
                }
            }
        }
    }

    #[test]
    fn path_lighting_history_expires_on_terrain_flash_and_scene_change() {
        let mut input = GasInput::default();
        let epoch = Epoch {
            entity: Entity::PLACEHOLDER,
            full_size: UVec2::new(1600, 900),
            generation: 3,
            terrain: 2,
            props: 5,
            flash: 11,
            parked: false,
            rc_mode: (true, true),
            sun: Vec4::ONE,
            key: Vec4::ONE,
            sky: Vec4::ONE,
            environment: Vec4::ONE,
            probe_from_world: Mat4::IDENTITY,
        };
        let prior = Previous {
            epoch,
            geometry: input.water_objects.clone(),
            occupancy_revision: input.occupancy_revision,
            combat: false,
            clip: Mat4::IDENTITY,
            world: Mat4::IDENTITY,
            index: 14,
        };
        assert_eq!(prior.history(epoch, &input, false, 4), (20, 8));
        assert_eq!(prior.history(epoch, &input, true, 4), (2, 2));
        for change in [
            Epoch {
                generation: 4,
                ..epoch
            },
            Epoch {
                terrain: 3,
                ..epoch
            },
            Epoch {
                environment: Vec4::Z,
                ..epoch
            },
            Epoch {
                probe_from_world: Mat4::from_rotation_y(0.2),
                ..epoch
            },
            Epoch { props: 6, ..epoch },
            Epoch { flash: 12, ..epoch },
            Epoch {
                parked: true,
                ..epoch
            },
            Epoch {
                rc_mode: (true, false),
                ..epoch
            },
            Epoch {
                full_size: UVec2::new(1600, 901),
                ..epoch
            },
            Epoch {
                sun: Vec4::Y,
                ..epoch
            },
        ] {
            assert_eq!(prior.history(change, &input, false, 4), (0, 0));
        }
        input.water_objects.terrain_only();
        assert_eq!(prior.history(epoch, &input, false, 4), (3, 3));
    }

    #[test]
    fn path_lighting_roughness_stays_separate_from_material_and_age() {
        // RGB10A2 normal prepass, then the RGBA32F reprojection guide.
        assert_eq!(
            bevy::core_pipeline::prepass::NORMAL_PREPASS_FORMAT,
            TextureFormat::Rgb10a2Unorm
        );
        let thresholds = [0.20_f32, 0.36, 0.62];
        for (r, expected) in [
            (0., 0u32),
            (0.19, 0),
            (0.2, 1),
            (0.35, 1),
            (0.36, 2),
            (0.61, 2),
            (0.62, 3),
            (1., 3),
        ] {
            let code = thresholds.iter().filter(|&&t| r >= t).count() as u32;
            let stored = ((code as f32 / 3.) * 3.).round() as u32;
            assert_eq!(stored, expected);
            // The forward field is read with textureLoad. Simulate the
            // coarsest half lattice below 8 (1/256 per step).
            for i in 0..=100 {
                let coverage = i as f32 * 0.01;
                let half = ((2. * stored as f32 + coverage) * 256.).round() / 256.;
                let decoded = (half * 0.5).floor() as u32;
                assert_eq!(decoded, stored);
                assert!((half - 2. * decoded as f32 - coverage).abs() <= 1. / 512. + 1e-6);
            }
            for age in 0u32..=32 {
                for mat in 0u32..16 {
                    for gloss in 0u32..=64 {
                        let tag = (mat | stored << 4 | age << 6 | gloss << 12) as f32 as u32;
                        assert_eq!(
                            (tag & 15, tag >> 4 & 3, tag >> 6 & 63, tag >> 12),
                            (mat, code, age, gloss)
                        );
                    }
                }
            }
        }
        let filter = include_str!("../path_filter.wgsl");
        assert!(filter.contains("((u32(guide.w) >> 4u) & 3u) == band"));
        assert!(filter.contains("((u32(own.w) ^ u32(guide.w)) & 48u) == 0u"));
        assert!(filter.contains("saturate(face_reflection.w)+2.*band"));
        let trace = include_str!("../path_lighting.wgsl");
        assert!(trace.contains("gi_reflection_band(sid & 15u,normal_sample.w)"));
        assert!(filter.contains("gi_reflection_band(material,normal_sample.w)"));
        assert!(filter.contains("textureStore(updated_reflection,hp,ground_reflection)"));
        assert!(trace.contains("band < 3u && period > 0u"));
    }

    #[test]
    fn path_lighting_diffuse_fill_cannot_keep_a_stale_reflection_alive() {
        for stride in 1..=4 {
            let b = Budget {
                stride,
                samples: 1,
                segments: 2,
            };
            let cycle = stride * stride;
            assert_eq!(b.reflection_age(0, 20, 2 * cycle), 0);
            for period in [1, 2, 4] {
                assert_eq!(b.reflection_age(period, 0, 0), 0);
                assert_eq!(b.reflection_age(period, 2, 2), 2);
                assert_eq!(b.reflection_age(period, 3, 3), 3);
                let still = b.reflection_age(period, 20, 2 * cycle);
                assert!((period * cycle..=64).contains(&still));
            }
        }
        let filter = include_str!("../path_filter.wgsl");
        let trace = include_str!("../path_lighting.wgsl");
        assert!(trace.contains("vec4(bounce / accepted, accepted)"));
        assert!(filter.contains("min(sample_gi.w, f32(reprojection.flags.w))"));
        assert!(filter.contains("reflection_age <= reflection_limit"));
        assert!(filter.contains("(reflection_age << 12u)"));
        assert_eq!(filter.matches("guide.w) >> 6u) & 63u").count(), 2);
    }

    #[test]
    fn path_lighting_confidence_preserves_the_material_code() {
        // Half-precision ULP is at most 1/128 throughout this range.
        for m in 0..16 {
            for k in 0..=100 {
                let v = m as f32 + 0.25 * k as f32 / 100.;
                let packed = (v * 128.).round() / 128.;
                assert_eq!(packed.round() as u32, m);
                assert!(((packed - m as f32) * 4. - k as f32 / 100.).abs() <= 1. / 64. + 1e-6);
            }
        }
    }

    #[test]
    fn moving_unit_occupancy_bounds_history_instead_of_hard_reset() {
        let mut input = GasInput::default();
        input.publish_terrain(std::iter::once(0..4));
        let base_epoch = Epoch {
            entity: Entity::PLACEHOLDER,
            full_size: UVec2::new(1920, 1080),
            generation: 1,
            terrain: input.static_terrain_revision,
            props: 0,
            flash: 0,
            parked: false,
            rc_mode: (true, true),
            sun: Vec4::Y,
            key: Vec4::ONE,
            sky: Vec4::ONE,
            environment: Vec4::ZERO,
            probe_from_world: Mat4::IDENTITY,
        };
        let prev = Previous {
            epoch: base_epoch,
            occupancy_revision: input.occupancy_revision,
            geometry: water_rays::Scene::default(),
            combat: false,
            clip: Mat4::IDENTITY,
            world: Mat4::IDENTITY,
            index: 1,
        };
        // Calm static frame accumulates full history.
        assert_eq!(prev.history(base_epoch, &input, false, 4), (20, 8));

        // Moving unit occupancy updates GPU words without bumping static_terrain_revision.
        let prev_static = input.static_terrain_revision;
        let prev_upload = input.terrain_revision;
        input.publish_occupancy(std::iter::once(8..12));
        assert_eq!(input.static_terrain_revision, prev_static);
        assert_eq!(input.terrain_revision, prev_upload + 1);
        let moved_epoch = Epoch {
            terrain: input.static_terrain_revision,
            ..base_epoch
        };
        assert_eq!(prev.history(moved_epoch, &input, false, 4), (3, 3));

        // Real static terrain excavation still triggers a full (0, 0) history reset.
        input.publish_terrain(std::iter::once(16..20));
        assert_eq!(input.static_terrain_revision, prev_static + 1);
        let excavated_epoch = Epoch {
            terrain: input.static_terrain_revision,
            ..base_epoch
        };
        assert_eq!(prev.history(excavated_epoch, &input, false, 4), (0, 0));
    }
}
