use super::*;

pub(crate) fn app() -> App {
    fixture(BlastRange::new(config(false, false)), voxel::unit::tank())
}

fn fixture(sim: BlastRange, template: voxel::unit::UnitBody) -> App {
    let scene = Scene {
        sim,
        generation: 0,
        energy: false,
        anni: false,
        paused: true,
        frame: 0,
        finish: 420,
        out: None,
        all_frames: false,
        wait: 0,
        captured: 0,
        acc: 0.0,
        present_alpha: None,
        repeat: false,
        view: 1,
        camera_sweep: false,
        patrol: 1,
        previous_shell: None,
        fps: 60.0,
        step_us: 0,
        flame: 0,
        realtime: true,
        live_elapsed: 0.0,
        last_capture: 0,
        layout_file: None,
        power: 1000,
        uncovered: false,
        unit_override: None,
        skip_delta: true,
        notice: String::new(),
    };
    let pristine = Arc::new(std::array::from_fn(|_| template.clone()));
    let art = WitnessArt {
        materials: std::array::from_fn(|_| Handle::default()),
        burned_materials: std::array::from_fn(|_| Handle::default()),
        skins: Arc::new(std::array::from_fn(|i| SkinBindings::new(&pristine[i]))),
        pristine,
        seen: Vec::new(),
        pending: Vec::new(),
        emitted: Vec::new(),
        cuts: Vec::new(),
        geometry: default(),
        next_mesh: 0,
        generation: 0,
    };
    let mut app = App::new();
    app.insert_resource(scene)
        .insert_resource(art)
        .init_resource::<moving::Visual>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, draw);
    app
}
pub(crate) fn piece(id: u64) -> sim_core::burst::Fragment {
    use fx::Fx;
    use sim_core::damage::V3;
    sim_core::burst::Fragment {
        id,
        position: V3::new(Fx::from_int(id as i32), Fx::ZERO, Fx::ZERO),
        velocity: V3::ZERO,
        material: 3,
        paint: None,
        mm: 100,
        basis: [
            V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
            V3::new(Fx::ZERO, Fx::ONE, Fx::ZERO),
            V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
        ],
        mass_g: 1,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 0,
        resting: true,
    }
}
fn pieces(app: &mut App) -> BTreeMap<u64, Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &Piece)>()
        .iter(world)
        .map(|(e, p)| (p.0, e))
        .collect()
}
#[test]
fn fragment_landing_exact_join_preserves_visible_world_bounds_without_owner_centre_interpolation() {
    let mut app = app();
    let mut a = piece(7);
    a.material = 2;
    a.position = sim_core::damage::V3::new(
        fx::Fx::from_ratio(97, 2),
        fx::Fx::from_ratio(25, 2),
        fx::Fx::from_ratio(97, 2),
    );
    let mut b = piece(8);
    b.material = 2;
    b.position = a.position;
    b.position.x = b.position.x.add(fx::Fx::ONE);
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = vec![a, b];
    app.update();
    app.world_mut()
        .resource_mut::<moving::Visual>()
        .fragments
        .capture([
            (7, Vec3::new(48.5, 12.5, 48.5)),
            (8, Vec3::new(49.5, 12.5, 48.5)),
        ]);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.paused = false;
        scene.acc = 0.0125;
        scene.sim.matter.debris.fragments.truncate(1);
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.shape = 3;
        f.side = 2;
        f.count = 2;
        f.mass_g = 2;
        f.position.x = fx::Fx::from_int(49);
    }
    app.update();
    let shown = pieces(&mut app);
    assert_eq!(shown.len(), 1);
    let f = &app.world().resource::<Scene>().sim.matter.debris.fragments[0];
    assert_drawn_bounds(&app, shown[&7], f);
    assert_eq!(
        app.world()
            .entity(shown[&7])
            .get::<Transform>()
            .unwrap()
            .translation,
        Vec3::new(49.0, 12.5, 48.5)
    );
}
/// Read the actual draw-system mesh and transform, not a second scale formula.
fn assert_drawn_bounds(app: &App, entity: Entity, f: &sim_core::burst::Fragment) {
    let e = app.world().entity(entity);
    let tr = e.get::<Transform>().unwrap();
    let mesh = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(&e.get::<Mesh3d>().unwrap().0)
        .unwrap();
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut local_lo = lo;
    let mut local_hi = hi;
    for p in mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap()
    {
        let local = Vec3::from(*p) * tr.scale;
        local_lo = local_lo.min(local);
        local_hi = local_hi.max(local);
        let p = tr.rotation * local;
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let (low, high) = f.bounds();
    assert!((lo - pos(low)).min_element() > -0.0001, "count={}", f.count);
    assert!(
        (pos(high) - hi).min_element() > -0.0001,
        "count={}",
        f.count
    );
    // Bevels cut corners inside the collision envelope. Check the unturned
    // extents exactly too, so enclosure cannot hide an incorrect mesh scale.
    let axis = |x, y, z| {
        sim_core::damage::V3::new(
            fx::Fx::from_int(x),
            fx::Fx::from_int(y),
            fx::Fx::from_int(z),
        )
    };
    let unturned = sim_core::burst::Fragment {
        basis: [axis(1, 0, 0), axis(0, 1, 0), axis(0, 0, 1)],
        chunk: None,
        ..*f
    };
    let (low, high) = unturned.bounds();
    assert!((local_lo - pos(low)).abs().max_element() < 0.0001);
    assert!((local_hi - pos(high)).abs().max_element() < 0.0001);
    assert_eq!(
        tr.translation,
        pos([f.position.x, f.position.y, f.position.z])
    );
}
#[test]
fn restored_t1_wreck_and_picker_use_the_same_shell_as_the_live_unit() {
    let layout = modding::range::RangeLayout::from_ron(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/turrets/t1.ron"
    )))
    .unwrap();
    let config = config(false, false);
    let mut sim = BlastRange::with_layout(config.clone(), layout).unwrap();
    let kind = RangeUnitKind::TurretT1;
    #[cfg(feature = "foundry")]
    let custom_body = sim.layout.as_ref().and_then(|l| l.unit_body(0)).is_some();
    #[cfg(feature = "foundry")]
    if !custom_body && sim_core::blast::foundry::registered(kind) {
        let live = sim.units[0]
            .authored_template()
            .expect("live foundry TurretT1 must bind authored_template");
        assert_eq!(
            sim_core::blast::foundry::kind_of(live),
            Some(kind),
            "live foundry TurretT1 must share exact cached Arc"
        );
    }
    let mut at = sim.units[0].at;
    at[1] += 2;
    sim.matter
        .begin(sim.config.material_energy_j, sim.config.fragment_box);
    sim.impact = Some(at);
    sim.impact_tick = 1;
    sim.explosion = Some(sim_core::blast::Explosion::with_damage(
        &sim.world,
        at,
        &sim.config,
        &sim.units,
        &sim.surface_work,
    ));
    for _ in 0..65 {
        sim.step();
    }
    let restored = BlastRange::restore(config, &sim.snapshot()).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    drop(sim);
    assert!(!restored.units[0].status.alive);
    #[cfg(feature = "foundry")]
    if !custom_body && sim_core::blast::foundry::registered(kind) {
        let tpl = restored.units[0]
            .authored_template()
            .expect("restored foundry TurretT1 must preserve authored_template");
        assert_eq!(
            sim_core::blast::foundry::kind_of(tpl),
            Some(kind),
            "restored foundry TurretT1 must preserve exact cached Arc"
        );
        assert!(
            crate::unit_names::picture(&restored, 0).is_some(),
            "restored foundry TurretT1 must resolve its authored pack"
        );
    }
    let template = restored.units[0]
        .authored_template()
        .map_or_else(voxel::unit::turret_t1, |tpl| (**tpl).clone());
    let pack = crate::unit_names::picture(&restored, 0);
    let mut app = app();
    Arc::make_mut(&mut app.world_mut().resource_mut::<WitnessArt>().pristine)[kind.index()] =
        template.clone();
    app.world_mut().resource_mut::<Scene>().sim = restored;
    app.insert_resource(model_grid::Grid(true))
        .add_systems(Update, model_grid::sync.after(draw));
    // The draw budget admits at most two large pieces per update.
    for _ in 0..4 {
        app.update();
    }
    let shown = pieces(&mut app);
    let world = app.world_mut();
    let mut query = world.query_filtered::<(&ChildOf, &Mesh3d), With<Surface>>();
    let scene = world.resource::<Scene>();
    let assets = world.resource::<Assets<Mesh>>();
    let f = scene
        .sim
        .matter
        .debris
        .fragments
        .iter()
        .filter(|f| f.chunk.as_ref().is_some_and(|c| c.template == 0))
        .max_by_key(|f| f.count)
        .expect("detached T1 section");
    let chunk = f.chunk.as_ref().unwrap();
    let mut body = template.clone();
    body.vol.cols.fill(0);
    for &[x, y, z] in &chunk.cells {
        body.vol.set(x.into(), y.into(), z.into(), true);
    }
    let expected;
    let expected_polygonal;
    if let Some(pack) = pack {
        let build_pack = |view: render::model::polygon::View| -> usize {
            let mut total = 0;
            let mut shell = 0;
            let pbr = pack.is_pbr() && view != render::model::polygon::View::Cells;
            for upper in [false, true] {
                let present = |[x, y, z]: [u8; 3]| {
                    (y >= body.turret_y) == upper
                        && body.vol.get(x.into(), y.into(), z.into())
                };
                let dent = |cell: [u8; 3]| {
                    chunk.dents.get(&cell).map_or(0., |&work| {
                        let cost = sim_core::blast::unit_work(
                            &body,
                            cell.map(usize::from),
                            &scene.sim.config,
                        );
                        work as f32 / cost.max(1) as f32
                    })
                };
                if pbr {
                    // Evaluate the dense VXM2 reference directly. The live draw
                    // and picker can use the sparse list of surviving owners.
                    for (surface, mesh) in pack.pbr_surfaces(
                        None, [0.; 3], [1.; 3], present, dent, None,
                    ) {
                        if matches!(surface, MaterialSurface::Shell(_)) {
                            shell += mesh.pos.len();
                        }
                        total += mesh.pos.len();
                    }
                } else {
                    let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                    pack.draw(None, [0.; 3], [1.; 3], &mut buffers, present, dent, view);
                    total += buffers.iter().map(|b| b.pos.len()).sum::<usize>();
                }
            }
            if pbr {
                assert!(shell > 0, "test requires surviving PBR armour");
            }
            total
        };
        expected = build_pack(render::model::polygon::View::Cells);
        expected_polygonal = build_pack(render::model::polygon::View::Mesh);
        assert!(expected > 0);
        assert!(expected_polygonal > 0, "test requires a surviving 3D assembly");
        assert_ne!(expected_polygonal, expected);
    } else {
        let mut base = 0;
        for upper in [false, true] {
            let mut buffers = std::array::from_fn(|_| MeshBuf::default());
            render::model::tower_mesh(kind, &body, upper, [1.0; 3], &mut buffers, |_| 0.0).unwrap();
            base += buffers.iter().map(|b| b.pos.len()).sum::<usize>();
        }
        expected = base;
        assert!(expected > 0);
        // Build the expected equipment from the surviving material only, without
        // using the section renderer or the picker to derive its vertex count.
        let mut plates = std::array::from_fn(|_| MeshBuf::default());
        for upper in [false, true] {
            render::model::polygon::series::draw(kind, &body, None, upper, [0.;3], [1.;3],
                &mut plates, |[x,y,z]| (y >= body.turret_y) == upper
                    && body.vol.get(x.into(),y.into(),z.into()),
                |cell| chunk.dents.get(&cell).map_or(0., |&work| {
                    let cost = sim_core::blast::unit_work(&body, cell.map(usize::from), &scene.sim.config);
                    work as f32 / cost.max(1) as f32
                }), None);
        }
        let equipped = plates.iter().map(|b|b.pos.len()).sum::<usize>();
        assert!(equipped > 0, "test requires a surviving 3D assembly");
        expected_polygonal = expected + equipped;
    }
    let drawn = query
        .iter(world)
        .filter(|(parent, _)| parent.parent() == shown[&f.id])
        .map(|(_, mesh)| assets.get(&mesh.0).unwrap().count_vertices())
        .sum::<usize>();
    assert_eq!(drawn, expected);
    let id = f.id;
    let original = picking::surface(scene, f, false);
    assert_eq!(original.iter().map(|b| b.pos.len()).sum::<usize>(), expected);
    for enabled in [true, false] {
        app.insert_resource(PolygonModels(enabled));
        for _ in 0..4 {
            app.update();
        }
        let entity = pieces(&mut app)[&id];
        let world = app.world_mut();
        let polygonal = world.get::<PolygonSection>(entity).is_some();
        assert_eq!(polygonal, enabled);
        let mut lines = world.query_filtered::<&ChildOf, With<model_grid::Outline>>();
        assert_eq!(lines.iter(world).filter(|p| p.parent() == entity).count(), 1, "T1 F3={enabled}");
        let scene = world.resource::<Scene>();
        let f = scene.sim.matter.debris.fragments.iter().find(|f| f.id == id).unwrap();
        let surface = picking::surface(scene, f, polygonal);
        if enabled {
            assert_eq!(surface.iter().map(|b| b.pos.len()).sum::<usize>(), expected_polygonal);
        } else {
            assert_eq!(surface.len(), original.len());
            assert!(surface.iter().zip(&original).all(|(a, b)| a.pos == b.pos));
        }
        let assets = world.resource::<Assets<Mesh>>();
        let mut displayed: Vec<_> = query.iter(world)
            .filter(|(parent, _)| parent.parent() == entity)
            .flat_map(|(_, handle)| {
                let mesh = assets.get(&handle.0).unwrap();
                let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) =
                    mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("missing positions") };
                p.iter().map(|v| v.map(f32::to_bits))
            }).collect();
        let mut inspected: Vec<_> = surface.iter().flat_map(|b| b.pos.iter().map(|v| v.map(f32::to_bits))).collect();
        displayed.sort_unstable();
        inspected.sort_unstable();
        assert!(displayed == inspected, "inspector disagrees with visible wreck, F3={enabled}");
    }
}

