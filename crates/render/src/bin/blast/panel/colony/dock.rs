//! The colony has no build queue or player-set attack policy. Its shortcuts
//! recall actual landmarks and hand control to the ordinary unit inspector.
use super::*;
use modding::range_colony::Attack;

pub(crate) fn owned(layout: Option<&RangeLayout>, panel: &Panel, edit: &Workshop) -> bool {
    !panel.sandbox
        && !panel.free_placement
        && !edit.editing
        && edit.pending.is_none()
        && layout.is_some_and(|l| {
            l.battle
                && l.colony.is_some_and(|s| s.allied)
                && l.frontier.is_none_or(frontier::own_colony)
        })
}

/// The catalogue being hidden does not mean its strip is free. Resolve
/// passive content from this frame's input, before either island is drawn.
/// Explicit rail planning and selection sheets have their own paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Idle {
    Colony,
    Track,
    None,
}

pub(crate) fn idle(
    layout: Option<&RangeLayout>,
    phase: sim_core::blast::battle::Phase,
    panel: Option<&Panel>,
    edit: &Workshop,
    mining: Option<&mining_regions::ToolState>,
    geo: Option<&geo_scan::GeoScanState>,
) -> Idle {
    if phase != sim_core::blast::battle::Phase::Fighting
        || !layout.is_some_and(|l| l.battle && l.expedition.is_none())
        || edit.pending.is_some()
        || edit.editing
        || edit.controlled.is_some()
        || !edit.selected_units.is_empty()
        || panel.is_some_and(|p| p.drawer != 0)
        || rail::ground_order(panel)
        || rail::placing_mining_tool(mining, geo)
        || mining.is_some_and(|m| m.selected_region.is_some())
        || geo.is_some_and(|g| g.demo_active() || g.selected_beacon.is_some())
    {
        return Idle::None;
    }
    if panel.is_some_and(|p| owned(layout, p, edit)) {
        Idle::Colony
    } else if panel.is_some_and(|p| p.mission.is_some()) {
        Idle::None
    } else {
        Idle::Track
    }
}

#[derive(Component)]
pub struct Dock;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Root,
    Branch,
    Contact,
    Ore,
    Cargo,
    Army,
    Guide,
}

const KEYS: [(Key, &str); 6] = [
    (Key::Root, "Корень"),
    (Key::Branch, "Ветвь"),
    (Key::Contact, "Контакт"),
    (Key::Ore, "Руда"),
    (Key::Cargo, "Груз"),
    (Key::Army, "Войска"),
];

#[derive(Component)]
pub enum Label {
    Mode,
    Hint(Key),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Recall(usize),
    Pan([i32; 3]),
    Branch,
    Unit(usize),
    Guide(usize),
    Missing,
}

fn mode(attack: Attack) -> &'static str {
    match attack {
        Attack::Off => "Автоматически  ·  рост и сбор руды",
        Attack::Bind => "Автоматически  ·  сбор и оплетание",
        Attack::Bore => "Автоматически  ·  сбор и бурение",
        Attack::Seize => "Автоматически  ·  сбор и захват",
        Attack::Mixed => "Автоматически  ·  сбор и атаки",
    }
}

fn selectable(sim: &BlastRange, id: usize) -> bool {
    sim.units.get(id).is_some_and(|u| u.status.alive)
        && sim.allied(id)
        && !sim.unit_under_construction(id)
}

/// Receipts expire. Once they do, the ordinary allied roster remains authoritative.
pub(super) fn army(sim: &BlastRange, view: &ColonyView) -> Option<usize> {
    let available = |id| selectable(sim, id) && sim.units[id].kind != RangeUnitKind::Base;
    view.attacks
        .iter()
        .rev()
        .find(|c| c.captured && available(c.unit))
        .map(|c| c.unit)
        .or_else(|| {
            // A Base carries the growth order. Selecting it as "troops"
            // would make the next right-click redirect a branch instead.
            sim.units.iter().enumerate()
                .filter(|(id, u)| available(*id) && (!u.kind.emplacement() || u.status.weapon))
                .min_by_key(|(_, u)| (!u.status.weapon, u.kind.emplacement()))
                .map(|(id, _)| id)
        })
}

