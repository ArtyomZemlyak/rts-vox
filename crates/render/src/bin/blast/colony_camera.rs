//! Initial orbits for battle maps with a colony and no authored sectors.
//! Leave shot overrides, projections, selection, zoom, pan and saves to
//! the standard range client. No simulation data is modified here.
use super::*;
use modding::range_colony::Attack;
use sim_core::blast::colony::{AttackKind, ColonyView};

pub(super) fn available(layout: &RangeLayout) -> bool {
    layout.battle && layout.colony.is_some_and(|s| s.allied) && layout.zones.is_empty()
}

/// The CLI normally uses a zone's gun and target to relocate the scenario.
/// Consume only the virtual camera index. Keep the actual layout unchanged.
pub(super) fn initial(
    layout: Option<&RangeLayout>,
    editing: bool,
    zone: &mut Option<usize>,
    view: &mut u8,
) -> Option<usize> {
    if editing || !layout.is_some_and(available) {
        return None;
    }
    let camera = zone.take().unwrap_or(1);
    assert!((1..=3).contains(&camera), "colony camera --zone 1..=3");
    *view = 1;
    Some(camera - 1)
}

pub(super) fn select(edit: &mut Workshop, index: usize) {
    edit.zone = index;
    edit.colony_recall = edit.colony_recall.wrapping_add(1);
    edit.zoom = 1.;
    edit.pan = Vec2::ZERO;
    edit.orbit = 0.;
    edit.pitch = 0.;
}

pub(super) fn shortcut(
    keys: &ButtonInput<KeyCode>,
    index: usize,
    occupied: bool,
    pending: bool,
) -> bool {
    index < 3
        && !pending
        && !keys.pressed(KeyCode::ControlLeft)
        && !keys.pressed(KeyCode::ControlRight)
        && !keys.pressed(KeyCode::ShiftLeft)
        && !keys.pressed(KeyCode::ShiftRight)
        && (!occupied || keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight))
}

pub(super) fn harvest_only(layout: &RangeLayout) -> bool {
    layout.colony.is_some_and(|s| s.attack == Attack::Off)
}

/// Counts and the selected position must refer to the same completed tree.
/// A severed island, a dead node and the root never count as a fork.
pub(super) struct Branching {
    pub tips: usize,
    pub forks: usize,
    pub focus: [i32; 3],
}

pub(super) fn branching(view: &ColonyView, children: &mut Vec<u8>) -> Branching {
    children.clear();
    children.resize(view.nodes.len(), 0);
    for node in &view.nodes {
        if node.live && node.connected {
            if let Some(parent) = node.parent.and_then(|p| children.get_mut(p as usize)) {
                *parent = parent.saturating_add(1);
            }
        }
    }
    let mut tree = Branching { tips: 0, forks: 0, focus: view.root };
    let mut best = None;
    for (node, &count) in view.nodes.iter().zip(children.iter()) {
        if !node.live || !node.connected || node.parent.is_none() {
            continue;
        }
        tree.tips += usize::from(count == 0);
        tree.forks += usize::from(count >= 2);
        if count == 1 {
            continue;
        }
        // Prioritise forks away from the seed. Until one appears, let
        // the player examine the leading tip, even on single-vein maps.
        let dx = u64::from(node.at[0].abs_diff(view.root[0]));
        let dz = u64::from(node.at[2].abs_diff(view.root[2]));
        let score = (count >= 2, dx * dx + dz * dz, node.flow);
        if best.is_none_or(|old| score > old) {
            best = Some(score);
            tree.focus = node.at;
        }
    }
    tree
}

#[derive(Clone, Copy, Debug)]
enum Landmark {
    Overview,
    Machine(Vec3),
    Branch(Vec3),
    Vein(Vec3),
}

