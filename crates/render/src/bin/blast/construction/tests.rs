use super::*;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef};

pub(crate) fn car_tool(lane: Option<u8>, issue: Option<&str>) -> Catalog {
    Catalog {
        context: Context::Sandbox,
        legacy_requested: true,
        pending: Some(RangeUnitKind::RailLoco),
        allied: true,
        hover: lane.map(|_| ([12, 16, 48], issue.is_some())),
        rail_ghost: lane.map(|id| (Transform::IDENTITY, id)),
        hover_issue: issue.map(str::to_owned),
        ..default()
    }
}

#[test]
fn rail_ui_placement_buttons_stay_clear_of_the_catalogue_and_name_the_real_action() {
    assert_eq!(rotation_label(Some(RangeUnitKind::RailLoco)), "Развернуть");
    assert_eq!(rotation_label(Some(RangeUnitKind::RailLoader)), "Поворот вне пути");
    assert_eq!(rotation_label(Some(RangeUnitKind::Commander)), "Повернуть · Q/E");
    let mut app = App::new();
    app.insert_resource(car_tool(Some(0), None))
        .init_resource::<UiScale>()
        .add_systems(Update, responsive);
    let tools = app.world_mut().spawn((AuxRoot, Node::default())).id();
    for (width, height) in [(960u32, 540u32), (1280, 720), (1600, 900)] {
        let size = Vec2::new(width as f32, height as f32);
        let win = app.world_mut().spawn(Window {
            resolution: bevy::window::WindowResolution::new(width, height)
                .with_scale_factor_override(1.),
            ..default()
        }).id();
        app.update();
        let Val::Px(max) = app.world().get::<Node>(tools).unwrap().max_width else { panic!() };
        assert!(size.x - 16. - max >= catalogue_left(size) + catalogue_width(size) + 6.);
        app.world_mut().despawn(win);
    }
    app.world_mut().resource_mut::<Catalog>().pending = None;
    app.world_mut().spawn(Window::default());
    app.update();
    assert_eq!(app.world().get::<Node>(tools).unwrap().max_width, px(440.));
}

#[test]
fn fixed_catalogue_has_one_owner_independent_of_projection() {
    let mut app = App::new();
    app.init_resource::<Catalog>()
        .init_resource::<spatial_ui::State>()
        .add_systems(Update, sync_visibility);
    let root = app.world_mut().spawn((Root, Node::default())).id();
    let unrelated = app.world_mut().spawn(Node::default()).id();
    // Sandbox fallback is requested even for non-producing selected units.
    app.world_mut().resource_mut::<Catalog>().legacy_requested = true;
    for projected in [true, true, false, true, false] {
        app.world_mut().resource_mut::<spatial_ui::State>().visible = projected;
        app.update();
        assert_eq!(app.world().get::<Node>(root).unwrap().display,
            Display::Flex);
        assert_eq!(app.world().get::<Node>(unrelated).unwrap().display, Display::Flex);
    }
    // Closing the catalogue (menu/lab/placement/hidden context) must not reopen
    // it when the projection disappears in the same frame.
    app.world_mut().resource_mut::<Catalog>().legacy_requested = false;
    app.update();
    assert_eq!(app.world().get::<Node>(root).unwrap().display, Display::None);
}

#[test]
fn greben_preview_distinguishes_headroom_from_real_terrain() {
    let at = [900, 16, 700];
    for height in [192, 512] {
        let mut l = RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
        l.size = [1600, height, 1600]; l.battle = true; l.course = None;
        l.ready = None; l.shields.clear(); l.clear_min = [1, 1]; l.clear_max = [1599, 1599];
        l.blocks = vec![RangeBlock { min: [0; 3], max: [1600, height as i32, 1600], material: 0 },
            RangeBlock { min: [0; 3], max: [1600, 16, 1600], material: 1 }];
        l.units = vec![RangeUnitDef { kind: RangeUnitKind::Commander, allied: true,
            at: [250, 16, 700], weapon: None }];
        l.economy = Some(modding::range_economy::RangeEconomy::stock());
        let mut sim = BlastRange::with_layout(config(false, false), l).unwrap();
        let issue = placement_issue(&sim, RangeUnitKind::GrebenStorage, at, 0, true);
        if height == 192 {
            assert!(issue.unwrap().contains("высоты карты"));
        } else {
            assert!(issue.is_none(), "clear level pad should have a green preview: {issue:?}");
            let (lo, _) = sim_core::blast::placement::Validator::default()
                .runtime_bounds(RangeUnitKind::GrebenStorage, at, 0);
            sim.world.queue_edit(voxel::Edit::put(lo[0] as u32, lo[1] as u32, lo[2] as u32, 2));
            sim.world.flush();
            assert!(placement_issue(&sim, RangeUnitKind::GrebenStorage, at, 0, true)
                .unwrap().contains("грунтом"));
            assert!(placement_issue(&sim, RangeUnitKind::GrebenStorage, [40, 16, 40], 0, true)
                .unwrap().contains("край карты"));
        }
    }
}

pub(super) fn fixture() -> (BlastRange, Workshop) {
    fixture_with_store(1 << 36)
}

fn fixture_with_store(store: u64) -> (BlastRange, Workshop) {
    let mut layout = modding::laboratory::Definition::stock().layout;
    layout.battle = true;
    layout.idle_enemies = true;
    layout.size = [4096, 1024, 4096];
    layout.gun = [128, 24, 128];
    layout.target = [3600, 24, 2800];
    layout.clear_min = [1, 1];
    layout.clear_max = [4095, 4095];
    layout.blocks = vec![
        RangeBlock {
            min: [0; 3],
            max: [4096, 1024, 4096],
            material: 0,
        },
        RangeBlock {
            min: [0; 3],
            max: [4096, 16, 4096],
            material: 1,
        },
    ];
    layout.units = [
        (RangeUnitKind::GrebenStorage, true, [900, 16, 900]),
        (RangeUnitKind::KilFactoryT1, true, [2600, 16, 900]),
        (RangeUnitKind::SkobaDrone, true, [1700, 80, 1300]),
        (RangeUnitKind::Tank, true, [1200, 16, 2800]),
        (RangeUnitKind::Tank, false, [3600, 16, 2800]),
        (RangeUnitKind::PowerPlantT1, true, [2500, 16, 1600]),
        (RangeUnitKind::PowerPlantT1, true, [2950, 16, 1500]),
        (RangeUnitKind::PowerPlantT1, true, [900, 16, 1500]),
    ]
    .map(|(kind, allied, at)| RangeUnitDef {
        kind,
        allied,
        at,
        weapon: None,
    })
    .to_vec();
    let mut economy = modding::range_economy::RangeEconomy::stock();
    economy.bank.as_mut().unwrap().base_store = 1 << 40;
    layout.economy = Some(economy);
    layout.ready = Some(modding::range::RangeReady {
        store,
        ..default()
    });
    let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    assert!(sim.economic_rules().timed_upgrades, "UI fixture must retain stock timed upgrades");
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    (sim, Workshop::new(Some(layout), false))
}
pub(crate) fn app() -> App {
    app_for_fixture(fixture())
}

fn app_for_fixture((sim, edit): (BlastRange, Workshop)) -> App {
    let mut app = panel::hud::tests::app_with_scene(sim, edit);
    app.init_resource::<Catalog>()
        .insert_resource(laboratory::Laboratory::new(false))
        .init_resource::<pilot::Pilot>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_systems(Update, input.after(panel::actions));
    app.world_mut().resource_mut::<panel::Panel>().sandbox = false;
    app
}
fn click(app: &mut App, action: Action) {
    let e = app.world_mut().spawn((action, Interaction::Pressed)).id();
    app.update();
    app.world_mut().despawn(e);
}
fn select(app: &mut App, id: usize) {
    app.world_mut().resource_mut::<Workshop>().controlled = Some(id);
    app.world_mut().resource_mut::<Workshop>().selected_units = vec![id];
    app.update();
}

#[test]
fn empty_store_accepts_factory_card_but_locked_tier_preserves_queue() {
    let mut app = app_for_fixture(fixture_with_store(0));
    select(&mut app, 1);
    assert_eq!(app.world().resource::<Scene>().sim.side_store(true).unwrap().0, 0);
    click(&mut app, Action::Choose(0));
    let expected = Some(vec![RangeUnitKind::Tank]);
    assert_eq!(app.world().resource::<Scene>().sim.production_queue(1), expected);
    click(&mut app, Action::Tier(2));
    click(&mut app, Action::Choose(1));
    let scene = app.world().resource::<Scene>();
    assert_eq!(scene.sim.production_queue(1), expected);
    assert!(scene.notice.contains("нужен завод T2"), "{}", scene.notice);
}

fn finish_timed_factory_upgrade(sim: &mut BlastRange, next: RangeUnitKind) {
    let previous = sim.units[1].kind;
    let body_matter = sim.matter.economy.ledger.held(sim.matter.body_container(1));
    assert!(sim.upgrade_kil(1));
    assert_eq!(sim.units[1].kind, previous, "upgrade must wait in the real queue");
    assert_eq!(sim.production_queue(1), Some(vec![next]));
    let required = sim.production_progress(1).expect("queued timed upgrade").1;
    assert!(required > 1);
    assert!(sim.production_power(1) > 0);
    assert!(sim.construction_power_networks()[1].is_some_and(|(supply, _)| supply >= sim.production_power(1)));
    let mut checked_partial = false;
    for _ in 0..required + 2 {
        if sim.units[1].kind == next {
            break;
        }
        sim.step();
        if let Some((elapsed, ticks, paid, price)) = sim.production_progress(1) {
            if !checked_partial && elapsed >= ticks / 2 && elapsed < ticks {
                assert!(paid > 0 && price > paid, "partial upgrade must pay real matter");
                let mut restored = BlastRange::restore(sim.config, &sim.snapshot())
                    .expect("partially paid timed upgrade restores");
                assert_eq!(restored.state_hash(), sim.state_hash());
                restored.set_physics_workers(1);
                restored.set_navigation_workers(1);
                sim.step();
                restored.step();
                assert_eq!(restored.state_hash(), sim.state_hash(), "timed upgrade continues identically after restore");
                *sim = restored;
                checked_partial = true;
            }
        }
    }
    assert_eq!(sim.units[1].kind, next,
        "factory upgrade stalled: queue={:?} progress={:?} power={} network={:?} store={:?} phase={:?}",
        sim.production_queue(1), sim.production_progress(1), sim.production_power(1),
        sim.construction_power_networks()[1], sim.side_store(true), sim.battle.phase);
    assert!(checked_partial, "must exercise an unfinished paid upgrade and restore");
    assert!(sim.production_queue(1).unwrap_or_default().is_empty());
    assert!(sim.matter.economy.ledger.held(sim.matter.body_container(1)) > body_matter);
    assert!(sim.matter.economy.ledger.balanced());
}

