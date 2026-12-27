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

use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::Indices;
use bevy::render::render_resource::PrimitiveTopology;
use fx::{
    rail::{bake_chain, build_fillet_path, lane_center_offset},
    Fx,
};
use modding::rail::{RailTuning, MAX_RAIL_LANES};
use sim_core::blast::{
    battle::commands::Command,
    rail::{PublishedRail, PublishedRailSection, SectionKind, SectionState, TrainState},
};
use std::collections::BTreeMap;

const RAIL_GAUGE_HALF: f32 = 10.0; // 1.0 m half-gauge inside each 4.0 m lane
const RAIL_HEAD_W: f32 = 1.6;
const RAIL_HEAD_H: f32 = 1.4;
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
struct RailHopperMesh;

#[derive(Component)]
struct RailPlannerPreviewMesh;

/// Interactive multi-lane track planner state (toggleable tool for `Command::BuildRail`).
#[derive(Resource, Debug, Clone)]
pub struct RailPlanner {
    pub active: bool,
    pub lanes: u8,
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
    }

    /// Evaluate prospective track curve validity and approximate matter cost.
    #[cfg(test)]
    pub fn evaluate_preview(&mut self, tuning: &RailTuning) -> Vec<[f32; 3]> {
        self.evaluate_preview_with_world([2048, 256, 2048], tuning, |_, y, _| y, |_, _, _| false)
    }

    /// Full planner preview evaluation against live voxel terrain: shares the exact bounds,
    /// loop, turn radius, grade, and multi-lane headroom validator with `add_track_line` (`P1-3`),
    /// and prices bridges using `bridge_cost_iu_per_lane_cell` without double-counting piers (`P2-1`).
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
        if pts.len() < 2 {
            self.valid = false;
            self.reason = "Укажите минимум 2 точки пути (ЛКМ)";
            self.est_cost_iu = 0;
            return Vec::new();
        }
        for &wp in &pts {
            if wp[0] < 8
                || wp[1] < 4
                || wp[2] < 8
                || wp[0] >= world_size[0] as i32 - 8
                || wp[1] >= world_size[1] as i32 - 8
                || wp[2] >= world_size[2] as i32 - 8
            {
                self.valid = false;
                self.reason = "Точка пути вне границ карты";
                self.est_cost_iu = 0;
                return Vec::new();
            }
        }
        {
            let a = pts[0];
            let b = *pts.last().unwrap();
            let dx = i64::from(a[0] - b[0]);
            let dy = i64::from(a[1] - b[1]);
            let dz = i64::from(a[2] - b[2]);
            if dx * dx + dy * dy + dz * dz <= 24 * 24 {
                self.valid = false;
                self.reason = "Слишком короткий участок";
                self.est_cost_iu = 0;
                return Vec::new();
            }
        }
        let to_fx = |p: [i32; 3]| [Fx::from_int(p[0]), Fx::from_int(p[1]), Fx::from_int(p[2])];
        let min_r = Fx::from_int(tuning.min_turn_radius(self.lanes));
        let curves = if pts.len() == 2 {
            build_fillet_path(to_fx(pts[0]), None, to_fx(pts[1]), min_r, true)
        } else {
            build_fillet_path(to_fx(pts[0]), Some(to_fx(pts[1])), to_fx(pts[2]), min_r, true)
        };
        let Some(curves) = curves else {
            self.valid = false;
            self.reason = "Слишком крутой радиус поворота";
            self.est_cost_iu = 0;
            return Vec::new();
        };
        let (total_len, lut) = bake_chain(&curves, Fx::from_int(8));
        if total_len < Fx::from_int(16) || lut.len() < 2 {
            self.valid = false;
            self.reason = "Слишком короткий участок";
            self.est_cost_iu = 0;
            return Vec::new();
        }
        let max_grade = Fx::from_ratio(tuning.max_grade_permille as i32, 1000);
        if lut.iter().any(|s| s.tangent[1].abs() > max_grade) {
            self.valid = false;
            self.reason = "Слишком крутой уклон (>8%)";
            self.est_cost_iu = 0;
            return Vec::new();
        }
        // Reject tracks cutting through unbored solid rock using the exact multi-lane server check (`P1-3`).
        let headroom_clear = sim_core::blast::rail::check_track_headroom_clear(
            world_size,
            tuning,
            &lut,
            total_len,
            self.lanes,
            |x, y, z| solid_at(x as i32, y as i32, z as i32),
        );
        if !headroom_clear {
            self.valid = false;
            self.reason = "Скала на пути: пробурите туннель буром «Крот»";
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
        let mut bridge_samples = 0u64;
        for c in &lut {
            let x = c.pos[0].to_int_trunc();
            let y = c.pos[1].to_int_trunc();
            let z = c.pos[2].to_int_trunc();
            let gy = ground_y_at(x, y, z);
            if y.saturating_sub(gy) >= tuning.bridge_min_clearance_cells {
                bridge_samples += 1;
            }
        }
        self.valid = true;
        let len_cells = total_len.to_int_trunc().max(1) as u64;
        let bridge_len = bridge_samples.saturating_mul(8).min(len_cells);
        let surface_len = len_cells.saturating_sub(bridge_len);
        let base_cost = surface_len
            .saturating_mul(u64::from(self.lanes))
            .saturating_mul(tuning.track_cost_iu_per_lane_cell);
        let bridge_rate = tuning
            .bridge_cost_iu_per_lane_cell
            .max(tuning.track_cost_iu_per_lane_cell);
        // `bridge_cost_iu_per_lane_cell` already includes girders + piers on the server (`P2-1`).
        let bridge_extra = bridge_len
            .saturating_mul(u64::from(self.lanes))
            .saturating_mul(bridge_rate);
        self.reason = if bridge_samples > 0 {
            "Мост (опоры)"
        } else {
            "Путь корректен"
        };
        self.est_cost_iu = base_cost.saturating_add(bridge_extra);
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
        let lock_tag = if self.tunnel_plane_lock {
            " · ТУННЕЛЬ[Y]"
        } else {
            ""
        };
        if self.waypoints.is_empty() {
            format!(
                "Ж/Д планировщик ({} пут.{lock_tag}) · ЛКМ: точка, [/]: ширина, C: уровень туннеля, R: ремонт, Del: снос, X: переезд",
                self.lanes
            )
        } else if self.valid {
            format!(
                "Ж/Д ({} пут., {} тчк{lock_tag}) · {} · ~{} · Enter: построить, C: туннель, ПКМ: назад",
                self.lanes,
                self.waypoints.len(),
                self.reason,
                economy_display::mass(self.est_cost_iu),
            )
        } else {
            format!(
                "Ж/Д ({} пут., {} тчк{lock_tag}) · {} · [/]: ширина, C: туннель, ПКМ: назад",
                self.lanes,
                self.waypoints.len(),
                self.reason
            )
        }
    }
}

