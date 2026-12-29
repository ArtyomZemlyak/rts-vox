use super::*;

fn bed(from: i32, to: i32) -> BandSpan {
    BandSpan {
        y_lo: 80 - to,
        y_hi: 80 - from,
        count: (to - from) as u16,
    }
}

fn stacked() -> Grid {
    let mut grid = Grid::new(5, 40);
    // Material order differs from depth order.
    grid.record(12, 0., 80, [bed(64, 77), bed(31, 45), bed(6, 15)]);
    grid
}

fn center(grid: &Grid) -> View<'_> {
    View {
        grid,
        clear: 60.,
        reveal: 80.,
        peak: Some(12),
        focus: Some(12),
        slice: Slice::All,
        calibrated: true,
    }
}

#[test]
fn depth_cuts_are_relative_to_the_local_surface_and_intersect_real_thickness() {
    let grid = stacked();
    assert_eq!(grid.interval, 30);
    let at = |surface, bed| Slice::LEVELS.map(|s| s.includes(grid.layers(surface, bed)));
    assert_eq!(at(80, bed(24, 30)), [true, false, false]);
    assert_eq!(at(80, bed(30, 60)), [false, true, false]);
    assert_eq!(at(80, bed(60, 79)), [false, false, true]);
    assert_eq!(at(80, bed(24, 66)), [true, true, true]);
    assert_eq!(at(50, bed(30, 60)), [true, false, false]);
    assert_eq!(
        at(80, bed(12, 17)),
        [false; 3],
        "trace below field threshold"
    );
    assert_eq!(Slice::All.step(-1), Slice::Deep);
    assert_eq!(Slice::Deep.step(1), Slice::All);
    assert_eq!(Slice::parse("mid"), Some(Slice::Mid));
    assert!(Slice::parse("4").is_none());
}

#[test]
fn both_plots_share_x_and_skip_clipped_unrevealed_and_missing_samples() {
    let mut grid = stacked();
    grid.record(7, 40., 80, [BandSpan::default(); 3]);
    grid.record(8, 56.6, 80, [BandSpan::default(); 3]);
    let cursor = |x, y| RelativeCursorPosition {
        cursor_over: true,
        normalized: Some(Vec2::new(x, y)),
    };
    let mut view = center(&grid);
    assert_eq!(
        view.pick(Chart::Plan, &cursor(0., -0.2)),
        Some((7, Slice::All))
    );
    view.focus = Some(7);
    for (y, slice) in [(-0.49, Slice::Top), (0., Slice::Mid), (0.49, Slice::Deep)] {
        assert_eq!(view.pick(Chart::Section, &cursor(0.2, y)), Some((8, slice)));
    }
    assert_eq!(view.pick(Chart::Section, &cursor(-0.2, 0.)), None);
    view.reveal = 40.;
    assert_eq!(view.pick(Chart::Section, &cursor(0.2, 0.)), None);
    assert_eq!(view.pick(Chart::Plan, &cursor(0.2, -0.2)), None);
    for x in [0.5, -0.6, f32::NAN] {
        assert_eq!(view.pick(Chart::Plan, &cursor(x, 0.)), None);
    }
    let clipped = RelativeCursorPosition {
        cursor_over: false,
        ..cursor(0., 0.)
    };
    assert_eq!(view.pick(Chart::Plan, &clipped), None);
    assert_eq!(grid.nearest([-320, 0]), None);
    assert_eq!(grid.nearest([32, 0]), Some(13), "T1 probe snaps to T2 grid");
}

#[test]
fn geo_hover_previews_visible_beds_without_moving_the_probe() {
    let mut grid = stacked();
    grid.record(13, 61., 80, grid.column(12).unwrap().bands);
    grid.record(11, 40., 80, [BandSpan::default(); 3]);
    let mut view = center(&grid);
    let preview = |view, x, y| {
        let cursor = RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::new(x, y)),
        };
        guide(view, hover(view, Chart::Section, &cursor)).0
    };
    let deep = preview(view, 0., 0.32);
    assert!(deep.contains("Жила") && deep.contains("6,4–7,7 м"));
    assert!(preview(view, 0., 0.).contains("Энерго"));
    assert!(preview(view, -0.2, 0.).contains("Нет сигнала"));
    assert!(preview(view, 0.2, 0.).contains("Помехи"));
    view.reveal = 40.;
    assert!(preview(view, 0.2, 0.).contains("Нет данных"));
    view.calibrated = false;
    assert!(!preview(view, 0., 0.).chars().any(|c| c.is_ascii_digit()));
    assert_eq!(view.focus, Some(12));
    assert_eq!(view.slice, Slice::All);
}

