use super::*;
use bevy::mesh::VertexAttributeValues;
use fx::Fx;
use render::fragment_gpu::{FragmentGpuInput, MESHLET_VERTICES};
use sim_core::damage::V3;

fn gpu_app() -> App {
    let mut app = lifecycle_tests::app();
    app.init_resource::<FragmentGpuInput>();
    app.world_mut().resource_mut::<moving::Visual>().gpu_fragments = true;
    app
}

fn quat_rotate_test(q: Quat, v: Vec3) -> Vec3 {
    let t = 2.0 * q.xyz().cross(v);
    v + q.w * t + q.xyz().cross(t)
}

/// Extract expanded world-space triangle corners `[px, py, pz, nx, ny, nz, r, g, b, a]`
/// quantized to `1e-4` from Bevy ECS `Piece` / `RestingBatch` meshes.
fn ecs_triangle_corners(app: &mut App) -> (Vec<[i64; 10]>, usize, usize) {
    let world = app.world_mut();
    let mut parents_q = world.query::<&Transform>();
    let parents: BTreeMap<Entity, Transform> = world
        .query::<(Entity, &Transform)>()
        .iter(world)
        .map(|(e, t)| (e, *t))
        .collect();
    let _ = &mut parents_q;

    let mut query = world.query::<(
        &Mesh3d,
        &Transform,
        Option<&ChildOf>,
        Option<&Piece>,
        Option<&batches::RestingBatch>,
        Option<&Surface>,
    )>();
    let meshes = world.resource::<Assets<Mesh>>();
    let mut corners = Vec::new();
    let mut piece_entities = 0usize;
    let mut batch_entities = 0usize;
    for (handle, local_tr, child_of, piece, batch, surface) in query.iter(world) {
        if piece.is_some() {
            piece_entities += 1;
        }
        if batch.is_some() {
            batch_entities += 1;
        }
        if piece.is_none() && batch.is_none() && surface.is_none() {
            continue;
        }
        let tr = child_of
            .and_then(|c| parents.get(&c.parent()).copied())
            .map_or(*local_tr, |p| p.mul_transform(*local_tr));
        let mesh = meshes.get(&handle.0).unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        let Some(VertexAttributeValues::Float32x4(colours)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing vertex colours");
        };
        for vi in mesh.indices().unwrap().iter() {
            let p = tr.transform_point(Vec3::from(positions[vi]));
            let n = (tr.rotation * Vec3::from(normals[vi])).normalize_or_zero();
            let c = colours[vi];
            let vals = [p.x, p.y, p.z, n.x, n.y, n.z, c[0], c[1], c[2], c[3]];
            corners.push(vals.map(|v| (v * 10000.0).round() as i64));
        }
    }
    let piece_count = world.query::<&Piece>().iter(world).count();
    let _ = piece_entities;
    corners.sort_unstable();
    (corners, piece_count, batch_entities)
}

/// Extract expanded world-space triangle corners from `FragmentGpuInput` (evaluating the
/// exact GPU shader math) plus any ECS `chunk.is_some()` section children.
fn gpu_triangle_corners(app: &mut App) -> (Vec<[i64; 10]>, usize, usize) {
    let (mut corners, piece_count, batch_count) = ecs_triangle_corners(app);
    let gpu = app.world().resource::<FragmentGpuInput>();
    let alpha = gpu.alpha;
    let metric_mode = gpu.metric_mode;
    let active = gpu.active_motion();
    let palette = gpu.palette.colours();

    for slot in gpu.cpu_mirror() {
        if !slot.is_live() {
            continue;
        }
        let scale = slot.pos_scale[3];
        let mut pos = Vec3::new(slot.pos_scale[0], slot.pos_scale[1], slot.pos_scale[2]);
        let mut rot = Quat::from_array(slot.rot_curr);
        let a_idx = slot.active_idx();
        if a_idx != u32::MAX {
            let m = active[a_idx as usize];
            let delta = Vec3::new(m.delta_pos[0], m.delta_pos[1], m.delta_pos[2]);
            pos -= delta * (1.0 - alpha);
            let rot_prev = Quat::from_array(m.rot_prev);
            rot = rot_prev.lerp(rot, alpha).normalize();
        }
        let base_col = palette[slot.colour_id() as usize];
        let verts = gpu.mega_mesh.mesh_vertices(slot.lod0_mesh_id());
        assert_eq!(verts.len() % MESHLET_VERTICES, 0);
        for tri in verts.chunks_exact(3) {
            let p0 = Vec3::new(tri[0].pos_shade[0], tri[0].pos_shade[1], tri[0].pos_shade[2]);
            let p1 = Vec3::new(tri[1].pos_shade[0], tri[1].pos_shade[1], tri[1].pos_shade[2]);
            let p2 = Vec3::new(tri[2].pos_shade[0], tri[2].pos_shade[1], tri[2].pos_shade[2]);
            if (p1 - p0).cross(p2 - p0).length_squared() <= 1e-12 {
                // Padded degenerate triangle at tail of meshlet.
                continue;
            }
            for v in tri {
                let lp = Vec3::new(v.pos_shade[0], v.pos_shade[1], v.pos_shade[2]) * scale;
                let ln = Vec3::new(v.normal_pad[0], v.normal_pad[1], v.normal_pad[2]);
                let wp = pos + quat_rotate_test(rot, lp);
                let wn = quat_rotate_test(rot, ln).normalize_or_zero();
                let shade = if metric_mode > 0 { 1.0 } else { v.pos_shade[3] };
                let c = [
                    base_col[0] * shade,
                    base_col[1] * shade,
                    base_col[2] * shade,
                    1.0,
                ];
                let vals = [wp.x, wp.y, wp.z, wn.x, wn.y, wn.z, c[0], c[1], c[2], c[3]];
                corners.push(vals.map(|x| (x * 10000.0).round() as i64));
            }
        }
    }
    corners.sort_unstable();
    (corners, piece_count, batch_count)
}