#[test]
fn metal_panels_keep_the_source_teams_paint_instead_of_the_neutral_owner_tint() {
    use sim_core::{
        burst::chunk::{Chunk, Shape},
        damage::{Frame, V3},
    };
    let units: Vec<_> = (0..2)
        .map(|_| {
            sim_core::blast::RangeUnit::of_kind(modding::range::RangeUnitKind::Tank, [0, 16, 0])
        })
        .collect();
    #[cfg(feature = "foundry")]
    if sim_core::blast::foundry::registered(RangeUnitKind::Tank) {
        for unit in &units {
            let tpl = unit
                .authored_template()
                .expect("foundry tank must bind authored_template");
            assert_eq!(
                sim_core::blast::foundry::kind_of(tpl),
                Some(RangeUnitKind::Tank),
                "foundry tank must share exact cached Arc"
            );
        }
    }
    let template = units[0]
        .authored_template()
        .map_or_else(|| units[0].body.clone(), |tpl| (**tpl).clone());
    let mut app = fixture(BlastRange::new(config(false, false)), template.clone());
    let mut cell = None;
    'cells: for z in 0..template.vol.nz {
        for y in 0..template.vol.ny {
            for x in 0..template.vol.nx {
                if template.vol.get(x as usize, y as usize, z as usize)
                    && render::look::finish_of(
                        template.finish_at(x as usize, y as usize, z as usize),
                        template.part_at(x as usize, y as usize, z as usize),
                    ) as usize
                        == render::look::Finish::Plate as usize
                {
                    cell = Some([x, y, z]);
                    break 'cells;
                }
            }
        }
    }
    let cell = cell.expect("painted armour fixture");
    let frame = Frame::new(&template, V3::ZERO, 0, V3::UP);
    let mut layout = modding::range::RangeLayout::from_ron(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/range-cover.ron"
    )))
    .unwrap();
    layout.battle = true;
    layout.units.truncate(2);
    layout.units[0].allied = true;
    layout.units[1].allied = false;
    let mut fragments = Vec::new();
    for id in 0..2 {
        let mut shape = Shape::default();
        shape.add(cell, template.turret_y);
        let chunk = Chunk::new(id, 1, vec![cell], [frame; 2], shape);
        let mut f = piece(u64::from(id) + 1);
        f.position = chunk.centre;
        f.mm = template.mm;
        f.paint = Some([1, 0, 0]);
        f.chunk = Some(Box::new(chunk));
        fragments.push(f);
    }
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.layout = Some(layout);
        scene.sim.units = units;
        scene.sim.matter.debris.fragments = fragments;
        #[cfg(feature = "foundry")]
        if sim_core::blast::foundry::registered(RangeUnitKind::Tank) {
            assert!(crate::unit_names::picture(&scene.sim, 0).is_some());
            assert!(crate::unit_names::picture(&scene.sim, 1).is_some());
        }
    }
    app.update();
    let shown = pieces(&mut app);
    let colors = |app: &mut App, entity: Entity| {
        let world = app.world_mut();
        let mut query = world.query::<(&ChildOf, &Mesh3d)>();
        let assets = world.resource::<Assets<Mesh>>();
        let mut out = Vec::new();
        for (parent, handle) in query.iter(world) {
            if parent.parent() != entity {
                continue;
            }
            if let Some(bevy::mesh::VertexAttributeValues::Float32x4(colors)) = assets
                .get(&handle.0)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_COLOR)
            {
                out.extend_from_slice(colors);
            }
        }
        out
    };
    let blue = colors(&mut app, shown[&1]);
    let red = colors(&mut app, shown[&2]);
    assert!(!blue.is_empty());
    assert_eq!(blue.len(), red.len());
    assert_ne!(
        blue, red,
        "a neutral debris container must not repaint both teams orange"
    );
}
#[test]
fn queued_section_replacements_remain_visible_and_follow_physics() {
    use sim_core::{
        burst::chunk::{Chunk, Shape},
        damage::{Frame, V3},
    };
    let unit = sim_core::blast::RangeUnit::of_kind(
        modding::range::RangeUnitKind::Tank,
        [0, 16, 0],
    );
    let template = unit
        .authored_template()
        .map_or_else(|| unit.body.clone(), |tpl| (**tpl).clone());
    let mut app = fixture(BlastRange::new(config(false, false)), template.clone());
    app.world_mut().resource_mut::<Scene>().sim.units = vec![unit];
    let cell = [template.core.0, template.core.1, template.core.2];
    let frame = Frame::new(&template, V3::ZERO, 0, V3::UP);
    let fragments = (1..=48)
        .map(|id| {
            let mut shape = Shape::default();
            shape.add(cell, template.turret_y);
            let chunk = Chunk::new(0, 1, vec![cell], [frame; 2], shape);
            let mut f = piece(id);
            f.position = chunk.centre;
            f.mm = template.mm;
            f.paint = Some([1, 0, 0]);
            f.chunk = Some(Box::new(chunk));
            f
        })
        .collect();
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = fragments;
    app.update();
    let initial_count = pieces(&mut app).len();
    assert!(
        initial_count > 2 && initial_count < 48,
        "small-panel work must be bounded and admit more than two"
    );
    for _ in 0..48 {
        app.update();
        if pieces(&mut app).len() == 48 {
            break;
        }
    }
    let original = pieces(&mut app);
    assert_eq!(original.len(), 48);
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.sim.units[0].status.alive = false;
        for f in &mut scene.sim.matter.debris.fragments {
            f.position.y = f.position.y.add(fx::Fx::ONE);
        }
    }
    for _ in 0..48 {
        app.update();
        let shown = pieces(&mut app);
        assert_eq!(
            shown.len(),
            48,
            "queued replacements must not despawn existing geometry"
        );
        for f in &app.world().resource::<Scene>().sim.matter.debris.fragments {
            let tr = app.world().entity(shown[&f.id]).get::<Transform>().unwrap();
            assert_eq!(
                tr.translation,
                pos([f.position.x, f.position.y, f.position.z])
            );
        }
    }
    let world = app.world_mut();
    assert!(world.query::<&Piece>().iter(world).all(|p| p.2));
}
#[test]
fn saturated_pile_draw_stays_inside_physics_after_inventory_growth_and_wake() {
    let mut app = app();
    let mut f = piece(7);
    f.shape = u64::MAX;
    f.side = 4;
    f.count = 64;
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = vec![f];
    app.update();
    let first = pieces(&mut app);
    app.world_mut().clear_trackers();
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.count = 4096;
        f.mass_g = 4096;
    }
    app.update();
    assert_eq!(pieces(&mut app), first);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, (With<Piece>, Changed<Transform>)>()
            .iter(world)
            .count(),
        0
    );
    assert_drawn_bounds(
        &app,
        first[&7],
        &app.world().resource::<Scene>().sim.matter.debris.fragments[0],
    );

    // The same saturated container can become airborne and rotate again.
    {
        use fx::Fx;
        use sim_core::damage::V3;
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let f = &mut scene.sim.matter.debris.fragments[0];
        f.resting = false;
        f.position.y = Fx::from_int(8);
        f.mm = 200;
        let c = Fx::from_ratio(707107, 1000000);
        f.basis = [
            V3::new(c, Fx::ZERO, c),
            V3::UP,
            V3::new(c.neg(), Fx::ZERO, c),
        ];
    }
    app.update();
    assert_eq!(pieces(&mut app), first);
    let f = &app.world().resource::<Scene>().sim.matter.debris.fragments[0];
    assert_eq!((f.count, f.mass_g), (4096, 4096));
    assert_drawn_bounds(&app, first[&7], f);

    // Physical shape changes still replace the mesh, including sparse pieces.
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments[0]
        .shape = 1 | (1 << 1) | (1 << 4);
    app.update();
    let next = pieces(&mut app);
    assert_ne!(next[&7], first[&7]);
    assert_drawn_bounds(
        &app,
        next[&7],
        &app.world().resource::<Scene>().sim.matter.debris.fragments[0],
    );
}
#[test]
fn native_piece_lifecycle_reuses_sleeps_rebuilds_and_retires_entities() {
    let mut app = app();
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = vec![piece(7), piece(9)];
    app.update();
    let first = pieces(&mut app);
    assert_eq!(first.len(), 2);
    app.world_mut().clear_trackers();
    app.update();
    assert_eq!(pieces(&mut app), first);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, (With<Piece>, Changed<Transform>)>()
            .iter(world)
            .count(),
        0
    );

    // A physical wake updates its existing entity, even without a tick change.
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments[0]
        .position
        .y = fx::Fx::from_int(4);
    app.update();
    assert_eq!(pieces(&mut app), first);
    assert_eq!(
        app.world()
            .entity(first[&7])
            .get::<Transform>()
            .unwrap()
            .translation
            .y,
        4.0
    );

    // Reset can reuse physical IDs with different geometry/material.
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.generation += 1;
        scene.sim.matter.debris.fragments = vec![piece(7)];
        scene.sim.matter.debris.fragments[0].material = 2;
    }
    app.update();
    let reset = pieces(&mut app);
    assert_eq!(reset.len(), 1);
    assert_ne!(reset[&7], first[&7]);
    assert!(app.world().get_entity(first[&9]).is_err());

    // Recover if another presentation system removed a cached entity.
    app.world_mut().despawn(reset[&7]);
    app.update();
    let restored = pieces(&mut app);
    assert_eq!(restored.len(), 1);
    assert_ne!(restored[&7], reset[&7]);
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments
        .clear();
    app.update();
    assert!(pieces(&mut app).is_empty());
}

