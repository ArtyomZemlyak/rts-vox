//! Nearest finite-volume water boundary. The opaque depth attachment is
//! never written here. Reuse unchanged batches through extraction and resize.
use crate::gas::GasParams;
use bevy::{
    prelude::*,
    render::{
        render_resource::*,
        renderer::{RenderContext, RenderDevice, RenderQueue},
    },
};
use std::{collections::BTreeMap, sync::Arc};

pub type Regions = BTreeMap<[u32; 3], Arc<Vec<[f32; 4]>>>;
struct Batch {
    source: Arc<Vec<[f32; 4]>>,
    vertices: Buffer,
    capacity: u64,
    quads: u32,
    cached_group: Option<([BufferId; 2], BindGroup)>,
}

pub(crate) struct WaterDepth {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
    batches: BTreeMap<[u32; 3], Batch>,
    pub view: TextureView,
    size: Extent3d,
}

fn depth(device: &RenderDevice, size: Extent3d) -> TextureView {
    device
        .create_texture(&TextureDescriptor {
            label: Some("nearest water interface"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Depth32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&TextureViewDescriptor::default())
}

impl WaterDepth {
    pub fn new(device: &RenderDevice, cache: &PipelineCache, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "water interface",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::VERTEX,
                (
                    (3, binding_types::uniform_buffer::<GasParams>(false)),
                    (5, binding_types::storage_buffer_read_only::<Vec<u32>>(false)),
                    (
                        22,
                        binding_types::storage_buffer_read_only::<Vec<Vec4>>(false),
                    ),
                ),
            ),
        );
        let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some("water interface".into()),
            layout: vec![layout.clone()],
            vertex: VertexState {
                shader,
                entry_point: Some("water_vertex".into()),
                ..default()
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Greater),
                stencil: default(),
                bias: default(),
            }),
            ..default()
        });
        let size = Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        Self {
            layout,
            pipeline,
            batches: default(),
            view: depth(device, size),
            size,
        }
    }

    pub fn prepare(&mut self, device: &RenderDevice, queue: &RenderQueue, regions: &Regions) {
        self.batches.retain(|key, _| regions.contains_key(key));
        for (&key, source) in regions {
            if self
                .batches
                .get(&key)
                .is_some_and(|b| Arc::ptr_eq(source, &b.source))
            {
                continue;
            }
            let bytes = bytemuck::cast_slice(source.as_slice());
            if bytes.is_empty() {
                self.batches.remove(&key);
                continue;
            }
            let needed = bytes.len() as u64;
            let quads = (source.len() / 4) as u32;
            if let Some(existing) = self.batches.get_mut(&key) {
                if needed <= existing.capacity {
                    queue.write_buffer(&existing.vertices, 0, bytes);
                    existing.source = source.clone();
                    existing.quads = quads;
                    continue;
                }
            }
            let capacity = needed.next_power_of_two().max(4096);
            let vertices = device.create_buffer(&BufferDescriptor {
                label: Some("water region corners"),
                size: capacity,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&vertices, 0, bytes);
            self.batches.insert(
                key,
                Batch {
                    source: source.clone(),
                    vertices,
                    capacity,
                    quads,
                    cached_group: None,
                },
            );
        }
    }

    pub fn draw(
        &mut self,
        ctx: &mut RenderContext,
        cache: &PipelineCache,
        params: &UniformBuffer<GasParams>,
        terrain: &Buffer,
        size: Extent3d,
    ) {
        let wet = params.get().world_quality.w > 0.5;
        let wanted = if wet {
            size
        } else {
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            }
        };
        if wanted != self.size {
            self.view = depth(ctx.render_device(), wanted);
            self.size = wanted;
        }
        if !wet {
            return;
        }
        let Some(pipeline) = cache.get_render_pipeline(self.pipeline) else {
            return;
        };
        let (Some(params_buf), Some(params_binding)) = (params.buffer(), params.binding()) else {
            return;
        };
        let ids = [params_buf.id(), terrain.id()];
        let layout = cache.get_bind_group_layout(&self.layout);
        let device = ctx.render_device().clone();
        for batch in self.batches.values_mut() {
            if batch.cached_group.as_ref().is_none_or(|(k, _)| *k != ids) {
                let group = device.create_bind_group(
                    "water region",
                    &layout,
                    &BindGroupEntries::with_indices((
                        (3, params_binding.clone()),
                        (5, terrain.as_entire_binding()),
                        (22, batch.vertices.as_entire_binding()),
                    )),
                );
                batch.cached_group = Some((ids, group));
            }
        }
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("water interface"),
                color_attachments: &[],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &self.view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(0.),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(pipeline);
        for batch in self.batches.values() {
            let (_, group) = batch.cached_group.as_ref().expect("cached water bind group");
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..6, 0..batch.quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absorption_preserves_shallow_bed_and_reddens_the_loss() {
        let transmission = |d: f32| Vec3::new(-0.96 * d, -0.39 * d, -0.19 * d).exp();
        let shallow = transmission(0.4);
        let deep = transmission(3.0);
        assert!(shallow.abs_diff_eq(Vec3::new(0.681, 0.856, 0.927), 0.001));
        assert!(deep.cmplt(shallow).all() && deep.x < deep.y && deep.y < deep.z);
    }

    #[test]
    fn water_pass_and_gas_display_wgsl_validate_in_naga_within_hardware_slots() {
        use bevy::shader::{Shader, ShaderCache, ValidateShader};
        let common = format!(
            "{}\n{}",
            include_str!("terrain_common.wgsl"),
            include_str!("terrain_surface.wgsl"),
        );
        let sampling = include_str!("gas_sampling.wgsl");
        let gi_common = include_str!("voxel_gi_common.wgsl");
        let world_irradiance = include_str!("world_irradiance.wgsl");
        let shadows = crate::gas::shadows::source(include_str!("mesh_shadows.wgsl"));

        let water_src = format!(
            "{common}\n{shadows}\n{gi_common}\n{world_irradiance}\n{}\n{}",
            include_str!("water_pass.wgsl"),
            include_str!("water_optics.wgsl"),
        );
        let display_src = format!("{common}\n{sampling}\n{}", include_str!("gas_display.wgsl"));

        // Verify hardware resource slot budgets (<= 16 sampled textures, <= 8 storage buffers).
        let count_bindings = |src: &str| -> (usize, usize) {
            let mut tex = 0usize;
            let mut ssbo = 0usize;
            for line in src.lines() {
                let code = line.split("//").next().unwrap_or("");
                if code.contains("@binding(") {
                    if code.contains("var<storage") {
                        ssbo += 1;
                    } else if code.contains(":texture_") || code.contains(": texture_") {
                        tex += 1;
                    }
                }
            }
            (tex, ssbo)
        };
        let (water_tex, water_ssbo) = count_bindings(&water_src);
        assert!(
            water_tex <= 16 && water_ssbo <= 8,
            "water_pass.wgsl exceeded hardware limits: tex={water_tex}/16 ssbo={water_ssbo}/8"
        );
        let (disp_tex, disp_ssbo) = count_bindings(&display_src);
        assert!(
            disp_tex <= 16 && disp_ssbo <= 8,
            "gas_display.wgsl exceeded hardware limits: tex={disp_tex}/16 ssbo={disp_ssbo}/8"
        );

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        for (idx, (name, src)) in [
            ("water_pass.wgsl", water_src),
            ("gas_display.wgsl", display_src),
        ]
        .into_iter()
        .enumerate()
        {
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x74B3_1000 + idx as u128),
            };
            let mut shader = Shader::from_wgsl(src, name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache
                .get(idx, id, &[])
                .unwrap_or_else(|e| panic!("{name} failed Naga validation: {e:?}"));
        }
    }
}
