use super::*;
use bevy::{
    asset::RenderAssetUsages,
    render::{
        pipelined_rendering::PipelinedRenderingPlugin,
        settings::{Backends, WgpuSettings},
        RenderPlugin,
    },
    window::ExitCondition,
    winit::WinitPlugin,
};

const OBJECTS: &str = include_str!("../../water_objects.wgsl");

fn tri() -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![[-2., -2., 0.], [2., -2., 0.], [0., 2., 0.]],
    );
    m
}

fn triangle() -> Arc<Surface> {
    Surface::read(&tri()).unwrap()
}

fn fan() -> Mesh {
    // The first face crosses the test ray. The adjacent faces share
    // positions with it across independent painted vertices.
    let mut m = tri();
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [-2., -2., 0.],
            [2., -2., 0.],
            [0., 2., 0.],
            [-0., 2., -0.],
            [2., -2., 0.],
            [3., 2., 0.],
            [3., 2., 0.],
            [2., -2., 0.],
            [3., 0., 0.],
        ],
    );
    m
}

#[test]
fn welding_preserves_winding_paint_and_odd_index_counts() {
    use geometry::Corners;
    let mut mesh = fan();
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_COLOR,
        [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .flat_map(|c| [c.extend(1.).to_array(); 3])
            .collect::<Vec<_>>(),
    );
    let s = Surface::read(&mesh).unwrap();
    let Corners::Small(ref ids) = s.corners else {
        panic!("expected shared positions")
    };
    assert_eq!(ids, &[0, 1, 2, 2, 1, 3, 3, 1, 4]);
    assert_eq!(s.vertices.len(), 5);
    assert_eq!(s.payload_bytes(), 5 * 12 + 20 + 3 * 8); // nine u16 + two padding bytes
    assert_eq!(
        s.faces,
        [
            [0x147f0000, 0xff],
            [0x147f0000, 0xff00],
            [0x147f0000, 0xff0000]
        ]
    );
    let desc = Shape::size(&s);
    assert_eq!(desc.index_count, Some(9));
    assert_eq!(desc.index_format, Some(IndexFormat::Uint16));
    let raw = triangle();
    assert_eq!(Shape::size(&raw).index_count, None);
    assert_eq!(raw.payload_bytes(), 44);
}

#[test]
fn large_surfaces_never_truncate_the_last_corner() {
    // 65537 positions including the shared pivot. Deliberately keep
    // the last triangle above the Uint16 boundary.
    let mut m = tri();
    let mut pts = vec![[0., 0., 0.]];
    pts.extend((0..65536).map(|i| [i as f32, 1., 0.]));
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pts);
    m.insert_indices(bevy::mesh::Indices::U32(
        (1..65536).flat_map(|i| [0, i, i + 1]).collect(),
    ));
    let s = Surface::read(&m).unwrap();
    let geometry::Corners::Large(ref ids) = s.corners else {
        panic!("high corner id must fit")
    };
    assert_eq!(ids.last(), Some(&65536));
    assert_eq!(s.len(), 65535);
    assert_eq!(Shape::size(&s).index_format, Some(IndexFormat::Uint32));
    assert!(s.payload_bytes() < 44 * s.len());
}

#[test]
fn missing_or_degenerate_faces_do_not_shift_the_hardware_primitive_index() {
    use bevy::mesh::Indices;
    let mut m = tri();
    m.insert_indices(Indices::U16(vec![1, 0, 1, 1, 2, 0]));
    let surface = Surface::read(&m).unwrap();
    assert_eq!(surface.len(), 1);
    assert_eq!(
        surface.vertices,
        [[2., -2., 0.], [0., 2., 0.], [-2., -2., 0.]]
    );
    assert_eq!(surface.faces[0], [0x147f0000, 0x00ffffff]);
    m.insert_indices(Indices::U32(vec![0, 1, 23]));
    assert!(Surface::read(&m).is_none());
    m.insert_indices(Indices::U32(vec![0, 1, 2, 2]));
    assert!(Surface::read(&m).is_none());
    m.insert_indices(Indices::U32(vec![0, 1, 2]));
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![[f32::NAN, 0., 0.], [1., 0., 0.], [0., 1., 0.]],
    );
    assert!(Surface::read(&m).is_none());
    assert!(Object::new(
        surface,
        &GlobalTransform::from(Transform::from_scale(Vec3::ZERO)),
        Vec3::ONE
    )
    .is_none());
}

