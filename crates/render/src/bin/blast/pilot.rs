//! First-person presentation and canonical direct-control commands (ADR-785).
use super::*;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::window::{CursorGrabMode, CursorOptions};
use sim_core::blast::battle::{Order, Phase};

#[derive(Resource, Default)]
pub struct Pilot {
    pub actor: Option<usize>,
    generation: u64,
    yaw: f32,
    pitch: f32,
    head: i32,
    throttle: i8,
    turn: i8,
    fire: bool,
    pub consumed_escape: bool,
    saved_projection: Option<Projection>,
    requested: bool,
    trigger_ready: bool,
    hint_epoch: u32,
}
impl Pilot {
    pub(super) fn rebind_generation(&mut self, generation: u64) {
        self.generation = generation;
    }
    pub fn requested(requested: bool) -> Self {
        Self {
            requested,
            ..default()
        }
    }
    pub fn active(&self) -> bool {
        self.actor.is_some()
    }
    pub fn leave(&mut self, scene: &mut Scene) {
        if let Some(id) = self.actor.take() {
            if self.generation == scene.generation {
                scene.sim.battle_order(id, Order::Hold, None);
            }
        }
        self.throttle = 0;
        self.turn = 0;
        self.fire = false;
    }
    fn direction(&self) -> Vec3 {
        Vec3::new(
            self.yaw.cos() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.sin() * self.pitch.cos(),
        )
    }
    fn eye(&self, scene: &Scene, visual: Option<&moving::Visual>) -> Option<Vec3> {
        let id = self.actor?;
        let u = scene.sim.units.get(id)?;
        let pose = moving::visible(u, visual.and_then(|v| v.previous.get(id)), scene);
        // Actual posed body envelope works for walkers, crawlers and structures.
        let roof = u.bounds().1[1] as f32 - u.motion.pos[1].to_f64_lossy() as f32;
        Some(pose.pos + Vec3::Y * (roof + 0.6))
    }
    /// Called at each fixed tick, including catch-up ticks. No direct pose writes.
    pub fn tick(&self, scene: &mut Scene) {
        let Some(id) = self.actor else { return };
        if self.generation != scene.generation {
            return;
        }
        // Entering the camera keeps setup quiet. Pulling its armed trigger
        // explicitly starts combat through the same lifecycle as the RTS UI.
        if self.fire && !scene.paused && scene.sim.battle.phase == Phase::Setup {
            if let Err(error) = scene.sim.start_battle() {
                scene.notice = error.into();
            }
        }
        let Some(eye) = self.eye(scene, None) else {
            return;
        };
        let direction = self.direction();
        let size = scene.sim.size();
        let from = scene.sim.units[id].motion.pos;
        let centre = Vec2::new(from[0].to_f64_lossy() as f32, from[2].to_f64_lossy() as f32);
        let range = scene
            .sim
            .battle_attack_range(id)
            .unwrap_or_else(|| size[0].max(size[2]) as i32) as f32;
        let horizontal = Vec2::new(direction.x, direction.z).length();
        // SIM gates explicit points by horizontal actor-centre distance.
        // Leave the maximum X/Z voxel-rounding error inside that same radius.
        let mut distance = if horizontal > 1e-6 {
            (range - std::f32::consts::SQRT_2).max(0.0) / horizontal
        } else {
            size.into_iter().max().unwrap_or(1) as f32
        };
        for a in 0..3 {
            if direction[a].abs() > 1e-6 {
                let face = if direction[a] > 0.0 {
                    size[a] as f32 - 1.0
                } else {
                    0.0
                };
                distance = distance.min(((face - eye[a]) / direction[a]).max(0.0));
            }
        }
        let end = eye + direction * distance;
        let endpoint = std::array::from_fn(|a| (end[a] as i32).clamp(0, size[a] as i32 - 1));
        // Cull units once by their ray / AABB; voxel traversal then visits only
        // intersecting bodies, rather than all actors at every terrain cell.
        let candidates: Vec<_> = scene
            .sim
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| *i != id && u.status.alive && ray_box(eye, direction, u.bounds()))
            .map(|(i, _)| i)
            .collect();
        let aim =
            workbench::visit_pick_ray(size, Ray3d::new(eye, Dir3::new_unchecked(direction)), |p| {
                let delta = Vec2::new(p[0] as f32, p[2] as f32) - centre;
                if delta.length_squared() > range * range {
                    return Some(endpoint);
                }
                (sim_core::blast::material(&scene.sim.world, p) != 0
                    || candidates.iter().any(|&i| scene.sim.units[i].solid(p)))
                .then_some(p)
            })
            .unwrap_or(endpoint);
        let order = Order::Pilot {
            throttle: self.throttle,
            turn: self.turn,
            aim,
            fire: self.fire && scene.sim.battle.phase == Phase::Fighting,
        };
        if scene
            .sim
            .battle
            .actors
            .get(id)
            .is_some_and(|a| a.order != order)
        {
            scene.sim.battle_order(id, order, None);
        }
    }
    pub fn camera(
        &mut self,
        scene: &Scene,
        visual: &moving::Visual,
        transform: &mut Transform,
        projection: &mut Projection,
        aspect: f32,
    ) -> bool {
        if let Some(eye) = self
            .eye(scene, Some(visual))
            .filter(|_| self.generation == scene.generation)
        {
            if self.saved_projection.is_none() {
                self.saved_projection = Some(projection.clone());
            }
            *projection = Projection::Perspective(PerspectiveProjection {
                fov: 75.0_f32.to_radians(),
                aspect_ratio: aspect,
                near: 0.15,
                far: (scene.sim.size()[0].max(scene.sim.size()[2]) as f32 * 2.0).max(2000.0),
                ..default()
            });
            *transform = Transform::from_translation(eye).looking_to(self.direction(), Vec3::Y);
            true
        } else {
            if let Some(saved) = self.saved_projection.take() {
                *projection = saved;
            }
            false
        }
    }
}
fn ray_box(eye: Vec3, dir: Vec3, (lo, hi): ([i32; 3], [i32; 3])) -> bool {
    let (mut near, mut far) = (0.0_f32, f32::INFINITY);
    for a in 0..3 {
        if dir[a].abs() < 1e-6 {
            if eye[a] < lo[a] as f32 || eye[a] >= hi[a] as f32 {
                return false;
            }
        } else {
            let x = (lo[a] as f32 - eye[a]) / dir[a];
            let y = (hi[a] as f32 - eye[a]) / dir[a];
            near = near.max(x.min(y));
            far = far.min(x.max(y));
        }
    }
    near <= far
}
pub fn input(
    mut pilot: ResMut<Pilot>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    mut windows: Query<(&Window, &mut CursorOptions)>,
    mut panel: ResMut<panel::Panel>,
) {
    pilot.consumed_escape = false;
    let Ok((window, mut cursor)) = windows.single_mut() else {
        return;
    };
    if pilot.active()
        && (keys.just_pressed(KeyCode::Escape)
            || keys.just_pressed(KeyCode::KeyV)
            || keys.just_pressed(KeyCode::KeyE)
            || keys.just_pressed(KeyCode::Home)
            || (!window.focused && scene.out.is_none())
            || scene.generation != pilot.generation
            || !scene
                .sim
                .units
                .get(pilot.actor.unwrap())
                .is_some_and(|u| u.status.alive)
            || !matches!(scene.sim.battle.phase, Phase::Setup | Phase::Fighting))
    {
        pilot.consumed_escape = keys.just_pressed(KeyCode::Escape);
        pilot.leave(&mut scene);
        cursor.grab_mode = CursorGrabMode::None;
        cursor.visible = true;
        return;
    }
    let requested = pilot.requested;
    if !pilot.active()
        && (keys.just_pressed(KeyCode::KeyV) || requested)
        && !edit.editing
        && (window.focused || scene.out.is_some())
    {
        pilot.requested = false;
        let id = edit
            .controlled
            .filter(|&i| {
                scene.sim.units.get(i).is_some_and(|u| u.status.alive) && scene.sim.allied(i)
            })
            .or_else(|| {
                scene
                    .sim
                    .units
                    .iter()
                    .enumerate()
                    .find(|(i, u)| scene.sim.allied(*i) && u.status.alive)
                    .map(|(i, _)| i)
            });
        if !scene.sim.battle_mode() {
            scene.notice = "Для управления юнитами выберите бой или свободное управление".into();
            return;
        }
        if let Some(id) = id {
            if scene.sim.battle.phase == Phase::Setup && !scene.sim.patrols_running {
                if let Err(e) = scene.sim.start_free_control() {
                    scene.notice = e.into();
                    return;
                }
            }
            pilot.actor = Some(id);
            pilot.generation = scene.generation;
            pilot.head = scene.sim.units[id].motion.drive.head;
            pilot.yaw = pilot.head as f32 * std::f32::consts::TAU / fx::angle::FULL as f32;
            pilot.trigger_ready = !mouse.pressed(MouseButton::Left);
            pilot.pitch = -0.06;
            pilot.throttle = 0;
            pilot.turn = 0;
            pilot.fire = false;
            pilot.hint_epoch = pilot.hint_epoch.wrapping_add(1);
            edit.controlled = Some(id);
            edit.selected = Some(workbench::Selection::Unit(id));
            panel.drawer = 0;
            panel.ground_fire = false;
            if scene.out.is_none() {
                scene.paused = false;
                cursor.grab_mode = CursorGrabMode::Locked;
                cursor.visible = false;
            }
            scene.repeat = false;
            scene.notice.clear();
            pilot.tick(&mut scene);
        }
    } else if let Some(id) = pilot.actor {
        if keys.just_pressed(KeyCode::F1) {
            pilot.hint_epoch = pilot.hint_epoch.wrapping_add(1);
            keys.clear_just_pressed(KeyCode::F1);
        }
        let head = scene.sim.units[id].motion.drive.head;
        pilot.yaw += fx::angle::diff(head, pilot.head) as f32 * std::f32::consts::TAU
            / fx::angle::FULL as f32;
        pilot.head = head;
        pilot.yaw = (pilot.yaw + motion.delta.x * 0.0025).rem_euclid(std::f32::consts::TAU);
        pilot.pitch = (pilot.pitch - motion.delta.y * 0.0025).clamp(-1.4, 1.4);
        pilot.throttle =
            i8::from(keys.pressed(KeyCode::KeyW)) - i8::from(keys.pressed(KeyCode::KeyS));
        pilot.turn = i8::from(keys.pressed(KeyCode::KeyD)) - i8::from(keys.pressed(KeyCode::KeyA));
        pilot.trigger_ready |= !mouse.pressed(MouseButton::Left);
        pilot.fire = pilot.trigger_ready && mouse.pressed(MouseButton::Left);
        if scene.paused || keys.just_pressed(KeyCode::Space) {
            pilot.throttle = 0;
            pilot.turn = 0;
            pilot.fire = false;
            pilot.tick(&mut scene);
        }
    }
    // W has a range-preset shortcut; captured controls never reach it.
    if pilot.active() {
        keys.clear_just_pressed(KeyCode::KeyW);
    }
}
#[derive(Component)]
pub struct PilotCard;
#[derive(Component)]
pub struct PilotText;
#[derive(Component)]
pub struct PilotPhaseText;
#[derive(Component)]
pub struct PilotTitle;
#[derive(Component)]
pub struct PilotPip(usize);
#[derive(Component)]
pub struct PilotCrosshair;
#[derive(Component)]
pub struct PilotBarrelMarker;
#[derive(Component)]
pub struct PilotReticleStroke(bool);
#[derive(Component)]
pub struct PilotReloadFill;
#[derive(Component)]
pub struct PilotCompass;
#[derive(Component)]
pub struct PilotCompassText(u8);
#[derive(Component)]
pub struct PilotHintText;

