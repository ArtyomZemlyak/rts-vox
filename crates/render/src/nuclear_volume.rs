//! GPU raymarched analytical volumetric nuclear mushroom cloud & Wilson condensation dome.
//!
//! Pure presentation layer (`docs/13-gpu.md` render mode): replaces the heavy per-frame
//! CPU `49x57x49` nuclear cloud voxelizer with a multi-component analytical volumetric
//! field raymarched against `ViewPrepassTextures::depth_view()` (reverse-Z, perspective &
//! orthographic safe). Fed from `fire/nuclear.rs` via [`NuclearVolumetricState`].

use crate::gas::{GasCamera, GasInput, GasSystems};
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::post_process::bloom::bloom;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use std::collections::{HashMap, HashSet};

/// Maximum simultaneous active volumetric nuclear clouds.
pub const MAX_NUCLEAR_CLOUDS: usize = 4;
/// Total strategic lifetime of a nuclear mushroom cloud in seconds.
pub const NUCLEAR_LIFE_SECS: f32 = 26.0;
/// Reference yield radius (world units) corresponding to `yield_scale = 1.0`.
pub const REFERENCE_YIELD_RADIUS: f32 = 2048.0;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum NuclearVolumetricSystems {
    Render,
}

#[inline]
fn smooth01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Main-world descriptor for one active strategic nuclear detonation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NuclearCloudEvent {
    /// Ground detonation center in world units.
    pub origin: Vec3,
    /// Elapsed time since detonation in seconds (`0.0 .. NUCLEAR_LIFE_SECS`).
    pub age: f32,
    /// Blast reach in world units (default `2048.0`).
    pub yield_radius: f32,
    /// Deterministic per-detonation phase seed.
    pub seed: u32,
}

/// Main-world resource synced from `fire.rs` each frame and extracted to the RenderWorld.
#[derive(Resource, Clone, Default, Debug, PartialEq)]
pub struct NuclearVolumetricState {
    pub events: Vec<NuclearCloudEvent>,
}

impl NuclearVolumetricState {
    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn set_events(&mut self, iter: impl IntoIterator<Item = NuclearCloudEvent>) {
        self.events.clear();
        for ev in iter {
            if ev.age.is_finite() && ev.age >= 0.0 && ev.age < NUCLEAR_LIFE_SECS {
                self.events.push(ev);
                if self.events.len() == MAX_NUCLEAR_CLOUDS {
                    break;
                }
            }
        }
    }
}

impl ExtractResource for NuclearVolumetricState {
    type Source = Self;

    fn extract_resource(source: &Self) -> Self {
        source.clone()
    }
}

/// CPU-evaluated analytical stage parameters matching the GPU raymarch uniform layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NuclearStageParams {
    pub origin: Vec3,
    pub age: f32,
    pub yield_scale: f32,
    pub cap_center: Vec3,
    pub cap_height: f32,
    pub cap_radius: f32,
    pub torus_major_r: f32,
    pub torus_minor_r: f32,
    pub grow: f32,
    pub crown_rollout: f32,
    pub fade: f32,
    pub seed_phase: f32,
    pub fireball_height: f32,
    pub fireball_radius: f32,
    pub fireball_heat: f32,
    pub ember_heat: f32,
    pub wilson_radius: f32,
    pub wilson_strength: f32,
    pub collar_height: f32,
    pub collar_strength: f32,
    pub stem_base_radius: f32,
    pub stem_waist_radius: f32,
    pub skirt_radius: f32,
    pub skirt_height: f32,
    pub bounds_center: Vec3,
    pub bounds_radius: f32,
}