fn landmark(layout: &RangeLayout, view: &ColonyView, index: usize) -> Landmark {
    let Some(seed) = layout.colony else {
        return Landmark::Overview;
    };
    let point = |p: [i32; 3]| Vec3::from(p.map(|v| v as f32));
    let root = point(seed.root);
    if index == 1 {
        if harvest_only(layout) {
            let target = branching(view, &mut vec![]).focus;
            return Landmark::Branch(point(target) + Vec3::Y * 2.);
        }
        // Receipts follow active attacks in chronological order. max_by_key
        // picks the last equal receipt, so recall shows the newest transfer
        // even if another takeover is already in progress.
        let hit = view
            .attacks
            .iter()
            .filter(|a| !a.surface.is_empty() || !a.bore.is_empty())
            .max_by_key(|a| (a.captured, a.kind == AttackKind::Seize, a.progress));
        if let Some(p) = hit.and_then(|a| a.surface.first().or_else(|| a.bore.first())) {
            return Landmark::Machine(point(*p) + Vec3::Y * 7.);
        }
        // In the firefight, show the defended approach while waiting for a
        // contact. The initial enemy line is on the opposite bank.
        if seed.attack == Attack::Seize && !layout.idle_enemies {
            let target = point(layout.target);
            let defender = layout
                .units
                .iter()
                .filter(|u| u.allied == seed.allied && !u.kind.is_rail())
                .min_by_key(|u| u.at[0].abs_diff(layout.target[0]) + u.at[2].abs_diff(layout.target[2]));
            if let Some(u) = defender {
                let at = point(u.at);
                let toward = (target - at).with_y(0.).normalize_or_zero();
                return Landmark::Machine(at + toward * 16. + Vec3::Y * 9.);
            }
        }
        // No visible contact yet. Use the initial positions only as a
        // camera landmark, never to predict which vehicle will be captured.
        let machines = || {
            layout.units.iter().filter(|u| {
                !u.kind.emplacement()
                    && !u.kind.is_rail()
                    && !matches!(
                        u.kind,
                        RangeUnitKind::Commander
                            | RangeUnitKind::Crawler
                            | RangeUnitKind::SkobaDrone
                    )
            })
        };
        let target = if seed.attack == Attack::Mixed {
            machines().min_by_key(|u| {
                let dx = u64::from(u.at[0].abs_diff(seed.root[0]));
                let dz = u64::from(u.at[2].abs_diff(seed.root[2]));
                (u.allied == seed.allied, dx * dx + dz * dz)
            })
        } else {
            machines().next()
        };
        if let Some(u) = target {
            let at = point(u.at);
            let toward = (root - at).with_y(0.).normalize_or_zero();
            return Landmark::Machine(at + toward * 8. + Vec3::Y * 10.);
        }
    }
    if index == 2 {
        // Use actual open mineral samples, not a bbox of the whole mine.
        // Latch when entering the zone so a new shipment cannot jerk the eye.
        if let Some(&(p, _)) = view.sources.iter().min_by_key(|(p, _)| {
            let x = p[0].abs_diff(seed.root[0]);
            let z = p[2].abs_diff(seed.root[2]);
            (
                10 * x.max(z) + 4 * x.min(z) + 4 * p[1].abs_diff(seed.root[1]),
                p[2],
                p[1],
                p[0],
            )
        }) {
            let at = point(p) + Vec3::Y;
            return Landmark::Vein(at + (root - at).with_y(0.).normalize_or_zero() * 12.);
        }
    }
    Landmark::Overview
}

#[derive(Default)]
pub(super) struct Focus {
    latched: Option<((u64, usize, u64), Landmark)>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub aim: Vec3,
    pub offset: Vec3,
    pub height: f32,
}

impl Focus {
    fn marker(
        &mut self,
        layout: &RangeLayout,
        view: &ColonyView,
        generation: u64,
        edit: &Workshop,
    ) -> Landmark {
        // Re-evaluate on explicit recall, even of the current zone. A new
        // delivery or a moving target must never steer a manually panned view.
        let key = (generation, edit.zone, edit.colony_recall);
        if let Some((previous, marker)) = self.latched {
            if key == previous {
                return marker;
            }
        }
        let marker = landmark(layout, view, edit.zone);
        self.latched = Some((key, marker));
        marker
    }