#[test]
fn ordered_profile_distinguishes_qualitative_weak_and_calibrated_readings() {
    let grid = stacked();
    let mut view = center(&grid);
    let labels = |view| [0, 1, 2].map(|i| readout(view, Label::Bed(i)).0);
    let result = labels(view);
    assert!(result[0].contains("Феррит") && result[0].contains("0,6–1,5 м"));
    assert!(result[1].contains("Энерго") && result[1].contains("3,1–4,5 м"));
    assert!(result[2].contains("Жила") && result[2].contains("6,4–7,7 м"));
    assert_eq!(tab(view, Control::Filter(Slice::Mid)), "3–6 м");
    view.calibrated = false;
    assert_eq!(tab(view, Control::Filter(Slice::Mid)), "Середина");
    assert!(labels(view)
        .iter()
        .all(|s| !s.chars().any(|c| c.is_ascii_digit())));
    let mut weak = stacked();
    weak.record(13, 61., 80, grid.column(12).unwrap().bands);
    let view = View {
        focus: Some(13),
        ..center(&weak)
    };
    assert!(readout(view, Label::Probe).0.contains("помехи"));
    assert!(labels(view)
        .iter()
        .all(|s| !s.chars().any(|c| c.is_ascii_digit())));
}

#[test]
fn short_viewports_keep_both_instruments_clear_of_radar_header_and_drawer() {
    for size in [
        (960., 540.),
        (1280., 720.),
        (1600., 900.),
        (1920., 1080.),
        (3840., 2160.),
    ] {
        let window = Vec2::new(size.0, size.1);
        let viewport = window / panel::hud::scale(window);
        let compact = construction::is_compact_dock(viewport);
        let bottom = if compact { 214. } else { 232. };
        let (position, left, _) = layout(viewport, false, 44.).unwrap();
        let other_rows = if position == PositionType::Absolute {
            let Val::Px(offset) = left else {
                panic!("missing edge")
            };
            assert!(offset >= WIDTH + 8.);
            let inside = 16. + offset;
            assert_eq!(inside + WIDTH, viewport.x - 16.);
            assert!(inside >= viewport.x * 0.5 + 72., "must clear the probe");
            assert!(16. + WIDTH <= viewport.x * 0.5 - 72.);
            0.
        } else {
            // Reserve two launcher rows and the full-height survey/actions.
            275.
        };
        assert!(viewport.y - bottom - HEIGHT - other_rows >= 74.);
    }
    let tiny = Vec2::new(960., 540.);
    assert!(layout(tiny, true, 44.).is_none());
    assert!(layout(tiny, false, 140.).is_none());
    let hd = Vec2::new(1280., 720.);
    for (drawer, height, occupied) in [
        (true, 44., 336.),
        (false, 280., construction::production_hud::panel_width(hd)),
        (true, 280., construction::production_hud::panel_width(hd)),
    ] {
        let (_, Val::Px(offset), _) = layout(hd, drawer, height).unwrap() else {
            panic!("missing edge")
        };
        assert!(offset >= WIDTH + 8.);
        assert!(16. + offset + WIDTH <= hd.x - 16. - occupied - 8.);
    }
}

fn scan_app() -> App {
    scan_app_with(modding::range_economy::RangeEconomy::stock())
}