#[test]
fn greben_switches_between_buildings_and_paid_unit_queue() {
    let mut app=app();
    select(&mut app,0);
    assert_eq!(app.world().resource::<Catalog>().context,Context::Engineer(0));
    click(&mut app,Action::GrebenMode);app.update();
    assert_eq!(app.world().resource::<Catalog>().context,Context::Factory(0));
    click(&mut app,Action::Choose(0));
    assert_eq!(app.world().resource::<Scene>().sim.production_queue(0),Some(vec![RangeUnitKind::SkobaDrone]));
    click(&mut app,Action::GrebenMode);app.update();
    assert_eq!(app.world().resource::<Catalog>().context,Context::Engineer(0));
    assert_eq!(queue_actor(Context::Engineer(0),&app.world().resource::<Scene>().sim),Some(0));
    click(&mut app,Action::Cancel);
    assert!(app.world().resource::<Scene>().sim.production_queue(0).is_none());
    select(&mut app,1);
    assert_eq!(app.world().resource::<Catalog>().context,Context::Factory(1));
}

#[test]
fn blueprint_catalogue_queue_cancel_and_preview_fixture() {
    let mut layout=RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
    layout.size=[1600,384,1600];layout.battle=true;layout.idle_enemies=true;layout.course=None;layout.ready=None;layout.shields.clear();layout.unit_yaws.clear();
    layout.gun=[250,24,400];layout.target=[950,16,850];layout.clear_min=[1,1];layout.clear_max=[1599,1599];
    layout.blocks=vec![RangeBlock{min:[0;3],max:[1600,384,1600],material:0},RangeBlock{min:[0;3],max:[1600,16,1600],material:1}];
    layout.units=vec![RangeUnitDef{kind:RangeUnitKind::Commander,allied:true,at:[250,16,700],weapon:None},RangeUnitDef{kind:RangeUnitKind::Base,allied:true,at:[250,16,1050],weapon:None},RangeUnitDef{kind:RangeUnitKind::Tank,allied:false,at:[1450,16,1400],weapon:None}];
    layout.economy=Some(modding::range_economy::RangeEconomy::stock());
    let mut sim=BlastRange::with_layout(config(false,false),layout.clone()).unwrap();sim.start_battle().unwrap();sim.set_physics_workers(1);sim.set_navigation_workers(1);
    let mut edit=Workshop::new(Some(layout),false);edit.controlled=Some(0);edit.selected_units=vec![0];
    let first=place_selected_building(&mut sim,&edit,RangeUnitKind::TurretT1,[500,16,700],false).unwrap();
    place_selected_building(&mut sim,&edit,RangeUnitKind::PowerPlantT1,[800,16,700],true).unwrap();
    let last=place_selected_building(&mut sim,&edit,RangeUnitKind::KilFactoryT1,[1100,16,1100],true).unwrap();
    assert_eq!(sim.order_queue(0).len(),3);assert_eq!(sim.battle.actors[0].order,sim_core::blast::battle::Order::Build(first));
    let tank=sim.mining().unwrap().tank(0).unwrap();sim.matter.economy.ledger.generate(tank,2_000_000);
    for _ in 0..24 {sim.step();}
    let upper=production_hud::collect(&sim);
    let plan=upper.iter().find(|l|l.actor==0).expect("queued construction remains globally visible");
    assert_eq!(plan.queue.len(),3);
    assert_eq!(plan.queue[0],RangeUnitKind::TurretT1);
    let bytes=sim.snapshot();assert_eq!(BlastRange::restore(sim.config,&bytes).unwrap().state_hash(),sim.state_hash());
    let fixture_dir=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/build-plans-539");
    std::fs::create_dir_all(&fixture_dir).unwrap();
    std::fs::write(fixture_dir.join("preview.bin"),bytes).unwrap();
    let mut app=panel::hud::tests::app_with_scene(sim,edit);
    app.init_resource::<Catalog>().insert_resource(laboratory::Laboratory::new(false)).init_resource::<pilot::Pilot>()
        .init_resource::<ButtonInput<MouseButton>>().add_systems(Update,input.after(panel::actions));
    app.world_mut().resource_mut::<panel::Panel>().sandbox=false;
    select(&mut app,0);click(&mut app,Action::Cancel);
    assert!(app.world().resource::<Scene>().sim.construction_cancelled(last));
    assert_eq!(app.world().resource::<Scene>().sim.order_queue(0).len(),2);
}
#[test]
fn explicit_group_assigns_all_selected_drones_and_warehouse_resumes_automatic_dispatch() {
    let (mut sim, mut edit) = fixture();
    let drones: Vec<_> = sim.units.iter().enumerate().filter(|(id, u)|
        sim.allied(*id) && u.kind == RangeUnitKind::SkobaDrone).map(|(id, _)| id).collect();
    assert!(drones.len() >= 2);
    edit.controlled = Some(drones[0]);
    edit.selected_units = drones.clone();
    let site = sim.create_construction_site(RangeUnitKind::TurretT1, true, [1800, 16, 1800]).unwrap();
    assert_eq!(assign_selected_builders_queued(&mut sim, &edit, site,false), Some(drones.len()));
    assert_eq!(sim.construction_sites()[site].quota, 0);
    assert!(drones.iter().all(|&id| sim.battle.actors[id].order == sim_core::blast::battle::Order::Build(site)));
    edit.controlled = Some(0);
    edit.selected_units = vec![0];
    let auto = sim.create_construction_site(RangeUnitKind::TurretT1, true, [2100, 16, 1800]).unwrap();
    assert_eq!(assign_selected_builders_queued(&mut sim, &edit, auto,false), Some(1));
    assert!(sim.construction_sites()[auto].quota > 0);
}

#[test]
fn fleet_catalog_keeps_new_units_in_sandbox_and_in_their_factory_tiers() {
    use RangeUnitKind::*;
    let (sim, _) = fixture();
    let mut c = Catalog { context: Context::Sandbox, category: 3, ..default() };
    assert_eq!(choices(&c, &sim), [Meridian, Iris, Fumarole, EclipseT1, AegisVortexT1, BehemothT3, NimbusT4]);
    for (t, kinds) in [(1, &[Meridian, EclipseT1, AegisVortexT1][..]), (2, &[Iris]),
                       (3, &[Fumarole, BehemothT3]), (4, &[NimbusT4])] {
        c.tier = t;
        c.context = Context::Sandbox;
        assert_eq!(choices(&c, &sim), kinds);
        c.context = Context::Factory(1);
        assert_eq!(choices(&c, &sim), kinds);
        for &kind in kinds {
            assert_eq!(required_factory_tier(&sim, 1, kind), (t > 1).then_some(t));
        }
    }
    c.tier = 0;
    assert_eq!(choices(&c, &sim), [Meridian, EclipseT1, AegisVortexT1]);
    c.context = Context::Engineer(0);
    assert!(choices(&c, &sim).is_empty());
}

#[test]
fn fleet_catalog_pages_select_and_place_every_kind_for_both_sides() {
    let mut layout = modding::laboratory::Definition::stock().layout;
    layout.battle = true;
    layout.size = [8192, 1024, 8192];
    layout.clear_min = [1, 1];
    layout.clear_max = [8191, 8191];
    layout.units.clear();
    layout.blocks.clear();
    // Cars now need their own side's finished track. The two ordinary tabs
    // exclude rail stock, so exercise the enemy railway tab as well.
    let positions = |id: usize| (512 + id as i32 % 10 * 740, 512 + id as i32 / 10 * 740);
    let pages = [(0, true), (1, false), (2, false), (RAIL_CATEGORY, false)].map(|(category, allied)| {
        let expected: Vec<_> = RangeUnitKind::ALL.into_iter().filter(|k| match category {
            0 => true,
            RAIL_CATEGORY => k.is_rail(),
            _ => !k.is_rail() && k.emplacement() == (category == 2),
        }).collect();
        (category, allied, expected)
    });
    layout.economy = Some(modding::range_economy::RangeEconomy::stock());
    for (id, (kind, allied)) in pages.iter().flat_map(|(_, allied, kinds)| {
        kinds.iter().map(move |&k| (k, *allied))
    }).enumerate() {
        if kind.rail_car() {
            let (x, z) = positions(id);
            let y = layout.ground_level;
            layout.rails.push(modding::rail::RangeRailLine {
                waypoints: vec![[x - 200, y, z], [x + 200, y, z]],
                lanes: 1, allied, prebuilt: true,
            });
        }
    }
    let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    let mut app = app_for_fixture((sim, Workshop::new(Some(layout), false)));
    app.world_mut().resource_mut::<panel::Panel>().sandbox = true;
    app.update();
    // Drive the normal cursor ray, placement validation and left-button handler.
    use bevy::camera::{CameraProjection, RenderTargetInfo};
    let mut window = Window {
        resolution: bevy::window::WindowResolution::new(1600, 900).with_scale_factor_override(1.),
        focused: true,
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(800., 450.)));
    app.world_mut().spawn(window);
    let mut camera = Camera::default();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(1600, 900), scale_factor: 1.,
    });
    let mut projection = OrthographicProjection::default_3d();
    projection.update(1600., 900.);
    camera.computed.clip_from_view = projection.get_clip_from_view();
    let camera_id = app.world_mut().spawn((camera, GasCamera)).id();
    for (category, allied, expected) in pages {
        click(&mut app, Action::Category(category));
        click(&mut app, Action::Side(allied));
        let per_page = catalogue_page_size(Vec2::new(1600., 900.));
        {
            let mut catalog = app.world_mut().resource_mut::<Catalog>();
            catalog.per_page = per_page;
            catalog.pages = expected.len().div_ceil(per_page);
        }
        for (i, kind) in expected.into_iter().enumerate() {
            if i > 0 && i % per_page == 0 {
                click(&mut app, Action::Page(1));
            }
            click(&mut app, Action::Choose(i % per_page));
            let c = app.world().resource::<Catalog>();
            assert_eq!((c.pending, c.allied), (Some(kind), allied));
            let id = app.world().resource::<Scene>().sim.units.len();
            let (x, z) = positions(id);
            let view = Transform::from_xyz(x as f32 + 0.5, 800., z as f32 + 0.5).looking_to(-Vec3::Y, -Vec3::Z);
            app.world_mut().entity_mut(camera_id).insert(GlobalTransform::from(view));
            app.update();
            let c = app.world().resource::<Catalog>();
            assert_eq!(c.hover.map(|([x, _, z], invalid)| (x, z, invalid)),
                Some((x, z, false)), "{kind:?}: {:?}", c.hover_issue);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset(MouseButton::Left);
            let scene = app.world().resource::<Scene>();
            let sim = &scene.sim;
            assert_eq!(sim.units.len(), id + 1, "{kind:?}: {}", scene.notice);
            assert_eq!((sim.units[id].kind, sim.allied(id)), (kind, allied));
            assert!(sim.units[id].status.alive);
            if kind.rail_car() {
                assert!(sim.consist_of(id).is_some());
            }
            if allied {
                let edit = app.world().resource::<Workshop>();
                assert_eq!(edit.battle_selected_ids(sim), vec![id]);
                assert_eq!(edit.controlled, Some(id));
            }
        }
    }
    assert_eq!(app.world().resource::<Scene>().sim.units.len(), 2 * RangeUnitKind::COUNT);
}

