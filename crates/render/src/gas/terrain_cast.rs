//! Write a depth-only strip of live, supported relief into each relevant
//! sun cascade. Never touch the terrain colour pass, which already traces
//! the voxel field and reads its own horizon visibility.
//!
//! Uses conservative 2x2-min column heights from the 6-level `distant_mip`
//! pyramid (with `far_words` 2x2-min fallback) plus a bounded slope-scaled
//! `-sun_dir` depth bias so coarse survey triangles straddling 2–4 m concave
//! craters never lift phantom self-shadows above the true crater floor, while
//! keeping mountain/ridge shadows razor-sharp and synced with live destruction.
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

pub(super) const WGSL: &str = r#"
// Additional, depth-only casters for the PBR passes. Each strip is a
// single row in the survey. A sampled cap may recede with the live
// terrain, but no roof, loose chunk or tree can grow a new mountain.
// Conservative 2x2-min over `distant_mip` + bounded `-sun_dir` chord bias
// eliminates phantom self-shadowing across concave 2-4 m craters while
// keeping ridge shadow silhouettes unmoved in light XY space.
@group(0) @binding(34) var range_ground_tex:texture_2d_array<f32>;
@group(0) @binding(41) var<storage, read> distant_mip:array<u32>;

fn cast_column_support(q:vec2<u32>)->u32 {
    let support=distant_word(q,0u);
    return select(0u,support.x>>16u,(support.x&65535u)==0u);
}

fn cast_mip_ring(base:u32,dims:vec2<u32>,coord:vec2<f32>)->vec2<f32> {
    let max_c=vec2<i32>(dims)-vec2(1);
    let c0=clamp(vec2<i32>(floor(coord)),vec2(0),max_c);
    let c1=clamp(c0+vec2(1),vec2(0),max_c);
    let x0=u32(c0.x);let x1=u32(c1.x);
    let z0=u32(c0.y);let z1=u32(c1.y);
    let h00=distant_mip[base+x0+dims.x*z0]&0xffffu;
    let h10=distant_mip[base+x1+dims.x*z0]&0xffffu;
    let h01=distant_mip[base+x0+dims.x*z1]&0xffffu;
    let h11=distant_mip[base+x1+dims.x*z1]&0xffffu;
    let h_min=min(min(h00,h10),min(h01,h11));
    let h_max=max(max(h00,h10),max(h01,h11));
    let xm=u32(max(c0.x-1,0));
    let xp=u32(min(c1.x+1,max_c.x));
    let zm=u32(max(c0.y-1,0));
    let zp=u32(min(c1.y+1,max_c.y));
    let rx0=distant_mip[base+xm+dims.x*z0]&0xffffu;
    let rx1=distant_mip[base+xm+dims.x*z1]&0xffffu;
    let rx2=distant_mip[base+xp+dims.x*z0]&0xffffu;
    let rx3=distant_mip[base+xp+dims.x*z1]&0xffffu;
    let rz0=distant_mip[base+x0+dims.x*zm]&0xffffu;
    let rz1=distant_mip[base+x1+dims.x*zm]&0xffffu;
    let rz2=distant_mip[base+x0+dims.x*zp]&0xffffu;
    let rz3=distant_mip[base+x1+dims.x*zp]&0xffffu;
    let ring_min=min(h_min,min(min(min(rx0,rx1),min(rx2,rx3)),min(min(rz0,rz1),min(rz2,rz3))));
    let ring_max=max(h_max,max(max(max(rx0,rx1),max(rx2,rx3)),max(max(rz0,rz1),max(rz2,rz3))));
    return vec2(f32(h_min),max(0.0,f32(ring_max)-f32(ring_min)));
}