fn scan_app_with(economy: modding::range_economy::RangeEconomy) -> App {
    use modding::range::RangeBlock;
    let mut layout =
        RangeLayout::from_ron(include_str!("../../../../../../data/fixture-drive.ron")).unwrap();
    layout.size = [640, 256, 640];
    layout.procedural_relief = false;
    layout.ground_level = 80;
    layout.units.clear();
    layout.gun = [64, 80, 64];
    layout.target = [320, 80, 320];
    layout.clear_min = [1, 1];
    layout.clear_max = [639, 639];
    layout.economy = Some(economy);
    layout.blocks = [
        (0, 80, 1),
        (5, 19, MAT_ORE_RICH),
        (32, 46, MAT_ORE_ENERGY),
        (58, 72, MAT_ORE_FERRITE),
    ]
    .map(|(lo, hi, material)| RangeBlock {
        min: [260, lo, 260],
        max: [380, hi, 380],
        material,
    })
    .to_vec();
    let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
    let mut app = panel::hud::tests::app_with_scene(sim, Workshop::new(Some(layout), false));
    app.init_resource::<Assets<Image>>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(theme::Fonts::load(&mut Assets::default()))
        .insert_resource(GeoScanState::with_demo_mode(2, Slice::All));
    app.world_mut().spawn(Camera2d);
    mining_regions::install_panel(&mut app);
    install_probe(&mut app);
    app
}

fn shortcut(app: &mut App, key: KeyCode, handled: bool) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.reset(key);
    keys.press(key);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    assert_eq!(!keys.just_pressed(key), handled, "{key:?}");
    keys.reset(key);
}

fn press_left(app: &mut App) {
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    mouse.reset(MouseButton::Left);
    mouse.press(MouseButton::Left);
    app.update();
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    assert!(!mouse.just_pressed(MouseButton::Left));
    assert!(mouse.pressed(MouseButton::Left), "sampling must support a held pointer");
    mouse.reset(MouseButton::Left);
}

fn dock_button(app: &mut App, prefix: &str) -> Entity {
    let w = app.world_mut();
    w.query::<(&Text, &ChildOf)>().iter(w)
        .find_map(|(t, parent)| t.0.starts_with(prefix).then_some(parent.parent()))
        .unwrap_or_else(|| panic!("missing button {prefix}"))
}

#[test]
fn probe_quarry_without_haul_blocks_stale_clicks_and_g_but_keeps_scan_controls() {
    let economy = modding::range_economy::RangeEconomy::from_ron(
        "(dig_edits_in_flight:256,kinds:[])",
    ).unwrap();
    let mut app = scan_app_with(economy);
    app.update();
    let original = app.world().resource::<GeoScanState>().selected_beacon.unwrap();
    for prefix in ["[G]", "Карьер у ", "Только руда"] {
        let button = dock_button(&mut app, prefix);
        assert_eq!(app.world().get::<Node>(button).unwrap().display, Display::None);
        app.world_mut().entity_mut(button).insert(Interaction::Pressed);
        press_left(&mut app);
        app.world_mut().entity_mut(button).insert(Interaction::None);
        assert!(!app.world().resource::<mining_regions::ToolState>().active_tool);
        assert_eq!(app.world().resource::<GeoScanState>().selected_beacon, Some(original));
    }
    shortcut(&mut app, KeyCode::KeyG, true);
    assert!(app.world().resource::<Scene>().notice.contains("выгрузки"));
    assert!(!app.world().resource::<mining_regions::ToolState>().active_tool);
    shortcut(&mut app, KeyCode::Tab, false);
    shortcut(&mut app, KeyCode::PageDown, true);
    let b = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!(b.scope.slice, Slice::Top);
    let grid = &b.scope.grid;
    let column = grid.column(grid.nearest([0, 0]).unwrap()).unwrap();
    assert!(column.ordered().next().is_some());
    shortcut(&mut app, KeyCode::KeyH, true);
    assert!(app.world().resource::<GeoScanState>().placing_beacon);
}

#[test]
fn probe_reticle_loses_stale_hit_and_deploys_at_the_same_inset() {
    let mut app = scan_app();
    app.update();
    let size = app.world().resource::<Scene>().sim.size();
    let corner = beacon_center(size, [20, 635]);
    assert_eq!(corner, [48, 592]);
    assert_eq!(beacon_center([800, 256, 500], [798, 4]), [752, 48]);
    assert_eq!(beacon_center(size, [500, 320]), [500, 320]);
    {
        let mut geo = app.world_mut().resource_mut::<GeoScanState>();
        geo.placing_beacon = true;
        geo.hover_xz = Some(corner);
    }
    app.update(); // No window or hit ray in this fixture.
    {
        let mut geo = app.world_mut().resource_mut::<GeoScanState>();
        assert!(geo.hover_xz.is_none());
        geo.cancel_placing();
        geo.pending_deploy = Some(corner);
    }
    app.update();
    let b = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!([b.pos[0], b.pos[2]], corner);
}

