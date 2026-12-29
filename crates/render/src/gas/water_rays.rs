//! Optional opaque reflections past the screen trace. Hardware traversal
//! is used only for the surface meshes. Terrain stays on the live DDA.
use super::*;
use bevy::render::renderer::RenderAdapterInfo;
use std::collections::BTreeMap;

mod geometry;
pub use geometry::{
    Coating, Object, Scene, Surface, MAX_FACES, MAX_INSTANCES, MAX_SCENE_BYTES, MAX_SCENE_FACES,
    REACH,
};

const RAY_SURFACE: &str = include_str!("../ray_surface.wgsl");
const CUTOUT: u32 = 1 << 31;
const MAX_SURFACE_BYTES: u64 = (8 * (2 * MAX_SCENE_FACES + MAX_INSTANCES)) as u64;

/// A disabled variant, a terminal compile error, or a compiled variant
/// without any objects all have a valid stock-water path.
pub(super) fn pipeline_pending(cache: &PipelineCache, id: Option<CachedRenderPipelineId>) -> bool {
    id.is_some_and(|id| {
        matches!(
            cache.get_render_pipeline_state(id),
            CachedPipelineState::Queued | CachedPipelineState::Creating(_)
        )
    })
}

pub fn requested() -> bool {
    super::path_lighting::requested()
        || std::env::var_os("RTS_VOX_RT_WATER").is_some_and(|s| s == "1")
}

pub fn supported(device: &RenderDevice, adapter: &RenderAdapterInfo) -> bool {
    let limits = device.limits();
    bevy::render::settings::Backends::from(adapter.backend)
        == bevy::render::settings::Backends::VULKAN
        && device
            .features()
            .contains(WgpuFeatures::EXPERIMENTAL_RAY_QUERY)
        && limits.max_blas_geometry_count >= 1
        && limits.max_blas_primitive_count >= MAX_FACES as u32
        && limits.max_tlas_instance_count >= MAX_INSTANCES as u32
        && limits.max_acceleration_structures_per_shader_stage >= 1
        && limits.max_bind_groups >= 2
        && limits.max_storage_buffers_per_shader_stage >= 5
        && limits.max_storage_buffer_binding_size >= MAX_SURFACE_BYTES
        && limits.max_buffer_size >= MAX_SURFACE_BYTES
}

// Preserve the regular shaders on other devices. Puddles can be far from
// all water regions. Only a complete land scene can reflect them safely.
pub(super) fn shader(source: &str, objects: &str) -> Option<String> {
    compose_optics(source, objects, super::path_lighting::requested())
}

fn compose_optics(source: &str, objects: &str, land: bool) -> Option<String> {
    const SITE: &str = "// WATER_OBJECT_FALLBACK";
    const PICK: &str = "if ssr.weight<.99 && p.world_quality.x>.5 {
            let lobe=water_mesh_lobe(rd,refl,water_rough,horiz_top,wave,cap_wave*gain,water_fp);
            env_refl=reflect_opaque(pw,lobe.xyz,sun,lobe.w,env_refl);
        }";
    const FILM: &str = "// FILM_OBJECT_FALLBACK";
    const PUDDLE: &str = "if hit.weight<.99 && p.world_quality.x>.5 {
        reflected=reflect_opaque(at,mirror,sun,.19,reflected);
    }";
    if source.matches(SITE).count() != 1 || (land && source.matches(FILM).count() != 1) {
        return None;
    }
    let source = source.replacen(FILM, if land { PUDDLE } else { "" }, 1);
    Some(format!(
        "enable wgpu_ray_query;\n{RAY_SURFACE}\n{objects}\n{}",
        source.replacen(SITE, PICK, 1)
    ))
}

pub(super) fn surface_stages() -> ShaderStages {
    let mut stages = ShaderStages::FRAGMENT;
    if super::path_lighting::requested() {
        stages |= ShaderStages::COMPUTE;
    }
    stages
}

pub(super) fn layout(stage: ShaderStages) -> BindGroupLayoutDescriptor {
    let mut faces = frag_entry(1, storage_buffer_read_only::<Vec<UVec2>>(false));
    faces.visibility = stage;
    BindGroupLayoutDescriptor::new(
        "water reflection objects",
        &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: stage,
                ty: BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            },
            faces,
        ],
    )
}

struct Shape {
    surface: Arc<Surface>,
    blas: Blas,
}

impl Shape {
    fn size(source: &Surface) -> BlasTriangleGeometrySizeDescriptor {
        BlasTriangleGeometrySizeDescriptor {
            vertex_format: VertexFormat::Float32x3,
            vertex_count: source.vertices.len() as u32,
            index_count: source.corners.data().map(|_| (3 * source.len()) as u32),
            index_format: source.corners.data().map(|(_, format)| format),
            flags: if source.masks.is_empty() {
                AccelerationStructureGeometryFlags::OPAQUE
            } else {
                AccelerationStructureGeometryFlags::empty()
            },
        }
    }