struct Links {
    attack: Attack,
    seized: bool,
    root_lost: bool,
    targets: [(Target, &'static str); 7],
}

impl Links {
    fn read(sim: &BlastRange, view: &ColonyView, attack: Attack, cameras: bool) -> Self {
        use Target::*;
        // The objective Base can survive loss of the transport root. Keep
        // camera landmarks and troop selection, but never promise new growth.
        let root_lost = sim.local_colony_root_lost()
            || view.nodes.first().is_some_and(|root| !root.live);
        let search = if root_lost { "Нет" } else { "Поиск" };
        let branch = view
            .nodes
            .iter()
            .any(|n| n.live && n.connected && n.parent.is_some());
        let contact = view
            .attacks
            .iter()
            .rev()
            .find_map(|a| a.surface.first().or_else(|| a.bore.first()));
        let targets = [
            if cameras {
                (Recall(0), "Alt+1")
            } else {
                (Pan(view.root), "Обзор")
            },
            if root_lost {
                (Missing, "Нет")
            } else if !branch {
                (Missing, "Рост")
            } else if cameras && attack == Attack::Off {
                (Recall(1), "Alt+2")
            } else {
                (Branch, "Найти")
            },
            if cameras {
                (Recall(1), "Alt+2")
            } else {
                contact.map_or((Missing, search), |p| (Pan(*p), "Найти"))
            },
            match view.sources.first() {
                None => (Missing, search),
                Some(_) if cameras => (Recall(2), "Alt+3"),
                Some((p, _)) => (Pan(*p), "Найти"),
            },
            view.cargo
                .first()
                .map_or((Missing, "Пусто"), |(p, _, _)| (Pan(*p), "В пути")),
            army(sim, view).map_or((Missing, "Нет"), |id| (Unit(id), "Выбрать")),
            if root_lost {
                (Missing, "")
            } else {
                (0..sim.units.len()).find(|&id|sim.local_colony_base(id))
                    .map_or((Missing,""), |id| (Guide(id), ""))
            },
        ];
        let seized = matches!(targets[Key::Army as usize].0, Unit(id)
            if view.attacks.iter().any(|c| c.captured && c.unit == id));
        Self { attack, seized, root_lost, targets }
    }

    fn status(&self, width: f32) -> (&'static str, Color) {
        if self.root_lost {
            let text = if matches!(self.get(Key::Army).0, Target::Unit(_)) {
                "Корень погиб · выберите «Войска»"
            } else {
                "Корень погиб · рост и сбор остановлены"
            };
            return (text, theme::DANGER_TEXT);
        }
        if self.seized {
            let text = if width < 540. { "Захват · «Войска»" } else { "Машина ваша · нажмите «Войска»" };
            return (text, theme::CYAN);
        }
        if self.get(Key::Guide).0 != Target::Missing && width < 540. {
            return ("Боковые ветви", theme::INSTRUMENT);
        }
        (mode(self.attack), theme::INSTRUMENT)
    }

    fn get(&self, key: Key) -> (Target, &'static str) {
        self.targets[key as usize]
    }
}

fn activate(target: Target, scene: &mut Scene, edit: &mut Workshop) {
    let aim = match target {
        Target::Recall(index) => {
            colony_camera::select(edit, index);
            scene.view = 1;
            return;
        }
        Target::Unit(id) if selectable(&scene.sim, id) => {
            edit.select_battle_unit(&scene.sim, id, false);
            let p = scene.sim.units[id].motion.pos;
            Vec2::new(p[0].to_f64_lossy() as f32, p[2].to_f64_lossy() as f32)
        }
        Target::Pan(p) => Vec2::new(p[0] as f32, p[2] as f32),
        Target::Branch => {
            let Some(view) = scene.sim.colony_view() else {
                return;
            };
            let p = colony_camera::branching(view, &mut Vec::new()).focus;
            Vec2::new(p[0] as f32, p[2] as f32)
        }
        _ => return,
    };
    edit.pan_to_world(
        scene.generation,
        &mut scene.view,
        aim,
        scene.sim.gun.at,
        scene.sim.size(),
    );
}

const HEIGHT: f32 = 92.;
const PAD: f32 = 8.;
const GAP: f32 = 4.;
const BUTTON_HEIGHT: f32 = 48.;

fn bounds(viewport: Vec2) -> (f32, f32, f32) {
    let space = construction::catalogue_width(viewport);
    let width = space.min(672.);
    let left = construction::catalogue_left(viewport) + (space - width) * 0.5;
    (left, width, construction::catalogue_bottom(viewport))
}

fn guide_title(marked: bool, width: f32) -> &'static str {
    match (marked, width < 540.) {
        (true, true) => "M  Перенести метку",
        (false, true) => "M  Сектор роста",
        (true, false) => "M  Рост · перенести метку",
        (false, false) => "M  Рост · задать сектор",
    }
}

fn label(p: &mut ChildSpawnerCommands, f: &TextFont, field: Label) {
    let guide = matches!(&field, Label::Hint(Key::Guide));
    p.spawn((
        field,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(if guide { 14. } else { 12. }),
            ..f.clone()
        },
        TextColor(theme::INSTRUMENT),
        TextLayout::no_wrap(),
        Pickable::IGNORE,
    ));
}

