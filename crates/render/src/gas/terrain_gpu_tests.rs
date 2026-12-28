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
        let bed=trace_distant(vec3(22.0,510.0,6.0),rd,60.0);
        probes[20034u]=vec4(bed.normal.x,bed.normal.y,bed.t,f32(bed.material));
        let q=vec2(2u,5u);
        let roof=distant_word(q,1u);
        let floor_run=distant_word(q,0u);
        probes[20035u]=vec4(f32(distant_surface(q).x>>16u),
            f32(visible_run(q,1u,roof).x==roof.x),
            f32(visible_run(q,0u,floor_run).x==floor_run.x),
            f32(distant_surface(vec2(3u,5u)).x>>16u));
        probes[20036u]=vec4(distant_loss(vec2(4,5),270.),distant_loss(vec2(4,5),283.),
            distant_loss(vec2(5,5),470.),distant_loss(vec2(5,5),483.));
        let leaf=trace_terrain(vec3(2.5,27.0,2.5),rd,30.0,false);
        let pane=trace_terrain(vec3(18.5,27.0,2.5),rd,30.0,false);
        probes[20001u]=vec4(f32(leaf.material&15u), f32(pane.material&15u),
                          f32(bricks[4361600u]&32767u),f32(bricks[4361600u]>>16u));
    }
    // Same grazing rays before and after the cache shifts vertically.
    if id.y==0u && id.x<32u {
        let y=27.125+f32(id.x)*.25;
        let edge=trace_terrain(vec3(15.5,y,39.5),vec3(0.,0.,1.),16.,false);
        probes[20002u+id.x]=vec4(edge.normal.yz,edge.t,f32(edge.material));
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
    let mut window = TerrainWindow {
        origin: [0; 3],
        dims: [32, 32, 64],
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
    // Beyond the crater, a planar rock face (Y = 2Z - 56) crosses the
    // cache ceiling at Z = 44. Sample its exact height at both cell sizes.
    let grid = Vec4::new(8., 16., 4., 1.);
    let bounds = Vec4::new(32., 1024., 64., window.words() as f32);
    let terrain = buffer(
        (window.words() + 8 * 16 * distant::MAX_COLUMN_WORDS) as u64 * 4,
        BufferUsages::STORAGE | BufferUsages::COPY_DST,
    );
    let bytes = 320000 + 32 + 35 * 16;
    let output = buffer(bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let staging = buffer(bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let mut params = UniformBuffer::from(GasParams {
        terrain: Vec4::new(32., 32., 64., 0.),
        terrain_origin: Vec4::W * 32.,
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
    let mut forest = canopy::CanopyGrid::new(window.dims);
    forest.paint([0,0], [4,4], 4, true);
    for m in [4,5] {
        forest.paint([8,20], [16,24], m, true);
    }
    // Last pass retires the tree mesh with no voxel upload. Both the
    // visibility test and fitted bound must restore its solid immediately.
    for (cut, covered, shifted) in [
        (false, true, false), (true, true, false), (true, false, false), (true, false, true),
    ] {
        if shifted {
            window.origin[1] = 8;
            params.get_mut().terrain_origin = Vec4::new(0., 8., 0., 40.);
            params.get_mut().terrain_wrap.y = 8.;
            params.write_buffer(&device, &queue);
        }
        let mut ridge = vec![0u32; 8 * 16 * distant::MAX_COLUMN_WORDS];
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
            let offset = (i % 3 + 8 * (i / 3)) * distant::MAX_COLUMN_WORDS;
            ridge[offset..offset + distant::MAX_COLUMN_WORDS]
                .copy_from_slice(&distant::encode_presentation(&column));
        }
        // A 1.2 m step beside a shelf. Every node has to agree with the
        // authored surface. Even removing the tag from one corner after
        // a cut must revoke the exception on the very next query.
        for z in 0..3 {
            for x in 4..7 {
                let top = if x == 6 { 496 } else { 484 };
                let mut column = [0; 1024];
                column[..top].fill(1);
                column[top - 1] = 6;
                let mut record = distant::encode_presentation(&column);
                if !cut || (x, z) != (4, 0) {
                    distant::mark_surface(&mut record, top as u32);
                }
                let offset = (x + 8*z) * distant::MAX_COLUMN_WORDS;
                ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
            }
        }
        // A cave roof or a deck below two separate canopy runs.
        // Removing the mesh must expose the top foliage immediately.
        for x in 2..6 {
            let mut column = [0; 1024];
            if x < 4 {
                column[..256].fill(1);
                column[264..272].fill(if x==2 {6} else {2});
                column[284..288].fill(4);
                column[290..294].fill(5);
            } else {
                column[..192].fill(1);
            }
            let mut record = distant::encode_presentation(&column);
            if x >= 4 {
                distant::mark_excavation(&mut record, if x==4 {272} else {472});
            }
            let offset = (x + 8*5) * distant::MAX_COLUMN_WORDS;
            ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
        }
        for z in 8..14 {
            let mut column = [0; 1024];
            column[..(8*z+4-56).max(16)].fill(1);
            let record = distant::encode_presentation(&column);
            for x in 0..8 {
                let offset = (x + 8*z) * distant::MAX_COLUMN_WORDS;
                ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
            }
        }
        queue.write_buffer(&terrain, window.words() as u64 * 4, bytemuck::cast_slice(&ridge));
        let mut words = vec![0u32; window.words()];
        for z in window.span(2) {
            for x in window.span(0) {
                // Leave the wrapped 8-cell halo of the canopy test alone.
                let ramp = if z < 56 { 2*z-55 } else { 0 };
                let top = height(x, z, cut).max(ramp).min(window.span(1).end);
                for y in window.origin[1]..top {
                    let i = window.index([x, y, z]).unwrap();
                    words[i / 8] |= 1 << (4 * (i % 8));
                }
            }
        }
        // Identical material index. One leaf covered by a mesh, one
        // unmasked pane. Both are off the 100 x 100 crater probe grid.
        for x in [2,18] {
            let i = window.index([x, 25, 2]).unwrap();
            words[i/8] |= 4 << (4 * (i%8));
        }
        let mut patches = vec![];
        if cut && !shifted {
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
        if !covered && !shifted {
            assert!(patches.is_empty());
            forest = default();
        }
        accel.sync_canopy(&forest, &queue);
        accel.prepare(
            window,
            &default(),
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
        let (hit,rest) = bytemuck::cast_slice::<u8, f32>(far).split_at(4);
        let (visibility,more) = rest.split_at(4);
        let (edge,tail) = more.split_at(32 * 4);
        let (bed,checks) = tail.split_at(4);
        let (roof,loss) = checks.split_at(4);
        let expected_roof = if covered {
            [272., 1., 0., 272.]
        } else {
            [294., 0., 0., 294.]
        };
        assert_eq!(roof, expected_roof, "covered={covered}");
        assert_eq!(loss, &[1., 0., 1., 0.]);
        if cut {
            assert_eq!(bed, &[0., 1., 26., 6.]);
        } else {
            // Centre weights in X are 1/8, 3/4, 1/8. Rise 12 dm.
            assert_eq!(bed[3], 22., "{bed:?}");
            assert!((bed[2] - 24.5).abs() < 0.02, "{bed:?}");
            assert!((bed[0] + 1.5 * bed[1]).abs() < 0.01, "{bed:?}");
        }
        println!("Vulkan continuous bed cut={cut} {bed:?}");
        for (i, ray) in edge.chunks_exact(4).enumerate() {
            let y = 27.125 + i as f32 * 0.25;
            let t = (y + 56.) * 0.5 - 39.5;
            let cos = (ray[0]-2.*ray[1]) / 5f32.sqrt();
            assert!(ray[3] == 17. && (ray[2]-t).abs() < 0.03 && cos > 0.999,
                "shifted={shifted} clipped plane Y={y} t={t} cos={cos} {ray:?}");
        }
        println!("Vulkan height seam 32/32 shifted={shifted}");
        if shifted {
            drop(data);
            staging.unmap();
            continue;
        }
        let expected = if covered { [1.,4.,16.,26.] } else { [4.,4.,26.,26.] };
        assert_eq!(visibility,expected);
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