    fn upload(
        device: &RenderDevice,
        source: &Arc<Surface>,
    ) -> (
        Self,
        Buffer,
        Option<Buffer>,
        BlasTriangleGeometrySizeDescriptor,
    ) {
        let size = Self::size(source);
        let blas = device.wgpu_device().create_blas(
            &CreateBlasDescriptor {
                label: Some("water mesh"),
                flags: AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: AccelerationStructureUpdateMode::Build,
            },
            BlasGeometrySizeDescriptors::Triangles {
                descriptors: vec![size.clone()],
            },
        );
        let vertices = device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("water vertex positions"),
            contents: bytemuck::cast_slice(&source.vertices),
            usage: BufferUsages::BLAS_INPUT,
        });
        let indices = source.corners.data().map(|(bytes, _)| {
            device.create_buffer_with_data(&BufferInitDescriptor {
                label: Some("ray mesh indices"),
                contents: bytes,
                usage: BufferUsages::BLAS_INPUT,
            })
        });
        (
            Self {
                surface: source.clone(),
                blas,
            },
            vertices,
            indices,
            size,
        )
    }
}

#[derive(Default)]
struct Objects {
    previous: Scene,
    meshes: BTreeMap<usize, Shape>,
    // Retain the handles as well as the group until the scene changes.
    current: Option<Bound>,
    peak_bucket: usize,
    instance_bucket: usize,
}

struct Bound {
    group: BindGroup,
    _tlas: Tlas,
    faces: Buffer,
}

fn mesh_id(surface: &Arc<Surface>) -> usize {
    // All keys retain an owning Arc for their entire lifetime.
    Arc::as_ptr(surface) as usize
}

impl Objects {
    fn prepare(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        layout: &BindGroupLayout,
        scene: &Scene,
    ) {
        if self.previous.same_snapshot(scene) {
            return;
        }
        let objects = &scene.0;
        if (objects.is_empty() && !scene.1) || objects.len() > MAX_INSTANCES {
            *self = Self {
                previous: scene.clone(),
                ..default()
            };
            return;
        }

        // Recreate only shapes that were replaced by damage or an LOD
        // change. The remaining BLASes are referenced directly. Wgpu 29
        // rebuilds even with PreferUpdate, so keep a static TLAS intact.
        let mut offsets = BTreeMap::<usize, u32>::new();
        let mut rows = objects.len();
        let mut faces = 0;
        let mut bytes = 0;
        let mut indexed = 0;
        for object in objects.iter() {
            if let std::collections::btree_map::Entry::Vacant(slot) =
                offsets.entry(mesh_id(&object.surface))
            {
                let mesh = &object.surface;
                let cutout = !mesh.masks.is_empty();
                let size = mesh.payload_bytes();
                if mesh.len() > MAX_FACES
                    || mesh.len() > MAX_SCENE_FACES - faces
                    || size > MAX_SCENE_BYTES - bytes
                    || (cutout && mesh.masks.len() != mesh.len())
                {
                    faces = MAX_SCENE_FACES + 1;
                    break;
                }
                slot.insert(rows as u32 | if cutout { CUTOUT } else { 0 });
                rows += mesh.len() + mesh.masks.len();
                faces += mesh.len();
                bytes += size;
                if mesh.corners.data().is_some() {
                    indexed += mesh.len();
                }
            }
        }
        if faces > MAX_SCENE_FACES {
            *self = Self {
                previous: scene.clone(),
                ..default()
            };
            return;
        }
        self.meshes.retain(|id, _| offsets.contains_key(id));
        let geometry_changed = self.previous.0.len() != objects.len()
            || self
                .previous
                .0
                .iter()
                .zip(objects.iter())
                .any(|(a, b)| !Arc::ptr_eq(&a.surface, &b.surface) || a.tint != b.tint);
        let mut fresh = Vec::new();
        let mut tlas = device.wgpu_device().create_tlas(&CreateTlasDescriptor {
            label: Some("water instances"),
            flags: AccelerationStructureFlags::PREFER_FAST_BUILD,
            update_mode: AccelerationStructureUpdateMode::Build,
            max_instances: objects.len().max(1) as u32,
        });
        for (i, o) in objects.iter().enumerate() {
            let id = mesh_id(&o.surface);
            let shape = self.meshes.entry(id).or_insert_with(|| {
                let (shape, vertices, indices, size) = Shape::upload(device, &o.surface);
                fresh.push((id, vertices, indices, size));
                shape
            });
            tlas[i] = Some(TlasInstance::new(&shape.blas, o.transform, i as u32, 0xff));
        }
        let entries: Vec<_> = fresh
            .iter()
            .map(|(id, buffer, indices, size)| BlasBuildEntry {
                blas: &self.meshes[id].blas,
                geometry: BlasGeometries::TriangleGeometries(vec![BlasTriangleGeometry {
                    size,
                    vertex_buffer: buffer,
                    first_vertex: 0,
                    vertex_stride: 12,
                    index_buffer: indices.as_deref(),
                    first_index: indices.as_ref().map(|_| 0),
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }]),
            })
            .collect();

        let mut cmd = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("water ray scene"),
        });
        cmd.build_acceleration_structures(&entries, [&tlas]);
        queue.submit([cmd.finish()]);

        // Pure transform updates reuse all triangle attributes on the GPU.
        let data = if let Some(active) = self.current.as_ref().filter(|_| !geometry_changed) {
            active.faces.clone()
        } else {
            let mut rows = vec![[0u32; 2]; rows.max(1)];
            for (i, o) in objects.iter().enumerate() {
                rows[i] = [offsets[&mesh_id(&o.surface)], o.tint];
            }
            for (id, base) in offsets {
                let mesh = &self.meshes[&id].surface;
                let offset = (base & !CUTOUT) as usize;
                if mesh.masks.is_empty() {
                    rows[offset..offset + mesh.len()].copy_from_slice(&mesh.faces);
                } else {
                    for (dst, (face, mask)) in rows[offset..]
                        .chunks_exact_mut(2)
                        .zip(mesh.faces.iter().zip(&mesh.masks))
                    {
                        dst.copy_from_slice(&[*face, *mask]);
                    }
                }
            }
            device.create_buffer_with_data(&BufferInitDescriptor {
                label: Some("water triangle attributes"),
                contents: bytemuck::cast_slice(&rows),
                usage: BufferUsages::STORAGE,
            })
        };
        let group = device.create_bind_group(
            "water reflection objects",
            layout,
            &[
                BindGroupEntry {
                    binding: 0,
                    resource: tlas.as_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: data.as_entire_binding(),
                },
            ],
        );
        // Record the high-water marks separately. A landscape full of
        // repeated boulders can cross the old 4096-instance ceiling
        // without adding a single new triangle to the BLASes.
        let bucket = faces / (MAX_FACES / 4);
        let instances = objects.len() / 4096;
        if self.current.is_none() || bucket > self.peak_bucket || instances > self.instance_bucket {
            self.peak_bucket = self.peak_bucket.max(bucket);
            self.instance_bucket = self.instance_bucket.max(instances);
            println!(
                "RT_WATER prepared instances={} shapes={} triangles={} masked_triangles={} indexed={indexed} input_bytes={bytes}",
                objects.len(),
                self.meshes.len(),
                faces,
                rows - objects.len() - faces
            );
        }
        self.current = Some(Bound {
            group,
            _tlas: tlas,
            faces: data,
        });
        self.previous = scene.clone();
    }
}