#[test]
fn rail_catalogue_ghost_corners_match_the_live_body_on_a_reversed_grade() {
    use fx::Fx;
    use sim_core::damage::{Frame, V3};
    let unit = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::RailLoco, [0; 3]);
    let pos = [200, 80, 150].map(Fx::from_int);
    let v = |[x, y, z]: [Fx; 3]| V3::new(x, y, z);
    let world = |v: V3| Vec3::from_array([v.x, v.y, v.z].map(|x| x.to_f64_lossy() as f32));
    for sign in [1, -1] {
        let sample = fx::rail::frame_from_tangent(pos, [3 * sign, sign, 2 * sign].map(Fx::from_int));
        let preview = rail_ghost_transform(sample);
        let head = fx::rail::heading_from_tangent(sample.tangent, 1);
        let frame = Frame::new(&unit.body, v(pos), head, v(sample.up));
        let vol = &unit.body.vol;
        for mask in 0..8 {
            let local = std::array::from_fn(|i| {
                let extent = [vol.nx, vol.ny, vol.nz][i];
                if mask & (1 << i) == 0 { Fx::ZERO } else { Fx::from_int(i32::from(extent)) }
            });
            let relative = std::array::from_fn(|i| local[i].sub(frame.centre[i]).div(frame.scale));
            let corner = preview.transform_point(world(v(relative)));
            assert!(corner.distance(world(frame.world(local))) < 0.001);
        }
    }
}

#[test]
fn rail_catalogue_replica_waits_for_the_worker_and_keeps_the_selected_unit() {
    use bevy::camera::{CameraProjection, RenderTargetInfo};
    use sim_core::blast::published_frame::PublishedSimFrame;
    use RangeUnitKind::{Base, RailDepot, RailLoader, RailLoco};

    let mut layout = RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
    layout.size = [1024, 128, 768];
    layout.ground_level = 16;
    layout.clear_min = [16, 16];
    layout.clear_max = [1008, 752];
    layout.blocks.clear();
    layout.shields.clear();
    layout.course = None;
    layout.battle = true;
    layout.endless_battle = true;
    let mut economy = modding::range_economy::RangeEconomy::stock();
    if let Some(balance) = economy.balance.as_mut() {
        balance.ai = None;
    }
    layout.economy = Some(economy);
    layout.units = [(true, [100, 16, 100]), (false, [924, 16, 668])]
        .map(|(allied, at)| RangeUnitDef { kind: Base, allied, at, weapon: None }).to_vec();
    layout.rails.push(modding::rail::RangeRailLine {
        waypoints: vec![[120, 16, 400], [900, 16, 400]],
        lanes: 2, allied: true, prebuilt: true,
    });
    let mut worker = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    worker.set_physics_workers(1);
    worker.set_navigation_workers(1);
    worker.start_battle().unwrap();
    let mut edit = Workshop::new(Some(layout), false);
    edit.select_battle_unit(&worker, 0, false);
    let mut app = app_for_fixture((worker.build_replica().unwrap(), edit));
    app.world_mut().resource_mut::<panel::Panel>().free_placement = true;
    let mut window = Window {
        resolution: bevy::window::WindowResolution::new(960, 540).with_scale_factor_override(1.),
        focused: true,
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(480., 270.)));
    app.world_mut().spawn(window);
    let mut camera = Camera::default();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(960, 540), scale_factor: 1.,
    });
    let mut lens = OrthographicProjection::default_3d();
    lens.update(960., 540.);
    camera.computed.clip_from_view = lens.get_clip_from_view();
    let camera = app.world_mut().spawn((camera, GasCamera)).id();
    app.update();
    let mut frame = PublishedSimFrame::new();
    let press = |app: &mut App| {
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset(MouseButton::Left);
    };
    // Exercise capture selection against the same real worker snapshot.
    // No environment changes or second world fixture are required.
    let view = Transform::from_xyz(480.5, 800., 400.5).looking_to(-Vec3::Y, -Vec3::Z);
    app.world_mut().entity_mut(camera).insert(GlobalTransform::from(view));
    for (case, kind) in [("rail-car-ghost", RailLoco), ("rail-loader-ghost", RailLoader)] {
        let mut panel = panel::Panel::new(false, false);
        let mut edit = Workshop::new(None, false);
        let mut scene = app.world_mut().resource_mut::<Scene>();
        scene.out = None;
        assert_eq!(setup_rail_capture(case, &scene, &mut panel, &mut edit), None);
        assert!(!panel.free_placement && edit.layout.is_none());
        scene.out = Some("unused".into());
        let target = setup_rail_capture(case, &scene, &mut panel, &mut edit);
        assert_eq!(target, Some(kind));
        assert!(panel.free_placement && edit.layout.is_some());
        app.insert_resource(Catalog {
            capture_initialized: true,
            rail_capture: target,
            ..default()
        });
        app.update();
        press(&mut app);
        let c = app.world().resource::<Catalog>();
        assert_eq!(c.pending, Some(kind));
        assert_eq!(c.category, RAIL_CATEGORY);
        assert!(c.rail_capture_last.contains(case));
        assert!(c.rail_capture_last.contains("valid=true"), "{}", c.rail_capture_last);
        assert!(!app.world().resource::<Scene>().sim.has_client_outbox_pending());
    }
    app.world_mut().resource_mut::<Scene>().out = None;
    app.insert_resource(Catalog::default());
    app.update();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
    for (kind, x) in [(RailDepot, 300), (RailLoader, 662), (RailLoco, 480)] {
        let initial = worker.units.len();
        let z = if kind.rail_car() { 400 + worker.rail_tuning().lane_pitch_cells / 2 } else { 400 };
        let view = Transform::from_xyz(x as f32 + 0.5, 800., z as f32 + 0.5)
            .looking_to(-Vec3::Y, -Vec3::Z);
        app.world_mut().entity_mut(camera).insert(GlobalTransform::from(view));
        {
            let mut c = app.world_mut().resource_mut::<Catalog>();
            c.pending = Some(kind);
            c.allied = true;
            c.yaw = u8::from(!kind.rail_car());
            c.hover = None;
        }
        app.update();
        let catalog = app.world().resource::<Catalog>();
        assert!(catalog.hover.is_some_and(|(_, invalid)| !invalid), "{kind:?} {:?}", catalog.hover_issue);
        let (valid, invalid) = catalog.ghost(kind).unwrap();
        assert!(!invalid);
        if kind.rail_car() {
            let (pose, lane) = catalog.rail_ghost.unwrap();
            assert_eq!(lane, 1);
            assert!((pose.translation.z - z as f32).abs() < 0.01);
        } else {
            // Manual yaw is a quarter turn, but registration follows +X.
            assert!(catalog.rail_placement().unwrap().aligned);
            assert!((valid.rotation * Vec3::X).distance(Vec3::X) < 0.001);
        }
        press(&mut app);
        let edit = app.world().resource::<Workshop>();
        assert_eq!(edit.controlled, Some(0));
        assert_eq!(edit.selected, Some(Selection::Unit(0)));
        assert_eq!(edit.selected_units, vec![0]);
        let scene = app.world().resource::<Scene>();
        assert!(scene.notice.contains("заявка отправлена"), "{kind:?}: {}", scene.notice);
        assert_eq!(scene.sim.units.len(), initial);
        assert_eq!(app.world().resource::<Catalog>().pending, Some(kind));
        // Shift keeps the tool active. Neither a second click nor draining
        // the outbox can release the berth before the worker acknowledges it.
        press(&mut app);
        let catalog = app.world().resource::<Catalog>();
        assert!(catalog.hover.is_some_and(|(_, invalid)| invalid));
        assert_eq!(catalog.ghost(kind), Some((valid, true)));
        let sent = app.world_mut().resource_mut::<Scene>().sim.take_client_outbox();
        assert!(matches!(sent.as_slice(), [Command::PlaceSandboxUnit { kind: k, at, .. }]
            if *k == kind && at[2] == z));
        press(&mut app);
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert!(scene.sim.take_client_outbox().is_empty());
        assert_eq!(scene.sim.units.len(), initial);
        assert!(worker.execute_command(sent[0]).accepted());
        worker.export_published_frame(&mut frame);
        scene.sim.apply_published_frame(&mut frame);
        assert_eq!(scene.sim.units.len(), initial + 1);
        assert_eq!(scene.sim.units[initial].kind, kind);
        match kind {
            RailLoco => assert!(scene.sim.consist_of(initial).is_some()),
            RailDepot => assert!(scene.sim.rail_depot_options(initial).is_some()),
            RailLoader => assert!(scene.sim.published_rail.as_ref().is_some_and(|rail| {
                rail.loaders.iter().any(|loader| loader.unit_id == initial)
            })),
            _ => unreachable!(),
        }
    }

    // A different placement reaches the worker before the replica's command.
    // The worker must supply the failure reason exactly once, even on pause.
    let z = 400 - worker.rail_tuning().lane_pitch_cells / 2;
    let view = Transform::from_xyz(555.5, 800., z as f32 + 0.5).looking_to(-Vec3::Y, -Vec3::Z);
    app.world_mut().entity_mut(camera).insert(GlobalTransform::from(view));
    press(&mut app);
    let sent = app.world_mut().resource_mut::<Scene>().sim.take_client_outbox();
    let [Command::PlaceSandboxUnit { kind, allied, at, yaw }] = sent.as_slice() else {
        panic!("expected a single order for the other lane");
    };
    worker.place_sandbox_unit(*kind, *allied, *at, *yaw).unwrap();
    assert!(!worker.execute_command(sent[0]).accepted());
    worker.export_published_frame(&mut frame);
    app.world_mut().resource_mut::<Scene>().sim.apply_published_frame(&mut frame);
    app.update();
    let scene = app.world().resource::<Scene>();
    let (_, failed, reason) = scene.sim.rail_placement_failure().unwrap();
    assert_eq!(failed, RailLoco);
    assert!(scene.notice.contains(reason) && scene.notice.contains(name(failed)));
    app.world_mut().resource_mut::<Scene>().notice = "Следующее действие".into();
    app.update();
    assert_eq!(app.world().resource::<Scene>().notice, "Следующее действие");
}