fn mixed_fixture() -> Vec<sim_core::burst::Fragment> {
    let c45 = Fx::from_ratio(707107, 1000000);
    (0..1024)
        .map(|i| {
            let mut f = lifecycle_tests::piece(i + 1);
            f.position = V3::new(
                Fx::from_int((i % 32) as i32 * 3),
                Fx::from_int(14 + (i % 5) as i32),
                Fx::from_int((i / 32) as i32 * 3),
            );
            f.material = [1, 2, 3, 4, 6, 7, 8, 13, 14, 16][i as usize % 10];
            if i % 5 == 0 && !matches!(f.material, 13 | 14 | 16) {
                f.paint = Some([0, (i % 7) as u8 * 35, (i % 5) as u8]);
            }
            f.mm = [50, 100, 200][i as usize % 3];
            if i % 4 == 0 {
                f.shape = u64::MAX;
                f.side = 4;
                f.count = 64;
            } else if i % 9 == 0 {
                f.shape = 1 | (1 << 1) | (1 << 4) | (1 << 16);
                f.side = 4;
                f.count = 4;
            } else if i % 3 == 0 {
                f.shape = 3;
                f.side = 2;
                f.count = 2;
            }
            if i % 7 == 0 {
                f.basis = [
                    V3::new(c45, Fx::ZERO, c45),
                    V3::UP,
                    V3::new(c45.neg(), Fx::ZERO, c45),
                ];
            } else if i % 11 == 0 {
                f.basis = [
                    V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
                    V3::UP,
                    V3::new(Fx::ONE.neg(), Fx::ZERO, Fx::ZERO),
                ];
            }
            f
        })
        .collect()
}

