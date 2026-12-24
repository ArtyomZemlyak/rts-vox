//! Write a depth-only strip of live, supported relief into each relevant
//! sun cascade. Never touch the terrain colour pass, which already traces
//! the voxel field and reads its own horizon visibility.
use super::{GasCamera, GasInput, GasParams, Pipeline};
use bevy::{
    pbr::{
        ExtractedDirectionalLight, GpuLights, LightEntity, LightMeta, ShadowView,
        ViewLightEntities, ViewLightsUniformOffset,
    },
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, ViewQuery},
    },
    shader::Shader,
};

pub(super) struct TerrainCast {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
}

impl TerrainCast {
    pub(super) fn new(cache: &PipelineCache, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "ridge caster",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::VERTEX,
                (
                    (3, uniform_buffer::<GasParams>(false)),
                    (5, storage_buffer_read_only::<Vec<u32>>(false)),
                    (11, uniform_buffer::<GpuLights>(true)),
                    (
                        34,
                        texture_2d_array(TextureSampleType::Float { filterable: false }),
                    ),
                ),
            ),
        );
        let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some("ridge caster".into()),
            layout: vec![layout.clone()],
            vertex: VertexState {
                shader,
                entry_point: Some("terrain_cast".into()),
                buffers: vec![],
                ..default()
            },
            fragment: None,
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleStrip,
                cull_mode: None,
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::GreaterEqual),
                stencil: default(),
                bias: default(),
            }),
            ..default()
        });
        Self { layout, pipeline }
    }
}