/// Evaluates all analytical nuclear detonation curves (fireball, Wilson condensation dome,
/// toroidal rolling mushroom cap, stem, ground Mach-stem dust skirt, and tight bounding sphere)
/// for a given `(origin, age, yield_radius, seed)`.
pub fn evaluate_nuclear_stage(
    origin: Vec3,
    age: f32,
    yield_radius: f32,
    seed: u32,
) -> NuclearStageParams {
    let t = age.max(0.0);
    let yield_scale = (yield_radius / REFERENCE_YIELD_RADIUS).clamp(0.25, 2.0);
    if !t.is_finite() || t >= NUCLEAR_LIFE_SECS {
        return NuclearStageParams {
            origin,
            age: t,
            yield_scale,
            ..default()
        };
    }

    let lift = (t - 0.35).max(0.0);
    let grow = 1.0 - (-lift * 0.34).exp();
    let cap_height = (70.0 + 1600.0 * grow + t * 12.0) * yield_scale;
    let cap_radius = (60.0 + 720.0 * (1.0 - (-t * 0.32).exp())) * yield_scale;
    let crown_rollout = smooth01((t - 1.8) / 4.2);
    let fade = 1.0 - smooth01((t - 17.0) / 9.0);

    let wind_lean = Vec3::new(cap_height * 0.045, 0.0, cap_height * 0.022) * grow;
    let cap_center = origin + Vec3::Y * cap_height + wind_lean;

    let torus_major_r = cap_radius * (0.28 + 0.56 * crown_rollout);
    let torus_minor_r = cap_radius * (0.42 - 0.09 * crown_rollout);

    let fireball_height = cap_height * (0.72 + crown_rollout * 0.28);
    let fireball_radius = if t < 6.5 {
        (65.0 + 370.0 * (1.0 - (-t * 2.1).exp()))
            * yield_scale
            * (1.0 - smooth01((t - 2.0) / 4.5) * 0.25)
    } else {
        0.0
    };
    let fireball_heat = if t < 6.5 {
        (1.0 - smooth01((t - 1.2) / 5.3)) * (1.0 + 2.2 * (-t * 7.5).exp())
    } else {
        0.0
    };
    let ember_heat = (1.0 - smooth01((t - 2.0) / 10.0)) * smooth01((t - 0.6) / 1.4);

    // Supersonic Wilson condensation dome: forms rapidly at 0.08 s, peaks ~0.6..1.1 s, evaporates by 2.6 s.
    let wilson_strength =
        smooth01((t - 0.06) / 0.16) * (1.0 - smooth01((t - 1.05) / 1.55)) * fade;
    let wilson_radius =
        (110.0 + 840.0 * (1.0 - (-t * 1.35).exp()) + t * 95.0) * yield_scale;

    // Secondary mid-stem condensation collar ring (1.1 .. 4.8 s).
    let collar_strength =
        smooth01((t - 1.1) / 0.55) * (1.0 - smooth01((t - 2.6) / 2.2)) * fade;
    let collar_height = cap_height * 0.58;

    let stem_grow = smooth01((t - 0.40) / 1.6);
    let stem_base_radius = (185.0 * (0.35 + 0.65 * grow)) * stem_grow * yield_scale;
    let stem_waist_radius = (112.0 * (0.38 + 0.62 * grow)) * stem_grow * yield_scale;

    let skirt_grow = smooth01((t - 0.22) / 1.4);
    let skirt_radius = cap_radius * 0.92 * skirt_grow;
    let skirt_height = (135.0 * (0.4 + 0.6 * grow)) * skirt_grow * yield_scale;

    // Conservative bounding sphere covering mushroom cap + stem + skirt + Wilson dome.
    let top_y = (origin.y + cap_height + torus_minor_r + 130.0 * yield_scale)
        .max(origin.y + wilson_radius * 1.08);
    let mid_y = 0.5 * (origin.y + top_y);
    let bounds_center = Vec3::new(
        origin.x + wind_lean.x * 0.5,
        mid_y,
        origin.z + wind_lean.z * 0.5,
    );
    let horiz_r = (torus_major_r + torus_minor_r + 140.0 * yield_scale)
        .max(skirt_radius + 110.0 * yield_scale)
        .max(if wilson_strength > 0.002 {
            wilson_radius * 1.06
        } else {
            0.0
        })
        .max(fireball_radius + 80.0 * yield_scale);
    let vert_half = (top_y - mid_y).max(1.0);
    let bounds_radius = (horiz_r * horiz_r + vert_half * vert_half).sqrt() + 40.0 * yield_scale;

    let seed_phase = ((seed.wrapping_mul(2654435761) >> 16) as f32) * (std::f32::consts::TAU / 65536.0);

    NuclearStageParams {
        origin,
        age: t,
        yield_scale,
        cap_center,
        cap_height,
        cap_radius,
        torus_major_r,
        torus_minor_r,
        grow,
        crown_rollout,
        fade,
        seed_phase,
        fireball_height,
        fireball_radius,
        fireball_heat,
        ember_heat,
        wilson_radius,
        wilson_strength,
        collar_height,
        collar_strength,
        stem_base_radius,
        stem_waist_radius,
        skirt_radius,
        skirt_height,
        bounds_center,
        bounds_radius,
    }
}