    pub(super) fn frame(
        &mut self,
        layout: &RangeLayout,
        scene: &Scene,
        edit: &Workshop,
        viewport: Vec2,
    ) -> Option<Frame> {
        if !available(layout) || edit.editing || scene.view != 1 || scene.camera_sweep {
            self.latched = None;
            return None;
        }
        let view = scene.sim.colony_view()?;
        let marker = self.marker(layout, view, scene.generation, edit);
        let root = Vec3::from(view.root.map(|v| v as f32));
        Some(fit(root, scene.sim.size(), marker, viewport))
    }
}

fn fit(root: Vec3, size: [u32; 3], marker: Landmark, viewport: Vec2) -> Frame {
    let aspect = (viewport.x / viewport.y.max(1.)).max(0.01);
    let map = Vec2::new(size[0] as f32, size[2] as f32);
    let safe = (map - Vec2::splat(24.)).max(map * 0.5);
    let (point, height, sine, bearing) = match marker {
        Landmark::Overview => {
            // Preserve a constant ground footprint at 16:9 and ultrawide.
            // The slightly northerly focus includes the distant third vein.
            let height = (map.x * 0.95 / aspect).min(map.y * 0.62);
            let pitch = (height / (map.y * 0.86)).clamp(0.42, 0.82);
            (root - Vec3::Z * (map.y * 0.053), height, pitch, Vec2::Y)
        }
        Landmark::Branch(p) => (p, 190., 0.76, Vec2::new(0.29, 1.).normalize()),
        Landmark::Machine(p) => {
            let toward = (root.xz() - p.xz()).try_normalize().unwrap_or(Vec2::Y);
            let side = Vec2::new(toward.y, -toward.x);
            (p, 68., 0.45, (toward + side * 0.43).normalize())
        }
        Landmark::Vein(p) => {
            let toward = (root.xz() - p.xz()).try_normalize().unwrap_or(Vec2::Y);
            let side = Vec2::new(toward.y, -toward.x);
            (p, 108., 0.69, (toward - side * 0.8).normalize())
        }
    };
    let cosine = (1. - sine * sine).sqrt();
    let direction = Vec3::new(bearing.x * cosine, sine, bearing.y * cosine);
    let side = Vec2::new(bearing.y, -bearing.x);
    // Project the four viewport corners on the root-height plane. Include
    // the close-up's elevated look target when clamping to map boundaries.
    let extent = side.abs() * aspect + bearing.abs() / sine;
    let height = height.min((safe / extent).min_element());
    let half = extent * (height * 0.5) + (map - safe) * 0.5;
    let pitch_shift = bearing * ((point.y - root.y) * cosine / sine);
    let centre = (point.xz() - pitch_shift).clamp(half.min(map * 0.5), (map - half).max(map * 0.5));
    // The stock framing path applies its HUD displacement *after* frame_pan.
    // Compensate in ground coordinates just once at base zoom. The same
    // 72/238 margins continue to drive cursor anchoring in workbench::input.
    let hud = height * 83. * panel::hud::scale(viewport) / viewport.y.max(1.);
    let base = centre + pitch_shift - bearing * (hud / sine);
    Frame {
        aim: Vec3::new(base.x, point.y, base.y),
        offset: direction * (height * 1.48).max(210.),
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::colony::ContactView;

    fn map() -> RangeLayout {
        RangeLayout::from_ron(include_str!("../../../../../data/range-mycelium.ron")).unwrap()
    }

    fn sample(layout: &RangeLayout) -> ColonyView {
        ColonyView {
            root: layout.colony.unwrap().root,
            nodes: vec![],
            sources: vec![
                ([575, 47, 410], 18),
                ([133, 47, 395], 17),
                ([329, 47, 81], 19),
            ],
            cargo: vec![],
            mined: 0,
            delivered: 0,
            tick: 0,
            attacks: vec![],
        }
    }

    #[test]
    fn growth_camera_prefers_the_real_fork_and_falls_back_to_a_tip_or_seed() {
        use sim_core::blast::mycelium::{Config, Network};
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-mycelium-branches.ron"
        )).unwrap();
        let mut v = sample(&layout);
        v.nodes = Network::new(v.root, Config {
            max_nodes: 16, search_budget: 32, growth_budget: 4, packet_limit: 3,
            hops_per_tick: 1, reinforcement: 1, decay: 1,
        }).unwrap().nodes().to_vec();
        let press = |view: &ColonyView| {
            let Landmark::Branch(p) = landmark(&layout, view, 1) else { panic!() };
            p.x - view.root[0] as f32
        };
        assert_eq!(press(&v), 0.);
        for (i, p) in [0, 1, 1, 0].into_iter().enumerate() {
            let mut child = v.nodes[0].clone();
            child.parent = Some(p);
            child.at[0] += (i + 1) as i32;
            v.nodes.push(child);
        }
        let tree = branching(&v, &mut vec![]);
        assert_eq!((tree.tips, tree.forks, press(&v)), (3, 1, 1.));
        v.nodes[3].live = false;
        v.nodes[4].connected = false;
        assert_eq!(press(&v), 2.);
        assert_eq!(branching(&v, &mut vec![]).forks, 0);
    }

    #[test]
    fn camera_choice_never_rewrites_the_saved_layout_or_steals_real_sectors() {
        let layout = map();
        let before = layout.to_ron().unwrap();
        for zone in [None, Some(1), Some(2), Some(3)] {
            let mut choice = zone;
            let mut view = 0;
            assert_eq!(
                initial(Some(&layout), false, &mut choice, &mut view),
                Some(zone.unwrap_or(1) - 1)
            );
            assert_eq!((choice, view), (None, 1));
        }
        assert_eq!(layout.to_ron().unwrap(), before);
        let mut zone = Some(2);
        let mut view = 0;
        assert_eq!(initial(Some(&layout), true, &mut zone, &mut view), None);
        let stock =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        assert_eq!(initial(Some(&stock), false, &mut zone, &mut view), None);
        assert_eq!((zone, view), (Some(2), 0));
    }

    #[test]
    fn menu_target_never_moves_the_first_colony_frame_or_the_resumed_pan() {
        let layout = map();
        let root = Vec3::from(layout.colony.unwrap().root.map(|v| v as f32));
        let mut target = frontend::MenuTarget::default();
        let tiny = Vec2::splat(32.);
        for (width, height) in [(1280, 720), (3440, 1440)] {
            let window = Window {
                resolution: bevy::window::WindowResolution::new(width, height)
                    .with_scale_factor_override(1.0),
                ..default()
            };
            let screen = Vec2::new(width as f32, height as f32);
            let mut edit = Workshop::new(None, false);
            let frame = |size| fit(root, layout.size, Landmark::Overview, size).aim;
            let expected = frame(screen);

            // Launch from the menu. The old image size would push Z below
            // zero, persisting a bogus pan in the current generation.
            target.original = Some(default());
            let first = framing_viewport(Some(&target), Some(&window), Some(tiny));
            assert_eq!(first, screen);
            assert_eq!(edit.frame_pan(7, 1, frame(first), layout.size), expected);
            assert_eq!(edit.pan, Vec2::ZERO);

            target.original = None;
            let restored = framing_viewport(Some(&target), Some(&window), Some(screen));
            assert_eq!(edit.frame_pan(7, 1, frame(restored), layout.size), expected);
            // An independent capture keeps its own size, even with a window.
            let capture = Vec2::new(960., 540.);
            assert_eq!(
                framing_viewport(Some(&target), Some(&window), Some(capture)),
                capture
            );

            edit.pan = Vec2::new(11., -17.);
            let chosen = edit.frame_pan(7, 1, expected, layout.size);
            target.original = Some(default());
            let resume = framing_viewport(Some(&target), Some(&window), Some(tiny));
            assert_eq!(resume, screen);
            assert_eq!(edit.frame_pan(7, 1, frame(resume), layout.size), chosen);
            target.original = None;
            assert_eq!(edit.frame_pan(7, 1, frame(screen), layout.size), chosen);
        }
    }

    #[test]
    fn overview_and_closeups_keep_all_four_ground_corners_on_the_map() {
        let layout = map();
        let view = sample(&layout);
        let root = Vec3::from(view.root.map(|c| c as f32));
        for viewport in [
            Vec2::new(1280., 720.),
            Vec2::new(1920., 1080.),
            Vec2::new(3440., 1440.),
            Vec2::new(3840., 2160.),
        ] {
            let aspect = viewport.x / viewport.y;
            for i in 0..3 {
                let f = fit(root, layout.size, landmark(&layout, &view, i), viewport);
                let offset = orbit_offset_mode(f.offset, 0., 0., false, true);
                assert!(f.height <= window_height_limit(offset, aspect, layout.size) + 0.01);
                let q = Transform::from_translation(offset)
                    .looking_at(Vec3::ZERO, Vec3::Y)
                    .rotation;
                let up = q * Vec3::Y;
                let right = q * Vec3::X;
                let aim = f.aim
                    - up * f.height * (238. - 72.) * panel::hud::scale(viewport) / viewport.y * 0.5;
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        let origin = aim + (right * x * aspect + up * y) * f.height * 0.5;
                        let ground = origin - offset * ((origin.y - root.y) / offset.y);
                        assert!(ground.x >= 7. && ground.x <= layout.size[0] as f32 - 7.);
                        assert!(ground.z >= 7. && ground.z <= layout.size[2] as f32 - 7.);
                    }
                }
                if i == 0 {
                    for (p, _) in &view.sources {
                        let delta = Vec3::from(p.map(|c| c as f32)) - aim;
                        assert!(delta.dot(right).abs() < f.height * aspect * 0.5);
                        assert!(delta.dot(up).abs() < f.height * 0.5);
                    }
                }
            }
        }
    }

    #[test]
    fn colony_camera_opens_near_the_seed_and_refreshes_only_on_recall() {
        let layout = map();
        let mut view = sample(&layout);
        let mut edit = Workshop::new(Some(layout.clone()), false);
        let mut focus = Focus::default();
        select(&mut edit, 1);
        let machine = |m| match m {
            Landmark::Machine(p) => p,
            _ => panic!("expected the vehicle close-up"),
        };
        let first = machine(focus.marker(&layout, &view, 7, &edit));
        let nearest = Vec3::from(layout.units[0].at.map(|v| v as f32));
        assert!(first.xz().distance(nearest.xz()) < 9.);
        let mut shuffled = layout.clone();
        shuffled.units.swap(0, 2);
        assert_eq!(machine(landmark(&shuffled, &view, 1)), first);
        view.attacks.push(ContactView {
            unit: 0,
            anchor: [237, 49, 394],
            kind: AttackKind::Seize,
            progress: u16::MAX,
            captured: true,
            surface: vec![[237, 49, 394]],
            bore: vec![],
        });
        edit.pan = Vec2::new(24., 10.);
        assert_eq!(machine(focus.marker(&layout, &view, 7, &edit)), first);
        select(&mut edit, 1);
        assert_eq!(machine(focus.marker(&layout, &view, 7, &edit)), Vec3::new(237., 56., 394.));
        assert_eq!(edit.pan, Vec2::ZERO);
    }

    #[test]
    fn colony_camera_prefers_the_latest_visible_transfer_over_an_unfinished_attack() {
        let layout = map();
        let mut view = sample(&layout);
        let hit = |unit, p, captured| ContactView {
            unit,
            anchor: p,
            kind: AttackKind::Seize,
            progress: if captured { u16::MAX } else { 639 },
            captured,
            surface: vec![p],
            bore: vec![],
        };
        let aim = |v: &ColonyView| {
            let Landmark::Machine(p) = landmark(&layout, v, 1) else { panic!() };
            p
        };
        view.attacks.push(hit(2, [320, 48, 200], false));
        view.attacks.push(hit(0, [236, 49, 377], true));
        assert_eq!(aim(&view), Vec3::new(236., 56., 377.));
        view.attacks.remove(0);
        view.attacks.push(hit(2, [321, 49, 200], true));
        assert_eq!(aim(&view), Vec3::new(321., 56., 200.));
        view.attacks[1].surface.clear();
        assert_eq!(aim(&view), Vec3::new(236., 56., 377.));
    }

    #[test]
    fn colony_camera_shows_the_defended_approach_before_the_first_contact() {
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-mycelium-skirmish.ron"
        )).unwrap();
        let mut view = sample(&layout);
        view.sources.clear();
        let Landmark::Machine(p) = landmark(&layout, &view, 1) else { panic!() };
        let objective = Vec3::from(layout.target.map(|v| v as f32));
        assert!(p.xz().distance(objective.xz()) < 100.);
        assert!(layout.units.iter().any(|u| {
            u.allied && Vec3::from(u.at.map(|v| v as f32)).xz().distance(p.xz()) < 17.
        }));
    }

    #[test]
    fn real_capture_contact_and_nearest_live_source_win_over_fallbacks() {
        let layout = map();
        let mut v = sample(&layout);
        v.attacks.push(ContactView {
            unit: 0,
            anchor: [232, 48, 390],
            kind: AttackKind::Seize,
            progress: 30_000,
            captured: false,
            surface: vec![[237, 50, 390]],
            bore: vec![],
        });
        let Landmark::Machine(p) = landmark(&layout, &v, 1) else {
            panic!()
        };
        assert_eq!(p, Vec3::new(237., 57., 390.));
        let Landmark::Vein(p) = landmark(&layout, &v, 2) else {
            panic!()
        };
        assert!((133.0..146.0).contains(&p.x) && p.z < 395.);
        v.sources.clear();
        assert!(matches!(landmark(&layout, &v, 2), Landmark::Overview));
    }

    #[test]
    fn raising_ground_translates_both_ends_without_changing_the_zoom() {
        let size = [640, 224, 640];
        let viewport = Vec2::new(2560., 1080.);
        let root = Vec3::new(320., 48., 336.);
        let a = fit(root, size, Landmark::Overview, viewport);
        let b = fit(
            root + Vec3::Y * 32.,
            [640, 256, 640],
            Landmark::Overview,
            viewport,
        );
        assert_eq!(b.aim, a.aim + Vec3::Y * 32.);
        assert_eq!((b.height, b.offset), (a.height, a.offset));
    }

    #[test]
    fn assigned_groups_keep_recall_and_switching_orbits_preserves_selection() {
        let mut keys = ButtonInput::<KeyCode>::default();
        assert!(shortcut(&keys, 0, false, false));
        assert!(!shortcut(&keys, 0, true, false));
        keys.press(KeyCode::AltLeft);
        assert!(shortcut(&keys, 1, true, false));
        assert!(!shortcut(&keys, 2, false, true));
        assert!(!shortcut(&keys, 3, false, false));
        keys.press(KeyCode::ControlLeft);
        assert!(!shortcut(&keys, 2, false, false));
        let mut edit = Workshop::new(Some(map()), false);
        edit.controlled = Some(3);
        edit.selected_units = vec![3];
        edit.pan = Vec2::new(22., 31.);
        edit.zoom = 0.5;
        select(&mut edit, 1);
        assert_eq!((edit.zone, edit.pan, edit.zoom), (1, Vec2::ZERO, 1.));
        assert_eq!(edit.controlled, Some(3));
        assert_eq!(edit.selected_units, [3]);
        let base = Vec3::new(300., 48., 300.);
        edit.pan_to_world(
            1,
            &mut 1,
            Vec2::new(360., 400.),
            [300, 48, 300],
            [640, 224, 640],
        );
        assert_eq!(
            edit.frame_pan(1, 1, base, [640, 224, 640]),
            Vec3::new(360., 48., 400.)
        );
    }

    #[test]
    fn enemy_colony_does_not_enable_colony_camera_or_leak_vein_orbits() {
        let mut layout = map();
        assert!(available(&layout));
        layout.colony.as_mut().unwrap().allied = false;
        assert!(!available(&layout));
    }
}
