//! Real Vulkan readback. A sparse edit and the two production ray queries
//! occupy one command buffer. No redraw or frame of settling is permitted.
use super::*;
use bevy::{
    render::{
        pipelined_rendering::PipelinedRenderingPlugin,
        settings::{Backends, WgpuSettings},
        RenderPlugin,
    },
    window::ExitCondition,
    winit::WinitPlugin,
};

const PROBE: &str = r#"
@group(0) @binding(8) var<storage,read_write> probes:array<vec4<f32>>;
@compute @workgroup_size(10,10)
fn probe(@builtin(global_invocation_id) id:vec3<u32>) {
    let point=vec2(8.0)+(vec2<f32>(id.xy)+vec2(0.5))*0.16;
    let eye=vec3(point.x,27.0,point.y);
    let rd=vec3(0.0,-1.0,0.0);
    let primary=trace_terrain(eye,rd,30.0,false);
    let shadow=trace_ground_sun(eye,rd,30.0);
    let exact=trace_local_voxel(eye,rd,30.0,false,false);
    let i=2u*(id.x+100u*id.y);
    probes[i]=vec4(primary.normal,primary.t);
    probes[i+1u]=vec4(shadow.t,exact.t,f32(primary.material&15u),f32(shadow.material&15u));
    if all(id.xy==vec2(0u)) {
        let ridge=trace_distant(vec3(6.0,510.0,6.0),rd,60.0);
        probes[20000u]=vec4(ridge.normal.yz,ridge.t,f32(ridge.material));
    }
}
"#;

fn height(x: i32, z: i32, cut: bool) -> i32 {
    let r = (x - 16).pow(2) + (z - 16).pow(2);
    if cut {
        16 - (36 - r).max(0).isqrt()
    } else {
        16
    }
}
fn reference(x: f64, z: f64, cut: bool) -> f64 {
    let w = |t: f64| [0.5 * (1. - t).powi(2), 0.5 + t - t * t, 0.5 * t * t];
    let wx = w(x.fract());
    let wz = w(z.fract());
    let mut y = 0.;
    for i in 0..3 {
        for j in 0..3 {
            let (qx, qz) = (x as i32 + i - 1, z as i32 + j - 1);
            let mut s = 0;
            for a in -4i32..=4 {
                for b in -4i32..=4 {
                    s += height(qx + a, qz + b, cut) * (5 - a.abs()) * (5 - b.abs());
                }
            }
            let h = height(qx, qz, cut) as f64;
            let fit = h + (s as f64 / 625. - h).clamp(-2.9, 2.9);
            y += wx[i as usize] * wz[j as usize] * fit;
        }
    }
    y
}

