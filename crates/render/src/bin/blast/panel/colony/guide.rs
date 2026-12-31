//! The target belongs to this exact selection and generation. All client
//! surfaces share the move reticle, including its Escape handling.
use super::*;
use sim_core::blast::battle::{Order, Phase};

pub(crate) fn selected(scene: &Scene, edit: &Workshop) -> Option<usize> {
    let id = edit.controlled?;
    (!edit.editing
        && edit.pending.is_none()
        && scene.sim.local_colony_base(id)
        && !scene.sim.local_colony_root_lost()
        && matches!(scene.sim.battle.phase, Phase::Setup | Phase::Fighting)
        && edit.battle_selected_ids(&scene.sim).as_slice() == [id])
    .then_some(id)
}

/// Both the keyboard and the fixed command strip use precisely this context.
/// An empty selection can direct growth only while the colony owns the dock.
pub(crate) fn command_base(
    scene: &Scene,
    edit: &Workshop,
    panel: &Panel,
    mining: Option<&mining_regions::ToolState>,
    geo: Option<&geo_scan::GeoScanState>,
    catalog: Option<&construction::Catalog>,
    planning: bool,
) -> Option<usize> {
    if planning || catalog.is_some_and(|c| c.placing() || c.rail_tab()) {
        return None;
    }
    if let Some(id) = selected(scene, edit) {
        return Some(id);
    }
    let sim = &scene.sim;
    if dock::idle(
            sim.layout.as_ref(),
            sim.battle.phase,
            Some(panel),
            edit,
            mining,
            geo,
        ) != dock::Idle::Colony
        || sim.local_colony_root_lost()
    {
        return None;
    }
    (0..sim.units.len()).find(|&id| sim.local_colony_base(id))
}

pub(crate) fn combat_only(action: Action) -> bool {
    matches!(action, Action::Patrol | Action::Fire | Action::AutoAttack)
}

pub(crate) fn toggle(panel: &mut Panel, scene: &mut Scene, edit: &mut Workshop, id: usize) {
    let armed = panel.ground_move && panel.colony_aim == Some((scene.generation, id));
    panel.clear_ground_modes();
    edit.clear_rmb_drag();
    panel.electric_support_target = false;
    if armed {
        scene.notice = "Выбор направления отменён".into();
    } else {
        panel.colony_aim = Some((scene.generation, id));
        panel.ground_move = true;
        scene.notice = if scene.sim.battle.autonomous {
            "ЛКМ/ПКМ на поле или радаре · Esc отменить. Метка передаст вам войска".into()
        } else {
            "Рост боковых ветвей · ЛКМ или ПКМ на поле или радаре · Esc отменить".into()
        };
    }
}

pub(crate) fn clear(panel: &mut Panel, scene: &mut Scene, id: usize) {
    panel.clear_ground_modes();
    if scene.sim.local_colony_marker(id).is_none() {
        scene.notice = "Грибница ищет руду сама · M направить рост".into();
        return;
    }
    if scene.sim.battle_order(id, Order::Hold, None) {
        scene.notice = "Метка снята. Грибница продолжает поиск".into();
    }
}

pub(crate) const SECTORS: usize = 8;
pub(crate) const ORE: usize = 16;
pub(crate) const DOTS: usize = SECTORS + ORE + 1;

#[derive(Default)]
pub(crate) struct Survey {
    frame: Option<(u64, u32)>,
    pub dots: [Option<[i32; 2]>; DOTS],
}

fn sector([dx, dz]: [i32; 2]) -> usize {
    let (x, z) = (dx.unsigned_abs(), dz.unsigned_abs());
    if x > 2 * z {
        usize::from(dx < 0) * 4
    } else if z > 2 * x {
        2 + usize::from(dz < 0) * 4
    } else {
        match (dx >= 0, dz >= 0) {
            (true, true) => 1,
            (false, true) => 3,
            (false, false) => 5,
            (true, false) => 7,
        }
    }
}

impl Survey {
    pub(crate) fn active(&self) -> bool {
        self.frame.is_some()
    }
    // The same published list as the ore camera. Never read map blocks,
    // the prospecting index or even the material at a marker coordinate.
    fn sample(&mut self, view: &ColonyView, generation: u64) {
        if self.frame == Some((generation, view.tick)) {
            return;
        }
        self.frame = Some((generation, view.tick));
        self.dots.fill(None);
        let [rx, _, rz] = view.root;
        let mut reach = [0u64; SECTORS];
        for n in view
            .nodes
            .iter()
            .filter(|n| n.live && n.connected && n.front)
        {
            let [x, _, z] = n.at;
            let i = sector([x - rx, z - rz]);
            let dist = u64::from(x.abs_diff(rx)).pow(2) + u64::from(z.abs_diff(rz)).pow(2);
            if dist > reach[i] {
                reach[i] = dist;
                self.dots[i] = Some([x, z]);
            }
        }
        let mut used = 0;
        for &([x, _, z], _) in &view.sources {
            if used == ORE {
                break;
            }
            // Collapse adjacent faces of the same exposed seam on the radar.
            if self.dots[SECTORS..SECTORS + used]
                .iter()
                .flatten()
                .any(|&[u, v]| x.abs_diff(u).max(z.abs_diff(v)) < 24)
            {
                continue;
            }
            self.dots[SECTORS + used] = Some([x, z]);
            used += 1;
        }
    }

