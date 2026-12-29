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
        // Scale the near interval to this 32 dm fixture. Row 6 is a
        // live cut. Row 5 contains both a cave roof and a separate deck.
        let sun=normalize(vec3(1.,.10,0.));
        probes[20037u]=vec4(ridge_sun(vec3(2.,200.,26.),sun,4.),
            ridge_sun(vec3(2.,276.,26.),sun,4.),
            ridge_sun(vec3(2.,264.,22.),sun,4.),
            ridge_sun(vec3(2.,220.,22.),sun,4.));
        let bowl=trace_distant(vec3(10.,310.,70.),rd,75.);
        let shaft=trace_distant(vec3(26.,310.,70.),rd,75.);
        probes[20038u]=vec4(bowl.t,f32(bowl.material),shaft.t,f32(shaft.material));
        // The owner covers an ordinary granite block above a real soil
        // floor. Probe its lid, vertical wall and the adjacent spline cell.
        let above=vec3(7.5,27.,32.5);
        let lid=trace_terrain(above,rd,15.,false);
        let sun_lid=trace_ground_sun(above,rd,15.);
        let raw_lid=trace_local_voxel(above,rd,15.,false,false);
        let across=vec3(1.5,19.5,32.5);
        let axis=vec3(1.,0.,0.);
        let wall=trace_local(across,axis,12.,false,false);
        let sun_wall=trace_ground_sun(across,axis,12.);
        probes[20039u]=vec4(lid.t,sun_lid.t,raw_lid.t,f32(lid.material&15u));
        probes[20040u]=vec4(wall.t,sun_wall.t,f32(wall.material&15u),
            f32(stencil(vec3(2,19,32))!=0u));
        probes[20041u]=vec4(f32(relief_at(vec2(7u,32u))&65535u),
            f32(visible_relief_at(vec2(7u,32u))&65535u),
            f32(visible_material(vec3(7,19,32),6u)),f32(sun_lid.material&15u));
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
    // X=32 ends the map. Z=64 ends only this window (the map reaches 80).
    // Use the actual terrain and actor-shadow queries, never the stencil helper.
    if id.y==1u && id.x<6u {
        var origin=vec3(30.5+f32(id.x),18.,22.);
        var dir=rd;
        if id.x==2u {
            origin.x=32.25;
            dir=vec3(-.6,-.8,0.);
        } else if id.x==3u {
            origin.x=29.875;
            dir=vec3(.6,-.8,0.);
        } else if id.x>=4u {
            origin=vec3(16.,22.,62.5+f32(id.x-4u));
        }
        let ground=trace_terrain(origin,dir,8.,false);
        let unit_shadow=trace_terrain(origin,dir,8.,true);
        let sun_ground=trace_ground_sun(origin,dir,8.);
        let raw=trace_local_voxel(origin,dir,8.,false,false);
        let slot=20042u+2u*id.x;
        probes[slot]=vec4(ground.t,ground.normal.yz,f32(ground.material));
        probes[slot+1u]=vec4(unit_shadow.t,f32(unit_shadow.material),sun_ground.t,raw.t);
    }
}
"#;

// Each invocation uses the real camera, ground-only sun, actor shadow and
// exact DDA queries. No direct reads of interpolation flags or relief nodes.
const CONTACT_COUNT: usize = 15;
const CONTACT_PROBE: &str = r#"
@group(0) @binding(8) var<storage,read_write> probes:array<vec4<f32>>;
@compute @workgroup_size(16)
fn probe(@builtin(local_invocation_index) i:u32) {
    var eyes=array<vec3<f32>,15>(
        vec3(2.875,18.5,3.5),       // 0: exposed volume step
        vec3(2.875,18.5,9.5),       // 1: same soil under a masked crag
        vec3(2.875,18.5,15.5),      // 2: same soil under an actor
        vec3(10.875,18.5,8.5),      // 3: fitted step
        vec3(10.875,18.5,14.5),     // 4: covered tree, same fitted step
        vec3(10.875,18.5,22.5),     // 5: actor, same fitted step
        vec3(24.5,22.25,7.5),       // 6: one-cell roof above a masked owner
        vec3(24.5,16.5,15.5),       // 7: deeper vault, different underside material
        vec3(24.5,16.5,23.5),       // 8: actor in the void
        vec3(24.5,13.5,15.5),       // 9: reaches soffit beyond short sun stencil
        vec3(16.015625,17.75,42.015625), // 10: high diagonal, low cardinals
        vec3(.5,18.,40.),           // 11: wall outside the perimeter footprint
        vec3(.5,18.,52.),           // 12: wall inside the perimeter footprint
        vec3(2.875,18.5,21.5),      // 13: volume step with a replaced trunk
        vec3(2.875,18.5,25.5)       // 14: identical exposed trunk, next canopy cell
    );
    if i>=arrayLength(&probes)/3u {return;}
    let origin=eyes[i];
    let dir=vec3(0.,select(-1.,1.,i>=6u && i<=9u),0.);
    let camera=trace_terrain(origin,dir,7.,false);
    let sun=trace_ground_sun(origin,dir,7.);
    let actor=trace_terrain(origin,dir,7.,true);
    let exact=trace_local_voxel(origin,dir,7.,false,false);
    probes[i*3u]=vec4(camera.t,camera.normal);
    probes[i*3u+1u]=vec4(sun.t,sun.normal.y,actor.t,exact.t);
    probes[i*3u+2u]=vec4(f32(camera.material&15u),f32(sun.material&15u),
        f32(actor.material&15u),f32(exact.material&15u));
}
"#;

