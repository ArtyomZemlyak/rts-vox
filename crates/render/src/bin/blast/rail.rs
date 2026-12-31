//! Batched 3D PBR railway renderer, underground tunnel x-ray overlay
//! (`RenderLayers::layer(1)`), open-top ore-wagon cargo fill, train VFX
//! emission, interactive multi-lane (`1..=8`) track planner, and live train
//! dispatch / switch / borer / level-crossing controls.
//!
//! Strictly obeys the simulation boundary (`CLAUDE.md`):
//! - Rendering, x-ray, hopper fill, and VFX systems read ONLY from
//!   `sim.published_rail` (client replica) or `sim.rails` (local) and
//!   `sim.tank_fill(id)` without mutating simulation state.
//! - Player interactions commit exclusively via authoritative `Command::*`.

#[path = "rail/controls.rs"]
pub(super) mod controls;
#[path = "rail/coupler.rs"]
mod coupler;
#[path = "rail/deck_pick.rs"]
mod deck_pick;
#[path = "rail/ore.rs"]
mod ore;
#[path = "rail/finish.rs"]
mod finish;
#[path = "rail/beacon.rs"]
mod beacon;
#[path = "rail/turnout.rs"]
mod turnout;

use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::Indices;
use bevy::render::render_resource::PrimitiveTopology;
use fx::{
    rail::lane_center_offset,
    Fx,
};
use modding::rail::MAX_RAIL_LANES;
#[cfg(test)]
use modding::rail::RailTuning;
use sim_core::blast::{
    battle::commands::Command,
    rail::{PublishedRail, PublishedRailSection, SectionKind, SectionState, TrainState},
};
use std::collections::BTreeMap;

const RAIL_GAUGE_HALF: f32 = 10.0; // 1.0 m half-gauge inside each 4.0 m lane
const RAIL_HEAD_W: f32 = 1.6;
// Path samples are at the bottom of the physical tyres. Leave enough
// steel above the sleeper and the 1.75 dm crossing deck for a visible head.
const DECK_LIFT: f32 = 0.35;
const RAIL_HEAD_H: f32 = render::model::polygon::series::RAIL_HEAD_Y - DECK_LIFT - SLEEPER_H;
const SLEEPER_H: f32 = 0.9;
const SLEEPER_W_PAD: f32 = 15.0;

#[derive(Component)]
struct RailBedMesh;

#[derive(Component)]
struct RailSteelMesh;

#[derive(Component)]
struct RailSignalMesh;

#[derive(Component)]
struct RailXrayMesh;

#[derive(Component)]
struct RailPlannerPreviewMesh;

/// Interactive multi-lane track planner state (toggleable tool for `Command::BuildRail`).
#[derive(Resource, Debug, Clone)]
pub struct RailPlanner {
    pub active: bool,
    pub lanes: u8,
    pub separate_train: bool,
    tool: controls::Tool,
    target: Option<controls::Target>,
    issue_at: Option<[i32; 3]>,
    bend: bool,
    end: Option<[i32; 3]>,
    samples: Vec<[f32; 3]>,
    last_checked: Option<u32>,
    links: [bool;2],
    message: Option<&'static str>,
    /// Optional explicit width override for `RailDepot` rolling-stock orders (`None` = match depot lanes, `P0-10`).
    pub depot_lanes_override: Option<u8>,
    /// Selected flatbed length in 6m slots (`2..=4`) for `RailDeck` orders (`P1-12`).
    pub depot_len_slots: u8,
    /// Lock cursor elevation to `waypoints[0][1]` to lay track inside excavated rock tunnels (`P0-09`).
    pub tunnel_plane_lock: bool,
    pub waypoints: Vec<[i32; 3]>,
    pub hover: Option<[i32; 3]>,
    pub valid: bool,
    pub reason: &'static str,
    pub est_cost_iu: u64,
}

impl Default for RailPlanner {
    fn default() -> Self {
        Self {
            active: false,
            lanes: 1,
            separate_train: false,
            tool: controls::Tool::Track,
            target: None,
            issue_at: None,
            bend: false,
            end: None,
            samples: Vec::new(),
            last_checked: None,
            links: [false;2],
            message: None,
            depot_lanes_override: None,
            depot_len_slots: 3,
            tunnel_plane_lock: false,
            waypoints: Vec::new(),
            hover: None,
            valid: false,
            reason: "",
            est_cost_iu: 0,
        }
    }
}

impl RailPlanner {
    pub fn adjust_lanes(&mut self, delta: i8) {
        let next = (i16::from(self.lanes) + i16::from(delta)).clamp(1, i16::from(MAX_RAIL_LANES));
        self.lanes = next as u8;
    }

    pub fn adjust_depot_slots(&mut self, delta: i8) {
        let next = (i16::from(self.depot_len_slots) + i16::from(delta)).clamp(2, 4);
        self.depot_len_slots = next as u8;
    }

    pub fn clear(&mut self) {
        self.waypoints.clear();
        self.hover = None;
        self.valid = false;
        self.reason = "";
        self.est_cost_iu = 0;
        self.tunnel_plane_lock = false;
        self.tool = controls::Tool::Track;
        self.target = None;
        self.issue_at = None;
        self.bend = false;
        self.end = None;
        self.samples.clear();
        self.last_checked = None;
        self.links = [false;2];
        self.message = None;
    }

    fn ready(&self) -> bool {
        self.tool == controls::Tool::Track && self.waypoints.len() >= 2 && !self.bend && self.valid
    }

    fn preview_points(&self) -> Vec<[i32; 3]> {
        let mut points = self.waypoints.clone();
        // Show a tentative cost after the first point. The second click
        // freezes the straight quote. Explicit bend preview can borrow the
        // cursor as a third point but can never send it as a build order.
        if points.len() == 1 || (self.bend && points.len() == 2) {
            if let Some(p) = self.hover.filter(|p| Some(p) != points.last()) {
                points.push(p);
            }
        }
        points
    }

    fn evaluate_live(&mut self, sim: &BlastRange) {
        self.last_checked = Some(sim.tick);
        self.issue_at = None;
        let points = self.preview_points();
        self.samples.clear();
        self.valid = false;
        self.est_cost_iu = 0;
        self.reason = "";
        self.links = [
            points.first().is_some_and(|&a|controls::on_network(sim,a)),
            points.len()>=2 && points.last().is_some_and(|&b|controls::on_network(sim,b)),
        ];
        if points.len() < 2 { return; }
        let preview = sim.rail_preview(&points, self.lanes);
        self.issue_at = preview.issue_at;
        self.valid = preview.issue.is_none();
        self.est_cost_iu = preview.cost_iu;
        self.reason = match preview.issue {
            Some(error) => controls::issue(error),
            None if preview.bridge => "Мост с опорами",
            None if points.len() == 3 => "Поворот",
            None => "Прямой путь",
        };
        self.samples.extend(preview.samples.iter().map(|c|
            c.pos.map(|v| v.to_f64_lossy() as f32)));
        if self.samples.is_empty() && !self.valid {
            self.samples.extend(points.into_iter().map(|p| p.map(|v| v as f32)));
        }
    }

    /// Evaluate prospective track curve validity and approximate matter cost.
    #[cfg(test)]
    pub fn evaluate_preview(&mut self, tuning: &RailTuning) -> Vec<[f32; 3]> {
        self.evaluate_preview_with_world([2048, 256, 2048], tuning, |_, y, _| y, |_, _, _| false)
    }

    /// Full planner preview evaluation against live voxel terrain: shares the exact bounds,
    /// loop, turn radius, grade, and multi-lane headroom validator with `add_track_line` (`P1-3`),
    /// and prices bridges using `bridge_cost_iu_per_lane_cell` without double-counting piers (`P2-1`).
    #[cfg(test)]
    pub fn evaluate_preview_with_world(
        &mut self,
        world_size: [u32; 3],
        tuning: &RailTuning,
        ground_y_at: impl Fn(i32, i32, i32) -> i32,
        solid_at: impl Fn(i32, i32, i32) -> bool,
    ) -> Vec<[f32; 3]> {
        let mut pts = self.waypoints.clone();
        if let Some(h) = self.hover {
            if pts.len() < 3 && pts.last().copied() != Some(h) {
                pts.push(h);
            }
        }
        use sim_core::blast::rail::{check_track_headroom_clear, track_geometry, TrackFault};
        let shape = match track_geometry(world_size, tuning, &pts, self.lanes) {
            Ok(shape) => shape,
            Err(error) => {
                self.valid = false;
                self.est_cost_iu = 0;
                self.reason = match error {
                    TrackFault::Width => "Недопустимая ширина колеи",
                    TrackFault::MissingPoints => "Укажите минимум 2 точки пути (ЛКМ)",
                    TrackFault::Bounds => "Точка пути вне границ карты",
                    TrackFault::Loop | TrackFault::TooShort => "Слишком короткий участок",
                    TrackFault::Radius => "Слишком крутой радиус поворота",
                    TrackFault::Grade => "Уклон превышает допустимый для этой колеи",
                };
                return Vec::new();
            }
        };
        let (total_len, lut) = (shape.length, shape.samples);
        if !check_track_headroom_clear(
            world_size, tuning, &lut, total_len, self.lanes, false,
            |x, y, z| solid_at(x as i32, y as i32, z as i32),
        ) {
            self.valid = false;
            self.reason = "Сначала проложите туннель буром «Крот»";
            self.est_cost_iu = 0;
            return lut
                .iter()
                .map(|c| {
                    [
                        c.pos[0].to_f64_lossy() as f32,
                        c.pos[1].to_f64_lossy() as f32,
                        c.pos[2].to_f64_lossy() as f32,
                    ]
                })
                .collect();
        }
        let (price, bridge) = sim_core::blast::rail::quote_track(
            tuning, self.lanes, &lut, total_len, ground_y_at,
        );
        self.valid = true;
        self.reason = if bridge { "Мост (опоры)" } else { "Путь корректен" };
        self.est_cost_iu = price;
        lut.iter()
            .map(|c| {
                [
                    c.pos[0].to_f64_lossy() as f32,
                    c.pos[1].to_f64_lossy() as f32,
                    c.pos[2].to_f64_lossy() as f32,
                ]
            })
            .collect()
    }

    pub fn notice_text(&self) -> String {
        if self.ready() {
            format!("{} · {} · Enter — построить", self.reason, economy_display::mass(self.est_cost_iu))
        } else if self.waypoints.len() < 2 || self.bend {
            controls::instruction(self).into()
        } else {
            self.reason.into()
        }
    }
}

#[derive(Resource, Default)]
struct RailRenderState {
    pick_decks: deck_pick::DeckHits,
    generation: Option<u64>,
    last_geom_sig: u64,
    last_signal_sig: u64,
    last_vfx_tick: Option<u32>,
    spawned: bool,
    bed_entity: Option<Entity>,
    steel_entity: Option<Entity>,
    signal_entity: Option<Entity>,
    xray_entity: Option<Entity>,
    preview_entity: Option<Entity>,
    bed_mesh: Option<Handle<Mesh>>,
    steel_mesh: Option<Handle<Mesh>>,
    signal_mesh: Option<Handle<Mesh>>,
    xray_mesh: Option<Handle<Mesh>>,
    preview_mesh: Option<Handle<Mesh>>,
    prev_train_vel: BTreeMap<u16, i32>,
    prev_wagon_held: BTreeMap<usize, u64>,
}

fn unmount_shortcut(ctrl: bool, alt: bool, catalog_open: bool) -> bool {
    !ctrl && (alt || !catalog_open)
}

pub(super) fn ground_order(panel: Option<&panel::Panel>) -> bool {
    panel.is_some_and(|p| p.ground_move || p.ground_fire || p.ground_patrol || p.electric_support_target)
}

pub(super) fn placing_mining_tool(
    mining: Option<&mining_regions::ToolState>,
    geo: Option<&geo_scan::GeoScanState>,
) -> bool {
    mining.is_some_and(|m| m.active_tool) || geo.is_some_and(|g| g.placing_beacon)
}

fn match_finished(phase: sim_core::blast::battle::Phase) -> bool {
    use sim_core::blast::battle::Phase;
    matches!(phase, Phase::Victory | Phase::Defeat | Phase::Draw)
}

// The rail sheet and its input must yield together. Keep a draft intact
// behind an open drawer or settings panel, with no hidden Enter/J actions.
fn controls_blocked(
    phase: sim_core::blast::battle::Phase,
    panel: Option<&panel::Panel>,
    settings: Option<&knobs::Overrides>,
) -> bool {
    match_finished(phase)
        || panel.is_some_and(|p| p.drawer != 0)
        || settings.is_some_and(|k| k.open || k.editing.is_some())
}

/// Run after the other input handlers so a new ground command, quarry, beacon
/// or building placement also dismisses the rail preview in this frame.
/// Immediately close and hide the track planner whenever the player enters menu,
/// laboratory, first-person pilot, map workshop editing, building placement,
/// or mining/geo-scan tools (`P2-13`).
#[allow(clippy::too_many_arguments)]
fn reset_rail_planner_when_inactive(
    mut commands: Commands,
    mut planner: ResMut<RailPlanner>,
    state: Res<RailRenderState>,
    scene: Option<Res<Scene>>,
    menu: Option<Res<frontend::Menu>>,
    lab: Option<Res<laboratory::Laboratory>>,
    pilot: Option<Res<pilot::Pilot>>,
    edit: Option<Res<Workshop>>,
    catalog: Option<Res<construction::Catalog>>,
    panel: Option<Res<panel::Panel>>,
    mining: Option<Res<mining_regions::ToolState>>,
    geo: Option<Res<geo_scan::GeoScanState>>,
) {
    if !planner.active {
        return;
    }
    let blocked = menu.is_some_and(|m| m.shown())
        || lab.is_some_and(|l| l.active())
        || pilot.is_some_and(|p| p.active())
        || scene.is_some_and(|s| match_finished(s.sim.battle.phase) || s.sim.expedition().is_some())
        || edit.is_some_and(|e| e.editing || e.pending.is_some())
        || catalog.is_some_and(|c| c.placing())
        || ground_order(panel.as_deref())
        || placing_mining_tool(mining.as_deref(), geo.as_deref());
    if blocked {
        planner.active = false;
        planner.clear();
        if let Some(ent) = state.preview_entity {
            commands.entity(ent).insert(Visibility::Hidden);
        }
    }
}