#[test]
fn gpu_instancer_matches_exact_world_vertices_normals_and_colours_with_zero_bulk_entities() {
    use sim_core::{
        burst::chunk::{Chunk, Shape},
        damage::Frame,
    };
    let (mut control, mut instanced) = (lifecycle_tests::app(), gpu_app());
    let template = voxel::unit::tank();
    let cell = [template.core.0, template.core.1, template.core.2];
    let frame = Frame::new(&template, V3::ZERO, 0, V3::UP);

    for app in [&mut control, &mut instanced] {
        let mut pieces = mixed_fixture();
        let mut shape = Shape::default();
        shape.add(cell, template.turret_y);
        let mut section = lifecycle_tests::piece(9999);
        section.position = V3::new(Fx::from_int(20), Fx::from_int(18), Fx::from_int(20));
        section.paint = Some([1, 0, 0]);
        section.chunk = Some(Box::new(Chunk::new(0, 1, vec![cell], [frame; 2], shape)));
        pieces.push(section);

        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.units = vec![sim_core::blast::RangeUnit::of_kind(
            modding::range::RangeUnitKind::Tank,
            [0, 16, 0],
        )];
        scene.sim.matter.debris.fragments = pieces;
    }

    let hash_before = instanced.world().resource::<Scene>().sim.matter.debris.hash();
    control.update();
    instanced.update();
    assert_eq!(
        instanced.world().resource::<Scene>().sim.matter.debris.hash(),
        hash_before,
        "render mutated authoritative debris"
    );

    let (expected_corners, control_pieces, _) = ecs_triangle_corners(&mut control);
    let (actual_corners, gpu_pieces, gpu_batches) = gpu_triangle_corners(&mut instanced);
    assert_eq!(control_pieces, 1025);
    assert_eq!(
        gpu_pieces, 1,
        "only the single chunk.is_some() section may spawn a Piece entity"
    );
    assert_eq!(gpu_batches, 0, "GPU instancer must spawn 0 RestingBatch entities");
    assert_eq!(expected_corners.len(), actual_corners.len());
    for (a, b) in expected_corners.iter().zip(&actual_corners) {
        for k in 0..10 {
            assert!(
                (a[k] - b[k]).abs() <= 1,
                "vertex/normal/colour mismatch beyond 1e-4: {a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn wake_from_sleep_interpolates_smoothly_without_history_capture_and_moving_before_skips_bulk() {
    let mut app = gpu_app();
    let mut f = lifecycle_tests::piece(42);
    f.position = V3::new(Fx::from_int(10), Fx::from_int(15), Fx::from_int(20));
    let mut section = lifecycle_tests::piece(43);
    {
        use sim_core::{
            burst::chunk::{Chunk, Shape},
            damage::Frame,
        };
        let template = voxel::unit::tank();
        let cell = [template.core.0, template.core.1, template.core.2];
        let mut shape = Shape::default();
        shape.add(cell, template.turret_y);
        let frame = Frame::new(&template, V3::ZERO, 0, V3::UP);
        section.chunk = Some(Box::new(Chunk::new(0, 1, vec![cell], [frame; 2], shape)));
    }
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.units = vec![sim_core::blast::RangeUnit::of_kind(
            modding::range::RangeUnitKind::Tank,
            [0, 16, 0],
        )];
        scene.sim.matter.debris.fragments = vec![f, section];
    }
    app.update();

    // Verify `moving::before` captures ONLY `chunk.is_some()` when `gpu_fragments` is active.
    {
        let window = render::gas::TerrainWindow::default();
        let world = app.world_mut();
        world.resource_scope(|world, mut visual: Mut<moving::Visual>| {
            let scene = world.resource::<Scene>();
            moving::before(&scene.sim, &mut visual, &window);
            assert_eq!(
                visual.fragments.len(),
                1,
                "History captured bulk chunk.is_none() fragments despite GPU instancer"
            );
            assert!(visual.fragments.get(&42).is_none());
            assert!(visual.fragments.get(&43).is_some());
        });
    }

    // Now clear History completely and wake fragment 42 with both translation and 90 deg rotation.
    app.world_mut()
        .resource_mut::<moving::Visual>()
        .fragments
        .capture([]);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene.acc = 0.0125; // alpha = 0.25
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.resting = false;
        f.velocity = V3::new(Fx::from_int(8), Fx::ZERO, Fx::ZERO);
        f.position.x = Fx::from_int(18);
        f.basis = [
            V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            V3::UP,
            V3::new(Fx::ONE.neg(), Fx::ZERO, Fx::ZERO),
        ];
    }
    app.update();

    let gpu = app.world().resource::<FragmentGpuInput>();
    assert!((gpu.alpha - 0.25).abs() < 1e-6);
    let slot = gpu.cpu_mirror()[0];
    assert_ne!(slot.active_idx(), u32::MAX);
    let motion = gpu.active_motion()[slot.active_idx() as usize];
    assert!((motion.delta_pos[0] - 8.0).abs() < 1e-5);
    let interp_x = slot.pos_scale[0] - motion.delta_pos[0] * (1.0 - gpu.alpha);
    assert!((interp_x - 12.0).abs() < 1e-5, "expected 25% wake lerp 10->18 = 12, got {interp_x}");
    let q_prev = Quat::from_array(motion.rot_prev);
    let q_curr = Quat::from_array(slot.rot_curr);
    assert!(q_prev.dot(q_curr) >= 0.0);
    let q_mid = q_prev.lerp(q_curr, 0.5).normalize();
    assert!(q_mid.is_finite() && (q_mid.length() - 1.0).abs() < 1e-5);
}

#[test]
fn exact_join_snaps_immediately_without_sideways_owner_centre_shift() {
    let mut app = gpu_app();
    let mut a = lifecycle_tests::piece(7);
    a.material = 2;
    a.position = V3::new(
        Fx::from_ratio(97, 2),
        Fx::from_ratio(25, 2),
        Fx::from_ratio(97, 2),
    );
    let mut b = lifecycle_tests::piece(8);
    b.material = 2;
    b.position = a.position;
    b.position.x = b.position.x.add(Fx::ONE);
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = vec![a, b];
    app.update();

    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene.acc = 0.0125; // alpha = 0.25
        scene.sim.matter.debris.fragments.truncate(1);
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.shape = 3;
        f.side = 2;
        f.count = 2;
        f.mass_g = 2;
        f.position.x = Fx::from_int(49);
    }
    app.update();

    let gpu = app.world().resource::<FragmentGpuInput>();
    let live: Vec<_> = gpu.cpu_mirror().iter().filter(|s| s.is_live()).collect();
    assert_eq!(live.len(), 1);
    assert_eq!(
        live[0].active_idx(),
        u32::MAX,
        "resting exact join must snap without owner-centre interpolation"
    );
    assert_eq!(live[0].pos_scale[0], 49.0);
    assert_eq!(live[0].pos_scale[1], 12.5);
    assert_eq!(live[0].pos_scale[2], 48.5);
    assert!(gpu.active_motion().is_empty());

    // World bounds of the merged shape must match physics exactly even at alpha = 0.25.
    let (corners, _, _) = gpu_triangle_corners(&mut app);
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for c in &corners {
        let p = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 10000.0;
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let f = &app.world().resource::<Scene>().sim.matter.debris.fragments[0];
    let (b_lo, b_hi) = f.bounds();
    let centre = pos([f.position.x, f.position.y, f.position.z]);
    assert!((lo - (centre + pos(b_lo))).abs().max_element() < 2e-4);
    assert!((hi - (centre + pos(b_hi))).abs().max_element() < 2e-4);
}

#[test]
fn landing_transition_finishes_smooth_motion_for_one_tick_then_sleeps_and_gates_zero_step_frames() {
    let mut app = gpu_app();
    let mut f = lifecycle_tests::piece(11);
    f.resting = false;
    f.position = V3::new(Fx::from_int(10), Fx::from_int(14), Fx::from_int(10));
    f.velocity = V3::new(Fx::from_int(4), Fx::ZERO, Fx::ZERO);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene.acc = 0.0;
        scene.sim.matter.debris.fragments = vec![f];
    }
    app.update();

    // Tick 2: fragment lands (`!resting -> resting`) with unchanged `(shape, side, mm)` at x = 14.
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.tick = 2;
        scene.acc = 0.0125; // alpha = 0.25
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.resting = true;
        f.velocity = V3::ZERO;
        f.position.x = Fx::from_int(14);
    }
    app.update();

    let rev_at_tick2 = {
        let gpu = app.world().resource::<FragmentGpuInput>();
        let slot = gpu.cpu_mirror()[0];
        assert_ne!(slot.active_idx(), u32::MAX, "landing tick must keep ActiveMotion");
        let m = gpu.active_motion()[slot.active_idx() as usize];
        assert!((m.delta_pos[0] - 4.0).abs() < 1e-5);
        gpu.revision()
    };

    // Fast 0-step render frame (same tick/generation/mode/len, new acc -> alpha = 0.75):
    // must update alpha WITHOUT bumping slot revision!
    app.world_mut().resource_mut::<Scene>().acc = 0.0375;
    app.update();
    {
        let gpu = app.world().resource::<FragmentGpuInput>();
        assert!((gpu.alpha - 0.75).abs() < 1e-6);
        assert_eq!(
            gpu.revision(),
            rev_at_tick2,
            "0-step frame rescanned fragments instead of taking fast gate"
        );
    }

    // Tick 3: remains resting -> transitions cleanly to sleep (`active_idx == u32::MAX`).
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.tick = 3;
        scene.acc = 0.0125;
    }
    app.update();
    let gpu = app.world().resource::<FragmentGpuInput>();
    assert_eq!(gpu.cpu_mirror()[0].active_idx(), u32::MAX);
    assert!(gpu.active_motion().is_empty());
}