#[test]
fn reflected_poses_store_real_affine_rows_and_share_only_unchanged_scenes() {
    let mut scene = Scene::default();
    let surface = triangle();
    let pose = Transform::from_xyz(8., 6., 5.).with_scale(Vec3::new(2., 3., 4.));
    let instance = Object::new(surface.clone(), &GlobalTransform::from(pose), Vec3::ONE).unwrap();
    assert_eq!(
        instance.transform,
        [2., 0., 0., 8., 0., 3., 0., 6., 0., 0., 4., 5.]
    );
    scene.set(vec![instance.clone()]);
    let first = scene.clone();
    scene.set(vec![instance]);
    assert!(Arc::ptr_eq(&first.0, &scene.0));
    scene.set(vec![Object::new(
        surface,
        &GlobalTransform::from(pose),
        Vec3::Y,
    )
    .unwrap()]);
    assert!(!Arc::ptr_eq(&first.0, &scene.0));
    scene.set(Vec::new());
    assert!(scene.0.is_empty());
}

fn cutout_mesh() -> Mesh {
    let mut m = tri();
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0., 0.], [1., 0.], [0.5, 1.]]);
    m
}

#[test]
fn cutout_cells_sample_real_alpha_and_skip_transparent_primitives() {
    let read = |uv: Vec2| Coating::diffuse(if uv.x >= 0.5 { Vec3::Y } else { Vec3::X });
    let s = Surface::read_cutout(&cutout_mesh(), 0.5, read, |p| p.x).unwrap();
    assert_eq!(s.faces[0][1].to_le_bytes(), [0, 255, 0, 0]);
    let mask = s.masks[0];
    assert_eq!(mask[0].count_ones() + mask[1].count_ones(), 36);
    // Each upright and inverted centroid must address exactly its own bit.
    let mut found = 0u64;
    let mut n = 0;
    for y in 0..8 {
        for x in 0..(8 - y) {
            for inv in 0..=u32::from(x + y < 7) {
                let d = if inv == 0 { 1. / 3. } else { 2. / 3. };
                let p = Vec2::new(x as f32 + d, y as f32 + d);
                let j = (p.y as u32).min(7);
                let i = (p.x as u32).min(7 - j);
                let reverse = i + j < 7 && (p.x.fract() + p.y.fract() > 1.);
                let bit = j * (16 - j) + i * 2 + u32::from(reverse);
                assert_eq!(bit, n);
                found |= 1u64 << bit;
                let b = mask[(bit >> 5) as usize] & (1u32 << (bit & 31)) != 0;
                // The exact UV test 2*u + v >= 1 in units of 1/24.
                let d = inv + 1;
                assert_eq!(b, 2 * (3 * x + d) + 3 * y + d >= 24);
                n += 1;
            }
        }
    }
    assert_eq!(found, u64::MAX);
    let solid = Surface::read_cutout(&cutout_mesh(), 1., read, |_| 1.).unwrap();
    assert_eq!(solid.masks[0], [u32::MAX; 2]);
    assert!(Surface::read_cutout(&tri(), 0.5, read, |_| 1.).is_none());
    assert!(Surface::read_cutout(&cutout_mesh(), 0.5, read, |_| f32::NAN).is_none());
    assert!(Surface::read_cutout(&cutout_mesh(), -1., read, |_| 1.).is_none());
    let mut m = cutout_mesh();
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [-2., -2., 1.],
            [2., -2., 1.],
            [0., 2., 1.],
            [-2., -2., 2.],
            [2., -2., 2.],
            [0., 2., 2.],
        ],
    );
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.8, 0.]; 6]);
    m.insert_attribute(
        Mesh::ATTRIBUTE_COLOR,
        vec![
            [1., 1., 1., 0.],
            [1., 1., 1., 0.],
            [1., 1., 1., 0.],
            [1., 1., 1., 1.],
            [1., 1., 1., 1.],
            [1., 1., 1., 1.],
        ],
    );
    let s = Surface::read_cutout(&m, 0.5, read, |p| p.x).unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s.vertices[0][2], 2.);
    assert_eq!(s.masks, vec![[u32::MAX; 2]]);
}