#[test]
fn catalogue_modes_gate_engineer_factory_enemy_and_sandbox() {
    let mut app = app();
    for (id, expected) in [
        (3, Context::Hidden),
        (4, Context::Hidden),
        (2, Context::Engineer(2)),
        (0, Context::Engineer(0)),
        (1, Context::Factory(1)),
    ] {
        select(&mut app, id);
        assert_eq!(app.world().resource::<Catalog>().context, expected);
    }
    app.world_mut().resource_mut::<panel::Panel>().sandbox = true;
    select(&mut app, 4);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Sandbox);
    select(&mut app, 2);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Engineer(2));
    select(&mut app, 0);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Engineer(0));
    select(&mut app, 1);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Factory(1));
    select(&mut app, 4);
    assert_eq!(
        choices(
            app.world().resource::<Catalog>(),
            &app.world().resource::<Scene>().sim
        )
        .len(),
        RangeUnitKind::COUNT
    );
    app.world_mut().resource_mut::<pilot::Pilot>().actor = Some(3);
    app.update();
    assert_eq!(app.world().resource::<Catalog>().context, Context::Hidden);
}
#[test]
fn free_placement_in_battle_can_be_toggled_without_changing_battle_mode() {
    let mut layout = modding::laboratory::Definition::stock().layout;
    layout.battle = true;
    layout.units = [(true, [160, 16, 160]), (false, [480, 16, 480])]
        .map(|(allied, at)| RangeUnitDef { kind: RangeUnitKind::Tank, allied, at, weapon: None })
        .to_vec();
    let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    let mut app = panel::hud::tests::app_with_scene(sim, Workshop::new(Some(layout), false));
    app.init_resource::<Catalog>()
        .insert_resource(laboratory::Laboratory::new(false))
        .init_resource::<pilot::Pilot>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_systems(Update, input.after(panel::actions));
    app.world_mut().resource_mut::<panel::Panel>().sandbox = false;
    select(&mut app, 0);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Hidden);
    let generation = app.world().resource::<Scene>().generation;
    let e = app.world_mut().spawn((panel::Action::FreePlacement, Interaction::Pressed)).id();
    app.update();
    app.world_mut().despawn(e);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Sandbox);
    assert_eq!(app.world().resource::<Scene>().generation, generation);
    assert!(!app.world().resource::<panel::Panel>().sandbox);
    assert!(!editing_allowed(&app.world().resource::<Scene>().sim, Some(app.world().resource::<panel::Panel>())));
    assert!(choices(app.world().resource::<Catalog>(), &app.world().resource::<Scene>().sim)
        .contains(&RangeUnitKind::Tank));
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let count = scene.sim.units.len();
        let tick = scene.sim.tick;
        scene.sim.place_sandbox_unit(RangeUnitKind::Tank, true, [320, 16, 320], 0).unwrap();
        assert_eq!(scene.sim.units.len(), count + 1);
        assert_eq!(scene.sim.tick, tick);
    }
    select(&mut app, 1);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Sandbox);
    let e = app.world_mut().spawn((panel::Action::FreePlacement, Interaction::Pressed)).id();
    app.update();
    app.world_mut().despawn(e);
    assert_eq!(app.world().resource::<Catalog>().context, Context::Hidden);
    assert_eq!(app.world().resource::<Scene>().generation, generation);
}
#[test]
fn all_tiers_filter_real_recipes_and_factory_clicks_queue_and_refund() {
    let mut app = app();
    assert!(app.world_mut().resource_mut::<Scene>().sim.battle_order(
        3, sim_core::blast::battle::Order::Hold, None,
    ));
    select(&mut app, 1);
    click(&mut app, Action::Choose(0));
    assert_eq!(
        app.world()
            .resource::<Scene>()
            .sim
            .production_queue(1)
            .unwrap(),
        vec![RangeUnitKind::Tank]
    );
    click(&mut app, Action::Tier(1));
    click(&mut app, Action::Category(2));
    let catalog = app.world().resource::<Catalog>();
    assert!(catalog.filtered());
    assert!(choices(catalog, &app.world().resource::<Scene>().sim).is_empty());
    click(&mut app, Action::ResetFilters);
    let catalog = app.world().resource::<Catalog>();
    assert_eq!((catalog.tier, catalog.category, catalog.page), (0, 0, 0));
    assert_eq!(catalog.motion_selected(Action::Category(0)), Some(true));
    let sim = &app.world().resource::<Scene>().sim;
    assert!(choices(catalog, sim).contains(&RangeUnitKind::Tank));
    assert_eq!(sim.production_queue(1), Some(vec![RangeUnitKind::Tank]));
    click(&mut app, Action::Cancel);
    assert!(app
        .world()
        .resource::<Scene>()
        .sim
        .production_queue(1)
        .unwrap_or_default()
        .is_empty());
    assert!(!app.world().resource::<Catalog>().placing());
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        for next in [RangeUnitKind::KilFactoryT2, RangeUnitKind::KilFactoryT3] {
            finish_timed_factory_upgrade(&mut scene.sim, next);
        }
    }
    click(&mut app, Action::Tier(3));
    let kinds = choices(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
    );
    assert!(kinds.contains(&RangeUnitKind::Spider) && kinds.contains(&RangeUnitKind::Walker04));
    assert!(kinds.iter().all(|k| tier(*k) == 3 && !k.emplacement()));
    click(&mut app, Action::Choose(0));
    assert_eq!(
        app.world()
            .resource::<Scene>()
            .sim
            .production_queue(1)
            .unwrap(),
        vec![RangeUnitKind::Spider]
    );
    assert!(app
        .world()
        .resource::<Scene>()
        .sim
        .matter
        .economy
        .ledger
        .balanced());
    let sim = &app.world().resource::<Scene>().sim;
    let restored = BlastRange::restore(sim.config, &sim.snapshot())
        .expect("upgraded factory keeps paid matter and its queue");
    assert_eq!(sim.state_hash(), restored.state_hash());
}
#[test]
fn placement_cancels_on_selection_generation_and_escape() {
    let mut app = app();
    select(&mut app, 2);
    click(&mut app, Action::Choose(0));
    assert!(app.world().resource::<Catalog>().placing());
    click(&mut app, Action::DismissPlacement);
    assert!(!app.world().resource::<Catalog>().placing());
    click(&mut app, Action::Choose(0));
    assert!(app.world().resource::<Catalog>().placing());
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    app.update();
    assert!(!app.world().resource::<Catalog>().placing());
    assert!(!app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape));
    click(&mut app, Action::Choose(0));
    select(&mut app, 3);
    assert!(!app.world().resource::<Catalog>().placing());
    select(&mut app, 2);
    click(&mut app, Action::Choose(0));
    app.world_mut().resource_mut::<Scene>().generation += 1;
    app.update();
    assert!(!app.world().resource::<Catalog>().placing());
}

#[test]
fn a_card_from_the_previous_selection_cannot_order_for_another_factory() {
    let mut app = app();
    select(&mut app, 1);
    app.world_mut().resource_mut::<Workshop>().controlled = Some(0);
    click(&mut app, Action::Choose(0));
    assert_eq!(
        app.world().resource::<Catalog>().context,
        Context::Engineer(0)
    );
    assert!(app
        .world()
        .resource::<Scene>()
        .sim
        .production_queue(0)
        .is_none());
    click(&mut app, Action::GrebenMode);
    app.update();
    assert_eq!(app.world().resource::<Catalog>().context, Context::Factory(0));
    click(&mut app, Action::Choose(0));
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(0),
        Some(vec![RangeUnitKind::SkobaDrone])
    );
}

#[test]
fn combat_edit_shortcut_and_placement_camera_follow_the_mode_policy() {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    let mut app = app();
    let window = app
        .world_mut()
        .spawn(Window {
            focused: true,
            ..default()
        })
        .id();
    app.add_message::<MouseWheel>();
    app.add_systems(Update, workbench::input.after(input));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(!app.world().resource::<Workshop>().editing);
    assert!(app.world().resource::<Workshop>().pending.is_none());
    assert!(app.world().resource::<Scene>().notice.contains("инженерам"));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    select(&mut app, 2);
    click(&mut app, Action::Choose(0));
    let before = app.world().resource::<Workshop>().zoom;
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        phase: bevy::input::touch::TouchPhase::Moved,
        x: 0.0,
        y: 1.0,
        window,
    });
    app.update();
    assert!(app.world().resource::<Workshop>().zoom < before);
    assert!(app.world().resource::<Catalog>().placing());
    app.world_mut().resource_mut::<Catalog>().pending = None;
    app.world_mut().resource_mut::<panel::Panel>().sandbox = true;
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(app.world().resource::<Workshop>().editing);
    assert!(app.world().resource::<Workshop>().pending.is_some());
}

#[test]
fn all_stock_scenarios_offer_only_their_live_allied_builders_recipes() {
    let config = config(false, false);
    let base = RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
    for id in 0..modding::range_skirmish::STOCK.len() {
        let scenario = modding::range_skirmish::stock(id).unwrap();
        let layout = scenario.apply_to(base.clone()).unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        let mut panel = panel::Panel::new(false, false);
        panel.sandbox = false;
        let mut edit = Workshop::new(Some(layout), true);
        assert_eq!(
            context(&sim, &panel, &edit),
            Context::Sandbox,
            "{id}: setup"
        );
        sim.start_battle().unwrap();
        edit.editing = false;
        assert!(!editing_allowed(&sim, Some(&panel)), "{id}: combat");
        for actor in 0..sim.units.len() {
            edit.controlled = Some(actor);
            let actual = context(&sim, &panel, &edit);
            let u = &sim.units[actor];
            if !sim.allied(actor) || !u.status.alive || sim.unit_under_construction(actor) {
                assert_eq!(actual, Context::Hidden, "{id}/{actor}");
            } else if matches!(u.kind, RangeUnitKind::SkobaDrone | RangeUnitKind::Commander | RangeUnitKind::GrebenStorage) {
                assert_eq!(actual, Context::Engineer(actor), "{id}/{actor}");
            } else {
                let recipes = products(&sim, actor);
                assert_eq!(
                    actual,
                    if recipes.is_empty() {
                        Context::Hidden
                    } else {
                        Context::Factory(actor)
                    },
                    "{id}/{actor}"
                );
                for kind in recipes {
                    assert!(
                        sim.production_cost(kind).is_some(),
                        "{id}: unpriced {kind:?}"
                    );
                }
            }
        }
        panel.sandbox = true;
        edit.controlled = None;
        assert_eq!(
            context(&sim, &panel, &edit),
            Context::Sandbox,
            "{id}: sandbox"
        );
        eprintln!("catalogue scenario {id}: {} OK", scenario.title);
    }
}