#[test]
fn birth_back_projection_eliminates_first_tick_freeze_without_extruding_into_solid_ground() {
    let mut app = gpu_app();
    let ground_y = app.world().resource::<Scene>().sim.ground_level();
    // Initial sync at tick 0 with empty fragments.
    app.world_mut().resource_mut::<Scene>().paused = false;
    app.update();

    // Tick 1: spawn one high-altitude airborne shard and one low shard right above solid terrain.
    let mut high = lifecycle_tests::piece(101);
    high.resting = false;
    high.position = V3::new(
        Fx::from_int(60),
        Fx::from_int(ground_y + 30),
        Fx::from_int(60),
    );
    high.velocity = V3::new(Fx::ZERO, Fx::from_int(4), Fx::ZERO);

    let mut near_ground = lifecycle_tests::piece(102);
    near_ground.resting = false;
    // Place just 0.55 units above solid ground with upward post-bounce velocity = +8 units/tick:
    // naive `pos_curr - vel` would place `pos_prev` 7.45 units underground!
    near_ground.position = V3::new(
        Fx::from_int(60),
        Fx::from_int(ground_y).add(Fx::from_ratio(55, 100)),
        Fx::from_int(60),
    );
    near_ground.velocity = V3::new(Fx::ZERO, Fx::from_int(8), Fx::ZERO);

    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert!(scene.sim.world.solid(60, (ground_y - 1) as u32, 60));
        assert!(!scene.sim.world.solid(60, ground_y as u32, 60));
        scene.sim.tick = 1;
        scene.acc = 0.0; // alpha = 0.0 (birth instant)
        scene.sim.matter.debris.fragments = vec![high, near_ground];
    }
    app.update();

    let gpu = app.world().resource::<FragmentGpuInput>();
    let s_high = gpu.cpu_mirror()[0];
    assert_ne!(s_high.active_idx(), u32::MAX);
    let m_high = gpu.active_motion()[s_high.active_idx() as usize];
    assert!(
        (m_high.delta_pos[1] - 4.0).abs() < 1e-5,
        "unobstructed airborne birth must back-project full 1-tick displacement"
    );

    let s_low = gpu.cpu_mirror()[1];
    let prev_low_y = if s_low.active_idx() == u32::MAX {
        s_low.pos_scale[1]
    } else {
        s_low.pos_scale[1] - gpu.active_motion()[s_low.active_idx() as usize].delta_pos[1]
    };
    assert!(
        prev_low_y >= ground_y as f32 + 0.4,
        "birth back-projection extruded underground: prev_y={prev_low_y}, ground={ground_y}"
    );
}