fn kernel() -> String {
    let prefix = OBJECTS.split_once("fn reflect_opaque(").unwrap().0;
    let compute = r#"
@group(0) @binding(0) var<storage,read_write> output:array<vec4<f32>>;
fn safe_direction(p:vec3<f32>)->vec3<f32>{return normalize(p);}
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id:vec3<u32>){
    let h=trace_opaque(vec3(f32(id.x)*6.,0.,0.),vec3(0.,0.6,0.8));
    output[id.x*2u]=vec4(h.t,h.normal);
    let blocker = ray_surface(vec3(f32(id.x)*6.,0.,0.),vec3(0.,0.6,0.8),1.5,600.,true);
    let same = blocker.t >= 0. && ((h.t > 0.) == (blocker.t > 0.));
    output[id.x*2u+1u]=vec4(h.material.albedo,select(0.,1.,same));
}
"#;
    format!("enable wgpu_ray_query;\n{RAY_SURFACE}\n{prefix}\n{compute}")
}

#[test]
fn one_water_ray_keeps_wake_direction_and_mip_filtered_energy_through_ssr_handover() {
    // The main colour still uses the full normal. Only the mesh leg
    // integrates capillary slopes, including beyond the old 0.28 cut.
    let src = include_str!("../../water_optics.wgsl");
    assert!(src.contains("trace_water_ssr(pw,refl,rd,size,dims,water_rough)"));
    assert!(src.contains("let mean_wave=wave-fine;"));
    assert!(src.contains("water_slope_roughness(water_fp,dot(mean_wave,mean_wave)+dot(fine,fine))"));
    assert!(src.contains("env_refl=mix(env_refl,ssr.rgb,ssr.weight);"));
    let base = 0.062_f32.powi(2) + 0.1 * 0.024;
    let alpha = |slope2: f32| (base + 0.32 * slope2).clamp(0.004, 0.45);
    for target_roughness in [0.08_f32, 0.35, 0.55] {
        let wake = ((target_roughness * target_roughness - base) / 0.32).sqrt();
        for cap in [0., 0.005_f32, 0.024] {
            let (a, b) = (wake + cap, wake - cap);
            let rough = alpha(wake * wake + cap * cap).sqrt();
            assert!((rough.powi(2) - 0.5 * (alpha(a * a) + alpha(b * b))).abs() < 1e-6);
            assert!((rough - target_roughness).abs() < 0.002);
            let smooth_ray = |s: f32| 2. * s / (1. + s * s);
            assert!((smooth_ray(a - cap) - smooth_ray(b + cap)).abs() < 1e-5);
            for ssr in [0_f32, 0.2, 0.5, 0.85, 1.] {
                let blend = |probe: f32| (1. - ssr) * probe + ssr * 0.25;
                let diff = blend(smooth_ray(a - cap)) - blend(smooth_ray(b + cap));
                assert!(diff.abs() < 1e-5);
            }
        }
    }
}

#[test]
fn optional_water_compiles_alongside_the_normal_16_sampled_texture_pass() {
    use bevy::shader::{Shader, ShaderCache, ValidateShader};
    let standard = [
        include_str!("../../terrain_common.wgsl"),
        include_str!("../../terrain_surface.wgsl"),
        &shadows::source(include_str!("../../mesh_shadows.wgsl")),
        include_str!("../../voxel_gi_common.wgsl"),
        include_str!("../../world_irradiance.wgsl"),
        include_str!("../../water_pass.wgsl"),
        include_str!("../../water_optics.wgsl"),
    ]
    .join("\n");
    assert!(!standard.contains("rayQueryInitialize"));
    assert!(shader("", OBJECTS).is_none());
    assert!(OBJECTS.contains(&format!("const WATER_RAY_REACH:f32 = {REACH}.;")));
    let active = compose_optics(&standard, OBJECTS, false).unwrap();
    let landscape = compose_optics(&standard, OBJECTS, true).unwrap();
    assert_eq!(standard.matches("water_mesh_lobe(").count(), 1); // no call
    assert_eq!(active.matches("water_mesh_lobe(").count(), 2);
    assert_eq!(landscape.matches("water_mesh_lobe(").count(), 2);
    assert!(active.contains("env_refl=reflect_opaque("));
    assert!(!active.contains("reflected=reflect_opaque("));
    assert!(landscape.contains("reflected=reflect_opaque("));
    assert!(landscape.contains("pt_mesh_surface(hit.tint,hit.face)"));
    assert!(landscape.contains("pt_response(mat,n,-ray,sun)"));
    let old = standard.replace("// FILM_OBJECT_FALLBACK", "");
    assert!(compose_optics(&old, OBJECTS, true).is_none());
    assert!(compose_optics(&old, OBJECTS, false).is_some());
    let mut cache = ShaderCache::<(), ()>::new(
        (),
        WgpuFeatures::EXPERIMENTAL_RAY_QUERY,
        DownlevelFlags::all(),
        |_, _, _| Ok(()),
    );
    for (i, (path, src)) in [
        ("reflect.wgsl", active),
        ("reflect_film.wgsl", landscape),
        ("water_ray_probe.wgsl", kernel()),
    ]
    .into_iter()
    .enumerate()
    {
        let m = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        assert_eq!(
            m.global_variables
                .iter()
                .filter(|(_, v)| v.binding.as_ref().is_some_and(|b| b.group == 1))
                .count(),
            2
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x728a7000 + i as u128),
        };
        let mut candidate = Shader::from_wgsl(src, path);
        candidate.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, candidate);
        cache
            .get(i, id, &[])
            .unwrap_or_else(|e| panic!("{path}: {e:?}"));
    }
}