#[test]
fn probe_t2_requires_time_and_completes_before_expiry_across_one_frame() {
    let mut app = scan_app();
    app.world_mut().resource_mut::<GeoScanState>().demo_mode = 1;
    app.update();
    let button = dock_button(&mut app, "Т2 томограф");
    {
        let mut geo = app.world_mut().resource_mut::<GeoScanState>();
        let b = &mut geo.beacons[0];
        b.age_s = b.lifetime_s - T2_CALIBRATE_S;
        assert!(!b.start_t2_calibration());
        b.age_s = b.lifetime_s - 1.;
    }
    app.update();
    assert_eq!(app.world().get::<Node>(button).unwrap().display, Display::None);
    app.world_mut().entity_mut(button).insert(Interaction::Pressed);
    press_left(&mut app);
    assert!(app.world().resource::<Scene>().notice.contains("новый зонд"));
    let mut geo = app.world_mut().resource_mut::<GeoScanState>();
    let b = &mut geo.beacons[0];
    assert!(!b.is_calibrating());
    let start = b.lifetime_s - T2_CALIBRATE_S - 0.02;
    b.age_s = start;
    assert!(b.start_t2_calibration());
    assert!(!b.start_t2_calibration());
    assert!(!b.advance_time(0.));
    assert_eq!((b.age_s, b.calibrating_s), (start, T2_CALIBRATE_S));
    for _ in 0..25 {
        assert!(!b.advance_time(0.1));
    }
    assert!(!b.advance_time(0.05));
    assert!(b.advance_time(0.1));
    assert!(b.is_calibrated_t2());
    assert_eq!(b.lifetime_s, T1_LIFETIME_S + T2_BONUS_LIFETIME_S);
    assert!(!b.advance_time(0.1));
    assert!(!b.start_t2_calibration());
}

#[test]
fn real_scan_links_card_clicks_cut_filter_and_excavation_without_moving_camera() {
    let mut app = scan_app();
    app.update();
    let scene = app.world().resource::<Scene>();
    let camera = (scene.view, app.world().resource::<Workshop>().zoom);
    let epoch = scene.sim.world.mutation_epoch();
    let probe = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!([probe.pos[0], probe.pos[2]], [320, 320]);
    let grid = &probe.scope.grid;
    let sample = grid.column(grid.nearest([0, 0]).unwrap()).unwrap();
    assert_eq!(
        sample.ordered().map(|(mat, _)| mat).collect::<Vec<_>>(),
        [MAT_ORE_FERRITE, MAT_ORE_ENERGY, MAT_ORE_RICH]
    );
    assert!(grid.column(grid.nearest([-320, 0]).unwrap()).is_none());
    let charts: Vec<_> = app
        .world_mut()
        .query::<(Entity, &Chart, &ImageNode)>()
        .iter(app.world())
        .map(|(e, c, node)| (e, *c, node.image.clone()))
        .collect();
    assert_eq!(charts.len(), 2);
    assert_ne!(charts[0].2, charts[1].2);
    let plan = charts
        .iter()
        .find(|(_, c, _)| matches!(c, Chart::Plan))
        .unwrap();
    let before = app
        .world()
        .resource::<Assets<Image>>()
        .get(&plan.2)
        .unwrap()
        .data
        .clone();
    app.world_mut().entity_mut(plan.0).insert((
        Interaction::Pressed,
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::ZERO),
        },
    ));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::PageDown);
    press_left(&mut app);
    let probe = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!(probe.scope.manual, Some([0, 0]));
    assert!(app.world().resource::<panel::Panel>().blocked);
    assert_eq!(probe.scope.slice, Slice::Top);
    assert!(!app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::PageDown));
    assert_ne!(
        before,
        app.world()
            .resource::<Assets<Image>>()
            .get(&plan.2)
            .unwrap()
            .data
    );
    assert_eq!(app.world().resource::<Assets<Image>>().len(), 2);
    let mesh = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(&probe.field_mesh)
        .unwrap();
    let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        panic!()
    };
    let mut hidden = 0;
    for (kind, rgba) in probe.vertex_meta.iter().zip(colors) {
        if matches!(kind, VertexKind::Stratum { layers,.. } if !Slice::Top.includes(*layers)) {
            assert_eq!(rgba[3], 0.);
            hidden += 1;
        }
    }
    assert!(hidden > 0);
    let button = app
        .world_mut()
        .query::<(Entity, &Control)>()
        .iter(app.world())
        .find(|(_, c)| **c == Control::Filter(Slice::Deep))
        .unwrap()
        .0;
    app.world_mut()
        .entity_mut(button)
        .insert(Interaction::Pressed);
    press_left(&mut app);
    let probe = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!(probe.scope.slice, Slice::Deep);
    let scene = app.world().resource::<Scene>();
    assert_eq!(scene.sim.world.mutation_epoch(), epoch);
    assert_eq!(
        camera,
        (scene.view, app.world().resource::<Workshop>().zoom)
    );
    {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        for y in 1..80 {
            scene.sim.world.queue_dig(320, y, 320);
        }
        scene.sim.world.flush();
    }
    app.update();
    let probe = app.world().resource::<GeoScanState>().selected().unwrap();
    assert!(probe.scope.revision > 0);
    assert_eq!(
        readout(View::new(probe), Label::Bed(0)).0,
        "Пластов не видно"
    );
}