#[test]
fn dense_parallel_draw_preserves_reordered_and_compacted_pieces() {
    bevy::tasks::ComputeTaskPool::get_or_init(|| {
        bevy::tasks::TaskPoolBuilder::new().num_threads(4).build()
    });
    let mut app = app();
    app.world_mut()
        .resource_mut::<Scene>()
        .sim
        .matter
        .debris
        .fragments = (1..=4097).map(piece).collect();
    app.update();
    let first = pieces(&mut app);
    app.world_mut().clear_trackers();
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let fragments = &mut scene.sim.matter.debris.fragments;
        fragments.rotate_left(100);
        fragments.retain(|f| f.id % 7 != 0);
        for f in fragments.iter_mut().filter(|f| f.id % 13 == 0) {
            f.position.y = fx::Fx::from_int(9);
        }
    }
    app.update();
    let next = pieces(&mut app);
    for (&id, &entity) in &first {
        if id % 7 == 0 {
            assert!(!next.contains_key(&id));
            assert!(app.world().get_entity(entity).is_err());
        } else {
            assert_eq!(next[&id], entity);
            let tr = app.world().entity(entity).get::<Transform>().unwrap();
            assert_eq!(tr.translation.y, if id % 13 == 0 { 9.0 } else { 0.0 });
        }
    }
    app.world_mut().clear_trackers();
    app.update();
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, (With<Piece>, Changed<Transform>)>()
            .iter(world)
            .count(),
        0
    );
}