    pub(crate) fn publish(&mut self, scene: &Scene) {
        let sim = &scene.sim;
        let owned = sim.layout.as_ref().is_some_and(|l| {
            l.battle
                && l.colony.is_some_and(|s| s.allied && !s.surveyed)
                && l.frontier.is_none_or(frontier::own_colony)
        });
        let Some(view) = sim
            .colony_view()
            .filter(|v| owned && v.nodes.first().is_some_and(|r| r.live))
        else {
            if self.frame.is_some() {
                *self = Self::default();
            }
            return;
        };
        self.sample(view, scene.generation);
        // Orders can change while paused.
        self.dots[DOTS - 1] = (0..sim.units.len()).find_map(|i| sim.local_colony_marker(i));
    }
}

pub(super) fn minerals(view: &ColonyView) -> String {
    use modding::range::strata::{MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH};
    let mut kinds = Vec::new();
    for (mat, name) in [
        (MAT_ORE_FERRITE, "Феррит"),
        (MAT_ORE_RICH, "Жила"),
        (MAT_ORE_ENERGY, "Энерго"),
    ] {
        if view.sources.iter().any(|&(_, m)| mat == m) {
            kinds.push(name);
        }
    }
    if kinds.is_empty() {
        "Поиск руды".into()
    } else {
        kinds.join(" · ")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::{RangeBlock, RangeUnitDef};
    use modding::range_colony::{Attack, Seed};
    use modding::range_frontier::{Contest, Faction};

    fn game(own: bool) -> App {
        match_game(own, false)
    }

    fn match_game(own: bool, autonomous: bool) -> App {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../../data/fixture-drive.ron"))
                .unwrap();
        layout.ground_level = 16;
        layout.blocks = vec![
            RangeBlock {
                min: [0; 3],
                max: [768, 128, 768],
                material: 0,
            },
            RangeBlock {
                min: [0; 3],
                max: [768, 16, 768],
                material: 1,
            },
            RangeBlock {
                min: [450, 15, 384],
                max: [451, 16, 385],
                material: 17,
            },
        ];
        let unit = |kind, allied, at| RangeUnitDef {
            kind,
            allied,
            at,
            weapon: None,
        };
        layout.units = vec![
            unit(RangeUnitKind::Base, true, [172, 16, 384]),
            unit(RangeUnitKind::Commander, false, [602, 16, 224]),
            unit(RangeUnitKind::Base, false, [602, 16, 548]),
            unit(RangeUnitKind::Tank, true, [280, 16, 598]),
        ];
        layout.colony = Some(Seed {
            root: [320, 16, 384],
            reach: 192,
            allied: true,
            surveyed: false,
            max_nodes: 512,
            search_budget: 128,
            growth_budget: 18,
            packet_limit: 8,
            hops_per_tick: 4,
            reinforcement: 8,
            decay: 1,
            attack: Attack::Off,
            step_ticks: 3,
            seize_ticks: 36,
            growth: None,
        });
        let rules = Contest {
            player: if own {
                Faction::Mycelium
            } else {
                Faction::Cybers
            },
            rival: if own {
                Faction::Cybers
            } else {
                Faction::Mycelium
            },
            ..Contest::stock()
        };
        let map = rules.deploy(layout).unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), map.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        if autonomous {
            assert!(sim.set_ai_vs_ai(true));
        }
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(map), false);
        edit.editing = false;
        if own {
            edit.select_battle_unit(&sim, 0, false);
        }
        let mut app = hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_systems(Update, minimap::input.after(super::super::super::actions));
        app.world_mut().resource_mut::<Panel>().sandbox = false;
        app
    }

    fn key(app: &mut App, key: KeyCode) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(key);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset(key);
    }
    fn aim(app: &App) -> Option<[i32; 2]> {
        app.world().resource::<Scene>().sim.local_colony_marker(0)
    }

    #[test]
    fn colony_guidance_header_reports_the_actual_takeover_and_never_lists_a_lone_base() {
        let mut app = match_game(true, true);
        app.add_systems(PostUpdate, hud::refresh);
        let chip = app.world_mut().spawn((hud::HudText(0), Text::new(""))).id();
        key(&mut app, KeyCode::KeyM);
        assert!(app.world().resource::<Scene>().notice.contains("передаст вам войска"));
        assert_eq!(app.world().get::<Text>(chip).unwrap().0, "ИИ × ИИ");
        key(&mut app, KeyCode::Escape);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert!(scene.sim.battle.autonomous);
            assert!(!scene.sim.battle_order(0, Order::Rally([767, 767]), None));
            assert!(scene.sim.battle.autonomous);
            assert!(scene.sim.battle_order(0, Order::Rally([432, 384]), None));
            assert!(!scene.sim.battle.autonomous);
            assert_eq!(dock::army(&scene.sim, scene.sim.colony_view().unwrap()), Some(3));
            scene.sim.units[3].status.alive = false;
            assert_eq!(dock::army(&scene.sim, scene.sim.colony_view().unwrap()), None);
        }
        app.update();
        assert_eq!(app.world().get::<Text>(chip).unwrap().0, "ВЫ × ИИ");
    }

    #[test]
    fn colony_guidance_dock_starts_without_camera_or_hidden_selection() {
        let mut app = game(true);
        app.init_resource::<UiScale>()
            .add_systems(PostUpdate, dock::refresh);
        let world = app.world_mut();
        let mut edit = world.resource_mut::<Workshop>();
        edit.controlled = None;
        edit.selected = None;
        edit.selected_units.clear();
        let before = (edit.pan, edit.zoom, edit.colony_recall);
        world.spawn((dock::Dock, Node::default()));
        let button = world
            .spawn((
                dock::Key::Guide,
                Interaction::None,
                Node::default(),
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::NONE),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Node>(button).unwrap().display,
            Display::Flex
        );
        *app.world_mut().get_mut::<Interaction>(button).unwrap() = Interaction::Pressed;
        app.update();
        let edit = app.world().resource::<Workshop>();
        assert_eq!(edit.controlled, Some(0));
        assert_eq!((edit.pan, edit.zoom, edit.colony_recall), before);
        assert!(app.world().resource::<Panel>().colony_aim.is_some());
        assert_eq!(aim(&app), None);
    }

    #[test]
    fn colony_guidance_radar_arms_once_keeps_camera_and_stop_releases_it() {
        let mut app = game(true);
        key(&mut app, KeyCode::KeyM);
        assert!(app.world().resource::<Panel>().ground_move);
        let old = app.world().resource::<Workshop>().pan;
        let map = app
            .world_mut()
            .spawn((
                minimap::MiniMap::default(),
                Interaction::Pressed,
                bevy::ui::RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::new(0.0625, 0.)),
                },
            ))
            .id();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert_eq!(aim(&app), Some([432, 384]));
        assert!(!app.world().resource::<Panel>().ground_move);
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
        app.update();
        assert_eq!(app.world().resource::<Workshop>().pan, old);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset(MouseButton::Left);
        *app.world_mut().get_mut::<Interaction>(map).unwrap() = Interaction::Hovered;
        key(&mut app, KeyCode::KeyM);
        key(&mut app, KeyCode::Escape);
        assert_eq!(aim(&app), Some([432, 384]));
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
        key(&mut app, KeyCode::KeyM);
        app.world_mut()
            .get_mut::<bevy::ui::RelativeCursorPosition>(map)
            .unwrap()
            .normalized = Some(Vec2::ZERO);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert_eq!(aim(&app), Some([384, 384]));
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
        key(&mut app, KeyCode::KeyM);
        key(&mut app, KeyCode::KeyS);
        assert_eq!(aim(&app), None);
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
    }

    #[test]
    fn colony_guidance_empty_selection_starts_and_stops_without_panning() {
        let mut app = game(true);
        let mut edit = app.world_mut().resource_mut::<Workshop>();
        edit.controlled = None;
        edit.selected = None;
        edit.selected_units.clear();
        let before = (edit.pan, edit.zoom, edit.colony_recall);
        key(&mut app, KeyCode::KeyM);
        let edit = app.world().resource::<Workshop>();
        assert_eq!(edit.controlled, Some(0));
        assert_eq!((edit.pan, edit.zoom, edit.colony_recall), before);
        assert!(app.world().resource::<Panel>().colony_aim.is_some());
        key(&mut app, KeyCode::Escape);
        assert_eq!(aim(&app), None);
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
    }

    #[test]
    fn colony_guidance_combat_keys_cannot_erase_growth() {
        let mut app = game(true);
        let point = [430, 384];
        assert!(app.world_mut().resource_mut::<Scene>().sim.battle_order(
            0,
            Order::Rally(point),
            None
        ));
        for k in [
            KeyCode::KeyD,
            KeyCode::KeyA,
            KeyCode::KeyF,
            KeyCode::KeyT,
            KeyCode::KeyP,
        ] {
            key(&mut app, k);
            assert_eq!(aim(&app), Some(point));
            let panel = app.world().resource::<Panel>();
            assert!(!panel.ground_fire && !panel.ground_patrol);
        }
        let mut edit = app.world_mut().resource_mut::<Workshop>();
        edit.controlled = None;
        edit.selected = None;
        edit.selected_units.clear();
        key(&mut app, KeyCode::KeyS);
        assert_eq!(aim(&app), None);
        assert!(app.world().resource::<Workshop>().controlled.is_none());
    }

    #[test]
    fn colony_guidance_command_strip_preserves_machine_and_group_commands() {
        let mut app = game(true);
        app.add_systems(PostUpdate, hud::refresh);
        let mut button = |action| {
            app.world_mut()
                .spawn((action, hud::FixedCommand, Node::default()))
                .id()
        };
        let growth = [Action::MoveOrder, Action::Stop, Action::Drawer(5)].map(&mut button);
        let combat = [Action::Fire, Action::Patrol, Action::AutoAttack].map(&mut button);
        for ids in [vec![0], vec![], vec![0, 3], vec![3], vec![0]] {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.controlled = ids.first().copied();
            edit.selected_units = ids.clone();
            app.update();
            let visible = |e| app.world().get::<Node>(e).unwrap().display != Display::None;
            assert!(growth.iter().all(|&e| visible(e)));
            for e in combat {
                assert_eq!(visible(e), ids.contains(&3), "selection {ids:?}");
            }
        }
    }

    #[test]
    fn colony_guidance_empty_selection_yields_to_terrain_and_other_seats() {
        for own in [true, false] {
            let mut app = game(own);
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.controlled = None;
            edit.selected = None;
            edit.selected_units.clear();
            let scene = app.world().resource::<Scene>();
            let edit = app.world().resource::<Workshop>();
            let panel = app.world().resource::<Panel>();
            let current =
                |geo, planning| command_base(scene, edit, panel, None, geo, None, planning);
            assert_eq!(current(None, false), own.then_some(0));
            assert_eq!(current(None, true), None);
            let mut scan = geo_scan::GeoScanState::default();
            scan.placing_beacon = true;
            assert_eq!(current(Some(&scan), false), None);
        }
    }

    #[test]
    fn colony_guidance_mixed_selection_and_generation_invalidate_the_cursor() {
        let mut app = game(true);
        key(&mut app, KeyCode::KeyM);
        assert!(app.world().resource::<Panel>().colony_aim.is_some());
        app.world_mut().resource_mut::<Workshop>().selected_units = vec![0, 3];
        app.update();
        assert!(!app.world().resource::<Panel>().ground_move);
        assert_eq!(aim(&app), None);
        app.world_mut().resource_mut::<Workshop>().selected_units = vec![0];
        key(&mut app, KeyCode::KeyM);
        assert!(app.world().resource::<Panel>().colony_aim.is_some());
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.update();
        assert!(!app.world().resource::<Panel>().ground_move);
        assert!(app.world().resource::<Panel>().colony_aim.is_none());
    }

    #[test]
    fn colony_guidance_survey_only_uses_observed_faces_and_live_fronts() {
        let app = game(true);
        let scene = app.world().resource::<Scene>();
        let mut read = Survey::default();
        read.publish(scene);
        assert!(read.active());
        assert!(read.dots[SECTORS..].iter().all(Option::is_none));
        let mut sample = scene.sim.colony_view().unwrap().clone();
        assert_eq!(minerals(&sample), "Поиск руды");
        let mut node = sample.nodes[0].clone();
        node.front = true;
        node.at = [326, 16, 384];
        sample.nodes.push(node.clone());
        node.at = [344, 16, 384];
        sample.nodes.push(node.clone());
        node.connected = false;
        node.at = [477, 16, 384];
        sample.nodes.push(node);
        sample
            .sources
            .push(([450, 15, 384], modding::range::strata::MAT_ORE_FERRITE));
        sample.tick += 1;
        read.sample(&sample, scene.generation);
        assert_eq!(read.dots[0], Some([344, 384]));
        assert_eq!(read.dots[SECTORS], Some([450, 384]));
        assert_eq!(minerals(&sample), "Феррит");
        let other = game(false);
        read.publish(other.world().resource::<Scene>());
        assert!(!read.active() && read.dots.iter().all(Option::is_none));
    }
}