#[test]
fn compaction_reorder_reclaim_and_reset_reuse_freelist_slots_without_high_water_growth() {
    let (mut control, mut instanced) = (lifecycle_tests::app(), gpu_app());
    for app in [&mut control, &mut instanced] {
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .matter
            .debris
            .fragments = (1..=256).map(lifecycle_tests::piece).collect();
    }
    control.update();
    instanced.update();
    let peak_hw = instanced.world().resource::<FragmentGpuInput>().high_water();
    assert_eq!(peak_hw, 256);

    // Remove half, rotate, swap, and spawn 64 new IDs -> must fit inside existing 256 slots!
    for app in [&mut control, &mut instanced] {
        let frags = &mut app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .matter
            .debris
            .fragments;
        frags.retain(|f| f.id % 2 == 0);
        frags.rotate_left(17);
        frags.swap(3, 55);
        for new_id in 1000..1064 {
            frags.push(lifecycle_tests::piece(new_id));
        }
    }
    control.update();
    instanced.update();
    assert_eq!(
        instanced.world().resource::<FragmentGpuInput>().high_water(),
        peak_hw,
        "reclaimed freelist slots were not reused"
    );
    let (a, _, _) = ecs_triangle_corners(&mut control);
    let (b, _, _) = gpu_triangle_corners(&mut instanced);
    assert_eq!(a, b);

    // Generation reset clears high_water and rebuilds cleanly.
    for app in [&mut control, &mut instanced] {
        let mut s = app.world_mut().resource_mut::<Scene>();
        s.generation += 1;
        s.sim.matter.debris.fragments = (1..=12).map(lifecycle_tests::piece).collect();
    }
    control.update();
    instanced.update();
    assert_eq!(
        instanced.world().resource::<FragmentGpuInput>().high_water(),
        12
    );
    let (a, _, _) = ecs_triangle_corners(&mut control);
    let (b, _, _) = gpu_triangle_corners(&mut instanced);
    assert_eq!(a, b);
}

#[test]
fn laboratory_metric_modes_recolor_all_gpu_slots_and_restore_exact_rubble_shading() {
    let mut app = gpu_app();
    let mut pieces = mixed_fixture();
    pieces.truncate(128);
    pieces[5].velocity.x = Fx::from_int(2);
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = pieces;

    let mut inst = instancer::Instancer::default();
    app.world_mut()
        .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
            let scene = world.resource::<Scene>();
            inst.sync(scene, 0, 1.0, &mut gpu);
        });
    let (baseline_mode0, _, _) = gpu_triangle_corners(&mut app);

    for mode in [1u8, 3, 4, 5, 6, 10] {
        app.world_mut()
            .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
                let scene = world.resource::<Scene>();
                inst.sync(scene, mode, 1.0, &mut gpu);
            });
        let scene = app.world().resource::<Scene>();
        let gpu = app.world().resource::<FragmentGpuInput>();
        assert_eq!(gpu.metric_mode, mode);
        let palette = gpu.palette.colours();
        for (idx, f) in scene.sim.matter.debris.fragments.iter().enumerate() {
            let slot = gpu.cpu_mirror()[idx];
            let actual = palette[slot.colour_id() as usize];
            let expected = laboratory::fragment_metric_colour(f, &scene.sim, mode);
            for ch in 0..3 {
                assert!(
                    (actual[ch] - expected[ch]).abs() < 1e-5,
                    "mode {mode} slot {idx} colour mismatch: {actual:?} vs {expected:?}"
                );
            }
        }
    }

    // Switching back to mode 0 restores exact per-shard rubble shading and paint.
    app.world_mut()
        .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
            let scene = world.resource::<Scene>();
            inst.sync(scene, 0, 1.0, &mut gpu);
        });
    let (restored_mode0, _, _) = gpu_triangle_corners(&mut app);
    assert_eq!(baseline_mode0, restored_mode0);
}