#[test]
#[ignore = "requires a Vulkan adapter with experimental ray queries"]
fn reflected_triangle_moves_reuses_blas_and_retires_on_vulkan() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                render_creation: WgpuSettings {
                    backends: Some(Backends::VULKAN),
                    ..default()
                }
                .into(),
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<PipelinedRenderingPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    );
    while app.plugins_state() == bevy::app::PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();

    let probe = app
        .world_mut()
        .resource_mut::<Assets<Shader>>()
        .add(Shader::from_wgsl(kernel(), "mirror_probe.wgsl"));
    let world = app.sub_app(RenderApp).world();
    let device = world.resource::<RenderDevice>().clone();
    let queue = world.resource::<RenderQueue>().clone();
    let cache = world.resource::<PipelineCache>();
    let adapter = world.resource::<RenderAdapterInfo>();
    assert!(
        supported(&device, adapter),
        "missing ray support: {} {:?} {:?}",
        adapter.name,
        device.features(),
        device.limits()
    );
    let target_layout = BindGroupLayoutDescriptor::new(
        "probe",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (storage_buffer::<Vec<Vec4>>(false),),
        ),
    );
    let scene_layout = layout(ShaderStages::COMPUTE);
    let id = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        layout: vec![target_layout.clone(), scene_layout.clone()],
        shader: probe,
        entry_point: Some("probe".into()),
        ..default()
    });
    for _ in 0..8 {
        app.update();
    }
    let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
    let pipeline = cache.get_compute_pipeline(id).expect("water ray pipeline");
    let bytes = 3 * 32;
    let buffer = |usage| {
        device.create_buffer(&BufferDescriptor {
            label: None,
            size: bytes,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let staging = buffer(BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let target = device.create_bind_group(
        "probe",
        &cache.get_bind_group_layout(&target_layout),
        &BindGroupEntries::single(output.as_entire_binding()),
    );
    let bind = cache.get_bind_group_layout(&scene_layout);
    let read = |objects: &Objects, expected: [Vec3; 3]| {
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &target, &[]);
            pass.set_bind_group(1, &objects.current.as_ref().unwrap().group, &[]);
            pass.dispatch_workgroups(3, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
        queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        {
            let data = slice.get_mapped_range();
            for (hit, tint) in bytemuck::cast_slice::<u8, f32>(&data)
                .chunks_exact(8)
                .zip(expected)
            {
                let want = if tint == Vec3::ZERO {
                    Vec4::ZERO
                } else {
                    Vec4::new(10., 0., 0., -1.)
                };
                assert!(
                    Vec4::from_slice(hit).abs_diff_eq(want, 1e-4),
                    "unexpected geometry {hit:?}"
                );
                assert!(
                    Vec4::from_slice(&hit[4..]).abs_diff_eq(tint.extend(1.), 1e-4),
                    "unexpected colour {hit:?}"
                );
            }
        }
        staging.unmap();
    };
    let mut objects = Objects::default();
    let mut scene = Scene::default();
    let surface = Surface::read(&fan()).unwrap();
    assert_eq!(Shape::size(&surface).index_count, Some(9));
    let instance = |x, color| {
        Object::new(
            surface.clone(),
            &GlobalTransform::from(Transform::from_xyz(x, 6., 8.)),
            color,
        )
        .unwrap()
    };
    // Two poses of one BLAS with different materials. The middle ray
    // stays blue as the red object moves from left to right.
    scene.set(vec![instance(0., Vec3::X), instance(6., Vec3::Z)]);
    objects.prepare(&device, &queue, &bind, &scene);
    read(&objects, [Vec3::X, Vec3::Z, Vec3::ZERO]);
    let first = objects.current.as_ref().unwrap();
    let id = first.faces.id();
    let group = first.group.id();
    assert_eq!(objects.meshes.len(), 1);
    objects.prepare(&device, &queue, &bind, &scene);
    assert_eq!(group, objects.current.as_ref().unwrap().group.id());
    scene.set(vec![instance(12., Vec3::X), instance(6., Vec3::Z)]);
    objects.prepare(&device, &queue, &bind, &scene);
    assert_eq!(id, objects.current.as_ref().unwrap().faces.id());
    assert_eq!(objects.meshes.len(), 1);
    read(&objects, [Vec3::ZERO, Vec3::Z, Vec3::X]);
    // A masked triangle admits the left ray through its open half,
    // blocks the middle ray, and reveals an opaque blue object behind
    // a nearer cutout. Reuse one BLAS with three instance transforms.
    let leaf =
        Surface::read_cutout(&cutout_mesh(), 0.5, |_| Coating::diffuse(Vec3::Y), |p| p.x).unwrap();
    let crown = |x: f32, scale: f32| {
        Object::new(
            leaf.clone(),
            &GlobalTransform::from(Transform::from_xyz(x, 6. * scale, 8. * scale)),
            Vec3::ONE,
        )
        .unwrap()
    };
    scene.set(vec![
        crown(0.65, 1.),
        crown(5.35, 1.),
        crown(12.65, 0.5),
        instance(12., Vec3::Z),
    ]);
    objects.prepare(&device, &queue, &bind, &scene);
    assert_eq!(objects.meshes.len(), 2);
    read(&objects, [Vec3::ZERO, Vec3::Y, Vec3::Z]);
    scene.set(vec![instance(6., Vec3::Y)]);
    objects.prepare(&device, &queue, &bind, &scene);
    read(&objects, [Vec3::ZERO, Vec3::Y, Vec3::ZERO]);
    scene.set(Vec::new());
    objects.prepare(&device, &queue, &bind, &scene);
    assert!(objects.current.is_none() && objects.meshes.is_empty());
    scene.terrain_only();
    objects.prepare(&device, &queue, &bind, &scene);
    read(&objects, [Vec3::ZERO; 3]);
    assert!(objects.meshes.is_empty());
    scene.set(Vec::new());
    objects.prepare(&device, &queue, &bind, &scene);
    assert!(objects.current.is_none());
}

#[test]
fn material_samples_follow_each_indexed_triangle() {
    use bevy::mesh::Indices;
    let mut m = tri();
    m.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.9f32, 0.1], [0.8, 0.4], [0.95, 0.9]],
    );
    m.insert_indices(Indices::U16(vec![1, 0, 2]));
    let surface =
        Surface::read_painted(&m, |p| if p.x > 0.75 { Vec3::Y } else { Vec3::X }).unwrap();
    assert_eq!(surface.faces[0][1].to_le_bytes(), [0, 255, 0, 0]);
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[f32::NAN, 0.]; 3]);
    assert!(Surface::read_painted(&m, |_| Vec3::X).is_none());
}

#[test]
fn secondary_material_packing_reserves_zero_for_missing_data() {
    let coat = Coating {
        rgb: Vec3::new(1., 0.25, 0.),
        roughness: 0.25,
        metallic: 0.7,
        emission: 4.,
    };
    let mut m = tri();
    let s = Surface::read_coated(&m, coat, |_| unreachable!()).unwrap();
    let [n, rgb] = s.faces[0];
    assert_eq!(n >> 24, 8 | (5 << 5));
    assert_eq!(n & 0x00ff_ffff, 0x007f0000);
    assert_eq!(rgb.to_le_bytes(), [255, 128, 0, 128]);
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.4f32, 0.2]; 3]);
    let high = Surface::read_coated(&m, coat, |_| Coating {
        emission: 999.,
        roughness: 0.,
        metallic: 0.,
        ..coat
    })
    .unwrap();
    assert_eq!(high.faces[0][0] >> 24, 1);
    assert_eq!(high.faces[0][1] >> 24, 255);
    assert!(Surface::read_coated(&m, coat, |_| Coating {
        metallic: f32::NAN,
        ..coat
    })
    .is_none());
}