fn contact_columns(window: TerrainWindow) -> (Vec<u32>, Vec<u32>, canopy::CanopyGrid) {
    use crate::world_props::damage::{Mask, DIRECTORY};
    let mut words = vec![0u32; window.words()];
    let mut forest = canopy::CanopyGrid::new([32, 1024, 80]);
    forest.paint([8, 12], [12, 16], 5, true);
    forest.paint([0, 20], [4, 24], 5, true);
    forest.paint([0, 24], [4, 28], 5, false);
    for z in window.span(2) {
        for x in window.span(0) {
            let top = if z < 32 {
                match x {
                    0..=5 => 16 + i32::from(x >= 3),
                    6..=17 => 16 + i32::from(x >= 11),
                    _ => 24 + i32::from(x >= 25),
                }
            } else if x < 6 {
                16 + i32::from((40..46).contains(&z) || z >= 52)
            } else if (x, z) == (15, 41) {
                31
            } else {
                13
            };
            for y in 0..top.max(20) {
                let mut m = u32::from(y < top);
                if z < 32 && (16..18).contains(&y) {
                    if x < 3 && (7..12).contains(&z) {
                        m = 6;
                    } else if (x == 2 && z == 15) || (x == 10 && z == 22) {
                        m = 15;
                    } else if (x == 10 && z == 14) || (x == 2 && matches!(z, 21 | 25)) {
                        m = 5;
                    }
                }
                if (22..27).contains(&x) {
                    if (5..10).contains(&z) && (16..23).contains(&y) {
                        m = 6;
                    } else if (13..18).contains(&z) && (12..=18).contains(&y) {
                        m = 6;
                    } else if (21..26).contains(&z) && (16..=18).contains(&y) {
                        m = [0, 15, 6][(y - 16) as usize];
                    }
                }
                if ((x == 2 && z == 39) || (x == 1 && z == 51)) && (16..19).contains(&y) {
                    m = 2;
                }
                let i = window.index([x, y, z]).unwrap();
                words[i / 8] |= m << (4 * (i % 8));
            }
        }
    }
    let mut mask = Mask { window, words: &words, bits: vec![0; DIRECTORY] };
    for (xs, ys, zs) in [
        (0..3, 16..18, 7..12),
        (22..27, 16..23, 5..10),
        (22..27, 12..18, 13..18),
    ] {
        for z in zs {
            for y in ys.clone() {
                mask.mark_row([xs.start, y, z], xs.end);
            }
        }
    }
    let bits = mask.bits;
    (words, bits, forest)
}