/// Install the railway 3D renderer, underground x-ray, hopper fill, VFX, and planner systems
/// with explicit Update schedule ordering (`P1-19`).
pub fn install(app: &mut App) {
    app.init_resource::<RailRenderState>()
        .init_resource::<RailPlanner>()
        .add_systems(
            Update,
            (
                reset_rail_planner_when_inactive
                    .after(handle_rail_planner_input)
                    .after(mining_regions::MiningInputSet)
                    .after(construction::input)
                    .before(sync_rail_meshes)
                    .before(workbench::input),
                handle_rail_planner_input
                    .run_if(frontend::in_session)
                    .after(frontend::input)
                    .after(spatial_ui::input)
                    .before(panel::actions)
                    .before(construction::input)
                    .before(workbench::input)
                    .before(audio::toggle_mute_input),
                controls::refresh.after(sync_rail_meshes).after(construction::refresh),
                sync_rail_meshes
                    .run_if(frontend::in_session)
                    .after(advance),
                coupler::sync.after(moving::animate),
                ore::sync.after(moving::animate),
                emit_rail_vfx
                    .run_if(frontend::in_session)
                    .after(advance)
                    .before(fire::draw),
            ),
        );
}

#[derive(Default)]
struct RawTriBuf {
    finish: finish::Finish,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    // Sparse starts of lens profiles. None on non-signal meshes.
    lenses: Option<Vec<usize>>,
}

fn mark_rejected_cell(preview: &mut RawTriBuf, planner: &RailPlanner, sim: &BlastRange) {
    // The rejected sample can be buried under an embankment. Raise
    // the locator over the surface, with its stem at the true XZ.
    if planner.tool == controls::Tool::Track {
        if let Some([x, y, z]) = planner.issue_at {
            let size = sim.size();
            if (x as u32) < size[0] && (z as u32) < size[2] {
                let ground = sim_core::blast::motion::floor(&sim.world, x, z);
                let foot = Vec3::new(x as f32, y.max(ground) as f32 + 4., z as f32);
                let alarm = [2.35, 0.32, 0.09, 0.97];
                let rim = [2.10, 1.15, 0.31, 0.96];
                // An interrupted ring and a gap below the dot keep
                // this distinct from an anchor even without colour.
                for i in 0..24 {
                    if i % 6 == 0 {
                        continue;
                    }
                    let theta = i as f32 * std::f32::consts::TAU / 24.;
                    let point = |t: f32| Vec3::new(t.cos(), 0., t.sin());
                    let a = point(theta);
                    let b = point(theta + std::f32::consts::TAU / 24.);
                    preview.push_beam(
                        foot + 17. * a,
                        foot + 17. * b,
                        (a + b).normalize_or(Vec3::X),
                        1.5,
                        2.,
                        rim,
                    );
                }
                preview.push_box(foot + Vec3::Y * 6., Vec3::splat(2.9), rim);
                preview.push_box(foot + Vec3::Y * 23., Vec3::new(2.7, 9., 2.7), alarm);
            }
        }
    }
}

impl RawTriBuf {
    fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    fn push_quad(&mut self, p: [Vec3; 4], normal: Vec3, color: [f32; 4]) {
        let base = self.positions.len() as u32;
        let n = normal.normalize_or_zero();
        for v in p {
            self.positions.push(v.to_array());
            self.normals.push(n.to_array());
            self.colors.push(color);
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Append an oriented 3D beam from `a` to `b` with independent start/end
    /// lateral unit vectors (`right_a`, `right_b`) and vertical axis `up`.
    ///
    /// Guarantees outward CCW winding in Bevy's right-handed coordinate system:
    /// when `fwd = normalize(b - a)` and `right = fwd × up`, every emitted
    /// triangle satisfies `(v1 - v0).cross(v2 - v0).dot(normal) > 0`.
    #[allow(clippy::too_many_arguments)]
    fn push_beam_tapered(
        &mut self,
        a: Vec3,
        b: Vec3,
        mut right_a: Vec3,
        mut right_b: Vec3,
        up: Vec3,
        hw: f32,
        h: f32,
        color: [f32; 4],
        caps: bool,
    ) {
        let diff = b - a;
        if diff.length_squared() < 1e-6 || hw <= 0.0 || h <= 0.0 {
            return;
        }
        let fwd = diff.normalize();
        let up_u = up.normalize_or(Vec3::Y);
        let expected_right = fwd.cross(up_u);
        if expected_right.length_squared() > 1e-6 {
            if expected_right.dot(right_a) < 0.0 {
                right_a = -right_a;
            }
            if expected_right.dot(right_b) < 0.0 {
                right_b = -right_b;
            }
        }
        let ra = right_a.normalize_or(Vec3::Z) * hw;
        let rb = right_b.normalize_or(Vec3::Z) * hw;
        let r_mid = (right_a + right_b).normalize_or(right_a);
        let up_v = up_u * h;

        let a_l0 = a - ra;
        let a_r0 = a + ra;
        let b_l0 = b - rb;
        let b_r0 = b + rb;
        let a_l1 = a_l0 + up_v;
        let a_r1 = a_r0 + up_v;
        let b_l1 = b_l0 + up_v;
        let b_r1 = b_r0 + up_v;

        // Top (+up): (a_r1 - a_l1) × (b_r1 - a_l1) = (+right) × (+fwd) = +up.
        self.push_quad([a_l1, a_r1, b_r1, b_l1], up_u, color);
        // Bottom (-up): (a_l0 - a_r0) × (b_l0 - a_r0) = (-right) × (+fwd) = -up.
        self.push_quad([a_r0, a_l0, b_l0, b_r0], -up_u, color);
        // Left (-right): (a_l1 - a_l0) × (b_l1 - a_l0) = (+up) × (+fwd) = -right.
        self.push_quad([a_l0, a_l1, b_l1, b_l0], -r_mid, color);
        // Right (+right): (b_r0 - a_r0) × (b_r1 - a_r0) = (+fwd) × (+up) = +right.
        self.push_quad([a_r0, b_r0, b_r1, a_r1], r_mid, color);

        if caps {
            // Back cap (-fwd at `a`): (+right) × (+up) = -fwd.
            self.push_quad([a_l0, a_r0, a_r1, a_l1], -fwd, color);
            // Front cap (+fwd at `b`): (-right) × (+up) = +fwd.
            self.push_quad([b_r0, b_l0, b_l1, b_r1], fwd, color);
        }
    }

    fn push_beam(&mut self, a: Vec3, b: Vec3, right: Vec3, hw: f32, h: f32, color: [f32; 4]) {
        self.push_beam_tapered(a, b, right, right, Vec3::Y, hw, h, color, false);
    }

    /// Append an axis-aligned box (used for signal masts, crossing posts, and bridge piers).
    fn push_box(&mut self, center: Vec3, half: Vec3, color: [f32; 4]) {
        let lo = center - half;
        let hi = center + half;
        // +Y
        self.push_quad(
            [
                Vec3::new(lo.x, hi.y, lo.z),
                Vec3::new(lo.x, hi.y, hi.z),
                Vec3::new(hi.x, hi.y, hi.z),
                Vec3::new(hi.x, hi.y, lo.z),
            ],
            Vec3::Y,
            color,
        );
        // -Y
        self.push_quad(
            [
                Vec3::new(lo.x, lo.y, lo.z),
                Vec3::new(hi.x, lo.y, lo.z),
                Vec3::new(hi.x, lo.y, hi.z),
                Vec3::new(lo.x, lo.y, hi.z),
            ],
            -Vec3::Y,
            color,
        );
        // +X
        self.push_quad(
            [
                Vec3::new(hi.x, lo.y, lo.z),
                Vec3::new(hi.x, hi.y, lo.z),
                Vec3::new(hi.x, hi.y, hi.z),
                Vec3::new(hi.x, lo.y, hi.z),
            ],
            Vec3::X,
            color,
        );
        // -X
        self.push_quad(
            [
                Vec3::new(lo.x, lo.y, hi.z),
                Vec3::new(lo.x, hi.y, hi.z),
                Vec3::new(lo.x, hi.y, lo.z),
                Vec3::new(lo.x, lo.y, lo.z),
            ],
            -Vec3::X,
            color,
        );
        // +Z
        self.push_quad(
            [
                Vec3::new(lo.x, lo.y, hi.z),
                Vec3::new(hi.x, lo.y, hi.z),
                Vec3::new(hi.x, hi.y, hi.z),
                Vec3::new(lo.x, hi.y, hi.z),
            ],
            Vec3::Z,
            color,
        );
        // -Z
        self.push_quad(
            [
                Vec3::new(hi.x, lo.y, lo.z),
                Vec3::new(lo.x, lo.y, lo.z),
                Vec3::new(lo.x, hi.y, lo.z),
                Vec3::new(hi.x, hi.y, lo.z),
            ],
            -Vec3::Z,
            color,
        );
    }

    fn into_mesh(&self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        if self.positions.is_empty() {
            // Degenerate placeholder kept under `Visibility::Hidden`.
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; 3]);
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]; 3]);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]; 3]);
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0f32, 0.0, 0.0, 1.0]; 3]);
            mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone());
            mesh.insert_indices(Indices::U32(self.indices.clone()));
            finish::apply(self, &mut mesh);
            if let Some(starts) = &self.lenses {
                mesh.insert_attribute(
                    Mesh::ATTRIBUTE_UV_0, beacon::coordinates(self.positions.len(), starts),
                );
            }
        }
        mesh
    }
}

// Only the visual signal batch depends on the active edge. The same branch
// slot may refer to a different edge after a track is demolished or split.
fn switch_signal_key(node: u16, slot: u8, edge: Option<u16>) -> u64 {
    u64::from(node) | (u64::from(slot) << 16) | (edge.map_or(0, |id| u64::from(id) + 1) << 24)
}