#[test]
fn catalogue_refresh_tracks_recipes_costs_upgrade_controls_and_hidden_modes() {
    let mut app = app();
    app.insert_resource(Assets::<Image>::default())
        .insert_resource(Templates::default())
        .insert_resource(frontend::Menu::new(false))
        .init_resource::<spatial_ui::State>()
        .add_systems(PostUpdate, (panel::hud::refresh, refresh, sync_visibility).chain());
    app.world_mut().spawn(Window {
        resolution: (960, 540).into(),
        ..default()
    });
    for kind in RangeUnitKind::ALL {
        app.world_mut()
            .resource_mut::<Catalog>()
            .icons
            .insert(kind.index(), Handle::default());
    }
    let line = app.world_mut().spawn((FactoryLine, Node::default())).id();
    let live_progress = app.world_mut().spawn((Caption::LineProgress, Text::new(""))).id();
    let live_clock = app.world_mut().spawn((Caption::LineClock, Text::new(""))).id();
    let summary_key = app.world_mut()
        .spawn((panel::hud::HudPart::CommandKey(KeyCode::KeyI), Node::default())).id();
    let queue_row = app.world_mut().spawn((QueueWidget, QueueRow, Node::default())).id();
    let queue_card = app.world_mut().spawn((QueueWidget, QueueCard(0), Interaction::default(), Node::default(), BackgroundColor(theme::BUTTON), BorderColor::all(theme::FRAME))).id();
    let queue_pip = app.world_mut().spawn((QueueWidget, QueuePip(0, 0), Node::default(), BackgroundColor(theme::FRAME))).id();
    let queue_number = app.world_mut().spawn((QueueText(Some(0)), Text::new(""))).id();
    let queue_header = app.world_mut().spawn((QueueText(None), Text::new(""))).id();
    let root = app.world_mut().spawn((Root, Node::default())).id();
    let deck = app
        .world_mut()
        .spawn((panel::hud::CommandDeck, Node::default()))
        .id();
    let map = app
        .world_mut()
        .spawn((panel::minimap::MiniRoot, Node {left:px(16),bottom:px(16),..default()}))
        .id();
    let upgrade = app
        .world_mut()
        .spawn((SandboxControl(1), Node::default()))
        .id();
    let caption = app
        .world_mut()
        .spawn((Caption::Item(0), Text::new("")))
        .id();
    let heading = app
        .world_mut()
        .spawn((Caption::Heading, Text::new("")))
        .id();
    let hint = app.world_mut().spawn((Caption::Hint, Text::new(""))).id();
    let briefing = app
        .world_mut()
        .spawn((panel::hud::BriefingCard, Node::default()))
        .id();
    select(&mut app, 1);
    assert_eq!(
        app.world().get::<Node>(root).unwrap().display,
        Display::Flex
    );
    assert_eq!(
        app.world().get::<Node>(deck).unwrap().display,
        Display::None
    );
    assert_eq!(app.world().get::<Node>(map).unwrap().display, Display::Flex);
    assert_eq!(app.world().get::<Node>(map).unwrap().bottom,px(16));
    assert_eq!(
        app.world().get::<Node>(briefing).unwrap().display,
        Display::None
    );
    assert_eq!(
        app.world().get::<Node>(upgrade).unwrap().display,
        Display::Flex
    );
    let recipe = choices(app.world().resource::<Catalog>(), &app.world().resource::<Scene>().sim)[0];
    assert_eq!(app.world().get::<Text>(caption).unwrap().0, unit_names::names(recipe).short);
    assert_eq!(app.world().get::<Node>(line).unwrap().display, Display::Flex);
    assert_eq!(app.world().get::<Text>(live_progress).unwrap().0, "—");
    assert!(app.world().get::<Text>(live_clock).unwrap().0.is_empty());
    app.update();
    assert_eq!(app.world().get::<Node>(summary_key).unwrap().display, Display::None);
    let details = recipe_details(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
        recipe,
        None,
    );
    assert!(details.contains("Масса") && details.contains("Энергия"),
        "live quotes stay in hover details, not recipe cells");
    let mass = app.world().resource::<Scene>().sim.production_quote(1, recipe)
        .map(|(mass, _, _)| economy_display::mass_cost(mass)).expect("live recipe quote");
    assert!(details.contains(&format!("Масса {mass}")));
    let projected = spatial_catalog(app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim, app.world().resource::<Scene>().generation, 1)
        .expect("selected factory projection");
    assert_eq!(projected.recipes.first().map(|r| r.kind), Some(recipe));
    assert!(!projected.has_work);
    assert_eq!(app.world().get::<Node>(queue_row).unwrap().display, Display::None);
    assert_eq!(app.world().get::<Node>(queue_card).unwrap().display, Display::None);
    assert!(app.world().get::<Text>(queue_header).unwrap().0.contains("пусто"));
    click(&mut app, Action::Choose(0));
    assert_eq!(app.world().get::<Text>(live_progress).unwrap().0, "0%");
    assert!(!app.world().get::<Text>(live_clock).unwrap().0.is_empty());
    assert_eq!(app.world().get::<Node>(queue_card).unwrap().display, Display::Flex);
    let queued_before_hover = app.world().resource::<Scene>().sim.production_queue(1);
    let idle_ink = app.world().get::<BackgroundColor>(queue_card).unwrap().0;
    *app.world_mut().get_mut::<Interaction>(queue_card).unwrap() = Interaction::Hovered;
    app.update();
    assert_ne!(app.world().get::<BackgroundColor>(queue_card).unwrap().0, idle_ink);
    assert_eq!(app.world().resource::<Scene>().sim.production_queue(1), queued_before_hover,
        "hover highlights a future order without submitting or cancelling production");
    *app.world_mut().get_mut::<Interaction>(queue_card).unwrap() = Interaction::None;
    app.update();
    assert_eq!(app.world().get::<BackgroundColor>(queue_card).unwrap().0, idle_ink);
    assert_eq!(app.world().get::<Text>(queue_number).unwrap().0, "1");
    assert_eq!(app.world().get::<Node>(queue_pip).unwrap().display, Display::Flex);
    assert!(app.world().get::<Text>(queue_header).unwrap().0.contains("1 / 1"));
    assert!(app
        .world()
        .get::<Text>(hint)
        .unwrap()
        .0
        .contains("добавлен"));
    assert!(app
        .world()
        .get::<Text>(heading)
        .unwrap()
        .0
        .contains("заказов: 1"));
    click(&mut app, Action::Cancel);
    assert_eq!(app.world().get::<Text>(live_progress).unwrap().0, "—");
    assert!(app.world().get::<Text>(live_clock).unwrap().0.is_empty());
    assert!(app.world_mut().resource_mut::<Scene>().sim.battle_order(
        3, sim_core::blast::battle::Order::Hold, None,
    ));
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        for next in [RangeUnitKind::KilFactoryT2, RangeUnitKind::KilFactoryT3, RangeUnitKind::KilFactoryT4] {
            finish_timed_factory_upgrade(&mut scene.sim, next);
        }
    }
    app.update();
    assert_eq!(
        app.world().get::<Node>(upgrade).unwrap().display,
        Display::None
    );
    select(&mut app, 0);
    assert_eq!(app.world().get::<Node>(line).unwrap().display, Display::None);
    assert_eq!(app.world().get::<Node>(queue_row).unwrap().display, Display::None,
        "Greben crew queue is owned by the upper global island");
    assert_eq!(
        app.world().get::<Node>(upgrade).unwrap().display,
        Display::None,
        "storage cannot upgrade like a Kil"
    );
    let first_building = choices(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
    )[0];
    assert!(app.world().get::<Text>(caption).unwrap().0.contains(unit_names::names(first_building).short),
        "Greben's engineer catalogue must show its selected building");
    select(&mut app, 2);
    let recipe = choices(app.world().resource::<Catalog>(), &app.world().resource::<Scene>().sim)[0];
    assert_eq!(app.world().get::<Text>(caption).unwrap().0, unit_names::names(recipe).short,
        "recipe cells keep the name only; the real quote belongs in the tooltip");
    app.insert_resource(frontend::Menu::new(true));
    app.update();
    assert_eq!(
        app.world().get::<Node>(root).unwrap().display,
        Display::None
    );
    app.insert_resource(frontend::Menu::new(false));
    app.world_mut().resource_mut::<pilot::Pilot>().actor = Some(3);
    app.update();
    assert_eq!(
        app.world().get::<Node>(root).unwrap().display,
        Display::None
    );
    app.world_mut().resource_mut::<pilot::Pilot>().actor = None;
    select(&mut app, 3);
    assert_eq!(
        app.world().get::<Node>(deck).unwrap().display,
        Display::None
    );
    assert_eq!(app.world().get::<Node>(map).unwrap().display, Display::Flex);
    assert_eq!(
        app.world().get::<Node>(briefing).unwrap().display,
        Display::Flex,
        "HUD restores feedback after the catalogue closes"
    );
    app.world_mut().resource_mut::<panel::Panel>().sandbox = true;
    app.update();
    assert_eq!(app.world().resource::<Catalog>().per_page, 3);
    click(&mut app, Action::Page(100));
    let c = app.world().resource::<Catalog>();
    let real_recipes = choices(c, &app.world().resource::<Scene>().sim);
    assert_eq!(c.page, (real_recipes.len() - 1) / c.per_page,
        "large page increments stop on the last page of the actual recipe inventory");
    click(&mut app, Action::Tier(4));
    let c = app.world().resource::<Catalog>();
    assert_eq!(
        choices(c, &app.world().resource::<Scene>().sim),
        vec![
            RangeUnitKind::KilFactoryT4,
            RangeUnitKind::PryahaT4,
            RangeUnitKind::KupelT4,
            RangeUnitKind::NimbusT4,
        ]
    );
    assert_eq!(c.page, 0);
}

#[test]
fn a_polygon_experiment_after_combat_restores_free_placement() {
    let mut app = app();
    let layout =
        RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
    let zone = layout
        .zones
        .iter()
        .position(|z| z.scenario.is_some())
        .unwrap();
    let id = app
        .world_mut()
        .spawn((panel::Action::Scenario(zone as u8), Interaction::Pressed))
        .id();
    app.update();
    app.world_mut().despawn(id);
    assert!(app.world().resource::<panel::Panel>().sandbox);
    assert!(app.world().resource::<Workshop>().pending.is_some());
}