pub(super) struct Pass {
    variants: Variants<RenderPipeline, GasSpecializer>,
    layout: BindGroupLayoutDescriptor,
    objects: Objects,
    first: std::sync::atomic::AtomicBool,
}

impl Pass {
    pub(super) fn new(
        device: &RenderDevice,
        adapter: &RenderAdapterInfo,
        standard: &RenderPipelineDescriptor,
        shader: Option<&Handle<Shader>>,
    ) -> Option<Self> {
        let shader = shader?;
        if !supported(device, adapter) {
            println!("RT_WATER disabled reason=unsupported_device");
            return None;
        }
        let layout = layout(surface_stages());
        let mut desc = standard.clone();
        desc.label = Some("water with offscreen opaque reflections".into());
        desc.layout.push(layout.clone());
        desc.fragment.as_mut()?.shader = shader.clone();
        Some(Self {
            variants: Variants::new(GasSpecializer, desc),
            layout,
            objects: default(),
            first: std::sync::atomic::AtomicBool::new(true),
        })
    }

    pub(super) fn prepare(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        input: &GasInput,
    ) {
        self.objects.prepare(
            device,
            queue,
            &cache.get_bind_group_layout(&self.layout),
            &input.water_objects,
        );
    }

    pub(super) fn specialize(
        &mut self,
        cache: &PipelineCache,
        key: Key,
    ) -> Result<CachedRenderPipelineId, BevyError> {
        self.variants.specialize(cache, key)
    }

    // All ray effects consume exactly the same geometry from this frame.
    // Accessing it from compute does not imply a rendered water pixel.
    pub(super) fn path_binding(&self) -> Option<&BindGroup> {
        self.objects.current.as_ref().map(|b| &b.group)
    }

    pub(super) fn binding(&self) -> Option<&BindGroup> {
        if self.objects.previous.0.is_empty() {
            return None;
        }
        let bound = self.objects.current.as_ref()?;
        if self.first.swap(false, std::sync::atomic::Ordering::Relaxed) {
            println!(
                "RT_WATER pass=hardware_ray_query instances={} shapes={}",
                self.objects.previous.0.len(),
                self.objects.meshes.len()
            );
        }
        Some(&bound.group)
    }
}

#[cfg(test)]
mod tests;