fn check_contacts(rays: &[[f32; 12]]) {
    assert_eq!(rays.len(), CONTACT_COUNT);
    // [t,nx,ny,nz, sun_t,sun_ny, actor_t,exact_t, material,sun,actor,exact]
    let near = |a: f32, b: f32| (a - b).abs() < 0.015;
    let mut failures = Vec::new();
    let mut require = |idx: usize, ok: bool, case: &str| {
        if !ok {
            failures.push(format!("{idx}: {case} {:?}", rays[idx]));
        }
    };
    for (i, r) in rays.iter().enumerate() {
        println!("Vulkan terrain contact {i} {r:?}");
    }
    for i in [0, 1, 2, 3, 4, 5, 13] {
        let r = rays[i];
        let control = rays[if (3..=5).contains(&i) { 3 } else { 0 }];
        let actor = matches!(i, 2 | 5);
        require(i,
            r[8] == 1. && r[9] == 1. && r[11] == 1.
                && near(r[7], 2.5) && (1.7..2.4).contains(&r[0])
                && r[1] < -0.05 && r[2] > 0.5
                && near(r[4], r[0]) && near(r[5], r[2])
                && (0..4).all(|k| near(r[k], control[k]))
                && if actor { near(r[6], 0.5) && r[10] == 15. }
                   else { near(r[6], r[0]) && r[10] == 1. },
            "covered coefficient must agree with the same exposed slope");
    }
    let trunk = rays[14];
    require(14,
        [0, 4, 6, 7].into_iter().all(|i| near(trunk[i], 0.5))
            && trunk[8..] == [5., 5., 5., 5.],
        "the adjacent uncovered trunk must remain a visible barrier");
    for (i, depth, mat) in [(6, 0.75, 1.), (7, 1.5, 6.), (8, 1.5, 6.), (9, 4.5, 6.)] {
        let r = rays[i];
        // A ground-only sun may return the generic shadow material. It must
        // still enter the underside at the same depth, facing downwards.
        require(i,
            near(r[0], depth) && r[2] < -0.99 && r[8] == mat
                && near(r[4], depth) && r[5] < -0.99 && r[9] > 0.
                && near(r[7], depth) && r[11] == mat
                && if i == 8 { near(r[6], 0.5) && r[10] == 15. }
                   else { near(r[6], depth) && r[10] > 0. },
            "ceiling must not become the upper face of its column");
    }
    // The isolated +18 dm column passes the production 20 dm validity
    // filter. At offsets 1 and 2 its curvature exceeds the taper, so the
    // only nonzero elevation term is the product of the two corner weights.
    let d = 17.75 - (13.0 + 4.5 * (63.0f32 / 64.0).powi(4));
    let r = rays[10];
    require(10,
        near(r[0], d) && near(r[4], d) && near(r[6], d) && near(r[7], 4.75)
            && r[1] > 0.65 && r[3] > 0.65 && r[2] > 0.
            && r[8..] == [1., 1., 1., 1.],
        "grazing a high diagonal must not jump down to the next voxel plane");
    for (i, d) in [(11, 1.5), (12, 1.)] {
        let r = rays[i];
        require(i,
            near(r[0], d) && near(r[4], d) && near(r[6], d) && near(r[7], 1.)
                && r[8..] == [1., 1., 1., 1.]
                && if i == 11 { r[3] < -0.75 } else { near(r[2], 1.) },
            "only a barrier inside the clamped footprint can veto the edge slope");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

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

fn vulkan_app() -> App {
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
    app
}

#[test]
#[ignore = "requires a native Vulkan adapter"]
fn first_frame_crater_depth_material_and_shadow_agree_on_vulkan() {
    terrain_readback(PROBE, false);
}

#[test]
#[ignore = "requires a native Vulkan adapter"]
fn visible_terrain_masked_contacts_caves_and_diagonals_on_vulkan() {
    terrain_readback(CONTACT_PROBE, true);
}

fn terrain_readback(kernel: &str, contacts: bool) {
    let mut app = vulkan_app();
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
            "{}\n{}\n{kernel}",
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
    let grid = Vec4::new(8., 20., 4., 1.);
    let bounds = Vec4::new(32., 1024., 80., window.words() as f32);
    let terrain = buffer(
        (window.words() + 8 * 20 * distant::MAX_COLUMN_WORDS) as u64 * 4,
        BufferUsages::STORAGE | BufferUsages::COPY_DST,
    );
    let bytes = if contacts { CONTACT_COUNT as u64 * 3 * 16 } else { 320000 + 32 + (40 + 6 * 2) * 16 };
    let output = buffer(bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let staging = buffer(bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let mut params = UniformBuffer::from(GasParams {
        terrain: Vec4::new(32., 32., 64., 1.),
        terrain_origin: Vec4::W * 32.,
        world_quality: Vec4::X,
        distant: grid,
        distant_bounds: bounds,
        survey_grid: Vec4::new(1. / 32., 1. / 64., 0., 0.),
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
    let dispatch = |accel: &mut bricks::Bricks, groups| {
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        assert!(accel.encode(cache, &mut encoder));
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
        queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
    };
    if contacts {
        let (words, bits, forest) = contact_columns(window);
        queue.write_buffer(&terrain, 0, bytemuck::cast_slice(&words));
        queue.write_buffer(
            &accel.buffer,
            crate::world_props::damage::BASE as u64 * 4,
            bytemuck::cast_slice(&bits),
        );
        accel.sync_canopy(&forest, &queue);
        // All probes stay in the local volume. Build the distant hierarchy
        // against a zeroed, empty span buffer as in a local-only capture.
        let empty = vec![0u32; 8 * 20 * distant::MAX_COLUMN_WORDS];
        queue.write_buffer(&terrain, window.words() as u64 * 4, bytemuck::cast_slice(&empty));
        accel.prepare(
            window,
            &default(),
            &[0..words.len()],
            true,
            &[(0, empty.into())],
            grid,
            bounds,
            &terrain,
            &device,
            &queue,
            cache,
        );
        dispatch(&mut accel, 1);
        let slice = staging.slice(..);
        let data = slice.get_mapped_range();
        check_contacts(bytemuck::cast_slice(&data));
        drop(data);
        staging.unmap();
        return;
    }
    let mut previous = vec![0u32; window.words()];
    let mut forest = canopy::CanopyGrid::new(window.dims);
    forest.paint([0, 0], [4, 4], 4, true);
    for m in [4, 5] {
        forest.paint([8, 20], [16, 24], m, true);
    }
    // Last pass retires the tree mesh with no voxel upload. Both the
    // visibility test and fitted bound must restore its solid immediately.
    for (cut, covered, shifted) in [
        (false, true, false),
        (true, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        if shifted {
            window.origin[1] = 8;
            params.get_mut().terrain_origin = Vec4::new(0., 8., 0., 40.);
            params.get_mut().terrain_wrap.y = 8.;
            params.write_buffer(&device, &queue);
        }
        let mut ridge = vec![0u32; 8 * 20 * distant::MAX_COLUMN_WORDS];
        for (i, top) in [477, 477, 478, 483, 484, 484, 490, 490, 491]
            .into_iter()
            .enumerate()
        {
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
                let offset = (x + 8 * z) * distant::MAX_COLUMN_WORDS;
                ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
            }
        }
        // A cave roof or a deck below two separate canopy runs.
        // Removing the mesh must expose the top foliage immediately.
        for x in 2..6 {
            let mut column = [0; 1024];
            if x < 4 {
                column[..256].fill(1);
                column[264..272].fill(if x == 2 { 6 } else { 2 });
                column[284..288].fill(4);
                column[290..294].fill(5);
            } else {
                column[..192].fill(1);
            }
            let mut record = distant::encode_presentation(&column);
            if x >= 4 {
                distant::mark_excavation(&mut record, if x == 4 { 272 } else { 472 });
            }
            let offset = (x + 8 * 5) * distant::MAX_COLUMN_WORDS;
            ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
        }
        // Open a path to the sun on the next upload. The old top is
        // still marked as excavated, never used as the new occluder.
        let mut column = [0; 1024];
        let top = if cut { 192 } else { 258 };
        column[..top].fill(1);
        let mut face = distant::encode_presentation(&column);
        if cut {
            distant::mark_excavation(&mut face, 258);
        }
        let offset = (4 + 8 * 6) * distant::MAX_COLUMN_WORDS;
        ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&face);
        for z in 8..14 {
            let mut column = [0; 1024];
            column[..(8 * z + 4 - 56).max(16)].fill(1);
            let record = distant::encode_presentation(&column);
            for x in 0..8 {
                let offset = (x + 8 * z) * distant::MAX_COLUMN_WORDS;
                ridge[offset..offset + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
            }
        }
        // Two visually identical 1.2 m steps near the plain. At left the
        // lower shelf is real open excavation. At right the middle column
        // includes a thin roof over a buried void. Never soften that roof.
        for z in 16..19 {
            for x in 0..8 {
                let top = if x % 4 == 3 { 272 } else { 260 };
                let mut col = [0; 1024];
                col[..top].fill(1);
                col[top - 1] = 6;
                if x == 6 && z == 17 {
                    col[80..88].fill(0);
                }
                let mut record = distant::encode_presentation(&col);
                if cut {
                    distant::mark_excavation(&mut record, 272);
                }
                let k = (x + 8 * z) * distant::MAX_COLUMN_WORDS;
                ridge[k..k + distant::MAX_COLUMN_WORDS].copy_from_slice(&record);
            }
        }
        queue.write_buffer(
            &terrain,
            window.words() as u64 * 4,
            bytemuck::cast_slice(&ridge),
        );
        let mut words = vec![0u32; window.words()];
        for z in window.span(2) {
            for x in window.span(0) {
                // Leave the wrapped 8-cell halo of the canopy test alone.
                let ramp = if z < 56 { 2 * z - 55 } else { 0 };
                let mut top = height(x, z, cut).max(ramp).min(window.span(1).end);
                // One rising step at Z=22, outside the crater oracle's
                // 9x9 fit. Remove a full layer with the sparse crater edit.
                if x >= 29 && (20..24).contains(&z) {
                    top = 16 + i32::from(z >= 22) - i32::from(cut);
                }
                // The same step turned through 90 degrees at a streaming
                // cut, with a PBR unit casting onto its higher half.
                if z >= 61 && (16..19).contains(&x) {
                    top = 17;
                    let i = window.index([x, 19, z]).unwrap();
                    words[i / 8] |= 15 << (4 * (i % 8));
                }
                for y in window.origin[1]..top {
                    let i = window.index([x, y, z]).unwrap();
                    words[i / 8] |= 1 << (4 * (i % 8));
                }
            }
        }
        // Exercise the real sparse prop directory across X and Z brick
        // boundaries. A breach at the far corner releases the whole WKM3
        // owner in this upload, including the intact face under the probe.
        use crate::world_props::damage::{Mask, BASE, DIRECTORY};
        for z in 29..36 {
            for y in 16..24 {
                for x in 3..10 {
                    if cut && [x, y, z] == [9, 20, 35] {
                        continue;
                    }
                    let i = window.index([x, y, z]).unwrap();
                    words[i / 8] |= 6 << (4 * (i % 8));
                }
            }
        }
        let mut mask = Mask {
            window,
            words: &words,
            bits: vec![0; DIRECTORY],
        };
        if !cut {
            for z in 29..36 {
                for y in 16..24 {
                    mask.mark_row([3, y, z], 10);
                }
            }
        }
        queue.write_buffer(
            &accel.buffer,
            BASE as u64 * 4,
            bytemuck::cast_slice(&mask.bits),
        );
        // Identical material index. One leaf covered by a mesh, one
        // unmasked pane. Both are off the 100 x 100 crater probe grid.
        for x in [2, 18] {
            let i = window.index([x, 25, 2]).unwrap();
            words[i / 8] |= 4 << (4 * (i % 8));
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
        dispatch(&mut accel, 10);
        let slice = staging.slice(..);
        let data = slice.get_mapped_range();
        let mut max_angle = 0f64;
        let mut max_dt = 0f64;
        let (local, far) = data.split_at(320000);
        let (hit, rest) = bytemuck::cast_slice::<u8, f32>(far).split_at(4);
        let (visibility, more) = rest.split_at(4);
        let (edge, tail) = more.split_at(32 * 4);
        let (bed, checks) = tail.split_at(4);
        let (roof, more) = checks.split_at(4);
        let (loss, remaining) = more.split_at(4);
        let (solar, end) = remaining.split_at(4);
        let (bowl, owners) = end.split_at(4);
        let (lid, rest) = owners.split_at(4);
        let (wall, rest) = rest.split_at(4);
        let (top, perimeter) = rest.split_at(4);
        assert_eq!(perimeter.len(), 6 * 8);
        for (i, ray) in perimeter.chunks_exact(8).enumerate() {
            let near = |a: f32, b: f32| (a - b).abs() < 0.015;
            if i < 4 {
                // At the shared face the quadratic kernel gives height
                // h+1/2 and gradient (0,1/2,-3/4). Both oblique rays hit
                // the outer two cells even after the one-layer cut.
                let speed = if i < 2 { 1. } else { 0.8 };
                let drop = if cut { 2.5 } else { 1.5 };
                let t = drop / speed;
                let cosine = (2. * ray[1] - 3. * ray[2]) / 13f32.sqrt();
                assert!(
                    near(ray[0], t)
                        && cosine > 0.999
                        && ray[3] == 17.
                        && near(ray[4], t)
                        && ray[5] == 1.
                        && near(ray[6], t)
                        && near(ray[7], (drop - 0.5) / speed),
                    "map perimeter ray={i} cut={cut} shifted={shifted} t={t} {ray:?}"
                );
            } else {
                // The moving cut retains exact terrain. Only the actor
                // shadow sees material 15 two cells below the eye.
                assert!(
                    near(ray[0], 5.)
                        && ray[1..4] == [1., 0., 1.]
                        && near(ray[4], 2.)
                        && ray[5] == 15.
                        && near(ray[6], 5.)
                        && near(ray[7], 5.),
                    "streaming cut ray={i} cut={cut} shifted={shifted} {ray:?}"
                );
            }
        }
        // trace_local_voxel samples 0.001 past the previous face and
        // advances by the remaining distance + 0.002. Its hit lies
        // 0.001 inside this axis-aligned slab, for both owner states.
        let raw_top_matches = |face: f32| (lid[2] - (face + 0.001)).abs() < 0.00002;
        if cut {
            assert_eq!(top, &[24., 24., 6., 6.], "released column and sun {top:?}");
            assert!(raw_top_matches(3.) && lid[3] == 6., "{lid:?}");
            // The seven-cell plateau fits toward the neighbouring lower soil.
            // Both rays must land on that same exposed rock (delta <= 2.9).
            assert!(
                (2.99..=5.91).contains(&lid[0]) && (lid[1] - lid[0]).abs() < 0.01,
                "{lid:?}"
            );
            assert_eq!(wall[2..], [6., 1.]);
            assert!(
                (wall[0] - 1.5).abs() < 0.1 && (wall[1] - 1.5).abs() < 0.1,
                "{wall:?}"
            );
        } else {
            assert_eq!(
                top,
                &[24., 0., 0., 1.],
                "masked column, visible soil {top:?}"
            );
            assert!(raw_top_matches(11.) && lid[3] == 1., "{lid:?}");
            assert!(
                (lid[0] - 11.).abs() < 0.1 && (lid[1] - 11.).abs() < 0.1,
                "{lid:?}"
            );
            assert_eq!(
                wall,
                &[12., 12., 0., 0.],
                "no shadow or exposed stencil {wall:?}"
            );
        }
        assert_eq!(&bowl[2..], &[50., 6.], "roof {bowl:?}");
        if cut {
            assert_eq!(bowl[1], 22., "open crater {bowl:?}");
            assert!((bowl[0] - 48.5).abs() < 0.02, "open crater {bowl:?}");
        } else {
            assert_eq!(&bowl[..2], &[50., 6.], "shelf {bowl:?}");
        }
        println!("Vulkan open plain cut={cut} depth and material {bowl:?}");
        assert_eq!(solar, &[if cut { 1. } else { 0. }, 1., 1., 0.], "cut={cut}");
        println!("Vulkan horizon cut={cut} visibility={solar:?}");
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
            let cos = (ray[0] - 2. * ray[1]) / 5f32.sqrt();
            assert!(
                ray[3] == 17. && (ray[2] - t).abs() < 0.03 && cos > 0.999,
                "shifted={shifted} clipped plane Y={y} t={t} cos={cos} {ray:?}"
            );
        }
        println!("Vulkan height seam 32/32 shifted={shifted}");
        if shifted {
            drop(data);
            staging.unmap();
            continue;
        }
        let expected = if covered {
            [1., 4., 16., 26.]
        } else {
            [4., 4., 26., 26.]
        };
        assert_eq!(visibility, expected);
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

// Exercise the actual weighted sampler with known unoccluded responses.
// The visibility stub attenuates the green emitter and the far ridge
// partially obscures the blue sun. Only one shadow request is available.
fn secondary_light_fixture() -> String {
    let source = include_str!("../path_lighting.wgsl");
    let hash = &source[source.find("fn pt_mix(").unwrap()..source.find("fn pt_pair(").unwrap()];
    let pick = &source
        [source.find("fn pt_select_light(").unwrap()..source.find("fn pt_solar_rgb(").unwrap()];
    let scene = r#"
struct Lamp { pos_radius:vec4<f32>, color_flags:vec4<f32> }
struct Emitters { header:vec4<u32>, lights:array<Lamp,6> }
struct PtSurface { tint:vec3<f32> }
var<private> combat_lights:Emitters;
var<private> queries:u32;
const PT_NEAR = .02;
const PT_SUN_REACH = 240.;
fn pt_response(mat:PtSurface,n:vec3<f32>,v:vec3<f32>,l:vec3<f32>)->vec3<f32>{
    return mat.tint;
}
fn pt_visibility(origin:vec3<f32>,l:vec3<f32>,reach:f32)->f32{
    queries++;
    if origin.x < 0. {return 0.;}
    if l.z > .1 {return .75;}
    if abs(reach-9.96)>.001 {return 0.;}
    return select(1.,.25,l.x<0.);
}
fn ridge_sun(origin:vec3<f32>,l:vec3<f32>,reach:f32)->f32{
    return select(0.,.5,l.z>.1 && reach==PT_SUN_REACH);
}
@compute @workgroup_size(64)
fn check_lamps(@builtin(local_invocation_index) id:u32){
    let red = Lamp(vec4(6.,8.,0.,64.),vec4(160.,0.,0.,1.));
    let green = Lamp(vec4(-6.,8.,0.,64.),vec4(0.,320.,0.,1.));
    let bright = vec4(1e6,1e6,1e6,1.);
    let n=vec3(0.,1.,0.);
    let sun=vec3(0.,0.,3.);
    let m=PtSurface(vec3(1.));
    let l=vec3(0.,.8,.6);
    let zero=vec3(0.);
    if id==0u {
        let alone=pt_select_light(zero,n,n,m,0u,sun,l);
        actual[83]=vec4(alone,f32(queries));
        queries=0u;
        let empty=pt_select_light(zero,n,n,m,0u,zero,l);
        actual[84]=vec4(empty,f32(queries));
    }
    combat_lights.header=vec4(6u);
    combat_lights.lights=array(red,green,
        Lamp(red.pos_radius,vec4(bright.rgb,0.)),
        Lamp(vec4(0.,8.,0.,3.),bright),
        Lamp(vec4(0.,-8.,0.,64.),bright),
        Lamp(vec4(0.,0.,0.,64.),bright));
    if id==0u {
        queries=0u;
        let blocked=pt_select_light(vec3(-.25,0.,0.),n,n,m,3u,sun,l);
        actual[85]=vec4(blocked,f32(queries));
    }
    queries=0u;
    var total=vec3(0.);
    for(var i=0u;i<128u;i++){
        let key=pt_mix(id*128u+i);
        total+=pt_select_light(zero,n,n,m,key,sun,l);
    }
    actual[19u+id]=vec4(total/128.,f32(queries));
}
"#;
    [hash, scene, pick].join("\n")
}

// Write three independent layers in one dispatch. In the next dispatch
// read the layers and the production probe in the same command buffer.
fn shared_specular_kernel() -> String {
    let source = include_str!("../world_irradiance.wgsl");
    let header = source.split_once("@group(").unwrap().0;
    let common = include_str!("../voxel_gi_common.wgsl");
    let locals = &common[common.find("fn gi_reflection_band(").unwrap()
        ..common.find("struct VoxelGiSun {").unwrap()];
    let functions = source.split_once("// Radiance and irradiance").unwrap().1;
    let functions = &functions[functions.find("fn has_glossy_probe(").unwrap()..];
    let bindings = source
        .lines()
        .filter(|s| s.contains(" var sky_specular:") || s.contains(" var sky_filter:"))
        .collect::<Vec<_>>()
        .join("\n");
    let sample = r#"
struct Settings { world_quality:vec4<f32> }
const p=Settings(vec4(1.,0.,2.,0.));
@group(0) @binding(1) var sky:texture_storage_2d<rgba16float,write>;
@group(0) @binding(2) var bounce:texture_storage_2d<rgba16float,write>;
@group(0) @binding(19) var local:texture_storage_2d<rgba16float,write>;
@group(0) @binding(3) var<storage,read_write> actual:array<vec4<f32>>;
@group(0) @binding(15) var field:texture_2d_array<f32>;

@compute @workgroup_size(1)
fn write_layers(){
    textureStore(sky,vec2(0),vec4(.25,.5,.75,1.5));
    textureStore(bounce,vec2(0),vec4(3.,.125,7.,8.25));
    textureStore(local,vec2(0),vec4(.25,.5,1.5,.5));
}

@compute @workgroup_size(1)
fn check_probe(){
    actual[0]=textureLoad(field,vec2(0),0,0);
    actual[1]=textureLoad(field,vec2(0),1,0);
    let hit=textureLoad(field,vec2(0),2,0);
    actual[12]=hit;
    let film=vec3(.75);
    let env=vec3(2.);
    actual[13]=vec4(local_reflection_delta(hit,env,film,0.,.5,.28),1.);
    actual[14]=vec4(local_reflection_delta(hit,mix(env,film,.5),film,.5,.5,.28),1.);
    actual[15]=vec4(local_reflection_delta(hit,film,film,1.,.5,.28),1.);
    actual[16]=vec4(local_reflection_delta(hit,env,film,0.,.5,.82),1.);
    actual[17]=vec4<f32>(vec4(gi_reflection_band(3u,1.),gi_reflection_band(8u,1.),
                                  gi_reflection_band(4u,0.),gi_reflection_band(15u,0.)));
    actual[18]=vec4(local_reflection_delta(vec4(0.),env,film,0.,.5,.28),1.);
    let z=vec3(0.,0.,1.);
    let x=vec3(1.,0.,0.);
    let y=vec3(0.,1.,0.);
    var view:WorldSky;
    view.probe_from_world=mat4x4(vec4(x,0.),vec4(y,0.),vec4(z,0.),vec4(0.,0.,0.,1.));
    actual[2]=reflected_probe(view,z,z,.5);
    view.info.w=2.;
    actual[3]=reflected_probe(view,z,z,.5);
    actual[4]=reflected_probe(view,y,z,1.);
    actual[5]=reflected_probe(view,x,x,.25);
    view.probe_from_world=mat4x4(vec4(-z,0.),vec4(y,0.),vec4(x,0.),vec4(0.,0.,0.,1.));
    actual[6]=reflected_probe(view,x,x,.5);
    actual[9]=probe_radiance(view,x,0.);
    actual[10]=probe_radiance(view,-x,0.);
    actual[11]=probe_radiance(view,vec3(0.),0.);
    actual[7]=vec4(probe_fresnel(vec3(0.),.08,.32),1.);
    actual[8]=vec4(probe_fresnel(vec3(.04,.20,.80),.5,.5),1.);
}
"#;
    let secondary = secondary_light_fixture();
    [header, &bindings, sample, functions, locals, &secondary].join("\n")
}

#[test]
fn shared_specular_shader_preserves_both_gi_outputs_and_view_scale() {
    let source = shared_specular_kernel();
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let common = include_str!("../voxel_gi_common.wgsl");
    assert!(common.contains("textureLoad(gi_input,hp_k,0,0)"));
    assert!(common.contains("textureLoad(gi_input,hp_k,1,0)"));
    for shader in [
        include_str!("../gas_draw.wgsl"),
        include_str!("../water_optics.wgsl"),
        include_str!("../fragment_shade.wgsl"),
    ] {
        assert!(shader.contains("reflected_probe("));
    }
}

#[test]
#[ignore = "requires a native Vulkan adapter"]
fn shared_specular_and_separate_gi_layers_on_vulkan() {
    let mut app = vulkan_app();
    let probe = app
        .world_mut()
        .resource_mut::<Assets<Shader>>()
        .add(Shader::from_wgsl(
            shared_specular_kernel(),
            "sky_probe_test.wgsl",
        ));
    let world = app.sub_app(RenderApp).world();
    let device = world.resource::<RenderDevice>().clone();
    let queue = world.resource::<RenderQueue>().clone();
    let cache = world.resource::<PipelineCache>();
    let write = BindGroupLayoutDescriptor::new(
        "sky, bounce and local specular",
        &[
            comp_entry(
                1,
                texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
            ),
            comp_entry(
                2,
                texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
            ),
            comp_entry(
                19,
                texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
            ),
        ],
    );
    let check = BindGroupLayoutDescriptor::new(
        "sample both and probe",
        &[
            comp_entry(3, storage_buffer::<Vec<Vec4>>(false)),
            comp_entry(
                15,
                texture_2d_array(TextureSampleType::Float { filterable: false }),
            ),
            comp_entry(37, sampler(SamplerBindingType::Filtering)),
            comp_entry(
                50,
                texture_cube(TextureSampleType::Float { filterable: true }),
            ),
        ],
    );
    let [write_id, read_id, direct_id] = [
        ("write_layers", &write),
        ("check_probe", &check),
        ("check_lamps", &check),
    ]
    .map(|(entry, layout)| {
        cache.queue_compute_pipeline(ComputePipelineDescriptor {
            layout: vec![layout.clone()],
            shader: probe.clone(),
            entry_point: Some(entry.into()),
            ..default()
        })
    });
    for _ in 0..8 {
        app.update();
    }
    let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
    let (fields, reflection) = IncidentLayers::traced(&device, UVec2::ONE);
    let mut pixels = Vec::new();
    for level in 0..3 {
        for face in 0..6 {
            for _ in 0..(4u32 >> level).pow(2) {
                pixels.extend_from_slice(&[16u8 + face * 16, 32 + 64 * level, 64, 255]);
            }
        }
    }
    let cube = device.create_texture_with_data(
        &queue,
        &TextureDescriptor {
            label: Some("direction and roughness"),
            size: Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 6,
            },
            mip_level_count: 3,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::MipMajor,
        &pixels,
    );
    let view = cube.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    let sampler = WorldSky::sampler(&device);
    let bytes = 86 * 16;
    let buf = |usage| {
        device.create_buffer(&BufferDescriptor {
            label: None,
            size: bytes,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buf(BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let staging = buf(BufferUsages::COPY_DST | BufferUsages::MAP_READ);
    let writer = device.create_bind_group(
        "write layers",
        &cache.get_bind_group_layout(&write),
        &[
            bg_entry(1, &fields.sky),
            bg_entry(2, &fields.bounce),
            bg_entry(19, &reflection),
        ],
    );
    let reader = device.create_bind_group(
        "read layers",
        &cache.get_bind_group_layout(&check),
        &[
            bg_entry(3, output.as_entire_binding()),
            bg_entry(15, &fields.both),
            bg_entry(37, &sampler),
            bg_entry(50, &view),
        ],
    );
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    for (id, group) in [
        (write_id, &writer),
        (read_id, &reader),
        (direct_id, &reader),
    ] {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
        pass.set_pipeline(cache.get_compute_pipeline(id).expect("sky test pipeline"));
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
    queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let data = slice.get_mapped_range();
    let read = |i: usize| Vec4::from_slice(&bytemuck::cast_slice::<u8, f32>(&data)[4 * i..][..4]);
    assert_eq!(read(0), Vec4::new(0.25, 0.5, 0.75, 1.5));
    assert_eq!(read(1), Vec4::new(3., 0.125, 7., 8.25));
    assert_eq!(read(2), Vec4::ZERO);
    let encoded = |red: f32, green: f32| (Vec3::new(red, green, 64.) * (2. / 255.)).extend(1.);
    // World +Z uses the -Z cube face. High roughness favours the normal.
    // Row 5 interpolates two mips, row 6 rotates +X onto the +Z face.
    for (row, want) in [
        (3, encoded(96., 96.)),
        (4, encoded(48., 160.)),
        (5, encoded(16., 64.)),
        (6, encoded(80., 96.)),
        // A sampled path needs the two opposite, unblurred faces.
        (9, encoded(80., 32.)),
        (10, encoded(96., 32.)),
    ] {
        assert!(
            read(row).abs_diff_eq(want, 0.005),
            "row {row}: {:?} vs {want:?}",
            read(row)
        );
    }
    assert_eq!(read(7), Vec4::W);
    assert_eq!(read(11), Vec4::ZERO);
    assert_eq!(read(12), Vec4::new(0.25, 0.5, 1.5, 0.5));
    assert_eq!(read(13), Vec4::new(-0.25, 0., 1., 1.));
    assert_eq!(read(14), Vec4::new(-0.125, 0., 0.5, 1.));
    assert_eq!(read(15), Vec4::W);
    assert_eq!(read(16), Vec4::W);
    assert_eq!(read(17), Vec4::new(1., 2., 3., 0.));
    assert_eq!(read(18), Vec4::W);
    assert_eq!(read(83), Vec4::new(0., 0., 1.5, 1.));
    assert_eq!(read(84), Vec4::ZERO);
    assert_eq!(read(85), Vec4::W);
    let mut indirect = Vec3::ZERO;
    for id in 19..83 {
        let row = read(id);
        assert_eq!(row.w, 128.);
        indirect += row.truncate() / 64.;
    }
    let want = Vec3::new(1., 0.5, 1.5);
    assert!(indirect.abs_diff_eq(want, 0.08), "direct {indirect:?}");
    println!("8192 direct samples averaged {indirect:?}, expected {want:?}");
    let a = 2_f32.powf(-4.64) * 0.5 + 0.0425 - 0.0275 * 0.5;
    let scale = 1.04 - 0.572 * 0.5 - 1.04 * a;
    let bias = 0.022 * 0.5 - 0.04 + 1.04 * a;
    let want = (Vec3::new(0.04, 0.20, 0.80) * scale + Vec3::splat(bias)).extend(1.);
    assert!(read(8).abs_diff_eq(want, 1e-5));
    drop(data);
    staging.unmap();
}

fn wake_decoder_source() -> String {
    let src = include_str!("../water_optics.wgsl");
    let optics =
        &src[src.find("const WAKE_STRIDE:").unwrap()..src.find("fn liquid_light(").unwrap()];
    let solar =
        &src[src.find("fn capillary_density(").unwrap()..src.find("fn wet_pulse_lobe(").unwrap()];
    let water = include_str!("../water_pass.wgsl");
    let regions = &water[water.find("struct GasRegionDraw {").unwrap()
        ..water.find("@group(0) @binding(14)").unwrap()];
    let weight = &water
        [water.find("fn impact_light_weight(").unwrap()..water.find("fn flash_mask(").unwrap()];
    let pulse =
        &src[src.find("fn wet_pulse_lobe(").unwrap()..src.find("const WAKE_STRIDE:").unwrap()];
    let sampling = include_str!("../gas_sampling.wgsl");
    let smoke =
        &sampling[sampling.find("fn smoke_span(").unwrap()..sampling.find("fn field(v:").unwrap()];
    let fixture = format!(
        r#"
{regions}
var<private> gas_regions:GasRegions;
var<private> blocked:bool;
const IMPACT_LIGHT_EPSILON:f32=0.00025;
fn trace_shadow_voxel(ro:vec3<f32>,rd:vec3<f32>,span:f32,actors:bool)->bool {{
    return !blocked && span>0. && actors;
}}
fn field_at(base:u32,v:vec3<f32>)->vec4<f32> {{
    return vec4(0.,0.,0.,select(.2,0.,base>0u));
}}
{weight}
{pulse}
{smoke}
fn flash_case()->vec3<f32> {{
    let up=vec3(0.,1.,0.);
    return wet_flashes(vec3(0.),up,up,.25,0.,0.);
}}
"#
    );
    // The hardware water lobe shares this exact helper with the surface
    // pass. Keep the test decoder bound to its production implementation.
    let common = include_str!("../terrain_common.wgsl");
    let start = common.find("fn safe_direction(").unwrap();
    let direction = &common[start..start + common[start..].find('}').unwrap() + 1];
    format!(
        r#"
@group(0) @binding(0) var<storage,read> ground_detail:array<u32>;
@group(0) @binding(1) var<storage,read_write> samples:array<vec4<f32>>;
{direction}
{optics}
{solar}
{fixture}
@compute @workgroup_size(8,8)
fn decode(@builtin(global_invocation_id) id:vec3<u32>) {{
    let p=vec2<f32>(id.xy)-vec2(127.5);
    let slot=id.y*256u+id.x;
    if slot==0u {{
        gas_regions.count.x=1u;
        gas_regions.regions[0].control.z=1.;
        gas_regions.regions[0].source=vec4(0.,12.,0.,20.);
        let hot=flash_case();
        gas_regions.regions[0].weapon.x=1.;
        let plasma=flash_case();
        gas_regions.regions[0].weapon.x=-1.;
        let steam=flash_case();
        gas_regions.regions[0].weapon.x=0.;
        blocked=true;
        let hidden=flash_case();
        blocked=false;
        gas_regions.regions[0].source.y=-10.;
        let deep=flash_case();
        gas_regions.regions[0].source.y=12.;
        gas_regions.count.x=0u;
        let quiet=flash_case();
        samples[262144u]=vec4(hot,plasma.z);
        samples[262145u]=vec4(length(steam),length(hidden),length(deep),length(quiet));
        let up=vec3(0.,1.,0.);
        let high=vec4(0.,123.,0.,2.);
        let a=vec3(2.,2.,2.);
        let b=vec3(10.,20.,10.);
        let pos=vec3(5.,0.,5.);
        // 20 units of constant density, entirely beyond the old 6.3 m cutoff.
        let far=smoke_transmission(0u,high,pos,up,a,b);
        let near=smoke_transmission(0u,high-vec4(0.,115.,0.,0.),pos,up,a,b);
        let miss=smoke_transmission(0u,high,pos+vec3(13.,0.,0.),up,a,b);
        let empty=smoke_transmission(1u,high,pos,up,a,b);
        samples[262146u]=vec4(far,near,miss,empty);
        // At a rough crossing the single hardware ray follows the coherent
        // slope. Reversing the fine band must keep both direction and width.
        let fine=vec2(.04,-.02);
        let swell=vec2(.13,.03);
        let side=vec3(0.,0.,1.);
        samples[262147u]=water_mesh_lobe(-up,side,.33,true,swell+fine,fine,32.);
        samples[262148u]=water_mesh_lobe(-up,side,.33,true,swell-fine,-fine,32.);
        samples[262149u]=water_mesh_lobe(-up,side,.33,false,swell+fine,fine,32.);
    }}
    samples[slot]=wake_surface(p*5.,1.);
    samples[slot+65536u]=wake_surface(p*20.,16.);
    samples[slot+131072u]=wake_surface(p*20.,55.);
    // Draw samples in slope space. The projected solid angle is nh^4 ds.
    // Rotate the normal by 36.87 degrees about Z to catch frame errors.
    let n=vec3(.6,.8,0.);
    let t=vec3(.8,-.6,0.);
    let slope=p/320.;
    let h=normalize(n+t*slope.x+vec3(0.,0.,slope.y));
    let nh=dot(h,n);
    let jac=nh*nh*nh*nh/(320.*320.);
    let calm=capillary_density(n,h,nh,vec3(0.)).x;
    let rough=capillary_density(n,h,nh,vec3(.004,.001,.0012)).x;
    samples[slot+196608u]=vec4(calm,rough,rough*slope.x*slope.y,
        rough*(slope.x*slope.x-slope.y*slope.y))*jac;
}}"#
    )
}

#[test]
fn submerged_wake_decoder_validates_with_the_production_water_lobe() {
    let source = wake_decoder_source();
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
}

/// Run the production shallow-water step and the actual surface decoder in one
/// submission. A lone mover and the same mover in slot 255 must produce the same
/// highlights even when the signed origin wraps through the toroidal state map.
#[test]
#[ignore = "requires a native Vulkan adapter"]
fn submerged_wake_reaches_optics_and_survives_tiling_on_vulkan() {
    let mut app = vulkan_app();
    let mut shaders = app.world_mut().resource_mut::<Assets<Shader>>();
    let step = shaders.add(Shader::from_wgsl(
        include_str!("../bin/blast/water_sim.wgsl"),
        "ford_step.wgsl",
    ));
    let reader = shaders.add(Shader::from_wgsl(
        wake_decoder_source(),
        "ford_decoder.wgsl",
    ));
    let world = app.sub_app(RenderApp).world();
    let device = world.resource::<RenderDevice>().clone();
    let queue = world.resource::<RenderQueue>().clone();
    let cache = world.resource::<PipelineCache>();
    let tex = || texture_2d(TextureSampleType::Float { filterable: false });
    let solve = BindGroupLayoutDescriptor::new(
        "step wet cells",
        &[
            comp_entry(0, uniform_buffer::<[Vec4; 3]>(false)),
            comp_entry(1, tex()),
            comp_entry(2, tex()),
            comp_entry(3, storage_buffer_read_only::<Vec<Vec4>>(false)),
            comp_entry(
                4,
                texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
            ),
            comp_entry(5, storage_buffer::<Vec<u32>>(false)),
        ],
    );
    let read = BindGroupLayoutDescriptor::new(
        "read optical field",
        &[
            comp_entry(0, storage_buffer_read_only::<Vec<u32>>(false)),
            comp_entry(1, storage_buffer::<Vec<Vec4>>(false)),
        ],
    );
    let [si, ri] =
        [(step, "step_ring", &solve), (reader, "decode", &read)].map(|(shader, entry, layout)| {
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                layout: vec![layout.clone()],
                shader,
                entry_point: Some(entry.into()),
                ..default()
            })
        });
    for _ in 0..8 {
        app.update();
    }
    let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
    let (solve_layout, read_layout) = (
        cache.get_bind_group_layout(&solve),
        cache.get_bind_group_layout(&read),
    );
    let mk = |size, usage| {
        device.create_buffer(&BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let desc = |format, usage| TextureDescriptor {
        label: None,
        size: Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    };
    let wet = device
        .create_texture_with_data(
            &queue,
            &desc(
                TextureFormat::R8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ),
            TextureDataOrder::MipMajor,
            &vec![64; 65536],
        )
        .create_view(&default());
    let sample = |last: bool, active: bool| {
        let mut inputs = vec![0u32; 2048 + 4096];
        let emit = if last { 255 } else { 0 };
        let mover: [f32; 8] = [
            0.,
            0.,
            34.,
            if active { 0.74 } else { 0. },
            0.,
            110.,
            1.,
            68.,
        ];
        inputs[8 * emit..8 * emit + 8].copy_from_slice(&mover.map(f32::to_bits));
        // Both 32x32 m and 128x128 m footprints around the centre cover
        // the hull, stern, and full support of the finite-range impulse.
        for ring in 0..2 {
            for z in 6..10 {
                for x in 6..10 {
                    inputs[2048 + ((ring * 16 + z) * 16 + x) * 8 + 7] = 1u32 << 31;
                }
            }
        }
        let inp = mk(
            (inputs.len() * 4) as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        );
        queue.write_buffer(&inp, 0, bytemuck::cast_slice(&inputs));
        let tail = wakes::WakeField(mk(
            wakes::TOTAL_BYTES,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        ));
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        for (ring, pitch) in [5f32, 20.].into_iter().enumerate() {
            let state = [0, 1].map(|_| {
                device
                    .create_texture(&desc(
                        TextureFormat::Rgba16Float,
                        TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                    ))
                    .create_view(&default())
            });
            let mut params = [0u32; 12];
            params[..4].fill((-128i32) as u32);
            params[4..].copy_from_slice(
                &[
                    pitch * 0.1,
                    pitch,
                    1. / 32.,
                    0.,
                    0.,
                    0.,
                    (emit + 1) as f32,
                    ring as f32,
                ]
                .map(f32::to_bits),
            );
            let u = mk(48, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
            queue.write_buffer(&u, 0, bytemuck::cast_slice(&params));
            let groups = [0, 1].map(|a| {
                device.create_bind_group(
                    "water step",
                    &solve_layout,
                    &[
                        bg_entry(0, u.as_entire_binding()),
                        bg_entry(1, &state[a]),
                        bg_entry(2, &wet),
                        bg_entry(3, inp.as_entire_binding()),
                        bg_entry(4, &state[1 - a]),
                        bg_entry(5, tail.binding()),
                    ],
                )
            });
            for i in 0..32 {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(cache.get_compute_pipeline(si).expect("solve pipeline"));
                pass.set_bind_group(0, &groups[i & 1], &[]);
                pass.dispatch_workgroups(32, 32, 1);
            }
        }
        let bytes = (4 * 65536 + 6) * 16;
        let out = mk(bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let staging = mk(bytes, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let readback = device.create_bind_group(
            "decode",
            &read_layout,
            &[
                bg_entry(0, tail.0.as_entire_binding()),
                bg_entry(1, out.as_entire_binding()),
            ],
        );
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(cache.get_compute_pipeline(ri).expect("decode pipeline"));
            pass.set_bind_group(0, &readback, &[]);
            pass.dispatch_workgroups(32, 32, 1);
        }
        encoder.copy_buffer_to_buffer(&out, 0, &staging, 0, bytes);
        queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range();
        bytemuck::cast_slice::<u8, [f32; 4]>(&data).to_vec()
    };
    let calm = sample(false, false);
    let (still, distribution) = calm.split_at(3 * 65536);
    let (distribution, checks) = distribution.split_at(65536);
    let [r, g, b, plasma] = checks[0];
    println!("surface pulse and smoke chord {checks:?}");
    assert!(r.is_finite() && r > g && g > b && b > 0. && plasma > b);
    assert_eq!(checks[1], [0.; 4], "steam/hidden/submerged/quiet");
    let [far, near, miss, empty] = checks[2];
    let expected = (-20f32 * 0.2 * 0.46 / 9.).exp();
    assert!((near - expected).abs() < 1e-5 && (far - near).abs() < 1e-5);
    assert_eq!([miss, empty], [1., 1.]);
    for (a, b) in checks[3].iter().zip(checks[4]) {
        assert!((*a - b).abs() <= 1e-5, "fine band steered a hardware ray");
    }
    let [x, y, z, rough] = checks[3];
    assert!(x > 0.2 && y > 0.9 && z > 0.04 && rough > 0.5);
    assert_eq!(checks[5], [0., 0., 1., 0.33]);

    assert!(still.iter().flatten().all(|x| *x == 0.));
    let mut moments = [0.0f64; 4];
    for pixel in distribution {
        for (dst, value) in moments.iter_mut().zip(pixel) {
            *dst += f64::from(*value);
        }
    }
    println!("solar slope mass, covariance and anisotropy {moments:?}");
    for (measured, expected) in moments.into_iter().zip([1.0f64, 1.0, 0.0012, 0.003]) {
        assert!((measured / expected - 1.0).abs() < 0.015);
    }
    let live = sample(false, true);
    let tiled = sample(true, true);
    assert!(
        live.iter().zip(&tiled).all(|(a, b)| a == b),
        "emitter slot changed the surface"
    );
    for (ring, field) in live[..3 * 65536].chunks_exact(65536).enumerate() {
        assert!(field
            .iter()
            .flatten()
            .all(|n| n.is_finite() && n.abs() <= 1.));
        let angled = field.iter().filter(|v| v[0] != 0. || v[1] != 0.).count();
        let foamy = field.iter().filter(|v| v[2] > 0.).count();
        let peak = field.iter().fold(0f32, |p, v| p.max(v[2]));
        println!("wake {ring} inclined={angled} foam={foamy} peak={peak}");
        if ring < 2 {
            assert!(angled > 0 && (1..4096).contains(&foamy) && peak < 0.85);
        } else {
            assert!(field.iter().flatten().all(|x| *x == 0.));
        }
    }
}