// Intersect the light-space square with the bottom and top of the world.
// A tall caster can be well outside the view frustum, even upstream of
// the cascade's near plane. The union of these two projections bounds it.
fn footprint(
    clip_from_world: Mat4,
    sun: Vec3,
    size: [u32; 2],
    dim: [u32; 2],
    ceiling: f32,
) -> Option<(UVec2, UVec2)> {
    let count = UVec2::from_array(dim);
    if count.min_element() < 2
        || count.max_element() > 65535
        || size.contains(&0)
        || !sun.is_finite()
        || sun.y < 0.08
        || !ceiling.is_finite()
        || ceiling <= 0.
        || !clip_from_world.is_finite()
        || clip_from_world.determinant().abs() < f32::MIN_POSITIVE
    {
        return None;
    }
    let from_clip = clip_from_world.inverse();
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = -lo;
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            let at = from_clip.project_point3(Vec3::new(x, y, 0.5));
            for h in [0., ceiling] {
                let p = at.xz() + sun.xz() * ((h - at.y) / sun.y);
                if !p.is_finite() {
                    return None;
                }
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    let last = count.as_vec2() - 1.;
    let density = count.as_vec2() / UVec2::from_array(size).as_vec2();
    let a = (lo * density - 1.5)
        .floor()
        .clamp(Vec2::ZERO, last)
        .as_uvec2();
    let b = (hi * density + 0.5)
        .ceil()
        .clamp(Vec2::ZERO, last)
        .as_uvec2();
    (a.cmplt(b).all()).then_some((a, b))
}

// Attach to Bevy's matched light views, never guess array-layer addresses.
// A missing coverage grid or a view without this sun has no extra pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn project(
    view: ViewQuery<(Entity, &ViewLightEntities, &ViewLightsUniformOffset), With<GasCamera>>,
    shadow_views: Query<(&ShadowView, &LightEntity)>,
    directions: Query<&ExtractedDirectionalLight>,
    input: Res<GasInput>,
    pipeline: Res<Pipeline>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    mut ctx: RenderContext,
) {
    let (camera, indices, offset) = view.into_inner();
    let p = &input.params;
    if !input.terrain_valid
        || p.world_quality.z <= 0.5
        || p.survey_grid.x <= 0.
        || p.distant.w <= 0.
        || p.distant.z < 1.
        || p.distant.x < 1.
        || p.distant.y < 1.
        || !pipeline.bricks.is_ready()
    {
        return;
    }
    let cast = &pipeline.terrain_cast;
    let (Some(survey), Some(shader), Some(gas), Some(suns)) = (
        input.ground_survey.as_ref(),
        cache.get_render_pipeline(cast.pipeline),
        pipeline.uniform.binding(),
        lights.view_gpu_lights.binding(),
    ) else {
        return;
    };
    let sun = p.sun.truncate().normalize_or_zero();
    let binding = ctx.render_device().create_bind_group(
        "terrain casting onto meshes",
        &cache.get_bind_group_layout(&cast.layout),
        &BindGroupEntries::with_indices((
            (3, gas),
            (5, pipeline.terrain.as_entire_binding()),
            (11, suns),
            (34, &pipeline.range_ground),
        )),
    );
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "terrain-sun");
    for &index in &indices.lights {
        let Ok((
            sv,
            LightEntity::Directional {
                light_entity,
                cascade_index,
            },
        )) = shadow_views.get(index)
        else {
            continue;
        };
        let Ok(light) = directions.get(*light_entity) else {
            continue;
        };
        if *cascade_index >= bevy::pbr::MAX_CASCADES_PER_LIGHT
            || !light.shadow_maps_enabled
            || Vec3::from(light.transform.back()).dot(sun) < 0.999
        {
            continue;
        }
        let Some(cascade) = light
            .cascades
            .get(&camera)
            .and_then(|list| list.get(*cascade_index))
        else {
            continue;
        };
        let Some((a, b)) = footprint(
            cascade.clip_from_world,
            sun,
            survey.size,
            survey.grid(),
            p.distant_bounds.y,
        ) else {
            continue;
        };
        let layer = (*cascade_index as u32) << 16;
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("terrain casting onto meshes"),
                color_attachments: &[],
                depth_stencil_attachment: Some(sv.depth_attachment.get_attachment(StoreOp::Store)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(shader);
        pass.set_bind_group(0, &binding, &[offset.offset]);
        pass.draw(2 * a.x..2 * (b.x + 1), layer + a.y..layer + b.y);
    }
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_strips_cover_all_casters_including_upstream_faces() {
        // Thin near plane. The high corner projects into it, even when
        // the caster is entirely outside the camera-view depth interval.
        for sun in [
            Vec3::new(-0.88, 0.44, 0.3).normalize(),
            Vec3::new(0.7, 0.22, -0.75).normalize(),
        ] {
            let target = Vec3::new(491., 152., 620.);
            let xf = Mat4::orthographic_rh(-44., 44., -70., 70., 0., 12.)
                * Mat4::look_to_rh(target + sun * 6., -sun, Vec3::Y);
            let (lo, hi) = footprint(xf, sun, [1024, 1280], [64, 80], 374.).unwrap();
            let mut outside = 0;
            for x in 0..64 {
                for z in 0..80 {
                    for y in [0., 100., 152., 220., 374.] {
                        let p = Vec3::new((x * 16 + 8) as f32, y, (z * 16 + 8) as f32);
                        let q = xf.project_point3(p);
                        if q.xy().abs().max_element() > 1. {
                            continue;
                        }
                        let cell = UVec2::new(x, z);
                        assert!(cell.cmpge(lo).all() && cell.cmple(hi).all());
                        outside += usize::from(q.z > 1.);
                    }
                }
            }
            assert!(outside > 0);
            assert!(lo.cmplt(hi).all() && hi.cmplt(UVec2::new(64, 80)).all());
        }
    }

    #[test]
    fn no_strips_on_empty_or_invalid_views() {
        let sun = Vec3::new(0., 0.4, 1.).normalize();
        for m in [
            Mat4::ZERO,
            Mat4::from_translation(Vec3::new(18200., 0., 0.)),
        ] {
            assert!(footprint(m, sun, [10000; 2], [625; 2], 1024.).is_none());
        }
        assert!(footprint(Mat4::IDENTITY, sun, [10000; 2], [1, 1], 1024.).is_none());
        assert!(footprint(Mat4::IDENTITY, Vec3::X, [10000; 2], [625; 2], 1024.).is_none());
    }
}