fn cast_conservative_relief(xz:vec2<f32>,survey_step:vec2<f32>)->vec2<f32> {
    let edge=max(p.distant.z,1.0);
    let cols=max(vec2<u32>(p.distant.xy),vec2(1u));
    let cols_i=vec2<i32>(cols);
    let d0=(cols+vec2(1u))>>vec2(1u);
    let d1=(d0+vec2(1u))>>vec2(1u);
    let d2=(d1+vec2(1u))>>vec2(1u);
    let d3=(d2+vec2(1u))>>vec2(1u);
    let d4=(d3+vec2(1u))>>vec2(1u);
    let d5=(d4+vec2(1u))>>vec2(1u);
    let n0=d0.x*d0.y;
    let total=n0+d1.x*d1.y+d2.x*d2.y+d3.x*d3.y+d4.x*d4.y+d5.x*d5.y;
    let has_mip=arrayLength(&distant_mip)>=total;
    let step_s=max(survey_step.x,survey_step.y);
    if has_mip && step_s>2.5*(2.0*edge) && all(d1>=vec2(1u)) {
        return cast_mip_ring(n0,d1,xz/(4.0*edge)-vec2(0.5));
    }
    if has_mip && step_s>1.25*edge && all(d0>=vec2(1u)) {
        return cast_mip_ring(0u,d0,xz/(2.0*edge)-vec2(0.5));
    }
    let coord=xz/edge-vec2(0.5);
    let max_c=cols_i-vec2(1);
    let c0=clamp(vec2<i32>(floor(coord)),vec2(0),max_c);
    let c1=clamp(c0+vec2(1),vec2(0),max_c);
    let h00=cast_column_support(vec2<u32>(c0));
    let h10=cast_column_support(vec2<u32>(vec2(c1.x,c0.y)));
    let h01=cast_column_support(vec2<u32>(vec2(c0.x,c1.y)));
    let h11=cast_column_support(vec2<u32>(c1));
    let h_min=min(min(h00,h10),min(h01,h11));
    let h_max=max(max(h00,h10),max(h01,h11));
    let xm=max(c0.x-1,0);let xp=min(c1.x+1,max_c.x);
    let zm=max(c0.y-1,0);let zp=min(c1.y+1,max_c.y);
    let r0=cast_column_support(vec2<u32>(vec2(xm,c0.y)));
    let r1=cast_column_support(vec2<u32>(vec2(xp,c1.y)));
    let r2=cast_column_support(vec2<u32>(vec2(c0.x,zm)));
    let r3=cast_column_support(vec2<u32>(vec2(c1.x,zp)));
    let ring_min=min(h_min,min(min(r0,r1),min(r2,r3)));
    let ring_max=max(h_max,max(max(r0,r1),max(r2,r3)));
    return vec2(f32(h_min),max(0.0,f32(ring_max)-f32(ring_min)));
}

@vertex
fn terrain_cast(@builtin(vertex_index) v:u32,@builtin(instance_index) row:u32)
        -> @builtin(position) vec4<f32> {
    let ij=vec2(v>>1u,(row&65535u)+(v&1u));
    let size=vec2<f32>(textureDimensions(range_ground_tex,0));
    let survey_step=vec2(1.0)/max(size*p.survey_grid.xy,vec2(1e-5));
    let xz=(vec2<f32>(ij)+0.5)*survey_step;
    let sample=textureLoad(range_ground_tex,vec2<i32>(ij),0,0).ba;
    let surface=dot(round(sample*255.),vec2(1.,256.));
    let relief=cast_conservative_relief(xz,survey_step);
    let top=min(relief.x,surface);
    let sun_dir=shadow_direction(p.sun.xyz);
    let sun_horiz=length(sun_dir.xz);
    let step_s=max(survey_step.x,survey_step.y);
    let eff_span=min(relief.y,3.0*step_s);
    let chord_t=min(
        (0.75*eff_span*step_s)/max(sun_dir.y*step_s+sun_horiz*eff_span,1e-3),
        1.15*step_s,
    );
    let world=vec3(xz.x,top-3.0,xz.y)-sun_dir*chord_t;
    var light_id=0u;
    for(var l=0u;l<min(mesh_lights.n_directional_lights,$DIRECTIONALu);l++) {
        let cand=&mesh_lights.directional_lights[l];
        if ((*cand).flags&1u)!=0u && dot((*cand).direction_to_light,sun_dir)>=0.99 {
            light_id=l;
            break;
        }
    }
    let light=&mesh_lights.directional_lights[light_id];
    let cascade=&(*light).cascades[row>>16u];
    var clip=(*cascade).clip_from_world*vec4(world,1.);
    // The camera near cascade frequently receives shade from a ridge
    // beyond its sun-facing plane. Keep that caster instead of clipping it.
    clip.z=min(clip.z,clip.w);
    return clip;
}
"#;