#[test]
fn sandbox_spawn_preserves_damage_tick_matter_and_snapshot() {
    let mut layout =
        RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
    layout.units.clear();
    layout.blocks.clear();
    layout.shields.clear();
    layout.course = None;
    layout.clear_min = [1, 1];
    layout.clear_max = [639, 639];
    let config = config(false, false);
    let mut sim = BlastRange::with_layout(config, layout).unwrap();
    for _ in 0..3 {
        sim.step();
    }
    let tick = sim.tick;
    let gun = sim.gun.motion.pos;
    let id = sim
        .place_sandbox_unit(RangeUnitKind::Tank, true, [500, 16, 500], 1)
        .unwrap();
    assert_eq!(id, 0);
    assert_eq!(sim.tick, tick);
    assert_eq!(sim.gun.motion.pos, gun);
    assert!(sim.matter.economy.ledger.balanced());
    let before = sim.state_hash();
    let restored = BlastRange::restore(config, &sim.snapshot()).unwrap();
    assert_eq!(restored.state_hash(), before);
    let rejected = sim.place_sandbox_unit(RangeUnitKind::Tank, true, [500, 16, 500], 1);
    assert!(rejected.is_err());
    assert_eq!(sim.state_hash(), before);
}
#[test]
fn higher_tier_sites_reserve_space_and_survive_save_and_completion() {
    let (mut sim, _) = fixture();
    sim.battle.phase = Phase::Setup;
    let at = [1840, 16, 900];
    assert!(sim.can_construct(RangeUnitKind::TurretT2, true, at));
    let site = sim
        .create_construction_site(RangeUnitKind::TurretT2, true, at)
        .unwrap();
    assert!(!sim.can_construct(RangeUnitKind::ArtilleryTurretT3, true, at));
    let copy = BlastRange::restore(sim.config, &sim.snapshot()).unwrap();
    assert_eq!(sim.state_hash(), copy.state_hash());
    let mut checked_partial = false;
    for _ in 0..1200 {
        sim.step();
        if let Some(u) = sim.units.iter().find(|u| u.kind == RangeUnitKind::TurretT2) {
            assert!(u.status.alive,"partial building: status {:?}, integrity {:?}, removed {}, core {:?}/{:?}, segments {:?}, pos {:?}",u.status,u.integrity,u.removed.len(),u.body.core,u.body.core_size,u.seg_gone,u.motion.pos);
            if !checked_partial {
                assert!(!u.status.weapon);
                let mut last = ("", 0, None);
                let restored =
                    BlastRange::restore_observed(sim.config, &sim.snapshot(), |a, b, c| {
                        last = (a, b, c)
                    })
                    .unwrap_or_else(|| panic!("decoder stopped at {last:?}"));
                assert_eq!(
                    sim.state_hash(),
                    restored.state_hash(),
                    "unfinished building round trip"
                );
                checked_partial = true;
            }
        }
        if sim.construction_sites()[site].complete {
            break;
        }
    }
    assert!(
        sim.construction_sites()[site].complete,
        "drones must complete the actual T2 building: {:?}, stock {:?}",
        sim.construction_sites()[site],
        sim.side_store(true)
    );
    assert!(sim.matter.economy.ledger.balanced());
    let restored = BlastRange::restore(sim.config, &sim.snapshot()).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
}


#[test]
fn actual_hover_and_capture_preview_share_the_real_quote_island() {
    let mut app=app();
    app.insert_resource(frontend::Menu::new(false)).init_resource::<Time>().init_resource::<UiScale>()
        .init_resource::<spatial_ui::State>().add_systems(PostUpdate,tooltip);
    app.world_mut().spawn(Window{resolution:(960,540).into(),..default()});
    {let mut c=app.world_mut().resource_mut::<Catalog>();c.context=Context::Factory(1);c.per_page=5;}
    app.world_mut().resource_mut::<Workshop>().controlled=Some(1);
    app.world_mut().spawn((Root,Node::default()));
    let card=app.world_mut().spawn((Slot(0),Interaction::Hovered)).id();
    let tip=app.world_mut().spawn((RecipeTooltip,Node::default())).id();
    let label=app.world_mut().spawn((RecipeTooltipText,Text::new(""))).id();
    for _ in 0..4 {app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(100));app.update();}
    assert_eq!(app.world().get::<Node>(tip).unwrap().display,Display::Flex);
    let hover=app.world().get::<Text>(label).unwrap().0.clone();
    let quote=app.world().resource::<Scene>().sim.production_quote(1,RangeUnitKind::Tank).unwrap();
    let expected_mmss=economy_display::seconds_mmss(u64::from(quote.1),sim_core::TICKS_PER_SECOND as u64);
    assert!(hover.contains(&economy_display::mass_cost(quote.0))&&hover.contains(&expected_mmss)&&hover.contains("питание"));
    assert!(!hover.contains("Пит.")&&!hover.contains("М "));
    let node=app.world().get::<Node>(tip).unwrap();
    let placement=(node.left,node.top,node.bottom,node.width);
    assert_eq!(placement,(px(186),Val::Auto,px(quote_bottom(Vec2::new(960.,540.))),px(248)));
    *app.world_mut().get_mut::<Interaction>(card).unwrap()=Interaction::None;
    app.insert_resource(spatial_ui::State::default().with_tooltip_preview(Some(0)));
    app.update();
    assert_eq!(app.world().get::<Node>(tip).unwrap().display,Display::Flex);
    assert_eq!(app.world().get::<Text>(label).unwrap().0,hover);
    let node=app.world().get::<Node>(tip).unwrap();
    assert_eq!((node.left,node.top,node.bottom,node.width),placement);

    let sim=&app.world().resource::<Scene>().sim;
    let cat=app.world().resource::<Catalog>();
    let locked_t3=live_quote(cat,sim,None,RangeUnitKind::KilFactoryT3,None);
    let expected_delta=sim.construction_cost(RangeUnitKind::KilFactoryT3).unwrap()
        .saturating_sub(sim.construction_cost(RangeUnitKind::KilFactoryT2).unwrap());
    assert_eq!(locked_t3.mass,Some(expected_delta),"locked T3 factory upgrade preview must quote incremental delta");
    assert_eq!(locked_t3.power_per_sec,Some(sim.economic_rules().print_power));
    assert!(locked_t3.ticks.unwrap()<=16*sim_core::TICKS_PER_SECOND as u64,"locked T3 upgrade preview must use upgrade print rate, got {:?} ticks",locked_t3.ticks);
}


#[test]
fn hidden_combat_context_hides_filters_and_deselection_preserves_projection_toggles() {
    let mut layout = RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
    layout.size = [1600, 384, 1600];
    layout.battle = true;
    layout.idle_enemies = true;
    layout.course = None;
    layout.ready = None;
    layout.shields.clear();
    layout.unit_yaws.clear();
    layout.gun = [250, 24, 400];
    layout.target = [1250, 16, 1250];
    layout.clear_min = [1, 1];
    layout.clear_max = [1599, 1599];
    layout.blocks = vec![
        RangeBlock { min: [0; 3], max: [1600, 384, 1600], material: 0 },
        RangeBlock { min: [0; 3], max: [1600, 16, 1600], material: 1 },
    ];
    layout.units = vec![
        RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [550, 16, 750], weapon: None },
        RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [1150, 16, 650], weapon: None },
        RangeUnitDef { kind: RangeUnitKind::Tank, allied: false, at: [1420, 16, 1420], weapon: None },
        RangeUnitDef { kind: RangeUnitKind::Spider, allied: true, at: [550, 16, 1100], weapon: None },
    ];
    layout.economy = Some(modding::range_economy::RangeEconomy::stock());
    let mut sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    let edit = Workshop::new(Some(layout), false);
    let mut app = panel::hud::tests::app_with_scene(sim, edit);
    let mut fonts = Assets::<Font>::default();
    let mut images = Assets::<Image>::default();
    let mut gizmo_config = bevy::gizmos::config::GizmoConfigStore::default();
    gizmo_config.insert(bevy::gizmos::config::GizmoConfig::default(), bevy::gizmos::config::DefaultGizmoConfigGroup);
    let camera = app.world_mut().spawn(Camera2d).id();
    if app.world_mut().query_filtered::<Entity, With<CatalogPart>>().iter(app.world()).next().is_none() {
        build(&mut app.world_mut().commands(), camera, &TextFont::default());
    }
    if app.world_mut().query_filtered::<Entity, With<production_hud::Root>>().iter(app.world()).next().is_none() {
        production_hud::build(&mut app.world_mut().commands(), camera, &TextFont::default());
    }
    spatial_ui::build(&mut app.world_mut().commands(), camera, &TextFont::default(), &mut fonts, &mut images);
    let mut camera3d = Camera::default();
    camera3d.computed.target_info = Some(bevy::camera::RenderTargetInfo { physical_size: UVec2::new(960, 540), scale_factor: 1. });
    camera3d.computed.clip_from_view = Mat4::orthographic_rh(-2200., 2200., -1237.5, 1237.5, 0.1, 10000.);
    app.world_mut().spawn((workbench::EditorCamera, camera3d, Transform::from_xyz(1550., 1500., 1950.).looking_at(Vec3::new(550., 100., 550.), Vec3::Y)));
    app.init_resource::<Catalog>()
        .insert_resource(laboratory::Laboratory::new(false))
        .init_resource::<pilot::Pilot>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(frontend::Menu::new(false))
        .insert_resource(Templates::default())
        .insert_resource(images)
        .insert_resource(gizmo_config)
        .init_resource::<Time>()
        .init_resource::<UiScale>()
        .init_resource::<spatial_ui::State>()
        .init_resource::<production_hud::State>()
        .add_systems(Update, input.after(panel::actions))
        .add_systems(Update, spatial_ui::input.after(input))
        .add_systems(PostUpdate, (responsive, refresh, sync_visibility, production_hud::refresh, spatial_ui::update).chain().after(ui_snapshot::publish));
    app.world_mut().resource_mut::<panel::Panel>().sandbox = false;
    app.world_mut().spawn(Window { resolution: (960, 540).into(), ..default() });

    // Frame with no unit selected (projection == None), then select combat Tank (Context::Hidden).
    app.update();
    select(&mut app, 1);
    for _ in 0..4 {
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(100));
        app.update();
    }
    let mut parts = app.world_mut().query::<(&CatalogPart, &Node)>();
    assert!(
        parts.iter(app.world()).filter(|(p, _)| !matches!(p, CatalogPart::QueuePreview)).all(|(_, n)| n.display == Display::None),
        "combat unit without build/produce capability must hide both Filters and Row"
    );
    let qroot = app.world_mut().query_filtered::<Entity, With<production_hud::Root>>().iter(app.world()).next().unwrap();
    assert_eq!(app.world().get::<Node>(qroot).unwrap().width, px(960. * 0.28));

    fn settle(app: &mut App) {
        for _ in 0..5 {app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(100));app.update();}
    }
    fn catalog_display(app: &mut App, filters: Display, row: Display) {
        let preview = Display::Flex;
        let mut parts = app.world_mut().query::<(&CatalogPart, &Node)>();
        assert_eq!(parts.iter(app.world()).count(), 3);
        for (part, node) in parts.iter(app.world()) {
            assert_eq!(node.display, match part {CatalogPart::Filters=>filters,CatalogPart::Row=>row,CatalogPart::QueuePreview=>preview});
        }
    }
    fn part(app: &mut App, want: spatial_ui::Part) -> Entity {
        app.world_mut().query::<(Entity,&spatial_ui::Part)>().iter(app.world()).find_map(|(e,p)|(*p==want).then_some(e)).unwrap()
    }
    for (width,height,scale) in [(960,540,1.),(1920,1080,1.),(3840,2160,2.)] {
        app.world_mut().query::<&mut Window>().single_mut(app.world_mut()).unwrap().resolution=(width,height).into();
        app.world_mut().resource_mut::<UiScale>().0=scale;
        app.world_mut().query_filtered::<&mut Camera,With<workbench::EditorCamera>>().single_mut(app.world_mut()).unwrap()
            .computed.target_info=Some(bevy::camera::RenderTargetInfo{physical_size:UVec2::new(width,height),scale_factor:1.});
        for selected in [Some(1),None,Some(3),None] {
            {let mut edit=app.world_mut().resource_mut::<Workshop>();edit.controlled=selected;edit.selected_units=selected.into_iter().collect();}
            settle(&mut app);catalog_display(&mut app,Display::None,Display::None);
            let deck=part(&mut app,spatial_ui::Part::Deck);
            let expected=if selected.is_some(){Display::Flex}else{Display::None};
            assert_eq!(app.world().get::<Node>(deck).unwrap().display,expected);
        }
        select(&mut app,0);settle(&mut app);
        assert!(app.world().resource::<spatial_ui::State>().visible,"fixed unit inspector must open for selected factory");
        catalog_display(&mut app,Display::Flex,Display::Flex);
        let ticks:Vec<_>=app.world_mut().query_filtered::<Entity,With<CatalogPart>>().iter(app.world())
            .map(|e|(e,app.world().entity(e).get_ref::<Node>().unwrap().last_changed())).collect();
        settle(&mut app);
        for (e,tick) in ticks {assert_eq!(app.world().entity(e).get_ref::<Node>().unwrap().last_changed(),tick,"catalogue visibility must have one owner");}
        app.insert_resource(frontend::Menu::new(true));settle(&mut app);catalog_display(&mut app,Display::None,Display::None);
        let deck=part(&mut app,spatial_ui::Part::Deck);
        assert_eq!(app.world().get::<Node>(deck).unwrap().display,Display::None);
        app.insert_resource(frontend::Menu::new(false));settle(&mut app);
        assert!(app.world().resource::<spatial_ui::State>().visible);
        catalog_display(&mut app,Display::Flex,Display::Flex);
    }
}