#[derive(Resource, Default)]
struct RailRenderState {
    generation: Option<u64>,
    last_geom_sig: u64,
    last_signal_sig: u64,
    last_hopper_tick: Option<u32>,
    last_hopper_had_moving: bool,
    last_vfx_tick: Option<u32>,
    spawned: bool,
    bed_entity: Option<Entity>,
    steel_entity: Option<Entity>,
    signal_entity: Option<Entity>,
    xray_entity: Option<Entity>,
    hopper_entity: Option<Entity>,
    preview_entity: Option<Entity>,
    bed_mesh: Option<Handle<Mesh>>,
    steel_mesh: Option<Handle<Mesh>>,
    signal_mesh: Option<Handle<Mesh>>,
    xray_mesh: Option<Handle<Mesh>>,
    hopper_mesh: Option<Handle<Mesh>>,
    preview_mesh: Option<Handle<Mesh>>,
    prev_train_vel: BTreeMap<u16, i32>,
    prev_wagon_held: BTreeMap<usize, u64>,
}

/// Immediately close and hide the track planner whenever the player enters menu,
/// laboratory, first-person pilot, map workshop editing, building placement,
/// or mining/geo-scan tools (`P2-13`).
#[allow(clippy::too_many_arguments)]
fn reset_rail_planner_when_inactive(
    mut commands: Commands,
    mut planner: ResMut<RailPlanner>,
    state: Res<RailRenderState>,
    menu: Option<Res<frontend::Menu>>,
    lab: Option<Res<laboratory::Laboratory>>,
    pilot: Option<Res<pilot::Pilot>>,
    edit: Option<Res<Workshop>>,
    catalog: Option<Res<construction::Catalog>>,
    mining_tool: Option<Res<mining_regions::ToolState>>,
    geo_scan: Option<Res<geo_scan::GeoScanState>>,
) {
    if !planner.active {
        return;
    }
    let blocked = menu.is_some_and(|m| m.shown())
        || lab.is_some_and(|l| l.active())
        || pilot.is_some_and(|p| p.active())
        || edit.is_some_and(|e| e.editing)
        || catalog.is_some_and(|c| c.placing())
        || mining_tool.is_some_and(|m| m.active_tool)
        || geo_scan.is_some_and(|g| g.placing_beacon);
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
                    .after(frontend::input)
                    .before(handle_rail_planner_input),
                handle_rail_planner_input
                    .run_if(frontend::in_session)
                    .after(frontend::input)
                    .after(spatial_ui::input)
                    .before(panel::actions)
                    .before(construction::input)
                    .before(workbench::input)
                    .before(audio::toggle_mute_input),
                sync_rail_meshes
                    .run_if(frontend::in_session)
                    .after(advance),
                sync_rail_hoppers
                    .run_if(frontend::in_session)
                    .after(moving::animate),
                emit_rail_vfx
                    .run_if(frontend::in_session)
                    .after(advance)
                    .before(fire::draw),
            ),
        );
}

#[derive(Default)]
struct RawTriBuf {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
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
            mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone());
            mesh.insert_indices(Indices::U32(self.indices.clone()));
        }
        mesh
    }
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
            mix_s(u64::from(n.id) | (u64::from(n.switch_target) << 16));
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
            mix_s((nid as u64) | (u64::from(n.switch_target) << 16));
        }
    }
    for c in r.crossings.iter().flatten() {
        let cp = (c.pos[0] as u64) ^ ((c.pos[2] as u64).rotate_left(17));
        mix_g(cp);
        mix_s(cp ^ (u64::from(c.gate_closed) << 33));
    }
    Some((hg, hs))
}

fn build_section_signal_only(
    sec: &PublishedRailSection,
    lane_pitch: f32,
    signals: &mut RawTriBuf,
) {
    if sec.samples.len() < 2 {
        return;
    }
    let lanes = sec.lanes.clamp(1, MAX_RAIL_LANES);
    let total_hw = (f32::from(lanes) * lane_pitch) * 0.5 + 3.0;
    let (p0, r0_raw) = sec.samples[0];
    let right = Vec3::new(r0_raw[0] as f32, 0.0, r0_raw[2] as f32).normalize_or(Vec3::Z);
    let mast_pos = Vec3::new(p0[0] as f32, p0[1] as f32, p0[2] as f32) + right * (total_hw + 5.5);
    let lamp_color = if sec.state == SectionState::Broken {
        [2.6, 0.24, 0.18, 1.0]
    } else if sec.reserved_mask != 0 {
        [2.4, 0.36, 0.16, 1.0]
    } else if matches!(sec.state, SectionState::Damaged | SectionState::Flooded) {
        [2.3, 1.55, 0.22, 1.0]
    } else {
        [0.24, 2.25, 1.10, 1.0]
    };
    signals.push_box(mast_pos + Vec3::Y * 24.0, Vec3::new(1.8, 2.2, 1.8), lamp_color);
}