const COMPASS_DIRS: [&str; 8] = ["С", "СВ", "В", "ЮВ", "Ю", "ЮЗ", "З", "СЗ"];
const RETICLE_HALO: Color = Color::srgba(0.0, 0.0, 0.0, 0.58);

fn compass_heading(yaw: f32) -> (u16, usize) {
    let deg = yaw.cos().atan2(-yaw.sin()).to_degrees().rem_euclid(360.0);
    let rounded = (deg.round() as u16) % 360;
    let idx = (((deg + 22.5).rem_euclid(360.0)) / 45.0).floor() as usize % 8;
    (rounded, idx)
}

pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    let data_face = TextFont {
        font_size: FontSize::Px(12.0),
        ..panel::theme::data_font(font)
    };
    commands
        .spawn((
            PilotCompass,
            panel::theme::Style::Pixel,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                top: px(14),
                width: px(240),
                height: px(20),
                margin: UiRect::left(px(-120)),
                padding: UiRect::horizontal(px(10)),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                border: UiRect::bottom(px(1)),
                ..default()
            },
            BackgroundColor(panel::theme::PANEL_GLASS),
            BorderColor::all(panel::theme::FRAME),
            bevy::ui::FocusPolicy::Pass,
            Pickable::IGNORE,
            UiTargetCamera(camera),
            ZIndex(30),
            Visibility::Hidden,
        ))
        .with_children(|p| {
            p.spawn((
                PilotCompassText(0),
                Text::new("СЗ"),
                data_face.clone(),
                TextColor(panel::theme::MUTED),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    width: px(1),
                    height: px(6),
                    ..default()
                },
                BackgroundColor(panel::theme::FRAME),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                PilotCompassText(1),
                Text::new("КУРС 000 · С"),
                data_face.clone(),
                TextColor(panel::theme::CYAN),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    width: px(1),
                    height: px(6),
                    ..default()
                },
                BackgroundColor(panel::theme::FRAME),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                PilotCompassText(2),
                Text::new("СВ"),
                data_face.clone(),
                TextColor(panel::theme::MUTED),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
        });
    commands
        .spawn((
            PilotCard,
            panel::theme::Style::Pixel,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                bottom: px(18),
                width: px(516),
                margin: UiRect::left(px(-258)),
                padding: UiRect::axes(px(14), px(9)),
                row_gap: px(5),
                flex_direction: FlexDirection::Column,
                border: UiRect::ZERO,
                ..default()
            },
            BackgroundColor(panel::theme::PANEL_MODAL),
            BorderColor::all(Color::NONE),
            bevy::ui::FocusPolicy::Pass,
            Pickable::IGNORE,
            UiTargetCamera(camera),
            ZIndex(30),
            Visibility::Hidden,
        ))
        .with_children(|p| {
            panel::theme::corners(p);
            p.spawn((
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: px(8),
                    ..default()
                },
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    PilotTitle, Text::new("КАБИНА ПРЯМОГО УПРАВЛЕНИЯ"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..font.clone()
                    },
                    bevy::text::LetterSpacing::Px(1.6),
                    TextColor(panel::theme::LAVENDER),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
                p.spawn((
                    PilotPhaseText,
                    Text::new(""),
                    data_face,
                    TextColor(panel::theme::CYAN),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            });
            p.spawn((
                PilotText,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..font.clone()
                },
                bevy::text::LetterSpacing::Px(0.8),
                TextColor(panel::theme::TEXT),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    column_gap: px(2),
                    width: percent(100),
                    height: px(2),
                    ..default()
                },
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                for seg in 0..12 {
                    p.spawn((
                        PilotPip(seg),
                        Node {
                            flex_grow: 1.,
                            height: px(2),
                            ..default()
                        },
                        BackgroundColor(panel::theme::CYAN),
                        bevy::ui::FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }
            });
            p.spawn((
                PilotHintText,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..font.clone()
                },
                TextColor(panel::theme::MUTED),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
        });
    commands.spawn((
        PilotBarrelMarker,
        Node {
            position_type: PositionType::Absolute,
            width: px(16),
            height: px(16),
            border: UiRect::all(px(1)),
            display: Display::None,
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(panel::theme::CYAN.with_alpha(0.70)),
        bevy::ui::FocusPolicy::Pass,
        Pickable::IGNORE,
        UiTargetCamera(camera),
        ZIndex(29),
        Visibility::Hidden,
    ));
    commands
        .spawn((
            PilotCrosshair,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                top: percent(50),
                width: px(40),
                height: px(40),
                margin: UiRect {
                    left: px(-20),
                    top: px(-20),
                    ..default()
                },
                ..default()
            },
            bevy::ui::FocusPolicy::Pass,
            Pickable::IGNORE,
            UiTargetCamera(camera),
            ZIndex(30),
            Visibility::Hidden,
        ))
        .with_children(|p| {
            for (right, bottom) in [(false, false), (true, false), (false, true), (true, true)] {
                // 1px dark contrast halo backing around each 2px L-stroke.
                p.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: if right { Val::Auto } else { px(-1) },
                        right: if right { px(-1) } else { Val::Auto },
                        top: if bottom { Val::Auto } else { px(-1) },
                        bottom: if bottom { px(-1) } else { Val::Auto },
                        width: px(12),
                        height: px(12),
                        border: UiRect {
                            left: px(if right { 0. } else { 4. }),
                            right: px(if right { 4. } else { 0. }),
                            top: px(if bottom { 0. } else { 4. }),
                            bottom: px(if bottom { 4. } else { 0. }),
                        },
                        ..default()
                    },
                    BorderColor::all(RETICLE_HALO),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
                p.spawn((
                    PilotReticleStroke(false),
                    Node {
                        position_type: PositionType::Absolute,
                        left: if right { Val::Auto } else { px(0) },
                        right: if right { px(0) } else { Val::Auto },
                        top: if bottom { Val::Auto } else { px(0) },
                        bottom: if bottom { px(0) } else { Val::Auto },
                        width: px(10),
                        height: px(10),
                        border: UiRect {
                            left: px(if right { 0. } else { 2. }),
                            right: px(if right { 2. } else { 0. }),
                            top: px(if bottom { 0. } else { 2. }),
                            bottom: px(if bottom { 2. } else { 0. }),
                        },
                        ..default()
                    },
                    BorderColor::all(panel::theme::CYAN),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            }
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(17.5),
                    top: px(17.5),
                    width: px(5),
                    height: px(5),
                    ..default()
                },
                BackgroundColor(RETICLE_HALO),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            p.spawn((
                PilotReticleStroke(true),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(18.5),
                    top: px(18.5),
                    width: px(3),
                    height: px(3),
                    ..default()
                },
                BackgroundColor(panel::theme::CYAN),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ));
            // 40x2px weapon readiness / reload bar below the reticle.
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(46),
                    width: px(40),
                    height: px(2),
                    ..default()
                },
                BackgroundColor(panel::theme::FRAME),
                bevy::ui::FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    PilotReloadFill,
                    Node {
                        width: percent(100),
                        height: percent(100),
                        ..default()
                    },
                    BackgroundColor(panel::theme::CYAN),
                    bevy::ui::FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            });
        });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn hud(
    pilot: Res<Pilot>,
    scene: Res<Scene>,
    time: Option<Res<Time>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut text: Query<&mut Text, (With<PilotText>, Without<PilotPhaseText>, Without<PilotCompassText>)>,
    mut phase_text: Query<
        (Has<PilotTitle>, &mut Text, &mut TextColor),
        (
            Or<(With<PilotPhaseText>, With<PilotTitle>)>,
            Without<PilotText>,
            Without<PilotCompassText>,
            Without<PilotHintText>,
        ),
    >,
    mut compass_text: Query<
        (&PilotCompassText, &mut Text),
        (Without<PilotText>, Without<PilotPhaseText>),
    >,
    mut hint_text: Query<(&mut Text, &mut TextColor), (With<PilotHintText>, Without<PilotPhaseText>, Without<PilotCompassText>, Without<PilotText>)>,
    mut pips: Query<
        (&PilotPip, &mut BackgroundColor),
        (Without<PilotReticleStroke>, Without<PilotReloadFill>),
    >,
    mut strokes: Query<
        (
            &PilotReticleStroke,
            Option<&mut BackgroundColor>,
            Option<&mut BorderColor>,
        ),
        (Without<PilotPip>, Without<PilotReloadFill>),
    >,
    mut reload_bar: Query<
        (&mut Node, &mut BackgroundColor),
        (With<PilotReloadFill>, Without<PilotPip>, Without<PilotReticleStroke>),
    >,
    mut pilot_vis: Query<
        &mut Visibility,
        Or<(
            With<PilotCrosshair>,
            With<PilotCard>,
            With<PilotCompass>,
            With<PilotBarrelMarker>,
        )>,
    >,
    mut decks: Query<
        &mut Visibility,
        (
            Without<PilotCrosshair>,
            Without<PilotCard>,
            Without<PilotCompass>,
            Without<PilotBarrelMarker>,
            Or<(
                With<panel::hud::CommandDeck>,
                With<panel::hud::RosterStrip>,
                With<panel::hud::BriefingCard>,
                With<panel::hud::BattleControls>,
                With<panel::hud::HeaderIsland>,
                With<panel::hud::LowerIsland>,
                With<panel::minimap::MiniRoot>,
            )>,
        ),
    >,
    mut barrel_marker: Query<
        &mut Node,
        (
            With<PilotBarrelMarker>,
            Without<PilotReloadFill>,
            Without<PilotPip>,
            Without<PilotReticleStroke>,
        ),
    >,
    (cam_view, ui_scale): (
        Query<(&Camera, &Transform), With<workbench::EditorCamera>>,
        Option<Res<UiScale>>,
    ),
    (mut hint_state, mut reload_state): (
        Local<(Option<(usize, u32)>, f32)>,
        Local<Option<(usize, u32, u32)>>,
    ),
) {
    let active = pilot.active();
    let actor = pilot.actor.and_then(|id| scene.sim.units.get(id));
    let armed = actor.is_some_and(|unit| unit.status.weapon)
        && pilot.actor.is_some_and(|id| scene.sim.battle_attack_range(id).is_some());
    for mut visibility in &mut decks {
        visibility.set_if_neq(if active {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
    for mut v in &mut pilot_vis {
        v.set_if_neq(if active {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    if active {
        let (deg, dir_idx) = compass_heading(pilot.yaw);
        let left_dir = COMPASS_DIRS[(dir_idx + 7) % 8];
        let right_dir = COMPASS_DIRS[(dir_idx + 1) % 8];
        let centre_str = format!("КУРС {:03} · {}", deg, COMPASS_DIRS[dir_idx]);
        for (PilotCompassText(slot), mut t) in &mut compass_text {
            let want = match *slot {
                0 => left_dir,
                1 => centre_str.as_str(),
                _ => right_dir,
            };
            if t.0 != want {
                t.0 = want.into();
            }
        }
        let key = (pilot.actor.unwrap_or(0), pilot.hint_epoch);
        if hint_state.0 != Some(key)
            || keys.as_ref().is_some_and(|k| k.just_pressed(KeyCode::F1))
        {
            hint_state.0 = Some(key);
            hint_state.1 = 0.0;
        } else {
            hint_state.1 += time.as_ref().map_or(0.0, |t| t.delta_secs().min(0.1));
        }
        let fade_t = ((hint_state.1 - 6.0) / 1.2).clamp(0.0, 1.0);
        let smooth = fade_t * fade_t * (3.0 - 2.0 * fade_t);
        let hint_color = panel::theme::MUTED.with_alpha(1.0 - 0.82 * smooth);
        let mobile = actor.is_some_and(|u| !u.kind.emplacement());
        let hint = match (mobile, armed && scene.sim.battle.phase == Phase::Fighting) {
            (true, true) => "W/S ход · A/D курс · Мышь прицел · Квадрат — сведение ствола · ЛКМ огонь · V/Esc выход · F1 подсказка",
            (false, true) => "Мышь прицел · Квадрат — сведение ствола · ЛКМ огонь · V/Esc выход · F1 подсказка",
            (true, false) => "W/S ход · A/D курс · Мышь обзор · V/Esc выход · F1 подсказка",
            (false, false) => "Мышь обзор · V/Esc выход · F1 подсказка",
        };
        for (mut label, mut c) in &mut hint_text {
            if label.0 != hint { label.0 = hint.into(); }
            if c.0 != hint_color {
                c.0 = hint_color;
            }
        }
    } else {
        *hint_state = (None, 0.0);
        *reload_state = None;
    }
    let hp_pct = pilot
        .actor
        .and_then(|id| scene.sim.units.get(id))
        .map_or(100, |u| {
            u.integrity
                .core
                .mul(fx::Fx::from_int(100))
                .to_int_trunc()
                .clamp(0, 100)
        });
    let status = pilot.actor.map_or_else(String::new, |id| {
        scene.sim.units.get(id).map_or_else(String::new, |u| {
            let range_label = if u.status.weapon {
                scene.sim.battle_attack_range(id).map_or_else(
                    || "БЕЗ ОРУЖИЯ".to_owned(),
                    |r| {
                        let meters =
                            (i64::from(r) * i64::from(voxel::unit::WORLD_MM) + 500) / 1000;
                        format!("ДАЛЬНОСТЬ {meters} м")
                    },
                )
            } else {
                "БЕЗ ОРУЖИЯ".to_owned()
            };
            format!(
                "{} · {:02}  ·  T{}  ·  ЯДРО {}%  ·  {}",
                construction::name(u.kind).to_uppercase(),
                id + 1,
                construction::tier(u.kind),
                hp_pct,
                range_label
            )
        })
    });
    for mut text in &mut text {
        if text.0 != status {
            text.0.clone_from(&status);
        }
    }
    let ready_pct = pilot
        .actor
        .and_then(|id| {
            let u = scene.sim.units.get(id)?;
            if !u.status.weapon {
                return Some(0.0);
            }
            let next = scene.sim.battle_reload_until(id).unwrap_or(0);
            if next <= scene.sim.tick {
                *reload_state = None;
                Some(100.0)
            } else {
                let span = match *reload_state {
                    Some((prev_id, prev_next, s)) if prev_id == id && prev_next == next => s,
                    _ => {
                        let s = next.saturating_sub(scene.sim.tick).max(1);
                        *reload_state = Some((id, next, s));
                        s
                    }
                };
                let rem = next.saturating_sub(scene.sim.tick);
                Some((100.0 * (1.0 - rem as f32 / span as f32)).clamp(0.0, 100.0))
            }
        })
        .unwrap_or(0.0);
    for (mut node, mut bg) in &mut reload_bar {
        let w = percent(ready_pct);
        if node.width != w {
            node.width = w;
        }
        if bg.0 != panel::theme::CYAN {
            bg.0 = panel::theme::CYAN;
        }
    }
    let setup = scene.sim.battle.phase == Phase::Setup;
    for (title, mut t, mut c) in &mut phase_text {
        if title {
            let label = pilot.actor.and_then(|id|scene.sim.units.get(id)).map_or("", |u| {
                if !u.kind.emplacement() {"КАБИНА ПРЯМОГО УПРАВЛЕНИЯ"}
                else if u.status.weapon {"СТАЦИОНАРНОЕ ОРУДИЕ"}
                else {"НАБЛЮДЕНИЕ ЗА ОБЪЕКТОМ"}
            });
            if t.0 != label { t.0 = label.into(); }
            continue;
        }
        let label = if !active {
            ""
        } else if setup {
            "ЛКМ — НАЧАТЬ БОЙ"
        } else if pilot.fire && armed {
            "ВЕДЕНИЕ ОГНЯ"
        } else {
            "ОНЛАЙН"
        };
        if t.0 != label {
            t.0 = label.into();
        }
        c.0 = if setup || pilot.fire {
            panel::theme::AMBER
        } else {
            panel::theme::CYAN
        };
    }
    for (PilotPip(seg), mut bg) in &mut pips {
        let lit = (*seg as i32 * 100) / 12 < hp_pct;
        bg.0 = if !lit {
            panel::theme::FRAME
        } else if hp_pct >= 65 {
            panel::theme::CYAN
        } else if hp_pct >= 30 {
            panel::theme::AMBER
        } else {
            panel::theme::DANGER
        };
    }
    let reticle_ink = if pilot.fire {
        panel::theme::AMBER
    } else {
        panel::theme::CYAN
    };
    for (PilotReticleStroke(dot), bg, border) in &mut strokes {
        if *dot {
            if let Some(mut bg) = bg {
                bg.0 = reticle_ink;
            }
        } else if let Some(mut border) = border {
            *border = BorderColor::all(reticle_ink);
        }
    }
    let scale_val = ui_scale.as_ref().map_or(1.0, |s| s.0.max(0.01));
    let barrel_screen = if active {
        pilot.actor.and_then(|id| {
            let u = scene.sim.units.get(id).filter(|u| u.status.alive && u.status.weapon)?;
            let (camera, cam_tf) = cam_view.single().ok()?;
            let viewport = camera.logical_viewport_size()? / scale_val;
            let frame = u.muzzle_frame(&u.pose, u.turret_delta, u.turret_pitch);
            let axis = Vec3::new(
                frame.x.x.to_f64_lossy() as f32,
                frame.x.y.to_f64_lossy() as f32,
                frame.x.z.to_f64_lossy() as f32,
            )
            .normalize_or_zero();
            if axis.length_squared() < 0.5 {
                return None;
            }
            let origin = scene
                .sim
                .battle_muzzles(id)
                .first()
                .map(|m| Vec3::from(m.map(|v| v.to_f64_lossy() as f32)))
                .unwrap_or_else(|| {
                    Vec3::from(u.motion.pos.map(|v| v.to_f64_lossy() as f32)) + Vec3::Y * 12.0
                });
            let range = scene.sim.battle_attack_range(id).unwrap_or(120) as f32;
            let target_3d = origin + axis * range.max(40.0);
            let pt = camera
                .world_to_viewport(&GlobalTransform::from(*cam_tf), target_3d)
                .ok()?
                / scale_val;
            (pt.x >= 0.0 && pt.x <= viewport.x && pt.y >= 0.0 && pt.y <= viewport.y).then_some(pt)
        })
    } else {
        None
    };
    for mut m_node in &mut barrel_marker {
        if let Some(pt) = barrel_screen {
            let want_left = px((pt.x - 8.0).round());
            let want_top = px((pt.y - 8.0).round());
            if m_node.display != Display::Flex || m_node.left != want_left || m_node.top != want_top
            {
                m_node.display = Display::Flex;
                m_node.left = want_left;
                m_node.top = want_top;
            }
        } else if m_node.display != Display::None {
            m_node.display = Display::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> App {
        let mut app = panel::hud::tests::app();
        app.init_resource::<Pilot>()
            .init_resource::<moving::Visual>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .add_systems(Update, input.after(panel::actions));
        app.world_mut().resource_mut::<Workshop>().editing = false;
        app.world_mut().spawn((
            Window {
                focused: true,
                ..default()
            },
            CursorOptions::default(),
        ));
        app
    }
    #[test]
    fn pilot_camera_all_kinds_stays_above_body_and_restores_projection() {
        let mut app = app();
        let mut scene = app.world_mut().resource_mut::<Scene>();
        for kind in RangeUnitKind::ALL {
            scene.sim.units[0] = sim_core::blast::RangeUnit::of_kind(kind, [170, 16, 336]);
            let mut pilot = Pilot {
                actor: Some(0),
                generation: scene.generation,
                ..default()
            };
            let mut projection = Projection::Orthographic(OrthographicProjection::default_3d());
            let mut transform = Transform::IDENTITY;
            let before = scene.sim.state_hash();
            assert!(pilot.camera(
                &scene,
                &moving::Visual::default(),
                &mut transform,
                &mut projection,
                16.0 / 9.0
            ));
            assert!(matches!(projection, Projection::Perspective(_)));
            assert!(transform.translation.is_finite());
            assert!(transform.translation.y > scene.sim.units[0].bounds().1[1] as f32);
            assert_eq!(before, scene.sim.state_hash());
            pilot.actor = None;
            assert!(!pilot.camera(
                &scene,
                &moving::Visual::default(),
                &mut transform,
                &mut projection,
                16.0 / 9.0
            ));
            assert!(matches!(projection, Projection::Orthographic(_)));
        }
    }
    #[test]
    fn pilot_v_enters_drives_and_escape_or_focus_loss_stops_and_unlocks() {
        for focus in [true, false] {
            let mut app = app();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::KeyV);
            app.update();
            assert!(app.world().resource::<Pilot>().active());
            {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.clear();
                keys.press(KeyCode::KeyW);
            }
            app.update();
            app.world_mut().resource_scope(|world, pilot: Mut<Pilot>| {
                let mut scene = world.resource_mut::<Scene>();
                pilot.tick(&mut scene);
                assert!(matches!(
                    scene.sim.battle.actors[pilot.actor.unwrap()].order,
                    Order::Pilot { throttle: 1, .. }
                ));
            });
            if focus {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::Escape);
            } else {
                let world = app.world_mut();
                let mut windows = world.query::<&mut Window>();
                windows.single_mut(world).unwrap().focused = false;
            }
            app.update();
            assert!(!app.world().resource::<Pilot>().active());
            assert_eq!(
                app.world().resource::<Scene>().sim.battle.actors[0].order,
                Order::Hold
            );
            let world = app.world_mut();
            let mut cursors = world.query::<&CursorOptions>();
            assert!(matches!(
                cursors.single(world).unwrap().grab_mode,
                CursorGrabMode::None
            ));
        }
    }
    #[test]
    fn pilot_entry_keeps_other_free_control_orders_and_reset_or_death_releases() {
        for reset in [true, false] {
            let mut app = app();
            {
                let mut scene = app.world_mut().resource_mut::<Scene>();
                scene.sim.start_free_control().unwrap();
                assert!(scene.sim.battle_order(1, Order::Move, Some([3500, 2500])));
            }
            let before = app.world().resource::<Scene>().sim.units[1]
                .motion
                .destination;
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::KeyV);
            app.update();
            assert!(app.world().resource::<Pilot>().active());
            assert_eq!(
                before,
                app.world().resource::<Scene>().sim.units[1]
                    .motion
                    .destination
            );
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear();
            {
                let mut scene = app.world_mut().resource_mut::<Scene>();
                if reset {
                    scene.generation += 1;
                } else {
                    scene.sim.units[0].status.alive = false;
                }
            }
            app.update();
            assert!(!app.world().resource::<Pilot>().active());
            let world = app.world_mut();
            let mut cursors = world.query::<&CursorOptions>();
            assert!(cursors.single(world).unwrap().visible);
        }
    }
    #[test]
    fn pilot_hud_hides_and_restores_rts_panels() {
        let mut app = panel::hud::tests::app();
        app.init_resource::<Pilot>().add_systems(PostUpdate, hud);
        let deck = app
            .world_mut()
            .spawn((panel::hud::CommandDeck, Node::default()))
            .id();
        app.world_mut().resource_mut::<Pilot>().actor = Some(0);
        app.update();
        assert_eq!(
            *app.world().get::<Visibility>(deck).unwrap(),
            Visibility::Hidden
        );
        app.world_mut().resource_mut::<Pilot>().actor = None;
        app.update();
        assert_eq!(
            *app.world().get::<Visibility>(deck).unwrap(),
            Visibility::Inherited
        );
        assert_ne!(
            app.world().get::<Node>(deck).unwrap().display,
            Display::None
        );
    }
    #[test]
    fn pilot_ray_box_rejects_behind_and_parallel_and_accepts_inside() {
        let bounds = ([10, 0, 0], [20, 10, 10]);
        assert!(ray_box(Vec3::new(0.0, 5.0, 5.0), Vec3::X, bounds));
        assert!(!ray_box(Vec3::new(30.0, 5.0, 5.0), Vec3::X, bounds));
        assert!(!ray_box(Vec3::new(15.0, 15.0, 5.0), Vec3::X, bounds));
        assert!(ray_box(Vec3::new(15.0, 5.0, 5.0), Vec3::X, bounds));
    }
    #[test]
    fn pilot_trigger_starts_setup_and_actually_fires_without_entry_click_leaking() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyV);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.update();
        app.world_mut().resource_scope(|world, pilot: Mut<Pilot>| {
            let mut scene = world.resource_mut::<Scene>();
            pilot.tick(&mut scene);
            assert_eq!(scene.sim.battle.phase, Phase::Setup);
            assert_eq!(scene.sim.battle.actors[pilot.actor.unwrap()].fired, 0);
        });
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        app.world_mut()
            .resource_scope(|world, mut pilot: Mut<Pilot>| {
                let mut scene = world.resource_mut::<Scene>();
                // A shallow ray meets distant terrain beyond weapon reach.
                pilot.pitch = -0.002;
                let id = pilot.actor.unwrap();
                scene.sim.battle.trace_fire(true);
                pilot.tick(&mut scene);
                assert_eq!(scene.sim.battle.phase, Phase::Fighting);
                assert!(matches!(
                    scene.sim.battle.actors[id].order,
                    Order::Pilot { fire: true, .. }
                ));
                for _ in 0..240 {
                    pilot.tick(&mut scene);
                    scene.sim.step();
                    if scene.sim.battle.actors[id].fired > 0 {
                        break;
                    }
                }
                assert!(
                    scene.sim.battle.actors[id].fired > 0,
                    "trigger never fired: gate={:?} order={:?}",
                    scene.sim.battle.fire_gate(id),
                    scene.sim.battle.actors[id].order
                );
            });
    }
    #[test]
    fn pilot_aim_keeps_sky_and_distant_terrain_inside_weapon_range() {
        let mut app = app();
        let mut scene = app.world_mut().resource_mut::<Scene>();
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let pos = scene.sim.units[0].motion.pos.map(|p| p.to_int_trunc());
            scene.sim.units[0] = sim_core::blast::RangeUnit::of_kind(kind, pos);
            let mut pilot = Pilot {
                actor: Some(0),
                generation: scene.generation,
                ..default()
            };
            for yaw in [0.0, 0.7, 3.0, 4.0] {
                for pitch in [-0.002, 0.0, 1.3] {
                    pilot.yaw = yaw;
                    pilot.pitch = pitch;
                    pilot.tick(&mut scene);
                    let Order::Pilot { aim, .. } = scene.sim.battle.actors[0].order else {
                        panic!("missing pilot order")
                    };
                    let p = scene.sim.units[0].motion.pos;
                    let dx = fx::Fx::from_int(aim[0]).sub(p[0]);
                    let dz = fx::Fx::from_int(aim[2]).sub(p[2]);
                    let range = fx::Fx::from_int(scene.sim.battle_attack_range(0).unwrap());
                    assert!(
                        dx.mul(dx).add(dz.mul(dz)) <= range.mul(range),
                        "{kind:?} yaw={yaw} pitch={pitch} aim={aim:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn pilot_compass_range_reload_and_hint_fade_restore_on_f1() {
        use std::time::Duration;
        assert_eq!(compass_heading(-std::f32::consts::FRAC_PI_2), (0, 0));
        assert_eq!(compass_heading(0.0), (90, 2));
        assert_eq!(compass_heading(std::f32::consts::FRAC_PI_4), (135, 3));
        assert_eq!(compass_heading(std::f32::consts::FRAC_PI_2), (180, 4));
        assert_eq!(compass_heading(std::f32::consts::PI), (270, 6));

        let mut app = panel::hud::tests::app();
        app.init_resource::<Pilot>()
            .init_resource::<Time>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(PostUpdate, hud);
        let ui_cam = app.world_mut().spawn_empty().id();
        build(&mut app.world_mut().commands(), ui_cam, &TextFont::default());
        app.world_mut().flush();

        {
            let mut pilot = app.world_mut().resource_mut::<Pilot>();
            pilot.actor = Some(0);
            pilot.yaw = std::f32::consts::FRAC_PI_4;
        }
        app.update();

        let telemetry = app
            .world_mut()
            .query_filtered::<&Text, With<PilotText>>()
            .single(app.world())
            .unwrap()
            .0
            .clone();
        assert!(telemetry.contains("ДАЛЬНОСТЬ"), "missing range readout: {telemetry}");

        let compass: Vec<_> = app
            .world_mut()
            .query::<(&PilotCompassText, &Text)>()
            .iter(app.world())
            .map(|(c, t)| (c.0, t.0.clone()))
            .collect();
        assert!(
            compass.iter().any(|(slot, t)| *slot == 1 && t == "КУРС 135 · ЮВ"),
            "unexpected compass readout: {compass:?}"
        );

        let crosshair_node = app
            .world_mut()
            .query_filtered::<&Node, With<PilotCrosshair>>()
            .single(app.world())
            .unwrap();
        assert_eq!((crosshair_node.width, crosshair_node.height), (px(40), px(40)));

        let initial_alpha = app
            .world_mut()
            .query_filtered::<&TextColor, With<PilotHintText>>()
            .single(app.world())
            .unwrap()
            .0
            .to_linear()
            .alpha;
        assert!((initial_alpha - 1.0).abs() < 0.01);

        // Advance > 7.2s (in 100ms steps since delta is clamped to 0.1s per frame).
        for _ in 0..80 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(100));
            app.update();
        }
        let faded_alpha = app
            .world_mut()
            .query_filtered::<&TextColor, With<PilotHintText>>()
            .single(app.world())
            .unwrap()
            .0
            .to_linear()
            .alpha;
        assert!(faded_alpha < 0.25, "hint did not fade after 6s: {faded_alpha}");

        // Pressing F1 restores full brightness immediately.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F1);
        app.update();
        let restored_alpha = app
            .world_mut()
            .query_filtered::<&TextColor, With<PilotHintText>>()
            .single(app.world())
            .unwrap()
            .0
            .to_linear()
            .alpha;
        assert!((restored_alpha - 1.0).abs() < 0.01);
    }
}