#[test]
fn map_scale_24km_coordinates_compute_exact_f64_motion_deltas_without_f32_cancellation() {
    let mut app = gpu_app();
    // 240,000 world units = 24.0 km at 100 mm/unit (`f32` ULP here is 0.015625 units = 1.56 mm!).
    let base_x = Fx::from_int(240_000);
    let step_x = Fx::from_ratio(3, 100); // 0.03 units = 3.0 mm
    let mut f = lifecycle_tests::piece(777);
    f.resting = false;
    f.position = V3::new(base_x, Fx::from_int(20), base_x);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene.sim.matter.debris.fragments = vec![f];
    }
    app.update();

    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.tick = 2;
        scene.acc = 0.025;
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.position.x = base_x.add(step_x);
        f.velocity.x = step_x;
    }
    app.update();

    let gpu = app.world().resource::<FragmentGpuInput>();
    let slot = gpu.cpu_mirror()[0];
    let delta_x = gpu.active_motion()[slot.active_idx() as usize].delta_pos[0];
    assert!(
        (delta_x - 0.03).abs() < 1e-6,
        "24 km f32 cancellation corrupted delta_pos: expected 0.03, got {delta_x}"
    );
}

#[test]
fn linear_cursor_lookahead_and_relock_prevent_hashmap_probe_storm_after_retirements() {
    let mut app = gpu_app();
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = (1..=10_000).map(lifecycle_tests::piece).collect();

    let mut inst = instancer::Instancer::default();
    app.world_mut()
        .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
            let scene = world.resource::<Scene>();
            inst.sync(scene, 0, 1.0, &mut gpu);
        });
    assert_eq!(inst.live_count(), 10_000);

    // Tick 1: retire the VERY FIRST fragment (id == 1) and scattered clusters (ids 500..505):
    // 16-entry lookahead must absorb all of them with ZERO HashMap probes!
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene
            .sim
            .matter
            .debris
            .fragments
            .retain(|f| f.id != 1 && !(500..=505).contains(&f.id));
    }
    app.world_mut()
        .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
            let scene = world.resource::<Scene>();
            inst.sync(scene, 0, 1.0, &mut gpu);
        });
    assert_eq!(
        inst.last_hashmap_probes, 0,
        "early retirement caused HashMap probe storm: {}",
        inst.last_hashmap_probes
    );

    // Tick 2: retire a large 200-fragment cluster (ids 2000..2200) + swap_remove tail into index 5:
    // monotonic re-lock must re-align cursor in <= 2 HashMap probes across ~9,800 survivors!
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.tick = 2;
        let frags = &mut scene.sim.matter.debris.fragments;
        frags.retain(|f| !(2000..2200).contains(&f.id));
        frags.swap_remove(5);
    }
    app.world_mut()
        .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
            let scene = world.resource::<Scene>();
            inst.sync(scene, 0, 1.0, &mut gpu);
        });
    assert!(
        inst.last_hashmap_probes <= 2,
        "large cluster retirement + swap_remove stalled cursor: {} probes",
        inst.last_hashmap_probes
    );
}

#[test]
fn paused_frames_run_single_cleanup_pass_then_cache_until_scene_or_render_seq_changes() {
    let mut app = gpu_app();
    app.insert_resource(Workshop::new(None, false))
        .init_resource::<fire::Effects>()
        .init_resource::<GasInput>()
        .init_resource::<Time<Real>>()
        .add_systems(Update, animate_energy.before(draw));
    app.world()
        .resource::<GasInput>()
        .ready
        .store(true, std::sync::atomic::Ordering::Release);

    let mut f = lifecycle_tests::piece(901);
    f.resting = false;
    f.position = V3::new(Fx::from_int(10), Fx::from_int(20), Fx::from_int(10));
    f.velocity = V3::new(Fx::from_int(4), Fx::ZERO, Fx::ZERO);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.sim.tick = 1;
        scene.acc = 0.0125;
        scene.sim.matter.debris.fragments = vec![f];
    }
    app.update();
    let active_slot = app.world().resource::<FragmentGpuInput>().cpu_mirror()[0].active_idx();
    assert_ne!(active_slot, u32::MAX);

    // Same-tick metric/look refresh while unpaused preserves active motion interpolation.
    {
        let mut inst = instancer::Instancer::default();
        app.world_mut()
            .resource_scope(|world, mut gpu: Mut<FragmentGpuInput>| {
                let mut s = world.resource_mut::<Scene>();
                s.sim.tick = 1;
                inst.sync(&s, 0, 0.5, &mut gpu);
                s.sim.tick = 2;
                s.sim.matter.debris.fragments[0].position.x = Fx::from_int(12);
                inst.sync(&s, 0, 0.5, &mut gpu);
                assert_eq!(gpu.active_motion().len(), 1);
                inst.sync(&s, 3, 0.5, &mut gpu);
                assert_eq!(
                    gpu.active_motion().len(),
                    1,
                    "same-tick metric refresh dropped active motion interpolation"
                );
            });
    }

    // Transition `running -> paused`: first paused frame MUST clear `active_idx` and `active_motion`.
    app.world_mut().resource_mut::<Scene>().paused = true;
    app.update();
    let rev_after_pause_cleanup = {
        let gpu = app.world().resource::<FragmentGpuInput>();
        assert_eq!(gpu.cpu_mirror()[0].active_idx(), u32::MAX);
        assert!(gpu.active_motion().is_empty());
        gpu.revision()
    };

    // Subsequent idle paused frames (with `animate_energy` running every frame!) hit the O(1) cache!
    app.update();
    app.update();
    assert_eq!(
        app.world().resource::<FragmentGpuInput>().revision(),
        rev_after_pause_cleanup,
        "idle paused frames with live animate_energy rescanned/reuploaded fragments"
    );

    // Mutating fragments while paused via `ResMut<Scene>` invalidates the cache immediately.
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments[0]
        .position
        .x = Fx::from_int(25);
    app.update();
    let gpu = app.world().resource::<FragmentGpuInput>();
    assert_eq!(gpu.cpu_mirror()[0].pos_scale[0], 25.0);
    assert!(gpu.revision() > rev_after_pause_cleanup);
}