/// Split allocation-free signatures `(geom_sig, signal_sig)` over live rail state
/// so block-signal / switch-lamp / crossing-gate changes rebuild ONLY the lightweight
/// `signals` mesh without re-tessellating bed, sleepers, piers, steel rails, or x-ray (`P1-17`).
fn rail_signature_live(sim: &BlastRange) -> Option<(u64, u64)> {
    let mut hg = 0xcbf2_9ce4_8422_2325u64;
    let mut hs = 0xcbf2_9ce4_8422_2325u64;
    let mut mix_g = |v: u64| {
        hg ^= v;
        hg = hg.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mut mix_s = |v: u64| {
        hs ^= v;
        hs = hs.wrapping_mul(0x0000_0100_0000_01b3);
    };
    if let Some(pr) = sim.published_rail.as_ref() {
        if pr.sections.is_empty() && pr.rail_nodes.is_empty() && pr.crossings.is_empty() {
            return None;
        }
        mix_g(pr.sections.len() as u64);
        mix_g(pr.rail_nodes.len() as u64);
        mix_g(pr.crossings.len() as u64);
        for s in &pr.sections {
            mix_g(u64::from(s.id));
            mix_g(u64::from(s.lanes));
            mix_g(s.kind as u64);
            mix_g(s.state as u64);
            mix_g(u64::from(s.build_permille));
            mix_g(s.samples.len() as u64);
            mix_s(u64::from(s.id) | ((s.state as u64) << 16) | (u64::from(s.reserved_mask) << 24));
        }
        for n in &pr.rail_nodes {
            mix_g(u64::from(n.id) | (u64::from(n.degree) << 16) | (u64::from(n.lanes) << 24));
            mix_s(switch_signal_key(n.id, n.switch_target, n.switch_edge));
        }
        for c in &pr.crossings {
            let cp = (c.pos[0] as u64) ^ ((c.pos[2] as u64).rotate_left(17));
            mix_g(cp);
            mix_s(cp ^ (u64::from(c.gate_closed) << 33));
        }
        return Some((hg, hs));
    }
    let r = sim.rails.as_ref()?;
    if r.sections.iter().all(|s| s.is_none()) && r.crossings.iter().all(|c| c.is_none()) {
        return None;
    }
    let mut sec_count = 0u64;
    for (sid, sec_opt) in r.sections.iter().enumerate() {
        let Some(s) = sec_opt else { continue };
        sec_count += 1;
        let (lanes, mask) = r
            .edges
            .get(usize::from(s.edge))
            .and_then(|e| e.as_ref())
            .map_or((s.lanes, 0u8), |e| {
                let mut m = 0u8;
                for (l, occ) in e.lane_reservations.iter().enumerate() {
                    if occ.is_some() {
                        m |= 1u8 << l;
                    }
                }
                (e.lanes, m)
            });
        let permille = if s.target_cells == 0 {
            1000u64
        } else {
            ((u64::from(s.placed_cells) * 1000) / u64::from(s.target_cells)).min(1000)
        };
        mix_g(sid as u64);
        mix_g(u64::from(lanes));
        mix_g(s.kind as u64);
        mix_g(s.state as u64);
        mix_g(permille);
        mix_g(s.s1.sub(s.s0).to_int_trunc() as u64);
        mix_s((sid as u64) | ((s.state as u64) << 16) | (u64::from(mask) << 24));
    }
    mix_g(sec_count);
    for (nid, n_opt) in r.nodes.iter().enumerate() {
        if let Some(n) = n_opt {
            mix_g((nid as u64) | ((n.edges.len() as u64) << 16) | (u64::from(n.lanes) << 24));
            let id = nid as u16;
            mix_s(switch_signal_key(id, n.switch_target, r.manual_switch_edge(id)));
        }
    }
    for c in r.crossings.iter().flatten() {
        let cp = (c.pos[0] as u64) ^ ((c.pos[2] as u64).rotate_left(17));
        mix_g(cp);
        mix_s(cp ^ (u64::from(c.gate_closed) << 33));
    }
    Some((hg, hs))
}

fn build_dynamic_signals(pr: &PublishedRail, lane_pitch: f32, signals: &mut RawTriBuf) {
    for sec in &pr.sections {
        if let Some(head) = beacon::Head::section(sec, lane_pitch) {
            head.lens(signals, beacon::aspect(sec));
        }
    }
    build_junction_signals(pr, lane_pitch, signals);
}

fn build_junction_signals(pr: &PublishedRail, lane_pitch: f32, signals: &mut RawTriBuf) {
    // Crossing-only networks still need the neutral texel.
    signals.lenses.get_or_insert_with(Vec::new);
    turnout::draw_switch_arrows(pr, signals);
    // Fixed locator. Only the arrow on the selected track indicates direction.
    for head in beacon::switches(pr, lane_pitch) {
        head.lens(signals, turnout::SWITCH_COLOR);
    }
    // Level crossing warning beacons + animated gate barrier oriented along track normal (`P1-20`).
    for c in &pr.crossings {
        let p = Vec3::new(c.pos[0] as f32, c.pos[1] as f32, c.pos[2] as f32);
        let fwd = Vec3::new(c.tangent_milli[0] as f32, 0.0, c.tangent_milli[2] as f32)
            .normalize_or(Vec3::X);
        let right = Vec3::new(-fwd.z, 0.0, fwd.x).normalize_or(Vec3::Z);
        let hw = (c.half_width as f32).max(24.0);
        let bar_y = if c.gate_closed { 9.0 } else { 22.0 };
        let bar_col = if c.gate_closed {
            [2.60, 0.32, 0.18, 1.0]
        } else {
            [2.10, 1.65, 0.28, 1.0]
        };
        signals.push_box(p + right * hw + Vec3::Y * bar_y, Vec3::new(1.8, 1.8, 1.8), bar_col);
        signals.push_box(p - right * hw + Vec3::Y * bar_y, Vec3::new(1.8, 1.8, 1.8), bar_col);
        if c.gate_closed {
            // Two horizontal barrier arms extending along the trackside road approaches (`±fwd`),
            // blocking crossing road traffic on both sides WITHOUT intersecting the steel rails (`P2-1`)!
            let road_arm = 16.0;
            signals.push_beam_tapered(
                p + right * hw - fwd * road_arm + Vec3::Y * 8.0,
                p + right * hw + fwd * road_arm + Vec3::Y * 8.0,
                right,
                right,
                Vec3::Y,
                1.0,
                1.2,
                [1.45, 0.28, 0.16, 1.0],
                true,
            );
            signals.push_beam_tapered(
                p - right * hw - fwd * road_arm + Vec3::Y * 8.0,
                p - right * hw + fwd * road_arm + Vec3::Y * 8.0,
                right,
                right,
                Vec3::Y,
                1.0,
                1.2,
                [1.45, 0.28, 0.16, 1.0],
                true,
            );
        } else {
            // Raised striped crossing gate arms angled cleanly upward along the road edge (`P2-1`).
            let arm_len = 18.0;
            let a_pos = p + right * hw + Vec3::Y * 9.0;
            let b_pos = a_pos + fwd * (arm_len * 0.45) + Vec3::Y * (arm_len * 0.88);
            let up_pos = right.cross((b_pos - a_pos).normalize_or(Vec3::Y)).normalize_or(Vec3::Y);
            signals.push_beam_tapered(
                a_pos,
                b_pos,
                right,
                right,
                up_pos,
                0.85,
                1.0,
                [1.45, 0.92, 0.20, 1.0],
                true,
            );
            let a_neg = p - right * hw + Vec3::Y * 9.0;
            let b_neg = a_neg - fwd * (arm_len * 0.45) + Vec3::Y * (arm_len * 0.88);
            let up_neg = right.cross((b_neg - a_neg).normalize_or(Vec3::Y)).normalize_or(Vec3::Y);
            signals.push_beam_tapered(
                a_neg,
                b_neg,
                right,
                right,
                up_neg,
                0.85,
                1.0,
                [1.45, 0.92, 0.20, 1.0],
                true,
            );
        }
    }
}


#[allow(clippy::too_many_arguments)]
fn build_section_geometry(
    sec: &PublishedRailSection,
    turnout: Option<&turnout::Turnout>,
    lane_pitch: f32,
    ground_y_fn: &impl Fn(i32, i32, i32) -> f32,
    bed: &mut RawTriBuf,
    steel: &mut RawTriBuf,
    signals: &mut RawTriBuf,
    xray: &mut RawTriBuf,
) {
    if sec.samples.len() < 2 {
        return;
    }
    let lanes = sec.lanes.clamp(1, MAX_RAIL_LANES);
    let pitch_fx = Fx::from_int(lane_pitch as i32);
    let build_frac = (f32::from(sec.build_permille) / 1000.0).clamp(0.0, 1.0);
    let max_segs = ((sec.samples.len() - 1) as f32 * build_frac)
        .ceil()
        .max(1.0) as usize;
    let is_building = matches!(sec.state, SectionState::Planned | SectionState::Building);
    // Diagnostics retain their original meshes and state colours. A turnout's
    // blades still replace exactly the published lengths (including short ends).
    let finished = sec.state == SectionState::Operational;
    let shoulder = finished && matches!(sec.kind, SectionKind::Surface | SectionKind::Trench);
    let seated = finished && turnout.is_none();
    let bed_color = match sec.state {
        SectionState::Broken => [0.42, 0.16, 0.14, 1.0],
        SectionState::Damaged => [0.48, 0.36, 0.22, 1.0],
        SectionState::Flooded => [0.18, 0.34, 0.44, 1.0],
        SectionState::Planned | SectionState::Building => [0.28, 0.42, 0.48, 0.72],
        SectionState::Operational => match sec.kind {
            SectionKind::Bridge => [0.34, 0.36, 0.39, 1.0],
            SectionKind::Trench => [0.30, 0.32, 0.30, 1.0],
            SectionKind::Tunnel => [0.24, 0.27, 0.32, 1.0],
            SectionKind::Surface => [0.35, 0.33, 0.31, 1.0],
        },
    };
    let rail_color = if sec.state == SectionState::Broken {
        [0.52, 0.22, 0.18, 1.0]
    } else if is_building {
        [0.36, 0.68, 0.82, 0.85]
    } else if finished {
        finish::RUNNING
    } else {
        [0.74, 0.78, 0.82, 1.0]
    };
    let total_hw = (f32::from(lanes) * lane_pitch) * 0.5 + 3.0;

    for seg_idx in 0..(sec.samples.len() - 1).min(max_segs) {
        let (p0, r0_raw) = sec.samples[seg_idx];
        let (p1, r1_raw) = sec.samples[seg_idx + 1];
        let support = [p0, p1].map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
        let [a, b] = support.map(|p| p + Vec3::Y * DECK_LIFT);
        let right0 = Vec3::new(r0_raw[0] as f32, 0.0, r0_raw[2] as f32).normalize_or(Vec3::Z);
        let right1 = Vec3::new(r1_raw[0] as f32, 0.0, r1_raw[2] as f32).normalize_or(right0);
        let r_mid = (right0 + right1).normalize_or(right0);

        // Ballast / concrete deck slab (continuous interpolated right vectors across curves!).
        let top_hw = if shoulder {
            finish::foundation(bed, support, [right0, right1], total_hw, bed_color)
        } else {
            bed.push_beam_tapered(a, b, right0, right1, Vec3::Y, total_hw, SLEEPER_H, bed_color, false);
            total_hw
        };
        if !is_building && seg_idx % 3 == 0 {
            finish::joint(bed, a, b, right0, top_hw);
        }

        // Bridge steel side-girders aligned down to `cy - 8` + concrete support piers.
        if sec.kind == SectionKind::Bridge {
            let g_off = total_hw + 1.5;
            steel.push_beam_tapered(
                a + right0 * g_off - Vec3::Y * 8.0,
                b + right1 * g_off - Vec3::Y * 8.0,
                right0,
                right1,
                Vec3::Y,
                1.6,
                10.5,
                [0.42, 0.45, 0.49, 1.0],
                false,
            );
            steel.push_beam_tapered(
                a - right0 * g_off - Vec3::Y * 8.0,
                b - right1 * g_off - Vec3::Y * 8.0,
                right0,
                right1,
                Vec3::Y,
                1.6,
                10.5,
                [0.42, 0.45, 0.49, 1.0],
                false,
            );
            if seg_idx % 10 == 0 && !is_building {
                let pier_top = p0[1] as f32 - 7.5;
                let pier_top_i = p0[1] - 8;
                for lane in 0..lanes {
                    let lat_c = lane_center_offset(lanes, 1, lane, pitch_fx).to_f64_lossy() as f32;
                    let base_xz = Vec3::new(p0[0] as f32, 0.0, p0[2] as f32) + right0 * lat_c;
                    let px = base_xz.x.round() as i32;
                    let pz = base_xz.z.round() as i32;
                    let pier_bot = ground_y_fn(px, pier_top_i, pz).min(pier_top - 4.0);
                    let pier_h = (pier_top - pier_bot).max(4.0);
                    let pier_cy = pier_bot + pier_h * 0.5;
                    let pc = Vec3::new(base_xz.x, pier_cy, base_xz.z);
                    bed.push_box(pc, Vec3::new(5.0, pier_h * 0.5, 5.0), [0.32, 0.34, 0.37, 1.0]);
                }
            }
        }

        // Parallel twin steel rails for EVERY lane `0..lanes`!
        for lane in 0..lanes {
            let lat_c = lane_center_offset(lanes, 1, lane, pitch_fx).to_f64_lossy() as f32;
            for side in [-RAIL_GAUGE_HALF, RAIL_GAUGE_HALF] {
                if let Some(blade) = turnout {
                    if seg_idx == 0 {
                        blade.draw(steel, lat_c + side, rail_color);
                    }
                    if blade.replaces(seg_idx, sec.samples.len() - 1) {
                        continue;
                    }
                }
                let off0 = right0 * (lat_c + side) + Vec3::Y * SLEEPER_H;
                let off1 = right1 * (lat_c + side) + Vec3::Y * SLEEPER_H;
                if seated {
                    finish::head(steel, [a + off0, b + off1], [right0, right1]);
                    continue;
                }
                steel.push_beam_tapered(
                    a + off0,
                    b + off1,
                    right0,
                    right1,
                    Vec3::Y,
                    RAIL_HEAD_W * 0.5,
                    RAIL_HEAD_H,
                    rail_color,
                    false,
                );
            }
            // Cross-sleeper tie at segment midpoint.
            if seated {
                // Match both swept head centre lines at t=0.5. On a bend
                // normalising the mean lateral here would push the outer
                // clips away from the actual midsection of the head.
                let u = a + right0 * lat_c;
                let v = b + right1 * lat_c;
                // A short remainder next to a gap cannot carry a 280 mm
                // sleeper. Keep its slab and running head up to the cut.
                if (v - u).with_y(0.).length_squared() < 2.8 * 2.8 {
                    continue;
                }
                finish::seat(
                    bed, steel, u.lerp(v, 0.5) + Vec3::Y * 0.1,
                    (v - u).normalize_or(Vec3::X), (right0 + right1) * 0.5,
                );
                continue;
            }
            let mid = a.lerp(b, 0.5) + r_mid * lat_c + Vec3::Y * 0.1;
            let fwd = (b - a).normalize_or(Vec3::X);
            bed.push_beam_tapered(
                mid - fwd * 1.4,
                mid + fwd * 1.4,
                r_mid,
                r_mid,
                Vec3::Y,
                SLEEPER_W_PAD,
                SLEEPER_H + 0.15,
                [0.24, 0.23, 0.22, 1.0],
                true,
            );
            if !is_building && turnout.is_none() && sec.state != SectionState::Broken {
                finish::plates(steel, mid, fwd, r_mid);
            }
        }

        // Underground X-ray silhouette on RenderLayers::layer(1) strictly for roofed Tunnels!
        if sec.kind == SectionKind::Tunnel {
            xray.push_beam_tapered(
                a + Vec3::Y * 2.0,
                b + Vec3::Y * 2.0,
                right0,
                right1,
                Vec3::Y,
                total_hw * 0.88,
                1.2,
                [0.22, 0.92, 1.35, 0.48],
                false,
            );
        }
    }

    if let Some(head) = beacon::Head::section(sec, lane_pitch) {
        head.mast(steel);
        head.lens(signals, beacon::aspect(sec));
    }
}

fn ensure_rail_entities(
    images: &mut Assets<Image>,
    compressed: bool,
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    state: &mut RailRenderState,
) {
    if state.spawned {
        return;
    }
    let empty = RawTriBuf::default().into_mesh();
    let bed_h = meshes.add(empty.clone());
    let steel_h = meshes.add(empty.clone());
    let sig_h = meshes.add(empty.clone());
    let xray_h = meshes.add(empty.clone());
    let prev_h = meshes.add(empty);

    let (bed_finish, head_finish) = finish::materials(images, compressed);
    let bed_mat = materials.add(bed_finish);
    let steel_mat = materials.add(head_finish);
    let sig_mat = materials.add(StandardMaterial {
        base_color_texture: Some(images.add(beacon::diffuser())),
        base_color: Color::WHITE,
        unlit: true,
        ..default()
    });
    let xray_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });
    let prev_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });

    state.bed_entity = Some(
        commands
            .spawn((
                RailBedMesh,
                reflectors::Structure,
                reflectors::Secondary::RailBed,
                Mesh3d(bed_h.clone()),
                MeshMaterial3d(bed_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
                NoFrustumCulling,
            ))
            .id(),
    );
    state.steel_entity = Some(
        commands
            .spawn((
                RailSteelMesh,
                reflectors::Structure,
                reflectors::Secondary::RailHead,
                Mesh3d(steel_h.clone()),
                MeshMaterial3d(steel_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
                NoFrustumCulling,
            ))
            .id(),
    );
    state.signal_entity = Some(
        commands
            .spawn((
                RailSignalMesh,
                Mesh3d(sig_h.clone()),
                MeshMaterial3d(sig_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
                NotShadowCaster,
                NoFrustumCulling,
            ))
            .id(),
    );
    state.xray_entity = Some(
        commands
            .spawn((
                RailXrayMesh,
                Mesh3d(xray_h.clone()),
                MeshMaterial3d(xray_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
                RenderLayers::layer(1),
                NotShadowCaster,
                NotShadowReceiver,
                NoFrustumCulling,
            ))
            .id(),
    );
    state.preview_entity = Some(
        commands
            .spawn((
                RailPlannerPreviewMesh,
                Mesh3d(prev_h.clone()),
                MeshMaterial3d(prev_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
                RenderLayers::layer(1),
                NotShadowCaster,
                NotShadowReceiver,
                NoFrustumCulling,
            ))
            .id(),
    );

    state.bed_mesh = Some(bed_h);
    state.steel_mesh = Some(steel_h);
    state.signal_mesh = Some(sig_h);
    state.xray_mesh = Some(xray_h);
    state.preview_mesh = Some(prev_h);
    state.spawned = true;
}

fn set_mesh_and_vis(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    entity: Option<Entity>,
    handle: Option<&Handle<Mesh>>,
    buf: &RawTriBuf,
) {
    if let Some(e) = entity {
        commands.entity(e).insert(if buf.is_empty() {
            Visibility::Hidden
        } else {
            Visibility::Visible
        });
    }
    if let Some(mut m) = handle.and_then(|h| meshes.get_mut(h)) {
        *m = buf.into_mesh();
        // Track buffers hold world coordinates at an identity transform and
        // skip frustum culling. Reflectors need actual bounds on each rebuild,
        // including a shorter span under the same mesh handle after a breach.
        if matches!(buf.finish, finish::Finish::Bed | finish::Finish::Steel) {
            use bevy::camera::primitives::MeshAabb;
            if let Some(e) = entity {
                if let Some(bounds) = (!buf.is_empty()).then(|| m.compute_aabb()).flatten() {
                    commands.entity(e).insert(bounds);
                } else {
                    commands.entity(e).remove::<bevy::camera::primitives::Aabb>();
                }
            }
        }
    }
}

fn sync_rail_meshes(
    guides: Option<Res<CaptureGuides>>,
    mut images: ResMut<Assets<Image>>,
    bank: Option<Res<model_atlas::PbrMaterialBank>>,
    mut commands: Commands,
    scene: Res<Scene>,
    mut planner: ResMut<RailPlanner>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut state: ResMut<RailRenderState>,
) {
    let show_guides = CaptureGuides::inspections_visible(guides);
    let sig_opt = rail_signature_live(&scene.sim);
    let has_rail = sig_opt.is_some();
    let gen_changed = state.generation != Some(scene.generation);
    if gen_changed {
        state.last_vfx_tick = None;
        state.prev_train_vel.clear();
        state.prev_wagon_held.clear();
        // Clear the previous map's width and length even after the dock closed.
        // On first mount, preserve a tool already opened by startup input.
        if state.generation.is_some() {
            *planner = RailPlanner::default();
        }
    }
    if !has_rail && !planner.active && !state.spawned {
        state.generation = Some(scene.generation);
        return;
    }
    ensure_rail_entities(
        &mut images, bank.is_some_and(|b| b.hardware_bc),
        &mut commands, &mut meshes, &mut materials, &mut state,
    );

    let (geom_sig, signal_sig) = sig_opt.unwrap_or((0, 0));
    let geom_dirty = gen_changed || state.last_geom_sig != geom_sig;
    let sig_dirty = geom_dirty || state.last_signal_sig != signal_sig;
    if sig_dirty {
        state.generation = Some(scene.generation);
        state.last_geom_sig = geom_sig;
        state.last_signal_sig = signal_sig;

        let tuning = scene.sim.rail_tuning();
        let lane_pitch = tuning.lane_pitch_cells as f32;
        let bed_mat = tuning.bed_material;
        let rail_mat = tuning.rail_material;

        // Build `PublishedRail` ONLY on actual signature change (never per-frame!).
        let owned_pr: Option<PublishedRail> = if scene.sim.published_rail.is_none() {
            scene
                .sim
                .rails
                .as_ref()
                .map(|r| r.publish(&scene.sim.matter.economy.ledger))
        } else {
            None
        };
        let pr_ref: Option<&PublishedRail> = scene
            .sim
            .published_rail
            .as_ref()
            .or(owned_pr.as_ref());

        let mut signals = RawTriBuf::default();
        if geom_dirty {
            state.pick_decks.rebuild(pr_ref, lane_pitch);
            let mut bed = RawTriBuf { finish: finish::Finish::Bed, ..default() };
            let mut steel = RawTriBuf { finish: finish::Finish::Steel, ..default() };
            let mut xray = RawTriBuf::default();
            if let Some(pr) = pr_ref {
                let ground_y = |x: i32, pier_top_i: i32, z: i32| -> f32 {
                    let w = &scene.sim.world;
                    if x < 0 || z < 0 || x >= w.nx as i32 || z >= w.nz as i32 {
                        return 1.0;
                    }
                    let start_y = (pier_top_i - 1).clamp(1, (w.ny as i32).saturating_sub(2));
                    for y in (1..=start_y).rev() {
                        if w.solid(x as u32, y as u32, z as u32) {
                            let m = w.material(x as u32, y as u32, z as u32);
                            if m != bed_mat && m != rail_mat {
                                return (y + 1) as f32;
                            }
                        }
                    }
                    1.0
                };
                let turnouts = turnout::plan(pr, lane_pitch);
                for sec in &pr.sections {
                    build_section_geometry(
                        sec,
                        turnouts.get(&sec.id),
                        lane_pitch,
                        &ground_y,
                        &mut bed,
                        &mut steel,
                        &mut signals,
                        &mut xray,
                    );
                }
                // Both kinds of beacon share fixed PBR fittings. Reservation
                // changes replace only the glass in the unlit signal batch.
                beacon::fittings(pr, lane_pitch, &mut steel);
                // Static crossing gate posts + deck apron along each level crossing normal.
                for c in &pr.crossings {
                    let p = Vec3::new(c.pos[0] as f32, c.pos[1] as f32, c.pos[2] as f32);
                    let fwd = Vec3::new(c.tangent_milli[0] as f32, 0.0, c.tangent_milli[2] as f32)
                        .normalize_or(Vec3::X);
                    let right = Vec3::new(-fwd.z, 0.0, fwd.x).normalize_or(Vec3::Z);
                    let hw = (c.half_width as f32).max(24.0);
                    steel.push_box(
                        p + right * hw + Vec3::Y * 9.5,
                        Vec3::new(1.6, 9.5, 1.6),
                        [0.26, 0.28, 0.32, 1.0],
                    );
                    steel.push_box(
                        p - right * hw + Vec3::Y * 9.5,
                        Vec3::new(1.6, 9.5, 1.6),
                        [0.26, 0.28, 0.32, 1.0],
                    );
                    // Flat timber/steel crossing road decking across the tracks.
                    bed.push_beam_tapered(
                        p - right * (hw - 2.0) + Vec3::Y * 0.65,
                        p + right * (hw - 2.0) + Vec3::Y * 0.65,
                        fwd,
                        fwd,
                        Vec3::Y,
                        12.0,
                        1.1,
                        [0.42, 0.40, 0.37, 1.0],
                        true,
                    );
                }
                build_junction_signals(pr, lane_pitch, &mut signals);
            }
            set_mesh_and_vis(&mut commands, &mut meshes, state.bed_entity, state.bed_mesh.as_ref(), &bed);
            set_mesh_and_vis(&mut commands, &mut meshes, state.steel_entity, state.steel_mesh.as_ref(), &steel);
            if show_guides {
                set_mesh_and_vis(&mut commands, &mut meshes, state.xray_entity, state.xray_mesh.as_ref(), &xray);
            }
        } else if let Some(pr) = pr_ref {
            // Fast signal-only update (`P1-17`): zero bed/steel/piers/xray rebuild!
            build_dynamic_signals(pr, lane_pitch, &mut signals);
        }
        set_mesh_and_vis(&mut commands, &mut meshes, state.signal_entity, state.signal_mesh.as_ref(), &signals);
    }

    // Update planner 3D track preview ribbon ONLY when planner state actually changes.
    if planner.is_changed() {
        let mut preview = RawTriBuf::default();
        if show_guides && planner.active {
            let tuning = scene.sim.rail_tuning();
            let pts = &planner.samples;
            let width = planner.target.map_or(planner.lanes, |t| t.lanes);
            let hw = (f32::from(width.clamp(1, MAX_RAIL_LANES))
                * tuning.lane_pitch_cells as f32)
                * 0.5;
            let col = if planner.tool == controls::Tool::Repair {
                [1.65, 0.87, 0.25, 0.52]
            } else if planner.valid && planner.tool == controls::Tool::Track {
                [0.24, 1.45, 0.78, 0.58]
            } else {
                [1.80, 0.30, 0.22, 0.66]
            };
            for pair in pts.windows(2) {
                let a = Vec3::from_array(pair[0]) + Vec3::Y * 2.5;
                let b = Vec3::from_array(pair[1]) + Vec3::Y * 2.5;
                let fwd = (b - a).normalize_or(Vec3::X);
                // Right-handed horizontal right = fwd × +Y = (-fwd.z, 0, fwd.x).
                let right = Vec3::new(-fwd.z, 0.0, fwd.x).normalize_or(Vec3::Z);
                preview.push_beam(a, b, right, hw, 1.0, col);
            }
            if let Some(target) = planner.target {
                let at = Vec3::from(target.at.map(|v|v as f32)) + Vec3::Y * 8.;
                let marker = if planner.tool == controls::Tool::Remove {
                    [1.8, 0.32, 0.22, 0.95]
                } else {
                    [0.30, 1.40, 1.80, 0.95]
                };
                for size in [Vec3::new(16.,2.,2.),Vec3::new(2.,2.,16.),Vec3::new(2.,15.,2.)] {
                    preview.push_box(at, size, marker);
                }
            }
            // The cursor has its own short amber cross. The fixed anchors
            // stay tall and cyan, including on an invalid red segment.
            if planner.tool == controls::Tool::Track && planner.waypoints.len() < 3 {
                if let Some(wp) = planner.hover {
                    let at = Vec3::from(wp.map(|v|v as f32)) + Vec3::Y * 4.;
                    for size in [Vec3::new(9.,1.5,1.5),Vec3::new(1.5,1.5,9.)] {
                        preview.push_box(at, size, [1.65, 0.87, 0.25, 0.83]);
                    }
                }
            }
            mark_rejected_cell(&mut preview, &planner, &scene.sim);
            // Highlight placed waypoints as tall cyan markers.
            for &wp in &planner.waypoints {
                if planner.issue_at == Some(wp) { continue; }
                let p = Vec3::new(wp[0] as f32, wp[1] as f32 + 12.0, wp[2] as f32);
                preview.push_box(p, Vec3::new(3.5, 12.0, 3.5), [0.30, 1.40, 1.80, 0.78]);
            }
        }
        set_mesh_and_vis(
            &mut commands,
            &mut meshes,
            state.preview_entity,
            state.preview_mesh.as_ref(),
            &preview,
        );
    }
}

/// Emit steam puffs, braking/boring sparks, and active ore-transfer dust via `fire::Effects`.
fn emit_rail_vfx(
    scene: Res<Scene>,
    mut fx: ResMut<fire::Effects>,
    mut state: ResMut<RailRenderState>,
) {
    if scene.paused || state.last_vfx_tick == Some(scene.sim.tick) {
        return;
    }
    state.last_vfx_tick = Some(scene.sim.tick);
    let now = scene.sim.tick as f32 / sim_core::TICKS_PER_SECOND as f32;

    let mut next_vel = BTreeMap::new();
    let mut emit_for_train = |tid: u16,
                              lead_uid: usize,
                              vel: i32,
                              tstate: TrainState,
                              car_units: &[usize]| {
        let Some(u) = scene.sim.units.get(lead_uid) else {
            return;
        };
        if !u.status.alive {
            return;
        }
        let pos = Vec3::new(
            u.motion.pos[0].to_f64_lossy() as f32,
            u.motion.pos[1].to_f64_lossy() as f32,
            u.motion.pos[2].to_f64_lossy() as f32,
        );
        let fwd = Vec3::new(
            u.pose.x.x.to_f64_lossy() as f32,
            u.pose.x.y.to_f64_lossy() as f32,
            u.pose.x.z.to_f64_lossy() as f32,
        )
        .normalize_or(Vec3::X);
        let up = Vec3::new(
            u.pose.y.x.to_f64_lossy() as f32,
            u.pose.y.y.to_f64_lossy() as f32,
            u.pose.y.z.to_f64_lossy() as f32,
        )
        .normalize_or(Vec3::Y);

        // Locomotive rear exhaust chimney steam puffs when rolling (`local (-49, 40, 0)`).
        if vel >= 10 && (scene.sim.tick + u32::from(tid)) % 3 == 0 {
            let stack_pos = if u.kind == RangeUnitKind::RailLoco {
                pos - fwd * 49.0 + up * 40.0
            } else {
                pos + up * 32.0
            };
            fx.emit_rail_steam(
                stack_pos,
                Vec3::new(0.0, 16.0 + (vel as f32) * 0.08, 0.0),
                now,
                3.2,
            );
        }

        // Wheel-rail braking sparks ONLY during active hard deceleration (never while cruising).
        let prev_v = state.prev_train_vel.get(&tid).copied().unwrap_or(vel);
        if prev_v > vel + 2 && vel >= 8 {
            fx.emit_rail_sparks(pos + up * 4.0, -fwd * 10.0 + up * 5.0, now, 2);
        }
        next_vel.insert(tid, vel);

        // Tunnel borer rock dust & cutter sparks at nose drum (`local (+56, 18, 0)`).
        if tstate == TrainState::Boring {
            let face = pos + fwd * 56.0 + up * 18.0;
            fx.emit_rail_sparks(face, -fwd * 12.0, now, 3);
            fx.emit_rail_dust(face, -fwd * 8.0 + Vec3::Y * 10.0, now, 6);
        }

        // Ore dust ONLY on wagons whose cargo actually changed this tick.
        for &cuid in car_units {
            let Some(cu) = scene.sim.units.get(cuid) else {
                continue;
            };
            if cu.kind != RangeUnitKind::RailWagon {
                continue;
            }
            if let Some((held, _)) = scene.sim.tank_fill(cuid) {
                let prev_h = state.prev_wagon_held.insert(cuid, held).unwrap_or(held);
                if held != prev_h && (scene.sim.tick + cuid as u32) % 3 == 0 {
                    let wpos = Vec3::new(
                        cu.motion.pos[0].to_f64_lossy() as f32,
                        cu.motion.pos[1].to_f64_lossy() as f32 + 24.0,
                        cu.motion.pos[2].to_f64_lossy() as f32,
                    );
                    fx.emit_rail_dust(wpos, Vec3::Y * 7.0, now, 2);
                }
            }
        }
    };

    if let Some(pr) = scene.sim.published_rail.as_ref() {
        for t in &pr.trains {
            if let Some(uid) = t.lead_unit {
                emit_for_train(t.id, uid, t.vel_cells_s, t.state, &t.car_units);
            }
        }
    } else if let Some(r) = scene.sim.rails.as_ref() {
        for t in r.trains.iter().flatten() {
            if let Some(c0) = t.cars.first() {
                let car_ids: Vec<usize> = t.cars.iter().map(|c| c.unit_id).collect();
                emit_for_train(t.id, c0.unit_id, t.vel.to_int_trunc(), t.state, &car_ids);
            }
        }
    }
    state.prev_train_vel = next_vel;
}

/// Raycast cursor onto world terrain (voxel hit first, ground-plane fallback) snapped to 4-cell grid.
/// When `lock_y` is `Some(target_y)` (`P0-09` tunnel elevation lock), projects the ray directly onto
/// the horizontal plane `y = target_y` so players can lay tracks inside excavated rock tunnels beneath
/// solid mountain roofs! Also auto-detects open tunnel headroom at `wp0_y` when the surface hit is
/// above an excavated gallery.
#[allow(clippy::too_many_arguments)]
fn cursor_terrain_point(
    decks: Option<&deck_pick::DeckHits>,
    sim: &BlastRange,
    window: &Window,
    camera: &Camera,
    cam_tf: &GlobalTransform,
    lock_y: Option<i32>,
    auto_tunnel_y: Option<i32>,
) -> Option<[i32; 3]> {
    if !window.focused {
        return None;
    }
    let cursor = window.cursor_position()?;
    let ray = camera.viewport_to_world(cam_tf, cursor).ok()?;
    let size = sim.size();
    let max_x = size[0].saturating_sub(9).max(8) as i32;
    let max_z = size[2].saturating_sub(9).max(8) as i32;
    let max_y = size[1].saturating_sub(9).max(4) as i32;

    if let Some(ty) = lock_y {
        if ray.direction.y.abs() >= 0.001 {
            let d = (ty as f32 - ray.origin.y) / ray.direction.y;
            if d >= 0.0 {
                let p = ray.origin + ray.direction * d;
                let x = ((p.x.round() as i32 / 4) * 4).clamp(8, max_x);
                let z = ((p.z.round() as i32 / 4) * 4).clamp(8, max_z);
                return Some([x, ty.clamp(4, max_y), z]);
            }
        }
    }

    let (raw, from_voxel_hit) = if let Some((hit, _)) = workbench::pick(sim, ray) {
        (hit, true)
    } else {
        if ray.direction.y.abs() < 0.001 {
            return None;
        }
        let d = (sim.ground_level() as f32 - ray.origin.y) / ray.direction.y;
        if d < 0.0 {
            return None;
        }
        let p = ray.origin + ray.direction * d;
        let x = p.x.round() as i32;
        let z = p.z.round() as i32;
        ([x, sim_core::blast::motion::floor(&sim.world, x, z), z], false)
    };
    let x = ((raw[0] / 4) * 4).clamp(8, max_x);
    let z = ((raw[2] / 4) * 4).clamp(8, max_z);
    let surface_y = sim_core::blast::motion::floor(&sim.world, x, z);

    // Auto-tunnel projection (`P0-09`): if `wp0` sits at `auto_y` and cursor hit a mountain
    // roof above `auto_y + 24`, intersect the plane `y = auto_y` and snap there if open gallery
    // headroom exists inside the mountain!
    if let Some(ay) = auto_tunnel_y {
        if surface_y > ay + 24 && ray.direction.y.abs() >= 0.001 {
            let d = (ay as f32 - ray.origin.y) / ray.direction.y;
            if d >= 0.0 {
                let p = ray.origin + ray.direction * d;
                let tx = ((p.x.round() as i32 / 4) * 4).clamp(8, max_x);
                let tz = ((p.z.round() as i32 / 4) * 4).clamp(8, max_z);
                let open_gallery = (4..=20).step_by(4).all(|dy| {
                    let cy = ay + dy;
                    cy < size[1] as i32 && !sim.world.solid(tx as u32, cy as u32, tz as u32)
                });
                if open_gallery {
                    return Some([tx, ay.clamp(4, max_y), tz]);
                }
            }
        }
    }

    // Height lock and automatic gallery projection always win. Otherwise
    // an elevated deck may be in front of the first terrain voxel.
    if let Some(point) = decks.and_then(|d| d.pick(ray.origin, *ray.direction, raw)) {
        return Some(point);
    }

    let y = if from_voxel_hit
        && raw[1] + 16 < surface_y
        && raw[1] >= 3
        && (1..=12).all(|dy| {
            let cy = raw[1] + dy;
            cy < size[1] as i32 && !sim.world.solid(x as u32, cy as u32, z as u32)
        }) {
        (raw[1] + 1).clamp(4, max_y)
    } else {
        surface_y.clamp(4, max_y)
    };
    Some([x, y, z])
}

/// Find nearest `(edge_id, s_cells)` on the railway graph within `max_dist` cells
/// (works identically on local `sim.rails` and client replica `sim.published_rail`).
fn nearest_track_edge_s(sim: &BlastRange, pos: [i32; 3], max_dist: i32) -> Option<(u16, i32)> {
    if let Some(r) = sim.rails.as_ref() {
        return r
            .nearest_track_point(pos, Some(true), max_dist)
            .map(|(e, s)| (e, s.to_int_trunc()));
    }
    let pr = sim.published_rail.as_ref()?;
    let max_d2 = i64::from(max_dist) * i64::from(max_dist);
    let mut best: Option<(i64, u16, i32)> = None;
    for sec in &pr.sections {
        if !sec.allied {
            continue;
        }
        // Also used by live hover. Cull a distant section before inspecting
        // its sample list, keeping the same full-distance tie break below.
        let [x0, z0, x1, z1] = sec.bbox_xz;
        if pos[0] < x0.saturating_sub(max_dist) || pos[0] > x1.saturating_add(max_dist)
            || pos[2] < z0.saturating_sub(max_dist) || pos[2] > z1.saturating_add(max_dist)
        {
            continue;
        }
        let stride = sec.sample_stride_cells.max(1);
        for (i, &(sp, _)) in sec.samples.iter().enumerate() {
            let dx = i64::from(sp[0] - pos[0]);
            let dy = i64::from(sp[1] - pos[1]);
            let dz = i64::from(sp[2] - pos[2]);
            let horiz_d2 = dx * dx + dz * dz;
            if horiz_d2 > max_d2 {
                continue;
            }
            let score = horiz_d2 + dy * dy;
            let raw_s = sec.s0_cells.saturating_add((i as i32).saturating_mul(stride));
            let s_est = if sec.s1_cells >= sec.s0_cells {
                raw_s.min(sec.s1_cells)
            } else {
                raw_s
            };
            if best.is_none_or(|(bd, _, _)| score < bd) {
                best = Some((score, sec.edge, s_est));
            }
        }
    }
    best.map(|(_, e, s)| (e, s))
}

/// Find nearest ALLIED junction node (`degree >= 3`) within `max_dist` cells (`P2-11`).
fn nearest_junction_node(sim: &BlastRange, pos: [i32; 3], max_dist: i32) -> Option<u16> {
    let max_d2 = i64::from(max_dist) * i64::from(max_dist);
    let mut best: Option<(i64, u16)> = None;
    if let Some(pr) = sim.published_rail.as_ref() {
        for n in &pr.rail_nodes {
            if !n.allied || n.degree < 3 {
                continue;
            }
            let dx = i64::from(n.pos[0] - pos[0]);
            let dz = i64::from(n.pos[2] - pos[2]);
            let d2 = dx * dx + dz * dz;
            if d2 <= max_d2 && best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, n.id));
            }
        }
    } else if let Some(r) = sim.rails.as_ref() {
        for (nid, n_opt) in r.nodes.iter().enumerate() {
            let Some(n) = n_opt else { continue };
            if !n.allied || n.edges.len() < 3 {
                continue;
            }
            let dx = i64::from(n.pos[0] - pos[0]);
            let dz = i64::from(n.pos[2] - pos[2]);
            let d2 = dx * dx + dz * dz;
            if d2 <= max_d2 && best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, nid as u16));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Mouse distance is independent of the building's reach. For a keyboard
/// mount the origin is the building. For a click it is the pick ray's hit.
fn deck_distance(origin: [i32; 3], at: [i32; 3], max_dist: i32) -> Option<i64> {
    let span = i64::from(max_dist);
    let delta = |i: usize| i64::from(at[i]) - i64::from(origin[i]);
    let (dx, dz) = (delta(0), delta(2));
    if delta(1).abs() > 128 || dx.abs() > span || dz.abs() > span {
        return None;
    }
    let d2 = dx * dx + dz * dz;
    (d2 <= span * span).then_some(d2)
}

fn find_target_deck_and_slot(
    sim: &BlastRange,
    building: usize,
    origin: [i32; 3],
    max_dist: i32,
) -> Option<(usize, [i32; 3])> {
    sim.units.iter().enumerate()
        .filter(|(uid, u)| u.status.alive && u.kind == RangeUnitKind::RailDeck && sim.allied(*uid))
        .filter_map(|(uid, u)| {
            let at = u.motion.pos.map(Fx::to_int_trunc);
            let d2 = deck_distance(origin, at, max_dist)?;
            Some((d2, uid, sim.rail_deck_slot(uid, building, 0)?))
        })
        .min_by_key(|&(d2, uid, _)| (d2, uid))
        .map(|(_, uid, slot)| (uid, slot))
}

/// Interactive controls for the multi-lane railway system:
/// - `J`: toggle multi-lane track planner (`LMB` waypoint, `RMB`/`Backspace` undo,
///   `[`/`]` lanes `1..=8`, `C` tunnel elevation lock, `R` repair edge, `Delete` demolish edge,
///   `X` add level crossing, `Enter` build, `Esc` exit)
/// - `RMB` (`Shift+RMB`) on track with a rail train selected: dispatch (`AppendRailStop` shuttle)
/// - `M` (stationary emplacements only) or `RMB` on a `RailDeck`: mount on deck (`MountOnRailDeck`)
/// - `U` (`Alt+U` inside a factory catalog) with a mounted building selected: unmount onto ground (`UnmountFromRailDeck`)
/// - `K` with stopped allied train(s) selected: couple trains (`CoupleTrains`)
/// - `L` with a `RailLoader` selected: toggle LoadToTrain / UnloadFromTrain
/// - `T` near an allied 3+-way junction: toggle switch (`ToggleRailSwitch`)
/// - `B` with a `RailBorer` consist selected: toggle horizontal tunnel boring (`ToggleRailBore`)
/// - `[`/`]` (`Shift+[/]`) with a `RailDepot` selected: adjust car lanes (`1..=depot`) & deck slots (`2..=4`)
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn handle_rail_planner_input(
    (mut commands, rendered): (Commands, Option<Res<RailRenderState>>),
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut planner: ResMut<RailPlanner>,
    mut scene: ResMut<Scene>,
    edit: Res<Workshop>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform), With<GasCamera>>,
    ui_hits: Query<(Ref<Interaction>, Option<&controls::Bind>), With<Node>>,
    (lab, pilot, catalog): (
        Option<Res<laboratory::Laboratory>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<construction::Catalog>>,
    ),
    (mut panel, knobs): (Option<ResMut<panel::Panel>>, Option<Res<knobs::Overrides>>),
    (mut mining, mut geo): (
        Option<ResMut<mining_regions::ToolState>>,
        Option<ResMut<geo_scan::GeoScanState>>,
    ),
) {
    // The expedition owns its order buttons and replay keys. Never steal
    // Enter or R, even on the frame that replaces a planner scene.
    if scene.sim.expedition().is_some() {
        if planner.active {
            planner.active = false;
            planner.clear();
        }
        return;
    }
    if lab.is_some_and(|l| l.active())
        || pilot.is_some_and(|p| p.active())
        || edit.pending.is_some()
        || edit.editing
    {
        return;
    }
    if controls_blocked(scene.sim.battle.phase, panel.as_deref(), knobs.as_deref()) {
        if planner.active
            && !knobs.as_deref().is_some_and(|k| k.open || k.editing.is_some())
            && keys.just_pressed(KeyCode::Escape)
        {
            keys.reset(KeyCode::Escape);
            controls::close(&mut planner, &mut scene);
            if let Some(ent) = rendered.as_deref().and_then(|r| r.preview_entity) {
                commands.entity(ent).insert(Visibility::Hidden);
            }
        }
        return;
    }

    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let no_mods = !ctrl && !alt;
    let placing_building = catalog.as_deref().is_some_and(|c| c.placing());
    use controls::Act;
    let click = if mouse.just_pressed(MouseButton::Left) {
        ui_hits.iter().find_map(|(i, bind)| {
            let bind = bind?;
            (i.is_changed() && *i == Interaction::Pressed && !bind.1).then_some(bind.0)
        })
    } else { None };
    if click.is_some() { mouse.reset(MouseButton::Left); }
    let toggle = !placing_building && (click == Some(Act::Open)
        || (no_mods && keys.just_pressed(KeyCode::KeyJ)));
    let switch = no_mods && keys.just_pressed(KeyCode::KeyT);
    let unmount = click == Some(Act::Unmount) || (!ctrl && keys.just_pressed(KeyCode::KeyU));
    // K has no recipe slot. A mounted factory may show its production
    // palette while selected, but a pending foundation still owns input.
    let coupler = !placing_building && (matches!(click, Some(Act::Couple | Act::Uncouple))
        || (no_mods && keys.just_pressed(KeyCode::KeyK)));
    let uncouple = click == Some(Act::Uncouple) || (click.is_none() && shift);
    let pointer = mouse.just_pressed(MouseButton::Right);
    if !toggle && placing_mining_tool(mining.as_deref(), geo.as_deref()) {
        // In particular, RMB cancels the draft or beacon. It must not
        // dispatch a previously selected train underneath that operation.
        return;
    }
    if click.is_none() && !planner.active && !toggle && !pointer && !switch && !unmount
        && !(no_mods && keys.any_just_pressed([
            KeyCode::KeyM, KeyCode::KeyL, KeyCode::KeyB, KeyCode::KeyK,
            KeyCode::BracketLeft, KeyCode::BracketRight,
        ]))
    {
        // No idle cursor ray through a full voxel field or selection allocation.
        return;
    }
    let ui_captured = panel.as_deref().is_some_and(|p| p.blocked)
        || ui_hits.iter().any(|(i, _)| *i != Interaction::None);
    let ground_mode = ground_order(panel.as_deref());
    let catalog_ctx = if switch || unmount {
        panel.as_deref().map_or(construction::Context::Hidden, |p| {
            construction::context(&scene.sim, p, &edit)
        })
    } else {
        construction::Context::Hidden
    };
    let catalog_open = catalog_ctx != construction::Context::Hidden;

    let wp0_y = planner.waypoints.first().map(|p| p[1]);
    let lock_y = if planner.active && planner.tunnel_plane_lock {
        wp0_y.or(planner.hover.map(|p| p[1]))
    } else {
        None
    };
    let auto_tunnel_y = if planner.active { wp0_y } else { None };

    let hover_pt = if !ui_captured && (planner.active || toggle || pointer || switch) {
        windows
            .single()
            .ok()
            .zip(cameras.single().ok())
            .and_then(|(w, (cam, tf))| {
                let hits = rendered.as_deref()
                    .filter(|state| state.generation == Some(scene.generation))
                    .map(|state| &state.pick_decks);
                cursor_terrain_point(hits, &scene.sim, w, cam, tf, lock_y, auto_tunnel_y)
            })
    } else {
        None
    };

    // Toggle track planner with `KeyJ` (non-conflicting with match reset `KeyR`).
    if toggle {
        planner.active = !planner.active;
        if planner.active {
            mining_regions::take_map_cursor(
                mining.as_deref_mut(), geo.as_deref_mut(), panel.as_deref_mut(),
            );
            planner.clear();
            planner.hover = hover_pt;
            scene.notice = controls::instruction(&planner).into();
        } else {
            planner.clear();
            scene.notice = "Планировщик ж/д закрыт".into();
        }
        keys.reset(KeyCode::KeyJ);
        return;
    }

    if planner.active {
        // Avoid rebuilding GPU preview buffers for a stationary pointer.
        let refresh = planner.hover != hover_pt
            || ((!planner.waypoints.is_empty() || planner.tool != controls::Tool::Track)
                && planner.last_checked.is_none_or(|tick| scene.sim.tick.wrapping_sub(tick) >= 12));
        if click.is_some() || refresh || mouse.any_just_pressed([MouseButton::Left, MouseButton::Right])
            || keys.get_just_pressed().next().is_some()
        {
            controls::plan(&mut scene, &mut planner, click, &mut mouse, &mut keys,
                hover_pt, ui_captured, no_mods);
        }
        return;
    }

    if let Some(Act::Tool(tool @ controls::Tool::Route { .. })) = click {
        mining_regions::take_map_cursor(
            mining.as_deref_mut(), geo.as_deref_mut(), panel.as_deref_mut(),
        );
        planner.clear();
        planner.active = true;
        planner.tool = tool;
        scene.notice = controls::instruction(&planner).into();
        return;
    }
    let tuning = scene.sim.rail_tuning().clone();

    // Outside track planner: live railway operational controls!
    let selected = edit.battle_selected_ids(&scene.sim);
    let selected_depot_lanes: Option<u8> = selected.iter().find_map(|&uid| {
        let u = scene.sim.units.get(uid)?;
        if !u.status.alive || u.kind != RangeUnitKind::RailDepot || !scene.sim.allied(uid) {
            return None;
        }
        scene
            .sim
            .rails
            .as_ref()
            .and_then(|r| r.depots.iter().find(|d| d.unit_id == uid).map(|d| d.lanes))
            .or_else(|| {
                scene.sim.published_rail.as_ref().and_then(|pr| {
                    pr.depots.iter().find(|d| d.unit_id == uid).map(|d| d.lanes)
                })
            })
    });
    // Adjust RailDepot build width (`[`/`]`) and flatbed length slots (`Shift+[/]`, `P0-10`, `P1-12`).
    if let Some(max_depot_lanes) = selected_depot_lanes {
        let width_key = if no_mods && keys.just_pressed(KeyCode::BracketLeft) {
            keys.reset(KeyCode::BracketLeft);
            Some(-1)
        } else if no_mods && keys.just_pressed(KeyCode::BracketRight) {
            keys.reset(KeyCode::BracketRight);
            Some(1)
        } else { None };
        let action = click.or_else(|| width_key.map(|n| if shift { Act::Length(n) } else { Act::Width(n) }));
        match action {
            Some(Act::Width(n)) => {
                let cur = planner.depot_lanes_override.unwrap_or(max_depot_lanes)
                    .clamp(1, max_depot_lanes.max(1));
                let next = cur.saturating_add_signed(n).clamp(1, max_depot_lanes.max(1));
                planner.depot_lanes_override = Some(next);
                scene.notice = format!("Ширина сборки · {next} из {max_depot_lanes} пут.");
                return;
            }
            Some(Act::Length(n)) => {
                planner.adjust_depot_slots(n);
                scene.notice = format!("Длина платформы · {} м", planner.depot_len_slots * 6);
                return;
            }
            Some(Act::Separate) => {
                planner.separate_train = !planner.separate_train;
                scene.notice = if planner.separate_train { "Каждый заказ создаст новый состав" }
                    else { "Сцепка со стоящим составом подходящей ширины" }.into();
                return;
            }
            _ => {}
        }
    }

    let selected_train = selected.iter().find_map(|&uid| {
        scene
            .sim
            .units
            .get(uid)
            .filter(|u| u.status.alive && (u.kind.rail_car() || scene.sim.is_mounted_on_rail(uid)))
            .and_then(|_| scene.sim.consist_of(uid))
    });
    let pure_rail_selection = !selected.is_empty()
        && selected.iter().all(|&uid| {
            scene.sim.units.get(uid).is_some_and(|u| {
                u.kind.rail_car() || scene.sim.is_mounted_on_rail(uid)
            })
        });

    // RMB (`Shift+RMB`) on/near a railway edge dispatches or appends a shuttle stop (`P1-15`),
    // OR mounts a selected mountable building onto a clicked allied `RailDeck`!
    if !ui_captured
        && !placing_building
        && !ground_mode
        && mouse.just_pressed(MouseButton::Right)
    {
        if let Some(p) = hover_pt {
            // Never intercept RMB attack orders when hovering an enemy unit!
            let enemy_hovered = scene.sim.units.iter().enumerate().any(|(uid, u)| {
                if !u.status.alive || scene.sim.allied(uid) {
                    return false;
                }
                let dx = i64::from(u.motion.pos[0].to_int_trunc() - p[0]);
                let dz = i64::from(u.motion.pos[2].to_int_trunc() - p[2]);
                dx * dx + dz * dz <= 48 * 48
            });
            if !enemy_hovered {
                let mountable_sel = selected.iter().copied().find(|&uid| {
                    scene.sim.units.get(uid).is_some_and(|u| {
                        u.status.alive
                            && scene.sim.allied(uid)
                            && u.kind.mountable_on_deck()
                            && !scene.sim.is_mounted_on_rail(uid)
                            && !scene.sim.unit_under_construction(uid)
                    })
                });
                if let Some(b_uid) = mountable_sel {
                    if let Some((deck_uid, offset)) =
                        find_target_deck_and_slot(&scene.sim, b_uid, p, 48)
                    {
                            let b_kind = scene.sim.units[b_uid].kind;
                            let out = scene.sim.execute_command(Command::MountOnRailDeck {
                                deck: deck_uid,
                                building: b_uid,
                                offset,
                                yaw: 0,
                            });
                            scene.notice = if out.accepted() {
                                format!(
                                    "{} смонтирован на платформу #{}",
                                    crate::unit_names::names(b_kind).full,
                                    deck_uid + 1
                                )
                            } else {
                                "Не удалось смонтировать: остановите состав и проверьте слот/габарит".into()
                            };
                            mouse.reset(MouseButton::Right);
                        return;
                    }
                }
                if pure_rail_selection {
                    if let Some(train) = selected_train {
                        if let Some(notice) = controls::dispatch(&mut scene.sim, train, p, shift) {
                            scene.notice = notice;
                            mouse.reset(MouseButton::Right);
                            return;
                        }
                    }
                }
            }
        }
    }

    // `KeyM`: ONLY intercept when ALL selected units are stationary mountable emplacements
    // (NEVER steals `M` Move from mobile `KupelT4`/`PryahaT4` or mixed armies, `P1-18`)!
    let all_stationary_mountable = !selected.is_empty()
        && selected.iter().all(|&uid| {
            scene.sim.units.get(uid).is_some_and(|u| {
                u.status.alive
                    && scene.sim.allied(uid)
                    && u.kind.emplacement()
                    && u.kind.mountable_on_deck()
                    && !scene.sim.is_mounted_on_rail(uid)
                    && !scene.sim.unit_under_construction(uid)
            })
        });
    if scene.sim.battle_mode() && all_stationary_mountable
        && (click == Some(Act::Mount) || (no_mods && keys.just_pressed(KeyCode::KeyM)))
    {
        let b_uid = selected[0];
        let bu = &scene.sim.units[b_uid];
        let b_origin = bu.motion.pos.map(Fx::to_int_trunc);
        if let Some((deck_uid, offset)) =
            find_target_deck_and_slot(&scene.sim, b_uid, b_origin, tuning.mount_reach_cells)
        {
            let b_kind = scene.sim.units[b_uid].kind;
            let out = scene.sim.execute_command(Command::MountOnRailDeck {
                deck: deck_uid,
                building: b_uid,
                offset,
                yaw: 0,
            });
            scene.notice = if out.accepted() {
                format!(
                    "{} смонтирован на платформу #{}",
                    crate::unit_names::names(b_kind).full,
                    deck_uid + 1
                )
            } else {
                "Не удалось смонтировать: остановите состав и проверьте слот/габарит".into()
            };
            keys.reset(KeyCode::KeyM);
            return;
        }
    }

    if click == Some(Act::Mount) {
        scene.notice = "Выберите один цех и подведите свободную платформу ближе".into();
        return;
    }

    // The short depot and mobile factory menus do not bind U. Alt+U
    // remains explicit when a longer catalogue owns this recipe slot.
    let slot_used = match catalog_ctx {
        construction::Context::Hidden => false,
        construction::Context::Factory(id) => !scene.sim.units.get(id).is_some_and(|u| {
            matches!(u.kind, RangeUnitKind::RailDepot | RangeUnitKind::RailFieldFactory)
        }),
        _ => true,
    };
    if unmount && !placing_building && (click == Some(Act::Unmount) || unmount_shortcut(ctrl, alt, slot_used)) {
        if let Some(b_uid) = selected.iter().copied().find(|&uid| {
            scene.sim.units.get(uid).is_some_and(|u| {
                u.status.alive && scene.sim.allied(uid) && scene.sim.is_mounted_on_rail(uid)
            })
        }) {
            let b_kind = scene.sim.units[b_uid].kind;
            let out = scene
                .sim
                .execute_command(Command::UnmountFromRailDeck { building: b_uid });
            scene.notice = if out.accepted() {
                format!("{} снят с платформы на грунт", crate::unit_names::names(b_kind).full)
            } else {
                "Не удалось снять с платформы: остановите состав и освободите площадку рядом".into()
            };
            keys.reset(KeyCode::KeyU);
            return;
        }
    }

    // Buttons and K use the same preflight and only submit a valid pair.
    if coupler {
        keys.reset(KeyCode::KeyK);
        let Some(lead) = selected_train else {
            scene.notice = "Выберите свой состав".into();
            return;
        };
        if uncouple {
            let out = scene.sim.execute_command(Command::UncoupleTrain { train: lead });
            scene.notice = if out.accepted() {
                format!("Хвостовой вагон отцеплен от состава #{lead}")
            } else {
                "Остановите состав. Освободите место у хвоста".into()
            };
            return;
        }
        let mut partners = selected.iter().filter_map(|&uid| scene.sim.consist_of(uid))
            .filter(|&tid| tid != lead).collect::<Vec<_>>();
        partners.sort_unstable();
        partners.dedup();
        scene.notice = match scene.sim.rail_coupling_preview(lead, &partners) {
            Err(issue) => controls::coupling_hint(issue).into(),
            Ok(rear) => {
                let out = scene.sim.execute_command(Command::CoupleTrains { lead, rear });
                if out.accepted() {
                    format!("Составы #{lead} и #{rear} сцеплены")
                } else {
                    "Команда сцепки отклонена".into()
                }
            }
        };
        return;
    }

    // `KeyL` toggles a selected `RailLoader` between `LoadToTrain` and `UnloadFromTrain`.
    if click == Some(Act::Loader) || (no_mods && keys.just_pressed(KeyCode::KeyL)) {
        if let Some(loader_uid) = selected.iter().copied().find(|&uid| {
            scene.sim.units.get(uid).is_some_and(|u| {
                u.status.alive && scene.sim.allied(uid) && u.kind == RangeUnitKind::RailLoader
            })
        }) {
            let replica_prev_mode = if scene.sim.rails.is_none() {
                scene
                    .sim
                    .published_rail
                    .as_ref()
                    .and_then(|pr| pr.loaders.iter().find(|l| l.unit_id == loader_uid))
                    .map(|l| l.mode)
            } else {
                None
            };
            let out = scene
                .sim
                .execute_command(Command::ToggleRailLoaderMode { loader: loader_uid });
            if out.accepted() {
                let next_mode = scene
                    .sim
                    .rails
                    .as_ref()
                    .and_then(|r| r.loaders.iter().find(|l| l.unit_id == loader_uid))
                    .map(|l| l.mode)
                    .or_else(|| {
                        replica_prev_mode.map(|m| match m {
                            sim_core::blast::rail::LoaderMode::LoadToTrain => {
                                sim_core::blast::rail::LoaderMode::UnloadFromTrain
                            }
                            sim_core::blast::rail::LoaderMode::UnloadFromTrain => {
                                sim_core::blast::rail::LoaderMode::LoadToTrain
                            }
                        })
                    });
                let mode_str = match next_mode {
                    Some(sim_core::blast::rail::LoaderMode::LoadToTrain) => "Погрузка → состав",
                    Some(sim_core::blast::rail::LoaderMode::UnloadFromTrain) => "Выгрузка → склад",
                    None => "Режим переключён",
                };
                scene.notice = format!("Погрузчик #{} · {mode_str}", loader_uid + 1);
            } else {
                scene.notice = "Проверьте подключение погрузчика к пути".into();
            }
            keys.reset(KeyCode::KeyL);
            return;
        }
        if !placing_building && scene.sim.battle_mode() {
            scene.notice = "Для смены режима выберите ж/д погрузчик".into();
            keys.reset(KeyCode::KeyL);
            return;
        }
    }

    // `KeyT` near a junction toggles switch branch (only when hovering a real rail junction
    // and no construction catalogue is open to use `T` as a recipe slot hotkey).
    if switch && !catalog_open {
        if let Some(node) = hover_pt.and_then(|p| nearest_junction_node(&scene.sim, p, 120)) {
            let out = scene
                .sim
                .execute_command(Command::ToggleRailSwitch { node, branch: None });
            scene.notice = if out.accepted() {
                format!("Стрелка #{node} переведена. Заданный маршрут имеет приоритет")
            } else {
                format!("Стрелка #{node} заблокирована проходящим составом")
            };
            keys.reset(KeyCode::KeyT);
            return;
        }
    }

    // `KeyB` on a selected train with a `RailBorer` toggles horizontal tunnel boring.
    if click == Some(Act::Bore) || (no_mods && keys.just_pressed(KeyCode::KeyB)) {
        if let Some(train) = selected_train {
            let (has_borer, currently_boring) = if let Some(r) = scene.sim.rails.as_ref() {
                r.trains
                    .get(usize::from(train))
                    .and_then(|t| t.as_ref())
                    .map_or((false, false), |t| {
                        let has = t.cars.iter().any(|c| {
                            scene
                                .sim
                                .units
                                .get(c.unit_id)
                                .is_some_and(|u| u.kind == RangeUnitKind::RailBorer)
                        });
                        (has, t.state == TrainState::Boring)
                    })
            } else if let Some(pr) = scene.sim.published_rail.as_ref() {
                pr.trains
                    .iter()
                    .find(|t| t.id == train)
                    .map_or((false, false), |t| {
                        let has = t.car_units.iter().any(|&uid| {
                            scene
                                .sim
                                .units
                                .get(uid)
                                .is_some_and(|u| u.kind == RangeUnitKind::RailBorer)
                        });
                        (has, t.state == TrainState::Boring)
                    })
            } else {
                (false, false)
            };
            if has_borer {
                let enable = !currently_boring;
                let out = scene
                    .sim
                    .execute_command(Command::ToggleRailBore { train, enabled: enable });
                if out.accepted() {
                    scene.notice = if enable {
                        format!("Состав #{train}: проходка туннеля включена")
                    } else {
                        format!("Состав #{train}: проходка туннеля остановлена")
                    };
                } else {
                    scene.notice = format!(
                        "Состав #{train}: нельзя переключить проходку (красный сигнал или сход)"
                    );
                }
                keys.reset(KeyCode::KeyB);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn assert_strictly_outward_winding(buf: &RawTriBuf, label: &str) {
        assert!(!buf.indices.is_empty(), "{label} emitted zero triangles");
        for tri in buf.indices.chunks_exact(3) {
            let v0 = Vec3::from_array(buf.positions[tri[0] as usize]);
            let v1 = Vec3::from_array(buf.positions[tri[1] as usize]);
            let v2 = Vec3::from_array(buf.positions[tri[2] as usize]);
            let n = Vec3::from_array(buf.normals[tri[0] as usize]);
            let geo = (v1 - v0).cross(v2 - v0);
            assert!(
                geo.dot(n) > 0.0,
                "{label}: inverted/backface-culled triangle! geo={geo:?} vs stored normal={n:?}"
            );
        }
    }

    #[test]
    fn only_solid_rail_batches_enter_reflections_and_follow_the_rebuilt_extent() {
        use bevy::camera::primitives::Aabb;
        let mut world = bevy::prelude::World::new();
        let mut images = Assets::default();
        let mut meshes = Assets::default();
        let mut materials = Assets::default();
        let mut state = RailRenderState::default();
        ensure_rail_entities(
            &mut images, true, &mut world.commands(), &mut meshes, &mut materials, &mut state,
        );
        world.flush();
        // Check the actual rendered owners, not only a separately decoded
        // reference material. Handles must survive subsequent mesh swaps.
        let bed_handle = world.get::<MeshMaterial3d<StandardMaterial>>(
            state.bed_entity.unwrap(),
        ).unwrap();
        let concrete = materials.get(&bed_handle.0).unwrap();
        assert!(concrete.base_color_texture.is_some());
        assert!(concrete.normal_map_texture.is_some());
        assert!(concrete.metallic_roughness_texture.is_some());
        assert_eq!(concrete.occlusion_texture, concrete.metallic_roughness_texture);
        let steel_handle = world.get::<MeshMaterial3d<StandardMaterial>>(
            state.steel_entity.unwrap(),
        ).unwrap();
        let head = materials.get(&steel_handle.0).unwrap();
        let polish = images.get(head.metallic_roughness_texture.as_ref().unwrap()).unwrap();
        assert_eq!((polish.width(), polish.height()), (16, 2));
        let texels = polish.data.as_deref().expect("steel finish before GPU upload");
        assert_eq!(texels.len(), 16 * 2 * 4);
        let crown = &texels[6 * 4..7 * 4];
        let web = &texels[22 * 4..23 * 4];
        assert!(crown[1] < web[1] && crown[2] > web[2],
            "rolling contact must be smoother and more metallic than the oxidized rail web");
        for owner in [state.bed_entity, state.steel_entity] {
            assert!(world.get::<reflectors::Structure>(owner.unwrap()).is_some());
            assert!(world.get::<reflectors::Secondary>(owner.unwrap()).is_some());
        }
        for owner in [state.preview_entity, state.xray_entity, state.signal_entity] {
            assert!(world.get::<reflectors::Structure>(owner.unwrap()).is_none());
            assert!(world.get::<reflectors::Secondary>(owner.unwrap()).is_none());
        }
        let e = state.bed_entity.unwrap();
        for x in [5000., 400., -1.] {
            let mut bed = RawTriBuf { finish: finish::Finish::Bed, ..default() };
            if x > 0. {
                bed.push_box(Vec3::new(x, 30., 4000.), Vec3::new(35., 4., 16.), [1.;4]);
            }
            set_mesh_and_vis(
                &mut world.commands(), &mut meshes, Some(e), state.bed_mesh.as_ref(), &bed,
            );
            world.flush();
            if x > 0. {
                let bounds = world.get::<Aabb>(e).unwrap();
                assert_eq!([bounds.center.x, bounds.center.z], [x, 4000.]);
                assert_eq!(world.get::<Visibility>(e), Some(&Visibility::Visible));
                let mesh = meshes.get(state.bed_mesh.as_ref().unwrap()).unwrap();
                assert!(render::gas::water_rays::Surface::read(mesh).is_some());
            } else {
                assert_eq!(world.get::<Visibility>(e), Some(&Visibility::Hidden));
                assert!(world.get::<Aabb>(e).is_none());
            }
        }
    }

    #[test]
    fn rail_beam_and_box_winding_is_strictly_outward() {
        let mut buf = RawTriBuf::default();
        // Forward +X with fx::rail right = +Z.
        buf.push_beam_tapered(
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(40.0, 16.0, 0.0),
            Vec3::Z,
            Vec3::Z,
            Vec3::Y,
            12.0,
            4.0,
            [1.0; 4],
            true,
        );
        // Forward +Z with fx::rail right = -X.
        buf.push_beam_tapered(
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(0.0, 16.0, 40.0),
            -Vec3::X,
            -Vec3::X,
            Vec3::Y,
            12.0,
            4.0,
            [1.0; 4],
            true,
        );
        // Even if a caller passes inverted right, push_beam_tapered must self-correct to outward CCW!
        buf.push_beam_tapered(
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(40.0, 16.0, 0.0),
            -Vec3::Z,
            -Vec3::Z,
            Vec3::Y,
            12.0,
            4.0,
            [1.0; 4],
            true,
        );
        buf.push_box(Vec3::new(10.0, 20.0, 10.0), Vec3::splat(3.0), [1.0; 4]);
        assert_strictly_outward_winding(&buf, "push_beam_tapered + push_box");
    }

    #[test]
    fn rail_planner_waybed_keeps_contact_and_budget_across_all_lanes() {
        use bevy::mesh::VertexAttributeValues;
        let ground = |_: i32, _: i32, _: i32| 32.0f32;
        for lanes in 1..=MAX_RAIL_LANES {
            let sec = PublishedRailSection {
                id: 0, edge: 0, lanes, allied: true, kind: SectionKind::Surface,
                state: SectionState::Operational, reserved_mask: 0, build_permille: 1000,
                trench_depth: 0, has_roof: false, s0_cells: 0, s1_cells: 16,
                sample_stride_cells: 16, bbox_xz: [100, 20, 116, 380],
                samples: vec![([100, 32, 200], [0, 0, 1000]), ([116, 32, 200], [0, 0, 1000])],
            };
            let mut bed = RawTriBuf { finish: finish::Finish::Bed, ..default() };
            let mut steel = RawTriBuf { finish: finish::Finish::Steel, ..default() };
            let mut signals = RawTriBuf::default();
            let mut xray = RawTriBuf::default();
            build_section_geometry(&sec, None, 40., &ground, &mut bed, &mut steel, &mut signals, &mut xray);
            let n = usize::from(lanes);
            // Four slab quads, one joint and a separate 24-vertex mast.
            // A pair of heads, one sleeper and four clamps per lane.
            assert_eq!(bed.positions.len() + steel.positions.len(), 20 + 24 + n * 68);
            assert_eq!(bed.indices.len() + steel.indices.len(), 3 * (10 + 12 + n * 38));
            assert!(xray.is_empty());
            for (buf, mast) in [(&bed, 0), (&steel, 24)] {
                assert_strictly_outward_winding(buf, "slab, sleeper, head and clamps");
                assert_eq!(buf.positions.len(), buf.colors.len());
                assert_eq!(buf.positions.len(), buf.normals.len());
                assert!(buf.positions[..buf.positions.len() - mast].iter().all(|&[x, y, z]| {
                    (100.0..=116.0).contains(&x) && (32.0..=34.001).contains(&y)
                        && (z - 200.).abs() <= 20. * n as f32 + 3.001
                }));
            }
            let mesh = steel.into_mesh();
            let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else { panic!("missing steel UV") };
            let mut crowns = 0;
            let mut clips = 0;
            for (i, &[_, y, _]) in steel.positions.iter().enumerate() {
                if steel.colors[i] == finish::RUNNING && steel.normals[i][1] > 0.95 {
                    assert!((y - 34.).abs() < 0.001);
                    assert_eq!(uv[i][0] * 16., [0.5, 12.5, 12.5, 0.5][crowns % 4]);
                    crowns += 1;
                }
                if i < n * 48 && i % 48 >= 24 {
                    // The existing crossing apron ends at cy + 1.75.
                    assert!(y > 33.25 && y < 33.75);
                    clips += 1;
                }
            }
            assert_eq!(crowns, n * 8);
            assert_eq!(clips, n * 24);
            assert!(bed.positions.iter().any(|p| (p[1] - 32.).abs() < 0.001));
            let mesh = bed.into_mesh();
            let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else { panic!("missing bed UV") };
            assert!((uv[3][0] - uv[0][0] - 16. / 36.).abs() < 1e-5);
            assert!(mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT));
        }
    }

    #[test]
    fn rail_planner_waybed_short_end_respects_damage_and_diagnostic_states() {
        let mut sec = PublishedRailSection {
            id: 0, edge: 0, lanes: 1, allied: true, kind: SectionKind::Surface,
            state: SectionState::Operational, reserved_mask: 0, build_permille: 1000,
            trench_depth: 0, has_roof: false, s0_cells: 0, s1_cells: 2,
            sample_stride_cells: 16, bbox_xz: [100, 170, 102, 230],
            samples: vec![([102, 32, 200], [0, 0, -1000]), ([100, 32, 200], [0, 0, -1000])],
        };
        let build = |s: &PublishedRailSection| {
            let mut bed = RawTriBuf::default();
            let mut steel = RawTriBuf::default();
            build_section_geometry(
                s, None, 40., &|_, _, _| 32., &mut bed, &mut steel,
                &mut RawTriBuf::default(), &mut RawTriBuf::default(),
            );
            (bed, steel)
        };
        let (bed, steel) = build(&sec);
        assert_strictly_outward_winding(&bed, "short reverse deck");
        assert_strictly_outward_winding(&steel, "short reverse head");
        assert_eq!(bed.positions.len(), 16);
        assert_eq!(steel.positions.len(), 24 + 24);
        assert!(bed.positions.iter().chain(&steel.positions[..24])
            .all(|p| (100.0..=102.0).contains(&p[0])));
        for (state, expected) in [
            (SectionState::Broken, [0.42, 0.16, 0.14, 1.]),
            (SectionState::Damaged, [0.48, 0.36, 0.22, 1.]),
            (SectionState::Flooded, [0.18, 0.34, 0.44, 1.]),
            (SectionState::Planned, [0.28, 0.42, 0.48, 0.72]),
            (SectionState::Building, [0.28, 0.42, 0.48, 0.72]),
        ] {
            sec.state = state;
            let (bed, steel) = build(&sec);
            assert_eq!(bed.colors[0], expected);
            assert!(!steel.colors.contains(&finish::RUNNING));
        }
    }

    #[test]
    fn rail_mesh_builder_supports_one_to_eight_lanes_tunnels_only_xray_and_bridges() {
        let ground = |_: i32, _: i32, _: i32| 16.0f32;
        for lanes in 1..=MAX_RAIL_LANES {
            let tunnel = PublishedRailSection {
                id: 0,
                edge: 0,
                lanes,
                allied: true,
                kind: SectionKind::Tunnel,
                state: SectionState::Operational,
                reserved_mask: 1,
                build_permille: 1000,
                trench_depth: 0,
                has_roof: true,
                s0_cells: 0,
                s1_cells: 160,
                sample_stride_cells: 16,
                bbox_xz: [100, 160, 260, 240],
                samples: vec![([100, 16, 200], [0, 0, 1000]), ([260, 16, 200], [0, 0, 1000])],
            };
            let mut bed = RawTriBuf::default();
            let mut steel = RawTriBuf::default();
            let mut signals = RawTriBuf::default();
            let mut xray = RawTriBuf::default();
            build_section_geometry(&tunnel, None, 40.0, &ground, &mut bed, &mut steel, &mut signals, &mut xray);
            assert_strictly_outward_winding(&bed, "tunnel bed");
            assert_strictly_outward_winding(&steel, "tunnel steel");
            assert_strictly_outward_winding(&signals, "tunnel signals");
            assert_strictly_outward_winding(&xray, "tunnel xray");
        }

        // Open Trench must NOT emit x-ray geometry (only roofed Tunnels do!).
        let trench = PublishedRailSection {
            id: 1,
            edge: 0,
            lanes: 2,
            allied: true,
            kind: SectionKind::Trench,
            state: SectionState::Operational,
            reserved_mask: 0,
            build_permille: 1000,
            trench_depth: 24,
            has_roof: false,
            s0_cells: 0,
            s1_cells: 160,
            sample_stride_cells: 16,
            bbox_xz: [100, 160, 260, 240],
            samples: vec![([100, 16, 200], [0, 0, 1000]), ([260, 16, 200], [0, 0, 1000])],
        };
        let mut bed = RawTriBuf::default();
        let mut steel = RawTriBuf::default();
        let mut signals = RawTriBuf::default();
        let mut xray = RawTriBuf::default();
        build_section_geometry(&trench, None, 40.0, &ground, &mut bed, &mut steel, &mut signals, &mut xray);
        assert!(xray.is_empty(), "open Trench must not emit underground x-ray overlay");
        assert_strictly_outward_winding(&bed, "trench bed");
        assert_strictly_outward_winding(&steel, "trench steel");

        // Elevated bridge over a deep canyon must extend piers all the way down to ground_y=8.
        let canyon_ground = |_: i32, pier_top_i: i32, _: i32| {
            assert_eq!(pier_top_i, 42);
            8.0f32
        };
        let bridge = PublishedRailSection {
            id: 2,
            edge: 0,
            lanes: 1,
            allied: true,
            kind: SectionKind::Bridge,
            state: SectionState::Operational,
            reserved_mask: 0,
            build_permille: 1000,
            trench_depth: 0,
            has_roof: false,
            s0_cells: 0,
            s1_cells: 160,
            sample_stride_cells: 16,
            bbox_xz: [100, 160, 260, 240],
            samples: vec![([100, 50, 200], [0, 0, 1000]), ([260, 50, 200], [0, 0, 1000])],
        };
        let mut b_bed = RawTriBuf::default();
        let mut b_steel = RawTriBuf::default();
        let mut b_sig = RawTriBuf::default();
        let mut b_xray = RawTriBuf::default();
        build_section_geometry(&bridge, None, 40.0, &canyon_ground, &mut b_bed, &mut b_steel, &mut b_sig, &mut b_xray);
        assert_strictly_outward_winding(&b_bed, "bridge bed + piers");
        assert_strictly_outward_winding(&b_steel, "bridge steel girders");
        let min_pier_y = b_bed.positions.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        assert!(
            min_pier_y <= 8.5,
            "bridge pier must reach canyon floor (y=8), got min_y={min_pier_y}"
        );
    }

    #[test]
    fn nearest_track_edge_s_replica_matches_authoritative_stride_16() {
        let mut sim = BlastRange::new(config(false, false));
        sim.rails = None;
        let mut published = PublishedRail::default();
        published.sections = vec![PublishedRailSection {
                id: 0,
                edge: 3,
                lanes: 2,
                allied: true,
                kind: SectionKind::Surface,
                state: SectionState::Operational,
                reserved_mask: 0,
                build_permille: 1000,
                trench_depth: 0,
                has_roof: false,
                s0_cells: 160,
                s1_cells: 320,
                sample_stride_cells: 16,
                bbox_xz: [260, 160, 308, 240],
                samples: vec![
                    ([260, 16, 200], [0, 0, 1000]),
                    ([276, 16, 200], [0, 0, 1000]),
                    ([292, 16, 200], [0, 0, 1000]),
                    ([308, 16, 200], [0, 0, 1000]),
                ],
            }];
        sim.published_rail = Some(published);
        assert_eq!(nearest_track_edge_s(&sim, [308, 16, 200], 64), Some((3, 208)));
        assert_eq!(nearest_track_edge_s(&sim, [260, 16, 200], 64), Some((3, 160)));
    }

    #[test]
    fn railway_and_mining_claim_the_world_pointer_exclusively() {
        let mut mining = mining_regions::ToolState::default();
        let mut geo = geo_scan::GeoScanState::default();
        mining.active_tool = true;
        mining.drag_anchor = Some([101, 129]);
        mining.selected_region = Some(6);
        geo.pending_deploy = Some([42, 256]);
        assert!(placing_mining_tool(Some(&mining), Some(&geo)));
        mining_regions::take_map_cursor(Some(&mut mining), Some(&mut geo), None);
        assert!(mining.drag_anchor.is_none());
        assert!(!placing_mining_tool(Some(&mining), Some(&geo)));
        assert_eq!(mining.selected_region, Some(6));
        assert_eq!(geo.pending_deploy, Some([42, 256]));

        let mut app = App::new();
        app.insert_resource(mining)
            .insert_resource(geo)
            .init_resource::<RailRenderState>()
            .init_resource::<RailPlanner>()
            .add_systems(Update, reset_rail_planner_when_inactive);
        for use_quarry in [false, true] {
            let world = app.world_mut();
            world.resource_mut::<geo_scan::GeoScanState>().placing_beacon = !use_quarry;
            world.resource_mut::<mining_regions::ToolState>().active_tool = use_quarry;
            let mut planner = world.resource_mut::<RailPlanner>();
            planner.active = true;
            planner.lanes = 3;
            planner.waypoints.push([100, 16, 200]);
            planner.hover = Some([200, 16, 200]);
            app.update();
            let planner = app.world().resource::<RailPlanner>();
            assert!(!planner.active && planner.waypoints.is_empty() && planner.hover.is_none());
            assert_eq!(planner.lanes, 3, "the depot must keep the chosen deck width");
        }
    }

    #[test]
    fn rail_planner_validates_grade_and_scales_cost_with_lanes() {
        let tuning = RailTuning::stock();
        let mut p = RailPlanner::default();
        p.active = true;
        p.lanes = 1;
        p.waypoints = vec![[100, 16, 200], [420, 16, 200]];
        let pts = p.evaluate_preview(&tuning);
        assert!(p.valid && pts.len() >= 2);
        let cost_1 = p.est_cost_iu;

        p.lanes = 3;
        let _ = p.evaluate_preview(&tuning);
        assert!(p.valid);
        assert_eq!(p.est_cost_iu, cost_1 * 3);

        // Steep 50% grade must be rejected.
        p.waypoints = vec![[100, 16, 200], [200, 66, 200]];
        let _ = p.evaluate_preview(&tuning);
        assert!(!p.valid);

        // Unbored solid rock along the corridor must be rejected (`P1-3`), and outer-lane rock
        // must reject a 3-lane track even when the 1-lane centerline tunnel is bored!
        let ws = [2048, 256, 2048];
        p.lanes = 1;
        p.waypoints = vec![[100, 16, 200], [420, 16, 200]];
        let pts_rock = p.evaluate_preview_with_world(
            ws,
            &tuning,
            |_, y, _| y,
            |x, y, _| (120..=300).contains(&x) && y >= 20,
        );
        assert!(!p.valid, "unbored rock must invalidate planner preview");
        assert!(!pts_rock.is_empty(), "red preview ribbon should still render");
        // Clear centreline, rock inside one of the two outer lanes.
        p.lanes = 2;
        let _ = p.evaluate_preview_with_world(ws, &tuning, |_, y, _| y,
            |x, y, z| (200..=260).contains(&x) && y >= 20 && z > 210);
        assert!(!p.valid);
        p.lanes = 1;

        // 1-lane bored tunnel (|z - 200| <= 16 open, solid outside) passes for 1 lane, fails for 3 lanes.
        let tunnel_1lane = |x: i32, y: i32, z: i32| (120..=360).contains(&x) && y >= 20 && (z - 200).abs() > 16;
        p.lanes = 1;
        let _ = p.evaluate_preview_with_world(ws, &tuning, |_, y, _| y, tunnel_1lane);
        assert!(p.valid, "1-lane track must fit inside a 1-lane bored tunnel");
        p.lanes = 3;
        let _ = p.evaluate_preview_with_world(ws, &tuning, |_, y, _| y, tunnel_1lane);
        assert!(!p.valid, "3-lane track must reject solid rock in outer lanes");

        // Elevated bridge span must price at exact server `len * lanes * bridge_cost_iu_per_lane_cell` (`P2-1`).
        p.lanes = 1;
        let mut custom_tuning = tuning.clone();
        custom_tuning.track_cost_iu_per_lane_cell = 100;
        custom_tuning.bridge_cost_iu_per_lane_cell = 500;
        let _ = p.evaluate_preview_with_world(ws, &custom_tuning, |_, _, _| 0, |_, _, _| false);
        assert!(p.valid);
        assert_eq!(p.est_cost_iu, 320 * 500, "bridge preview must match server exact price without pier double-counting");
        custom_tuning.bridge_cost_iu_per_lane_cell = 1000;
        let _ = p.evaluate_preview_with_world(ws, &custom_tuning, |_, _, _| 0, |_, _, _| false);
        assert!(p.valid);
        assert_eq!(p.est_cost_iu, 320 * 1000);
        // A single airborne probe at an abutment needs the whole first
        // section. At the shared endpoint both sections need support.
        for (gap_x, expected) in [(99, 320 * 100), (100, 160 * (1000 + 100)), (260, 320 * 1000)] {
            let _ = p.evaluate_preview_with_world(ws, &custom_tuning,
                |x, y, _| if x == gap_x { 0 } else { y }, |_, _, _| false);
            assert!(p.valid);
            assert_eq!(p.est_cost_iu, expected);
        }
        p.lanes = 3;
        let clearance = custom_tuning.bridge_min_clearance_cells;
        // A one-cell void at the first interior chord of an outer lane.
        // Cell 107 must not be sampled in place of 108, even on reversed runs.
        for along_x in [true, false] {
            for reverse in [false, true] {
                p.waypoints = if along_x {
                    vec![[100, 16, 200], [420, 16, 200]]
                } else {
                    vec![[200, 16, 100], [200, 16, 420]]
                };
                if reverse {
                    p.waypoints.reverse();
                }
                for (gap, depth, expected) in [
                    (107, clearance, 320 * 100),
                    (108, clearance - 1, 320 * 100),
                    (108, clearance, 160 * (1000 + 100)),
                ] {
                    p.evaluate_preview_with_world(ws, &custom_tuning, |x, y, z| {
                        let (s, cross) = if along_x { (x, z) } else { (z, x) };
                        if s == gap && cross > 200 { y - depth } else { y }
                    }, |_, _, _| false);
                    assert!(p.valid);
                    assert_eq!(p.est_cost_iu, expected * 3, "x={along_x} rev={reverse} s={gap}");
                }
            }
        }
    }

    #[test]
    fn catalog_has_priority_for_u_unless_unmount_is_explicit() {
        assert!(unmount_shortcut(false, false, false));
        assert!(!unmount_shortcut(false, false, true));
        assert!(unmount_shortcut(false, true, true));
        assert!(!unmount_shortcut(true, false, true));
    }

    #[test]
    fn rail_deck_mouse_and_key_pick_reject_wrong_levels_and_invalid_coordinates() {
        assert_eq!(deck_distance([10, 0, 0], [13, 30, 4], 5), Some(25));
        assert_eq!(deck_distance([10, 0, 0], [13, 129, 4], 5), None);
        assert_eq!(deck_distance([i32::MIN; 3], [i32::MAX; 3], 360), None);
        assert_eq!(deck_distance([0; 3], [0, -128, 49], 48), None);
    }

    #[test]
    fn frontline_turnout_joins_the_published_diagonal_across_the_short_last_span() {
        // Use the authored line, not just idealised float samples. The last
        // incoming section is shorter than the switch at the bridge exit.
        let layout = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../data/range-rail-frontline.ron"
        ))
        .unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let pitch = sim.rail_tuning().lane_pitch_cells as f32;
        sim.set_replica_mode(true);
        let pr = sim.published_rail.as_ref().unwrap();
        let fork = pr
            .sections
            .iter()
            .find(|s| s.edge == 2 && s.s0_cells == 0)
            .unwrap();
        let plan = turnout::plan(pr, pitch);
        assert_eq!(plan.len(), 1);
        let mut indicators = RawTriBuf::default();
        turnout::draw_switch_arrows(pr, &mut indicators);
        assert_strictly_outward_winding(&indicators, "frontline switch across short approach");
        let curve = plan.get(&fork.id).expect("curve belongs to the branch");
        assert!(curve.replaces(0, fork.samples.len() - 1));
        assert!(!curve.replaces(3, fork.samples.len() - 1));
    }

    #[test]
    fn grass_rail_corridor_respects_deck_height_on_live_and_published_sections() {
        let mut layout = modding::range::RangeLayout::from_ron(
            include_str!("../../../../../data/range-cover.ron"),
        ).unwrap();
        layout.size = [768, 128, 768];
        layout.ground_level = 16;
        layout.units.clear();
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [16; 2];
        layout.clear_max = [752; 2];
        layout.rails = [200, 400, 600].map(|z| modding::rail::RangeRailLine {
            waypoints: vec![[100, 16, z], [260, 16, z]],
            lanes: 2, allied: true, prebuilt: true,
        }).to_vec();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let network = sim.rails.as_mut().unwrap();
        for sec in network.sections.iter_mut().flatten() {
            sec.kind = [SectionKind::Surface, SectionKind::Tunnel, SectionKind::Bridge][sec.edge as usize];
        }
        network.rebuild_derived_caches();
        let check = |sim: &BlastRange| {
            use super::super::grass::{on_rail_corridor, on_rail_corridor_at_y};
            assert!(on_rail_corridor(sim, 180, 200));
            assert!(!on_rail_corridor(sim, 180, 300));
            for z in [400, 600] {
                for (y, expected) in [(1, false), (2, true), (16, true), (30, true), (31, false)] {
                    assert_eq!(on_rail_corridor_at_y(sim, 180, y, z), expected, "y={y} z={z}");
                }
                assert!(!on_rail_corridor_at_y(sim, 180, 16, z + 64));
            }
        };
        check(&sim);
        sim.set_replica_mode(true);
        assert!(sim.rails.is_none() && sim.published_rail.is_some());
        check(&sim);
    }

    #[test]
    fn crossing_gates_keep_outward_winding_and_clear_track_centerline() {
        use sim_core::blast::rail::PublishedCrossing;
        for gate_closed in [false, true] {
            let mut pr = PublishedRail::default();
            pr.crossings.push(PublishedCrossing {
                pos: [300, 32, 400],
                tangent_milli: [1000, 0, 0],
                half_width: 48,
                gate_closed,
            });
            let mut sig = RawTriBuf::default();
            build_dynamic_signals(&pr, 40.0, &mut sig);
            assert!(!sig.is_empty());
            assert_strictly_outward_winding(
                &sig,
                if gate_closed { "crossing closed" } else { "crossing open" },
            );
            for pos in &sig.positions {
                assert!(
                    (pos[2] - 400.0).abs() >= 45.0,
                    "crossing barrier/beacon must stay on road shoulders (|dz|>=45), got z={} (closed={gate_closed})",
                    pos[2]
                );
            }
        }
    }

    #[test]
    fn drawer_blocked_rail_planner_still_cancels_and_hides_preview_on_escape() {
        let layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron"))
                .unwrap();
        let sim = BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let scene = Scene {
            generation: 0,
            sim,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 100,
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
        let mut app = App::new();
        let preview_entity = app.world_mut().spawn(Visibility::Visible).id();
        let mut render_state = RailRenderState::default();
        render_state.preview_entity = Some(preview_entity);
        let mut panel_res = panel::Panel::new(true, false);
        panel_res.drawer = 1; // Open drawer triggers controls_blocked(...)
        let mut planner = RailPlanner::default();
        planner.active = true;
        planner.waypoints.push([120, 16, 180]);
        planner.hover = Some([200, 16, 180]);

        app.insert_resource(scene)
            .insert_resource(Workshop::new(Some(layout), false))
            .insert_resource(panel_res)
            .insert_resource(render_state)
            .insert_resource(planner)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_systems(Update, handle_rail_planner_input);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();

        let planner = app.world().resource::<RailPlanner>();
        assert!(!planner.active && planner.waypoints.is_empty() && planner.hover.is_none());
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape));
        assert_eq!(
            *app.world().get::<Visibility>(preview_entity).unwrap(),
            Visibility::Hidden
        );
    }
}