#[test]
fn construction_systems_initialize_without_ecs_aliasing_and_avoid_forbidden_glyphs() {
    use bevy::ecs::system::{IntoSystem, System};
    let mut w = World::new();
    IntoSystem::into_system(input).initialize(&mut w);
    IntoSystem::into_system(refresh).initialize(&mut w);
    IntoSystem::into_system(responsive).initialize(&mut w);
    IntoSystem::into_system(sync_visibility).initialize(&mut w);
    IntoSystem::into_system(tooltip).initialize(&mut w);
    IntoSystem::into_system(production_hud::refresh).initialize(&mut w);

    let mut app = App::new();
    app.insert_resource(Assets::<Image>::default());
    let camera = app.world_mut().spawn_empty().id();
    build(&mut app.world_mut().commands(), camera, &TextFont::default());
    app.world_mut().flush();
    let mut queue_visuals = app.world_mut().query_filtered::<Has<QueueWidget>, Or<(With<QueueCard>, With<QueuePip>)>>();
    assert_eq!(queue_visuals.iter(app.world()).count(), QUEUE_RING_SEGMENTS + 2);
    assert!(queue_visuals.iter(app.world()).all(|connected| connected),
        "native progress ticks and upcoming cards must participate in the real queue refresh");

    let texts: Vec<String> = app
        .world_mut()
        .query::<&Text>()
        .iter(app.world())
        .map(|t| t.0.clone())
        .collect();
    for t in &texts {
        for forbidden in ['⬡', '⚡', '⏱', '●', '▸', '#'] {
            assert!(
                !t.contains(forbidden),
                "forbidden glyph {forbidden:?} found in UI text {t:?}"
            );
        }
    }
    assert_eq!(texts.iter().filter(|t| t.as_str() == "Все").count(), 1, "one category reset, no duplicate tier reset");
    assert!(!texts.iter().any(|t| t == "Всё"));
    assert!(texts.iter().any(|t| t == "Техника"));
    assert!(texts.iter().any(|t| t == "Постройки"));
    assert!(texts.iter().any(|t| t == "Поезда"));
    for &(_, hk) in &SLOT_HOTKEYS {
        assert!(texts.iter().any(|t| t == hk), "missing slot hotkey label {hk}");
    }
    assert_eq!(name(RangeUnitKind::Walker04), "Тяжёлый шагоход");
}

#[test]
fn recipe_hotkeys_q_to_o_batch_orders_rmb_tail_cancel_and_yaw_guard() {
    let mut app = app();
    app.world_mut().spawn(Window {
        resolution: (1920, 1080).into(),
        focused: true,
        ..default()
    });
    let camera = app.world_mut().spawn(Camera2d).id();
    build(&mut app.world_mut().commands(), camera, &TextFont::default());
    app.world_mut().flush();
    app.insert_resource(Assets::<Image>::default())
        .insert_resource(Templates::default())
        .insert_resource(frontend::Menu::new(false))
        .init_resource::<Time>()
        .init_resource::<UiScale>()
        .init_resource::<spatial_ui::State>()
        .add_systems(PostUpdate, (responsive, refresh, sync_visibility).chain());

    select(&mut app, 1);
    app.update();
    assert_eq!(app.world().resource::<Catalog>().context, Context::Factory(1));

    // Q queues 1 Tank; Shift+Q queues 5 Tanks; Ctrl+Q queues 10 Tanks.
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyQ);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(1).unwrap().len(),
        1
    );

    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ShiftLeft);
        keys.press(KeyCode::KeyQ);
    }
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(1).unwrap().len(),
        6
    );

    // Cancel 2 orders -> len == 4, then Ctrl+Q queues 10 Tanks -> len == 14 (under 16-slot SIM queue limit).
    for _ in 0..2 {
        assert!(app
            .world_mut()
            .resource_mut::<Scene>()
            .sim
            .execute_command(Command::Cancel { actor: 1 })
            .accepted());
    }
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyQ);
    }
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(1).unwrap().len(),
        14
    );

    // W queues slot 1 (2nd recipe) at the end of the queue -> len == 15.
    let second_kind = choices(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
    )[1];
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyW);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(
        app.world()
            .resource::<Scene>()
            .sim
            .production_queue(1)
            .unwrap()
            .last()
            .copied(),
        Some(second_kind)
    );

    let slot0_entity = app
        .world_mut()
        .query::<(Entity, &Slot)>()
        .iter(app.world())
        .find_map(|(e, s)| (s.0 == 0).then_some(e))
        .unwrap();
    let slot1_entity = app
        .world_mut()
        .query::<(Entity, &Slot)>()
        .iter(app.world())
        .find_map(|(e, s)| (s.0 == 1).then_some(e))
        .unwrap();

    // RMB on slot 0 (Tank) must NOT cancel when second_kind is at the tail.
    *app.world_mut()
        .get_mut::<bevy::ui::RelativeCursorPosition>(slot0_entity)
        .unwrap() = bevy::ui::RelativeCursorPosition {
        cursor_over: true,
        normalized: Some(Vec2::splat(0.5)),
    };
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    app.update();
    *app.world_mut()
        .get_mut::<bevy::ui::RelativeCursorPosition>(slot0_entity)
        .unwrap() = default();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .reset_all();
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(1).unwrap().len(),
        15
    );
    assert!(app.world().resource::<Scene>().notice.contains("конца очереди"));

    // RMB on slot 1 (matching queue tail) cancels that last order -> len == 14.
    *app.world_mut()
        .get_mut::<bevy::ui::RelativeCursorPosition>(slot1_entity)
        .unwrap() = bevy::ui::RelativeCursorPosition {
        cursor_over: true,
        normalized: Some(Vec2::splat(0.5)),
    };
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    app.update();
    *app.world_mut()
        .get_mut::<bevy::ui::RelativeCursorPosition>(slot1_entity)
        .unwrap() = default();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .reset_all();
    assert_eq!(
        app.world().resource::<Scene>().sim.production_queue(1).unwrap().len(),
        14
    );

    // When placing in free-placement Sandbox, Q and E rotate yaw without re-selecting recipes.
    app.world_mut().resource_mut::<panel::Panel>().free_placement = true;
    app.update();
    assert_eq!(app.world().resource::<Catalog>().context, Context::Sandbox);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyQ);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    let chosen = app.world().resource::<Catalog>().pending.expect("Q starts placement");
    assert_eq!(app.world().resource::<Catalog>().yaw, 0);

    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(app.world().resource::<Catalog>().pending, Some(chosen));
    assert_eq!(app.world().resource::<Catalog>().yaw, 1);
}