#[test]
fn soil_prisms_use_survey_texels_only_for_unpainted_minerals() {
    let mut app = gpu_app();
    let mut pieces = Vec::new();
    for material in [1, 2, 3, 4, 5, 6, 7, 8, 13, 14, 16] {
        for paint in [None, Some([1, 5, 0])] {
            let mut f = lifecycle_tests::piece(pieces.len() as u64 + 1);
            f.position = V3::new(Fx::from_int(pieces.len() as i32), Fx::from_int(14), Fx::ZERO);
            f.material = material;
            f.paint = paint;
            pieces.push(f);
        }
    }
    app.world_mut().resource_mut::<Scene>().sim.matter.debris.fragments = pieces;
    app.update();
    let gpu = app.world().resource::<FragmentGpuInput>();
    let palette = gpu.palette.colours();
    let pieces = &app.world().resource::<Scene>().sim.matter.debris.fragments;
    assert_eq!(gpu.cpu_mirror().iter().filter(|s| s.is_live()).count(), pieces.len());
    for slot in gpu.cpu_mirror().iter().filter(|s| s.is_live()) {
        let f = &pieces[slot.pos_scale[0].round() as usize];
        assert_eq!(slot.material(), f.material);
        let mineral = f.paint.is_none() && matches!(f.material, 1 | 6 | 7 | 8);
        assert_eq!(palette[slot.colour_id() as usize][3] < 0.5, mineral);
    }
}

#[test]
fn soil_prisms_match_shared_gpu_meshes_and_picking_without_affecting_hulls() {
    use render::model::clod::{CLOD_FORMS, FIRST_CLOD};
    let app = lifecycle_tests::app();
    let scene = app.world().resource::<Scene>();
    let mut mega = render::fragment_gpu::MegaMesh::new();
    let mut seen = std::collections::BTreeSet::new();
    for id in 1..=96 {
        let mut f = lifecycle_tests::piece(id);
        f.paint = None;
        f.material = 1;
        f.shape = 0x33;
        f.side = 4;
        let var = rubble_variant(&f);
        assert!((FIRST_CLOD..FIRST_CLOD + CLOD_FORMS).contains(&var));
        seen.insert(var);
        let mesh = mega.ensure_shape(f.shape, f.side, var);
        f.resting = !f.resting;
        f.count = 500;
        assert_eq!(rubble_variant(&f), var);
        f.shape <<= 42;
        assert_eq!(mega.ensure_shape(f.shape, f.side, var), mesh);
        let picked = picking::surface(scene, &f, false).pop().unwrap();
        assert_eq!(mega.mesh_triangle_count(mesh.0), picked.idx.len() / 3);
        for (&i, vertex) in picked.idx.iter().zip(mega.mesh_vertices(mesh.0)) {
            let at = i as usize;
            assert_eq!(picked.pos[at], vertex.pos_shade[..3]);
            assert_eq!(picked.nrm[at], vertex.normal_pad[..3]);
            assert_eq!(picked.col[at][0], vertex.pos_shade[3]);
        }
        f.paint = Some([1, 0, 0]);
        assert_eq!(rubble_variant(&f), 0);
        f.paint = None;
        f.material = 3;
        assert_eq!(rubble_variant(&f), 0);
        f.material = 1;
        f.shape = 0x23;
        assert_eq!(rubble_variant(&f), 0);
    }
    assert_eq!(seen.len(), usize::from(CLOD_FORMS));
}