/// Safe homogeneous unprojection matching `nuclear_volume.wgsl::unproject_point`.
#[inline]
pub fn unproject_reverse_z_point(world_from_clip: Mat4, ndc: Vec2, z: f32) -> Vec3 {
    let h = world_from_clip * Vec4::new(ndc.x, ndc.y, z, 1.0);
    let w = if h.w >= 0.0 {
        h.w.max(1e-30)
    } else {
        h.w.min(-1e-30)
    };
    h.truncate() / w
}

/// CPU helper matching `nuclear_volume.wgsl`'s reverse-Z perspective & orthographic ray setup
/// reconstructed from `z = 1.0` and `z = 0.5` at full `f32` precision.
pub fn reconstruct_ray_reverse_z(world_from_clip: Mat4, uv: Vec2) -> (Vec3, Vec3) {
    let ndc = Vec2::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let ro = unproject_reverse_z_point(world_from_clip, ndc, 1.0);
    let mid_p = unproject_reverse_z_point(world_from_clip, ndc, 0.5);
    let rd = (mid_p - ro).normalize_or(Vec3::NEG_Z);
    (ro, rd)
}

/// Sorts active nuclear clouds near-to-far for front-to-back transmittance compositing,
/// using planar view depth `dot(bounds_center - cam_pos, cam_fwd)` for orthographic cameras
/// and Euclidean squared distance for perspective cameras.
pub fn sort_nuclear_clouds_for_view(
    clouds: &mut [NuclearStageParams],
    cam_pos: Vec3,
    cam_fwd: Vec3,
    is_ortho: bool,
) {
    clouds.sort_by(|a, b| {
        if is_ortho {
            (a.bounds_center - cam_pos)
                .dot(cam_fwd)
                .total_cmp(&(b.bounds_center - cam_pos).dot(cam_fwd))
        } else {
            a.bounds_center
                .distance_squared(cam_pos)
                .total_cmp(&b.bounds_center.distance_squared(cam_pos))
        }
    });
}

#[derive(Clone, Copy, Default, ShaderType)]
struct NuclearCloudGpu {
    origin_age: Vec4,
    cap_center_scale: Vec4,
    cap_dims: Vec4,
    stage: Vec4,
    fireball: Vec4,
    wilson: Vec4,
    stem_skirt: Vec4,
    bounds: Vec4,
}

impl From<NuclearStageParams> for NuclearCloudGpu {
    fn from(s: NuclearStageParams) -> Self {
        Self {
            origin_age: s.origin.extend(s.age),
            cap_center_scale: s.cap_center.extend(s.yield_scale),
            cap_dims: Vec4::new(s.cap_height, s.cap_radius, s.torus_major_r, s.torus_minor_r),
            stage: Vec4::new(s.grow, s.crown_rollout, s.fade, s.seed_phase),
            fireball: Vec4::new(
                s.fireball_height,
                s.fireball_radius,
                s.fireball_heat,
                s.ember_heat,
            ),
            wilson: Vec4::new(
                s.wilson_radius,
                s.wilson_strength,
                s.collar_height,
                s.collar_strength,
            ),
            stem_skirt: Vec4::new(
                s.stem_base_radius,
                s.stem_waist_radius,
                s.skirt_radius,
                s.skirt_height,
            ),
            bounds: s.bounds_center.extend(s.bounds_radius),
        }
    }
}

#[derive(Clone, Copy, Default, ShaderType)]
struct NuclearUniform {
    world_from_clip: Mat4,
    camera_pos_ortho: Vec4,
    camera_fwd_time: Vec4,
    sun_dir_intensity: Vec4,
    key_rgb: Vec4,
    sky_up: Vec4,
    sky_down: Vec4,
    section: Vec4,
    counts: UVec4,
    clouds: [NuclearCloudGpu; MAX_NUCLEAR_CLOUDS],
}