#[test]
fn tooltip_grid_tier_locks_deficit_states_and_dock_bounds_fit_cleanly() {
    let mut app = app();
    {
        // The stock factory pays for its pipe in the first production phase.
        // The quote already deducts this one-off cost and must not charge twice.
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let sim = &mut scene.sim;
        let (_, _, cost) = sim.factory_supply_quote(1).unwrap();
        let held = sim.side_store(true).unwrap().0;
        assert!(held > cost && !sim.factory_supply_connected(1));
        let original = sim.state_hash();
        assert_eq!(available_mass_for(Context::Factory(1), sim, None), Some(held - cost));
        assert_eq!(sim.state_hash(), original);
        sim.step();
        assert!(sim.factory_supply_connected(1));
        assert_eq!(available_mass_for(Context::Factory(1), sim, None), Some(held - cost));
    }
    let window = app
        .world_mut()
        .spawn(Window {
            resolution: (1920, 1080).into(),
            focused: true,
            ..default()
        })
        .id();
    let camera = app.world_mut().spawn(Camera2d).id();
    build(&mut app.world_mut().commands(), camera, &TextFont::default());
    app.world_mut().flush();
    app.insert_resource(Assets::<Image>::default())
        .insert_resource(Templates::default())
        .insert_resource(frontend::Menu::new(false))
        .init_resource::<Time>()
        .init_resource::<UiScale>()
        .init_resource::<spatial_ui::State>()
        .add_systems(
            PostUpdate,
            (responsive, refresh, sync_visibility, tooltip).chain(),
        );

    // Check quote surface and thin leader on RecipeTooltip.
    let tip = app
        .world_mut()
        .query_filtered::<Entity, With<RecipeTooltip>>()
        .single(app.world())
        .unwrap();
    let notch = app
        .world_mut()
        .query_filtered::<Entity, With<RecipeTooltipNotch>>()
        .single(app.world())
        .unwrap();
    assert_eq!(
        app.world().get::<BackgroundColor>(tip).unwrap().0,
        theme::PANEL_TOOLTIP
    );
    assert_eq!(
        app.world().get::<BackgroundColor>(notch).unwrap().0,
        Color::NONE
    );
    let notch_node = app.world().get::<Node>(notch).unwrap();
    assert_eq!((notch_node.width, notch_node.height), (px(1.), px(14.)));

    // AuxRoot must not contain duplicate factory Upgrade or catalog Page buttons.
    assert_eq!(
        app.world_mut()
            .query::<&Action>()
            .iter(app.world())
            .filter(|a| **a == Action::Upgrade)
            .count(),
        0
    );

    select(&mut app, 1);
    app.insert_resource(spatial_ui::State::default().with_tooltip_preview(Some(0)));
    app.update();

    // Desktop 1920x1080: 96px row height, 72x38 thumb box, paginators hidden on 1-page T1 factory, AuxRoot hidden.
    let row_entity = app
        .world_mut()
        .query::<(Entity, &CatalogPart)>()
        .iter(app.world())
        .find_map(|(e, p)| matches!(p, CatalogPart::Row).then_some(e))
        .unwrap();
    assert_eq!(app.world().get::<Node>(row_entity).unwrap().height, px(96.));
    let thumb0 = app
        .world_mut()
        .query::<(Entity, &SlotThumbBox)>()
        .iter(app.world())
        .find_map(|(e, b)| (b.0 == 0).then_some(e))
        .unwrap();
    assert_eq!(
        (
            app.world().get::<Node>(thumb0).unwrap().width,
            app.world().get::<Node>(thumb0).unwrap().height
        ),
        (px(72.), px(38.))
    );
    assert!(app
        .world_mut()
        .query::<(&PageArrow, &Node)>()
        .iter(app.world())
        .all(|(_, n)| n.display == Display::None));
    let aux = app
        .world_mut()
        .query_filtered::<Entity, With<AuxRoot>>()
        .single(app.world())
        .unwrap();
    assert_eq!(app.world().get::<Node>(aux).unwrap().display, Display::None);

    // Verify [Q] keycap and CYAN availability status on tooltip.
    let key_txt = app
        .world_mut()
        .query::<(&RecipeTooltipMeta, &Text)>()
        .iter(app.world())
        .find_map(|(m, t)| matches!(m, RecipeTooltipMeta::Key).then_some(t.0.clone()))
        .unwrap();
    assert_eq!(key_txt, "[Q]");
    let status_txt = app
        .world_mut()
        .query::<(&RecipeTooltipMeta, &Text)>()
        .iter(app.world())
        .find_map(|(m, t)| matches!(m, RecipeTooltipMeta::Status).then_some(t.0.clone()))
        .unwrap();
    assert_eq!(status_txt, "Доступен к производству");

    // Clicking Tier(2) on T1 factory previews locked T2 units (slot 1, after KilFactoryT2 upgrade) with LAVENDER status; clicking again resets to 0.
    app.insert_resource(spatial_ui::State::default().with_tooltip_preview(Some(1)));
    click(&mut app, Action::Tier(2));
    app.update();
    assert_eq!(app.world().resource::<Catalog>().tier, 2);
    let locked_status = app
        .world_mut()
        .query::<(&RecipeTooltipMeta, &Text)>()
        .iter(app.world())
        .find_map(|(m, t)| matches!(m, RecipeTooltipMeta::Status).then_some(t.0.clone()))
        .unwrap();
    assert_eq!(locked_status, "Нужен завод T2");
    app.insert_resource(spatial_ui::State::default().with_tooltip_preview(Some(0)));
    click(&mut app, Action::Tier(2));
    app.update();
    assert_eq!(app.world().resource::<Catalog>().tier, 0);

    // Queuing two orders and stepping SIM shows the ×2 AMBER badge and active SlotProgress bar.
    click(&mut app, Action::Choose(0));
    click(&mut app, Action::Choose(0));
    for _ in 0..4 {
        app.world_mut().resource_mut::<Scene>().sim.step();
    }
    app.update();
    let (q_txt, q_disp) = app
        .world_mut()
        .query::<(&SlotCostPart, &Text, &Node)>()
        .iter(app.world())
        .find_map(|(p, t, n)| {
            matches!(p, SlotCostPart::QueueCount(0)).then_some((t.0.clone(), n.display))
        })
        .unwrap();
    assert_eq!((q_txt.as_str(), q_disp), ("×2", Display::Flex));
    let prog_disp = app
        .world_mut()
        .query::<(&SlotProgress, &Node)>()
        .iter(app.world())
        .find_map(|(p, n)| (p.0 == 0).then_some(n.display))
        .unwrap();
    assert_eq!(prog_disp, Display::Flex);

    // The card and tooltip use the same high-contrast shortfall ink.
    app.insert_resource(ui_snapshot::UiSnapshot {
        matter_total: Some((0, 1_000_000)),
        ..default()
    });
    bevy::ecs::system::RunSystemOnce::run_system_once(app.world_mut(), refresh).unwrap();
    bevy::ecs::system::RunSystemOnce::run_system_once(app.world_mut(), tooltip).unwrap();
    let mass_col = app
        .world_mut()
        .query::<(&SlotCostPart, &TextColor)>()
        .iter(app.world())
        .find_map(|(p, c)| matches!(p, SlotCostPart::MassText(0)).then_some(c.0))
        .unwrap();
    assert_eq!(mass_col, SHORTFALL_INK);
    let deficit_status = app
        .world_mut()
        .query::<(&RecipeTooltipMeta, &Text)>()
        .iter(app.world())
        .find_map(|(m, t)| matches!(m, RecipeTooltipMeta::Status).then_some(t.0.clone()))
        .unwrap();
    assert!(
        deficit_status.starts_with("Не хватает ") && deficit_status.ends_with(" массы"),
        "unexpected deficit status: {deficit_status:?}"
    );
    assert!(app.world_mut().query::<(&RecipeTooltipMeta, &Text)>().iter(app.world())
        .any(|(part, t)| matches!(part, RecipeTooltipMeta::Footer) && t.as_str().contains("оплата по частям")));

    // Compact 960x540 preserves SlotCostRow and shrinks CatalogPart::Row to 82px.
    app.world_mut().get_mut::<Window>(window).unwrap().resolution = (960, 540).into();
    app.update();
    assert_eq!(app.world().get::<Node>(row_entity).unwrap().height, px(82.));
    assert!(app
        .world_mut()
        .query::<(&SlotCostRow, &Node)>()
        .iter(app.world())
        .all(|(_, n)| n.display == Display::Flex));
}

#[test]
fn slot_e_hotkey_respects_sandbox_reservation_across_card_tooltip_and_input() {
    let mut app = app();
    let _window = app
        .world_mut()
        .spawn(Window {
            resolution: (1920, 1080).into(),
            focused: true,
            ..default()
        })
        .id();
    let camera = app.world_mut().spawn(Camera2d).id();
    build(&mut app.world_mut().commands(), camera, &TextFont::default());
    app.world_mut().flush();
    app.insert_resource(Assets::<Image>::default())
        .insert_resource(Templates::default())
        .insert_resource(frontend::Menu::new(false))
        .init_resource::<Time>()
        .init_resource::<UiScale>()
        .init_resource::<spatial_ui::State>()
        .add_systems(
            PostUpdate,
            (responsive, refresh, sync_visibility, tooltip).chain(),
        );

    select(&mut app, 0);
    app.insert_resource(spatial_ui::State::default().with_tooltip_preview(Some(2)));

    let read_slot2_labels = |app: &mut App| -> (String, String) {
        let card = app
            .world_mut()
            .query::<(&Caption, &Text)>()
            .iter(app.world())
            .find_map(|(c, t)| matches!(c, Caption::Hotkey(2)).then_some(t.0.clone()))
            .unwrap();
        let tip = app
            .world_mut()
            .query::<(&RecipeTooltipMeta, &Text)>()
            .iter(app.world())
            .find_map(|(m, t)| matches!(m, RecipeTooltipMeta::Key).then_some(t.0.clone()))
            .unwrap();
        (card, tip)
    };

    // 1. Sandbox with free_placement=false: E is reserved by editor -> card & tooltip show mouse LMB, KeyE does not pick slot 2.
    {
        let mut p = app.world_mut().resource_mut::<panel::Panel>();
        p.sandbox = true;
        p.free_placement = false;
    }
    app.update();
    assert_eq!(read_slot2_labels(&mut app), ("ЛКМ".to_string(), "[ЛКМ]".to_string()));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(app.world().resource::<Catalog>().pending, None);

    // 2. Sandbox with free_placement=true: E is available -> card & tooltip show E/[E], KeyE picks slot 2.
    {
        let mut p = app.world_mut().resource_mut::<panel::Panel>();
        p.sandbox = true;
        p.free_placement = true;
    }
    app.update();
    assert_eq!(read_slot2_labels(&mut app), ("E".to_string(), "[E]".to_string()));
    let want_free = choices(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
    )[2];
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(app.world().resource::<Catalog>().pending, Some(want_free));
    app.world_mut().resource_mut::<Catalog>().pending = None;

    // 3. Normal match (sandbox=false): E is available -> card & tooltip show E/[E], KeyE picks slot 2.
    {
        let mut p = app.world_mut().resource_mut::<panel::Panel>();
        p.sandbox = false;
        p.free_placement = false;
    }
    app.update();
    assert_eq!(read_slot2_labels(&mut app), ("E".to_string(), "[E]".to_string()));
    let want_match = choices(
        app.world().resource::<Catalog>(),
        &app.world().resource::<Scene>().sim,
    )[2];
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    assert_eq!(app.world().resource::<Catalog>().pending, Some(want_match));
}

#[test]
fn rail_ui_category_keeps_vehicles_structures_and_rail_distinct() {
    let mut cars = 0;
    let mut stations = 0;
    for kind in RangeUnitKind::ALL {
        assert!(in_category(kind, 0));
        assert_eq!(in_category(kind, RAIL_CATEGORY), kind.is_rail());
        assert_eq!(in_category(kind, 1), !kind.is_rail() && !kind.emplacement());
        assert_eq!(in_category(kind, 2), !kind.is_rail() && kind.emplacement());
        if in_category(kind, RAIL_CATEGORY) {
            assert!(!in_category(kind, 3));
            cars += usize::from(kind.rail_car());
            stations += usize::from(kind.rail_structure());
        }
    }
    assert_eq!((cars, stations), (4, 3));
}