#[test]
fn compact_probe_keeps_real_cuts_and_returns_to_beacon_without_removing_it() {
    fn window(w: u32, h: u32) -> Window {
        Window {
            resolution: bevy::window::WindowResolution::new(w, h).with_scale_factor_override(1.),
            focused: true,
            ..default()
        }
    }
    fn click(app: &mut App, caption: &str) {
        let world = app.world_mut();
        let button = world.query::<(&Text, &ChildOf)>().iter(world)
            .find_map(|(text, parent)| (text.0 == caption).then_some(parent.parent()))
            .unwrap_or_else(|| panic!("missing button {caption}"));
        let mut at = Some(button);
        while let Some(id) = at {
            assert_ne!(world.get::<Node>(id).unwrap().display, Display::None, "{caption}");
            at = world.get::<ChildOf>(id).map(ChildOf::parent);
        }
        world.entity_mut(button).insert(Interaction::Pressed);
        press_left(app);
        app.world_mut().entity_mut(button).insert(Interaction::None);
    }
    fn key(app: &mut App, key: KeyCode) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset(key);
        keys.press(key);
        app.update();
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(key));
    }
    fn placement(app: &mut App) -> (Display, PositionType) {
        let w = app.world_mut();
        let root = w.query_filtered::<&Node, With<Scope>>().single(w).unwrap();
        (root.display, root.position_type)
    }
    let mut app = scan_app();
    let screen = app.world_mut().spawn(window(960, 540)).id();
    let queue = app.world_mut().spawn((
        construction::production_hud::Root,
        ComputedNode { size: Vec2::new(269., 140.), inverse_scale_factor: 1., ..default() },
    )).id();
    app.update();
    assert_eq!(placement(&mut app), (Display::Flex, PositionType::Relative));
    let initial = app.world().resource::<mining_regions::ToolState>().draft_mode;
    shortcut(&mut app, KeyCode::Tab, false);
    assert_eq!(app.world().resource::<mining_regions::ToolState>().draft_mode, initial);
    let id = app.world().resource::<GeoScanState>().selected_beacon.unwrap();
    let world = app.world_mut();
    let plan = world.query::<(Entity, &Chart)>().iter(world)
        .find_map(|(id, chart)| matches!(chart, Chart::Plan).then_some(id)).unwrap();
    world.entity_mut(plan).insert((
        Interaction::Pressed,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    ));
    app.update();
    app.world_mut().entity_mut(plan).insert(Interaction::Hovered);
    key(&mut app, KeyCode::PageDown);
    assert_eq!(app.world().resource::<GeoScanState>().selected().unwrap().scope.slice, Slice::Top);
    click(&mut app, "К маяку · Backspace");
    assert_eq!(placement(&mut app).0, Display::None);
    shortcut(&mut app, KeyCode::Tab, true);
    assert_ne!(app.world().resource::<mining_regions::ToolState>().draft_mode, initial);
    key(&mut app, KeyCode::PageDown);
    assert_eq!(placement(&mut app).0, Display::Flex);
    let probe = app.world().resource::<GeoScanState>().selected().unwrap();
    assert_eq!(probe.scope.manual, Some([0, 0]));
    assert_eq!(probe.scope.slice, Slice::Mid);
    app.world_mut().despawn(queue);
    app.world_mut().resource_mut::<panel::Panel>().drawer = 5;
    app.update();
    key(&mut app, KeyCode::Backspace);
    assert_eq!(placement(&mut app).0, Display::None);
    click(&mut app, "Разрез · PgDn");
    assert_eq!(placement(&mut app).0, Display::Flex);
    key(&mut app, KeyCode::PageUp);
    assert_eq!(app.world().resource::<GeoScanState>().selected().unwrap().scope.slice, Slice::Top);
    click(&mut app, "Закрыть ×");
    let geo = app.world().resource::<GeoScanState>();
    assert!(geo.selected_beacon.is_none() && geo.beacons.len() == 1);
    app.world_mut().resource_mut::<GeoScanState>().selected_beacon = Some(id);
    for (w, h, position) in [(1280, 720, PositionType::Absolute), (1920, 1080, PositionType::Relative)] {
        app.world_mut().entity_mut(screen).insert(window(w, h));
        app.update();
        assert_eq!(placement(&mut app), (Display::Flex, position));
        assert!(app.world().resource::<mining_regions::ToolState>().compact_beacon.is_none());
    }
    assert_eq!(app.world().resource::<Assets<Image>>().len(), 2);
    click(&mut app, "×");
    let geo = app.world().resource::<GeoScanState>();
    assert!(geo.selected_beacon.is_none() && geo.beacons.len() == 1);
    app.world_mut().resource_mut::<GeoScanState>().selected_beacon = Some(id);
    app.update();
    click(&mut app, "Снять маяк");
    assert!(app.world().resource::<GeoScanState>().beacons.is_empty());

    for key in [KeyCode::KeyG, KeyCode::KeyH] {
        shortcut(&mut app, key, true);
        click(&mut app, "×");
        assert!(!app.world().resource::<mining_regions::ToolState>().active_tool);
        assert!(!app.world().resource::<GeoScanState>().placing_beacon);
    }
}