struct NuclearSpecializer;

#[derive(Clone, Copy, PartialEq, Eq, Hash, SpecializerKey)]
struct NuclearPipelineKey {
    format: TextureFormat,
}

impl Specializer<RenderPipeline> for NuclearSpecializer {
    type Key = NuclearPipelineKey;

    fn specialize(
        &self,
        key: NuclearPipelineKey,
        d: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<NuclearPipelineKey>, BevyError> {
        d.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.format,
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}

#[derive(Resource)]
struct NuclearShader(Handle<Shader>);

#[derive(Component, Clone, Copy)]
struct NuclearViewDraw {
    pipeline: CachedRenderPipelineId,
    uniform_offset: u32,
    active_count: u32,
    viewport: Option<[f32; 6]>,
}

#[derive(Resource)]
struct NuclearVolumetricPipeline {
    layout: BindGroupLayoutDescriptor,
    variants: Variants<RenderPipeline, NuclearSpecializer>,
    uniforms: DynamicUniformBuffer<NuclearUniform>,
    cached_groups: std::sync::Mutex<HashMap<Entity, (BufferId, TextureViewId, BindGroup)>>,
    _fallback_depth_tex: Texture,
    fallback_depth_view: TextureView,
}

/// Bind group layout for `nuclear_volume.wgsl` (0 SSBOs <= 8, 1 depth texture <= 16).
pub fn nuclear_volume_bind_group_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "nuclear volumetric mushroom",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, uniform_buffer::<NuclearUniform>(true)),
                (1, texture_depth_2d()),
            ),
        ),
    )
}

/// Self-contained plugin registering the GPU raymarched nuclear mushroom & Wilson dome pass.
pub struct NuclearVolumetricPlugin;

impl Plugin for NuclearVolumetricPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NuclearVolumetricState>()
            .add_plugins(ExtractResourcePlugin::<NuclearVolumetricState>::default());
        if !app.is_plugin_added::<ExtractComponentPlugin<GasCamera>>() {
            app.add_plugins(ExtractComponentPlugin::<GasCamera>::default());
        }

        let Some(mut shaders) = app.world_mut().get_resource_mut::<Assets<Shader>>() else {
            return;
        };
        let shader = shaders.add(Shader::from_wgsl(
            include_str!("nuclear_volume.wgsl"),
            "render/src/nuclear_volume.wgsl",
        ));

        let Some(r) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        r.insert_resource(NuclearShader(shader))
            .add_systems(RenderStartup, init_nuclear_volume)
            .add_systems(
                Render,
                prepare_nuclear_volume.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                draw_nuclear_volume
                    .in_set(NuclearVolumetricSystems::Render)
                    .after(GasSystems::Composite)
                    .before(Core3dSystems::EarlyPostProcess)
                    .before(bloom)
                    .before(bevy::core_pipeline::tonemapping::tonemapping),
            );
    }
}

