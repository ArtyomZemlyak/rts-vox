//! Write a depth-only strip of live, supported relief into each relevant
//! sun cascade. Never touch the terrain colour pass, which already traces
//! the voxel field and reads its own horizon visibility.
//!
//! Uses conservative 2x2-min column heights from the 6-level `distant_mip`
//! pyramid (with `far_words` 2x2-min fallback) plus a bounded slope-scaled
//! `-sun_dir` depth bias so coarse survey triangles straddling 2–4 m concave
//! craters never lift phantom self-shadows above the true crater floor, while
//! centrally symmetric opposite-ring convexity detection restores center
//! 2x2-column support and damps `chord_t` on steep alpine crests and narrow
//! `< 2.7 m` ridge fins.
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
                    (41, storage_buffer_read_only::<Vec<u32>>(false)),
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

#[inline]
fn params_ready(
    terrain_valid: bool,
    p: &GasParams,
    bricks_ready: bool,
    distant_mip_ready: bool,
) -> bool {
    terrain_valid
        && p.world_quality.z > 0.5
        && p.survey_grid.x > 0.
        && p.distant.w >= 0.5
        && p.distant.z >= 1.
        && p.distant.x >= 1.
        && p.distant.y >= 1.
        && bricks_ready
        && distant_mip_ready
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
    if !params_ready(
        input.terrain_valid,
        p,
        pipeline.bricks.is_ready(),
        pipeline.distant_mip.is_ready(),
    ) {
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
            (41, pipeline.distant_mip.buffer.as_entire_binding()),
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
    use crate::gas::{distant, distant_mip};
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn naga_validates_conservative_terrain_cast_shader() {
        let raw_cast = include_str!("../terrain_cast.wgsl");
        assert!(
            raw_cast.contains("$DIRECTIONALu"),
            "terrain_cast.wgsl must retain $DIRECTIONALu placeholder for shadows::source"
        );
        assert!(
            raw_cast.contains("p.distant.w>=0.5 && arrayLength(&distant_mip)>=total"),
            "terrain_cast.wgsl must guard distant_mip reads on p.distant.w >= 0.5"
        );
        assert!(
            raw_cast.contains("body!=4u && body!=5u && cap!=4u && cap!=5u"),
            "terrain_cast.wgsl cast_column_support must advance across contiguous non-tree strata"
        );
        let common = concat!(
            include_str!("../terrain_common.wgsl"),
            "\n",
            include_str!("../terrain_surface.wgsl")
        );
        let shadow = super::super::shadows::source(include_str!("../mesh_shadows.wgsl"));
        let cast_src = super::super::shadows::source(raw_cast);
        assert!(!cast_src.contains('$') && !cast_src.contains('%'));
        assert!(!cast_src.lines().any(|line| line.trim_start().starts_with('#')));
        let full = format!("{common}\n{shadow}\n{cast_src}");
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_ca57),
        };
        let mut shader = Shader::from_wgsl(full, "terrain_cast_conservative.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("terrain_cast failed Naga validation: {e:?}"));
    }

    #[test]
    fn distant_w_readiness_threshold_matches_distant_mip_and_live_wgsl_file() {
        let mut p = GasParams::default();
        p.world_quality.z = 1.0;
        p.survey_grid.x = 1.0 / 1024.0;
        p.distant = Vec4::new(256.0, 256.0, 4.0, 0.0);

        for disabled_w in [-1.0, 0.0, 0.01, 0.25, 0.499] {
            p.distant.w = disabled_w;
            assert!(
                !params_ready(true, &p, true, true),
                "terrain_cast::project must reject p.distant.w={disabled_w} (< 0.5) matching DistantMip::prepare"
            );
        }
        for active_w in [0.5, 0.75, 1.0] {
            p.distant.w = active_w;
            assert!(
                params_ready(true, &p, true, true),
                "terrain_cast::project must accept p.distant.w={active_w} (>= 0.5)"
            );
        }
        p.distant.w = 1.0;
        assert!(!params_ready(false, &p, true, true));
        assert!(!params_ready(true, &p, false, true));
        assert!(!params_ready(true, &p, true, false));
    }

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

    /// Exact CPU mirror of `terrain_cast` vertex evaluation + triangle-strip caster intersection
    /// along the directional sun ray (`ro + t * sun_dir`).
    fn ray_hits_triangle(ro: Vec3, rd: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
        let e1 = b - a;
        let e2 = c - a;
        let h = rd.cross(e2);
        let det = e1.dot(h);
        if det.abs() < 1e-7 {
            return None;
        }
        let inv_det = 1.0 / det;
        let s = ro - a;
        let u = inv_det * s.dot(h);
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(e1);
        let v = inv_det * rd.dot(q);
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = inv_det * e2.dot(q);
        (t > 0.01).then_some(t)
    }

    fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn opp_drop(center: u32, a: u32, b: u32) -> u32 {
        if center > a && center > b {
            (center - a).min(center - b)
        } else {
            0
        }
    }

    /// Exact CPU mirror of `terrain_cast.wgsl` (`cast_column_support` + `cast_mip_ring` +
    /// `cast_conservative_relief` + `terrain_cast`).
    #[allow(clippy::too_many_arguments)]
    fn eval_cast_vertex(
        ij: [u32; 2],
        survey_step: Vec2,
        surface: f32,
        terrain: &[u32],
        cols: [u32; 2],
        wide: bool,
        edge: f32,
        distant_w: f32,
        mip_layout: &distant_mip::PyramidLayout,
        mip: &[u32],
        sun_dir: Vec3,
    ) -> Vec3 {
        let xz = (Vec2::new(ij[0] as f32, ij[1] as f32) + Vec2::splat(0.5)) * survey_step;
        let step_s = survey_step.x.max(survey_step.y);
        let has_mip = distant_w >= 0.5 && mip.len() >= mip_layout.total_words && mip_layout.total_words > 0;
        let cols_i = IVec2::new(cols[0] as i32, cols[1] as i32);
        let col_support = |x: i32, z: i32| -> u32 {
            distant_mip::column_bounds(terrain, cols, wide, 0, x as u32, z as u32).0
        };

        let eval_mip_ring = |base: usize, dims: [u32; 2], c0: IVec2, c1: IVec2, raw_core: u32| -> Vec3 {
            let max_c = IVec2::new(dims[0] as i32 - 1, dims[1] as i32 - 1);
            let load = |x: i32, z: i32| -> u32 {
                mip[base + (x as u32 + dims[0] * z as u32) as usize] & 0xffff
            };
            let h00 = load(c0.x, c0.y);
            let h10 = load(c1.x, c0.y);
            let h01 = load(c0.x, c1.y);
            let h11 = load(c1.x, c1.y);
            let h_min = h00.min(h10).min(h01.min(h11));
            let h_max = h00.max(h10).max(h01.max(h11));
            let h_core = raw_core.max(h_min);
            let xm = (c0.x - 1).max(0);
            let xp = (c1.x + 1).min(max_c.x);
            let zm = (c0.y - 1).max(0);
            let zp = (c1.y + 1).min(max_c.y);
            let rx0 = load(xm, c0.y);
            let rx1 = load(xm, c1.y);
            let rx2 = load(xp, c0.y);
            let rx3 = load(xp, c1.y);
            let rz0 = load(c0.x, zm);
            let rz1 = load(c1.x, zm);
            let rz2 = load(c0.x, zp);
            let rz3 = load(c1.x, zp);
            let neighbors = [rx0, rx1, rx2, rx3, rz0, rz1, rz2, rz3];
            let ring_min = neighbors.into_iter().fold(h_min, u32::min);
            let ring_max = neighbors.into_iter().fold(h_max.max(h_core), u32::max);

            let mut drop_max = 0u32;
            let has_x1 = c0.x >= 1 && c1.x < max_c.x;
            let has_z1 = c0.y >= 1 && c1.y < max_c.y;
            if has_x1 {
                drop_max = drop_max.max(opp_drop(h_core, rx0, rx3));
                drop_max = drop_max.max(opp_drop(h_core, rx1, rx2));
            }
            if has_z1 {
                drop_max = drop_max.max(opp_drop(h_core, rz0, rz3));
                drop_max = drop_max.max(opp_drop(h_core, rz1, rz2));
            }
            if has_x1 && has_z1 {
                drop_max = drop_max.max(opp_drop(h_core, load(xm, zm), load(xp, zp)));
                drop_max = drop_max.max(opp_drop(h_core, load(xm, zp), load(xp, zm)));
            }
            let has_x2 = c0.x >= 2 && c1.x + 2 <= max_c.x;
            let has_z2 = c0.y >= 2 && c1.y + 2 <= max_c.y;
            if has_x2 {
                let xm2 = c0.x - 2;
                let xp2 = c1.x + 2;
                drop_max = drop_max.max(opp_drop(h_core, load(xm2, c0.y), load(xp2, c1.y)));
                drop_max = drop_max.max(opp_drop(h_core, load(xm2, c1.y), load(xp2, c0.y)));
            }
            if has_z2 {
                let zm2 = c0.y - 2;
                let zp2 = c1.y + 2;
                drop_max = drop_max.max(opp_drop(h_core, load(c0.x, zm2), load(c1.x, zp2)));
                drop_max = drop_max.max(opp_drop(h_core, load(c1.x, zm2), load(c0.x, zp2)));
            }
            if has_x2 && has_z2 {
                let xm2 = c0.x - 2;
                let xp2 = c1.x + 2;
                let zm2 = c0.y - 2;
                let zp2 = c1.y + 2;
                drop_max = drop_max.max(opp_drop(h_core, load(xm2, zm2), load(xp2, zp2)));
                drop_max = drop_max.max(opp_drop(h_core, load(xm2, zp2), load(xp2, zm2)));
            }
            let crest = smoothstep(0.5 * edge, 1.5 * edge, drop_max as f32);
            let h_eff = (h_min as f32) + ((h_core as f32) - (h_min as f32)) * crest;
            Vec3::new(h_eff, (ring_max.saturating_sub(ring_min)) as f32, crest)
        };

        let d0 = mip_layout.dims[0];
        let d1 = mip_layout.dims[1];
        let relief = if has_mip && step_s > 2.5 * (2.0 * edge) && d1[0] >= 1 && d1[1] >= 1 {
            let max_d1 = IVec2::new(d1[0] as i32 - 1, d1[1] as i32 - 1);
            let coord = xz / (4.0 * edge) - Vec2::splat(0.5);
            let c0 = IVec2::new(coord.x.floor() as i32, coord.y.floor() as i32).clamp(IVec2::ZERO, max_d1);
            let c1 = (c0 + IVec2::ONE).clamp(IVec2::ZERO, max_d1);
            let max_d0 = IVec2::new(d0[0] as i32 - 1, d0[1] as i32 - 1);
            let q0 = (c0 + c1).clamp(IVec2::ZERO, max_d0);
            let q1 = (c0 + c1 + IVec2::ONE).clamp(IVec2::ZERO, max_d0);
            let load_l0 = |x: i32, z: i32| -> u32 {
                mip[(x as u32 + d0[0] * z as u32) as usize] & 0xffff
            };
            let raw_core = load_l0(q0.x, q0.y)
                .min(load_l0(q1.x, q0.y))
                .min(load_l0(q0.x, q1.y).min(load_l0(q1.x, q1.y)));
            eval_mip_ring(mip_layout.offsets[1] as usize, d1, c0, c1, raw_core)
        } else if has_mip && step_s > 1.25 * edge && d0[0] >= 1 && d0[1] >= 1 {
            let max_d0 = IVec2::new(d0[0] as i32 - 1, d0[1] as i32 - 1);
            let coord = xz / (2.0 * edge) - Vec2::splat(0.5);
            let c0 = IVec2::new(coord.x.floor() as i32, coord.y.floor() as i32).clamp(IVec2::ZERO, max_d0);
            let c1 = (c0 + IVec2::ONE).clamp(IVec2::ZERO, max_d0);
            let max_col = cols_i - IVec2::ONE;
            let q0 = (c0 + c1).clamp(IVec2::ZERO, max_col);
            let q1 = (c0 + c1 + IVec2::ONE).clamp(IVec2::ZERO, max_col);
            let raw_core = col_support(q0.x, q0.y)
                .min(col_support(q1.x, q0.y))
                .min(col_support(q0.x, q1.y).min(col_support(q1.x, q1.y)));
            eval_mip_ring(0, d0, c0, c1, raw_core)
        } else {
            let max_c = cols_i - IVec2::ONE;
            let coord = xz / edge - Vec2::splat(0.5);
            let c0 = IVec2::new(coord.x.floor() as i32, coord.y.floor() as i32).clamp(IVec2::ZERO, max_c);
            let c1 = (c0 + IVec2::ONE).clamp(IVec2::ZERO, max_c);
            let h00 = col_support(c0.x, c0.y);
            let h10 = col_support(c1.x, c0.y);
            let h01 = col_support(c0.x, c1.y);
            let h11 = col_support(c1.x, c1.y);
            let h_min = h00.min(h10).min(h01.min(h11));
            let h_max = h00.max(h10).max(h01.max(h11));
            let xm = (c0.x - 1).max(0);
            let xp = (c1.x + 1).min(max_c.x);
            let zm = (c0.y - 1).max(0);
            let zp = (c1.y + 1).min(max_c.y);
            let neighbors = [
                col_support(xm, c0.y),
                col_support(xm, c1.y),
                col_support(xp, c0.y),
                col_support(xp, c1.y),
                col_support(c0.x, zm),
                col_support(c1.x, zm),
                col_support(c0.x, zp),
                col_support(c1.x, zp),
            ];
            let ring_min = neighbors.into_iter().fold(h_min, u32::min);
            let ring_max = neighbors.into_iter().fold(h_max, u32::max);
            let qc = IVec2::new((xz.x / edge).floor() as i32, (xz.y / edge).floor() as i32)
                .clamp(IVec2::ZERO, max_c);
            let h_core = col_support(qc.x, qc.y).max(h_min);
            let mut drop_max = 0u32;
            if qc.x >= 1 && qc.x < max_c.x {
                drop_max = drop_max.max(opp_drop(
                    h_core,
                    col_support(qc.x - 1, qc.y),
                    col_support(qc.x + 1, qc.y),
                ));
            }
            if qc.y >= 1 && qc.y < max_c.y {
                drop_max = drop_max.max(opp_drop(
                    h_core,
                    col_support(qc.x, qc.y - 1),
                    col_support(qc.x, qc.y + 1),
                ));
            }
            let crest = smoothstep(0.5 * edge, 1.5 * edge, drop_max as f32);
            let h_eff = (h_min as f32) + ((h_core as f32) - (h_min as f32)) * crest;
            Vec3::new(
                h_eff,
                (ring_max.max(h_core).saturating_sub(ring_min)) as f32,
                crest,
            )
        };

        let top = relief.x.min(surface);
        let sun_horiz = sun_dir.xz().length();
        let eff_span = relief.y.min(3.0 * step_s);
        let chord_t = ((0.75 * eff_span * step_s)
            / (sun_dir.y * step_s + sun_horiz * eff_span).max(1e-3))
        .min(1.15 * step_s)
            * (1.0 - relief.z);
        Vec3::new(xz.x, top - 3.0, xz.y) - sun_dir * chord_t
    }

    fn cast_occludes(survey_dim: [u32; 2], verts: &[Vec3], receiver: Vec3, sun_dir: Vec3) -> bool {
        let w = survey_dim[0] as usize;
        let h = survey_dim[1] as usize;
        for j in 0..(h - 1) {
            for i in 0..(w - 1) {
                let v00 = verts[i + w * j];
                let v01 = verts[i + w * (j + 1)];
                let v10 = verts[(i + 1) + w * j];
                let v11 = verts[(i + 1) + w * (j + 1)];
                if ray_hits_triangle(receiver, sun_dir, v00, v01, v10).is_some()
                    || ray_hits_triangle(receiver, sun_dir, v01, v11, v10).is_some()
                {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn conservative_2x2_min_eliminates_phantom_crater_shadows_while_preserving_ridges_and_destruction() {
        // 64x64 survey grid at 16 dm (1.6 m) spacing -> 1024x1024 dm (102.4 m x 102.4 m) patch;
        // 256x256 distant columns at 4 dm (0.4 m) spacing, height 512 dm (wide format).
        let survey_dim = [64u32, 64u32];
        let survey_step = Vec2::splat(16.0);
        let cols = [256u32, 256u32];
        let edge = 4.0f32;
        let stride = distant::MAX_COLUMN_WORDS;
        let base_ground = 260i32;

        let eval_legacy_vertex = |ij: [u32; 2], surface: f32, terrain: &[u32]| -> Vec3 {
            let xz = (Vec2::new(ij[0] as f32, ij[1] as f32) + Vec2::splat(0.5)) * survey_step;
            let qx = ((xz.x / edge) as u32).min(cols[0] - 1);
            let qz = ((xz.y / edge) as u32).min(cols[1] - 1);
            let w0 = terrain[((qx + cols[0] * qz) as usize) * stride];
            let top = if (w0 & 0xffff) == 0 {
                (w0 >> 16) as f32
            } else {
                0.0
            };
            Vec3::new(xz.x, top.min(surface) - 3.0, xz.y)
        };

        // 1. Concave 2-4 m craters (diameters 20 dm = 2.0 m, 28 dm = 2.8 m, 40 dm = 4.0 m) across
        //    worst-case between-vertex and on-vertex alignments and Dusk / Golden / Overcast suns.
        let mut legacy_phantom_hits = 0usize;
        for &(center, radius_dm, depth_dm, sheer) in &[
            (Vec2::new(512.0, 512.0), 10.0f32, 16.0f32, false), // 2.0 m bowl right between survey vertices (504, 520)
            (Vec2::new(504.0, 504.0), 11.0f32, 18.0f32, true),  // 2.2 m steep pit centered on survey vertex 504
            (Vec2::new(508.0, 516.0), 14.0f32, 22.0f32, false), // 2.8 m concave bowl off-center
            (Vec2::new(512.0, 504.0), 20.0f32, 28.0f32, false), // 4.0 m deep artillery crater
        ] {
            let crater_height = |xz: Vec2| -> i32 {
                let r = xz.distance(center);
                if r >= radius_dm {
                    base_ground
                } else if sheer {
                    base_ground - depth_dm as i32
                } else {
                    let u = r / radius_dm;
                    base_ground - (depth_dm * (1.0 - u * u)).round() as i32
                }
            };

            let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let cxz = Vec2::new((qx as f32 + 0.5) * edge, (qz as f32 + 0.5) * edge);
                    let top = crater_height(cxz).max(1) as usize;
                    let mut col = vec![0u16; 512];
                    col[..top].fill(1);
                    col[top - 1] = 7;
                    let enc = distant::encode_presentation(&col);
                    let dst = ((qx + cols[0] * qz) as usize) * stride;
                    terrain[dst..dst + stride].copy_from_slice(&enc);
                }
            }
            let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);

            for sun_dir in [
                Vec3::new(-0.95, 0.19, -0.24).normalize(), // Dusk
                Vec3::new(-0.78, 0.41, 0.47).normalize(),  // Golden
                Vec3::new(0.54, 0.63, -0.56).normalize(),  // Overcast
            ] {
                let mut new_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
                let mut old_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
                for j in 0..survey_dim[1] {
                    for i in 0..survey_dim[0] {
                        let authored_surface = base_ground as f32;
                        new_verts.push(eval_cast_vertex(
                            [i, j],
                            survey_step,
                            authored_surface,
                            &terrain,
                            cols,
                            true,
                            edge,
                            1.0,
                            &mip_layout,
                            &mip,
                            sun_dir,
                        ));
                        old_verts.push(eval_legacy_vertex([i, j], authored_surface, &terrain));
                    }
                }

                // Sample receivers across the crater interior; check every receiver whose true
                // voxel ray to the sun clears the real crater rim!
                for dz in -4..=4 {
                    for dx in -4..=4 {
                        let offset = Vec2::new(dx as f32, dz as f32) * (radius_dm * 0.21);
                        if offset.length() >= radius_dm * 0.90 {
                            continue;
                        }
                        let rxz = center + offset;
                        let floor_y = crater_height(rxz) as f32;
                        let recv = Vec3::new(rxz.x, floor_y + 1.5, rxz.y);

                        let mut truly_sunlit = true;
                        for step_i in 1..=32 {
                            let t = step_i as f32 * 2.0;
                            let p = recv + sun_dir * t;
                            if p.y <= crater_height(p.xz()) as f32 + 0.5 {
                                truly_sunlit = false;
                                break;
                            }
                        }
                        if !truly_sunlit {
                            continue;
                        }

                        if cast_occludes(survey_dim, &old_verts, recv, sun_dir) {
                            legacy_phantom_hits += 1;
                        }
                        assert!(
                            !cast_occludes(survey_dim, &new_verts, recv, sun_dir),
                            "phantom crater shadow on truly sunlit crater receiver {recv:?} (center={center:?}, R={radius_dm}, D={depth_dm}, sheer={sheer}, sun={sun_dir:?})"
                        );
                    }
                }
            }
        }
        assert!(
            legacy_phantom_hits > 0,
            "test fixture must exercise craters where point-sampled terrain_cast produced phantom shadows"
        );

        // 2. Mountain / ridge shadow crispness + live destruction sync:
        let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
        let mut authored = vec![base_ground as f32; (survey_dim[0] * survey_dim[1]) as usize];
        for j in 0..survey_dim[1] {
            for i in 0..survey_dim[0] {
                let x = (i as f32 + 0.5) * survey_step.x;
                if (448.0..=512.0).contains(&x) {
                    authored[(i + survey_dim[0] * j) as usize] = 440.0;
                }
            }
        }
        for qz in 0..cols[1] {
            for qx in 0..cols[0] {
                let x = (qx as f32 + 0.5) * edge;
                let top = if (448.0..=512.0).contains(&x) {
                    440usize
                } else {
                    base_ground as usize
                };
                let mut col = vec![0u16; 512];
                col[..top].fill(1);
                col[top - 1] = 6;
                let enc = distant::encode_presentation(&col);
                let dst = ((qx + cols[0] * qz) as usize) * stride;
                terrain[dst..dst + stride].copy_from_slice(&enc);
            }
        }
        let sun_dir = Vec3::new(-0.88, 0.38, 0.0).normalize();
        let (mip_layout, mut mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
        let build_verts = |terrain_buf: &[u32], mip_buf: &[u32]| -> Vec<Vec3> {
            let mut v = Vec::with_capacity(authored.len());
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    v.push(eval_cast_vertex(
                        [i, j],
                        survey_step,
                        authored[(i + survey_dim[0] * j) as usize],
                        terrain_buf,
                        cols,
                        true,
                        edge,
                        1.0,
                        &mip_layout,
                        mip_buf,
                        sun_dir,
                    ));
                }
            }
            v
        };

        let intact_verts = build_verts(&terrain, &mip);
        let tank_breach_lane = Vec3::new(620.0, base_ground as f32 + 12.0, 512.0);
        let tree_intact_flank = Vec3::new(620.0, base_ground as f32 + 25.0, 320.0);
        let sunward_unit = Vec3::new(410.0, base_ground as f32 + 8.0, 512.0);
        assert!(
            cast_occludes(survey_dim, &intact_verts, tank_breach_lane, sun_dir),
            "18 m ridge must cast crisp shadow on leeward PBR tank"
        );
        assert!(
            cast_occludes(survey_dim, &intact_verts, tree_intact_flank, sun_dir),
            "18 m ridge must cast crisp shadow on leeward tree"
        );
        assert!(
            !cast_occludes(survey_dim, &intact_verts, sunward_unit, sun_dir),
            "sunward unit in front of ridge must remain unshadowed"
        );

        // Live destruction: blast a pass through z in [472..552] across the ridge down to valley level (260 dm).
        let mut patches_owned = Vec::new();
        for qz in (472 / 4)..(552 / 4) {
            for qx in (448 / 4)..=(512 / 4) {
                let mut col = vec![0u16; 512];
                col[..base_ground as usize].fill(1);
                col[base_ground as usize - 1] = 6;
                let enc = distant::encode_presentation(&col);
                let rel_off = ((qx + cols[0] * qz) as usize) * stride;
                terrain[rel_off..rel_off + stride].copy_from_slice(&enc);
                patches_owned.push((rel_off, enc));
            }
        }
        let patch_refs: Vec<(usize, &[u32])> = patches_owned
            .iter()
            .map(|(off, w)| (*off, w.as_slice()))
            .collect();
        distant_mip::patch_cpu(&mut mip, &mip_layout, &terrain, true, 0, &patch_refs);

        let breached_verts = build_verts(&terrain, &mip);
        assert!(
            !cast_occludes(survey_dim, &breached_verts, tank_breach_lane, sun_dir),
            "blasting a breach through the ridge must immediately lower the shadow edge in the breach lane"
        );
        assert!(
            cast_occludes(survey_dim, &breached_verts, tree_intact_flank, sun_dir),
            "intact ridge flank outside the breach must continue casting its full shadow"
        );
    }

    #[test]
    fn buried_ore_and_foundation_strata_do_not_punch_csm_holes_while_crater_trees_stay_phantom_free() {
        let survey_dim = [64u32, 64u32];
        let survey_step = Vec2::splat(16.0);
        let cols = [256u32, 256u32];
        let edge = 4.0f32;
        let stride = distant::MAX_COLUMN_WORDS;
        let valley = 260usize;
        let ridge_top = 440usize;
        let sun_dir = Vec3::new(-0.88, 0.38, 0.0).normalize();

        // 1. Solid 18 m mountain ridge [448..512] peppered with buried ore (11), concrete
        //    foundation (2), worn bedrock (12), and vitrified slag (13, 14) strata, plus a
        //    3.2 m crater in front of the ridge containing surviving trees (4, 5).
        let crater_center = Vec2::new(352.0, 512.0);
        let crater_r = 16.0f32;
        let crater_d = 24.0f32;
        let crater_floor = |xz: Vec2| -> usize {
            let r = xz.distance(crater_center);
            if r >= crater_r {
                valley
            } else {
                let u = r / crater_r;
                (valley as i32 - (crater_d * (1.0 - u * u)).round() as i32).max(1) as usize
            }
        };

        let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
        let mut authored = vec![valley as f32; (survey_dim[0] * survey_dim[1]) as usize];
        for j in 0..survey_dim[1] {
            for i in 0..survey_dim[0] {
                let x = (i as f32 + 0.5) * survey_step.x;
                if (448.0..=512.0).contains(&x) {
                    authored[(i + survey_dim[0] * j) as usize] = ridge_top as f32;
                }
            }
        }
        for qz in 0..cols[1] {
            for qx in 0..cols[0] {
                let cxz = Vec2::new((qx as f32 + 0.5) * edge, (qz as f32 + 0.5) * edge);
                let mut col = vec![0u16; 512];
                if (448.0..=512.0).contains(&cxz.x) {
                    col[..ridge_top].fill(6);
                    col[ridge_top - 1] = 7;
                    // Inject buried non-{1,6,7,8} seams throughout the solid mountain!
                    match (qx + qz) % 4 {
                        0 => col[40..64].fill(11), // buried ore seam
                        1 => col[32..56].fill(2),  // buried concrete foundation
                        2 => col[50..76].fill(12), // partial-damage worn bedrock
                        _ => {
                            col[44..60].fill(13); // vitrified blast slag
                            col[60..72].fill(14);
                        }
                    }
                } else {
                    let floor = crater_floor(cxz);
                    col[..floor].fill(6);
                    col[floor - 1] = 7;
                    // Plant tall trees (trunk 5 + leaves 4) inside the concave crater interior!
                    if cxz.distance(crater_center) < 10.0 && (qx & 1) == 0 && (qz & 1) == 0 {
                        col[floor..floor + 18].fill(5);
                        col[floor + 18..floor + 42].fill(4);
                    }
                }
                let enc = distant::encode_presentation(&col);
                let dst = ((qx + cols[0] * qz) as usize) * stride;
                terrain[dst..dst + stride].copy_from_slice(&enc);
            }
        }

        let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
        // Test both mip-backed (`distant.w = 1.0`) and column-support fallback (`distant.w = 0.0`)
        // to prove `mip6_l0` and `cast_column_support` agree across buried seams and crater trees!
        for distant_w in [1.0f32, 0.0f32] {
            let mut verts = Vec::with_capacity(authored.len());
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    verts.push(eval_cast_vertex(
                        [i, j],
                        survey_step,
                        authored[(i + survey_dim[0] * j) as usize],
                        &terrain,
                        cols,
                        true,
                        edge,
                        distant_w,
                        &mip_layout,
                        &mip,
                        sun_dir,
                    ));
                }
            }
            // Sweep leeward PBR receivers behind the mountain: zero light-leak holes anywhere!
            for z_probe in [320.0f32, 448.0, 512.0, 576.0, 680.0] {
                let leeward_unit = Vec3::new(620.0, valley as f32 + 16.0, z_probe);
                assert!(
                    cast_occludes(survey_dim, &verts, leeward_unit, sun_dir),
                    "buried seam punched light-leak hole at z={z_probe} (distant_w={distant_w})"
                );
            }
            // Check sunlit crater-floor receivers next to crater trees: trees must never lift terrain_cast!
            for dz in -3..=3 {
                for dx in -3..=3 {
                    let rxz = crater_center + Vec2::new(dx as f32, dz as f32) * 3.2;
                    let floor_y = crater_floor(rxz) as f32;
                    let recv = Vec3::new(rxz.x, floor_y + 1.5, rxz.y);
                    let mut sunlit_ground = true;
                    for step_i in 1..=32 {
                        let p = recv + sun_dir * (step_i as f32 * 2.0);
                        if p.y <= crater_floor(p.xz()) as f32 + 0.5 {
                            sunlit_ground = false;
                            break;
                        }
                    }
                    if sunlit_ground {
                        assert!(
                            !cast_occludes(survey_dim, &verts, recv, sun_dir),
                            "tree inside crater lifted terrain_cast phantom shadow at {recv:?} (distant_w={distant_w})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn steep_alpine_crests_and_sub_2m7_ridge_fins_retain_crisp_shadows_without_crater_phantoms() {
        let survey_dim = [64u32, 64u32];
        let survey_step = Vec2::splat(16.0);
        let cols = [256u32, 256u32];
        let edge = 4.0f32;
        let stride = distant::MAX_COLUMN_WORDS;
        let valley = 260i32;

        // Un-damped pure 4x4-min + chord_t baseline (pre-P1-2) to quantify exact crest recovery.
        let eval_uncorrected_4x4_vertex = |ij: [u32; 2],
                                           surface: f32,
                                           mip_layout: &distant_mip::PyramidLayout,
                                           mip: &[u32],
                                           sun_dir: Vec3|
         -> Vec3 {
            let xz = (Vec2::new(ij[0] as f32, ij[1] as f32) + Vec2::splat(0.5)) * survey_step;
            let d0 = mip_layout.dims[0];
            let coord = xz / (2.0 * edge) - Vec2::splat(0.5);
            let max_c = IVec2::new(d0[0] as i32 - 1, d0[1] as i32 - 1);
            let c0 = IVec2::new(coord.x.floor() as i32, coord.y.floor() as i32).clamp(IVec2::ZERO, max_c);
            let c1 = (c0 + IVec2::ONE).clamp(IVec2::ZERO, max_c);
            let load_min = |x: i32, z: i32| -> u32 {
                mip[(x as u32 + d0[0] * z as u32) as usize] & 0xffff
            };
            let h00 = load_min(c0.x, c0.y);
            let h10 = load_min(c1.x, c0.y);
            let h01 = load_min(c0.x, c1.y);
            let h11 = load_min(c1.x, c1.y);
            let h_min = h00.min(h10).min(h01.min(h11));
            let h_max = h00.max(h10).max(h01.max(h11));
            let xm = (c0.x - 1).max(0);
            let xp = (c1.x + 1).min(max_c.x);
            let zm = (c0.y - 1).max(0);
            let zp = (c1.y + 1).min(max_c.y);
            let neighbors = [
                load_min(xm, c0.y),
                load_min(xm, c1.y),
                load_min(xp, c0.y),
                load_min(xp, c1.y),
                load_min(c0.x, zm),
                load_min(c1.x, zm),
                load_min(c0.x, zp),
                load_min(c1.x, zp),
            ];
            let ring_min = neighbors.into_iter().fold(h_min, u32::min);
            let ring_max = neighbors.into_iter().fold(h_max, u32::max);
            let relief_y = (ring_max.saturating_sub(ring_min)) as f32;
            let top = (h_min as f32).min(surface);
            let sun_horiz = sun_dir.xz().length();
            let step_s = survey_step.x.max(survey_step.y);
            let eff_span = relief_y.min(3.0 * step_s);
            let chord_t = ((0.75 * eff_span * step_s)
                / (sun_dir.y * step_s + sun_horiz * eff_span).max(1e-3))
            .min(1.15 * step_s);
            Vec3::new(xz.x, top - 3.0, xz.y) - sun_dir * chord_t
        };

        // Part A: 45° (`slope = 1.0`) and 60° (`slope = 1.732`) convex alpine ridge crests!
        let sun_dir = Vec3::new(-0.88, 0.38, 0.0).normalize();
        for &(slope, label) in &[(1.0f32, "45deg"), (1.732f32, "60deg")] {
            let peak_x = 472.0f32;
            let peak_y = 440.0f32;
            let crest_h = |x: f32| -> i32 {
                (peak_y - slope * (x - peak_x).abs())
                    .round()
                    .max(valley as f32) as i32
            };
            let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
            let mut max_voxel_top = valley;
            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let cx = (qx as f32 + 0.5) * edge;
                    let top = crest_h(cx);
                    max_voxel_top = max_voxel_top.max(top);
                    let mut col = vec![0u16; 512];
                    col[..top as usize].fill(6);
                    let enc = distant::encode_presentation(&col);
                    let dst = ((qx + cols[0] * qz) as usize) * stride;
                    terrain[dst..dst + stride].copy_from_slice(&enc);
                }
            }
            let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
            let mut new_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
            let mut old_4x4_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    let x = (i as f32 + 0.5) * survey_step.x;
                    let authored = crest_h(x) as f32;
                    new_verts.push(eval_cast_vertex(
                        [i, j],
                        survey_step,
                        authored,
                        &terrain,
                        cols,
                        true,
                        edge,
                        1.0,
                        &mip_layout,
                        &mip,
                        sun_dir,
                    ));
                    old_4x4_verts.push(eval_uncorrected_4x4_vertex(
                        [i, j],
                        authored,
                        &mip_layout,
                        &mip,
                        sun_dir,
                    ));
                }
            }

            // 1) Crest vertex elevation (`i = 29` at `x = 472.0`): uncorrected 4x4-min + `-3.0`
            //    + `-sun_dir.y * chord_t` shaved 1.7–3.0 m off `peak_y`, retreating the caster
            //    downstream past leeward-shoulder receivers at `x = 480`.
            let crest_idx = (29 + survey_dim[0] * 32) as usize;
            let old_peak_shave = peak_y - old_4x4_verts[crest_idx].y;
            let new_peak_shave = peak_y - new_verts[crest_idx].y;
            let min_old_shave = if slope > 1.5 { 16.0 } else { 11.0 };
            assert!(
                old_peak_shave >= min_old_shave,
                "{label} fixture must exercise >= {min_old_shave:.1} dm uncorrected crest-vertex shaving (got {old_peak_shave:.1} dm)"
            );
            assert!(
                new_peak_shave <= 6.5 && (max_voxel_top as f32 - new_verts[crest_idx].y) <= 3.5,
                "{label} alpine crest vertex shaved too much: peak_y={peak_y}, max_voxel_top={max_voxel_top}, new_y={:.1}, old_y={:.1}",
                new_verts[crest_idx].y,
                old_4x4_verts[crest_idx].y,
            );

            // 2) Leeward upper-slope receiver at `x = 486` (14 dm behind crest) vs windward sunlit
            //    upper-slope receiver at `x = 458` (14 dm in front of crest).
            let leeward_y = if slope > 1.5 { 425.0 } else { 427.5 };
            let leeward_shoulder = Vec3::new(486.0, leeward_y, 512.0);
            let windward_slope = Vec3::new(458.0, crest_h(458.0) as f32 + 2.0, 512.0);
            assert!(
                !cast_occludes(survey_dim, &old_4x4_verts, leeward_shoulder, sun_dir),
                "{label} uncorrected 4x4-min shaving should miss leeward upper-slope receiver"
            );
            assert!(
                cast_occludes(survey_dim, &new_verts, leeward_shoulder, sun_dir),
                "{label} alpine crest must shadow leeward upper-slope receiver"
            );
            assert!(
                !cast_occludes(survey_dim, &new_verts, windward_slope, sun_dir),
                "{label} alpine crest must never self-shadow windward sunlit slope"
            );

            // 3) Far-field leeward shadow ceiling at `x = 560` (88 dm behind crest): within 0.35 m
            //    of discrete voxel crest height!
            let probe_x = 560.0f32;
            let expected_ray_y =
                max_voxel_top as f32 - (probe_x - peak_x) * (sun_dir.y / -sun_dir.x);
            let find_shadow_top = |verts: &[Vec3]| -> f32 {
                let mut best = valley as f32;
                for step in 0..2000 {
                    let y = valley as f32 + step as f32 * 0.1;
                    if cast_occludes(survey_dim, verts, Vec3::new(probe_x, y, 512.0), sun_dir) {
                        best = y;
                    }
                }
                best
            };
            let new_shadow_top = find_shadow_top(&new_verts);
            let old_shadow_top = find_shadow_top(&old_4x4_verts);
            let new_shave = expected_ray_y - new_shadow_top;
            assert!(
                new_shave <= 3.5 && new_shadow_top > old_shadow_top + 3.5,
                "{label} far-field alpine crest shadow shaved too much: expected_ray_y={expected_ray_y:.1}, new={new_shadow_top:.1} (shave={new_shave:.1} dm), old_4x4={old_shadow_top:.1}"
            );
        }

        // Part B: Narrow `< 2.7 m` ridge fins & post-blast crater dividers:
        // 1) Review #90 exact case: `x in [451..478]` (2.7 m = 27 dm wide) straddling survey cells
        //    [448..464] and [464..480] between two blasted craters (`valley = 260`, `fin_top = 360`).
        // 2) Even narrower 2.0 m (5-column = 20 dm) post-blast divider `x in [453..473]`.
        // 3) Diagonal 45°-azimuth 2.2 m rock spine `|x - z| <= 11.0 * sqrt(2)`.
        let fin_sun = Vec3::new(-0.88, 0.38, 0.0).normalize();
        for &(x_lo, x_hi, label) in &[
            (451.0f32, 478.0f32, "2.7m straddling fin [451..478]"),
            (453.0f32, 473.0f32, "2.0m narrow divider [453..473]"),
        ] {
            let fin_top = 360usize;
            let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let cx = (qx as f32 + 0.5) * edge;
                    let top = if cx >= x_lo && cx < x_hi {
                        fin_top
                    } else {
                        valley as usize
                    };
                    let mut col = vec![0u16; 512];
                    col[..top].fill(6);
                    let enc = distant::encode_presentation(&col);
                    let dst = ((qx + cols[0] * qz) as usize) * stride;
                    terrain[dst..dst + stride].copy_from_slice(&enc);
                }
            }
            let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
            // Pre-destruction authored surface was 360 plateau before craters excavated both sides.
            let mut new_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
            let mut old_4x4_verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    new_verts.push(eval_cast_vertex(
                        [i, j],
                        survey_step,
                        fin_top as f32,
                        &terrain,
                        cols,
                        true,
                        edge,
                        1.0,
                        &mip_layout,
                        &mip,
                        fin_sun,
                    ));
                    old_4x4_verts.push(eval_uncorrected_4x4_vertex(
                        [i, j],
                        fin_top as f32,
                        &mip_layout,
                        &mip,
                        fin_sun,
                    ));
                }
            }
            let leeward_tank = Vec3::new(540.0, valley as f32 + 12.0, 512.0);
            let sunward_tank = Vec3::new(425.0, valley as f32 + 12.0, 512.0);
            assert!(
                !cast_occludes(survey_dim, &old_4x4_verts, leeward_tank, fin_sun),
                "{label} must reproduce uncorrected 4x4-min shadow erasure"
            );
            assert!(
                cast_occludes(survey_dim, &new_verts, leeward_tank, fin_sun),
                "{label} must cast crisp shadow onto leeward PBR tank"
            );
            assert!(
                !cast_occludes(survey_dim, &new_verts, sunward_tank, fin_sun),
                "{label} must never cast false shadow onto sunward tank"
            );
        }

        // Diagonal 45°-azimuth narrow rock spine (`|x - z| <= 15.5 dm`, ~2.2 m perpendicular width).
        {
            let fin_top = 360usize;
            let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let cx = (qx as f32 + 0.5) * edge;
                    let cz = (qz as f32 + 0.5) * edge;
                    let top = if (cx - cz).abs() <= 15.5 {
                        fin_top
                    } else {
                        valley as usize
                    };
                    let mut col = vec![0u16; 512];
                    col[..top].fill(6);
                    let enc = distant::encode_presentation(&col);
                    let dst = ((qx + cols[0] * qz) as usize) * stride;
                    terrain[dst..dst + stride].copy_from_slice(&enc);
                }
            }
            let diag_sun = Vec3::new(-0.62, 0.38, 0.62).normalize();
            let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
            let mut verts = Vec::with_capacity((survey_dim[0] * survey_dim[1]) as usize);
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    verts.push(eval_cast_vertex(
                        [i, j],
                        survey_step,
                        fin_top as f32,
                        &terrain,
                        cols,
                        true,
                        edge,
                        1.0,
                        &mip_layout,
                        &mip,
                        diag_sun,
                    ));
                }
            }
            let leeward_walker = Vec3::new(516.0, valley as f32 + 12.0, 468.0);
            assert!(
                cast_occludes(survey_dim, &verts, leeward_walker, diag_sun),
                "diagonal <2.7m rock spine must cast crisp shadow onto leeward walker"
            );
        }
    }
}