#[test]
#[ignore = "requires a native Vulkan adapter"]
fn first_frame_crater_depth_material_and_shadow_agree_on_vulkan() {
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
    let mut assets = app.world_mut().resource_mut::<Assets<Shader>>();
    let build = assets.add(Shader::from_wgsl(
        concat!(
            include_str!("../terrain_bricks.wgsl"),
            "\n",
            include_str!("../terrain_relief.wgsl")
        ),
        "brick_probe.wgsl",
    ));
    let distant = assets.add(Shader::from_wgsl(
        include_str!("../distant_mip.wgsl"),
        "distant_probe.wgsl",
    ));
    let probe = assets.add(Shader::from_wgsl(
        format!(
            "{}\n{}\n{PROBE}",
            include_str!("../terrain_common.wgsl"),
            include_str!("../terrain_surface.wgsl")
        ),
        "terrain_probe.wgsl",
    ));
    let world = app.sub_app(RenderApp).world();
    let device = world.resource::<RenderDevice>().clone();
    let queue = world.resource::<RenderQueue>().clone();
    let cache = world.resource::<PipelineCache>();
    let mut accel = bricks::Bricks::new(&device, cache, build, distant);
    let layout = BindGroupLayoutDescriptor::new(
        "probe",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (3, uniform_buffer::<GasParams>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (8, storage_buffer::<Vec<Vec4>>(false)),
            ),
        ),
    );
    let id = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        layout: vec![layout.clone()],
        shader: probe,
        entry_point: Some("probe".into()),
        ..default()
    });
    for _ in 0..8 {
        app.update();
    }
    let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
    let pipeline = cache
        .get_compute_pipeline(id)
        .expect("terrain readback pipeline");
    let window = TerrainWindow {
        origin: [0; 3],
        dims: [32; 3],
    };
    let buffer = |size, usage| {
        device.create_buffer(&BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    // Translate the PG2 (5514,4530) stencil to a 3x3 distant grid above
    // the local window. A buried cavity moves one neighbour to slot 1.
    let grid = Vec4::new(3., 3., 4., 1.);
    let bounds = Vec4::new(12., 1024., 12., window.words() as f32);
    let terrain = buffer(
        (window.words() + 9 * distant::MAX_COLUMN_WORDS) as u64 * 4,
        BufferUsages::STORAGE | BufferUsages::COPY_DST,
    );
    let bytes = 320000 + 16;
    let output = buffer(bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let staging = buffer(bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let mut params = UniformBuffer::from(GasParams {
        terrain: Vec4::splat(32.),
        terrain_origin: Vec4::W * 16.,
        world_quality: Vec4::X,
        distant: grid,
        distant_bounds: bounds,
        ..default()
    });
    params.write_buffer(&device, &queue);
    let group = device.create_bind_group(
        "terrain probe",
        &cache.get_bind_group_layout(&layout),
        &BindGroupEntries::with_indices((
            (3, params.binding().unwrap()),
            (5, terrain.as_entire_binding()),
            (7, accel.buffer.as_entire_binding()),
            (8, output.as_entire_binding()),
        )),
    );
    let mut previous = vec![0u32; window.words()];
    for cut in [false, true] {
        let mut ridge = Vec::new();
        for (i, top) in [477, 477, 478, 483, 484, 484, 490, 490, 491].into_iter().enumerate() {
            let mut column = [0; 1024];
            column[..top - 1].fill(1);
            column[top - 1] = 6;
            if i == 1 {
                column[100..113].fill(0);
                if cut {
                    column[top] = 2; // adjoining wall must veto the patch
                }
            }
            ridge.extend(distant::encode_presentation(&column));
        }
        queue.write_buffer(&terrain, window.words() as u64 * 4, bytemuck::cast_slice(&ridge));
        let mut words = vec![0u32; window.words()];
        for z in 0..32 {
            for x in 0..32 {
                for y in 0..height(x, z, cut) {
                    let i = window.index([x, y, z]).unwrap();
                    words[i / 8] |= 1 << (4 * (i % 8));
                }
            }
        }
        let mut patches = vec![];
        if cut {
            for (i, w) in words.iter().enumerate() {
                if *w != previous[i] {
                    patches.push(i..i + 1);
                    queue.write_buffer(&terrain, 4 * i as u64, &w.to_le_bytes());
                }
            }
        } else {
            queue.write_buffer(&terrain, 0, bytemuck::cast_slice(&words));
            patches.push(0..words.len());
        }
        previous = words;
        accel.prepare(
            window,
            &patches,
            true,
            &[(0, ridge.into())],
            grid,
            bounds,
            &terrain,
            &device,
            &queue,
            cache,
        );
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        assert!(accel.encode(cache, &mut encoder));
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(10, 10, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
        queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range();
        let mut max_angle = 0f64;
        let mut max_dt = 0f64;
        let (local, far) = data.split_at(320000);
        let hit = bytemuck::cast_slice::<u8, f32>(far);
        if cut {
            assert_eq!(hit, &[1., 0., 26., 6.]);
        } else {
            assert_eq!(hit[3], 22.); // granite | fitted-surface bit
            assert!(hit[0] > 0.4 && hit[0] < 0.7 && hit[1] < -0.75, "{hit:?}");
            assert!((hit[2] - 26.1875).abs() < 0.02, "{hit:?}");
        }
        for (i, ray) in bytemuck::cast_slice::<u8, [f32; 8]>(local)
            .iter()
            .enumerate()
        {
            let x = 8. + (i % 100) as f64 * 0.16 + 0.08;
            let z = 8. + (i / 100) as f64 * 0.16 + 0.08;
            let h = |dx, dz| reference(x + dx, z + dz, cut);
            let gradient = bevy::math::DVec3::new(
                h(-0.001, 0.) - h(0.001, 0.),
                0.002,
                h(0., -0.001) - h(0., 0.001),
            )
            .normalize();
            let angle = gradient
                .dot(Vec3::from_slice(ray).as_dvec3().normalize())
                .clamp(-1., 1.)
                .acos()
                .to_degrees();
            let err = (27. - h(0., 0.) - ray[3] as f64).abs();
            assert!(
                err <= 0.02
                    && angle <= 1.
                    && (ray[3] - ray[4]).abs() < 1e-5
                    && ray[6..] == [1., 1.],
                "cut={cut} x={x} z={z} dt={err} angle={angle} {ray:?}"
            );
            assert!((ray[5] - (27 - height(x as i32, z as i32, cut)) as f32).abs() < 0.02);
            max_angle = max_angle.max(angle);
            max_dt = max_dt.max(err);
        }
        println!("Vulkan cut={cut} 10000 rays max dt={max_dt:.6} max angle={max_angle:.5}");
        drop(data);
        staging.unmap();
    }
}