fn build_dynamic_signals(pr: &PublishedRail, lane_pitch: f32, signals: &mut RawTriBuf) {
    for sec in &pr.sections {
        build_section_signal_only(sec, lane_pitch, signals);
    }
    // Switch lamps oriented along each junction node's track lateral normal (`P1-20`).
    for n in &pr.rail_nodes {
        if n.degree >= 3 {
            let p = Vec3::new(n.pos[0] as f32, n.pos[1] as f32, n.pos[2] as f32);
            let fwd = Vec3::new(n.tangent_milli[0] as f32, 0.0, n.tangent_milli[2] as f32)
                .normalize_or(Vec3::X);
            let right = Vec3::new(-fwd.z, 0.0, fwd.x).normalize_or(Vec3::Z);
            let off = (f32::from(n.lanes) * lane_pitch) * 0.5 + 8.0;
            let col = if n.switch_target % 2 == 0 {
                [0.24, 2.20, 1.45, 1.0]
            } else {
                [2.40, 1.65, 0.28, 1.0]
            };
            signals.push_box(p + right * off + Vec3::Y * 17.0, Vec3::new(2.4, 2.4, 2.4), col);
        }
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

fn tuning_from_sim(sim: &BlastRange) -> RailTuning {
    if let Some(r) = sim.rails.as_ref() {
        return r.tuning.clone();
    }
    let mut tuning = RailTuning::stock();
    if let Some(pr) = sim.published_rail.as_ref() {
        if pr.lane_pitch_cells > 0 {
            tuning.lane_pitch_cells = pr.lane_pitch_cells;
        }
        if pr.deck_height_cells > 0 {
            tuning.deck_height_cells = pr.deck_height_cells;
        }
        if pr.loader_reach_cells > 0 {
            tuning.loader_reach_cells = pr.loader_reach_cells;
        }
        if pr.max_cars_per_train > 0 {
            tuning.max_cars_per_train = pr.max_cars_per_train;
        }
        if pr.bed_material > 0 {
            tuning.bed_material = pr.bed_material;
        }
        if pr.rail_material > 0 {
            tuning.rail_material = pr.rail_material;
        }
        if pr.base_turn_radius_cells > 0 {
            tuning.base_turn_radius_cells = pr.base_turn_radius_cells;
        }
        if pr.extra_turn_radius_per_lane > 0 {
            tuning.extra_turn_radius_per_lane = pr.extra_turn_radius_per_lane;
        }
        if pr.max_grade_permille > 0 {
            tuning.max_grade_permille = pr.max_grade_permille;
        }
        if pr.track_cost_iu_per_lane_cell > 0 {
            tuning.track_cost_iu_per_lane_cell = pr.track_cost_iu_per_lane_cell;
        }
        if pr.bridge_cost_iu_per_lane_cell > 0 {
            tuning.bridge_cost_iu_per_lane_cell = pr.bridge_cost_iu_per_lane_cell;
        }
        if pr.factory_onboard_supply_reach_cells > 0 {
            tuning.factory_onboard_supply_reach_cells = pr.factory_onboard_supply_reach_cells;
        }
    }
    tuning
}

fn build_section_geometry(
    sec: &PublishedRailSection,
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
    } else {
        [0.74, 0.78, 0.82, 1.0]
    };
    let total_hw = (f32::from(lanes) * lane_pitch) * 0.5 + 3.0;

    for seg_idx in 0..(sec.samples.len() - 1).min(max_segs) {
        let (p0, r0_raw) = sec.samples[seg_idx];
        let (p1, r1_raw) = sec.samples[seg_idx + 1];
        let a = Vec3::new(p0[0] as f32, p0[1] as f32 + 0.35, p0[2] as f32);
        let b = Vec3::new(p1[0] as f32, p1[1] as f32 + 0.35, p1[2] as f32);
        let right0 = Vec3::new(r0_raw[0] as f32, 0.0, r0_raw[2] as f32).normalize_or(Vec3::Z);
        let right1 = Vec3::new(r1_raw[0] as f32, 0.0, r1_raw[2] as f32).normalize_or(right0);
        let r_mid = (right0 + right1).normalize_or(right0);

        // Ballast / concrete deck slab (continuous interpolated right vectors across curves!).
        bed.push_beam_tapered(a, b, right0, right1, Vec3::Y, total_hw, SLEEPER_H, bed_color, false);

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
                let off0 = right0 * (lat_c + side) + Vec3::Y * SLEEPER_H;
                let off1 = right1 * (lat_c + side) + Vec3::Y * SLEEPER_H;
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

    // Trackside block signal aspect post at section start (HDR vertex color blooms cleanly).
    let (p0, r0_raw) = sec.samples[0];
    let right = Vec3::new(r0_raw[0] as f32, 0.0, r0_raw[2] as f32).normalize_or(Vec3::Z);
    let mast_pos = Vec3::new(p0[0] as f32, p0[1] as f32, p0[2] as f32) + right * (total_hw + 5.5);
    steel.push_box(mast_pos + Vec3::Y * 12.0, Vec3::new(0.8, 12.0, 0.8), [0.22, 0.24, 0.28, 1.0]);
    let lamp_color = if sec.state == SectionState::Broken {
        [2.6, 0.24, 0.18, 1.0]
    } else if sec.reserved_mask != 0 {
        [2.4, 0.36, 0.16, 1.0]
    } else if matches!(sec.state, SectionState::Damaged | SectionState::Flooded) {
        [2.3, 1.55, 0.22, 1.0]
    } else {
        [0.24, 2.25, 1.10, 1.0]
    };
    signals.push_box(mast_pos + Vec3::Y * 24.0, Vec3::new(1.8, 2.2, 1.8), lamp_color);
}

fn ensure_rail_entities(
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
    let hopper_h = meshes.add(empty.clone());
    let prev_h = meshes.add(empty);

    // Pure `Color::WHITE` base_color on all vertex-colored materials prevents double multiplication.
    let bed_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        metallic: 0.08,
        perceptual_roughness: 0.88,
        ..default()
    });
    let steel_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        metallic: 0.82,
        perceptual_roughness: 0.30,
        ..default()
    });
    let sig_mat = materials.add(StandardMaterial {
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
    let hopper_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        metallic: 0.14,
        perceptual_roughness: 0.90,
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
    state.hopper_entity = Some(
        commands
            .spawn((
                RailHopperMesh,
                Mesh3d(hopper_h.clone()),
                MeshMaterial3d(hopper_mat),
                Transform::IDENTITY,
                Visibility::Hidden,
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
    state.hopper_mesh = Some(hopper_h);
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
    }
}

fn sync_rail_meshes(
    mut commands: Commands,
    scene: Res<Scene>,
    mut planner: ResMut<RailPlanner>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut state: ResMut<RailRenderState>,
) {
    let sig_opt = rail_signature_live(&scene.sim);
    let has_rail = sig_opt.is_some();
    let gen_changed = state.generation != Some(scene.generation);
    if gen_changed {
        state.last_hopper_tick = None;
        state.last_hopper_had_moving = false;
        state.last_vfx_tick = None;
        state.prev_train_vel.clear();
        state.prev_wagon_held.clear();
        if planner.active {
            planner.active = false;
            planner.clear();
        }
    }
    if !has_rail && !planner.active && !state.spawned {
        state.generation = Some(scene.generation);
        return;
    }
    ensure_rail_entities(&mut commands, &mut meshes, &mut materials, &mut state);

    let (geom_sig, signal_sig) = sig_opt.unwrap_or((0, 0));
    let geom_dirty = gen_changed || state.last_geom_sig != geom_sig;
    let sig_dirty = geom_dirty || state.last_signal_sig != signal_sig;
    if sig_dirty {
        state.generation = Some(scene.generation);
        state.last_geom_sig = geom_sig;
        state.last_signal_sig = signal_sig;

        let tuning = tuning_from_sim(&scene.sim);
        let lane_pitch = tuning.lane_pitch_cells.max(16) as f32;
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
            let mut bed = RawTriBuf::default();
            let mut steel = RawTriBuf::default();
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
                for sec in &pr.sections {
                    let mut dummy_sig = RawTriBuf::default();
                    build_section_geometry(
                        sec,
                        lane_pitch,
                        &ground_y,
                        &mut bed,
                        &mut steel,
                        &mut dummy_sig,
                        &mut xray,
                    );
                }
                // Static switch mast posts oriented along each junction node's lateral normal (`P1-20`).
                for n in &pr.rail_nodes {
                    if n.degree >= 3 {
                        let p = Vec3::new(n.pos[0] as f32, n.pos[1] as f32, n.pos[2] as f32);
                        let fwd = Vec3::new(n.tangent_milli[0] as f32, 0.0, n.tangent_milli[2] as f32)
                            .normalize_or(Vec3::X);
                        let right = Vec3::new(-fwd.z, 0.0, fwd.x).normalize_or(Vec3::Z);
                        let off = (f32::from(n.lanes) * lane_pitch) * 0.5 + 8.0;
                        steel.push_box(
                            p + right * off + Vec3::Y * 8.0,
                            Vec3::new(1.5, 8.0, 1.5),
                            [0.24, 0.28, 0.34, 1.0],
                        );
                    }
                }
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
                build_dynamic_signals(pr, lane_pitch, &mut signals);
            }
            set_mesh_and_vis(&mut commands, &mut meshes, state.bed_entity, state.bed_mesh.as_ref(), &bed);
            set_mesh_and_vis(&mut commands, &mut meshes, state.steel_entity, state.steel_mesh.as_ref(), &steel);
            set_mesh_and_vis(&mut commands, &mut meshes, state.xray_entity, state.xray_mesh.as_ref(), &xray);
        } else if let Some(pr) = pr_ref {
            // Fast signal-only update (`P1-17`): zero bed/steel/piers/xray rebuild!
            build_dynamic_signals(pr, lane_pitch, &mut signals);
        }
        set_mesh_and_vis(&mut commands, &mut meshes, state.signal_entity, state.signal_mesh.as_ref(), &signals);
    }

    // Update planner 3D track preview ribbon ONLY when planner state actually changes.
    if planner.is_changed() {
        let mut preview = RawTriBuf::default();
        if planner.active {
            let tuning = tuning_from_sim(&scene.sim);
            let mut copy = planner.clone();
            let [nx, ny, nz] = scene.sim.size();
            let pts = copy.evaluate_preview_with_world(
                [nx, ny, nz],
                &tuning,
                |_, y, _| y,
                |x, y, z| {
                    x >= 0
                        && y >= 0
                        && z >= 0
                        && x < nx as i32
                        && y < ny as i32
                        && z < nz as i32
                        && scene.sim.world.solid(x as u32, y as u32, z as u32)
                },
            );
            let hw = (f32::from(copy.lanes.clamp(1, MAX_RAIL_LANES))
                * tuning.lane_pitch_cells as f32)
                * 0.5;
            let col = if copy.valid {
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
            // Highlight placed waypoints as tall cyan markers.
            for &wp in &planner.waypoints {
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

/// Render dynamic ore fill inside every live open-top `RailWagon` from `sim.tank_fill(id)`,
/// interpolated smoothly to the rendered wagon hull pose via `moving::visible`.
fn sync_rail_hoppers(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Option<Res<moving::Visual>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut state: ResMut<RailRenderState>,
) {
    if !state.spawned {
        return;
    }
    let same_tick = state.last_hopper_tick == Some(scene.sim.tick);
    if same_tick && (!state.last_hopper_had_moving || scene.paused || !scene.realtime) {
        return;
    }
    state.last_hopper_tick = Some(scene.sim.tick);
    let mut had_moving = false;
    let mut buf = RawTriBuf::default();
    for (id, u) in scene.sim.units.iter().enumerate() {
        if !u.status.alive || u.kind != RangeUnitKind::RailWagon {
            continue;
        }
        let Some((held, cap)) = scene.sim.tank_fill(id) else {
            continue;
        };
        if held == 0 || cap == 0 {
            continue;
        }
        let frac = (held as f32 / cap as f32).clamp(0.05, 1.0);
        let (pos, fwd, up, right) = if let Some(vis) = visual.as_deref() {
            let prev = vis.previous.get(id);
            let cur_pos = Vec3::new(
                u.motion.pos[0].to_f64_lossy() as f32,
                u.motion.pos[1].to_f64_lossy() as f32,
                u.motion.pos[2].to_f64_lossy() as f32,
            );
            if prev.is_some_and(|p| p.alive && (p.pos - cur_pos).length_squared() > 1e-4) {
                had_moving = true;
            }
            let p = moving::visible(u, prev, &scene);
            let rot = render::realtime::hull_rotation(p.up, p.yaw);
            (
                p.pos,
                (rot * Vec3::X).normalize_or(Vec3::X),
                (rot * Vec3::Y).normalize_or(Vec3::Y),
                (rot * Vec3::Z).normalize_or(Vec3::Z),
            )
        } else {
            (
                Vec3::new(
                    u.motion.pos[0].to_f64_lossy() as f32,
                    u.motion.pos[1].to_f64_lossy() as f32,
                    u.motion.pos[2].to_f64_lossy() as f32,
                ),
                Vec3::new(
                    u.pose.x.x.to_f64_lossy() as f32,
                    u.pose.x.y.to_f64_lossy() as f32,
                    u.pose.x.z.to_f64_lossy() as f32,
                )
                .normalize_or(Vec3::X),
                Vec3::new(
                    u.pose.y.x.to_f64_lossy() as f32,
                    u.pose.y.y.to_f64_lossy() as f32,
                    u.pose.y.z.to_f64_lossy() as f32,
                )
                .normalize_or(Vec3::Y),
                Vec3::new(
                    u.pose.z.x.to_f64_lossy() as f32,
                    u.pose.z.y.to_f64_lossy() as f32,
                    u.pose.z.z.to_f64_lossy() as f32,
                )
                .normalize_or(Vec3::Z),
            )
        };
        // Exact `rail_wagon()` cavity: floor at local y=16, inner x=±46, inner z=±11, walls to y=30.
        let half_len = 44.0;
        let half_w = 10.2;
        let ore_h = 1.5 + 12.5 * frac;
        let base = pos + up * 16.0;
        buf.push_beam_tapered(
            base - fwd * half_len,
            base + fwd * half_len,
            right,
            right,
            up,
            half_w,
            ore_h,
            [0.48, 0.37, 0.27, 1.0],
            true,
        );
    }
    state.last_hopper_had_moving = had_moving;
    set_mesh_and_vis(
        &mut commands,
        &mut meshes,
        state.hopper_entity,
        state.hopper_mesh.as_ref(),
        &buf,
    );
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
fn cursor_terrain_point(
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

/// Choose the first free local `(x, deck_h, z)` mounting slot on a `RailDeck`
/// given its half-extents `(half_x, half_z)` and existing mounted local offsets.
fn pick_free_deck_slot(
    deck_half_x: i32,
    deck_half_z: i32,
    deck_h: i32,
    occupied: &[[i32; 2]],
) -> Option<[i32; 3]> {
    let margin_x = (deck_half_x - 16).max(0);
    let margin_z = (deck_half_z - 14).max(0);
    let xs: [i32; 3] = if margin_x >= 24 {
        [0, -margin_x.min(40), margin_x.min(40)]
    } else {
        [0, 0, 0]
    };
    let zs: [i32; 3] = if margin_z >= 20 {
        [0, -margin_z.min(36), margin_z.min(36)]
    } else {
        [0, 0, 0]
    };
    for &x in &xs {
        for &z in &zs {
            if x.abs() > deck_half_x || z.abs() > deck_half_z {
                continue;
            }
            let clash = occupied
                .iter()
                .any(|&[ox, oz]| (ox - x).abs() < 14 && (oz - z).abs() < 14);
            if !clash {
                return Some([x, deck_h, z]);
            }
        }
    }
    None
}

/// Find the closest living, coupled, stopped (`|vel| <= 5`), non-derailed allied `RailDeck`
/// to `origin` within `max_dist` cells that physically fits `building_half` (`P1-20`).
/// Works identically on both local `sim.rails` and client-replica `sim.published_rail`.
fn find_target_deck_and_slot(
    sim: &BlastRange,
    origin: [i32; 3],
    max_dist: i32,
    building_half: [i32; 2],
) -> Option<(usize, [i32; 3])> {
    let max_d2 = i64::from(max_dist) * i64::from(max_dist);
    let deck_h = sim
        .rails
        .as_ref()
        .map(|r| r.tuning.deck_height_cells)
        .or_else(|| sim.published_rail.as_ref().map(|pr| pr.deck_height_cells.max(16)))
        .unwrap_or(16);
    let b_min_half = building_half[0].min(building_half[1]);
    let b_max_half = building_half[0].max(building_half[1]);
    let mut best: Option<(i64, usize, [i32; 3])> = None;
    for (uid, u) in sim.units.iter().enumerate() {
        if !u.status.alive
            || u.kind != RangeUnitKind::RailDeck
            || !sim.allied(uid)
            || sim.unit_under_construction(uid)
        {
            continue;
        }
        let Some(tid) = sim.consist_of(uid) else {
            continue;
        };
        let px = u.motion.pos[0].to_int_trunc();
        let py = u.motion.pos[1].to_int_trunc();
        let pz = u.motion.pos[2].to_int_trunc();
        let dx = i64::from(px - origin[0]);
        let dy = i64::from(py - origin[1]).abs();
        let dz = i64::from(pz - origin[2]);
        let d2 = dx * dx + dz * dz;
        if d2 > max_d2 || dy > 128 {
            continue;
        }
        let half_x = (i32::from(u.body.vol.nx) * i32::from(u.body.mm) / 200).max(20);
        let half_z = (i32::from(u.body.vol.nz) * i32::from(u.body.mm) / 200).max(16);
        if b_min_half > half_z + 18 || b_max_half > half_x + 20 {
            continue;
        }
        let mut occupied: Vec<[i32; 2]> = Vec::new();
        let mut unavailable = false;
        if let Some(r) = sim.rails.as_ref() {
            if let Some(t) = r.trains.get(usize::from(tid)).and_then(|t| t.as_ref()) {
                unavailable = matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                    || t.vel.abs() > Fx::from_int(5);
                if let Some(car) = t.cars.iter().find(|c| c.unit_id == uid) {
                    for m in &car.mounted {
                        occupied.push([
                            m.local_offset[0].to_int_trunc(),
                            m.local_offset[2].to_int_trunc(),
                        ]);
                    }
                }
            }
        } else if let Some(pr) = sim.published_rail.as_ref() {
            if let Some(t) = pr.trains.iter().find(|t| t.id == tid) {
                unavailable = matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                    || t.vel_cells_s.abs() > 5;
                for &(deck_id, [ox, oz]) in &t.mounted_slots {
                    if deck_id == uid {
                        occupied.push([ox, oz]);
                    }
                }
            }
        }
        if unavailable {
            continue;
        }
        if let Some(slot) = pick_free_deck_slot(half_x, half_z, deck_h, &occupied) {
            if best.is_none_or(|(bd, _, _)| d2 < bd) {
                best = Some((d2, uid, slot));
            }
        }
    }
    best.map(|(_, uid, slot)| (uid, slot))
}

/// Interactive controls for the multi-lane railway system:
/// - `J`: toggle multi-lane track planner (`LMB` waypoint, `RMB`/`Backspace` undo,
///   `[`/`]` lanes `1..=8`, `C` tunnel elevation lock, `R` repair edge, `Delete` demolish edge,
///   `X` add level crossing, `Enter` build, `Esc` exit)
/// - `RMB` (`Shift+RMB`) on track with a rail train selected: dispatch (`AppendRailStop` shuttle)
/// - `M` (stationary emplacements only) or `RMB` on a `RailDeck`: mount on deck (`MountOnRailDeck`)
/// - `U` with a mounted building selected: unmount onto ground (`UnmountFromRailDeck`)
/// - `K` with stopped allied train(s) selected: couple trains (`CoupleTrains`)
/// - `L` with a `RailLoader` selected: toggle LoadToTrain / UnloadFromTrain
/// - `T` near an allied 3+-way junction: toggle switch (`ToggleRailSwitch`)
/// - `B` with a `RailBorer` consist selected: toggle horizontal tunnel boring (`ToggleRailBore`)
/// - `[`/`]` (`Shift+[/]`) with a `RailDepot` selected: adjust car lanes (`1..=depot`) & deck slots (`2..=4`)
#[allow(clippy::too_many_arguments)]
fn handle_rail_planner_input(
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut planner: ResMut<RailPlanner>,
    mut scene: ResMut<Scene>,
    edit: Res<Workshop>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform), With<GasCamera>>,
    ui_hits: Query<&Interaction, With<Node>>,
    lab: Option<Res<laboratory::Laboratory>>,
    pilot: Option<Res<pilot::Pilot>>,
    catalog: Option<Res<construction::Catalog>>,
    panel: Option<Res<panel::Panel>>,
    knobs: Option<Res<knobs::Overrides>>,
    mut mining_tool: Option<ResMut<mining_regions::ToolState>>,
    mut geo_scan: Option<ResMut<geo_scan::GeoScanState>>,
) {
    if lab.is_some_and(|l| l.active())
        || pilot.is_some_and(|p| p.active())
        || knobs.is_some_and(|k| k.editing.is_some())
        || edit.editing
    {
        return;
    }

    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let no_mods = !ctrl && !alt;
    let ui_captured = panel.as_deref().is_some_and(|p| p.blocked)
        || ui_hits.iter().any(|i| *i != Interaction::None);
    let placing_building = catalog.as_deref().is_some_and(|c| c.placing());
    let ground_mode = panel
        .as_deref()
        .is_some_and(|p| p.ground_move || p.ground_fire || p.ground_patrol || p.electric_support_target);
    let catalog_ctx = panel.as_deref().map_or(construction::Context::Hidden, |p| {
        construction::context(&scene.sim, p, &edit)
    });
    let catalog_open = catalog_ctx != construction::Context::Hidden;

    let wp0_y = planner.waypoints.first().map(|p| p[1]);
    let lock_y = if planner.active && planner.tunnel_plane_lock {
        wp0_y.or(planner.hover.map(|p| p[1]))
    } else {
        None
    };
    let auto_tunnel_y = if planner.active { wp0_y } else { None };

    let hover_pt = windows
        .single()
        .ok()
        .zip(cameras.single().ok())
        .and_then(|(w, (cam, tf))| {
            cursor_terrain_point(&scene.sim, w, cam, tf, lock_y, auto_tunnel_y)
        });

    // Toggle track planner with `KeyJ` (mutually exclusive with mining/geo-scan tools, `P2-13`).
    if no_mods && !placing_building && keys.just_pressed(KeyCode::KeyJ) {
        planner.active = !planner.active;
        if planner.active {
            if let Some(mt) = mining_tool.as_mut() {
                mt.cancel_tool();
            }
            if let Some(gs) = geo_scan.as_mut() {
                gs.cancel_placing();
            }
            planner.clear();
            planner.hover = hover_pt;
            scene.notice = planner.notice_text();
        } else {
            planner.clear();
            scene.notice = "Планировщик ж/д закрыт".into();
        }
        keys.reset(KeyCode::KeyJ);
        return;
    }

    let tuning = tuning_from_sim(&scene.sim);

    if planner.active {
        fn preview_ground_y(sim: &BlastRange, x: i32, y: i32, z: i32) -> i32 {
            let [nx, ny, nz] = sim.size();
            if x < 0 || z < 0 || x >= nx as i32 || z >= nz as i32 {
                return y;
            }
            let top = (y.saturating_sub(2)).clamp(1, ny as i32 - 1);
            for yy in (0..=top).rev() {
                if sim.world.solid(x as u32, yy as u32, z as u32) {
                    return yy + 1;
                }
            }
            0
        }
        fn preview_solid(sim: &BlastRange, x: i32, y: i32, z: i32) -> bool {
            let [nx, ny, nz] = sim.size();
            x >= 0
                && y >= 0
                && z >= 0
                && x < nx as i32
                && y < ny as i32
                && z < nz as i32
                && sim.world.solid(x as u32, y as u32, z as u32)
        }
        let wsize = scene.sim.size();
        if planner.hover != hover_pt {
            planner.hover = hover_pt;
            let _ = planner.evaluate_preview_with_world(
                wsize,
                &tuning,
                |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                |x, y, z| preview_solid(&scene.sim, x, y, z),
            );
            scene.notice = planner.notice_text();
        }
        if keys.just_pressed(KeyCode::Escape) {
            planner.active = false;
            planner.clear();
            scene.notice = "Планировщик ж/д отменён".into();
            keys.reset(KeyCode::Escape);
            return;
        }
        if no_mods && keys.just_pressed(KeyCode::KeyC) {
            planner.tunnel_plane_lock = !planner.tunnel_plane_lock;
            let _ = planner.evaluate_preview_with_world(
                wsize,
                &tuning,
                |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                |x, y, z| preview_solid(&scene.sim, x, y, z),
            );
            scene.notice = planner.notice_text();
            keys.reset(KeyCode::KeyC);
            return;
        }
        if no_mods && keys.just_pressed(KeyCode::BracketLeft) {
            planner.adjust_lanes(-1);
            let _ = planner.evaluate_preview_with_world(
                wsize,
                &tuning,
                |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                |x, y, z| preview_solid(&scene.sim, x, y, z),
            );
            scene.notice = planner.notice_text();
            keys.reset(KeyCode::BracketLeft);
        } else if no_mods && keys.just_pressed(KeyCode::BracketRight) {
            planner.adjust_lanes(1);
            let _ = planner.evaluate_preview_with_world(
                wsize,
                &tuning,
                |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                |x, y, z| preview_solid(&scene.sim, x, y, z),
            );
            scene.notice = planner.notice_text();
            keys.reset(KeyCode::BracketRight);
        }
        // `KeyR` inside planner: repair hovered damaged/broken allied track (`P1-11`).
        if no_mods && keys.just_pressed(KeyCode::KeyR) {
            if let Some((edge, _)) = hover_pt.and_then(|p| nearest_track_edge_s(&scene.sim, p, 96))
            {
                let out = scene.sim.execute_command(Command::RepairRail { edge });
                scene.notice = if out.accepted() {
                    format!("Ветка #{edge} поставлена в ремонт")
                } else {
                    format!("Ветка #{edge}: ремонт не требуется или путь занят")
                };
            } else {
                scene.notice = "Наведите курсор на повреждённый путь для ремонта".into();
            }
            keys.reset(KeyCode::KeyR);
            return;
        }
        // `Delete` inside planner: demolish hovered unoccupied allied track (`P1-11`).
        if no_mods && keys.just_pressed(KeyCode::Delete) {
            if let Some((edge, _)) = hover_pt.and_then(|p| nearest_track_edge_s(&scene.sim, p, 96))
            {
                let out = scene.sim.execute_command(Command::DemolishRail { edge });
                scene.notice = if out.accepted() {
                    format!("Ветка #{edge} демонтирована")
                } else {
                    format!("Не удалось демонтировать ветку #{edge}: освободите путь/депо")
                };
            } else {
                scene.notice = "Наведите курсор на союзный путь для демонтажа".into();
            }
            keys.reset(KeyCode::Delete);
            return;
        }
        if no_mods && keys.just_pressed(KeyCode::KeyX) {
            if let Some((edge, s)) = hover_pt.and_then(|p| nearest_track_edge_s(&scene.sim, p, 80))
            {
                let out = scene
                    .sim
                    .execute_command(Command::AddRailCrossing { edge, s });
                scene.notice = if out.accepted() {
                    format!("Ж/д переезд установлен на ветке #{edge}")
                } else {
                    "Не удалось установить переезд в этой точке".into()
                };
            } else {
                scene.notice = "Наведите курсор на существующий путь для установки переезда".into();
            }
            keys.reset(KeyCode::KeyX);
            return;
        }
        if !ui_captured && mouse.just_pressed(MouseButton::Left) {
            if let Some(p) = hover_pt {
                if planner.waypoints.len() < 3 && planner.waypoints.last().copied() != Some(p) {
                    planner.waypoints.push(p);
                    let _ = planner.evaluate_preview_with_world(
                        wsize,
                        &tuning,
                        |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                        |x, y, z| preview_solid(&scene.sim, x, y, z),
                    );
                    scene.notice = planner.notice_text();
                }
            }
            mouse.reset(MouseButton::Left);
            return;
        }
        if (!ui_captured && mouse.just_pressed(MouseButton::Right))
            || (no_mods && keys.just_pressed(KeyCode::Backspace))
        {
            if planner.waypoints.pop().is_none() {
                planner.active = false;
                planner.clear();
                scene.notice = "Планировщик ж/д закрыт".into();
            } else {
                let _ = planner.evaluate_preview_with_world(
                    wsize,
                    &tuning,
                    |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                    |x, y, z| preview_solid(&scene.sim, x, y, z),
                );
                scene.notice = planner.notice_text();
            }
            mouse.reset(MouseButton::Right);
            keys.reset(KeyCode::Backspace);
            return;
        }
        if no_mods
            && (keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter))
        {
            keys.reset(KeyCode::Enter);
            keys.reset(KeyCode::NumpadEnter);
            if planner.waypoints.len() >= 2 {
                // Validate strictly the committed waypoints against live terrain & rock (`P1-3`)!
                let saved_hover = planner.hover.take();
                let _ = planner.evaluate_preview_with_world(
                    wsize,
                    &tuning,
                    |x, y, z| preview_ground_y(&scene.sim, x, y, z),
                    |x, y, z| preview_solid(&scene.sim, x, y, z),
                );
                planner.hover = saved_hover;
                if planner.valid {
                    let mut wps = [[0i32; 3]; 3];
                    let count = planner.waypoints.len().min(3) as u8;
                    for (i, &p) in planner.waypoints.iter().take(3).enumerate() {
                        wps[i] = p;
                    }
                    let out = scene.sim.execute_command(Command::BuildRail {
                        waypoints: wps,
                        count,
                        lanes: planner.lanes,
                        allied: true,
                        prebuilt: false,
                    });
                    if out.accepted() {
                        scene.notice = format!("Ж/д ветка ({} пут.) поставлена в постройку", planner.lanes);
                        planner.clear();
                    } else {
                        scene.notice = "Постройка ветки отклонена: проверьте рельеф, габарит туннеля и радиус".into();
                    }
                } else {
                    scene.notice = planner.notice_text();
                }
            }
        }
        return;
    }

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
        if no_mods && keys.just_pressed(KeyCode::BracketLeft) {
            if shift {
                planner.adjust_depot_slots(-1);
                scene.notice = format!("Длина платформы депо: {} секц.", planner.depot_len_slots);
            } else {
                let cur = planner.depot_lanes_override.unwrap_or(max_depot_lanes);
                let next = cur.saturating_sub(1).clamp(1, max_depot_lanes);
                planner.depot_lanes_override = Some(next);
                scene.notice = format!("Ширина сборки депо: {next} / {max_depot_lanes} пут.");
            }
            keys.reset(KeyCode::BracketLeft);
            return;
        } else if no_mods && keys.just_pressed(KeyCode::BracketRight) {
            if shift {
                planner.adjust_depot_slots(1);
                scene.notice = format!("Длина платформы депо: {} секц.", planner.depot_len_slots);
            } else {
                let cur = planner.depot_lanes_override.unwrap_or(max_depot_lanes);
                let next = cur.saturating_add(1).clamp(1, max_depot_lanes);
                planner.depot_lanes_override = Some(next);
                scene.notice = format!("Ширина сборки депо: {next} / {max_depot_lanes} пут.");
            }
            keys.reset(KeyCode::BracketRight);
            return;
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
                    let bu = &scene.sim.units[b_uid];
                    let b_half = [
                        (i32::from(bu.body.vol.nx) * i32::from(bu.body.mm) / 200).max(10),
                        (i32::from(bu.body.vol.nz) * i32::from(bu.body.mm) / 200).max(10),
                    ];
                    if let Some((deck_uid, offset)) =
                        find_target_deck_and_slot(&scene.sim, p, 48, b_half)
                    {
                        let bpos = scene.sim.units[b_uid].motion.pos.map(Fx::to_int_trunc);
                        let dpos = scene.sim.units[deck_uid].motion.pos.map(Fx::to_int_trunc);
                        let dist2 = i64::from(bpos[0] - dpos[0]).pow(2)
                            + i64::from(bpos[2] - dpos[2]).pow(2);
                        let dy = i64::from(bpos[1] - dpos[1]).abs();
                        if dist2 <= 360 * 360 && dy <= 128 {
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
                }
                if pure_rail_selection {
                    if let Some(train) = selected_train {
                        if let Some((target_edge, target_s)) =
                            nearest_track_edge_s(&scene.sim, p, 96)
                        {
                            let out = if shift {
                                scene.sim.execute_command(Command::AppendRailStop {
                                    train,
                                    edge: target_edge,
                                    s: target_s,
                                    action: 0,
                                })
                            } else {
                                scene.sim.execute_command(Command::DispatchTrain {
                                    train,
                                    target_edge,
                                    target_s,
                                })
                            };
                            scene.notice = if out.accepted() {
                                if shift {
                                    format!("Состав #{train}: добавлена челночная остановка на ветке #{target_edge}")
                                } else {
                                    format!("Состав #{train} отправлен на ветку #{target_edge}")
                                }
                            } else {
                                "Маршрут недоступен: проверьте ширину колеи и целостность пути".into()
                            };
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
    if no_mods && all_stationary_mountable && keys.just_pressed(KeyCode::KeyM) {
        let b_uid = selected[0];
        let bu = &scene.sim.units[b_uid];
        let b_origin = bu.motion.pos.map(Fx::to_int_trunc);
        let b_half = [
            (i32::from(bu.body.vol.nx) * i32::from(bu.body.mm) / 200).max(10),
            (i32::from(bu.body.vol.nz) * i32::from(bu.body.mm) / 200).max(10),
        ];
        if let Some((deck_uid, offset)) =
            find_target_deck_and_slot(&scene.sim, b_origin, 360, b_half)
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

    // `KeyU` unmounts a selected mounted building onto clear ground beside the track (`P1-16`, `P1-5`, `P2-5`).
    // Works when the catalogue is closed or belongs to a `RailDepot` (4 slots) / `RailFieldFactory` (5 slots)
    // that do not bind slot 6 (`U`), avoiding hijacking Engineer/KilFactory/Sandbox slot 6 on mixed selections.
    let key_u_free_of_catalog = match catalog_ctx {
        construction::Context::Hidden => true,
        construction::Context::Factory(fid) => scene.sim.units.get(fid).is_some_and(|u| {
            matches!(u.kind, RangeUnitKind::RailDepot | RangeUnitKind::RailFieldFactory)
        }),
        construction::Context::Engineer(_) | construction::Context::Sandbox => false,
    };
    if no_mods && key_u_free_of_catalog && keys.just_pressed(KeyCode::KeyU) {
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

    // `Shift+K` uncouples the last car off a stopped allied consist (`P0-10`, `P1-5`).
    if no_mods && shift && keys.just_pressed(KeyCode::KeyK) {
        if let Some(tid) = selected_train {
            let out = scene.sim.execute_command(Command::UncoupleTrain { train: tid });
            scene.notice = if out.accepted() {
                format!("Хвостовой вагон отцеплен от состава #{tid}")
            } else {
                "Не удалось отцепить вагон: остановите состав (≥2 ваг.) на свободном участке".into()
            };
            keys.reset(KeyCode::KeyK);
            return;
        }
    }

    // `KeyK` couples two stopped allied trains (either 2 selected trains or selected + nearest within 220 cells, `P0-10`, `P1-5`).
    if no_mods && !shift && keys.just_pressed(KeyCode::KeyK) {
        if let Some(lead) = selected_train {
            let mut rear = selected.iter().find_map(|&uid| {
                let tid = scene.sim.consist_of(uid)?;
                (tid != lead).then_some(tid)
            });
            if rear.is_none() {
                // Find nearest other stopped allied train within 180 cells of lead train's lead unit.
                let lead_pos = selected
                    .iter()
                    .find(|&&uid| scene.sim.consist_of(uid) == Some(lead))
                    .and_then(|&uid| scene.sim.units.get(uid))
                    .map(|u| u.motion.pos.map(Fx::to_int_trunc));
                if let Some(lp) = lead_pos {
                    let mut best: Option<(i64, u16)> = None;
                    for (uid, u) in scene.sim.units.iter().enumerate() {
                        if !u.status.alive || !scene.sim.allied(uid) || !u.kind.rail_car() {
                            continue;
                        }
                        let Some(tid) = scene.sim.consist_of(uid) else {
                            continue;
                        };
                        if tid == lead {
                            continue;
                        }
                        let up = u.motion.pos.map(Fx::to_int_trunc);
                        let dx = i64::from(up[0] - lp[0]);
                        let dz = i64::from(up[2] - lp[2]);
                        let d2 = dx * dx + dz * dz;
                        if d2 <= 220 * 220 && best.is_none_or(|(bd, _)| d2 < bd) {
                            best = Some((d2, tid));
                        }
                    }
                    rear = best.map(|(_, tid)| tid);
                }
            }
            if let Some(rear_tid) = rear {
                let out = scene.sim.execute_command(Command::CoupleTrains {
                    lead,
                    rear: rear_tid,
                });
                scene.notice = if out.accepted() {
                    format!("Составы #{lead} и #{rear_tid} сцеплены")
                } else {
                    "Не удалось сцепить составы: остановите оба рядом на совместимой колее".into()
                };
                keys.reset(KeyCode::KeyK);
                return;
            }
        }
    }

    // `KeyL` toggles a selected `RailLoader` between `LoadToTrain` and `UnloadFromTrain`.
    if no_mods && keys.just_pressed(KeyCode::KeyL) {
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
                scene.notice = format!("Портал #{}: {mode_str}", loader_uid + 1);
            } else {
                scene.notice = "Портал не привязан к железнодорожному пути".into();
            }
            keys.reset(KeyCode::KeyL);
            return;
        }
    }

    // `KeyT` near a junction toggles switch branch (only when hovering a real rail junction
    // and no construction catalogue is open to use `T` as a recipe slot hotkey).
    if no_mods && !catalog_open && keys.just_pressed(KeyCode::KeyT) {
        if let Some(node) = hover_pt.and_then(|p| nearest_junction_node(&scene.sim, p, 120)) {
            let out = scene
                .sim
                .execute_command(Command::ToggleRailSwitch { node, branch: None });
            scene.notice = if out.accepted() {
                format!("Стрелка узла #{node} переведена")
            } else {
                format!("Стрелка #{node} заблокирована проходящим составом")
            };
            keys.reset(KeyCode::KeyT);
            return;
        }
    }

    // `KeyB` on a selected train with a `RailBorer` toggles horizontal tunnel boring.
    if no_mods && keys.just_pressed(KeyCode::KeyB) {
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

    fn assert_strictly_outward_winding(buf: &RawTriBuf, label: &str) {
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
            build_section_geometry(&tunnel, 40.0, &ground, &mut bed, &mut steel, &mut signals, &mut xray);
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
        build_section_geometry(&trench, 40.0, &ground, &mut bed, &mut steel, &mut signals, &mut xray);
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
        build_section_geometry(&bridge, 40.0, &canyon_ground, &mut b_bed, &mut b_steel, &mut b_sig, &mut b_xray);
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
        sim.published_rail = Some(PublishedRail {
            lane_pitch_cells: 40,
            deck_height_cells: 18,
            loader_reach_cells: 160,
            max_cars_per_train: 8,
            sections: vec![PublishedRailSection {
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
            }],
            ..PublishedRail::default()
        });
        assert_eq!(nearest_track_edge_s(&sim, [308, 16, 200], 64), Some((3, 208)));
        assert_eq!(nearest_track_edge_s(&sim, [260, 16, 200], 64), Some((3, 160)));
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
    }

    #[test]
    fn rail_deck_slot_picker_fills_multiple_slots_without_overlap() {
        let mut occupied = Vec::new();
        for _ in 0..9 {
            let slot = pick_free_deck_slot(90, 58, 16, &occupied)
                .expect("3-lane x 3-slot deck must accommodate up to 9 distinct slots");
            assert_eq!(slot[1], 16);
            assert!(occupied
                .iter()
                .all(|&[ox, oz]| (ox - slot[0]).abs() >= 14 || (oz - slot[2]).abs() >= 14));
            occupied.push([slot[0], slot[2]]);
        }
        assert!(pick_free_deck_slot(90, 58, 16, &occupied).is_none());
    }

    #[test]
    fn grass_rail_corridor_skips_tunnels_and_bridges_and_culls_by_bbox() {
        let mut sim = BlastRange::new(config(false, false));
        sim.rails = None;
        let mk_sec = |id: u16, kind: SectionKind, x0: i32, x1: i32, y: i32, z: i32| PublishedRailSection {
            id: u32::from(id),
            edge: id,
            lanes: 2,
            allied: true,
            kind,
            state: SectionState::Operational,
            reserved_mask: 0,
            build_permille: 1000,
            trench_depth: 0,
            has_roof: kind == SectionKind::Tunnel,
            s0_cells: 0,
            s1_cells: x1 - x0,
            sample_stride_cells: 16,
            bbox_xz: [x0, z - 40, x1, z + 40],
            samples: vec![([x0, y, z], [0, 0, 1000]), ([x1, y, z], [0, 0, 1000])],
        };
        sim.published_rail = Some(PublishedRail {
            lane_pitch_cells: 40,
            sections: vec![
                mk_sec(0, SectionKind::Surface, 100, 260, 16, 200),
                mk_sec(1, SectionKind::Tunnel, 100, 260, 16, 400),
                mk_sec(2, SectionKind::Bridge, 100, 260, 48, 600),
            ],
            ..PublishedRail::default()
        });
        assert!(super::super::grass::on_rail_corridor(&sim, 180, 200));
        assert!(!super::super::grass::on_rail_corridor(&sim, 180, 300));
        assert!(
            !super::super::grass::on_rail_corridor_at_y(&sim, 180, 64, 400),
            "underground Tunnel must not strip foliage on the mountain roof above it"
        );
        assert!(
            super::super::grass::on_rail_corridor_at_y(&sim, 180, 16, 400),
            "tunnel floor itself must stay free of bushes"
        );
        assert!(
            !super::super::grass::on_rail_corridor_at_y(&sim, 180, 16, 600),
            "elevated Bridge must not strip foliage on the canyon floor below it"
        );
        assert!(
            super::super::grass::on_rail_corridor_at_y(&sim, 180, 48, 600),
            "concrete bridge deck itself must stay free of bushes"
        );
    }

    #[test]
    fn crossing_gates_keep_outward_winding_and_clear_track_centerline() {
        use sim_core::blast::rail::PublishedCrossing;
        for gate_closed in [false, true] {
            let pr = PublishedRail {
                crossings: vec![PublishedCrossing {
                    pos: [300, 32, 400],
                    tangent_milli: [1000, 0, 0],
                    half_width: 48,
                    gate_closed,
                }],
                ..PublishedRail::default()
            };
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
}