fn init_nuclear_volume(
    mut commands: Commands,
    device: Res<RenderDevice>,
    shader: Res<NuclearShader>,
    fullscreen: Res<FullscreenShader>,
) {
    let layout = nuclear_volume_bind_group_layout();
    let desc = RenderPipelineDescriptor {
        label: Some("nuclear volumetric mushroom and wilson dome".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            entry_point: Some("fs_nuclear".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        depth_stencil: None,
        ..default()
    };

    let fallback_depth_tex = device.create_texture(&TextureDescriptor {
        label: Some("nuclear volumetric fallback depth"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let fallback_depth_view = fallback_depth_tex.create_view(&TextureViewDescriptor::default());

    commands.insert_resource(NuclearVolumetricPipeline {
        layout,
        variants: Variants::new(NuclearSpecializer, desc),
        uniforms: DynamicUniformBuffer::default(),
        cached_groups: std::sync::Mutex::new(HashMap::new()),
        _fallback_depth_tex: fallback_depth_tex,
        fallback_depth_view,
    });
}

#[allow(clippy::too_many_arguments)]
fn prepare_nuclear_volume(
    mut commands: Commands,
    mut pipeline: ResMut<NuclearVolumetricPipeline>,
    state: Res<NuclearVolumetricState>,
    gas: Option<Res<GasInput>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    views: Query<
        (
            Entity,
            &ExtractedView,
            Option<&ExtractedCamera>,
            Option<&bevy::render::camera::TemporalJitter>,
            Option<&ViewPrepassTextures>,
        ),
        With<GasCamera>,
    >,
) -> Result<(), BevyError> {
    pipeline.uniforms.clear();

    let active_entities: HashSet<Entity> = views.iter().map(|(e, ..)| e).collect();
    {
        let mut guard = pipeline
            .cached_groups
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|e, _| active_entities.contains(e));
    }

    let gas_params = gas.as_ref().map(|g| &g.params);
    let sun_vec = gas_params.map_or(Vec4::new(-0.55, 0.6, -0.55, 1.5), |p| p.sun);
    let sun_dir = sun_vec.truncate().normalize_or(Vec3::Y);
    let key_rgb = gas_params.map_or(Vec4::new(1.0, 0.89, 0.74, 1.0), |p| p.key_rgb);
    let sky_raw = gas_params.map_or(Vec4::new(0.28, 0.38, 0.50, 1.0), |p| p.sky);
    let sky_up = (sky_raw.truncate() * 0.85).extend(1.0);
    let sky_down = (sky_raw.truncate() * Vec3::new(0.50, 0.32, 0.18)).extend(1.0);
    let section = gas_params.map_or(Vec4::ZERO, |p| p.section);
    let sim_time = gas_params.map_or(0.0, |p| p.world_quality.y);

    for (view_entity, view, camera, jitter, prepass) in &views {
        let sampled = crate::gas::temporal::sampled_projection(view, jitter);
        let world_from_clip = view.world_from_view.to_matrix() * sampled.inverse();
        let is_ortho_bool = view.clip_from_view.w_axis.w.abs() > 0.5;
        let is_ortho = if is_ortho_bool { 1.0 } else { 0.0 };
        let cam_pos = view.world_from_view.translation();
        let cam_fwd = Vec3::from(view.world_from_view.forward());
        let has_depth = u32::from(prepass.and_then(|p| p.depth_view()).is_some());
        let pass_viewport = camera.and_then(|c| c.viewport.as_ref()).and_then(|vp| {
            (vp.physical_size.x > 0 && vp.physical_size.y > 0).then_some([
                vp.physical_position.x as f32,
                vp.physical_position.y as f32,
                vp.physical_size.x as f32,
                vp.physical_size.y as f32,
                vp.depth.start,
                vp.depth.end,
            ])
        });

        // Sort active nuclear clouds near-to-far for front-to-back transmittance accumulation.
        let mut sorted: Vec<NuclearStageParams> = state
            .events
            .iter()
            .filter(|e| e.age.is_finite() && e.age >= 0.0 && e.age < NUCLEAR_LIFE_SECS)
            .take(MAX_NUCLEAR_CLOUDS)
            .map(|e| evaluate_nuclear_stage(e.origin, e.age, e.yield_radius, e.seed))
            .collect();
        sort_nuclear_clouds_for_view(&mut sorted, cam_pos, cam_fwd, is_ortho_bool);

        let active_count = sorted.len() as u32;
        let mut clouds = [NuclearCloudGpu::default(); MAX_NUCLEAR_CLOUDS];
        for (dst, src) in clouds.iter_mut().zip(sorted.into_iter()) {
            *dst = NuclearCloudGpu::from(src);
        }

        let uniform_offset = pipeline.uniforms.push(&NuclearUniform {
            world_from_clip,
            camera_pos_ortho: cam_pos.extend(is_ortho),
            camera_fwd_time: cam_fwd.extend(sim_time),
            sun_dir_intensity: sun_dir.extend(sun_vec.w),
            key_rgb,
            sky_up,
            sky_down,
            section,
            counts: UVec4::new(
                active_count,
                has_depth,
                view.viewport.z.max(1),
                view.viewport.w.max(1),
            ),
            clouds,
        });

        let pipe = pipeline.variants.specialize(
            &cache,
            NuclearPipelineKey {
                format: view.target_format,
            },
        )?;

        commands.entity(view_entity).insert(NuclearViewDraw {
            pipeline: pipe,
            uniform_offset,
            active_count,
            viewport: pass_viewport,
        });
    }

    pipeline.uniforms.write_buffer(&device, &queue);
    Ok(())
}

fn draw_nuclear_volume(
    view: ViewQuery<
        (
            Entity,
            &ViewTarget,
            Option<&ViewPrepassTextures>,
            &NuclearViewDraw,
        ),
        With<GasCamera>,
    >,
    pipeline: Res<NuclearVolumetricPipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (view_entity, target, prepass, draw_info) = view.into_inner();
    if draw_info.active_count == 0 {
        return;
    }
    let (Some(pipe), Some(u_buf), Some(u_binding)) = (
        cache.get_render_pipeline(draw_info.pipeline),
        pipeline.uniforms.buffer(),
        pipeline.uniforms.binding(),
    ) else {
        return;
    };

    let depth_view = prepass
        .and_then(|p| p.depth_view())
        .unwrap_or(&pipeline.fallback_depth_view);

    let group = {
        let mut guard = pipeline
            .cached_groups
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let buf_id = u_buf.id();
        let depth_id = depth_view.id();
        if let Some((_, _, hit)) = guard
            .get(&view_entity)
            .filter(|(b, d, _)| *b == buf_id && *d == depth_id)
        {
            hit.clone()
        } else {
            let bg = ctx.render_device().create_bind_group(
                "nuclear volumetric mushroom",
                &cache.get_bind_group_layout(&pipeline.layout),
                &BindGroupEntries::with_indices(((0, u_binding), (1, depth_view))),
            );
            guard.insert(view_entity, (buf_id, depth_id, bg.clone()));
            bg
        }
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "nuclear-volume");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("nuclear volumetric mushroom"),
                color_attachments: &[Some(target.get_unsampled_color_attachment())],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        if let Some(vp) = draw_info.viewport {
            pass.set_viewport(vp[0], vp[1], vp[2], vp[3], vp[4], vp[5]);
        }
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &group, &[draw_info.uniform_offset]);
        pass.draw(0..3, 0..1);
    }
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn nuclear_stage_curves_cover_fireball_wilson_dome_and_toroidal_cap() {
        // Early detonation (0.05 s): intense fireball flash, Wilson dome just nucleating.
        let s0 = evaluate_nuclear_stage(Vec3::ZERO, 0.05, REFERENCE_YIELD_RADIUS, 7);
        assert!(s0.fireball_heat > 2.0, "early fireball must be intensely incandescent");
        assert!(s0.fireball_radius > 50.0);
        assert_eq!(s0.crown_rollout, 0.0);
        assert_eq!(s0.wilson_strength, 0.0);

        // Supersonic Wilson condensation dome peak (~0.65 s).
        let s_wilson = evaluate_nuclear_stage(Vec3::ZERO, 0.65, REFERENCE_YIELD_RADIUS, 7);
        assert!(
            s_wilson.wilson_strength > 0.95,
            "Wilson condensation dome must peak around 0.65 s, got {}",
            s_wilson.wilson_strength
        );
        assert!(s_wilson.wilson_radius > 500.0);
        assert!(s_wilson.bounds_radius >= s_wilson.wilson_radius);

        // Wilson dome evaporates smoothly by 2.7 s while mid-stem collar peaks.
        let s_evap = evaluate_nuclear_stage(Vec3::ZERO, 2.7, REFERENCE_YIELD_RADIUS, 7);
        assert_eq!(s_evap.wilson_strength, 0.0, "Wilson dome must evaporate cleanly by 2.7 s");
        assert!(s_evap.collar_strength > 0.85, "mid-stem condensation collar must form");

        // Toroidal cap rise, lateral roll-out, and cooling across [1, 3, 6, 12, 24] s.
        let s1 = evaluate_nuclear_stage(Vec3::ZERO, 1.0, REFERENCE_YIELD_RADIUS, 7);
        let s3 = evaluate_nuclear_stage(Vec3::ZERO, 3.0, REFERENCE_YIELD_RADIUS, 7);
        let s6 = evaluate_nuclear_stage(Vec3::ZERO, 6.0, REFERENCE_YIELD_RADIUS, 7);
        let s12 = evaluate_nuclear_stage(Vec3::ZERO, 12.0, REFERENCE_YIELD_RADIUS, 7);
        let s24 = evaluate_nuclear_stage(Vec3::ZERO, 24.0, REFERENCE_YIELD_RADIUS, 7);

        assert!(s1.cap_height < s3.cap_height && s3.cap_height < s6.cap_height && s6.cap_height < s12.cap_height);
        assert!(s1.torus_major_r < s3.torus_major_r && s3.torus_major_r < s6.torus_major_r && s6.torus_major_r < s12.torus_major_r);
        assert_eq!(s6.crown_rollout, 1.0);
        assert_eq!(s12.fireball_heat, 0.0, "fireball must cool out by 12 s");
        assert_eq!(s12.ember_heat, 0.0, "internal ember glow must cool by 12 s");
        assert!(s24.fade < 0.2 && s24.fade > 0.0);

        // Expiry at NUCLEAR_LIFE_SECS.
        let s_end = evaluate_nuclear_stage(Vec3::ZERO, NUCLEAR_LIFE_SECS, REFERENCE_YIELD_RADIUS, 7);
        assert_eq!(s_end.fade, 0.0);
        assert_eq!(s_end.bounds_radius, 0.0);
    }

    #[test]
    fn reverse_z_ray_reconstruction_handles_both_perspective_and_orthographic_cameras() {
        let eye = Vec3::new(0.0, 200.0, 600.0);
        let target = Vec3::new(0.0, 0.0, 0.0);
        let view_from_world = Mat4::look_at_rh(eye, target, Vec3::Y);
        let expected_fwd = (target - eye).normalize();

        // 1. Perspective infinite reverse-Z (Bevy default PerspectiveProjection).
        let proj_persp = Mat4::perspective_infinite_reverse_rh(0.8, 16.0 / 9.0, 1.0);
        let world_from_clip_p = (proj_persp * view_from_world).inverse();
        let (ro_p, rd_p) = reconstruct_ray_reverse_z(world_from_clip_p, Vec2::splat(0.5));
        assert!(
            (rd_p - expected_fwd).length() < 1e-4,
            "perspective center ray mismatch: got {rd_p:?} vs {expected_fwd:?}"
        );
        assert!((ro_p - (eye + expected_fwd * 1.0)).length() < 1e-2);

        // 2. Orthographic reverse-Z (Bevy OrthographicProjection: near -> z=1, far -> z=0).
        // `Mat4::orthographic_rh(l, r, b, t, near, far)` maps near->0, far->1, so swapping
        // `(far, near)` maps near->1, far->0 (exact Bevy reverse-Z ortho).
        let proj_ortho = Mat4::orthographic_rh(-400.0, 400.0, -225.0, 225.0, 4000.0, 1.0);
        let world_from_clip_o = (proj_ortho * view_from_world).inverse();
        let (ro_c, rd_c) = reconstruct_ray_reverse_z(world_from_clip_o, Vec2::splat(0.5));
        let (ro_corner, rd_corner) = reconstruct_ray_reverse_z(world_from_clip_o, Vec2::new(0.25, 0.25));
        assert!(
            (rd_c - expected_fwd).length() < 1e-4,
            "ortho center ray mismatch: got {rd_c:?} vs {expected_fwd:?}"
        );
        assert!(
            (rd_corner - expected_fwd).length() < 1e-4,
            "ortho off-center rays must stay parallel: got {rd_corner:?} vs {expected_fwd:?}"
        );
        assert!(
            ro_corner.distance(ro_c) > 100.0,
            "ortho off-center origin must shift laterally across the near plane"
        );

        // 3. Distant 20 km ridge occlusion with near = 0.15 (d = 7.5e-6 < old 1e-5 cutoff)
        //    and near = 10.0 (w = d / near < old 1e-6 clamp trap).
        for &(near, ridge_dist) in &[(0.15f32, 20_000.0f32), (10.0, 20_000.0), (10.0, 100_000.0)] {
            let proj = Mat4::perspective_infinite_reverse_rh(0.8, 16.0 / 9.0, near);
            let clip_from_world = proj * view_from_world;
            let world_from_clip = clip_from_world.inverse();
            let (ro, rd) = reconstruct_ray_reverse_z(world_from_clip, Vec2::splat(0.5));
            assert!(
                (rd - expected_fwd).length() < 1e-4,
                "ray dir mismatch for near={near}: {rd:?} vs {expected_fwd:?}"
            );
            let ridge_world = eye + expected_fwd * ridge_dist;
            let ridge_clip = clip_from_world * ridge_world.extend(1.0);
            let d = ridge_clip.z / ridge_clip.w;
            assert!(d > 0.0, "reverse-Z depth must stay strictly positive at {ridge_dist}");
            let unproj = unproject_reverse_z_point(world_from_clip, Vec2::ZERO, d);
            let scene_dist = (unproj - ro).dot(rd);
            let expected_dist = ridge_dist - near;
            assert!(
                (scene_dist - expected_dist).abs() / expected_dist < 1e-3,
                "distant occlusion mismatch (near={near}, dist={ridge_dist}): got {scene_dist} vs {expected_dist}"
            );
        }
    }

    #[test]
    fn ortho_multi_cloud_sort_uses_planar_view_depth_not_euclidean_distance() {
        let cam_pos = Vec3::new(0.0, 0.0, 0.0);
        let cam_fwd = Vec3::NEG_Z;
        // Cloud A is closer along cam_fwd (-Z = -500) but far laterally (X = 1200) -> dist^2 = 1.69e6.
        // Cloud B is farther along cam_fwd (-Z = -700) and centered (X = 0) -> dist^2 = 0.49e6.
        let mut c_a = evaluate_nuclear_stage(Vec3::new(1200.0, 0.0, -500.0), 4.0, REFERENCE_YIELD_RADIUS, 1);
        let mut c_b = evaluate_nuclear_stage(Vec3::new(0.0, 0.0, -700.0), 4.0, REFERENCE_YIELD_RADIUS, 2);
        c_a.bounds_center = Vec3::new(1200.0, 0.0, -500.0);
        c_b.bounds_center = Vec3::new(0.0, 0.0, -700.0);

        let mut ortho_clouds = [c_b, c_a];
        sort_nuclear_clouds_for_view(&mut ortho_clouds, cam_pos, cam_fwd, true);
        assert_eq!(
            ortho_clouds[0].bounds_center.z, -500.0,
            "ortho sort must order by dot(bounds_center - cam_pos, cam_fwd)"
        );

        let mut persp_clouds = [c_a, c_b];
        sort_nuclear_clouds_for_view(&mut persp_clouds, cam_pos, cam_fwd, false);
        assert_eq!(
            persp_clouds[0].bounds_center.z, -700.0,
            "perspective sort must order by Euclidean distance to camera"
        );
    }

    #[test]
    fn nuclear_uniform_layout_and_bind_group_budget() {
        assert_eq!(NuclearCloudGpu::min_size().get(), 128);
        assert_eq!(NuclearUniform::min_size().get() % 16, 0);
        let layout = nuclear_volume_bind_group_layout();
        let tex = layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        let ssbo = layout
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.ty,
                    BindingType::Buffer {
                        ty: BufferBindingType::Storage { .. },
                        ..
                    }
                )
            })
            .count();
        assert_eq!(tex, 1);
        assert_eq!(ssbo, 0);
        assert!(tex <= 16 && ssbo <= 8);
    }

    #[test]
    fn nuclear_volume_wgsl_is_self_contained_and_validates_in_naga() {
        let src = include_str!("nuclear_volume.wgsl");
        for banned in ["#import", "#ifdef", "#ifndef", "#{", "i64", "%", "normalize("] {
            assert!(
                !src.contains(banned),
                "nuclear_volume.wgsl contains banned construct: {banned}"
            );
        }
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7421_0001_u128),
        };
        let mut shader = Shader::from_wgsl(src, "nuclear_volume.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|err| panic!("nuclear_volume.wgsl failed naga validation: {err:?}"));
    }
}