#[test]
fn polygonal_detached_wheel_and_restored_body_switch_without_reintroducing_holes() {
    use bevy::mesh::VertexAttributeValues::Float32x3;
    use sim_core::burst::chunk::{Chunk, Shape};
    let layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../../../../data/asset-studio/meridian/scene.ron"
    ))
    .unwrap();
    let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
    let unit = &sim.units[0];
    let mut body = unit.body.clone();
    let wheel = &mut body.segments[1].body;
    let v = &mut wheel.vol;
    let mut cells = Vec::new();
    let mut shape = Shape::default();
    for x in 0..v.nx {
        for y in 0..v.ny {
            for z in 0..v.nz {
                if v.get(x.into(), y.into(), z.into()) && y < v.ny / 2 {
                    let p = [x, y, z];
                    cells.push(p);
                    shape.add(p, 0);
                    v.set(x.into(), y.into(), z.into(), false);
                }
            }
        }
    }
    assert!(cells.len() > 100 && wheel.solid_count() > 100);
    let detached = Chunk::new(0, 0, cells, [unit.seg_frames[1]; 2], shape).in_segment(1);
    let shape = Shape::from_body(&body);
    let corpse = Chunk::from_body(0, 0, Arc::new(body), [unit.root_frame(0); 2], shape);
    sim.units[0].status.alive = false;
    sim.matter.debris.fragments = [detached, corpse]
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let mut f = piece(i as u64 + 1);
            f.position = chunk.centre;
            f.mm = 200;
            f.chunk = Some(Box::new(chunk));
            f
        })
        .collect();
    // A one-cell placeholder makes accidental use of the movement class visible.
    let mut app = fixture(sim, voxel::unit::UnitBody::new_scaled(1, 1, 1, 1, 100));
    let burned = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    app.insert_resource(model_atlas::Atlas {
        clean: default(),
        burned: burned.clone(),
    })
    .insert_resource(model_grid::Grid(true))
    .add_systems(Update, model_grid::sync.after(draw));
    let mut count_by_mode = Vec::new();
    let mut grid_by_mode = Vec::new();
    for enabled in [false, true, false, true] {
        app.insert_resource(PolygonModels(enabled));
        app.update();
        let shown = pieces(&mut app);
        let world = app.world_mut();
        let mut query = world.query_filtered::<(&ChildOf, &Mesh3d, &MeshMaterial3d<StandardMaterial>), With<Surface>>();
        let mut grids = world.query_filtered::<(&ChildOf, &Mesh3d), With<model_grid::Outline>>();
        let scene = world.resource::<Scene>();
        let assets = world.resource::<Assets<Mesh>>();
        let mut counts = Vec::new();
        let mut edges = Vec::new();
        for f in &scene.sim.matter.debris.fragments {
            let entity = shown[&f.id];
            assert_eq!(world.get::<PolygonSection>(entity).is_some(), enabled);
            let mut actual = Vec::new();
            let mut draws = 0;
            for (_, m, mat) in query.iter(world).filter(|(p, ..)| p.parent() == entity) {
                draws += 1;
                if enabled {
                    assert_eq!(mat.0, burned);
                }
                let mesh = assets.get(&m.0).unwrap();
                let Some(Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
                    panic!()
                };
                actual.extend(positions.iter().map(|p| p.map(f32::to_bits)));
            }
            if enabled {
                assert_eq!(draws, 1);
            }
            let mut expected = picking::surface(scene, f, enabled)
                .into_iter()
                .flat_map(|b| b.pos)
                .map(|p| p.map(f32::to_bits))
                .collect::<Vec<_>>();
            assert!(!expected.is_empty());
            counts.push(actual.len());
            actual.sort_unstable();
            expected.sort_unstable();
            assert!(actual == expected, "surface and click inspection disagree");
            let lines = grids
                .iter(world)
                .filter(|(p, _)| p.parent() == entity)
                .map(|(_, m)| assets.get(&m.0).unwrap().count_vertices())
                .collect::<Vec<_>>();
            assert_eq!(lines.len(), 1);
            assert!(lines[0] > 0);
            edges.push(lines[0]);
        }
        grid_by_mode.push(edges);
        count_by_mode.push(counts);
    }
    assert_eq!(grid_by_mode[0], grid_by_mode[1]);
    assert_eq!(grid_by_mode[1], grid_by_mode[2]);
    assert_eq!(count_by_mode[0], count_by_mode[2]);
    assert_eq!(count_by_mode[1], count_by_mode[3]);
    assert_eq!(grid_by_mode[0], grid_by_mode[3]);
    for i in 0..2 {
        assert_ne!(count_by_mode[0][i], count_by_mode[1][i]);
    }
    app.insert_resource(model_grid::Grid(false));
    app.update();
    let world = app.world_mut();
    assert_eq!(world.query::<&model_grid::Outline>().iter(world).count(), 0);
}

#[path = "batches_tests.rs"]
mod batches_tests;