pub(super) fn shader_source() -> String {
    super::shadows::source(WGSL)
}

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
        || !pipeline.distant_mip.is_ready()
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
        let common = concat!(
            include_str!("../terrain_common.wgsl"),
            "\n",
            include_str!("../terrain_surface.wgsl")
        );
        let shadow = super::super::shadows::source(include_str!("../mesh_shadows.wgsl"));
        let cast_src = shader_source();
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

        let eval_new_vertex = |ij: [u32; 2],
                               surface: f32,
                               mip_layout: &distant_mip::PyramidLayout,
                               mip: &[u32],
                               sun_dir: Vec3|
         -> Vec3 {
            let xz = (Vec2::new(ij[0] as f32, ij[1] as f32) + Vec2::splat(0.5)) * survey_step;
            let d0 = mip_layout.dims[0];
            let coord = xz / (2.0 * edge) - Vec2::splat(0.5);
            let max_c = IVec2::new(d0[0] as i32 - 1, d0[1] as i32 - 1);
            let c0 = IVec2::new(coord.x.floor() as i32, coord.y.floor() as i32)
                .clamp(IVec2::ZERO, max_c);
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

        let cast_occludes = |verts: &[Vec3], receiver: Vec3, sun_dir: Vec3| -> bool {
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
                        // Authored `range_ground_tex` holds pre-destruction flat surface height.
                        let authored_surface = base_ground as f32;
                        new_verts.push(eval_new_vertex(
                            [i, j],
                            authored_surface,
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
                        // PBR unit hull / debris receiver 1.5 dm (15 cm) above the crater floor.
                        let recv = Vec3::new(rxz.x, floor_y + 1.5, rxz.y);

                        // Ground-truth check against fine 4 dm column field: is `recv` truly sunlit?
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

                        if cast_occludes(&old_verts, recv, sun_dir) {
                            legacy_phantom_hits += 1;
                        }
                        assert!(
                            !cast_occludes(&new_verts, recv, sun_dir),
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
        //    Build a 180 dm (18 m) east-west ridge along x in [448..512] (`surface = 440`, valley = `260`),
        //    verify PBR unit/tree/debris receivers in its lee are shadowed, then blast a breach through
        //    the ridge and verify the shadow immediately drops!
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
                let top = if (448.0..=512.0).contains(&x) { 440usize } else { base_ground as usize };
                let mut col = vec![0u16; 512];
                col[..top].fill(1);
                col[top - 1] = 6;
                let enc = distant::encode_presentation(&col);
                let dst = ((qx + cols[0] * qz) as usize) * stride;
                terrain[dst..dst + stride].copy_from_slice(&enc);
            }
        }
        let sun_dir = Vec3::new(-0.88, 0.38, 0.0).normalize(); // Sun in -X, ridge casts shadow toward +X!
        let (mip_layout, mut mip) = distant_mip::build_cpu(&terrain, cols, true, 0);
        let build_verts = |mip_buf: &[u32]| -> Vec<Vec3> {
            let mut v = Vec::with_capacity(authored.len());
            for j in 0..survey_dim[1] {
                for i in 0..survey_dim[0] {
                    v.push(eval_new_vertex(
                        [i, j],
                        authored[(i + survey_dim[0] * j) as usize],
                        &mip_layout,
                        mip_buf,
                        sun_dir,
                    ));
                }
            }
            v
        };

        let intact_verts = build_verts(&mip);
        // Leeward PBR tank / tree / debris at x = 620 (+108 dm behind the 180 dm ridge; shadow reach ~ 416 dm)
        // at z = 512 (breach lane) and z = 320 (intact flank) must BOTH be crisply shadowed!
        let tank_breach_lane = Vec3::new(620.0, base_ground as f32 + 12.0, 512.0);
        let tree_intact_flank = Vec3::new(620.0, base_ground as f32 + 25.0, 320.0);
        let sunward_unit = Vec3::new(410.0, base_ground as f32 + 8.0, 512.0);
        assert!(
            cast_occludes(&intact_verts, tank_breach_lane, sun_dir),
            "18 m ridge must cast crisp shadow on leeward PBR tank"
        );
        assert!(
            cast_occludes(&intact_verts, tree_intact_flank, sun_dir),
            "18 m ridge must cast crisp shadow on leeward tree"
        );
        assert!(
            !cast_occludes(&intact_verts, sunward_unit, sun_dir),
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

        let breached_verts = build_verts(&mip);
        assert!(
            !cast_occludes(&breached_verts, tank_breach_lane, sun_dir),
            "blasting a breach through the ridge must immediately lower the shadow edge in the breach lane"
        );
        assert!(
            cast_occludes(&breached_verts, tree_intact_flank, sun_dir),
            "intact ridge flank outside the breach must continue casting its full shadow"
        );
    }
}