#[test]
fn chipped_irregular_debris_shards_are_watertight_bounded_distinct_and_match_gpu_and_picking() {
    let mut seen_positions = Vec::new();
    let count = render::model::DEBRIS_SHARD_VARIANTS;
    assert!((4..=6).contains(&count), "expected 4..=6 shard variants, got {count}");

    let mut mega = render::fragment_gpu::MegaMesh::new();
    for v in 0..count {
        let buf = render::model::debris_shard_to_mesh(v, [0.4, 0.35, 0.3, 1.0]);
        assert!(
            !buf.idx.is_empty() && buf.idx.len() % 3 == 0,
            "shard variant {v} has invalid index buffer"
        );
        let tri_count = buf.idx.len() / 3;
        assert!(
            (12..=32).contains(&tri_count),
            "shard variant {v} triangle budget out of bounds: {tri_count}"
        );
        assert!(
            !seen_positions.contains(&buf.pos),
            "duplicate chipped shard geometry at variant {v}"
        );
        seen_positions.push(buf.pos.clone());

        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let mut centroid = Vec3::ZERO;
        for p in &buf.pos {
            let vp = Vec3::from(*p);
            assert!(vp.is_finite());
            assert!(
                vp.abs().max_element() <= 0.5,
                "shard variant {v} exceeds unit voxel cell [-0.5, 0.5]^3: {vp:?}"
            );
            lo = lo.min(vp);
            hi = hi.max(vp);
            centroid += vp;
        }
        centroid /= buf.pos.len() as f32;
        assert!(
            (lo - Vec3::splat(-0.49)).abs().max_element() < 1e-4,
            "shard variant {v} min bound mismatch: {lo:?}"
        );
        assert!(
            (hi - Vec3::splat(0.49)).abs().max_element() < 1e-4,
            "shard variant {v} max bound mismatch: {hi:?}"
        );

        let mut edges: BTreeMap<([u32; 3], [u32; 3]), (i32, i32)> = BTreeMap::new();
        let mut oblique_faces = 0usize;
        for tri in buf.idx.chunks_exact(3) {
            let p = [tri[0], tri[1], tri[2]].map(|i| Vec3::from(buf.pos[i as usize]));
            let cross = (p[1] - p[0]).cross(p[2] - p[0]);
            assert!(
                cross.is_finite() && cross.length_squared() > 1e-6,
                "shard variant {v} degenerate triangle"
            );
            let n = Vec3::from(buf.nrm[tri[0] as usize]);
            assert!(
                n.is_finite() && (n.length() - 1.0).abs() < 1e-5,
                "shard variant {v} non-unit normal: {n:?}"
            );
            assert!(
                cross.normalize().dot(n) > 0.999,
                "shard variant {v} normal/winding mismatch"
            );
            let tri_center = (p[0] + p[1] + p[2]) / 3.0;
            assert!(
                (tri_center - centroid).dot(n) > 0.0,
                "shard variant {v} inward-facing triangle"
            );
            if n.abs().max_element() < 0.99 {
                oblique_faces += 1;
            }
            for [a, b] in [[0, 1], [1, 2], [2, 0]] {
                let ka = p[a].to_array().map(f32::to_bits);
                let kb = p[b].to_array().map(f32::to_bits);
                let (key, dir) = if ka < kb { ((ka, kb), 1) } else { ((kb, ka), -1) };
                let e = edges.entry(key).or_insert((0, 0));
                e.0 += 1;
                e.1 += dir;
            }
        }
        assert!(
            oblique_faces >= 2,
            "shard variant {v} lacks chipped oblique fracture facets"
        );
        assert!(
            edges.values().all(|&(cnt, dir)| cnt == 2 && dir == 0),
            "shard variant {v} is not a closed watertight 2-manifold"
        );

        let (mesh_id, radius) = mega.ensure_shape(1, 1, 65 + v);
        assert_eq!(mega.mesh_triangle_count(mesh_id), tri_count);
        assert!(radius > 0.5 && radius <= 0.49 * 3.0_f32.sqrt() + 1e-4);
        let lod1 = mega.lod1_vertices(mesh_id);
        assert_eq!(lod1.len(), MESHLET_VERTICES);
    }

    // Verify deterministic multi-variant selection across materials & exact picking parity.
    let app = lifecycle_tests::app();
    let scene = app.world().resource::<Scene>();
    for (mat, paint) in [
        (2u16, None),
        (3u16, None),
        (3u16, Some([1, 42, 0])),
        (13u16, None),
        (16u16, None),
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for id in 1..=256u64 {
            let mut f = lifecycle_tests::piece(id);
            f.material = mat;
            f.paint = paint;
            let var = rubble_variant(&f);
            assert!(
                (65..=70).contains(&var),
                "single-voxel mat={mat} paint={paint:?} id={id} expected shard variant 65..=70, got {var}"
            );
            assert_eq!(rubble_variant(&f), var, "non-deterministic shard selection");
            seen.insert(var);
            if id <= 6 {
                let picked = picking::surface(scene, &f, false);
                assert_eq!(picked.len(), 1);
                let expected = variant_mesh_buf(var, [1.0; 4]);
                assert_eq!(picked[0].pos, expected.pos);
                assert_eq!(picked[0].nrm, expected.nrm);
            }
        }
        assert_eq!(seen.len(), usize::from(count));
    }

    // Foliage & wood single-voxel debris keep their organic tuft/splinter variants (33..=48).
    for mat in [4u16, 5u16] {
        let mut f = lifecycle_tests::piece(19);
        f.material = mat;
        let var = rubble_variant(&f);
        assert!((33..=48).contains(&var), "organic mat={mat} lost tuft/splinter variant: {var}");
    }
}