pub(super) fn build(commands: &mut Commands, camera: Entity, f: &TextFont) {
    commands
        .spawn((
            Dock,
            HitIsland,
            bevy::ui::RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            ZIndex(10),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                height: px(HEIGHT),
                padding: UiRect::horizontal(px(PAD)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS.with_alpha(0.88)),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 6., theme::CYAN.with_alpha(0.52));
            p.spawn(horizontal(HEIGHT - BUTTON_HEIGHT - PAD))
                .with_children(|p| {
                    line(p, f, 16., theme::CYAN, "ГРИБНИЦА", None);
                    label(p, f, Label::Mode);
                    p.spawn((
                        Button,
                        Key::Guide,
                        Node {
                            display: Display::None,
                            align_items: AlignItems::Center,
                            height: px(29.),
                            padding: UiRect::horizontal(px(6.)),
                            border: UiRect::bottom(px(2.)),
                            ..default()
                        },
                        BackgroundColor(theme::BUTTON),
                        BorderColor::all(theme::FRAME),
                    )).with_children(|p| label(p,f,Label::Hint(Key::Guide)));
                });
            p.spawn(Node {
                column_gap: px(GAP),
                ..horizontal(BUTTON_HEIGHT)
            })
            .with_children(|p| {
                for (key, title) in KEYS {
                    p.spawn((
                        Button,
                        key,
                        Node {
                            flex_grow: 1.,
                            flex_basis: px(0),
                            min_width: px(0),
                            height: px(BUTTON_HEIGHT),
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border: UiRect::bottom(px(2)),
                            ..default()
                        },
                        BackgroundColor(theme::BUTTON),
                        BorderColor::all(theme::FRAME),
                    ))
                    .with_children(|p| {
                        line(p, f, 14., theme::TEXT, title, None);
                        label(p, f, Label::Hint(key));
                    });
                }
            });
        });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh(
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: ResMut<Panel>,
    (lab, pilot, menu, settings, planner): (
        Option<Res<laboratory::Laboratory>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<frontend::Menu>>,
        Option<Res<knobs::Overrides>>,
        Option<Res<rail::RailPlanner>>,
    ),
    (mining, geo, catalog): (
        Option<Res<mining_regions::ToolState>>,
        Option<Res<geo_scan::GeoScanState>>,
        Option<Res<construction::Catalog>>,
    ),
    windows: Query<&Window>,
    scale: Res<UiScale>,
    mut roots: Query<&mut Node, With<Dock>>,
    mut buttons: Query<
        (
            &Key,
            Ref<Interaction>,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        Without<Dock>,
    >,
    mut labels: Query<(&Label, &mut Text, &mut TextColor)>,
    mut shown: Local<Option<u64>>,
) {
    let Ok(mut root) = roots.single_mut() else {
        return;
    };
    let layout = scene.sim.layout.as_ref();
    let links = layout
        .filter(|_| {
            idle(
                layout,
                scene.sim.battle.phase,
                Some(&panel),
                &edit,
                mining.as_deref(),
                geo.as_deref(),
            ) == Idle::Colony
                && !catalog.is_some_and(|c| c.placing() || c.rail_tab())
                && !lab.is_some_and(|l| l.active())
                && !pilot.is_some_and(|p| p.active())
                && !menu.is_some_and(|m| m.shown())
                && !settings.is_some_and(|s| s.open)
                && !planner.is_some_and(|p| p.active)
        })
        .and_then(|map| {
            Some(Links::read(
                &scene.sim,
                scene.sim.colony_view()?,
                map.colony?.attack,
                colony_camera::available(map) && !scene.camera_sweep,
            ))
        });
    display(&mut root, links.is_some());
    let Some(links) = links else {
        *shown = None;
        return;
    };
    let viewport = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920., 1080.), |w| w.size() / scale.0.max(0.01));
    let (left, width, bottom) = bounds(viewport);
    if root.left != px(left) {
        root.left = px(left);
    }
    if root.width != px(width) {
        root.width = px(width);
    }
    if root.bottom != px(bottom) {
        root.bottom = px(bottom);
    }
    let ready = shown.replace(scene.generation) == Some(scene.generation);
    for (&key, hit, mut node, mut background, mut border) in &mut buttons {
        let visible = match key {
            Key::Contact => links.attack != Attack::Off,
            Key::Guide => links.get(key).0 != Target::Missing,
            _ => true,
        };
        display(&mut node, visible);
        let target = links.get(key).0;
        let enabled = visible && target != Target::Missing;
        let interaction = if enabled { *hit } else { Interaction::None };
        let primary = key == Key::Guide && enabled;
        let color = if primary && interaction == Interaction::None {
            theme::CYAN.with_alpha(0.16)
        } else {
            theme::Style::Optical.button(interaction, false)
        };
        if background.0 != color {
            background.0 = color;
        }
        let edge = BorderColor::all(if primary || interaction != Interaction::None {
            theme::CYAN
        } else if enabled {
            theme::FRAME
        } else {
            Color::NONE
        });
        if *border != edge {
            *border = edge;
        }
        if ready && hit.is_changed() && interaction == Interaction::Pressed {
            if let Target::Guide(id) = target {
                edit.select_battle_unit(&scene.sim, id, false);
                guide::toggle(&mut panel,&mut scene,&mut edit,id);
            } else {
                activate(target, &mut scene, &mut edit);
            }
            if edit.controlled.is_some() {
                display(&mut root, false);
                *shown = None;
            }
            break;
        }
    }
    for (field, mut text, mut color) in &mut labels {
        let (caption, ink) = match *field {
            Label::Mode => links.status(width),
            Label::Hint(Key::Guide) => match links.get(Key::Guide).0 {
                Target::Guide(id) => (
                    guide_title(scene.sim.local_colony_marker(id).is_some(), width),
                    theme::TEXT,
                ),
                _ => ("", theme::MUTED),
            },
            Label::Hint(key) => {
                let (target, hint) = links.get(key);
                (
                    hint,
                    if target == Target::Missing {
                        theme::MUTED
                    } else {
                        theme::CYAN
                    },
                )
            }
        };
        if text.0 != caption {
            text.0 = caption.to_owned();
        }
        if color.0 != ink {
            color.0 = ink;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range_frontier::{living_veins, Faction};

    fn probe() -> RangeLayout {
        RangeLayout::from_ron(include_str!(
            "../../../../../../../data/range-mycelium-probe.ron"
        ))
        .unwrap()
    }

    #[test]
    fn colony_dock_respects_seats_sandbox_and_editing() {
        let mut panel = Panel::new(false, false);
        let mut edit = Workshop::new(None, false);
        let map = probe();
        assert!(!owned(Some(&map), &panel, &edit));
        panel.sandbox = false;
        assert!(owned(Some(&map), &panel, &edit));
        panel.free_placement = true;
        assert!(!owned(Some(&map), &panel, &edit));
        panel.free_placement = false;
        edit.editing = true;
        assert!(!owned(Some(&map), &panel, &edit));
        edit.editing = false;
        for faction in [Faction::Terrans, Faction::Cybers, Faction::Aliens] {
            let own = living_veins(Faction::Mycelium, faction).unwrap();
            let other = living_veins(faction, Faction::Mycelium).unwrap();
            assert!(owned(Some(&own), &panel, &edit));
            assert!(!owned(Some(&other), &panel, &edit));
        }
        let mut enemy = map;
        enemy.colony.as_mut().unwrap().allied = false;
        assert!(!owned(Some(&enemy), &panel, &edit));
        enemy.colony = None;
        assert!(!owned(Some(&enemy), &panel, &edit));
    }

    #[test]
    fn colony_dock_idle_priority_covers_both_seats_and_map_tools() {
        use modding::range_frontier::Contest;
        use sim_core::blast::battle::Phase;
        let mut panel = Panel::new(false, false);
        panel.sandbox = false;
        let mut edit = Workshop::new(None, false);
        let mut map = probe();
        let seed = map.colony.unwrap();
        for player in Faction::ALL {
            for rival in Faction::ALL {
                if player == rival {
                    continue;
                }
                // Only the HUD metadata is needed to choose the owner.
                map.frontier = Some(Contest { player, rival, ..Contest::stock() });
                map.colony = [player, rival].contains(&Faction::Mycelium).then_some(seed);
                if let Some(c) = &mut map.colony {
                    c.allied = player == Faction::Mycelium;
                }
                let expected = if player == Faction::Mycelium { Idle::Colony } else { Idle::Track };
                assert_eq!(idle(Some(&map), Phase::Fighting, Some(&panel), &edit, None, None), expected);
                for phase in [Phase::Setup, Phase::Victory, Phase::Defeat, Phase::Draw] {
                    assert_eq!(idle(Some(&map), phase, Some(&panel), &edit, None, None), Idle::None);
                }
            }
        }

        let map = probe();
        let mut mining = mining_regions::ToolState::default();
        let mut geo = geo_scan::GeoScanState::default();
        let read = |p: &Panel, e: &Workshop, m: &mining_regions::ToolState, g: &geo_scan::GeoScanState| {
            idle(Some(&map), Phase::Fighting, Some(p), e, Some(m), Some(g))
        };
        assert!(panel.scenarios_open);
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::Colony);
        edit.selected_units.push(0);
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        edit.selected_units.clear();
        panel.ground_move = true;
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        panel.clear_ground_modes();
        mining.active_tool = true;
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        mining.active_tool = false;
        mining.selected_region = Some(1);
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        mining.selected_region = None;
        geo.placing_beacon = true;
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        geo.placing_beacon = false;
        geo.selected_beacon = Some(1);
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::None);
        geo.selected_beacon = None;
        assert_eq!(read(&panel, &edit, &mining, &geo), Idle::Colony);
    }

    #[test]
    fn colony_dock_growth_command_adapts_without_changing_hotkey() {
        for (w, h, short) in [(960.,540.,true), (1280.,720.,false), (1920.,1080.,false)] {
            let size = Vec2::new(w,h);
            let (_,width,_) = bounds(size / hud::scale(size));
            let fresh = guide_title(false,width);
            let marked = guide_title(true,width);
            assert_eq!(fresh.contains("задать сектор"), !short);
            assert!(fresh.to_lowercase().contains("сектор"));
            assert!(fresh.starts_with('M') && marked.starts_with('M'));
            assert!(marked.contains("метку"));
            assert_ne!(fresh, marked);
        }
    }

    #[test]
    fn colony_dock_fits_catalogue_and_preserves_command_lane() {
        for (w, h, x, width, bottom) in [
            (960., 540., 186., 454., 72.),
            (1280., 720., 436., 618., 16.),
            (1920., 1080., 624., 672., 16.),
            (3840., 2160., 624., 672., 16.),
        ] {
            let size = Vec2::new(w, h);
            let v = size / hud::scale(size);
            assert_eq!(bounds(v), (x, width, bottom));
            assert!(x >= construction::catalogue_left(v));
            assert!(x + width <= v.x - 226.);
            assert!(HEIGHT <= construction::dock_height(v));
            assert!((width - PAD * 2. - GAP * 5.) / 6. >= 68.);
        }
    }

    fn press(app: &mut App, which: Key) {
        let world = app.world_mut();
        let mut buttons = world.query::<(&Key, &mut Interaction)>();
        let (_, mut interaction) = buttons.iter_mut(world).find(|(k, _)| **k == which).unwrap();
        *interaction = Interaction::Pressed;
        app.update();
    }

    #[test]
    fn colony_dock_observes_live_targets_and_returns_from_unit_selection() {
        let map = probe();
        let mut sim = BlastRange::with_layout(config(false, false), map.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.start_battle().unwrap();
        let mut view = sim.colony_view().unwrap().clone();
        view.sources.clear();
        view.cargo.clear();
        let links = Links::read(&sim, &view, Attack::Off, true);
        assert_eq!(links.get(Key::Ore).0, Target::Missing);
        assert_eq!(links.get(Key::Cargo).0, Target::Missing);
        assert_eq!(links.get(Key::Army).0, Target::Unit(0));
        view.sources.push(([12, 15, 16], 17));
        view.cargo.push(([18, 16, 22], 17, 10));
        view.attacks.push(ContactView {
            unit: 1,
            anchor: view.root,
            kind: AttackKind::Seize,
            progress: u16::MAX,
            captured: true,
            surface: vec![[88, 20, 16]],
            bore: vec![],
        });
        // An obsolete receipt cannot authorize selection of a currently hostile unit.
        assert_eq!(army(&sim, &view), Some(0));
        let combat = Links::read(&sim, &view, Attack::Seize, true);
        assert!(!combat.seized);
        view.attacks[0].unit = 0;
        assert!(Links::read(&sim, &view, Attack::Seize, true).seized);
        view.attacks[0].unit = 1;
        assert_eq!(combat.get(Key::Contact).0, Target::Recall(1));
        assert_eq!(combat.get(Key::Ore).0, Target::Recall(2));
        assert_eq!(combat.get(Key::Cargo).0, Target::Pan([18, 16, 22]));
        let sectors = Links::read(&sim, &view, Attack::Seize, false);
        assert_eq!(sectors.get(Key::Root).0, Target::Pan(view.root));
        assert_eq!(sectors.get(Key::Contact).0, Target::Pan([88, 20, 16]));

        // A dead root can leave a Base, exposed ore faces and a captured unit.
        // Its dock may still aim at them but must no longer advertise automation.
        let mut cut = view.clone();
        cut.nodes[0].live = false;
        cut.attacks[0].unit = 0;
        let after = Links::read(&sim, &cut, Attack::Seize, false);
        assert!(after.seized);
        assert_eq!(after.get(Key::Branch), (Target::Missing, "Нет"));
        assert_eq!(after.get(Key::Guide).0, Target::Missing);
        assert_eq!(after.get(Key::Ore).0, Target::Pan([12, 15, 16]));
        assert_eq!(after.get(Key::Army).0, Target::Unit(0));
        assert_eq!(after.status(454.), ("Корень погиб · выберите «Войска»", theme::DANGER_TEXT));
        cut.sources.clear();
        cut.attacks.clear();
        let mut isolated = Links::read(&sim, &cut, Attack::Seize, false);
        isolated.targets[Key::Army as usize] = (Target::Missing, "Нет");
        assert_eq!(isolated.get(Key::Ore), (Target::Missing, "Нет"));
        assert_eq!(isolated.get(Key::Contact), (Target::Missing, "Нет"));
        assert!(isolated.status(672.).0.contains("сбор остановлен"));
        assert!(sectors.status(672.).0.starts_with("Автоматически"));

        let mut app = hud::tests::app_with_scene(sim, Workshop::new(Some(map), false));
        app.init_resource::<UiScale>()
            .add_systems(PostUpdate, refresh);
        let world = app.world_mut();
        world.resource_mut::<Panel>().sandbox = false;
        let camera = world.spawn_empty().id();
        build(&mut world.commands(), camera, &TextFont::default());
        world.flush();
        let dock = world
            .query_filtered::<Entity, (With<Dock>, With<HitIsland>)>()
            .single(world)
            .unwrap();
        app.update();
        assert_eq!(
            app.world().get::<Node>(dock).unwrap().display,
            Display::Flex
        );
        press(&mut app, Key::Root);
        assert_eq!(app.world().resource::<Workshop>().colony_recall, 1);
        app.update();
        assert_eq!(app.world().resource::<Workshop>().colony_recall, 1);
        press(&mut app, Key::Army);
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(0));
        assert_eq!(
            app.world().get::<Node>(dock).unwrap().display,
            Display::None
        );
        let world = app.world_mut();
        let mut edit = world.remove_resource::<Workshop>().unwrap();
        let sim = &world.resource::<Scene>().sim;
        assert_eq!(
            construction::context(sim, world.resource::<Panel>(), &edit),
            construction::Context::Engineer(0)
        );
        edit.select_battle_group(sim, &[], false);
        world.insert_resource(edit);
        app.update();
        assert_eq!(
            app.world().get::<Node>(dock).unwrap().display,
            Display::Flex
        );
    }
}
