//! GPU-only conservative support: rays missing it cannot see a gas cube.
use super::*;

pub(super) struct BoundsPipeline {
    layout: BindGroupLayoutDescriptor,
    pub build: CachedComputePipelineId,
}
impl BoundsPipeline {
    pub fn new(cache: &PipelineCache, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "gas visible bounds",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::COMPUTE,
                (
                    (4, storage_buffer_read_only::<Vec<GpuCell>>(false)),
                    (12, storage_buffer::<Vec<u32>>(false)),
                ),
            ),
        );
        let build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("gas visible bounds".into()),
            layout: vec![layout.clone()],
            shader,
            entry_point: Some("build".into()),
            ..default()
        });
        Self { layout, build }
    }
}

pub(super) struct Bounds {
    pool: Buffer,
    offset: u64,
    groups: [BindGroup; 2],
    key: Option<(u32, u64)>,
}
impl Bounds {
    pub fn new(
        slot: usize,
        gas_pools: &[Buffer; 2],
        bounds_pool: &Buffer,
        pipeline: &BoundsPipeline,
        device: &RenderDevice,
        cache: &PipelineCache,
    ) -> Self {
        let offset = bounds_slice_byte_offset(slot);
        let bounds_binding = BindingResource::Buffer(BufferBinding {
            buffer: bounds_pool,
            offset,
            size: std::num::NonZeroU64::new(24),
        });
        let layout = cache.get_bind_group_layout(&pipeline.layout);
        let groups = std::array::from_fn(|i| {
            device.create_bind_group(
                "gas visible bounds",
                &layout,
                &BindGroupEntries::with_indices((
                    (4, gas_slice_binding(gas_pools, slot, i)),
                    (12, bounds_binding.clone()),
                )),
            )
        });
        Self {
            pool: bounds_pool.clone(),
            offset,
            groups,
            key: None,
        }
    }
    pub fn encode(
        &mut self,
        simulated: u32,
        applied: u64,
        read: usize,
        pipeline: &ComputePipeline,
        encoder: &mut CommandEncoder,
    ) {
        let key = (simulated, applied);
        if self.key == Some(key) {
            return;
        }
        encoder.clear_buffer(&self.pool, self.offset, Some(24));
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("gas visible bounds"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.groups[read], &[]);
        pass.dispatch_workgroups((GAS_CELLS as u32).div_ceil(64), 1, 1);
        self.key = Some(key);
    }
}