#[test]
fn covered_scan_does_not_arm_tools_or_edit_the_selected_beacon() {
    use mining_regions::ToolState;
    let mut app = scan_app();
    app.init_resource::<knobs::Overrides>().init_resource::<pilot::Pilot>();
    app.update();
    let mode = app.world().resource::<ToolState>().draft_mode;
    let id = app.world().resource::<GeoScanState>().selected_beacon.unwrap();
    let world = app.world_mut();
    let (root, parent) = world.query_filtered::<(Entity, &ChildOf), With<Scope>>()
        .single(world).map(|(id, parent)| (id, parent.parent())).unwrap();
    let filter = world.query::<(Entity, &Control)>().iter(world)
        .find_map(|(id, action)| (*action == Control::Filter(Slice::Deep)).then_some(id)).unwrap();

    for cover in 0..3 {
        let w = app.world_mut();
        w.resource_mut::<knobs::Overrides>().open = cover == 0;
        w.resource_mut::<pilot::Pilot>().actor = (cover == 1).then_some(0);
        w.resource_mut::<Workshop>().editing = cover == 2;
        // A UI interaction from the preceding, still visible frame.
        w.entity_mut(filter).insert(Interaction::Pressed);
        shortcut(&mut app, KeyCode::Tab, false);
        app.world_mut().entity_mut(filter).insert(Interaction::None);
        for key in [KeyCode::KeyG, KeyCode::KeyH, KeyCode::PageDown, KeyCode::Backspace] {
            shortcut(&mut app, key, false);
        }
        let w = app.world();
        for e in [root, parent] {
            assert_eq!(w.get::<Node>(e).unwrap().display, Display::None);
        }
        let geo = w.resource::<GeoScanState>();
        assert!(!geo.placing_beacon);
        assert_eq!(geo.selected_beacon, Some(id));
        assert_eq!(geo.selected().unwrap().scope.slice, Slice::All);
        assert!(!w.resource::<ToolState>().active_tool);
        assert_eq!(w.resource::<ToolState>().draft_mode, mode);
    }
    app.world_mut().resource_mut::<Workshop>().editing = false;
    app.update();
    for e in [root, parent] {
        assert_eq!(app.world().get::<Node>(e).unwrap().display, Display::Flex);
    }
    for modifier in [KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::AltLeft, KeyCode::AltRight] {
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(modifier);
        for key in [KeyCode::Tab, KeyCode::KeyG, KeyCode::KeyH, KeyCode::PageDown] {
            shortcut(&mut app, key, false);
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset(modifier);
    }
    assert_eq!(app.world().resource::<ToolState>().draft_mode, mode);
    shortcut(&mut app, KeyCode::Tab, true);
    assert_ne!(app.world().resource::<ToolState>().draft_mode, mode);
    shortcut(&mut app, KeyCode::KeyH, true);
    shortcut(&mut app, KeyCode::Tab, false);
    assert!(app.world().resource::<GeoScanState>().placing_beacon);
    shortcut(&mut app, KeyCode::Escape, true);
    assert!(!app.world().resource::<GeoScanState>().placing_beacon);
    shortcut(&mut app, KeyCode::KeyG, true);
    shortcut(&mut app, KeyCode::Tab, true);
    assert_eq!(app.world().resource::<ToolState>().draft_mode, mode);
    shortcut(&mut app, KeyCode::Escape, true);
    assert!(!app.world().resource::<ToolState>().active_tool);
}

#[test]
fn pending_construction_keeps_its_keyboard_context_with_a_selected_beacon() {
    let mut app = scan_app();
    app.init_resource::<construction::Catalog>()
        .insert_resource(laboratory::Laboratory::new(false))
        .init_resource::<pilot::Pilot>()
        .add_systems(Update, construction::input.after(panel::actions));
    app.world_mut().resource_mut::<panel::Panel>().sandbox = true;
    app.update();
    let mode = app.world().resource::<mining_regions::ToolState>().draft_mode;
    let action = app.world_mut().spawn((construction::Action::Choose(0), Interaction::Pressed)).id();
    shortcut(&mut app, KeyCode::Tab, false);
    app.world_mut().despawn(action);
    assert!(app.world().resource::<construction::Catalog>().placing());
    for key in [KeyCode::Tab, KeyCode::KeyG, KeyCode::KeyH, KeyCode::PageDown] {
        shortcut(&mut app, key, false);
    }
    let world = app.world();
    assert_eq!(world.resource::<mining_regions::ToolState>().draft_mode, mode);
    assert_eq!(world.resource::<GeoScanState>().selected().unwrap().scope.slice, Slice::All);
    assert!(world.resource::<construction::Catalog>().placing());
}

#[test]
fn depth_scale_respects_calibration_and_empty_cuts() {
    let grid = stacked();
    let mut view = center(&grid);
    let ticks = |v| [0, 1, 2, 3].map(|i| readout(v, Label::Tick(i)).0);
    assert_eq!(ticks(view), ["0 м", "3 м", "6 м", "9 м"]);
    view.calibrated = false;
    assert_eq!(ticks(view), ["Верх", "", "", "Низ"]);
    view.slice = Slice::Deep;
    assert!(readout(view, Label::Probe).0.contains("руда в срезе"));
    let mut shallow = Grid::new(5, 40);
    shallow.record(
        12,
        0.,
        80,
        [bed(0, 9), BandSpan::default(), BandSpan::default()],
    );
    let mut other = center(&shallow);
    other.slice = Slice::Deep;
    assert!(readout(other, Label::Probe).0.contains("нет сигнала"));
    other.clear = -1.;
    assert!(readout(other, Label::Probe).0.contains("помехи"));
}
