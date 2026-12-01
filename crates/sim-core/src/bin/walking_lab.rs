//! `walking_lab` — high-speed headless walking diagnostic, A/B benchmark,
//! zero-recompile 7-pack `.ron` override runner, single-process batch sweep
//! evaluator, torture scenario harness, anti-twitch biomechanical gate, replay
//! verifier, and 20 Hz + 200 FPS trace generator across all 15 `EngineSurface`s.

use fx::blob::Blob;
use fx::Fx;
use modding::range::RangeUnitKind;
use phys::V3;
use sim_core::blast::battle::Order;
use sim_core::blast::walking_arenas::{
    fire_surface_mid_event, materialize_arena_for_snapshot, parse_walker_token, pick_arena_spot,
    setup_junction_surface_case_unissued, setup_multi_surface_case_unissued,
    setup_strafe_surface_case_unissued, setup_surface_case_unissued, walker_name, walker_slug,
    world_changed, EngineSurface, WALKERS,
};
use sim_core::blast::{BlastRange, RangeUnit, FLOOR};
use sim_core::damage::Frame;
use sim_core::gait::{AnchorReason, Gait, LegRig, Readiness, SupportReason};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScenarioKind {
    Solo,
    Squad,
    Crossing,
    Retarget,
    Metronome,
    Pivot,
    StrafeAim,
    Slalom,
    StopReverseSpam,
    ShoveMidswing,
    Bridge2v2,
}

impl ScenarioKind {
    const ALL: [Self; 11] = [
        Self::Solo,
        Self::Squad,
        Self::Crossing,
        Self::Retarget,
        Self::Metronome,
        Self::Pivot,
        Self::StrafeAim,
        Self::Slalom,
        Self::StopReverseSpam,
        Self::ShoveMidswing,
        Self::Bridge2v2,
    ];

    fn slug(self) -> &'static str {
        match self {
            Self::Solo => "solo",
            Self::Squad => "squad",
            Self::Crossing => "crossing",
            Self::Retarget => "retarget",
            Self::Metronome => "metronome",
            Self::Pivot => "pivot",
            Self::StrafeAim => "strafe-aim",
            Self::Slalom => "slalom",
            Self::StopReverseSpam => "stop-reverse-spam",
            Self::ShoveMidswing => "shove-midswing",
            Self::Bridge2v2 => "bridge-2v2",
        }
    }

    fn from_token(tok: &str) -> Option<Self> {
        match tok.trim().to_ascii_lowercase().as_str() {
            "solo" => Some(Self::Solo),
            "squad" => Some(Self::Squad),
            "crossing" => Some(Self::Crossing),
            "retarget" => Some(Self::Retarget),
            "metronome" => Some(Self::Metronome),
            "pivot" => Some(Self::Pivot),
            "strafe-aim" | "strafe_aim" | "strafe" => Some(Self::StrafeAim),
            "slalom" => Some(Self::Slalom),
            "stop-reverse-spam" | "stop_reverse_spam" | "spam" => Some(Self::StopReverseSpam),
            "shove-midswing" | "shove_midswing" => Some(Self::ShoveMidswing),
            "bridge-2v2" | "bridge_2v2" => Some(Self::Bridge2v2),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
struct OverridePaths {
    walking_terrain: Option<String>,
    walking_ml: Option<String>,
    locomotion_mode: Option<modding::walking_ml::LocomotionMode>,
    navigation: Option<String>,
    sim: Option<String>,
    spider: Option<String>,
    walker_rig: Option<String>,
    walking_gate: Option<String>,
}

#[derive(Clone)]
struct CliArgs {
    list: bool,
    walkers: Vec<RangeUnitKind>,
    walkers_explicit: bool,
    surfaces: Vec<EngineSurface>,
    scenario: ScenarioKind,
    ticks_override: Option<u32>,
    jobs: usize,
    profile_cpu: bool,
    replay_check: bool,
    overrides: OverridePaths,
    batch_in: Option<PathBuf>,
    batch_out: Option<PathBuf>,
    sever_legs: Vec<usize>,
    shove_xz: Option<[f64; 2]>,
    fault_tick: u32,
    json_out: Option<PathBuf>,
    trace_out: Option<PathBuf>,
    trace_terrain: bool,
    snapshot_dir: Option<PathBuf>,
    quiet: bool,
}

fn stock_walking_gate() -> modding::walking_gate::Tuning {
    modding::walking_gate::Tuning::from_ron(include_str!("../../../../data/walking-gate.ron"))
        .expect("stock data/walking-gate.ron")
}

#[derive(Clone)]
struct LoadedOverrides {
    wt: Option<Arc<modding::walking_terrain::Tuning>>,
    ml: Option<Arc<modding::walking_ml::Tuning>>,
    nav: Option<modding::navigation::Navigation>,
    sim: Option<Arc<sim_core::Tuning>>,
    spider: Option<Arc<modding::spider::Tuning>>,
    walker_rig: Option<Arc<modding::walker_rig::Tuning>>,
    gate: modding::walking_gate::Tuning,
}

impl Default for LoadedOverrides {
    fn default() -> Self {
        Self {
            wt: None,
            ml: None,
            nav: None,
            sim: None,
            spider: None,
            walker_rig: None,
            gate: stock_walking_gate(),
        }
    }
}

#[derive(Default)]
struct OverrideCache {
    wt: BTreeMap<String, Arc<modding::walking_terrain::Tuning>>,
    ml: BTreeMap<String, Arc<modding::walking_ml::Tuning>>,
    nav: BTreeMap<String, modding::navigation::Navigation>,
    sim: BTreeMap<String, Arc<sim_core::Tuning>>,
    spider: BTreeMap<String, Arc<modding::spider::Tuning>>,
    walker_rig: BTreeMap<String, Arc<modding::walker_rig::Tuning>>,
    gate: BTreeMap<String, modding::walking_gate::Tuning>,
}

impl OverrideCache {
    fn load(&mut self, paths: &OverridePaths) -> Result<LoadedOverrides, String> {
        let wt = match &paths.walking_terrain {
            Some(p) => {
                if let Some(c) = self.wt.get(p) {
                    Some(c.clone())
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::walking_terrain::Tuning::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    let arc = Arc::new(parsed);
                    self.wt.insert(p.clone(), arc.clone());
                    Some(arc)
                }
            }
            None => None,
        };
        let ml = match &paths.walking_ml {
            Some(p) => {
                if let Some(c) = self.ml.get(p) {
                    Some(c.clone())
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::walking_ml::Tuning::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    let arc = Arc::new(parsed);
                    self.ml.insert(p.clone(), arc.clone());
                    Some(arc)
                }
            }
            None => None,
        };
        let ml = match (ml, paths.locomotion_mode) {
            (Some(base), Some(mode)) => Some(Arc::new(base.with_mode(mode))),
            (None, Some(mode)) => Some(Arc::new(
                sim_core::blast::motion::stock_walking_ml().with_mode(mode),
            )),
            (other, None) => other,
        };
        let nav = match &paths.navigation {
            Some(p) => {
                if let Some(&c) = self.nav.get(p) {
                    Some(c)
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::navigation::Navigation::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    self.nav.insert(p.clone(), parsed);
                    Some(parsed)
                }
            }
            None => None,
        };
        let sim = match &paths.sim {
            Some(p) => {
                if let Some(c) = self.sim.get(p) {
                    Some(c.clone())
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed =
                        sim_core::Tuning::from_ron(&text).map_err(|e| format!("{p}: {e}"))?;
                    let arc = Arc::new(parsed);
                    self.sim.insert(p.clone(), arc.clone());
                    Some(arc)
                }
            }
            None => None,
        };
        let spider = match &paths.spider {
            Some(p) => {
                if let Some(c) = self.spider.get(p) {
                    Some(c.clone())
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::spider::Tuning::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    let arc = Arc::new(parsed);
                    self.spider.insert(p.clone(), arc.clone());
                    Some(arc)
                }
            }
            None => None,
        };
        let walker_rig = match &paths.walker_rig {
            Some(p) => {
                if let Some(c) = self.walker_rig.get(p) {
                    Some(c.clone())
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::walker_rig::Tuning::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    let arc = Arc::new(parsed);
                    self.walker_rig.insert(p.clone(), arc.clone());
                    Some(arc)
                }
            }
            None => None,
        };
        let gate = match &paths.walking_gate {
            Some(p) => {
                if let Some(&c) = self.gate.get(p) {
                    c
                } else {
                    let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
                    let parsed = modding::walking_gate::Tuning::from_ron(&text)
                        .map_err(|e| format!("{p}: {e}"))?;
                    self.gate.insert(p.clone(), parsed);
                    parsed
                }
            }
            None => stock_walking_gate(),
        };
        Ok(LoadedOverrides {
            wt,
            ml,
            nav,
            sim,
            spider,
            walker_rig,
            gate,
        })
    }
}

fn apply_overrides_to_range(r: &mut BlastRange, ov: &LoadedOverrides) {
    r.apply_full_walking_overrides(
        ov.wt.clone(),
        ov.ml.clone(),
        ov.nav,
        ov.sim.as_deref(),
        ov.spider.as_deref(),
        ov.walker_rig.as_deref(),
    );
}

#[derive(Clone)]
struct RunSummary {
    surface: EngineSurface,
    walker_label: String,
    walker_slug_label: String,
    scenario: ScenarioKind,
    ticks_simulated: u32,
    reached: bool,
    arrival_tick: Option<u32>,
    start_delay: u32,
    stall_ticks: u32,
    stall_causes: BTreeMap<String, u32>,
    recovery_escapes: u32,
    replans: u32,
    hull_contacts: u32,
    retarget_orders: u32,
    min_retarget_spd_pct: f64,
    mean_spd_pct: f64,
    min_transit_spd_pct: f64,
    path_eff_pct: f64,
    window_rejections: u32,
    step_p50_us: u64,
    step_p95_us: u64,
    step_p99_us: u64,
    motor_p99_us: u64,
    max_tick_us: u64,
    max_pelvis_dy_u: f64,
    mean_pelvis_jerk: f64,
    max_pelvis_accel_u_s2: f64,
    max_tilt_step_deg: f64,
    max_floor_jump_u: f64,
    min_com_margin_mm: f64,
    xcom_margin_mm: f64,
    min_foot_gap_mm: f64,
    max_swing_clearance_mm: f64,
    duty_actual_pct: f64,
    duty_dev_pts: f64,
    stance_asym_pct: f64,
    step_hz: f64,
    zero_planted_ticks: u32,
    zero_ready_ticks: u32,
    riser_wait_ticks: u32,
    max_touchdown_err_u: f64,
    max_planted_slide_mm: f64,
    planted_jumps: u32,
    teleport_events: u32,
    max_foot_step_3d_mm: f64,
    swing_reversals: u32,
    max_swing_jerk_mm: f64,
    min_swing_ticks: u32,
    p10_swing_ticks: u32,
    min_stance_ticks: u32,
    short_stances: u32,
    ds_ticks_min: u32,
    urgent_lift_share_pct: f64,
    trace_dropped: u32,
    max_ext_pct: f64,
    ext98_ticks_pct: f64,
    stance_ext_p95: f64,
    max_knee_delta_deg: f64,
    max_knee_delta_swing_deg: f64,
    max_knee_delta_stance_deg: f64,
    max_knee_at_90pct_deg: f64,
    shin_flips: u32,
    shin_stretch_max_mm: f64,
    max_contact_error_mm: f64,
    lin_hull_vel_kink_u_s: f64,
    hermite_hull_vel_kink_u_s: f64,
    mid_tick_chord_mm: f64,
    lerp_200fps_knee_dps: f64,
    hermite_200fps_knee_dps: f64,
    subtick_knee_rate_max_dps: f64,
    subtick_knee_accel_max_dps2: f64,
    subtick_foot_accel_max_mps2: f64,
    gate_violations: Vec<String>,
    state_hash: String,
    replay_status: &'static str,
    replay_compared_steps: u32,
    replay_passed: bool,
    matter_balanced: bool,
    snapshots: Vec<String>,
}

#[derive(Clone)]
struct TraceLegMeta {
    leg: usize,
    l1_mm: f64,
    l2_mm: f64,
    hip_local_mm: [f64; 3],
}

#[derive(Clone, Copy)]
struct SwingArcSnap {
    from_pos: [f64; 3],
    goal_pos: [f64; 3],
    progress: f64,
    clearance: f64,
    moving_recovery: bool,
    pivot: Option<([f64; 3], f64)>,
    ledge_mode: Option<bool>,
}

#[derive(Clone)]
struct TraceLegState {
    leg: usize,
    planted: u8,
    ready: u8,
    severed: u8,
    swing_progress: f64,
    ext_pct: f64,
    knee_deg: f64,
    signed_knee_deg: f64,
    shin_stretch_mm: f64,
    contact_err_mm: f64,
    foot_floor_mm: f64,
    foot_gap_mm: f64,
    hip_mm: [f64; 3],
    knee_mm: [f64; 3],
    ankle_mm: [f64; 3],
    sole_up: [f64; 3],
    swing_arc: Option<SwingArcSnap>,
}

#[derive(Clone)]
struct TraceFrame {
    tick: u32,
    twitch_flag: u8,
    root_mm: [f64; 3],
    hull_y_mm: f64,
    ground_y_mm: f64,
    head_rad: f64,
    up: [f64; 3],
    tilt_deg: f64,
    speed_pct: f64,
    com_margin_mm: f64,
    xcom_margin_mm: f64,
    support_poly_xz_mm: Vec<[f64; 2]>,
    cpu_us: [u64; 5], // [total, route, motor, feet, world]
    events: Vec<(usize, String)>,
    legs: Vec<TraceLegState>,
    terrain: Option<TraceTerrain>,
}

#[derive(Clone)]
struct TraceTerrain {
    origin_mm: [i32; 2],
    step_mm: i32,
    size: usize,
    floor_mm: Vec<i32>,
}

fn trace_terrain(world: &voxel::World, root_x: i32, root_z: i32) -> TraceTerrain {
    const SIZE: usize = 15;
    let world_mm = voxel::unit::WORLD_MM as i32;
    let stride = (400 / world_mm).max(1);
    let origin =
        [root_x, root_z].map(|axis| (axis.div_euclid(stride) - SIZE as i32 / 2) * stride);
    let mut floor_mm = Vec::with_capacity(SIZE * SIZE);
    for z in 0..SIZE {
        for x in 0..SIZE {
            floor_mm.push(
                world_mm
                    * non_yielding_floor(
                        world,
                        origin[0] + x as i32 * stride + stride / 2,
                        origin[1] + z as i32 * stride + stride / 2,
                    ),
            );
        }
    }
    TraceTerrain {
        origin_mm: origin.map(|v| v * world_mm),
        step_mm: stride * world_mm,
        size: SIZE,
        floor_mm,
    }
}

#[derive(Clone)]
struct CaseTrace {
    key: String,
    surface: &'static str,
    walker: String,
    leg_count: usize,
    legs_meta: Vec<TraceLegMeta>,
    goal_mm: [f64; 2],
    frames: Vec<TraceFrame>,
}

#[inline]
fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / (1u64 << 32) as f64
}

#[inline]
fn v3_f64(v: V3) -> [f64; 3] {
    [fx_f64(v.x), fx_f64(v.y), fx_f64(v.z)]
}

#[inline]
fn to_local(root: &Frame, w: V3) -> V3 {
    let d = w.sub(root.base);
    V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z))
}

#[inline]
fn to_world(root: &Frame, v: V3) -> V3 {
    root.base
        .add(root.x.scale(v.x))
        .add(root.y.scale(v.y))
        .add(root.z.scale(v.z))
}

/// Fast `O(1)` terrain ceiling that skips overhanging yielding foliage (`4`),
/// tree trunks (`5`), and transient liquid slag (`13`, `14`, `16`) so forest
/// canopies never masquerade as ground height above planted soles.
fn non_yielding_floor(world: &voxel::World, x: i32, z: i32) -> i32 {
    let ceil = sim_core::blast::motion::floor(world, x, z);
    if x < 0 || z < 0 || x >= world.nx as i32 || z >= world.nz as i32 || ceil <= 0 {
        return ceil;
    }
    let ux = x as u32;
    let uz = z as u32;
    let top_mat = world.material(ux, (ceil - 1) as u32, uz);
    if !matches!(top_mat, 4 | 5 | 13 | 14 | 16) {
        return ceil;
    }
    let mut y = ceil - 1;
    while y > 0 {
        let uy = (y - 1) as u32;
        if world.solid(ux, uy, uz) && !matches!(world.material(ux, uy, uz), 4 | 5 | 13 | 14 | 16) {
            return y;
        }
        y -= 1;
    }
    0
}

fn canonical_window_reason(raw: &str) -> &'static str {
    match raw {
        "future_diagonal" => "Diagonal",
        "window_unready" => "WindowUnready",
        "future_reach_lane" => "ReachLane",
        "current_reach" => "CurrentReach",
        "current_lane" => "CurrentLane",
        "future_stance_height" => "StanceHeight",
        "future_stance_span" => "StanceSpan",
        "future_departing_height" => "DepartingHeight",
        "future_departing_span" => "DepartingSpan",
        "future_vertical_step" => "VerticalStep",
        "window_no_handoff" => "NoHandoff",
        "window_no_brake" => "NoBrake",
        "window_speed_bound" => "SpeedBound",
        "window_tick_bound" => "TickBound",
        "landing_rejected" => "LandingRejected",
        "moving" => "MovingSource",
        "unsupported" => "Unsupported",
        "removed" => "Removed",
        "bounds" => "Bounds",
        "obstacle" => "Obstacle",
        "tilt" => "Tilt",
        "normal" => "Normal",
        "required_lift" => "RequiredLift",
        "drop_limit" => "DropLimit",
        "budget" => "Budget",
        _ => "OtherWindow",
    }
}

fn classify_stall_cause(
    u: &RangeUnit,
    had_path_before: bool,
    w_changed: bool,
    prev_head: i32,
    cruise: f64,
    escape_left: u32,
    needs_recovery: bool,
) -> String {
    let m = &u.motion;
    if m.path.is_empty() {
        if had_path_before || w_changed {
            return "ChangedWipe".to_string();
        }
        return "PathEmpty".to_string();
    }
    if escape_left > 0 || needs_recovery {
        return "RecoveryEscape".to_string();
    }
    let trace = m.anchor_trace();
    if m.blocked {
        let sub = trace
            .and_then(|t| t.transition.as_ref())
            .and_then(|p| p.first_refusal)
            .map(|r| canonical_window_reason(r.as_str()))
            .unwrap_or("Blocked");
        return format!("TerrainRefused({sub})");
    }
    if let Some(t) = trace {
        let any_rejected_landing = m.feet.iter().enumerate().any(|(i, f)| {
            !m.legs_lost[i]
                && !m.legs_buckled[i]
                && !f.planted()
                && f.support.readiness == Readiness::Rejected
        });
        if t.window_unready > 0 || t.window_limited > 0 {
            if let Some(raw) = t.window_reason {
                let mapped = canonical_window_reason(raw);
                if mapped == "WindowUnready" && any_rejected_landing {
                    return "LandingRejected".to_string();
                }
                return mapped.to_string();
            }
            if any_rejected_landing {
                return "LandingRejected".to_string();
            }
            return "WindowUnready".to_string();
        }
        if let Some((cmd_spd, want, _)) = t.motor_command {
            let cmd_abs = fx_f64(cmd_spd.abs());
            if cmd_spd == Fx::ZERO {
                if want != sim_core::drive::NO_WAY && want != prev_head {
                    return "PivotZeroSpeed".to_string();
                }
                return "CornerBrake".to_string();
            }
            if cmd_abs < cruise * 0.20 {
                return "CornerBrake".to_string();
            }
        }
    }
    "AccelRamp".to_string()
}

fn cross_2d(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn dist_point_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let abx = b[0] - a[0];
    let abz = b[1] - a[1];
    let len_sq = abx * abx + abz * abz;
    if len_sq <= 1e-12 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * abz) / len_sq).clamp(0.0, 1.0);
    let qx = a[0] + t * abx;
    let qz = a[1] + t * abz;
    (p[0] - qx).hypot(p[1] - qz)
}

fn convex_hull_and_com_margin_mm(
    mut pts: Vec<[f64; 2]>,
    com_xz_mm: [f64; 2],
) -> (Vec<[f64; 2]>, f64) {
    if pts.is_empty() {
        return (Vec::new(), -1000.0);
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);
    if pts.len() == 1 {
        let d = (com_xz_mm[0] - pts[0][0]).hypot(com_xz_mm[1] - pts[0][1]);
        return (pts, -d);
    }
    if pts.len() == 2 {
        let d = dist_point_to_segment(com_xz_mm, pts[0], pts[1]);
        return (pts, -d);
    }
    let mut lower: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2
            && cross_2d(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-9
        {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2
            && cross_2d(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 1e-9
        {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    let hull = lower;
    if hull.len() == 1 {
        let d = (com_xz_mm[0] - hull[0][0]).hypot(com_xz_mm[1] - hull[0][1]);
        return (hull, -d);
    }
    if hull.len() == 2 {
        let d = dist_point_to_segment(com_xz_mm, hull[0], hull[1]);
        return (hull, -d);
    }
    let mut inside = true;
    let mut min_inside_dist = f64::INFINITY;
    let mut min_seg_dist = f64::INFINITY;
    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        let edge_len = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-9);
        let signed = cross_2d(a, b, com_xz_mm) / edge_len;
        if signed < -1e-9 {
            inside = false;
        }
        min_inside_dist = min_inside_dist.min(signed);
        min_seg_dist = min_seg_dist.min(dist_point_to_segment(com_xz_mm, a, b));
    }
    if inside {
        (hull, min_inside_dist.max(0.0))
    } else {
        (hull, -min_seg_dist)
    }
}

struct SolvedLegMetrics {
    knee_deg: f64,
    signed_knee_deg: f64,
    shin_inverted: bool,
    shin_stretch_mm: f64,
    ext_pct: f64,
    contact_err_mm: f64,
    hip_mm: [f64; 3],
    knee_mm: [f64; 3],
    ankle_mm: [f64; 3],
}

fn solve_leg_metrics(
    rig: &LegRig,
    root: &Frame,
    world_target: V3,
    world_mm: f64,
) -> SolvedLegMetrics {
    let local = to_local(root, world_target);
    let hd = v3_f64(local.sub(rig.hip));
    let raw_dist = (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt();
    let max_len = (fx_f64(rig.l1) + fx_f64(rig.l2)).max(1e-6);
    let pose = rig.solve_contact(local);
    let hip_l = v3_f64(rig.hip);
    let knee_l = v3_f64(pose.knee);
    let ankle_l = v3_f64(pose.ankle);
    let u1 = [
        knee_l[0] - hip_l[0],
        knee_l[1] - hip_l[1],
        knee_l[2] - hip_l[2],
    ];
    let u2 = [
        ankle_l[0] - knee_l[0],
        ankle_l[1] - knee_l[1],
        ankle_l[2] - knee_l[2],
    ];
    let n1 = (u1[0] * u1[0] + u1[1] * u1[1] + u1[2] * u1[2])
        .sqrt()
        .max(1e-9);
    let n2 = (u2[0] * u2[0] + u2[1] * u2[1] + u2[2] * u2[2])
        .sqrt()
        .max(1e-9);
    let cos_ang =
        ((u1[0] * u2[0] + u1[1] * u2[1] + u1[2] * u2[2]) / (n1 * n2)).clamp(-1.0, 1.0);
    let knee_deg = cos_ang.acos().to_degrees();

    // Signed bend relative to authored `rig.bend` normal in the hip->ankle plane
    let axis = [
        ankle_l[0] - hip_l[0],
        ankle_l[1] - hip_l[1],
        ankle_l[2] - hip_l[2],
    ];
    let axis_len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2])
        .sqrt()
        .max(1e-9);
    let ux = [axis[0] / axis_len, axis[1] / axis_len, axis[2] / axis_len];
    let ra_raw = v3_f64(rig.rest_axis);
    let ra_n = (ra_raw[0] * ra_raw[0] + ra_raw[1] * ra_raw[1] + ra_raw[2] * ra_raw[2]).sqrt();
    let rest_axis = if ra_n > 1e-9 {
        [ra_raw[0] / ra_n, ra_raw[1] / ra_n, ra_raw[2] / ra_n]
    } else {
        [0.0, -1.0, 0.0]
    };
    let bend = v3_f64(rig.bend);
    let b_dot_r = bend[0] * rest_axis[0] + bend[1] * rest_axis[1] + bend[2] * rest_axis[2];
    let bp_raw = [
        bend[0] - rest_axis[0] * b_dot_r,
        bend[1] - rest_axis[1] * b_dot_r,
        bend[2] - rest_axis[2] * b_dot_r,
    ];
    let bp_n = (bp_raw[0] * bp_raw[0] + bp_raw[1] * bp_raw[1] + bp_raw[2] * bp_raw[2]).sqrt();
    let b_perp = if bp_n > 1e-9 {
        [bp_raw[0] / bp_n, bp_raw[1] / bp_n, bp_raw[2] / bp_n]
    } else {
        bend
    };
    let k_pole = 1.0 + (rest_axis[0] * ux[0] + rest_axis[1] * ux[1] + rest_axis[2] * ux[2]);
    let pole = if k_pole > 1.0 / 64.0 {
        let sc = (b_perp[0] * ux[0] + b_perp[1] * ux[1] + b_perp[2] * ux[2]) / k_pole;
        [
            b_perp[0] - (rest_axis[0] + ux[0]) * sc,
            b_perp[1] - (rest_axis[1] + ux[1]) * sc,
            b_perp[2] - (rest_axis[2] + ux[2]) * sc,
        ]
    } else {
        b_perp
    };
    let u1_proj = u1[0] * ux[0] + u1[1] * ux[1] + u1[2] * ux[2];
    let knee_perp = [
        u1[0] - ux[0] * u1_proj,
        u1[1] - ux[1] * u1_proj,
        u1[2] - ux[2] * u1_proj,
    ];
    let bend_dot = knee_perp[0] * pole[0] + knee_perp[1] * pole[1] + knee_perp[2] * pole[2];
    let sign = if bend_dot < -1e-6 { -1.0 } else { 1.0 };
    let signed_knee_deg = sign * knee_deg;

    let authored_l1 = fx_f64(rig.l1);
    let authored_l2 = fx_f64(rig.l2);
    let shin_stretch_mm = (n2 - authored_l2).abs() * world_mm;
    let ext_pct = (raw_dist / max_len) * 100.0;

    let hip_w = v3_f64(to_world(root, rig.hip));
    let knee_w = v3_f64(to_world(root, pose.knee));
    let ankle_w = v3_f64(to_world(root, pose.ankle));
    let reverse_knee = bend[0] < -0.2;
    let shin_up_local = if reverse_knee {
        u2[1] >= 0.12 * authored_l2 && (u2[0] <= 0.0 || u2[1] >= authored_l2 * 0.25)
    } else {
        u2[1] >= 0.12 * authored_l2
    };
    let shin_up_world = ankle_w[1] > knee_w[1] + 0.12 * authored_l2;
    let shin_inverted = bend_dot < -1e-3 * authored_l1 || (shin_up_local && shin_up_world);
    let tgt_w = v3_f64(world_target);
    let contact_err_mm = ((ankle_w[0] - tgt_w[0]).powi(2)
        + (ankle_w[1] - tgt_w[1]).powi(2)
        + (ankle_w[2] - tgt_w[2]).powi(2))
    .sqrt()
        * world_mm;

    SolvedLegMetrics {
        knee_deg,
        signed_knee_deg,
        shin_inverted,
        shin_stretch_mm,
        ext_pct,
        contact_err_mm,
        hip_mm: [hip_w[0] * world_mm, hip_w[1] * world_mm, hip_w[2] * world_mm],
        knee_mm: [
            knee_w[0] * world_mm,
            knee_w[1] * world_mm,
            knee_w[2] * world_mm,
        ],
        ankle_mm: [
            ankle_w[0] * world_mm,
            ankle_w[1] * world_mm,
            ankle_w[2] * world_mm,
        ],
    }
}

#[inline]
fn swing_ease_f64(q: f64) -> f64 {
    if q <= 0.0 {
        return 0.0;
    }
    if q >= 1.0 {
        return 1.0;
    }
    let sm = q * q * (3.0 - 2.0 * q);
    let q5 = if q <= 0.06 {
        0.0
    } else {
        let u = ((q - 0.06) / 0.94).min(1.0);
        u * u * u * (10.0 + u * (6.0 * u - 15.0))
    };
    (0.25 * sm + 0.75 * q5).clamp(0.0, 1.0)
}

#[inline]
fn swing_arc_f64(q: f64) -> f64 {
    const APEX: f64 = 0.46;
    if q <= 0.0 || q >= 1.0 {
        return 0.0;
    }
    if (q - APEX).abs() < 1e-12 {
        return 1.0;
    }
    if q < APEX {
        let u = (q / APEX).min(1.0);
        u * u * (3.0 - 2.0 * u)
    } else {
        let u = ((q - APEX) / (1.0 - APEX)).min(1.0);
        let om = 1.0 - u;
        om * om * (1.0 + 2.0 * u)
    }
}

#[inline]
fn eval_swing_y_mode_f64(
    y0: f64,
    y1: f64,
    clearance: f64,
    moving_recovery: bool,
    ledge_mode: Option<bool>,
    q: f64,
) -> f64 {
    if q <= 0.0 {
        return y0;
    }
    if q >= 1.0 {
        return y1;
    }
    let eased = swing_ease_f64(q);
    let bell = swing_arc_f64(q);
    let credit = (y0 - y1).max(0.0) * 0.5;
    let dy = y1 - y0;
    let eff_clr = (clearance - credit).max(0.0);
    let chord_y = y0 + dy * eased + bell * eff_clr;
    if clearance <= 0.0 || moving_recovery {
        return chord_y;
    }
    let use_ledge = ledge_mode.unwrap_or_else(|| {
        let dy_abs = dy.abs();
        if dy_abs <= 1.75 {
            return false;
        }
        let chord_a = y0 + dy * swing_ease_f64(0.22) + swing_arc_f64(0.22) * eff_clr;
        let chord_b = y0 + dy * swing_ease_f64(0.78) + swing_arc_f64(0.78) * eff_clr;
        (y0.max(y1) + 0.25 - chord_a.min(chord_b)) > 0.125
    });
    if !use_ledge {
        return chord_y;
    }
    if y1 >= y0 {
        let rise = y1 - y0;
        let r_up = if q >= 0.20 {
            1.0
        } else {
            let u = q / 0.20;
            u * u * (3.0 - 2.0 * u)
        };
        let base_y = y0 + rise * r_up;
        let min_crown = (clearance * 0.25).max(0.25);
        let crown = (clearance - 0.5 * rise).max(min_crown.min(clearance)).min(clearance);
        base_y + bell * crown
    } else {
        let drop = y0 - y1;
        let r_dn = if q <= 0.80 {
            1.0
        } else {
            let u = (q - 0.80) / 0.20;
            let om = 1.0 - u;
            om * om * (1.0 + 2.0 * u)
        };
        let base_y = y1 + drop * r_dn;
        let min_crown = (clearance * 0.25).min(4.0).max(0.25);
        let crown = (clearance - drop).max(min_crown.min(clearance)).min(clearance);
        base_y + bell * crown
    }
}

#[inline]
fn eval_swing_point_u(arc: &SwingArcSnap, clearance_override: f64, q: f64) -> [f64; 3] {
    let base_y = eval_swing_y_mode_f64(
        arc.from_pos[1],
        arc.goal_pos[1],
        clearance_override,
        arc.moving_recovery,
        arc.ledge_mode,
        q,
    );
    if let Some((p0, q0)) = arc.pivot {
        if q <= q0 {
            return p0;
        }
        if q >= 1.0 {
            return arc.goal_pos;
        }
        let e0 = swing_ease_f64(q0);
        let denom_e = 1.0 - e0;
        let u_e = if denom_e <= 1e-3 {
            1.0
        } else {
            ((swing_ease_f64(q) - e0) / denom_e).clamp(0.0, 1.0)
        };
        let x = p0[0] + (arc.goal_pos[0] - p0[0]) * u_e;
        let z = p0[2] + (arc.goal_pos[2] - p0[2]) * u_e;
        let denom_q = 1.0 - q0;
        let u_q = if denom_q <= 1e-3 {
            1.0
        } else {
            ((q - q0) / denom_q).clamp(0.0, 1.0)
        };
        let om = 1.0 - u_q;
        let decay = om * om * (1.0 + 2.0 * u_q);
        let ref_y0 = eval_swing_y_mode_f64(
            arc.from_pos[1],
            arc.goal_pos[1],
            clearance_override,
            arc.moving_recovery,
            arc.ledge_mode,
            q0,
        );
        return [x, base_y + (p0[1] - ref_y0) * decay, z];
    }
    let e = swing_ease_f64(q);
    [
        arc.from_pos[0] + (arc.goal_pos[0] - arc.from_pos[0]) * e,
        base_y,
        arc.from_pos[2] + (arc.goal_pos[2] - arc.from_pos[2]) * e,
    ]
}

#[inline]
fn swing_arc_tick_deriv_u(arc: &SwingArcSnap, q0: f64, q1: f64, at_end: bool) -> [f64; 3] {
    let dq = q1 - q0;
    if dq <= 1e-5 {
        return [0.0; 3];
    }
    let eps = (dq * 0.02).clamp(1e-4, 2e-3);
    if at_end {
        let qa = (q1 - eps).max(q0);
        let span = (q1 - qa).max(1e-6);
        let p1 = eval_swing_point_u(arc, arc.clearance, q1);
        let pa = eval_swing_point_u(arc, arc.clearance, qa);
        std::array::from_fn(|a| (p1[a] - pa[a]) * (dq / span))
    } else {
        let qb = (q0 + eps).min(q1);
        let span = (qb - q0).max(1e-6);
        let pb = eval_swing_point_u(arc, arc.clearance, qb);
        let p0 = eval_swing_point_u(arc, arc.clearance, q0);
        std::array::from_fn(|a| (pb[a] - p0[a]) * (dq / span))
    }
}

#[inline]
fn hermite_residual_u(
    r0: [f64; 3],
    r1: [f64; 3],
    raw_m0: [f64; 3],
    m1: [f64; 3],
    max_m0: f64,
    t: f64,
) -> [f64; 3] {
    let raw_len = (raw_m0[0] * raw_m0[0] + raw_m0[1] * raw_m0[1] + raw_m0[2] * raw_m0[2]).sqrt();
    let m0 = if raw_len > max_m0 && raw_len > 1e-9 {
        let s = max_m0 / raw_len;
        [raw_m0[0] * s, raw_m0[1] * s, raw_m0[2] * s]
    } else {
        raw_m0
    };
    let om = 1.0 - t;
    let h00 = om * om * (1.0 + 2.0 * t);
    let h10 = t * om * om;
    let h01 = t * t * (3.0 - 2.0 * t);
    let h11 = t * t * (t - 1.0);
    std::array::from_fn(|a| r0[a] * h00 + m0[a] * h10 + r1[a] * h01 + m1[a] * h11)
}

#[inline]
fn hermite_monotone_1d_f64(p0: f64, p1: f64, m0: f64, m1: f64, t: f64) -> f64 {
    let delta = p1 - p0;
    if delta.abs() <= 1e-6 {
        return p1;
    }
    let mut a0 = if m0 * delta <= 0.0 { 0.0 } else { m0 };
    let mut a1 = if m1 * delta <= 0.0 { 0.0 } else { m1 };
    let al = a0 / delta;
    let be = a1 / delta;
    let r2 = al * al + be * be;
    if r2 > 9.0 {
        let tau = 3.0 / r2.sqrt();
        a0 *= tau;
        a1 *= tau;
    }
    eval_hermite_1d(p0, p1, a0, a1, t)
}

fn interpolate_foot_subtick_u(
    was_pos: [f64; 3],
    was_vel: [f64; 3],
    prev_swing: Option<SwingArcSnap>,
    now_pos: [f64; 3],
    cur_swing: Option<SwingArcSnap>,
    t: f64,
) -> ([f64; 3], [f64; 3]) {
    let len3 = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if let Some(arc) = cur_swing {
        let prev_p = match prev_swing {
            Some(old) if old.progress < arc.progress => old.progress.clamp(0.0, arc.progress),
            Some(old) => match arc.pivot {
                Some((_, q0)) if q0 < arc.progress && (arc.progress - q0) <= 0.35 => q0.max(0.0),
                _ if arc.progress <= 0.35 && old.progress > 0.50 => 0.0,
                _ => arc.progress.clamp(0.0, 1.0),
            },
            None => 0.0,
        };
        if arc.progress > prev_p + 1e-6 {
            let p0_arc = eval_swing_point_u(&arc, arc.clearance, prev_p);
            let p1_arc = eval_swing_point_u(&arc, arc.clearance, arc.progress);
            let d0_arc = swing_arc_tick_deriv_u(&arc, prev_p, arc.progress, false);
            let d1_arc = swing_arc_tick_deriv_u(&arc, prev_p, arc.progress, true);
            let r0: [f64; 3] = std::array::from_fn(|a| was_pos[a] - p0_arc[a]);
            let r1: [f64; 3] = std::array::from_fn(|a| now_pos[a] - p1_arc[a]);
            let v0_eff = if prev_swing.is_some() {
                was_vel
            } else {
                [0.0; 3]
            };
            let dr: [f64; 3] = std::array::from_fn(|a| r1[a] - r0[a]);
            let max_m0 = (2.5 * len3(dr) + len3(v0_eff) + len3(d0_arc))
                .min(12.0)
                .max(0.05);
            let m_r1: [f64; 3] = if len3(r1) > 1e-3 {
                std::array::from_fn(|a| dr[a] * 0.25)
            } else {
                [0.0; 3]
            };
            let end_vel: [f64; 3] = std::array::from_fn(|a| d1_arc[a] + m_r1[a]);
            if t <= 0.0 {
                return (was_pos, end_vel);
            }
            if t >= 1.0 {
                return (now_pos, end_vel);
            }
            let t = t.clamp(0.0, 1.0);
            let q_t = prev_p + (arc.progress - prev_p) * t;
            let p_arc = eval_swing_point_u(&arc, arc.clearance, q_t);
            let raw_m0: [f64; 3] = std::array::from_fn(|a| v0_eff[a] - d0_arc[a]);
            let res = hermite_residual_u(r0, r1, raw_m0, m_r1, max_m0, t);
            return (std::array::from_fn(|a| p_arc[a] + res[a]), end_vel);
        }
        let chord: [f64; 3] = std::array::from_fn(|a| now_pos[a] - was_pos[a]);
        if len3(chord) <= 1e-5 {
            return (now_pos, [0.0; 3]);
        }
        let v0_eff = if prev_swing.is_some() {
            was_vel
        } else {
            [0.0; 3]
        };
        let end_vel: [f64; 3] = std::array::from_fn(|a| chord[a] * 0.75);
        if t <= 0.0 {
            return (was_pos, end_vel);
        }
        if t >= 1.0 {
            return (now_pos, end_vel);
        }
        let t = t.clamp(0.0, 1.0);
        let max_m0 = (1.5 * len3(chord) + len3(v0_eff)).min(12.0).max(0.05);
        let raw_m0: [f64; 3] = std::array::from_fn(|a| v0_eff[a] - chord[a]);
        let m1: [f64; 3] = std::array::from_fn(|a| chord[a] * -0.25);
        let res = hermite_residual_u([0.0; 3], [0.0; 3], raw_m0, m1, max_m0, t);
        let pos: [f64; 3] =
            std::array::from_fn(|a| was_pos[a] + chord[a] * t + res[a]);
        return (pos, end_vel);
    }
    if let Some(old) = prev_swing {
        let prev_p = old.progress.clamp(0.0, 1.0);
        let dg: [f64; 3] = std::array::from_fn(|a| now_pos[a] - old.goal_pos[a]);
        if prev_p < 1.0 - 1e-5 && len3(dg) <= 8.0 {
            if t <= 0.0 {
                return (was_pos, [0.0; 3]);
            }
            if t >= 1.0 {
                return (now_pos, [0.0; 3]);
            }
            let t = t.clamp(0.0, 1.0);
            let q_t = prev_p + (1.0 - prev_p) * t;
            let p_arc = eval_swing_point_u(&old, old.clearance, q_t);
            let p0_arc = eval_swing_point_u(&old, old.clearance, prev_p);
            let d0_arc = swing_arc_tick_deriv_u(&old, prev_p, 1.0, false);
            let r0: [f64; 3] = std::array::from_fn(|a| was_pos[a] - p0_arc[a]);
            let r1: [f64; 3] = dg;
            let dr: [f64; 3] = std::array::from_fn(|a| r1[a] - r0[a]);
            let max_m0 = (2.5 * len3(dr) + len3(was_vel) + len3(d0_arc))
                .min(12.0)
                .max(0.05);
            let raw_m0: [f64; 3] = std::array::from_fn(|a| was_vel[a] - d0_arc[a]);
            let res = hermite_residual_u(r0, r1, raw_m0, [0.0; 3], max_m0, t);
            let mut p: [f64; 3] = std::array::from_fn(|a| p_arc[a] + res[a]);
            p[1] = p[1].max(was_pos[1].min(now_pos[1]));
            return (p, [0.0; 3]);
        }
    }
    let step: [f64; 3] = std::array::from_fn(|a| now_pos[a] - was_pos[a]);
    if len3(step) <= 1e-5 {
        return (now_pos, [0.0; 3]);
    }
    if t <= 0.0 {
        return (was_pos, [0.0; 3]);
    }
    if t >= 1.0 {
        return (now_pos, [0.0; 3]);
    }
    let t = t.clamp(0.0, 1.0);
    let pos: [f64; 3] = std::array::from_fn(|a| {
        hermite_monotone_1d_f64(was_pos[a], now_pos[a], was_vel[a], 0.0, t)
    });
    (pos, [0.0; 3])
}

#[inline]
fn hermite_1d_tangent(ym1: f64, y0: f64, y1: f64) -> f64 {
    let d0 = y0 - ym1;
    let d1 = y1 - y0;
    if d0 * d1 <= 0.0 || d0.abs() < 1e-9 || d1.abs() < 1e-9 {
        0.0
    } else {
        let raw = 0.5 * (d0 + d1);
        let cap = 3.0 * d0.abs().min(d1.abs());
        raw.clamp(-cap, cap)
    }
}

#[inline]
fn eval_hermite_1d(y0: f64, y1: f64, m0: f64, m1: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + (t3 - 2.0 * t2 + t) * m0
        + (-2.0 * t3 + 3.0 * t2) * y1
        + (t3 - t2) * m1
}

fn solve_signed_knee_subtick(
    rig: &LegRig,
    root_base: [f64; 3],
    head_rad: f64,
    up_raw: [f64; 3],
    foot_w: [f64; 3],
) -> f64 {
    let un = (up_raw[0] * up_raw[0] + up_raw[1] * up_raw[1] + up_raw[2] * up_raw[2]).sqrt();
    let fy = if un > 1e-9 {
        [up_raw[0] / un, up_raw[1] / un, up_raw[2] / un]
    } else {
        [0.0, 1.0, 0.0]
    };
    let (ch, sh) = (head_rad.cos(), head_rad.sin());
    let f_dot_y = ch * fy[0] + sh * fy[2];
    let rx_raw = [ch - fy[0] * f_dot_y, -fy[1] * f_dot_y, sh - fy[2] * f_dot_y];
    let rxn = (rx_raw[0] * rx_raw[0] + rx_raw[1] * rx_raw[1] + rx_raw[2] * rx_raw[2]).sqrt();
    let fx_ax = if rxn > 1e-9 {
        [rx_raw[0] / rxn, rx_raw[1] / rxn, rx_raw[2] / rxn]
    } else {
        [1.0, 0.0, 0.0]
    };
    let fz_ax = [
        fx_ax[1] * fy[2] - fx_ax[2] * fy[1],
        fx_ax[2] * fy[0] - fx_ax[0] * fy[2],
        fx_ax[0] * fy[1] - fx_ax[1] * fy[0],
    ];
    let dw = [
        foot_w[0] - root_base[0],
        foot_w[1] - root_base[1],
        foot_w[2] - root_base[2],
    ];
    let local = [
        dw[0] * fx_ax[0] + dw[1] * fx_ax[1] + dw[2] * fx_ax[2],
        dw[0] * fy[0] + dw[1] * fy[1] + dw[2] * fy[2],
        dw[0] * fz_ax[0] + dw[1] * fz_ax[1] + dw[2] * fz_ax[2],
    ];
    let hip = v3_f64(rig.hip);
    let hd = [local[0] - hip[0], local[1] - hip[1], local[2] - hip[2]];
    let len = (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt();
    let l1 = fx_f64(rig.l1);
    let l2 = fx_f64(rig.l2);
    let max_l = l1 + l2;
    let min_l = (l1 - l2).abs().max(0.001);
    let ankle_rest = v3_f64(rig.ankle);
    let rest_len = ((ankle_rest[0] - hip[0]).powi(2)
        + (ankle_rest[1] - hip[1]).powi(2)
        + (ankle_rest[2] - hip[2]).powi(2))
    .sqrt();
    let r_cap = (max_l * 0.990).max((rest_len + max_l * 0.008).min(max_l * 0.994));
    let r_soft = (max_l * 0.90).max(rest_len).min(r_cap);
    let dist_k = if len <= r_soft {
        len.max(min_l)
    } else {
        let delta_max = r_cap - r_soft;
        if delta_max <= 0.001 {
            len.clamp(min_l, r_cap)
        } else {
            let x = len - r_soft;
            (r_soft + (delta_max * x) / (delta_max + x)).max(min_l)
        }
    };
    let u = if len > 0.001 {
        [hd[0] / len, hd[1] / len, hd[2] / len]
    } else {
        [0.0, -1.0, 0.0]
    };
    let a = (l1 * l1 - l2 * l2 + dist_k * dist_k) / (2.0 * dist_k.max(1e-6));
    let h = (l1 * l1 - a * a).max(0.0).sqrt();
    let ra_raw = v3_f64(rig.rest_axis);
    let ra_n = (ra_raw[0] * ra_raw[0] + ra_raw[1] * ra_raw[1] + ra_raw[2] * ra_raw[2]).sqrt();
    let rest_axis = if ra_n > 1e-9 {
        [ra_raw[0] / ra_n, ra_raw[1] / ra_n, ra_raw[2] / ra_n]
    } else {
        [0.0, -1.0, 0.0]
    };
    let bend = v3_f64(rig.bend);
    let b_dot_r = bend[0] * rest_axis[0] + bend[1] * rest_axis[1] + bend[2] * rest_axis[2];
    let bp_raw = [
        bend[0] - rest_axis[0] * b_dot_r,
        bend[1] - rest_axis[1] * b_dot_r,
        bend[2] - rest_axis[2] * b_dot_r,
    ];
    let bp_n = (bp_raw[0] * bp_raw[0] + bp_raw[1] * bp_raw[1] + bp_raw[2] * bp_raw[2]).sqrt();
    let b_perp = if bp_n > 1e-9 {
        [bp_raw[0] / bp_n, bp_raw[1] / bp_n, bp_raw[2] / bp_n]
    } else {
        bend
    };
    let k_pole = 1.0 + (rest_axis[0] * u[0] + rest_axis[1] * u[1] + rest_axis[2] * u[2]);
    let pole = if k_pole > 1.0 / 64.0 {
        let scale = (b_perp[0] * u[0] + b_perp[1] * u[1] + b_perp[2] * u[2]) / k_pole;
        [
            b_perp[0] - (rest_axis[0] + u[0]) * scale,
            b_perp[1] - (rest_axis[1] + u[1]) * scale,
            b_perp[2] - (rest_axis[2] + u[2]) * scale,
        ]
    } else {
        b_perp
    };
    let p_dot_u = pole[0] * u[0] + pole[1] * u[1] + pole[2] * u[2];
    let n_raw = [
        pole[0] - u[0] * p_dot_u,
        pole[1] - u[1] * p_dot_u,
        pole[2] - u[2] * p_dot_u,
    ];
    let nn = (n_raw[0] * n_raw[0] + n_raw[1] * n_raw[1] + n_raw[2] * n_raw[2]).sqrt();
    let n_dir = if nn > 1e-6 {
        [n_raw[0] / nn, n_raw[1] / nn, n_raw[2] / nn]
    } else {
        [0.0, 1.0, 0.0]
    };
    let hard_cap = max_l * 0.999;
    let ankle_margin = (4.0 / 5000.0f64).min(max_l / 2000.0);
    let r_ankle = (hard_cap - ankle_margin).max(min_l);
    let dist_a = if len <= min_l {
        min_l
    } else if len <= r_ankle || ankle_margin <= 1e-7 {
        len.min(hard_cap)
    } else {
        let x = len - r_ankle;
        r_ankle + (ankle_margin * x) / (ankle_margin + x)
    };
    let knee_l = [
        hip[0] + u[0] * a + n_dir[0] * h,
        hip[1] + u[1] * a + n_dir[1] * h,
        hip[2] + u[2] * a + n_dir[2] * h,
    ];
    let ankle_l = [
        hip[0] + u[0] * dist_a,
        hip[1] + u[1] * dist_a,
        hip[2] + u[2] * dist_a,
    ];
    let u1 = [knee_l[0] - hip[0], knee_l[1] - hip[1], knee_l[2] - hip[2]];
    let u2 = [
        ankle_l[0] - knee_l[0],
        ankle_l[1] - knee_l[1],
        ankle_l[2] - knee_l[2],
    ];
    let u1_n = (u1[0] * u1[0] + u1[1] * u1[1] + u1[2] * u1[2])
        .sqrt()
        .max(1e-9);
    let u2_n = (u2[0] * u2[0] + u2[1] * u2[1] + u2[2] * u2[2])
        .sqrt()
        .max(1e-9);
    let cos_ang =
        ((u1[0] * u2[0] + u1[1] * u2[1] + u1[2] * u2[2]) / (u1_n * u2_n)).clamp(-1.0, 1.0);
    let ang_deg = cos_ang.acos().to_degrees();
    let kp_dot_b = n_dir[0] * pole[0] + n_dir[1] * pole[1] + n_dir[2] * pole[2];
    let sign = if h > 1e-6 && kp_dot_b < -1e-6 {
        -1.0
    } else {
        1.0
    };
    sign * ang_deg
}

fn percentile_u64(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (sorted.len() * pct / 100).min(sorted.len() - 1);
    sorted[idx]
}

fn percentile_f64(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (sorted.len() * pct / 100).min(sorted.len() - 1);
    sorted[idx]
}

fn apply_faults(r: &mut BlastRange, sever_legs: &[usize], shove_xz: Option<[f64; 2]>) {
    let Some(u) = r.units.get_mut(0) else {
        return;
    };
    for &leg in sever_legs {
        if leg < u.motion.legs_lost.len() {
            u.motion.legs_lost[leg] = true;
        }
    }
    if let Some([vx, vz]) = shove_xz {
        let impulse = V3::new(
            Fx::from_ratio((vx * 1000.0).round() as i32, 1000),
            Fx::ZERO,
            Fx::from_ratio((vz * 1000.0).round() as i32, 1000),
        );
        u.motion.shove = u.motion.shove.add(impulse);
    }
}

#[derive(Clone, Copy)]
struct RetargetController {
    start_xz: [f64; 2],
    goal: [i32; 2],
    locked_final: bool,
    orders_issued: u32,
    post_order_ticks_left: u32,
    min_retarget_spd_pct: f64,
}

impl RetargetController {
    fn new(start_xz: [f64; 2], goal: [i32; 2]) -> Self {
        Self {
            start_xz,
            goal,
            locked_final: false,
            orders_issued: 0,
            post_order_ticks_left: 0,
            min_retarget_spd_pct: 100.0,
        }
    }

    fn maybe_issue(&mut self, r: &mut BlastRange, tick_idx: u32) {
        if self.locked_final || tick_idx == 0 || tick_idx % 45 != 0 {
            return;
        }
        let Some(u) = r.units.first() else {
            return;
        };
        let cur = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let dist = (cur[0] - self.goal[0] as f64).hypot(cur[1] - self.goal[1] as f64);
        if dist <= 24.0 {
            return;
        }
        if dist <= 110.0 || tick_idx >= 180 {
            let _ = r.battle_order(0, Order::Move, Some(self.goal));
            self.locked_final = true;
            self.orders_issued += 1;
            self.post_order_ticks_left = 8;
            return;
        }
        let cdx = self.goal[0] as f64 - self.start_xz[0];
        let cdz = self.goal[1] as f64 - self.start_xz[1];
        let clen = cdx.hypot(cdz).max(1.0);
        let px = -cdz / clen;
        let pz = cdx / clen;
        let sign = if self.orders_issued % 2 == 0 {
            1.0
        } else {
            -1.0
        };
        let max_x = r.world.nx as i32 - 56;
        let max_z = r.world.nz as i32 - 56;
        let cand_a = [
            (self.goal[0] as f64 + sign * 26.0 * px)
                .round()
                .clamp(56.0, max_x as f64) as i32,
            (self.goal[1] as f64 + sign * 26.0 * pz)
                .round()
                .clamp(56.0, max_z as f64) as i32,
        ];
        if !r.battle_order(0, Order::Move, Some(cand_a)) {
            let cand_b = [
                (self.goal[0] as f64 - sign * 26.0 * px)
                    .round()
                    .clamp(56.0, max_x as f64) as i32,
                (self.goal[1] as f64 - sign * 26.0 * pz)
                    .round()
                    .clamp(56.0, max_z as f64) as i32,
            ];
            if !r.battle_order(0, Order::Move, Some(cand_b)) {
                let _ = r.battle_order(0, Order::Move, Some(self.goal));
            }
        }
        self.orders_issued += 1;
        self.post_order_ticks_left = 8;
    }

    fn observe_speed_pct(&mut self, spd_pct: f64) {
        if self.post_order_ticks_left > 0 {
            self.post_order_ticks_left -= 1;
            self.min_retarget_spd_pct = self.min_retarget_spd_pct.min(spd_pct);
        }
    }
}

#[derive(Clone)]
struct PivotController {
    start_i32: [i32; 2],
    ring: [[i32; 2]; 4],
    goal: [i32; 2],
    locked_final: bool,
    orders_issued: u32,
}

impl PivotController {
    fn new(surface: EngineSurface, kind: RangeUnitKind, start: [i32; 2], goal: [i32; 2]) -> Self {
        let spin_anchor = if surface != EngineSurface::SCanyonCauseway
            && kind == RangeUnitKind::Walker04
        {
            [start[0].max(296), start[1].max(296)]
        } else {
            start
        };
        let ring = [
            pick_arena_spot(surface, spin_anchor, [40, 0], kind),
            pick_arena_spot(surface, spin_anchor, [0, 40], kind),
            pick_arena_spot(surface, spin_anchor, [-40, 0], kind),
            pick_arena_spot(surface, spin_anchor, [0, -40], kind),
        ];
        Self {
            start_i32: spin_anchor,
            ring,
            goal,
            locked_final: false,
            orders_issued: 0,
        }
    }

    fn issue_initial(&mut self, r: &mut BlastRange) {
        if let Some(u) = r.units.first_mut() {
            if u.kind == RangeUnitKind::Walker04
                && (u.motion.pos[0] < Fx::from_int(self.start_i32[0])
                    || u.motion.pos[2] < Fx::from_int(self.start_i32[1]))
            {
                u.motion.pos[0] = u.motion.pos[0].max(Fx::from_int(self.start_i32[0]));
                u.motion.pos[2] = u.motion.pos[2].max(Fx::from_int(self.start_i32[1]));
                u.at[0] = u.motion.pos[0].to_int_trunc();
                u.at[2] = u.motion.pos[2].to_int_trunc();
                u.update_pose(0);
            }
        }
        let aim = [self.start_i32[0] + 120, FLOOR + 8, self.start_i32[1]];
        let _ = r.battle_order(
            0,
            Order::Pilot {
                throttle: 0,
                turn: 1,
                aim,
                fire: false,
            },
            None,
        );
        self.orders_issued += 1;
    }

    fn maybe_issue(&mut self, r: &mut BlastRange, tick_idx: u32) {
        match tick_idx {
            90 => {
                let aim = [self.start_i32[0] - 120, FLOOR + 8, self.start_i32[1]];
                let _ = r.battle_order(
                    0,
                    Order::Pilot {
                        throttle: 0,
                        turn: -1,
                        aim,
                        fire: false,
                    },
                    None,
                );
                self.orders_issued += 1;
            }
            180 => {
                let _ = r.battle_order(0, Order::Move, Some(self.ring[0]));
                self.orders_issued += 1;
            }
            212 => {
                let _ = r.battle_order(0, Order::Move, Some(self.ring[1]));
                self.orders_issued += 1;
            }
            244 => {
                let _ = r.battle_order(0, Order::Move, Some(self.ring[2]));
                self.orders_issued += 1;
            }
            276 => {
                let _ = r.battle_order(0, Order::Move, Some(self.ring[3]));
                self.orders_issued += 1;
            }
            308 => {
                let _ = r.battle_order(0, Order::Move, Some(self.goal));
                self.locked_final = true;
                self.orders_issued += 1;
            }
            _ => {}
        }
    }

    fn is_stationary_spin(&self, tick_idx: u32) -> bool {
        tick_idx < 180
    }
}

#[derive(Clone)]
struct StrafeAimController {
    surface: EngineSurface,
    kind: RangeUnitKind,
    start_xz: [f64; 2],
    goal: [i32; 2],
    locked_final: bool,
    orders_issued: u32,
}

impl StrafeAimController {
    fn new(surface: EngineSurface, kind: RangeUnitKind, start_xz: [f64; 2], goal: [i32; 2]) -> Self {
        Self {
            surface,
            kind,
            start_xz,
            goal,
            locked_final: false,
            orders_issued: 0,
        }
    }

    fn maybe_issue(&mut self, r: &mut BlastRange, tick_idx: u32) {
        let heavy = matches!(self.kind, RangeUnitKind::Spider | RangeUnitKind::Walker04);
        let period = if heavy { 24 } else { 16 };
        if self.locked_final || tick_idx == 0 || tick_idx % period != 0 {
            return;
        }
        let Some(u) = r.units.first() else {
            return;
        };
        let cur = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let rem = (cur[0] - self.goal[0] as f64).hypot(cur[1] - self.goal[1] as f64);
        if rem <= 110.0 || tick_idx >= 192 {
            let _ = r.battle_order(0, Order::Move, Some(self.goal));
            self.locked_final = true;
            self.orders_issued += 1;
            return;
        }
        let cdx = self.goal[0] as f64 - self.start_xz[0];
        let cdz = self.goal[1] as f64 - self.start_xz[1];
        let clen = cdx.hypot(cdz).max(1.0);
        let ux = cdx / clen;
        let uz = cdz / clen;
        let px = -uz;
        let pz = ux;
        let sign = if self.orders_issued % 2 == 0 {
            1.0
        } else {
            -1.0
        };
        let fwd_u = if heavy { 68.0 } else { 52.0 };
        let lat_u = if heavy { 18.0 } else { 28.0 };
        let anchor = [
            (cur[0] + ux * fwd_u).round() as i32,
            (cur[1] + uz * fwd_u).round() as i32,
        ];
        let lat = [
            (sign * lat_u * px).round() as i32,
            (sign * lat_u * pz).round() as i32,
        ];
        let wp = pick_arena_spot(self.surface, anchor, lat, self.kind);
        if !r.battle_order(0, Order::Move, Some(wp)) {
            let _ = r.battle_order(0, Order::Move, Some(self.goal));
        }
        self.orders_issued += 1;
    }
}

#[derive(Clone)]
struct SlalomController {
    kind: RangeUnitKind,
    gates: Vec<[i32; 2]>,
    gate_idx: usize,
    ticks_on_gate: u32,
    orders_issued: u32,
}

impl SlalomController {
    fn new(surface: EngineSurface, kind: RangeUnitKind, start: [i32; 2], goal: [i32; 2]) -> Self {
        let cdx = (goal[0] - start[0]) as f64;
        let cdz = (goal[1] - start[1]) as f64;
        let clen = cdx.hypot(cdz).max(1.0);
        let ux = cdx / clen;
        let uz = cdz / clen;
        let px = -uz;
        let pz = ux;
        let lat_u = if kind == RangeUnitKind::Walker04 {
            16.0
        } else {
            28.0
        };
        let mut gates = Vec::with_capacity(9);
        for k in 0..8 {
            let s = (45.0 * (k + 1) as f64).min(clen - 36.0).max(32.0);
            let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
            let base = [
                (start[0] as f64 + ux * s).round() as i32,
                (start[1] as f64 + uz * s).round() as i32,
            ];
            let off = [
                (sign * lat_u * px).round() as i32,
                (sign * lat_u * pz).round() as i32,
            ];
            gates.push(pick_arena_spot(surface, base, off, kind));
        }
        gates.push(goal);
        Self {
            kind,
            gates,
            gate_idx: 0,
            ticks_on_gate: 0,
            orders_issued: 0,
        }
    }

    fn issue_initial(&mut self, r: &mut BlastRange) {
        while self.gate_idx + 1 < self.gates.len()
            && !r.battle_order(0, Order::Move, Some(self.gates[self.gate_idx]))
        {
            self.gate_idx += 1;
        }
        if self.gate_idx + 1 >= self.gates.len() {
            let _ = r.battle_order(0, Order::Move, Some(self.gates[self.gate_idx]));
        }
        self.orders_issued += 1;
    }

    fn maybe_issue(&mut self, r: &mut BlastRange) {
        if self.gate_idx + 1 >= self.gates.len() {
            return;
        }
        self.ticks_on_gate += 1;
        let Some(u) = r.units.first() else {
            return;
        };
        let cur = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let g = self.gates[self.gate_idx];
        let dist = (cur[0] - g[0] as f64).hypot(cur[1] - g[1] as f64);
        let cap_r = if self.kind == RangeUnitKind::Walker04 {
            44.0
        } else {
            32.0
        };
        let stalled_gate = (self.ticks_on_gate >= 6
            && u.motion.path.is_empty()
            && !u.motion.searching())
            || u.motion.recovering();
        if dist <= cap_r || self.ticks_on_gate >= 90 || stalled_gate {
            self.gate_idx += 1;
            self.ticks_on_gate = 0;
            while self.gate_idx + 1 < self.gates.len()
                && !r.battle_order(0, Order::Move, Some(self.gates[self.gate_idx]))
            {
                self.gate_idx += 1;
            }
            if self.gate_idx + 1 >= self.gates.len() {
                let _ = r.battle_order(0, Order::Move, Some(self.gates[self.gate_idx]));
            }
            self.orders_issued += 1;
        }
    }

    fn on_final_goal(&self) -> bool {
        self.gate_idx + 1 >= self.gates.len()
    }
}

#[derive(Clone)]
struct SpamController {
    surface: EngineSurface,
    kind: RangeUnitKind,
    start_xz: [f64; 2],
    goal: [i32; 2],
    rng: fx::rng::Rng,
    next_tick: u32,
    phase: u32,
    holding: bool,
    locked_final: bool,
    orders_issued: u32,
}

impl SpamController {
    fn new(surface: EngineSurface, kind: RangeUnitKind, start_xz: [f64; 2], goal: [i32; 2]) -> Self {
        let seed = ((surface as u64) << 16) ^ (kind as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rng = fx::rng::Rng::new(seed ^ 0x7120_5A11, 17);
        let first_gap = 14 + rng.below(7);
        Self {
            surface,
            kind,
            start_xz,
            goal,
            rng,
            next_tick: first_gap,
            phase: 0,
            holding: false,
            locked_final: false,
            orders_issued: 0,
        }
    }

    fn maybe_issue(&mut self, r: &mut BlastRange, tick_idx: u32) {
        if self.locked_final {
            return;
        }
        if tick_idx >= 220 {
            let _ = r.battle_order(0, Order::Move, Some(self.goal));
            self.holding = false;
            self.locked_final = true;
            self.orders_issued += 1;
            return;
        }
        if tick_idx < self.next_tick {
            return;
        }
        let Some(u) = r.units.first() else {
            return;
        };
        let cur = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let cdx = self.goal[0] as f64 - self.start_xz[0];
        let cdz = self.goal[1] as f64 - self.start_xz[1];
        let clen = cdx.hypot(cdz).max(1.0);
        let ux = cdx / clen;
        let uz = cdz / clen;
        let px = -uz;
        let pz = ux;

        match self.phase % 5 {
            0 => {
                let _ = r.battle_order(0, Order::Move, Some(self.goal));
                self.holding = false;
            }
            1 => {
                let _ = r.battle_order(0, Order::Hold, None);
                self.holding = true;
            }
            2 => {
                let rev_base = [
                    (cur[0] - ux * 48.0).round() as i32,
                    (cur[1] - uz * 48.0).round() as i32,
                ];
                let rev_pt = pick_arena_spot(self.surface, rev_base, [0, 0], self.kind);
                let _ = r.battle_order(0, Order::Move, Some(rev_pt));
                self.holding = false;
            }
            3 => {
                let _ = r.battle_order(0, Order::Move, Some(self.goal));
                self.holding = false;
            }
            _ => {
                let sign = if self.rng.below(2) == 0 { 1.0 } else { -1.0 };
                let jog_base = [
                    (cur[0] + ux * 42.0).round() as i32,
                    (cur[1] + uz * 42.0).round() as i32,
                ];
                let jog_off = [
                    (sign * 42.0 * px).round() as i32,
                    (sign * 42.0 * pz).round() as i32,
                ];
                let jog_pt = pick_arena_spot(self.surface, jog_base, jog_off, self.kind);
                let _ = r.battle_order(0, Order::Move, Some(jog_pt));
                self.holding = false;
            }
        }
        self.phase += 1;
        self.orders_issued += 1;
        self.next_tick = tick_idx + 14 + self.rng.below(7);
    }
}

#[derive(Clone, Copy)]
struct ShoveMidswingController {
    prev_leg0_prog: f64,
    shove1_tick: Option<u32>,
    shove2_tick: Option<u32>,
}

impl ShoveMidswingController {
    fn new() -> Self {
        Self {
            prev_leg0_prog: 0.0,
            shove1_tick: None,
            shove2_tick: None,
        }
    }

    fn maybe_shove(&mut self, r: &mut BlastRange, tick_idx: u32, start_delay: Option<u32>) {
        let Some(u) = r.units.first() else {
            return;
        };
        if u.motion.feet.is_empty() {
            return;
        }
        let (sw, prog_fx, _) = u.motion.feet[0].swing_progress_raw();
        let prog = if sw { fx_f64(prog_fx) } else { 0.0 };
        let in_transit = start_delay.is_some_and(|sd| tick_idx >= sd + 5);
        if in_transit && sw {
            if self.shove1_tick.is_none() {
                let in_band = (0.25..=0.35).contains(&prog)
                    || (tick_idx >= 55 && self.prev_leg0_prog < 0.35 && prog >= 0.25);
                if in_band {
                    apply_faults(r, &[], Some([12.0, -8.0]));
                    self.shove1_tick = Some(tick_idx);
                }
            } else if self.shove2_tick.is_none() {
                let s1 = self.shove1_tick.unwrap_or(0);
                if tick_idx > s1 + 2 {
                    let in_band = (0.75..=0.85).contains(&prog)
                        || (tick_idx >= s1 + 35 && self.prev_leg0_prog < 0.85 && prog >= 0.75);
                    if in_band {
                        apply_faults(r, &[], Some([-10.0, 9.0]));
                        self.shove2_tick = Some(tick_idx);
                    }
                }
            }
        }
        self.prev_leg0_prog = prog;
    }
}

#[derive(Clone)]
enum ScenarioController {
    None,
    Retarget(RetargetController),
    Pivot(PivotController),
    StrafeAim(StrafeAimController),
    Slalom(SlalomController),
    Spam(SpamController),
    ShoveMidswing(ShoveMidswingController),
}

impl ScenarioController {
    fn pre_step(&mut self, r: &mut BlastRange, tick_idx: u32, start_delay: Option<u32>) {
        match self {
            Self::None => {}
            Self::Retarget(rc) => rc.maybe_issue(r, tick_idx),
            Self::Pivot(pc) => pc.maybe_issue(r, tick_idx),
            Self::StrafeAim(sc) => sc.maybe_issue(r, tick_idx),
            Self::Slalom(sl) => sl.maybe_issue(r),
            Self::Spam(sp) => sp.maybe_issue(r, tick_idx),
            Self::ShoveMidswing(sm) => sm.maybe_shove(r, tick_idx, start_delay),
        }
    }

    fn observe_speed_pct(&mut self, spd_pct: f64) {
        if let Self::Retarget(rc) = self {
            rc.observe_speed_pct(spd_pct);
        }
    }

    fn allows_arrival(&self) -> bool {
        match self {
            Self::Pivot(pc) => pc.locked_final,
            Self::Slalom(sl) => sl.on_final_goal(),
            Self::Spam(sp) => sp.locked_final,
            _ => true,
        }
    }

    fn intentional_hold_or_spin(&self, tick_idx: u32) -> bool {
        match self {
            Self::Pivot(pc) => pc.is_stationary_spin(tick_idx),
            Self::Spam(sp) => sp.holding,
            _ => false,
        }
    }

    fn orders_stats(&self) -> (u32, f64) {
        match self {
            Self::Retarget(rc) if rc.orders_issued > 0 => {
                (rc.orders_issued, rc.min_retarget_spd_pct)
            }
            Self::Retarget(rc) => (rc.orders_issued, 0.0),
            Self::Pivot(pc) => (pc.orders_issued, 0.0),
            Self::StrafeAim(sc) => (sc.orders_issued, 0.0),
            Self::Slalom(sl) => (sl.orders_issued, 0.0),
            Self::Spam(sp) => (sp.orders_issued, 0.0),
            _ => (0, 0.0),
        }
    }

    fn extra_fault_ticks(&self) -> [Option<u32>; 2] {
        match self {
            Self::ShoveMidswing(sm) => [sm.shove1_tick, sm.shove2_tick],
            _ => [None, None],
        }
    }
}

fn all_tracked_arrived(r: &BlastRange, goals: &[[i32; 2]], latched: &[Option<u32>]) -> bool {
    goals.iter().enumerate().all(|(i, g)| {
        if latched.get(i).and_then(|v| *v).is_some() {
            return true;
        }
        let u = &r.units[i];
        sim_core::blast::walking_arenas::evaluate_unit_arrival(&u.motion, *g).arrived()
    })
}

#[allow(clippy::too_many_arguments)]
fn run_replay_from_tick(
    start_tick: u32,
    config: modding::explosion::ExplosionConfig,
    snap: &[u8],
    surface: EngineSurface,
    goals: Vec<[i32; 2]>,
    mut latched_arrivals: Vec<Option<u32>>,
    mut start_delay_0: Option<u32>,
    mut ctrl: ScenarioController,
    tick_budget: u32,
    mut mid_fired: bool,
    has_faults: bool,
    fault_tick: u32,
    sever_legs: &[usize],
    shove_xz: Option<[f64; 2]>,
    overrides: LoadedOverrides,
) -> Option<Vec<u64>> {
    let mut rep = BlastRange::restore(config, snap)?;
    assert!(rep.set_navigation_workers(2));
    assert!(rep.set_physics_workers(2));
    apply_overrides_to_range(&mut rep, &overrides);
    let mut scratch = Blob::new();
    let mut hashes = Vec::with_capacity((tick_budget.saturating_sub(start_tick.saturating_sub(1))) as usize);
    hashes.push(rep.state_hash_with_scratch(&mut scratch));
    let mut prev_pos0 = rep
        .units
        .first()
        .map(|u| [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])])
        .unwrap_or([0.0, 0.0]);
    let mut prev_head0 = rep.units.first().map(|u| u.motion.drive.head).unwrap_or(0);

    for tick_idx in start_tick..tick_budget {
        if tick_idx == start_tick
            && ctrl.allows_arrival()
            && all_tracked_arrived(&rep, &goals, &latched_arrivals)
        {
            break;
        }
        if has_faults && tick_idx == fault_tick {
            apply_faults(&mut rep, sever_legs, shove_xz);
        }
        ctrl.pre_step(&mut rep, tick_idx, start_delay_0);
        if !mid_fired && fire_surface_mid_event(&mut rep, surface, tick_idx) {
            mid_fired = true;
        }
        rep.step();
        hashes.push(rep.state_hash_with_scratch(&mut scratch));
        if let Some(u0) = rep.units.first() {
            let cur = [fx_f64(u0.motion.pos[0]), fx_f64(u0.motion.pos[2])];
            let xy_disp = (cur[0] - prev_pos0[0]).hypot(cur[1] - prev_pos0[1]);
            let cruise = (u0.motion.speed as f64).max(1e-6);
            let horiz_speed = xy_disp * (sim_core::TICKS_PER_SECOND as f64);
            let drive_vel_abs = fx_f64(u0.motion.drive.vel.abs());
            let turned = matches!(ctrl, ScenarioController::Pivot(_))
                && (u0.motion.drive.head != prev_head0 || u0.motion.drive.yaw_rate != 0);
            if start_delay_0.is_none()
                && (horiz_speed >= cruise * 0.15
                    || (drive_vel_abs >= cruise * 0.15 && xy_disp > 0.0)
                    || turned)
            {
                start_delay_0 = Some(tick_idx);
            }
            prev_pos0 = cur;
            prev_head0 = u0.motion.drive.head;
            ctrl.observe_speed_pct((drive_vel_abs / cruise) * 100.0);
        }
        if ctrl.allows_arrival() {
            for (ui, &g) in goals.iter().enumerate() {
                if latched_arrivals[ui].is_none()
                    && sim_core::blast::walking_arenas::evaluate_unit_arrival(&rep.units[ui].motion, g)
                        .arrived()
                {
                    latched_arrivals[ui] = Some(tick_idx + 1);
                }
            }
            if latched_arrivals.iter().all(Option::is_some) {
                break;
            }
        }
    }
    Some(hashes)
}

#[derive(Clone, Copy)]
enum BipedSupportPhase {
    Idle,
    Single { swinging: usize },
    Double { count: u32 },
}

#[derive(Clone)]
struct LegSubSnap {
    severed: bool,
    planted: bool,
    contact_w: [f64; 3],
    swing_arc: Option<SwingArcSnap>,
}

#[derive(Clone)]
struct PoseSnap {
    hull_p: [f64; 3],
    root_base: [f64; 3],
    head: i32,
    up: [f64; 3],
    legs: Vec<LegSubSnap>,
}

struct UnitTracker {
    kind: RangeUnitKind,
    walker_label: String,
    walker_slug_label: String,
    goal: [i32; 2],
    cruise: f64,
    cruise_per_tick: f64,
    clearance: f64,
    stride_mm: f64,
    duty: f64,
    leg_n: usize,
    legs_meta: Vec<TraceLegMeta>,
    sole_bottoms: Vec<f64>,
    start_pos: [f64; 2],
    prev_pos: [f64; 2],
    end_pos: [f64; 2],
    walked_arc: f64,
    prev_needs_recovery: bool,
    prev_path_nonempty: bool,
    prev_y: f64,
    prev_dy: Option<f64>,
    prev_vel_3d_u_s: Option<[f64; 3]>,
    prev_up: [f64; 3],
    prev_floors: [f64; 4],
    prev_knee: Vec<f64>,
    prev_signed_knee: Vec<f64>,
    prev_ankle_mm: Vec<[f64; 3]>,
    prev_swing_vel_mm: Vec<Option<[f64; 3]>>,
    prev_foot_pos: Vec<[f64; 3]>,
    prev_planted: Vec<bool>,
    prev_foot_raw: Vec<(bool, f64, f64)>,
    cur_swing_len: Vec<u32>,
    cur_swing_from_planted: Vec<bool>,
    cur_swing_ticks: Vec<Vec<u32>>,
    completed_swings: Vec<(u32, u32, u32)>, // (len, start_tick, end_tick)
    cur_stance_len: Vec<u32>,
    cur_stance_from_swing: Vec<bool>,
    cur_stance_in_transit: Vec<bool>,
    leg_completed_stances: Vec<Vec<u32>>,
    short_stances: u32,
    biped_ds_phase: BipedSupportPhase,
    ds_samples: Vec<u32>,
    shove_ticks: Vec<u32>,
    touchdowns: u32,
    lift_phase_total: u32,
    lift_urgent_total: u32,
    trace_dropped: u32,
    teleport_events: u32,
    max_foot_step_3d_mm: f64,
    swing_reversals: u32,
    max_swing_jerk_mm: f64,
    planted_jumps: u32,
    shin_flips: u32,
    shin_stretch_max_mm: f64,
    max_knee_delta_swing_deg: f64,
    max_knee_delta_stance_deg: f64,
    stance_ext_samples: Vec<f64>,
    ext98_stance_ticks: u64,
    max_pelvis_accel_u_s2: f64,
    start_delay: Option<u32>,
    arrival_tick: Option<u32>,
    motor_us_samples: Vec<u64>,
    step_records: Vec<(f64, f64, Option<String>, f64, f64)>,
    poses_for_hermite: Vec<PoseSnap>,
    recovery_escapes: u32,
    replans: u32,
    hull_contacts: u32,
    window_rejections: u32,
    max_pelvis_dy_u: f64,
    sum_pelvis_jerk: f64,
    jerk_samples: usize,
    max_tilt_step_deg: f64,
    max_floor_jump_u: f64,
    min_foot_gap_mm: f64,
    max_swing_clearance_mm: f64,
    planted_leg_ticks: u64,
    healthy_leg_ticks: u64,
    zero_planted_ticks: u32,
    zero_ready_ticks: u32,
    riser_wait_ticks: u32,
    max_touchdown_err_u: f64,
    max_planted_slide_mm: f64,
    max_ext_pct: f64,
    max_knee_delta_deg: f64,
    max_knee_at_90pct_deg: f64,
    max_contact_error_mm: f64,
    trace_frames: Vec<TraceFrame>,
}

impl UnitTracker {
    fn new(
        u: &RangeUnit,
        walker_label: String,
        walker_slug_label: String,
        goal: [i32; 2],
        tick_budget: u32,
        want_trace: bool,
        world_mm: f64,
    ) -> Self {
        let cruise = (u.motion.speed as f64).max(1e-6);
        let cruise_per_tick = cruise / (sim_core::TICKS_PER_SECOND as f64);
        let clearance = fx_f64(sim_core::ride::ride_of(&u.motion.chassis).clearance);
        let (stride_mm, duty) = u
            .motion
            .chassis
            .gait
            .as_ref()
            .map_or((2000.0, 0.5), |g| {
                let gf = Gait::of(g);
                (fx_f64(gf.stride) * world_mm, fx_f64(gf.duty))
            });
        let root0 = u.motion.frame(&u.body);
        let leg_n = u.motion.rigs().len();
        let legs_meta: Vec<TraceLegMeta> = u
            .motion
            .rigs()
            .iter()
            .enumerate()
            .map(|(i, rig)| {
                let h = v3_f64(rig.hip);
                TraceLegMeta {
                    leg: i,
                    l1_mm: fx_f64(rig.l1) * world_mm,
                    l2_mm: fx_f64(rig.l2) * world_mm,
                    hip_local_mm: [h[0] * world_mm, h[1] * world_mm, h[2] * world_mm],
                }
            })
            .collect();
        let sole_bottoms: Vec<f64> = u
            .motion
            .rigs()
            .iter()
            .map(|rig| {
                fx_f64(
                    rig.sole
                        .probes()
                        .iter()
                        .map(|p| p.y)
                        .min()
                        .unwrap_or(Fx::ZERO),
                )
            })
            .collect();
        let start_pos = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let mut prev_knee = Vec::with_capacity(leg_n);
        let mut prev_signed_knee = Vec::with_capacity(leg_n);
        let mut prev_ankle_mm = Vec::with_capacity(leg_n);
        for i in 0..leg_n {
            let c = u.motion.feet[i].contact.unwrap_or_default().pos;
            let s0 = solve_leg_metrics(&u.motion.rigs()[i], &root0, c, world_mm);
            prev_knee.push(s0.knee_deg);
            prev_signed_knee.push(s0.signed_knee_deg);
            prev_ankle_mm.push(s0.ankle_mm);
        }
        let prev_foot_pos: Vec<[f64; 3]> = (0..leg_n)
            .map(|i| v3_f64(u.motion.feet[i].contact.unwrap_or_default().pos))
            .collect();
        let prev_planted: Vec<bool> = (0..leg_n)
            .map(|i| {
                !u.motion.legs_lost[i]
                    && !u.motion.legs_buckled[i]
                    && u.motion.feet[i].planted()
            })
            .collect();
        let prev_foot_raw: Vec<(bool, f64, f64)> = (0..leg_n)
            .map(|i| {
                let (sw, pr, cd) = u.motion.feet[i].swing_progress_raw();
                (sw, fx_f64(pr), fx_f64(cd))
            })
            .collect();
        let mut poses_for_hermite = Vec::with_capacity(tick_budget as usize + 1);
        poses_for_hermite.push(PoseSnap {
            hull_p: [
                fx_f64(u.motion.pos[0]),
                fx_f64(u.motion.hull.y),
                fx_f64(u.motion.pos[2]),
            ],
            root_base: v3_f64(root0.base),
            head: u.motion.drive.head,
            up: v3_f64(u.motion.hull.up),
            legs: u
                .motion
                .feet
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let severed = u.motion.legs_lost[i] || u.motion.legs_buckled[i];
                    let swing_arc = f.swing_state().map(|(fr, gl, pr, clr)| SwingArcSnap {
                        from_pos: v3_f64(fr.pos),
                        goal_pos: v3_f64(gl.pos),
                        progress: fx_f64(pr),
                        clearance: fx_f64(clr),
                        moving_recovery: f.support.reason == SupportReason::Moving,
                        pivot: f.swing_pivot().map(|(p0, q0)| (v3_f64(p0), fx_f64(q0))),
                        ledge_mode: f.swing_ledge_mode(),
                    });
                    LegSubSnap {
                        severed,
                        planted: f.planted() && !severed,
                        contact_w: v3_f64(f.contact.unwrap_or_default().pos),
                        swing_arc,
                    }
                })
                .collect(),
        });

        Self {
            kind: u.kind,
            walker_label,
            walker_slug_label,
            goal,
            cruise,
            cruise_per_tick,
            clearance,
            stride_mm,
            duty,
            leg_n,
            legs_meta,
            sole_bottoms,
            start_pos,
            prev_pos: start_pos,
            end_pos: start_pos,
            walked_arc: 0.0,
            prev_needs_recovery: false,
            prev_path_nonempty: !u.motion.path.is_empty(),
            prev_y: fx_f64(u.motion.hull.y),
            prev_dy: None,
            prev_vel_3d_u_s: None,
            prev_up: v3_f64(u.motion.hull.up),
            prev_floors: u.motion.floors.map(fx_f64),
            prev_knee,
            prev_signed_knee,
            prev_ankle_mm,
            prev_swing_vel_mm: vec![None; leg_n],
            prev_foot_pos,
            prev_planted,
            prev_foot_raw,
            cur_swing_len: vec![0; leg_n],
            cur_swing_from_planted: vec![false; leg_n],
            cur_swing_ticks: vec![Vec::new(); leg_n],
            completed_swings: Vec::new(),
            cur_stance_len: (0..leg_n)
                .map(|i| u32::from(u.motion.feet[i].planted()))
                .collect(),
            cur_stance_from_swing: vec![false; leg_n],
            cur_stance_in_transit: vec![false; leg_n],
            leg_completed_stances: vec![Vec::new(); leg_n],
            short_stances: 0,
            biped_ds_phase: BipedSupportPhase::Idle,
            ds_samples: Vec::new(),
            shove_ticks: Vec::new(),
            touchdowns: 0,
            lift_phase_total: 0,
            lift_urgent_total: 0,
            trace_dropped: 0,
            teleport_events: 0,
            max_foot_step_3d_mm: 0.0,
            swing_reversals: 0,
            max_swing_jerk_mm: 0.0,
            planted_jumps: 0,
            shin_flips: 0,
            shin_stretch_max_mm: 0.0,
            max_knee_delta_swing_deg: 0.0,
            max_knee_delta_stance_deg: 0.0,
            stance_ext_samples: Vec::with_capacity((tick_budget as usize) * leg_n.max(1)),
            ext98_stance_ticks: 0,
            max_pelvis_accel_u_s2: 0.0,
            start_delay: None,
            arrival_tick: None,
            motor_us_samples: Vec::with_capacity(tick_budget as usize),
            step_records: Vec::with_capacity(tick_budget as usize),
            poses_for_hermite,
            recovery_escapes: 0,
            replans: 0,
            hull_contacts: 0,
            window_rejections: 0,
            max_pelvis_dy_u: 0.0,
            sum_pelvis_jerk: 0.0,
            jerk_samples: 0,
            max_tilt_step_deg: 0.0,
            max_floor_jump_u: 0.0,
            min_foot_gap_mm: f64::INFINITY,
            max_swing_clearance_mm: 0.0,
            planted_leg_ticks: 0,
            healthy_leg_ticks: 0,
            zero_planted_ticks: 0,
            zero_ready_ticks: 0,
            riser_wait_ticks: 0,
            max_touchdown_err_u: 0.0,
            max_planted_slide_mm: 0.0,
            max_ext_pct: 0.0,
            max_knee_delta_deg: 0.0,
            max_knee_at_90pct_deg: 0.0,
            max_contact_error_mm: 0.0,
            trace_frames: if want_trace {
                Vec::with_capacity(tick_budget as usize)
            } else {
                Vec::new()
            },
        }
    }
}

#[derive(Clone, Copy)]
enum CaseTask {
    Single {
        surface: EngineSurface,
        kind: RangeUnitKind,
    },
    Multi {
        surface: EngineSurface,
    },
}

fn build_tasks(args: &CliArgs) -> Vec<CaseTask> {
    match args.scenario {
        ScenarioKind::Squad | ScenarioKind::Crossing | ScenarioKind::Bridge2v2 => args
            .surfaces
            .iter()
            .map(|&surface| CaseTask::Multi { surface })
            .collect(),
        _ => {
            let mut out = Vec::with_capacity(args.surfaces.len() * args.walkers.len());
            for &surface in &args.surfaces {
                for &kind in &args.walkers {
                    out.push(CaseTask::Single { surface, kind });
                }
            }
            out
        }
    }
}

fn evaluate_gate_violations(
    r: &RunSummary,
    kind: RangeUnitKind,
    gate: &modding::walking_gate::Tuning,
    has_completed_swings: bool,
    has_ds_samples: bool,
) -> Vec<String> {
    let is_biped = matches!(kind, RangeUnitKind::Commander | RangeUnitKind::Walker04);
    let is_metronome =
        r.surface == EngineSurface::MetronomeFlat || r.scenario == ScenarioKind::Metronome;
    let g = gate.for_surface_kind(kind, is_metronome);
    let mut v = Vec::new();
    if r.teleport_events > g.max_teleport_events {
        v.push(format!(
            "teleport_events {} > {}",
            r.teleport_events, g.max_teleport_events
        ));
    }
    if r.swing_reversals > g.max_swing_reversals {
        v.push(format!(
            "swing_reversals {} > {}",
            r.swing_reversals, g.max_swing_reversals
        ));
    }
    if r.planted_jumps > g.max_planted_jumps {
        v.push(format!(
            "planted_jumps {} > {}",
            r.planted_jumps, g.max_planted_jumps
        ));
    }
    if has_completed_swings && r.min_swing_ticks < g.min_swing_ticks {
        v.push(format!(
            "min_swing_ticks {} < {}",
            r.min_swing_ticks, g.min_swing_ticks
        ));
    }
    if r.short_stances > g.max_short_stances {
        v.push(format!(
            "short_stances {} > {}",
            r.short_stances, g.max_short_stances
        ));
    }
    if is_biped && has_ds_samples && g.min_ds_ticks > 0 && r.ds_ticks_min < g.min_ds_ticks {
        v.push(format!(
            "ds_ticks_min {} < {}",
            r.ds_ticks_min, g.min_ds_ticks
        ));
    }
    if is_metronome {
        if r.duty_dev_pts > g.max_duty_dev_pct as f64 {
            v.push(format!(
                "duty_dev_pts {:.1} > {}",
                r.duty_dev_pts, g.max_duty_dev_pct
            ));
        }
        if is_biped && r.stance_asym_pct > g.max_stance_asym_pct as f64 {
            v.push(format!(
                "stance_asym_pct {:.1}% > {}%",
                r.stance_asym_pct, g.max_stance_asym_pct
            ));
        }
        if r.urgent_lift_share_pct > g.max_urgent_lift_pct as f64 {
            v.push(format!(
                "urgent_lift_share_pct {:.1}% > {}%",
                r.urgent_lift_share_pct, g.max_urgent_lift_pct
            ));
        }
    }
    if r.max_knee_delta_swing_deg > g.max_knee_delta_swing_deg as f64 {
        v.push(format!(
            "max_knee_delta_swing_deg {:.1} > {}",
            r.max_knee_delta_swing_deg, g.max_knee_delta_swing_deg
        ));
    }
    if r.max_knee_delta_stance_deg > g.max_knee_delta_stance_deg as f64 {
        v.push(format!(
            "max_knee_delta_stance_deg {:.1} > {}",
            r.max_knee_delta_stance_deg, g.max_knee_delta_stance_deg
        ));
    }
    if r.shin_flips > g.max_shin_flips {
        v.push(format!("shin_flips {} > {}", r.shin_flips, g.max_shin_flips));
    }
    if r.ext98_ticks_pct > g.max_ext98_ticks_pct as f64 {
        v.push(format!(
            "ext98_ticks_pct {:.1}% > {}%",
            r.ext98_ticks_pct, g.max_ext98_ticks_pct
        ));
    }
    if r.subtick_knee_rate_max_dps > g.max_subtick_knee_rate_dps as f64 {
        v.push(format!(
            "subtick_knee_rate_max_dps {:.1} > {}",
            r.subtick_knee_rate_max_dps, g.max_subtick_knee_rate_dps
        ));
    }
    if r.subtick_foot_accel_max_mps2 > g.max_subtick_foot_accel_mps2 as f64 {
        v.push(format!(
            "subtick_foot_accel_max_mps2 {:.1} > {}",
            r.subtick_foot_accel_max_mps2, g.max_subtick_foot_accel_mps2
        ));
    }
    if r.zero_planted_ticks > g.max_zero_planted_ticks {
        v.push(format!(
            "zero_planted_ticks {} > {}",
            r.zero_planted_ticks, g.max_zero_planted_ticks
        ));
    }
    v
}

fn run_arena_task(
    task: CaseTask,
    args: &CliArgs,
    overrides: &LoadedOverrides,
) -> (Vec<RunSummary>, Vec<CaseTrace>) {
    let world_mm = f64::from(voxel::unit::WORLD_MM);
    let m_per_u = world_mm * 0.001;
    let scenario = args.scenario;
    let want_trace = args.trace_out.is_some();

    let (mut r, surface, goals, labels, mut ctrl): (
        BlastRange,
        EngineSurface,
        Vec<[i32; 2]>,
        Vec<(String, String)>,
        ScenarioController,
    ) = match task {
        CaseTask::Single { surface, kind } => {
            let (start_i32, _) = surface.endpoints();
            let (mut r, goal) = if scenario == ScenarioKind::StrafeAim {
                setup_strafe_surface_case_unissued(surface, kind)
            } else {
                setup_surface_case_unissued(surface, kind)
            };
            if args.replay_check || args.snapshot_dir.is_some() {
                materialize_arena_for_snapshot(&mut r, surface);
            }
            apply_overrides_to_range(&mut r, overrides);
            let start_f64 = [
                fx_f64(r.units[0].motion.pos[0]),
                fx_f64(r.units[0].motion.pos[2]),
            ];
            let ctrl = match scenario {
                ScenarioKind::Retarget => {
                    assert!(
                        r.battle_order(0, Order::Move, Some(goal)),
                        "battle_order Move rejected for {kind:?} on {surface:?}"
                    );
                    ScenarioController::Retarget(RetargetController::new(start_f64, goal))
                }
                ScenarioKind::Pivot => {
                    let mut pc = PivotController::new(surface, kind, start_i32, goal);
                    pc.issue_initial(&mut r);
                    ScenarioController::Pivot(pc)
                }
                ScenarioKind::StrafeAim => {
                    assert!(
                        r.battle_order(0, Order::Move, Some(goal)),
                        "battle_order Move rejected for {kind:?} on {surface:?}"
                    );
                    ScenarioController::StrafeAim(StrafeAimController::new(
                        surface, kind, start_f64, goal,
                    ))
                }
                ScenarioKind::Slalom => {
                    let mut sl = SlalomController::new(surface, kind, start_i32, goal);
                    sl.issue_initial(&mut r);
                    ScenarioController::Slalom(sl)
                }
                ScenarioKind::StopReverseSpam => {
                    assert!(
                        r.battle_order(0, Order::Move, Some(goal)),
                        "battle_order Move rejected for {kind:?} on {surface:?}"
                    );
                    ScenarioController::Spam(SpamController::new(surface, kind, start_f64, goal))
                }
                ScenarioKind::ShoveMidswing => {
                    assert!(
                        r.battle_order(0, Order::Move, Some(goal)),
                        "battle_order Move rejected for {kind:?} on {surface:?}"
                    );
                    ScenarioController::ShoveMidswing(ShoveMidswingController::new())
                }
                _ => {
                    assert!(
                        r.battle_order(0, Order::Move, Some(goal)),
                        "battle_order Move rejected for {kind:?} on {surface:?}"
                    );
                    ScenarioController::None
                }
            };
            (
                r,
                surface,
                vec![goal],
                vec![(walker_name(kind).to_string(), walker_slug(kind).to_string())],
                ctrl,
            )
        }
        CaseTask::Multi { surface } => {
            let is_bridge = scenario == ScenarioKind::Bridge2v2;
            let crossing = scenario == ScenarioKind::Crossing || is_bridge;
            let junction_mode = is_bridge && surface != EngineSurface::SCanyonCauseway;
            let kinds: [RangeUnitKind; 4] = if is_bridge && !junction_mode && !args.walkers_explicit
            {
                [RangeUnitKind::Commander; 4]
            } else if crossing && !junction_mode {
                if args.walkers.len() >= 4 {
                    [
                        args.walkers[0],
                        args.walkers[1],
                        args.walkers[2],
                        args.walkers[3],
                    ]
                } else if args.walkers.len() >= 2 {
                    [
                        args.walkers[0],
                        args.walkers[1],
                        args.walkers[0],
                        args.walkers[1],
                    ]
                } else {
                    [args.walkers[0]; 4]
                }
            } else {
                std::array::from_fn(|i| args.walkers[i % args.walkers.len()])
            };
            let labels: Vec<(String, String)> = if junction_mode {
                let tags = ["W", "E", "N", "S"];
                (0..4)
                    .map(|i| {
                        let k = kinds[i];
                        (
                            format!("{}@{}", walker_name(k), tags[i]),
                            format!("{}@{}", walker_slug(k), tags[i].to_ascii_lowercase()),
                        )
                    })
                    .collect()
            } else if crossing {
                let dup_a = kinds[0] == kinds[1];
                let dup_b = kinds[2] == kinds[3];
                (0..4)
                    .map(|i| {
                        let k = kinds[i];
                        if i < 2 {
                            if dup_a {
                                (
                                    format!("{}#{i}@A", walker_name(k)),
                                    format!("{}#{i}@a", walker_slug(k)),
                                )
                            } else {
                                (
                                    format!("{}@A", walker_name(k)),
                                    format!("{}@a", walker_slug(k)),
                                )
                            }
                        } else {
                            let j = i - 2;
                            if dup_b {
                                (
                                    format!("{}#{j}@B", walker_name(k)),
                                    format!("{}#{j}@b", walker_slug(k)),
                                )
                            } else {
                                (
                                    format!("{}@B", walker_name(k)),
                                    format!("{}@b", walker_slug(k)),
                                )
                            }
                        }
                    })
                    .collect()
            } else {
                let mut counts: [usize; 4] = [0; 4];
                for &k in &kinds {
                    let pos = WALKERS.iter().position(|&w| w == k).unwrap_or(0);
                    counts[pos] += 1;
                }
                let mut seen: [usize; 4] = [0; 4];
                (0..4)
                    .map(|i| {
                        let k = kinds[i];
                        let pos = WALKERS.iter().position(|&w| w == k).unwrap_or(0);
                        let ord = seen[pos];
                        seen[pos] += 1;
                        if counts[pos] > 1 {
                            (
                                format!("{}#{ord}", walker_name(k)),
                                format!("{}#{ord}", walker_slug(k)),
                            )
                        } else {
                            (walker_name(k).to_string(), walker_slug(k).to_string())
                        }
                    })
                    .collect()
            };
            let (mut r, goals_arr) = if junction_mode {
                setup_junction_surface_case_unissued(surface, &kinds)
            } else {
                setup_multi_surface_case_unissued(surface, &kinds, crossing)
            };
            if args.replay_check || args.snapshot_dir.is_some() {
                materialize_arena_for_snapshot(&mut r, surface);
            }
            apply_overrides_to_range(&mut r, overrides);
            for (ui, &g) in goals_arr.iter().enumerate() {
                assert!(
                    r.battle_order(ui, Order::Move, Some(g)),
                    "battle_order Move rejected for unit {ui} ({:?}) on {surface:?}",
                    kinds[ui]
                );
            }
            (
                r,
                surface,
                goals_arr.to_vec(),
                labels,
                ScenarioController::None,
            )
        }
    };

    let tick_budget = args.ticks_override.unwrap_or_else(|| match scenario {
        ScenarioKind::Metronome => 600,
        ScenarioKind::Solo | ScenarioKind::Retarget => surface.default_ticks(),
        ScenarioKind::ShoveMidswing => surface.default_ticks() + 80,
        ScenarioKind::StrafeAim => surface.default_ticks() + 220,
        ScenarioKind::Slalom => surface.default_ticks() + 280,
        ScenarioKind::Pivot => surface.default_ticks() + 480,
        ScenarioKind::StopReverseSpam => surface.default_ticks() + 240,
        ScenarioKind::Squad | ScenarioKind::Crossing => {
            if surface == EngineSurface::SCanyonCauseway {
                surface.default_ticks() + 420
            } else {
                surface.default_ticks() + 360
            }
        }
        ScenarioKind::Bridge2v2 => surface.default_ticks() + 580,
    });

    let n_tracked = labels.len();
    let mut trackers: Vec<UnitTracker> = (0..n_tracked)
        .map(|ui| {
            let (ref w_lbl, ref s_lbl) = labels[ui];
            UnitTracker::new(
                &r.units[ui],
                w_lbl.clone(),
                s_lbl.clone(),
                goals[ui],
                tick_budget,
                want_trace,
                world_mm,
            )
        })
        .collect();

    let mut mid_event_fired = false;
    let mut mid_event_tick: Option<u32> = None;
    let mut step_us_samples: Vec<u64> = Vec::with_capacity(tick_budget as usize);
    let mut replay_handle: Option<std::thread::JoinHandle<Option<Vec<u64>>>> = None;
    let mut deferred_replay_snap: Option<(
        Vec<u8>,
        bool,
        Vec<Option<u32>>,
        Option<u32>,
        ScenarioController,
    )> = None;
    let mut early_replay_snap: Option<(
        Vec<u8>,
        bool,
        Vec<Option<u32>>,
        Option<u32>,
        ScenarioController,
    )> = None;
    let mut main_hashes: Vec<u64> = Vec::new();
    let mut early_hashes: Vec<u64> = Vec::new();
    let mut replay_status: &'static str = if args.replay_check { "failed" } else { "not_run" };
    let mut replay_compared_steps: u32 = 0;
    let mut replay_passed = false;
    let mut main_hash_scratch = Blob::new();

    // Bounded 4-slot snapshot capture (zero per-tick heap churn!)
    let want_snaps = args.snapshot_dir.is_some();
    let mid_tick_a = (tick_budget / 6).max(2);
    let mid_tick_b = (tick_budget / 3).max(3);
    let mid_tick_c = (tick_budget / 2).max(4);
    let mut start_snap: Option<(u32, Vec<u8>)> = None;
    let mut mid_slot_prev: Option<(u32, Vec<u8>)> = None;
    let mut mid_slot_curr: Option<(u32, Vec<u8>)> = None;
    let mut best_abs_tilt_deg = -1.0f64;
    let mut peak_tilt_snap: Option<Vec<u8>> = None;

    let has_faults = !args.sever_legs.is_empty() || args.shove_xz.is_some();
    let mut ticks_simulated = 0u32;
    let mut prev_had_path = vec![false; n_tracked];
    let mut prev_heads = vec![0i32; n_tracked];
    let mut unit_route_us = vec![0u64; n_tracked];
    let mut unit_motor_us = vec![0u64; n_tracked];
    let mut unit_feet_us = vec![0u64; n_tracked];

    for tick_idx in 0..tick_budget {
        if has_faults && tick_idx == args.fault_tick {
            apply_faults(&mut r, &args.sever_legs, args.shove_xz);
        }
        let sd0 = trackers.first().and_then(|t| t.start_delay);
        ctrl.pre_step(&mut r, tick_idx, sd0);
        if !mid_event_fired && fire_surface_mid_event(&mut r, surface, tick_idx) {
            mid_event_fired = true;
            mid_event_tick = Some(tick_idx);
        }

        for ui in 0..n_tracked {
            prev_had_path[ui] = !r.units[ui].motion.path.is_empty();
            prev_heads[ui] = r.units[ui].motion.drive.head;
            r.units[ui].motion.trace_anchors(true);
            r.units[ui].motion.clear_anchor_trace();
            unit_route_us[ui] = 0;
            unit_motor_us[ui] = 0;
            unit_feet_us[ui] = 0;
        }

        let (total_us, coarse_route_us, world_us) = if args.profile_cpu {
            let t0 = Instant::now();
            let mut prev_phase = t0;
            let mut rubble_us = 0u64;
            let mut motion_phase_us = 0u64;
            let mut prev_detail = t0;
            let mut c_route_us = 0u64;
            let mut prev_unit = t0;

            r.step_observed_detail(
                |phase| {
                    let now = Instant::now();
                    let dt = now.duration_since(prev_phase).as_micros() as u64;
                    prev_phase = now;
                    match phase {
                        "rubble" => rubble_us += dt,
                        "motion" => motion_phase_us += dt,
                        _ => {}
                    }
                },
                |d| {
                    let now = Instant::now();
                    let dt = now.duration_since(prev_detail).as_micros() as u64;
                    prev_detail = now;
                    if matches!(d, "motion_coarse" | "motion_routes_ground") {
                        c_route_us += dt;
                    }
                },
                |id, stage| {
                    if id >= n_tracked {
                        return;
                    }
                    let now = Instant::now();
                    let dt = now.duration_since(prev_unit).as_micros() as u64;
                    prev_unit = now;
                    match stage {
                        "begin" => {}
                        "local_hunt_accepted"
                        | "local_hunt_rejected"
                        | "visible_shortcut"
                        | "hunt"
                        | "plan"
                        | "plan_current_pose"
                        | "plan_search"
                        | "plan_smooth" => unit_route_us[id] += dt,
                        "terrain_pose"
                        | "terrain_collision"
                        | "terrain_crush"
                        | "terrain"
                        | "ride" => unit_motor_us[id] += dt,
                        "feet" => unit_feet_us[id] += dt,
                        _ => {}
                    }
                },
            );
            let tot = t0.elapsed().as_micros() as u64;
            let post = tot.saturating_sub(rubble_us + motion_phase_us);
            let wd = rubble_us.saturating_add(post);
            (tot, c_route_us, wd)
        } else {
            let t0 = Instant::now();
            r.step();
            let tot = t0.elapsed().as_micros() as u64;
            (tot, 0, 0)
        };

        ticks_simulated = tick_idx + 1;
        step_us_samples.push(total_us);

        if args.replay_check && ticks_simulated >= 5 {
            let need_early = ticks_simulated <= 45;
            let need_main = ticks_simulated >= 45;
            let h_main = if need_early || need_main {
                Some(r.state_hash_with_scratch(&mut main_hash_scratch))
            } else {
                None
            };
            if let Some(h) = h_main {
                if need_early {
                    early_hashes.push(h);
                }
                if need_main {
                    main_hashes.push(h);
                }
            }
            if ticks_simulated == 5 {
                let snap = r.snapshot();
                let latched_now: Vec<Option<u32>> =
                    trackers.iter().map(|t| t.arrival_tick).collect();
                let rep_sd0 = trackers.first().and_then(|t| t.start_delay);
                early_replay_snap = Some((snap, mid_event_fired, latched_now, rep_sd0, ctrl.clone()));
            }
            if ticks_simulated == 45 {
                let snap = r.snapshot();
                let latched_now: Vec<Option<u32>> =
                    trackers.iter().map(|t| t.arrival_tick).collect();
                let rep_sd0 = trackers.first().and_then(|t| t.start_delay);
                let rep_ctrl = ctrl.clone();
                if args.profile_cpu {
                    deferred_replay_snap =
                        Some((snap, mid_event_fired, latched_now, rep_sd0, rep_ctrl));
                } else {
                    let rep_cfg = r.config.clone();
                    let rep_mid = mid_event_fired;
                    let rep_goals = goals.clone();
                    let rep_sever = args.sever_legs.clone();
                    let rep_shove = args.shove_xz;
                    let rep_ft = args.fault_tick;
                    let rep_ov = overrides.clone();
                    replay_handle = Some(std::thread::spawn(move || {
                        run_replay_from_tick(
                            45,
                            rep_cfg,
                            &snap,
                            surface,
                            rep_goals,
                            latched_now,
                            rep_sd0,
                            rep_ctrl,
                            tick_budget,
                            rep_mid,
                            has_faults,
                            rep_ft,
                            &rep_sever,
                            rep_shove,
                            rep_ov,
                        )
                    }));
                }
            }
        }

        let w_changed = world_changed(&r);
        let has_rubble = !r.rubble.is_empty();
        let mut tick_peak_tilt_deg = 0.0f64;
        let intentional_stationary = ctrl.intentional_hold_or_spin(tick_idx);

        for ui in 0..n_tracked {
            let u = &r.units[ui];
            let m = &u.motion;
            let tr = &mut trackers[ui];
            let already_arrived = tr.arrival_tick.is_some();
            let is_metronome_case =
                surface == EngineSurface::MetronomeFlat || scenario == ScenarioKind::Metronome;
            let gate_cls = overrides.gate.for_surface_kind(tr.kind, is_metronome_case);

            if args.profile_cpu {
                tr.motor_us_samples.push(unit_motor_us[ui]);
            }

            let cur_pos = [fx_f64(m.pos[0]), fx_f64(m.pos[2])];
            let dx = cur_pos[0] - tr.prev_pos[0];
            let dz = cur_pos[1] - tr.prev_pos[1];
            let xy_disp = dx.hypot(dz);
            let tick_hz = sim_core::TICKS_PER_SECOND as f64;
            let horiz_speed = xy_disp * tick_hz;
            let drive_vel_abs = fx_f64(m.drive.vel.abs());

            if !already_arrived {
                tr.window_rejections =
                    tr.window_rejections.saturating_add(m.last_window_rejections);
                tr.walked_arc += xy_disp;
                tr.end_pos = cur_pos;
                if let Some(at) = m.anchor_trace() {
                    tr.lift_phase_total = tr.lift_phase_total.saturating_add(at.lift_phase_count);
                    tr.lift_urgent_total =
                        tr.lift_urgent_total.saturating_add(at.lift_urgent_count);
                    tr.trace_dropped = tr.trace_dropped.saturating_add(at.dropped);
                }
            }
            tr.prev_pos = cur_pos;

            if ui == 0 {
                ctrl.observe_speed_pct((drive_vel_abs / tr.cruise) * 100.0);
            }

            // Zero-allocation recovery & hull-contact telemetry
            let [_escape_attempts, escape_left] = m.recovery_state();
            let needs_recovery = m.recovering();
            if !already_arrived {
                if (!tr.prev_needs_recovery && needs_recovery) || escape_left > 0 {
                    tr.recovery_escapes += 1;
                }
                let hit_other_hull = m
                    .anchor_trace()
                    .and_then(|t| t.transition.as_ref())
                    .and_then(|p| p.first_refusal)
                    .is_some_and(|r_rsn| r_rsn.as_str() == "obstacle");
                if m.shove != V3::ZERO || hit_other_hull {
                    tr.hull_contacts += 1;
                }
                let dynamic_support_event = m.anchor_trace().is_some_and(|at| {
                    at.events().iter().any(|ev| {
                        matches!(
                            ev.reason,
                            AnchorReason::SupportMoving | AnchorReason::SupportRemoved
                        )
                    })
                });
                if m.shove != V3::ZERO || dynamic_support_event || !m.hull.grounded() {
                    tr.shove_ticks.push(tick_idx);
                }
            }
            tr.prev_needs_recovery = needs_recovery;

            let turned_in_pivot = scenario == ScenarioKind::Pivot
                && (m.drive.head != prev_heads[ui] || m.drive.yaw_rate != 0);
            if tr.start_delay.is_none()
                && (horiz_speed >= tr.cruise * 0.15
                    || (drive_vel_abs >= tr.cruise * 0.15 && xy_disp > 0.0)
                    || turned_in_pivot)
            {
                tr.start_delay = Some(tick_idx);
            }
            let in_transit =
                !already_arrived && tr.start_delay.is_some_and(|sd| tick_idx >= sd + 5);

            let is_slow = !intentional_stationary
                && (drive_vel_abs < tr.cruise * 0.15 || xy_disp < tr.cruise_per_tick * 0.10);
            let cause = if !already_arrived && is_slow {
                Some(classify_stall_cause(
                    u,
                    prev_had_path[ui],
                    w_changed,
                    prev_heads[ui],
                    tr.cruise,
                    escape_left,
                    needs_recovery,
                ))
            } else {
                None
            };

            let path_nonempty = !m.path.is_empty();
            if !already_arrived
                && tr.prev_path_nonempty
                && !path_nonempty
                && m.destination.is_some()
            {
                tr.replans += 1;
            }
            tr.prev_path_nonempty = path_nonempty;

            let y = fx_f64(m.hull.y);
            let dy_signed = y - tr.prev_y;
            let vel_3d_u_s = [dx * tick_hz, dy_signed * tick_hz, dz * tick_hz];
            if in_transit {
                tr.max_pelvis_dy_u = tr.max_pelvis_dy_u.max(dy_signed.abs());
                if let Some(pdy) = tr.prev_dy {
                    tr.sum_pelvis_jerk += (dy_signed - pdy).abs();
                    tr.jerk_samples += 1;
                }
                if let Some(pv) = tr.prev_vel_3d_u_s {
                    let acc = ((vel_3d_u_s[0] - pv[0]).powi(2)
                        + (vel_3d_u_s[1] - pv[1]).powi(2)
                        + (vel_3d_u_s[2] - pv[2]).powi(2))
                    .sqrt()
                        * tick_hz;
                    tr.max_pelvis_accel_u_s2 = tr.max_pelvis_accel_u_s2.max(acc);
                }
            }
            tr.prev_vel_3d_u_s = Some(vel_3d_u_s);
            tr.prev_dy = Some(dy_signed);
            tr.prev_y = y;

            let up = v3_f64(m.hull.up);
            let n1 = (tr.prev_up[0].powi(2) + tr.prev_up[1].powi(2) + tr.prev_up[2].powi(2))
                .sqrt()
                .max(1e-9);
            let n2 = (up[0].powi(2) + up[1].powi(2) + up[2].powi(2))
                .sqrt()
                .max(1e-9);
            let dot = ((tr.prev_up[0] * up[0] + tr.prev_up[1] * up[1] + tr.prev_up[2] * up[2])
                / (n1 * n2))
                .clamp(-1.0, 1.0);
            if in_transit {
                tr.max_tilt_step_deg = tr.max_tilt_step_deg.max(dot.acos().to_degrees());
            }
            tr.prev_up = up;

            let abs_tilt_deg = (up[1] / n2).clamp(-1.0, 1.0).acos().to_degrees();
            tick_peak_tilt_deg = tick_peak_tilt_deg.max(abs_tilt_deg);

            let floors = m.floors.map(fx_f64);
            if in_transit {
                for fi in 0..4 {
                    tr.max_floor_jump_u =
                        tr.max_floor_jump_u.max((floors[fi] - tr.prev_floors[fi]).abs());
                }
            }
            tr.prev_floors = floors;

            // Ground profile directly under pelvis X/Z
            let mut ground_y_u =
                non_yielding_floor(&r.world, m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc())
                    as f64;
            if has_rubble {
                for &fl in &floors {
                    ground_y_u = ground_y_u.max(fl);
                }
            }
            let ground_y_mm = ground_y_u * world_mm;

            let root = m.frame(&u.body);
            let mut ready_ankle_pts_mm: Vec<[f64; 2]> = Vec::with_capacity(tr.leg_n);
            let mut xcom_capture_pts_mm: Vec<[f64; 2]> = Vec::with_capacity(tr.leg_n * 9);
            let mut sum_hip_y_u = 0.0f64;
            let mut hip_cnt = 0usize;
            let mut planted_this_tick = 0usize;
            let mut ready_this_tick = 0usize;
            let mut twitch_this_tick = false;
            let mut leg_planted_flags = [false; 16];
            let mut trace_legs: Vec<TraceLegState> = if want_trace {
                Vec::with_capacity(tr.leg_n)
            } else {
                Vec::new()
            };

            for i in 0..tr.leg_n {
                let f = &m.feet[i];
                let severed = m.legs_lost[i] || m.legs_buckled[i];
                let is_planted = !severed && f.planted();
                let is_ready = is_planted && f.support.readiness == Readiness::Ready;
                if i < leg_planted_flags.len() {
                    leg_planted_flags[i] = is_planted;
                }
                if !already_arrived && !severed {
                    tr.healthy_leg_ticks += 1;
                    if is_planted {
                        tr.planted_leg_ticks += 1;
                        planted_this_tick += 1;
                    }
                    if is_ready {
                        ready_this_tick += 1;
                    }
                }

                let contact = f.contact.unwrap_or_default();
                let cp = v3_f64(contact.pos);
                if is_ready {
                    ready_ankle_pts_mm.push([cp[0] * world_mm, cp[2] * world_mm]);
                }

                let sole_bottom = tr.sole_bottoms[i];
                let sole_axes = contact.axes();
                let fx_i = contact.pos.x.to_int_trunc();
                let fz_i = contact.pos.z.to_int_trunc();
                let mut foot_floor_u = non_yielding_floor(&r.world, fx_i, fz_i) as f64;
                let flat_sole_y_u = cp[1] + sole_bottom;
                if has_rubble && is_ready {
                    foot_floor_u = foot_floor_u.max(flat_sole_y_u);
                }

                let rig = &m.rigs()[i];
                let hip_world_u = to_world(&root, rig.hip);
                if !severed {
                    sum_hip_y_u += fx_f64(hip_world_u.y);
                    hip_cnt += 1;
                }
                let mut min_probe_gap_u = flat_sole_y_u - foot_floor_u;
                if !rig.sole.probes().is_empty() {
                    let mut worst_p = f64::INFINITY;
                    for &p in rig.sole.probes() {
                        let wp = contact
                            .pos
                            .add(sole_axes[0].scale(p.x))
                            .add(sole_axes[1].scale(p.y))
                            .add(sole_axes[2].scale(p.z));
                        if is_ready {
                            xcom_capture_pts_mm
                                .push([fx_f64(wp.x) * world_mm, fx_f64(wp.z) * world_mm]);
                        }
                        let mut fl_p =
                            non_yielding_floor(&r.world, wp.x.to_int_trunc(), wp.z.to_int_trunc())
                                as f64;
                        let wp_y = fx_f64(wp.y);
                        if has_rubble && is_ready {
                            fl_p = fl_p.max(wp_y);
                        }
                        worst_p = worst_p.min(wp_y - fl_p);
                    }
                    if worst_p.is_finite() {
                        min_probe_gap_u = worst_p;
                    }
                } else if is_ready {
                    xcom_capture_pts_mm.push([cp[0] * world_mm, cp[2] * world_mm]);
                }

                // For 2-leg bipeds in swing, include landing goal sole probes in 1-step XcoM capture envelope
                if tr.leg_n == 2 && !severed && !is_planted {
                    if let Some((_, gl, _, _)) = f.swing_state() {
                        let gl_axes = gl.axes();
                        if !rig.sole.probes().is_empty() {
                            for &p in rig.sole.probes() {
                                let wp = gl
                                    .pos
                                    .add(gl_axes[0].scale(p.x))
                                    .add(gl_axes[1].scale(p.y))
                                    .add(gl_axes[2].scale(p.z));
                                xcom_capture_pts_mm
                                    .push([fx_f64(wp.x) * world_mm, fx_f64(wp.z) * world_mm]);
                            }
                        } else {
                            xcom_capture_pts_mm
                                .push([fx_f64(gl.pos.x) * world_mm, fx_f64(gl.pos.z) * world_mm]);
                        }
                    }
                }

                let foot_floor_mm = foot_floor_u * world_mm;
                let foot_gap_mm = min_probe_gap_u * world_mm;

                let (cur_swing, cur_prog_fx, cur_cad_fx) = f.swing_progress_raw();
                let cur_prog = fx_f64(cur_prog_fx);
                let cur_cad = fx_f64(cur_cad_fx);
                let solved = solve_leg_metrics(rig, &root, contact.pos, world_mm);

                if !already_arrived && !severed {
                    tr.max_contact_error_mm = tr.max_contact_error_mm.max(solved.contact_err_mm);
                    tr.shin_stretch_max_mm = tr.shin_stretch_max_mm.max(solved.shin_stretch_mm);
                    if is_planted {
                        tr.stance_ext_samples.push(solved.ext_pct);
                        if solved.ext_pct >= 98.0 {
                            tr.ext98_stance_ticks += 1;
                        }
                    }

                    let d_kn_unsigned = (solved.knee_deg - tr.prev_knee[i]).abs();
                    let d_kn_signed = (solved.signed_knee_deg - tr.prev_signed_knee[i]).abs();
                    let knee_sign_flipped =
                        solved.signed_knee_deg * tr.prev_signed_knee[i] < -1.0 && d_kn_signed > 5.0;
                    if knee_sign_flipped || solved.shin_inverted {
                        tr.shin_flips += 1;
                        twitch_this_tick = true;
                    }

                    let (prev_sw, prev_pr, _) = tr.prev_foot_raw[i];
                    if in_transit {
                        tr.min_foot_gap_mm = tr.min_foot_gap_mm.min(foot_gap_mm);
                        if cur_swing {
                            tr.max_swing_clearance_mm =
                                tr.max_swing_clearance_mm.max(foot_gap_mm);
                        }
                        tr.max_ext_pct = tr.max_ext_pct.max(solved.ext_pct);
                        tr.max_knee_delta_deg = tr.max_knee_delta_deg.max(d_kn_unsigned);
                        if cur_swing || prev_sw {
                            tr.max_knee_delta_swing_deg =
                                tr.max_knee_delta_swing_deg.max(d_kn_signed);
                            if d_kn_signed > gate_cls.max_knee_delta_swing_deg as f64 {
                                twitch_this_tick = true;
                            }
                        } else {
                            tr.max_knee_delta_stance_deg =
                                tr.max_knee_delta_stance_deg.max(d_kn_signed);
                            if d_kn_signed > gate_cls.max_knee_delta_stance_deg as f64 {
                                twitch_this_tick = true;
                            }
                        }
                        if solved.ext_pct >= 90.0 {
                            tr.max_knee_at_90pct_deg =
                                tr.max_knee_at_90pct_deg.max(d_kn_unsigned);
                        }
                    }
                    tr.prev_knee[i] = solved.knee_deg;
                    tr.prev_signed_knee[i] = solved.signed_knee_deg;

                    // 3D ankle step & teleport / swing-reversal / planted-jump detection
                    let step_vec_mm = [
                        solved.ankle_mm[0] - tr.prev_ankle_mm[i][0],
                        solved.ankle_mm[1] - tr.prev_ankle_mm[i][1],
                        solved.ankle_mm[2] - tr.prev_ankle_mm[i][2],
                    ];
                    let ankle_step_3d_mm = (step_vec_mm[0].powi(2)
                        + step_vec_mm[1].powi(2)
                        + step_vec_mm[2].powi(2))
                    .sqrt();
                    tr.max_foot_step_3d_mm = tr.max_foot_step_3d_mm.max(ankle_step_3d_mm);

                    let l_tot_mm = (tr.legs_meta[i].l1_mm + tr.legs_meta[i].l2_mm).max(1.0);
                    let v_swing_max_mm = (2.0 * tr.stride_mm
                        / (gate_cls.min_swing_ticks.max(1) as f64))
                        .max(0.22 * l_tot_mm);
                    let teleport_thresh_mm = 1.35 * v_swing_max_mm;
                    if ankle_step_3d_mm > teleport_thresh_mm {
                        tr.teleport_events += 1;
                        twitch_this_tick = true;
                    }

                    if cur_swing {
                        if prev_sw {
                            if let Some(prev_v) = tr.prev_swing_vel_mm[i] {
                                let jerk_mm = ((step_vec_mm[0] - prev_v[0]).powi(2)
                                    + (step_vec_mm[1] - prev_v[1]).powi(2)
                                    + (step_vec_mm[2] - prev_v[2]).powi(2))
                                .sqrt();
                                tr.max_swing_jerk_mm = tr.max_swing_jerk_mm.max(jerk_mm);
                                let v_now_xz = step_vec_mm[0].hypot(step_vec_mm[2]);
                                let v_prev_xz = prev_v[0].hypot(prev_v[2]);
                                let dot_xz =
                                    step_vec_mm[0] * prev_v[0] + step_vec_mm[2] * prev_v[2];
                                if v_now_xz > 30.0 && v_prev_xz > 30.0 && dot_xz < 0.0 {
                                    tr.swing_reversals += 1;
                                    twitch_this_tick = true;
                                }
                            }
                        }
                        tr.prev_swing_vel_mm[i] = Some(step_vec_mm);
                    } else {
                        tr.prev_swing_vel_mm[i] = None;
                    }

                    // Swing & stance duration state machines
                    if cur_swing {
                        if !prev_sw {
                            if tr.cur_stance_from_swing[i] && tr.cur_stance_len[i] > 0 {
                                tr.leg_completed_stances[i].push(tr.cur_stance_len[i]);
                                if tr.cur_stance_in_transit[i] && tr.cur_stance_len[i] <= 2 {
                                    tr.short_stances += 1;
                                    twitch_this_tick = true;
                                }
                            }
                            tr.cur_stance_len[i] = 0;
                            tr.cur_stance_from_swing[i] = false;
                            tr.cur_stance_in_transit[i] = false;

                            tr.cur_swing_len[i] = 1;
                            tr.cur_swing_from_planted[i] = true;
                            tr.cur_swing_ticks[i].clear();
                            tr.cur_swing_ticks[i].push(tick_idx);
                        } else {
                            tr.cur_swing_len[i] += 1;
                            tr.cur_swing_ticks[i].push(tick_idx);
                        }
                    } else {
                        if prev_sw {
                            tr.touchdowns += 1;
                            if tr.cur_swing_from_planted[i] && tr.cur_swing_len[i] > 0 {
                                let st = tr.cur_swing_ticks[i].first().copied().unwrap_or(tick_idx);
                                let en = tr.cur_swing_ticks[i].last().copied().unwrap_or(tick_idx);
                                tr.completed_swings.push((tr.cur_swing_len[i], st, en));
                            }
                            tr.cur_swing_len[i] = 0;
                            tr.cur_swing_from_planted[i] = false;
                            tr.cur_swing_ticks[i].clear();

                            tr.cur_stance_len[i] = 1;
                            tr.cur_stance_from_swing[i] = true;
                            tr.cur_stance_in_transit[i] = in_transit;
                        } else {
                            tr.cur_stance_len[i] += 1;
                            tr.cur_stance_in_transit[i] |= in_transit;
                        }
                    }

                    let xz_step =
                        (cp[0] - tr.prev_foot_pos[i][0]).hypot(cp[2] - tr.prev_foot_pos[i][2]);
                    let slide_3d_mm = ((cp[0] - tr.prev_foot_pos[i][0]).powi(2)
                        + (cp[1] - tr.prev_foot_pos[i][1]).powi(2)
                        + (cp[2] - tr.prev_foot_pos[i][2]).powi(2))
                    .sqrt()
                        * world_mm;
                    let was_planted = tr.prev_planted[i];
                    if was_planted && is_planted && slide_3d_mm > 5.0 {
                        tr.planted_jumps += 1;
                        twitch_this_tick = true;
                    }
                    if in_transit {
                        if prev_sw && cur_swing && cur_prog > prev_pr {
                            let nom_dp = (cur_cad / (1.0 - tr.duty).max(0.05)).max(1.0 / 80.0);
                            if (cur_prog - prev_pr) < nom_dp * 0.40 {
                                tr.riser_wait_ticks += 1;
                            }
                        }
                        if prev_sw && !cur_swing {
                            tr.max_touchdown_err_u = tr.max_touchdown_err_u.max(xz_step);
                        } else if was_planted && is_planted {
                            tr.max_planted_slide_mm = tr.max_planted_slide_mm.max(slide_3d_mm);
                        }
                    }
                    tr.prev_ankle_mm[i] = solved.ankle_mm;
                }
                tr.prev_foot_pos[i] = cp;
                tr.prev_planted[i] = is_planted;
                tr.prev_foot_raw[i] = (cur_swing, cur_prog, cur_cad);

                if want_trace {
                    let swing_arc = f.swing_state().map(|(fr, gl, pr, clr)| SwingArcSnap {
                        from_pos: v3_f64(fr.pos),
                        goal_pos: v3_f64(gl.pos),
                        progress: fx_f64(pr),
                        clearance: fx_f64(clr),
                        moving_recovery: f.support.reason == SupportReason::Moving,
                        pivot: f.swing_pivot().map(|(p0, q0)| (v3_f64(p0), fx_f64(q0))),
                        ledge_mode: f.swing_ledge_mode(),
                    });
                    trace_legs.push(TraceLegState {
                        leg: i,
                        planted: u8::from(is_planted),
                        ready: u8::from(is_ready),
                        severed: u8::from(severed),
                        swing_progress: if cur_swing { cur_prog } else { 0.0 },
                        ext_pct: solved.ext_pct,
                        knee_deg: solved.knee_deg,
                        signed_knee_deg: solved.signed_knee_deg,
                        shin_stretch_mm: solved.shin_stretch_mm,
                        contact_err_mm: solved.contact_err_mm,
                        foot_floor_mm,
                        foot_gap_mm,
                        hip_mm: solved.hip_mm,
                        knee_mm: solved.knee_mm,
                        ankle_mm: solved.ankle_mm,
                        sole_up: v3_f64(sole_axes[1]),
                        swing_arc,
                    });
                }
            }

            // Biped double-support tracking across handoffs (catches 0-tick same-tick handoffs!)
            let in_shove_recovery = tr
                .shove_ticks
                .last()
                .is_some_and(|&st| tick_idx <= st.saturating_add(8));
            if in_shove_recovery {
                tr.biped_ds_phase = BipedSupportPhase::Idle;
            } else if in_transit && tr.leg_n == 2 && !m.legs_lost[0] && !m.legs_lost[1] {
                let p0 = leg_planted_flags[0];
                let p1 = leg_planted_flags[1];
                tr.biped_ds_phase = match (tr.biped_ds_phase, p0, p1) {
                    (BipedSupportPhase::Idle, false, true) => {
                        BipedSupportPhase::Single { swinging: 0 }
                    }
                    (BipedSupportPhase::Idle, true, false) => {
                        BipedSupportPhase::Single { swinging: 1 }
                    }
                    (BipedSupportPhase::Idle, _, _) => BipedSupportPhase::Idle,
                    (BipedSupportPhase::Single { .. }, true, true) => {
                        BipedSupportPhase::Double { count: 1 }
                    }
                    (BipedSupportPhase::Single { swinging: 0 }, true, false) => {
                        tr.ds_samples.push(0);
                        BipedSupportPhase::Single { swinging: 1 }
                    }
                    (BipedSupportPhase::Single { swinging: 1 }, false, true) => {
                        tr.ds_samples.push(0);
                        BipedSupportPhase::Single { swinging: 0 }
                    }
                    (BipedSupportPhase::Single { swinging }, _, _) => {
                        if !p0 && !p1 {
                            tr.ds_samples.push(0);
                            BipedSupportPhase::Idle
                        } else {
                            BipedSupportPhase::Single { swinging }
                        }
                    }
                    (BipedSupportPhase::Double { count }, true, true) => {
                        BipedSupportPhase::Double { count: count + 1 }
                    }
                    (BipedSupportPhase::Double { count }, false, true) => {
                        tr.ds_samples.push(count);
                        BipedSupportPhase::Single { swinging: 0 }
                    }
                    (BipedSupportPhase::Double { count }, true, false) => {
                        tr.ds_samples.push(count);
                        BipedSupportPhase::Single { swinging: 1 }
                    }
                    (BipedSupportPhase::Double { .. }, false, false) => {
                        tr.ds_samples.push(0);
                        BipedSupportPhase::Idle
                    }
                };
            }

            if !already_arrived {
                if planted_this_tick == 0 && !in_shove_recovery && m.hull.grounded() {
                    tr.zero_planted_ticks += 1;
                    twitch_this_tick = true;
                }
                if ready_this_tick == 0 {
                    tr.zero_ready_ticks += 1;
                }
            }

            let com_xz_mm = [cur_pos[0] * world_mm, cur_pos[1] * world_mm];
            let (support_poly_xz_mm, com_margin_mm) =
                convex_hull_and_com_margin_mm(ready_ankle_pts_mm, com_xz_mm);

            // Extrapolated CoM (XcoM = pos + vel / omega_0, omega_0 = sqrt(g / h_hip))
            let mean_hip_y_u = if hip_cnt > 0 {
                sum_hip_y_u / (hip_cnt as f64)
            } else {
                y
            };
            let h_hip_u = (mean_hip_y_u - ground_y_u).max(1.0);
            let g_u_s2 = 9.8 / m_per_u.max(1e-6);
            let omega_0 = (g_u_s2 / h_hip_u).sqrt().max(0.2);
            let xcom_xz_mm = [
                (cur_pos[0] + vel_3d_u_s[0] / omega_0) * world_mm,
                (cur_pos[1] + vel_3d_u_s[2] / omega_0) * world_mm,
            ];
            if tr.leg_n == 2 && ready_this_tick > 0 {
                let v_spd_u = vel_3d_u_s[0].hypot(vel_3d_u_s[2]);
                if v_spd_u > 0.1 {
                    let vx_dir = vel_3d_u_s[0] / v_spd_u;
                    let vz_dir = vel_3d_u_s[2] / v_spd_u;
                    let base_pts = xcom_capture_pts_mm.clone();
                    for p in base_pts {
                        xcom_capture_pts_mm.push([
                            p[0] + vx_dir * tr.stride_mm,
                            p[1] + vz_dir * tr.stride_mm,
                        ]);
                    }
                }
            }
            let (_, xcom_margin_mm) = if ready_this_tick == 0 {
                (Vec::new(), -1000.0)
            } else {
                convex_hull_and_com_margin_mm(xcom_capture_pts_mm, xcom_xz_mm)
            };

            if !already_arrived {
                tr.step_records.push((
                    drive_vel_abs,
                    xy_disp,
                    cause,
                    com_margin_mm,
                    xcom_margin_mm,
                ));
                tr.poses_for_hermite.push(PoseSnap {
                    hull_p: [cur_pos[0], y, cur_pos[1]],
                    root_base: v3_f64(root.base),
                    head: m.drive.head,
                    up,
                    legs: m
                        .feet
                        .iter()
                        .enumerate()
                        .map(|(i, f)| {
                            let severed = m.legs_lost[i] || m.legs_buckled[i];
                            let swing_arc =
                                f.swing_state().map(|(fr, gl, pr, clr)| SwingArcSnap {
                                    from_pos: v3_f64(fr.pos),
                                    goal_pos: v3_f64(gl.pos),
                                    progress: fx_f64(pr),
                                    clearance: fx_f64(clr),
                                    moving_recovery: f.support.reason == SupportReason::Moving,
                                    pivot: f.swing_pivot().map(|(p0, q0)| (v3_f64(p0), fx_f64(q0))),
                                    ledge_mode: f.swing_ledge_mode(),
                                });
                            LegSubSnap {
                                severed,
                                planted: f.planted() && !severed,
                                contact_w: v3_f64(f.contact.unwrap_or_default().pos),
                                swing_arc,
                            }
                        })
                        .collect(),
                });
            }

            if want_trace {
                let root_b = v3_f64(root.base);
                let head_rad =
                    (m.drive.head as f64) * std::f64::consts::TAU / (fx::angle::FULL as f64);
                let events: Vec<(usize, String)> = m
                    .anchor_trace()
                    .map(|at| {
                        at.events()
                            .iter()
                            .map(|ev| (ev.leg, format!("{:?}", ev.reason)))
                            .collect()
                    })
                    .unwrap_or_default();
                let rt_us = coarse_route_us / (n_tracked.max(1) as u64) + unit_route_us[ui];
                tr.trace_frames.push(TraceFrame {
                    tick: ticks_simulated,
                    twitch_flag: u8::from(twitch_this_tick),
                    root_mm: [
                        root_b[0] * world_mm,
                        root_b[1] * world_mm,
                        root_b[2] * world_mm,
                    ],
                    hull_y_mm: y * world_mm,
                    ground_y_mm,
                    head_rad,
                    up,
                    tilt_deg: abs_tilt_deg,
                    speed_pct: (drive_vel_abs / tr.cruise) * 100.0,
                    com_margin_mm,
                    xcom_margin_mm,
                    support_poly_xz_mm,
                    cpu_us: [
                        total_us,
                        rt_us,
                        unit_motor_us[ui],
                        unit_feet_us[ui],
                        world_us,
                    ],
                    events,
                    legs: trace_legs,
                    terrain: args.trace_terrain.then(|| {
                        trace_terrain(&r.world, root_b[0].floor() as i32, root_b[2].floor() as i32)
                    }),
                });
            }

            if tr.arrival_tick.is_none()
                && ctrl.allows_arrival()
                && sim_core::blast::walking_arenas::evaluate_unit_arrival(m, tr.goal).arrived()
            {
                tr.arrival_tick = Some(ticks_simulated);
            }
        }

        if want_snaps {
            if ticks_simulated == 1 || ticks_simulated == 5 {
                start_snap = Some((ticks_simulated, r.snapshot()));
            }
            if ticks_simulated == mid_tick_a
                || ticks_simulated == mid_tick_b
                || ticks_simulated == mid_tick_c
            {
                mid_slot_prev = mid_slot_curr.take();
                mid_slot_curr = Some((ticks_simulated, r.snapshot()));
            }
            if tick_peak_tilt_deg > best_abs_tilt_deg + 0.05 {
                best_abs_tilt_deg = tick_peak_tilt_deg;
                peak_tilt_snap = Some(r.snapshot());
            }
        }

        if trackers.iter().all(|t| t.arrival_tick.is_some()) {
            break;
        }
    }

    if args.replay_check {
        if ticks_simulated > 45 && main_hashes.len() >= 2 {
            let rep_hashes = if let Some(handle) = replay_handle {
                handle.join().ok().flatten()
            } else if let Some((snap, rep_mid, latched_45, rep_sd0, rep_ctrl)) = deferred_replay_snap
            {
                run_replay_from_tick(
                    45,
                    r.config.clone(),
                    &snap,
                    surface,
                    goals.clone(),
                    latched_45,
                    rep_sd0,
                    rep_ctrl,
                    tick_budget,
                    rep_mid,
                    has_faults,
                    args.fault_tick,
                    &args.sever_legs,
                    args.shove_xz,
                    overrides.clone(),
                )
            } else {
                None
            };
            if rep_hashes.as_ref() == Some(&main_hashes) {
                replay_status = "passed";
                replay_compared_steps = (main_hashes.len() - 1) as u32;
                replay_passed = true;
            } else {
                replay_status = "failed";
                replay_compared_steps = 0;
                replay_passed = false;
            }
        } else {
            if let Some(handle) = replay_handle {
                let _ = handle.join();
            }
            let usable_early = if ticks_simulated > 5 && early_hashes.len() >= 2 {
                early_replay_snap
            } else {
                None
            };
            if let Some((snap, rep_mid, latched_5, rep_sd0, rep_ctrl)) = usable_early
            {
                let rep_hashes = run_replay_from_tick(
                    5,
                    r.config.clone(),
                    &snap,
                    surface,
                    goals.clone(),
                    latched_5,
                    rep_sd0,
                    rep_ctrl,
                    tick_budget,
                    rep_mid,
                    has_faults,
                    args.fault_tick,
                    &args.sever_legs,
                    args.shove_xz,
                    overrides.clone(),
                );
                if rep_hashes.as_ref() == Some(&early_hashes) {
                    replay_status = "passed";
                    replay_compared_steps = (early_hashes.len() - 1) as u32;
                    replay_passed = true;
                } else {
                    replay_status = "failed";
                    replay_compared_steps = 0;
                    replay_passed = false;
                }
            } else {
                let snap = r.snapshot();
                let mut rep_hash_scratch = Blob::new();
                match BlastRange::restore(r.config.clone(), &snap) {
                    Some(mut rep) => {
                        assert!(rep.set_navigation_workers(2));
                        assert!(rep.set_physics_workers(2));
                        apply_overrides_to_range(&mut rep, overrides);
                        let h_main = r.state_hash_with_scratch(&mut main_hash_scratch);
                        let h_rep = rep.state_hash_with_scratch(&mut rep_hash_scratch);
                        if h_main == h_rep {
                            replay_status = "round_trip_only";
                            replay_compared_steps = 0;
                            replay_passed = false;
                        } else {
                            replay_status = "failed";
                            replay_compared_steps = 0;
                            replay_passed = false;
                        }
                    }
                    None => {
                        replay_status = "failed";
                        replay_compared_steps = 0;
                        replay_passed = false;
                    }
                }
            }
        }
    }

    if args.batch_in.is_none()
        && !args.replay_check
        && !want_snaps
        && scenario == ScenarioKind::Solo
    {
        materialize_arena_for_snapshot(&mut r, surface);
    }

    let final_hash = main_hashes
        .last()
        .copied()
        .unwrap_or_else(|| r.state_hash_with_scratch(&mut main_hash_scratch));
    let state_hash_str = format!("0x{final_hash:016x}");
    let matter_balanced = r.matter.economy.ledger.balanced();

    step_us_samples.sort_unstable();
    let step_p50_us = percentile_u64(&step_us_samples, 50);
    let step_p95_us = percentile_u64(&step_us_samples, 95);
    let step_p99_us = percentile_u64(&step_us_samples, 99);
    let max_tick_us = step_us_samples.last().copied().unwrap_or(0);

    let mut snapshots_written: Vec<String> = Vec::new();
    if let Some(dir) = &args.snapshot_dir {
        std::fs::create_dir_all(dir).expect("create snapshot-dir");
        let end_snap = r.snapshot();
        let start_bytes = start_snap
            .as_ref()
            .map_or(end_snap.as_slice(), |(_, b)| b.as_slice());
        let mid_target = (ticks_simulated / 2).max(1);
        let mut best_mid: (u32, &[u8]) = (ticks_simulated.abs_diff(mid_target), &end_snap);
        for cand in [&start_snap, &mid_slot_prev, &mid_slot_curr]
            .into_iter()
            .flatten()
        {
            let diff = cand.0.abs_diff(mid_target);
            if diff <= best_mid.0 {
                best_mid = (diff, &cand.1);
            }
        }
        let mid_bytes = best_mid.1;
        let peak_bytes = peak_tilt_snap.as_deref().unwrap_or(&end_snap);
        let prefix_unit = if n_tracked == 1 {
            walker_slug(trackers[0].kind).to_string()
        } else {
            scenario.slug().to_string()
        };
        for (tag, bytes) in [
            ("start", start_bytes),
            ("mid", mid_bytes),
            ("peak_tilt", peak_bytes),
            ("end", end_snap.as_slice()),
        ] {
            let fname = format!("{}-{}-{}.bin", surface.slug(), prefix_unit, tag);
            std::fs::write(dir.join(&fname), bytes).expect("write snapshot .bin");
            snapshots_written.push(fname);
        }
    }

    let (retarget_orders, min_retarget_spd_pct) = ctrl.orders_stats();
    let mut fault_windows: Vec<u32> = Vec::new();
    if has_faults {
        fault_windows.push(args.fault_tick);
    }
    if let Some(mt) = mid_event_tick {
        fault_windows.push(mt);
    }
    for ft in ctrl.extra_fault_ticks().into_iter().flatten() {
        fault_windows.push(ft);
    }

    let dt_tick = 1.0 / (sim_core::TICKS_PER_SECOND as f64);
    let dt_sub = 0.005f64;
    let hermite_tangent = |pm1: [f64; 3], p0: [f64; 3], p1: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|a| hermite_1d_tangent(pm1[a], p0[a], p1[a]))
    };
    let eval_hermite =
        |p0: [f64; 3], p1: [f64; 3], m0: [f64; 3], m1: [f64; 3], t: f64| -> [f64; 3] {
            std::array::from_fn(|a| eval_hermite_1d(p0[a], p1[a], m0[a], m1[a], t))
        };

    let mut summaries = Vec::with_capacity(n_tracked);
    let mut traces = Vec::new();

    for (ui, mut tr) in trackers.into_iter().enumerate() {
        let reached = tr.arrival_tick.is_some();
        let s_delay = tr.start_delay.unwrap_or(tick_budget);
        let unit_end_tick = tr.step_records.len();
        let transit_lo = (s_delay as usize + 5).min(unit_end_tick);
        let transit_hi = unit_end_tick.saturating_sub(8);

        let mut stall_ticks = 0u32;
        let mut min_transit_spd_pct = 100.0f64;
        let mut sum_spd_pct = 0.0f64;
        let mut transit_count = 0usize;
        let mut stall_causes: BTreeMap<String, u32> = BTreeMap::new();
        let mut min_com_margin_mm = f64::INFINITY;
        let mut min_xcom_margin_mm = f64::INFINITY;

        if transit_lo < transit_hi {
            let mut run_causes: Vec<String> = Vec::new();
            for (rel_idx, (vel_abs, xy_disp, cause, com_m, xcom_m)) in
                tr.step_records[transit_lo..transit_hi].iter().enumerate()
            {
                let tick_idx = (transit_lo + rel_idx) as u32;
                let in_shock_window = fault_windows
                    .iter()
                    .chain(tr.shove_ticks.iter())
                    .any(|&ft| tick_idx >= ft.saturating_sub(1) && tick_idx <= ft.saturating_add(16));
                let slow_step = !in_shock_window
                    && cause.is_some()
                    && (*vel_abs < tr.cruise * 0.15 || *xy_disp < tr.cruise_per_tick * 0.10);
                if slow_step {
                    if let Some(c) = cause {
                        run_causes.push(c.clone());
                        if run_causes.len() == 4 {
                            stall_ticks += 4;
                            for prev_c in &run_causes {
                                *stall_causes.entry(prev_c.clone()).or_default() += 1;
                            }
                        } else if run_causes.len() > 4 {
                            stall_ticks += 1;
                            *stall_causes.entry(c.clone()).or_default() += 1;
                        }
                    }
                } else {
                    run_causes.clear();
                }
                let pct = (*vel_abs / tr.cruise) * 100.0;
                min_transit_spd_pct = min_transit_spd_pct.min(pct);
                sum_spd_pct += pct;
                min_com_margin_mm = min_com_margin_mm.min(*com_m);
                min_xcom_margin_mm = min_xcom_margin_mm.min(*xcom_m);
                transit_count += 1;
            }
        } else {
            for (_, _, _, com_m, xcom_m) in &tr.step_records {
                min_com_margin_mm = min_com_margin_mm.min(*com_m);
                min_xcom_margin_mm = min_xcom_margin_mm.min(*xcom_m);
            }
        }
        if !min_com_margin_mm.is_finite() {
            min_com_margin_mm = 0.0;
        }
        if !min_xcom_margin_mm.is_finite() {
            min_xcom_margin_mm = 0.0;
        }
        if !tr.min_foot_gap_mm.is_finite() {
            tr.min_foot_gap_mm = 0.0;
        }
        if transit_count == 0 {
            min_transit_spd_pct = 0.0;
        }
        let mean_spd_pct = if transit_count > 0 {
            sum_spd_pct / transit_count as f64
        } else {
            0.0
        };
        let net_straight =
            (tr.end_pos[0] - tr.start_pos[0]).hypot(tr.end_pos[1] - tr.start_pos[1]);
        let path_eff_pct = if tr.walked_arc > 1e-6 {
            (net_straight / tr.walked_arc) * 100.0
        } else {
            0.0
        };
        let mean_pelvis_jerk = if tr.jerk_samples > 0 {
            tr.sum_pelvis_jerk / tr.jerk_samples as f64
        } else {
            0.0
        };
        let duty_actual_pct = if tr.healthy_leg_ticks > 0 {
            (tr.planted_leg_ticks as f64 / tr.healthy_leg_ticks as f64) * 100.0
        } else {
            0.0
        };
        let duty_dev_pts = (duty_actual_pct - tr.duty * 100.0).abs();

        // Filter swings excluding fault_tick +/- 5 or active shove windows
        let mut clean_swings: Vec<u32> = tr
            .completed_swings
            .iter()
            .filter(|&&(_, st, en)| {
                !fault_windows
                    .iter()
                    .chain(tr.shove_ticks.iter())
                    .any(|&ft| st <= ft.saturating_add(5) && en >= ft.saturating_sub(5))
            })
            .map(|&(len, _, _)| len)
            .collect();
        clean_swings.sort_unstable();
        let has_completed_swings = !clean_swings.is_empty();
        let min_swing_ticks = clean_swings.first().copied().unwrap_or(0);
        let p10_swing_ticks = if has_completed_swings {
            clean_swings[(clean_swings.len() / 10).min(clean_swings.len() - 1)]
        } else {
            0
        };

        let mut all_stances: Vec<u32> = Vec::new();
        for ls in &tr.leg_completed_stances {
            all_stances.extend_from_slice(ls);
        }
        all_stances.sort_unstable();
        let min_stance_ticks = all_stances.first().copied().unwrap_or(0);
        let stance_asym_pct = if tr.leg_n == 2
            && !tr.leg_completed_stances[0].is_empty()
            && !tr.leg_completed_stances[1].is_empty()
        {
            let min_n = tr.leg_completed_stances[0]
                .len()
                .min(tr.leg_completed_stances[1].len());
            let (s0, s1) = if min_n >= 4 {
                (
                    &tr.leg_completed_stances[0][1..min_n - 1],
                    &tr.leg_completed_stances[1][1..min_n - 1],
                )
            } else {
                (
                    &tr.leg_completed_stances[0][..min_n],
                    &tr.leg_completed_stances[1][..min_n],
                )
            };
            let m0 = s0.iter().sum::<u32>() as f64 / s0.len().max(1) as f64;
            let m1 = s1.iter().sum::<u32>() as f64 / s1.len().max(1) as f64;
            let mean_st = 0.5 * (m0 + m1);
            if mean_st > 1e-6 {
                ((m0 - m1).abs() / mean_st) * 100.0
            } else {
                0.0
            }
        } else {
            0.0
        };

        let has_ds_samples = !tr.ds_samples.is_empty();
        let ds_ticks_min = tr.ds_samples.iter().copied().min().unwrap_or(0);
        let sim_ticks_unit = tr.arrival_tick.unwrap_or(ticks_simulated);
        let elapsed_s = (sim_ticks_unit as f64) * dt_tick;
        let step_hz = if elapsed_s > 1e-6 && tr.leg_n > 0 {
            (tr.touchdowns as f64) / ((tr.leg_n as f64) * elapsed_s)
        } else {
            0.0
        };
        let total_lifts = tr.lift_phase_total + tr.lift_urgent_total;
        let urgent_lift_share_pct = if total_lifts > 0 {
            (tr.lift_urgent_total as f64 / total_lifts as f64) * 100.0
        } else {
            0.0
        };

        tr.stance_ext_samples.sort_by(f64::total_cmp);
        let ext98_ticks_pct = if !tr.stance_ext_samples.is_empty() {
            (tr.ext98_stance_ticks as f64 / tr.stance_ext_samples.len() as f64) * 100.0
        } else {
            0.0
        };
        let stance_ext_p95 = percentile_f64(&tr.stance_ext_samples, 95);

        let rigs = r.units[ui].motion.rigs();
        let clearance = tr.clearance;
        let mut lin_hull_vel_kink_u_s = 0.0f64;
        let mut mid_tick_chord_mm = 0.0f64;
        let mut lerp_200fps_knee_dps = 0.0f64;
        let mut hermite_200fps_knee_dps = 0.0f64;

        let n_poses = tr.poses_for_hermite.len();
        for k in 1..(n_poses.saturating_sub(2)) {
            let p_m1 = tr.poses_for_hermite[k - 1].hull_p;
            let p_0 = tr.poses_for_hermite[k].hull_p;
            let p_1 = tr.poses_for_hermite[k + 1].hull_p;
            let p_2 = tr.poses_for_hermite[k + 2].hull_p;

            let v_in: [f64; 3] = std::array::from_fn(|a| (p_0[a] - p_m1[a]) / dt_tick);
            let v_out: [f64; 3] = std::array::from_fn(|a| (p_1[a] - p_0[a]) / dt_tick);
            let kink = ((v_out[0] - v_in[0]).powi(2)
                + (v_out[1] - v_in[1]).powi(2)
                + (v_out[2] - v_in[2]).powi(2))
            .sqrt();
            lin_hull_vel_kink_u_s = lin_hull_vel_kink_u_s.max(kink);

            let m0 = hermite_tangent(p_m1, p_0, p_1);
            let m1 = hermite_tangent(p_0, p_1, p_2);
            let mid_lin: [f64; 3] = std::array::from_fn(|a| 0.5 * (p_0[a] + p_1[a]));
            let mid_herm = eval_hermite(p_0, p_1, m0, m1, 0.5);
            let dev_u = ((mid_herm[0] - mid_lin[0]).powi(2)
                + (mid_herm[1] - mid_lin[1]).powi(2)
                + (mid_herm[2] - mid_lin[2]).powi(2))
            .sqrt();
            mid_tick_chord_mm = mid_tick_chord_mm.max(dev_u * world_mm);

            let m_prev0 = if k >= 2 {
                hermite_tangent(tr.poses_for_hermite[k - 2].hull_p, p_m1, p_0)
            } else {
                std::array::from_fn(|a| p_0[a] - p_m1[a])
            };
            let head_rad = (tr.poses_for_hermite[k].head as f64) * std::f64::consts::TAU
                / (fx::angle::FULL as f64);
            let (ch, sh) = (head_rad.cos(), head_rad.sin());
            let solve_kn_at =
                |hull_p: [f64; 3], foot_w: [f64; 3], li: usize, soft_ik: bool| -> f64 {
                    let rig = &rigs[li];
                    let base = [hull_p[0], hull_p[1] - clearance, hull_p[2]];
                    let d = [
                        foot_w[0] - base[0],
                        foot_w[1] - base[1],
                        foot_w[2] - base[2],
                    ];
                    let lx = d[0] * ch + d[2] * sh;
                    let ly = d[1];
                    let lz = -d[0] * sh + d[2] * ch;
                    let hip = v3_f64(rig.hip);
                    let hd = [lx - hip[0], ly - hip[1], lz - hip[2]];
                    let len = (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt();
                    let l1 = fx_f64(rig.l1);
                    let l2 = fx_f64(rig.l2);
                    let max_l = l1 + l2;
                    let min_l = (l1 - l2).abs().max(0.001);
                    let dist = if soft_ik {
                        let ankle_rest = v3_f64(rig.ankle);
                        let rest_len = ((ankle_rest[0] - hip[0]).powi(2)
                            + (ankle_rest[1] - hip[1]).powi(2)
                            + (ankle_rest[2] - hip[2]).powi(2))
                        .sqrt();
                        let r_cap =
                            (max_l * 0.990).max((rest_len + max_l * 0.008).min(max_l * 0.994));
                        let r_soft = (max_l * 0.90).max(rest_len).min(r_cap);
                        if len <= r_soft {
                            len.max(min_l)
                        } else {
                            let delta_max = r_cap - r_soft;
                            if delta_max <= 0.001 {
                                len.clamp(min_l, r_cap)
                            } else {
                                let x = len - r_soft;
                                (r_soft + (delta_max * x) / (delta_max + x)).max(min_l)
                            }
                        }
                    } else {
                        len.clamp(min_l, max_l * 0.999)
                    };
                    let cos_ext =
                        ((dist * dist - l1 * l1 - l2 * l2) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
                    cos_ext.acos().to_degrees()
                };

            for li in 0..rigs.len() {
                if tr.poses_for_hermite[k - 1].legs[li].planted
                    && tr.poses_for_hermite[k].legs[li].planted
                    && tr.poses_for_hermite[k + 1].legs[li].planted
                {
                    let fw = tr.poses_for_hermite[k].legs[li].contact_w;
                    let p_lin_before = std::array::from_fn(|a| p_m1[a] + 0.9 * (p_0[a] - p_m1[a]));
                    let p_lin_after = std::array::from_fn(|a| p_0[a] + 0.1 * (p_1[a] - p_0[a]));
                    let kn0_lin = solve_kn_at(p_0, fw, li, false);
                    let w_lin_in = (kn0_lin - solve_kn_at(p_lin_before, fw, li, false)) / dt_sub;
                    let w_lin_out = (solve_kn_at(p_lin_after, fw, li, false) - kn0_lin) / dt_sub;
                    lerp_200fps_knee_dps = lerp_200fps_knee_dps.max((w_lin_out - w_lin_in).abs());

                    let p_h_before = eval_hermite(p_m1, p_0, m_prev0, m0, 0.9);
                    let p_h_after = eval_hermite(p_0, p_1, m0, m1, 0.1);
                    let kn0_h = solve_kn_at(p_0, fw, li, true);
                    let w_h_in = (kn0_h - solve_kn_at(p_h_before, fw, li, true)) / dt_sub;
                    let w_h_out = (solve_kn_at(p_h_after, fw, li, true) - kn0_h) / dt_sub;
                    hermite_200fps_knee_dps =
                        hermite_200fps_knee_dps.max((w_h_out - w_h_in).abs());
                }
            }
        }

        // True 200 FPS (dt = 5 ms, 10 substeps/tick) Swing + Stance Kinematics across ALL healthy legs
        let mut subtick_knee_rate_max_dps = 0.0f64;
        let mut subtick_knee_accel_max_dps2 = 0.0f64;
        let mut subtick_foot_accel_max_mps2 = 0.0f64;

        let sub_lo = transit_lo.max(1);
        let sub_hi = transit_hi.min(n_poses.saturating_sub(2));
        if sub_lo < sub_hi && n_poses >= 4 {
            let mut unwrapped_yaw = vec![0.0f64; n_poses];
            unwrapped_yaw[0] = (tr.poses_for_hermite[0].head as f64) * std::f64::consts::TAU
                / (fx::angle::FULL as f64);
            for k in 1..n_poses {
                let dh = fx::angle::diff(
                    tr.poses_for_hermite[k].head,
                    tr.poses_for_hermite[k - 1].head,
                );
                unwrapped_yaw[k] = unwrapped_yaw[k - 1]
                    + (dh as f64) * std::f64::consts::TAU / (fx::angle::FULL as f64);
            }

            let n_intervals = sub_hi - sub_lo;
            for li in 0..rigs.len() {
                if (sub_lo..=sub_hi).any(|k| tr.poses_for_hermite[k].legs[li].severed) {
                    continue;
                }
                let leg_len_u = fx_f64(rigs[li].l1) + fx_f64(rigs[li].l2);
                let max_planted_step = (leg_len_u * 0.25).max(6.0);
                let clamp_step = |was_p: [f64; 3],
                                  prev_sw: Option<SwingArcSnap>,
                                  raw_now: [f64; 3],
                                  cur_sw: Option<SwingArcSnap>|
                 -> [f64; 3] {
                    if prev_sw.is_some() || cur_sw.is_some() {
                        return raw_now;
                    }
                    let d: [f64; 3] = std::array::from_fn(|a| raw_now[a] - was_p[a]);
                    let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                    if d2 <= max_planted_step * max_planted_step {
                        raw_now
                    } else {
                        let s = max_planted_step / d2.sqrt();
                        std::array::from_fn(|a| was_p[a] + d[a] * s)
                    }
                };
                let s_seed_0 = &tr.poses_for_hermite[sub_lo - 1].legs[li];
                let s_seed_1 = &tr.poses_for_hermite[sub_lo].legs[li];
                let mut vis_was_pos = clamp_step(
                    s_seed_0.contact_w,
                    s_seed_0.swing_arc,
                    s_seed_1.contact_w,
                    s_seed_1.swing_arc,
                );
                let mut prev_foot_vel = interpolate_foot_subtick_u(
                    s_seed_0.contact_w,
                    [0.0; 3],
                    s_seed_0.swing_arc,
                    vis_was_pos,
                    s_seed_1.swing_arc,
                    1.0,
                )
                .1;
                let mut samples: Vec<([f64; 3], f64)> = Vec::with_capacity(n_intervals * 10 + 1);
                for k in sub_lo..sub_hi {
                    let rb_m1 = tr.poses_for_hermite[k - 1].root_base;
                    let rb_0 = tr.poses_for_hermite[k].root_base;
                    let rb_1 = tr.poses_for_hermite[k + 1].root_base;
                    let rb_2 = tr.poses_for_hermite[k + 2].root_base;
                    let m_rb0 = hermite_tangent(rb_m1, rb_0, rb_1);
                    let m_rb1 = hermite_tangent(rb_0, rb_1, rb_2);

                    let yw_m1 = unwrapped_yaw[k - 1];
                    let yw_0 = unwrapped_yaw[k];
                    let yw_1 = unwrapped_yaw[k + 1];
                    let yw_2 = unwrapped_yaw[k + 2];
                    let m_yw0 = hermite_1d_tangent(yw_m1, yw_0, yw_1);
                    let m_yw1 = hermite_1d_tangent(yw_0, yw_1, yw_2);

                    let up_m1 = tr.poses_for_hermite[k - 1].up;
                    let up_0 = tr.poses_for_hermite[k].up;
                    let up_1 = tr.poses_for_hermite[k + 1].up;
                    let up_2 = tr.poses_for_hermite[k + 2].up;
                    let m_up0 = hermite_tangent(up_m1, up_0, up_1);
                    let m_up1 = hermite_tangent(up_0, up_1, up_2);

                    let s0 = &tr.poses_for_hermite[k].legs[li];
                    let s1 = &tr.poses_for_hermite[k + 1].legs[li];
                    let vis_now_pos =
                        clamp_step(vis_was_pos, s0.swing_arc, s1.contact_w, s1.swing_arc);

                    let s_end = if k + 1 == sub_hi { 10 } else { 9 };
                    for sub in 0..=s_end {
                        let alpha = (sub as f64) * 0.1;
                        let rb_t = eval_hermite(rb_0, rb_1, m_rb0, m_rb1, alpha);
                        let yaw_t = eval_hermite_1d(yw_0, yw_1, m_yw0, m_yw1, alpha);
                        let up_t = eval_hermite(up_0, up_1, m_up0, m_up1, alpha);

                        let foot_w = interpolate_foot_subtick_u(
                            vis_was_pos,
                            prev_foot_vel,
                            s0.swing_arc,
                            vis_now_pos,
                            s1.swing_arc,
                            alpha,
                        )
                        .0;

                        let kn_deg =
                            solve_signed_knee_subtick(&rigs[li], rb_t, yaw_t, up_t, foot_w);
                        let foot_m = [foot_w[0] * m_per_u, foot_w[1] * m_per_u, foot_w[2] * m_per_u];
                        samples.push((foot_m, kn_deg));
                    }
                    prev_foot_vel = interpolate_foot_subtick_u(
                        vis_was_pos,
                        prev_foot_vel,
                        s0.swing_arc,
                        vis_now_pos,
                        s1.swing_arc,
                        1.0,
                    )
                    .1;
                    vis_was_pos = vis_now_pos;
                }

                if samples.len() >= 3 {
                    let mut vels: Vec<([f64; 3], f64)> = Vec::with_capacity(samples.len() - 1);
                    for m in 1..samples.len() {
                        let vf = std::array::from_fn(|a| {
                            (samples[m].0[a] - samples[m - 1].0[a]) / dt_sub
                        });
                        let vk = (samples[m].1 - samples[m - 1].1) / dt_sub;
                        subtick_knee_rate_max_dps = subtick_knee_rate_max_dps.max(vk.abs());
                        vels.push((vf, vk));
                    }
                    // Smooth 4-substep (20 ms) derivative on 200 Hz velocities eliminates
                    // single-substep tick-junction residual spikes while capturing full swing/twitch accel
                    let win = 4usize;
                    let dt_win = (win as f64) * dt_sub;
                    for m in win..vels.len() {
                        let af = ((vels[m].0[0] - vels[m - win].0[0]).powi(2)
                            + (vels[m].0[1] - vels[m - win].0[1]).powi(2)
                            + (vels[m].0[2] - vels[m - win].0[2]).powi(2))
                        .sqrt()
                            / dt_win;
                        let ak = (vels[m].1 - vels[m - win].1).abs() / dt_win;
                        subtick_foot_accel_max_mps2 = subtick_foot_accel_max_mps2.max(af);
                        subtick_knee_accel_max_dps2 = subtick_knee_accel_max_dps2.max(ak);
                    }
                }
            }
        }

        tr.motor_us_samples.sort_unstable();
        let motor_p99_us = percentile_u64(&tr.motor_us_samples, 99);

        let mut summary = RunSummary {
            surface,
            walker_label: tr.walker_label.clone(),
            walker_slug_label: tr.walker_slug_label,
            scenario,
            ticks_simulated: sim_ticks_unit,
            reached,
            arrival_tick: tr.arrival_tick,
            start_delay: s_delay,
            stall_ticks,
            stall_causes,
            recovery_escapes: tr.recovery_escapes,
            replans: tr.replans,
            hull_contacts: tr.hull_contacts,
            retarget_orders,
            min_retarget_spd_pct,
            mean_spd_pct,
            min_transit_spd_pct,
            path_eff_pct,
            window_rejections: tr.window_rejections,
            step_p50_us,
            step_p95_us,
            step_p99_us,
            motor_p99_us,
            max_tick_us,
            max_pelvis_dy_u: tr.max_pelvis_dy_u,
            mean_pelvis_jerk,
            max_pelvis_accel_u_s2: tr.max_pelvis_accel_u_s2,
            max_tilt_step_deg: tr.max_tilt_step_deg,
            max_floor_jump_u: tr.max_floor_jump_u,
            min_com_margin_mm,
            xcom_margin_mm: min_xcom_margin_mm,
            min_foot_gap_mm: tr.min_foot_gap_mm,
            max_swing_clearance_mm: tr.max_swing_clearance_mm,
            duty_actual_pct,
            duty_dev_pts,
            stance_asym_pct,
            step_hz,
            zero_planted_ticks: tr.zero_planted_ticks,
            zero_ready_ticks: tr.zero_ready_ticks,
            riser_wait_ticks: tr.riser_wait_ticks,
            max_touchdown_err_u: tr.max_touchdown_err_u,
            max_planted_slide_mm: tr.max_planted_slide_mm,
            planted_jumps: tr.planted_jumps,
            teleport_events: tr.teleport_events,
            max_foot_step_3d_mm: tr.max_foot_step_3d_mm,
            swing_reversals: tr.swing_reversals,
            max_swing_jerk_mm: tr.max_swing_jerk_mm,
            min_swing_ticks,
            p10_swing_ticks,
            min_stance_ticks,
            short_stances: tr.short_stances,
            ds_ticks_min,
            urgent_lift_share_pct,
            trace_dropped: tr.trace_dropped,
            max_ext_pct: tr.max_ext_pct,
            ext98_ticks_pct,
            stance_ext_p95,
            max_knee_delta_deg: tr.max_knee_delta_deg,
            max_knee_delta_swing_deg: tr.max_knee_delta_swing_deg,
            max_knee_delta_stance_deg: tr.max_knee_delta_stance_deg,
            max_knee_at_90pct_deg: tr.max_knee_at_90pct_deg,
            shin_flips: tr.shin_flips,
            shin_stretch_max_mm: tr.shin_stretch_max_mm,
            max_contact_error_mm: tr.max_contact_error_mm,
            lin_hull_vel_kink_u_s,
            hermite_hull_vel_kink_u_s: 0.0,
            mid_tick_chord_mm,
            lerp_200fps_knee_dps,
            hermite_200fps_knee_dps,
            subtick_knee_rate_max_dps,
            subtick_knee_accel_max_dps2,
            subtick_foot_accel_max_mps2,
            gate_violations: Vec::new(),
            state_hash: state_hash_str.clone(),
            replay_status,
            replay_compared_steps,
            replay_passed,
            matter_balanced,
            snapshots: snapshots_written.clone(),
        };
        summary.gate_violations = evaluate_gate_violations(
            &summary,
            tr.kind,
            &overrides.gate,
            has_completed_swings,
            has_ds_samples,
        );
        summaries.push(summary);

        if want_trace {
            traces.push(CaseTrace {
                key: format!("{}/{}", surface.name(), tr.walker_label),
                surface: surface.name(),
                walker: tr.walker_label,
                leg_count: tr.leg_n,
                legs_meta: tr.legs_meta,
                goal_mm: [tr.goal[0] as f64 * world_mm, tr.goal[1] as f64 * world_mm],
                frames: tr.trace_frames,
            });
        }
    }

    (summaries, traces)
}

// ---------------------------------------------------------------------------
// Zero-dependency recursive-descent JSON parser for `--batch <batch.json>`
// ---------------------------------------------------------------------------

enum JsonVal {
    Null,
    Bool,
    Num(String),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn as_opt_string(&self) -> Option<String> {
        match self {
            JsonVal::Str(s) => Some(s.clone()),
            JsonVal::Num(n) => Some(n.clone()),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            JsonVal::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len()
            && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.i += 1;
        }
    }

    fn parse_val(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let Some(&ch) = self.b.get(self.i) else {
            return Err("unexpected EOF in JSON".to_string());
        };
        match ch {
            b'"' => self.parse_str().map(JsonVal::Str),
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b'n' if self.b[self.i..].starts_with(b"null") => {
                self.i += 4;
                Ok(JsonVal::Null)
            }
            b't' if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(JsonVal::Bool)
            }
            b'f' if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(JsonVal::Bool)
            }
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                while self.i < self.b.len()
                    && matches!(
                        self.b[self.i],
                        b'-' | b'+' | b'0'..=b'9' | b'.' | b'e' | b'E'
                    )
                {
                    self.i += 1;
                }
                let s = std::str::from_utf8(&self.b[start..self.i])
                    .map_err(|e| e.to_string())?
                    .to_string();
                Ok(JsonVal::Num(s))
            }
            other => Err(format!(
                "unexpected JSON byte {:?} at offset {}",
                other as char, self.i
            )),
        }
    }

    fn parse_str(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.b.get(self.i) != Some(&b'"') {
            return Err(format!("expected '\"' at offset {}", self.i));
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let b0 = self.b[self.i];
            if b0 == b'"' {
                self.i += 1;
                return Ok(out);
            }
            if b0 == b'\\' {
                self.i += 1;
                let Some(&esc) = self.b.get(self.i) else {
                    return Err("unterminated escape in JSON string".to_string());
                };
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if self.i + 4 > self.b.len() {
                            return Err("truncated \\uXXXX escape".to_string());
                        }
                        let hex = std::str::from_utf8(&self.b[self.i..self.i + 4])
                            .map_err(|e| e.to_string())?;
                        let cp = u32::from_str_radix(hex, 16)
                            .map_err(|_| format!("invalid \\u{hex}"))?;
                        self.i += 4;
                        if let Some(c) = char::from_u32(cp) {
                            out.push(c);
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                let rest = std::str::from_utf8(&self.b[self.i..])
                    .map_err(|e| format!("invalid UTF-8 in JSON string: {e}"))?;
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                self.i += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_arr(&mut self) -> Result<JsonVal, String> {
        self.i += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b']') {
                self.i += 1;
                return Ok(JsonVal::Arr(items));
            }
            items.push(self.parse_val()?);
            self.skip_ws();
            match self.b.get(self.i) {
                Some(&b',') => self.i += 1,
                Some(&b']') => {
                    self.i += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.i)),
            }
        }
    }

    fn parse_obj(&mut self) -> Result<JsonVal, String> {
        self.i += 1; // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b'}') {
                self.i += 1;
                return Ok(JsonVal::Obj(entries));
            }
            let key = self.parse_str()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err(format!("expected ':' after key {key:?} at offset {}", self.i));
            }
            self.i += 1;
            let val = self.parse_val()?;
            entries.push((key, val));
            self.skip_ws();
            match self.b.get(self.i) {
                Some(&b',') => self.i += 1,
                Some(&b'}') => {
                    self.i += 1;
                    return Ok(JsonVal::Obj(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.i)),
            }
        }
    }
}

struct BatchPointSpec {
    id: String,
    label: String,
    overrides: OverridePaths,
}

fn parse_batch_file(path: &Path, base_overrides: &OverridePaths) -> Result<Vec<BatchPointSpec>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut parser = JsonParser {
        b: text.as_bytes(),
        i: 0,
    };
    let root = parser
        .parse_val()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let points_arr = match root.get("points") {
        Some(JsonVal::Arr(arr)) => arr,
        _ => match &root {
            JsonVal::Arr(arr) => arr,
            _ => return Err(format!("{}: missing \"points\" array", path.display())),
        },
    };
    let mut out = Vec::with_capacity(points_arr.len());
    for (idx, item) in points_arr.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(JsonVal::as_opt_string)
            .unwrap_or_else(|| idx.to_string());
        let label = item
            .get("label")
            .and_then(JsonVal::as_opt_string)
            .unwrap_or_else(|| id.clone());
        let pick = |key: &str, fallback: &Option<String>| -> Option<String> {
            match item.get(key) {
                Some(JsonVal::Null) => None,
                Some(v) => v.as_opt_string().or_else(|| fallback.clone()),
                None => fallback.clone(),
            }
        };
        let point_has_ml = item.get("walking_ml").and_then(JsonVal::as_opt_string).is_some();
        out.push(BatchPointSpec {
            id,
            label,
            overrides: OverridePaths {
                walking_terrain: pick("walking_terrain", &base_overrides.walking_terrain),
                walking_ml: pick("walking_ml", &base_overrides.walking_ml),
                locomotion_mode: if point_has_ml {
                    None
                } else {
                    base_overrides.locomotion_mode
                },
                navigation: pick("navigation", &base_overrides.navigation),
                sim: pick("sim", &base_overrides.sim),
                spider: pick("spider", &base_overrides.spider),
                walker_rig: pick("walker_rig", &base_overrides.walker_rig),
                walking_gate: pick("walking_gate", &base_overrides.walking_gate),
            },
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// JSON Serialization & Console Formatting
// ---------------------------------------------------------------------------

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_opt_str(out: &mut String, opt: Option<&str>) {
    match opt {
        Some(s) => push_json_str(out, s),
        None => out.push_str("null"),
    }
}

fn push_json_f64(out: &mut String, v: f64, decimals: usize) {
    if !v.is_finite() {
        out.push_str("0.0");
        return;
    }
    let _ = write!(out, "{v:.decimals$}");
}

fn push_json_arr3(out: &mut String, a: [f64; 3], decimals: usize) {
    out.push('[');
    push_json_f64(out, a[0], decimals);
    out.push(',');
    push_json_f64(out, a[1], decimals);
    out.push(',');
    push_json_f64(out, a[2], decimals);
    out.push(']');
}

fn render_list_json() -> String {
    let mut out = String::new();
    out.push_str("{\"walkers\":[");
    for (i, &w) in WALKERS.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, walker_slug(w));
    }
    out.push_str("],\"surfaces\":[");
    for (i, &s) in EngineSurface::ALL_SURFACES.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s.slug());
    }
    out.push_str("],\"presets\":{\"quick\":[");
    for (i, &s) in EngineSurface::QUICK_PRESET.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s.slug());
    }
    out.push_str("],\"hard\":[");
    for (i, &s) in EngineSurface::HARD_PRESET.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s.slug());
    }
    out.push_str("],\"all\":[");
    for (i, &s) in EngineSurface::STOCK_12.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s.slug());
    }
    out.push_str("],\"torture\":[");
    for (i, &s) in EngineSurface::TORTURE_PRESET.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, s.slug());
    }
    out.push_str("]},\"scenarios\":[");
    for (i, &sc) in ScenarioKind::ALL.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, sc.slug());
    }
    out.push_str("],\"ron_targets\":[");
    for (i, tgt) in [
        "walking-terrain",
        "walking-ml",
        "navigation",
        "sim",
        "spider",
        "walker-rig",
        "walking-gate",
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            out.push(',');
        }
        push_json_str(&mut out, tgt);
    }
    out.push_str("]}");
    out
}

fn render_summary_json(
    args: &CliArgs,
    override_paths: &OverridePaths,
    runs: &[RunSummary],
    wall_ms: u64,
) -> String {
    let reached_count = runs.iter().filter(|r| r.reached).count();
    let total_stalls: u32 = runs.iter().map(|r| r.stall_ticks).sum();
    let total_rec_esc: u32 = runs.iter().map(|r| r.recovery_escapes).sum();
    let total_replans: u32 = runs.iter().map(|r| r.replans).sum();
    let total_hull_contacts: u32 = runs.iter().map(|r| r.hull_contacts).sum();
    let max_tick_us: u64 = runs.iter().map(|r| r.max_tick_us).max().unwrap_or(0);
    let max_motor_p99_us: u64 = runs.iter().map(|r| r.motor_p99_us).max().unwrap_or(0);
    let max_pelvis_dy_u: f64 = runs
        .iter()
        .map(|r| r.max_pelvis_dy_u)
        .fold(0.0, f64::max);
    let max_tilt_step_deg: f64 = runs
        .iter()
        .map(|r| r.max_tilt_step_deg)
        .fold(0.0, f64::max);
    let min_foot_gap_mm: f64 = runs
        .iter()
        .map(|r| r.min_foot_gap_mm)
        .fold(f64::INFINITY, f64::min);
    let min_foot_gap_mm = if min_foot_gap_mm.is_finite() {
        min_foot_gap_mm
    } else {
        0.0
    };
    let max_swing_clearance_mm: f64 = runs
        .iter()
        .map(|r| r.max_swing_clearance_mm)
        .fold(0.0, f64::max);
    let total_riser_wait_ticks: u32 = runs.iter().map(|r| r.riser_wait_ticks).sum();
    let max_knee_at_90pct_deg: f64 = runs
        .iter()
        .map(|r| r.max_knee_at_90pct_deg)
        .fold(0.0, f64::max);
    let max_hermite_200fps_knee_dps: f64 = runs
        .iter()
        .map(|r| r.hermite_200fps_knee_dps)
        .fold(0.0, f64::max);
    let max_subtick_knee_rate_dps: f64 = runs
        .iter()
        .map(|r| r.subtick_knee_rate_max_dps)
        .fold(0.0, f64::max);
    let total_teleport_events: u32 = runs.iter().map(|r| r.teleport_events).sum();
    let total_swing_reversals: u32 = runs.iter().map(|r| r.swing_reversals).sum();
    let total_short_stances: u32 = runs.iter().map(|r| r.short_stances).sum();
    let total_gate_violations: usize = runs.iter().map(|r| r.gate_violations.len()).sum();
    let cases_failing_gate: usize = runs.iter().filter(|r| !r.gate_violations.is_empty()).count();
    let all_matter_balanced = runs.iter().all(|r| r.matter_balanced);
    let all_replays_passed =
        args.replay_check && !runs.is_empty() && runs.iter().all(|r| r.replay_passed);
    let total_replay_compared_steps: u32 = runs.iter().map(|r| r.replay_compared_steps).sum();

    let mut out = String::with_capacity(runs.len() * 2400 + 1024);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"schema_version\": 1,");
    out.push_str("  \"scenario\": ");
    push_json_str(&mut out, args.scenario.slug());
    out.push_str(",\n");
    let _ = writeln!(out, "  \"tick_rate\": {},", sim_core::TICKS_PER_SECOND);
    let _ = writeln!(out, "  \"world_mm\": {},", voxel::unit::WORLD_MM);
    let _ = writeln!(out, "  \"jobs\": {},", args.jobs);
    let _ = writeln!(out, "  \"profile_cpu\": {},", args.profile_cpu);
    let _ = writeln!(out, "  \"replay_check\": {},", args.replay_check);

    out.push_str("  \"overrides\": {\"walking_terrain\": ");
    push_json_opt_str(&mut out, override_paths.walking_terrain.as_deref());
    out.push_str(", \"walking_ml\": ");
    push_json_opt_str(&mut out, override_paths.walking_ml.as_deref());
    out.push_str(", \"navigation\": ");
    push_json_opt_str(&mut out, override_paths.navigation.as_deref());
    out.push_str(", \"sim\": ");
    push_json_opt_str(&mut out, override_paths.sim.as_deref());
    out.push_str(", \"spider\": ");
    push_json_opt_str(&mut out, override_paths.spider.as_deref());
    out.push_str(", \"walker_rig\": ");
    push_json_opt_str(&mut out, override_paths.walker_rig.as_deref());
    out.push_str(", \"walking_gate\": ");
    push_json_opt_str(&mut out, override_paths.walking_gate.as_deref());
    out.push_str(", \"sever_legs\": [");
    for (i, &l) in args.sever_legs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{l}");
    }
    out.push_str("], \"shove\": ");
    if let Some([vx, vz]) = args.shove_xz {
        out.push('[');
        push_json_f64(&mut out, vx, 3);
        out.push_str(", ");
        push_json_f64(&mut out, vz, 3);
        out.push(']');
    } else {
        out.push_str("null");
    }
    let _ = writeln!(out, ", \"fault_tick\": {}}},", args.fault_tick);
    let _ = writeln!(out, "  \"wall_ms\": {wall_ms},");

    out.push_str("  \"totals\": {");
    let _ = write!(
        out,
        "\"cases\": {}, \"reached\": {}, \"total_stalls\": {}, \"total_recovery_escapes\": {}, \"total_replans\": {}, \"total_hull_contacts\": {}, \"max_tick_us\": {}, \"max_motor_p99_us\": {}, \"max_pelvis_dy_u\": ",
        runs.len(),
        reached_count,
        total_stalls,
        total_rec_esc,
        total_replans,
        total_hull_contacts,
        max_tick_us,
        max_motor_p99_us
    );
    push_json_f64(&mut out, max_pelvis_dy_u, 4);
    out.push_str(", \"max_tilt_step_deg\": ");
    push_json_f64(&mut out, max_tilt_step_deg, 3);
    out.push_str(", \"min_foot_gap_mm\": ");
    push_json_f64(&mut out, min_foot_gap_mm, 2);
    out.push_str(", \"max_swing_clearance_mm\": ");
    push_json_f64(&mut out, max_swing_clearance_mm, 2);
    let _ = write!(
        out,
        ", \"total_riser_wait_ticks\": {total_riser_wait_ticks}, \"max_knee_at_90pct_deg\": "
    );
    push_json_f64(&mut out, max_knee_at_90pct_deg, 3);
    out.push_str(", \"max_hermite_200fps_knee_dps\": ");
    push_json_f64(&mut out, max_hermite_200fps_knee_dps, 2);
    out.push_str(", \"max_subtick_knee_rate_dps\": ");
    push_json_f64(&mut out, max_subtick_knee_rate_dps, 2);
    let _ = writeln!(
        out,
        ", \"total_teleport_events\": {total_teleport_events}, \"total_swing_reversals\": {total_swing_reversals}, \"total_short_stances\": {total_short_stances}, \"total_gate_violations\": {total_gate_violations}, \"cases_failing_gate\": {cases_failing_gate}, \"all_matter_balanced\": {all_matter_balanced}, \"all_replays_passed\": {all_replays_passed}, \"total_replay_compared_steps\": {total_replay_compared_steps}}},"
    );

    out.push_str("  \"runs\": [\n");
    for (ri, r) in runs.iter().enumerate() {
        out.push_str("    {");
        out.push_str("\"surface\": ");
        push_json_str(&mut out, r.surface.name());
        out.push_str(", \"surface_slug\": ");
        push_json_str(&mut out, r.surface.slug());
        out.push_str(", \"walker\": ");
        push_json_str(&mut out, &r.walker_label);
        out.push_str(", \"walker_slug\": ");
        push_json_str(&mut out, &r.walker_slug_label);
        out.push_str(", \"scenario\": ");
        push_json_str(&mut out, r.scenario.slug());
        let _ = write!(
            out,
            ", \"ticks_simulated\": {}, \"reached\": {}, \"arrival_tick\": ",
            r.ticks_simulated, r.reached
        );
        match r.arrival_tick {
            Some(t) => {
                let _ = write!(out, "{t}");
            }
            None => out.push_str("null"),
        }
        let _ = write!(
            out,
            ", \"start_delay\": {}, \"stall_ticks\": {}, \"stall_causes\": {{",
            r.start_delay, r.stall_ticks
        );
        for (ci, (k, v)) in r.stall_causes.iter().enumerate() {
            if ci > 0 {
                out.push_str(", ");
            }
            push_json_str(&mut out, k);
            let _ = write!(out, ": {v}");
        }
        let _ = write!(
            out,
            "}}, \"recovery_escapes\": {}, \"replans\": {}, \"hull_contacts\": {}, \"retarget_orders\": {}, \"min_retarget_spd_pct\": ",
            r.recovery_escapes, r.replans, r.hull_contacts, r.retarget_orders
        );
        push_json_f64(&mut out, r.min_retarget_spd_pct, 2);
        out.push_str(", \"mean_spd_pct\": ");
        push_json_f64(&mut out, r.mean_spd_pct, 2);
        out.push_str(", \"min_transit_spd_pct\": ");
        push_json_f64(&mut out, r.min_transit_spd_pct, 2);
        out.push_str(", \"path_eff_pct\": ");
        push_json_f64(&mut out, r.path_eff_pct, 2);
        let _ = write!(
            out,
            ", \"window_rejections\": {}, \"step_p50_us\": {}, \"step_p95_us\": {}, \"step_p99_us\": {}, \"motor_p99_us\": {}, \"max_tick_us\": {}, \"max_pelvis_dy_u\": ",
            r.window_rejections,
            r.step_p50_us,
            r.step_p95_us,
            r.step_p99_us,
            r.motor_p99_us,
            r.max_tick_us
        );
        push_json_f64(&mut out, r.max_pelvis_dy_u, 4);
        out.push_str(", \"mean_pelvis_jerk\": ");
        push_json_f64(&mut out, r.mean_pelvis_jerk, 5);
        out.push_str(", \"max_pelvis_accel_u_s2\": ");
        push_json_f64(&mut out, r.max_pelvis_accel_u_s2, 2);
        out.push_str(", \"max_tilt_step_deg\": ");
        push_json_f64(&mut out, r.max_tilt_step_deg, 3);
        out.push_str(", \"max_floor_jump_u\": ");
        push_json_f64(&mut out, r.max_floor_jump_u, 3);
        out.push_str(", \"min_com_margin_mm\": ");
        push_json_f64(&mut out, r.min_com_margin_mm, 2);
        out.push_str(", \"xcom_margin_mm\": ");
        push_json_f64(&mut out, r.xcom_margin_mm, 2);
        out.push_str(", \"min_foot_gap_mm\": ");
        push_json_f64(&mut out, r.min_foot_gap_mm, 2);
        out.push_str(", \"max_swing_clearance_mm\": ");
        push_json_f64(&mut out, r.max_swing_clearance_mm, 2);
        out.push_str(", \"duty_actual_pct\": ");
        push_json_f64(&mut out, r.duty_actual_pct, 2);
        out.push_str(", \"duty_dev_pts\": ");
        push_json_f64(&mut out, r.duty_dev_pts, 2);
        out.push_str(", \"stance_asym_pct\": ");
        push_json_f64(&mut out, r.stance_asym_pct, 2);
        out.push_str(", \"step_hz\": ");
        push_json_f64(&mut out, r.step_hz, 2);
        let _ = write!(
            out,
            ", \"zero_planted_ticks\": {}, \"zero_ready_ticks\": {}, \"riser_wait_ticks\": {}, \"max_touchdown_err_u\": ",
            r.zero_planted_ticks, r.zero_ready_ticks, r.riser_wait_ticks
        );
        push_json_f64(&mut out, r.max_touchdown_err_u, 3);
        out.push_str(", \"max_planted_slide_mm\": ");
        push_json_f64(&mut out, r.max_planted_slide_mm, 2);
        let _ = write!(
            out,
            ", \"planted_jumps\": {}, \"teleport_events\": {}, \"max_foot_step_3d_mm\": ",
            r.planted_jumps, r.teleport_events
        );
        push_json_f64(&mut out, r.max_foot_step_3d_mm, 2);
        let _ = write!(out, ", \"swing_reversals\": {}, \"max_swing_jerk_mm\": ", r.swing_reversals);
        push_json_f64(&mut out, r.max_swing_jerk_mm, 2);
        let _ = write!(
            out,
            ", \"min_swing_ticks\": {}, \"p10_swing_ticks\": {}, \"min_stance_ticks\": {}, \"short_stances\": {}, \"ds_ticks_min\": {}, \"urgent_lift_share_pct\": ",
            r.min_swing_ticks,
            r.p10_swing_ticks,
            r.min_stance_ticks,
            r.short_stances,
            r.ds_ticks_min
        );
        push_json_f64(&mut out, r.urgent_lift_share_pct, 2);
        let _ = write!(out, ", \"trace_dropped\": {}, \"max_ext_pct\": ", r.trace_dropped);
        push_json_f64(&mut out, r.max_ext_pct, 2);
        out.push_str(", \"ext98_ticks_pct\": ");
        push_json_f64(&mut out, r.ext98_ticks_pct, 2);
        out.push_str(", \"stance_ext_p95\": ");
        push_json_f64(&mut out, r.stance_ext_p95, 2);
        out.push_str(", \"max_knee_delta_deg\": ");
        push_json_f64(&mut out, r.max_knee_delta_deg, 2);
        out.push_str(", \"max_knee_delta_swing_deg\": ");
        push_json_f64(&mut out, r.max_knee_delta_swing_deg, 2);
        out.push_str(", \"max_knee_delta_stance_deg\": ");
        push_json_f64(&mut out, r.max_knee_delta_stance_deg, 2);
        out.push_str(", \"max_knee_at_90pct_deg\": ");
        push_json_f64(&mut out, r.max_knee_at_90pct_deg, 2);
        let _ = write!(out, ", \"shin_flips\": {}, \"shin_stretch_max_mm\": ", r.shin_flips);
        push_json_f64(&mut out, r.shin_stretch_max_mm, 2);
        out.push_str(", \"max_contact_error_mm\": ");
        push_json_f64(&mut out, r.max_contact_error_mm, 3);
        out.push_str(", \"lin_hull_vel_kink_u_s\": ");
        push_json_f64(&mut out, r.lin_hull_vel_kink_u_s, 3);
        out.push_str(", \"hermite_hull_vel_kink_u_s\": ");
        push_json_f64(&mut out, r.hermite_hull_vel_kink_u_s, 3);
        out.push_str(", \"mid_tick_chord_mm\": ");
        push_json_f64(&mut out, r.mid_tick_chord_mm, 2);
        out.push_str(", \"lerp_200fps_knee_dps\": ");
        push_json_f64(&mut out, r.lerp_200fps_knee_dps, 2);
        out.push_str(", \"hermite_200fps_knee_dps\": ");
        push_json_f64(&mut out, r.hermite_200fps_knee_dps, 2);
        out.push_str(", \"subtick_knee_rate_max_dps\": ");
        push_json_f64(&mut out, r.subtick_knee_rate_max_dps, 2);
        out.push_str(", \"subtick_knee_accel_max_dps2\": ");
        push_json_f64(&mut out, r.subtick_knee_accel_max_dps2, 1);
        out.push_str(", \"subtick_foot_accel_max_mps2\": ");
        push_json_f64(&mut out, r.subtick_foot_accel_max_mps2, 2);
        out.push_str(", \"gate_violations\": [");
        for (vi, gv) in r.gate_violations.iter().enumerate() {
            if vi > 0 {
                out.push_str(", ");
            }
            push_json_str(&mut out, gv);
        }
        out.push_str("], \"state_hash\": ");
        push_json_str(&mut out, &r.state_hash);
        out.push_str(", \"replay_status\": ");
        push_json_str(&mut out, r.replay_status);
        let _ = write!(
            out,
            ", \"replay_compared_steps\": {}, \"replay_passed\": {}, \"matter_balanced\": {}, \"snapshots\": [",
            r.replay_compared_steps, r.replay_passed, r.matter_balanced
        );
        for (si, s) in r.snapshots.iter().enumerate() {
            if si > 0 {
                out.push_str(", ");
            }
            push_json_str(&mut out, s);
        }
        out.push_str("]}");
        if ri + 1 < runs.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]\n}");
    out
}

fn render_batch_json(
    args: &CliArgs,
    points: &[(BatchPointSpec, Vec<RunSummary>, u64)],
    wall_ms: f64,
) -> String {
    let mut out = String::with_capacity(points.len() * 4096 + 256);
    out.push_str("{\n  \"schema_version\": 1,\n  \"wall_ms\": ");
    push_json_f64(&mut out, wall_ms, 2);
    out.push_str(",\n  \"points\": [\n");
    for (pi, (spec, runs, pt_wall_ms)) in points.iter().enumerate() {
        out.push_str("    {\"id\": ");
        push_json_str(&mut out, &spec.id);
        out.push_str(", \"label\": ");
        push_json_str(&mut out, &spec.label);
        out.push_str(", \"summary\": ");
        let summary_json = render_summary_json(args, &spec.overrides, runs, *pt_wall_ms);
        out.push_str(&summary_json);
        out.push('}');
        if pi + 1 < points.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]\n}\n");
    out
}

fn render_trace_json(cases: &[CaseTrace]) -> String {
    let world_mm = f64::from(voxel::unit::WORLD_MM);
    let mut out = String::with_capacity(cases.len() * 64_000 + 256);
    let _ = write!(
        out,
        "{{\"schema_version\":1,\"tick_rate\":{},\"world_mm\":{},\"cases\":[",
        sim_core::TICKS_PER_SECOND,
        voxel::unit::WORLD_MM
    );
    for (ci, c) in cases.iter().enumerate() {
        if ci > 0 {
            out.push(',');
        }
        out.push_str("{\"key\":");
        push_json_str(&mut out, &c.key);
        out.push_str(",\"surface\":");
        push_json_str(&mut out, c.surface);
        out.push_str(",\"walker\":");
        push_json_str(&mut out, &c.walker);
        let _ = write!(out, ",\"leg_count\":{},\"legs_meta\":[", c.leg_count);
        for (li, lm) in c.legs_meta.iter().enumerate() {
            if li > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"leg\":{},\"l1_mm\":", lm.leg);
            push_json_f64(&mut out, lm.l1_mm, 1);
            out.push_str(",\"l2_mm\":");
            push_json_f64(&mut out, lm.l2_mm, 1);
            out.push_str(",\"hip_local_mm\":");
            push_json_arr3(&mut out, lm.hip_local_mm, 1);
            out.push('}');
        }
        out.push_str("],\"goal_mm\":[");
        push_json_f64(&mut out, c.goal_mm[0], 1);
        out.push(',');
        push_json_f64(&mut out, c.goal_mm[1], 1);
        out.push_str("],\"frames\":[");
        for (fi, fr) in c.frames.iter().enumerate() {
            if fi > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"tick\":{},\"twitch_flag\":{},\"root_mm\":",
                fr.tick, fr.twitch_flag
            );
            push_json_arr3(&mut out, fr.root_mm, 1);
            out.push_str(",\"hull_y_mm\":");
            push_json_f64(&mut out, fr.hull_y_mm, 1);
            out.push_str(",\"ground_y_mm\":");
            push_json_f64(&mut out, fr.ground_y_mm, 1);
            if let Some(terrain) = &fr.terrain {
                let [x, z] = terrain.origin_mm;
                let _ = write!(
                    out,
                    ",\"terrain\":{{\"origin_mm\":[{x},{z}],\"step_mm\":{},\"size\":{},\"floor_mm\":[",
                    terrain.step_mm, terrain.size
                );
                for (index, floor) in terrain.floor_mm.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{floor}");
                }
                out.push_str("]}");
            }
            out.push_str(",\"head_rad\":");
            push_json_f64(&mut out, fr.head_rad, 5);
            out.push_str(",\"up\":");
            push_json_arr3(&mut out, fr.up, 4);
            out.push_str(",\"tilt_deg\":");
            push_json_f64(&mut out, fr.tilt_deg, 2);
            out.push_str(",\"speed_pct\":");
            push_json_f64(&mut out, fr.speed_pct, 1);
            out.push_str(",\"com_margin_mm\":");
            push_json_f64(&mut out, fr.com_margin_mm, 1);
            out.push_str(",\"xcom_margin_mm\":");
            push_json_f64(&mut out, fr.xcom_margin_mm, 1);
            out.push_str(",\"support_poly_xz_mm\":[");
            for (pi, p) in fr.support_poly_xz_mm.iter().enumerate() {
                if pi > 0 {
                    out.push(',');
                }
                out.push('[');
                push_json_f64(&mut out, p[0], 1);
                out.push(',');
                push_json_f64(&mut out, p[1], 1);
                out.push(']');
            }
            let _ = write!(
                out,
                "],\"cpu_us\":{{\"total\":{},\"route\":{},\"motor\":{},\"feet\":{},\"world\":{}}},\"events\":[",
                fr.cpu_us[0], fr.cpu_us[1], fr.cpu_us[2], fr.cpu_us[3], fr.cpu_us[4]
            );
            for (ei, (leg, reason)) in fr.events.iter().enumerate() {
                if ei > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{{\"leg\":{leg},\"reason\":");
                push_json_str(&mut out, reason);
                out.push('}');
            }
            out.push_str("],\"legs\":[");
            for (li, lg) in fr.legs.iter().enumerate() {
                if li > 0 {
                    out.push(',');
                }
                let _ = write!(
                    out,
                    "{{\"leg\":{},\"planted\":{},\"ready\":{},\"severed\":{},\"swing_progress\":",
                    lg.leg, lg.planted, lg.ready, lg.severed
                );
                push_json_f64(&mut out, lg.swing_progress, 3);
                out.push_str(",\"ext_pct\":");
                push_json_f64(&mut out, lg.ext_pct, 2);
                out.push_str(",\"knee_deg\":");
                push_json_f64(&mut out, lg.knee_deg, 2);
                out.push_str(",\"signed_knee_deg\":");
                push_json_f64(&mut out, lg.signed_knee_deg, 2);
                out.push_str(",\"shin_stretch_mm\":");
                push_json_f64(&mut out, lg.shin_stretch_mm, 2);
                out.push_str(",\"contact_err_mm\":");
                push_json_f64(&mut out, lg.contact_err_mm, 2);
                out.push_str(",\"foot_floor_mm\":");
                push_json_f64(&mut out, lg.foot_floor_mm, 1);
                out.push_str(",\"foot_gap_mm\":");
                push_json_f64(&mut out, lg.foot_gap_mm, 1);
                out.push_str(",\"hip_mm\":");
                push_json_arr3(&mut out, lg.hip_mm, 1);
                out.push_str(",\"knee_mm\":");
                push_json_arr3(&mut out, lg.knee_mm, 1);
                out.push_str(",\"ankle_mm\":");
                push_json_arr3(&mut out, lg.ankle_mm, 1);
                out.push_str(",\"sole_up\":");
                push_json_arr3(&mut out, lg.sole_up, 4);
                if let Some(arc) = lg.swing_arc {
                    out.push_str(",\"swing_from_mm\":");
                    push_json_arr3(
                        &mut out,
                        [
                            arc.from_pos[0] * world_mm,
                            arc.from_pos[1] * world_mm,
                            arc.from_pos[2] * world_mm,
                        ],
                        1,
                    );
                    out.push_str(",\"swing_goal_mm\":");
                    push_json_arr3(
                        &mut out,
                        [
                            arc.goal_pos[0] * world_mm,
                            arc.goal_pos[1] * world_mm,
                            arc.goal_pos[2] * world_mm,
                        ],
                        1,
                    );
                    out.push_str(",\"swing_clearance_mm\":");
                    push_json_f64(&mut out, arc.clearance * world_mm, 1);
                    let _ = write!(out, ",\"swing_mode\":{}", u8::from(arc.moving_recovery));
                }
                out.push('}');
            }
            out.push_str("]}");
        }
        out.push_str("]}");
    }
    out.push_str("]}\n");
    out
}

fn print_stdout_table(
    runs: &[RunSummary],
    scenario: ScenarioKind,
    wall_ms: u64,
    jobs: usize,
    replay_check: bool,
) {
    let reached = runs.iter().filter(|r| r.reached).count();
    let total_stalls: u32 = runs.iter().map(|r| r.stall_ticks).sum();
    let total_rec: u32 = runs.iter().map(|r| r.recovery_escapes).sum();
    let total_viol: usize = runs.iter().map(|r| r.gate_violations.len()).sum();
    let max_us: u64 = runs.iter().map(|r| r.max_tick_us).max().unwrap_or(0);
    println!(
        "walking_lab: scenario={} cases={} reached={}/{} stalls={} rec_esc={} gate_viol={} peak_tick_us={} jobs={} wall={}ms{}",
        scenario.slug(),
        runs.len(),
        reached,
        runs.len(),
        total_stalls,
        total_rec,
        total_viol,
        max_us,
        jobs,
        wall_ms,
        if replay_check {
            if !runs.is_empty() && runs.iter().all(|r| r.replay_passed) {
                " replay=PASS"
            } else if !runs.is_empty() && runs.iter().all(|r| r.replay_status == "round_trip_only") {
                " replay=ROUND_TRIP_ONLY"
            } else {
                " replay=FAIL"
            }
        } else {
            ""
        }
    );
    println!(
        "{:<19} | {:<12} | {:<5} | {:>6} | {:>5} | {:>5} | {:>5} | {:>5} | {:>5} | {:>7} | {:>5} | {:<18}",
        "Surface",
        "Walker",
        "Reach",
        "ArrivT",
        "Stall",
        "Telep",
        "SwRev",
        "ShStn",
        "MinSw",
        "SwKnDps",
        "GViol",
        "Hash"
    );
    println!("{}", "-".repeat(134));
    for r in runs {
        let arr = r
            .arrival_tick
            .map_or_else(|| format!(">{}", r.ticks_simulated), |t| format!("{t:>6}"));
        println!(
            "{:<19} | {:<12} | {:<5} | {:>6} | {:>5} | {:>5} | {:>5} | {:>5} | {:>5} | {:>7.1} | {:>5} | {:<18}",
            r.surface.name(),
            r.walker_label,
            if r.reached { "yes" } else { "NO" },
            arr,
            r.stall_ticks,
            r.teleport_events,
            r.swing_reversals,
            r.short_stances,
            r.min_swing_ticks,
            r.subtick_knee_rate_max_dps,
            r.gate_violations.len(),
            r.state_hash
        );
    }
}

fn write_parent_and_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
    }
    std::fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

fn print_usage() {
    println!(
        "Usage: walking_lab [OPTIONS]
  --list                        Print supported walkers, surfaces, presets, scenarios, and RON targets
  --walkers <csv>               Walkers (default: all; strider,spider,walker04,commander)
  --surfaces <csv>              Surfaces (overrides --preset; e.g. metronome,split-stair,side-slope,canyon)
  --preset <name>               Surface preset: quick | hard | all | torture (default: quick)
  --scenario <name>             Scenario: solo | squad | crossing | retarget | metronome | pivot |
                                strafe-aim | slalom | stop-reverse-spam | shove-midswing | bridge-2v2
  --ticks <u32>                 Explicit tick ceiling per run
  --jobs <1..4>                 Concurrent case workers (default: 4; 1 under --profile-cpu)
  --profile-cpu                 Record per-stage CPU microseconds via step_observed_detail
  --replay-check                Snapshot + restore at tick 45 (2 workers) and verify bit-exact hash
  --walking-terrain <path.ron>  Runtime override for data/walking-terrain.ron
  --walking-ml <path.ron>       Runtime override for data/walking-ml.ron
  --locomotion-mode <mode>      Controller mode: classical | hybrid | ml
  --navigation <path.ron>       Runtime override for data/range-navigation.ron
  --sim <path.ron>              Runtime override for data/sim.ron (walking chassis & gait)
  --spider <path.ron>           Runtime override for data/spider.ron
  --walker-rig <path.ron>       Runtime override for data/walker-rig.ron
  --walking-gate <path.ron>     Runtime override for data/walking-gate.ron
  --batch <batch.json>          Evaluate multiple override points in one worker-pooled invocation
  --batch-out <results.json>    Output path for --batch results JSON
  --sever-legs <csv>            Sever leg indices at --fault-tick
  --shove <vx,vz>               Add horizontal shove impulse at --fault-tick
  --fault-tick <u32>            Tick for fault injection (default: 90)
  --json-out <path>             Write structured summary JSON
  --trace-out <path>            Write biomechanical per-tick trace JSON
  --trace-terrain               Include sampled ground around each pose in the trace
  --snapshot-dir <dir>          Write bounded 4-slot start/mid/peak_tilt/end .bin range snapshots
  --quiet                       Suppress console summary table"
    );
}

fn parse_args() -> Result<CliArgs, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut list = false;
    let mut walkers_spec = "all".to_string();
    let mut walkers_explicit = false;
    let mut surfaces_spec: Option<String> = None;
    let mut preset_spec = "quick".to_string();
    let mut preset_explicit = false;
    let mut scenario = ScenarioKind::Solo;
    let mut ticks_override: Option<u32> = None;
    let mut jobs: usize = 4;
    let mut profile_cpu = false;
    let mut replay_check = false;
    let mut overrides = OverridePaths::default();
    let mut batch_in: Option<PathBuf> = None;
    let mut batch_out: Option<PathBuf> = None;
    let mut sever_legs: Vec<usize> = Vec::new();
    let mut shove_xz: Option<[f64; 2]> = None;
    let mut fault_tick: u32 = 90;
    let mut json_out: Option<PathBuf> = None;
    let mut trace_out: Option<PathBuf> = None;
    let mut trace_terrain = std::env::var_os("RTS_WALK_TRACE_TERRAIN").is_some();
    let mut snapshot_dir: Option<PathBuf> = None;
    let mut quiet = false;

    let mut i = 0usize;
    while i < raw.len() {
        let flag = raw[i].as_str();
        let mut next_val = |name: &str| -> Result<String, String> {
            i += 1;
            raw.get(i)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            "--list" => list = true,
            "--walkers" => {
                walkers_spec = next_val("--walkers")?;
                walkers_explicit = true;
            }
            "--surfaces" => surfaces_spec = Some(next_val("--surfaces")?),
            "--preset" => {
                preset_spec = next_val("--preset")?;
                preset_explicit = true;
            }
            "--scenario" => {
                let v = next_val("--scenario")?;
                scenario = ScenarioKind::from_token(&v).ok_or_else(|| {
                    format!(
                        "unknown --scenario: {v} (expected solo, squad, crossing, retarget, metronome, pivot, strafe-aim, slalom, stop-reverse-spam, shove-midswing, or bridge-2v2)"
                    )
                })?;
            }
            "--ticks" => {
                let v = next_val("--ticks")?;
                ticks_override = Some(
                    v.parse::<u32>()
                        .map_err(|_| format!("invalid --ticks value: {v}"))?,
                );
            }
            "--jobs" => {
                let v = next_val("--jobs")?;
                let parsed = v
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --jobs value: {v}"))?;
                jobs = parsed.clamp(1, 4);
            }
            "--profile-cpu" => profile_cpu = true,
            "--replay-check" => replay_check = true,
            "--walking-terrain" => overrides.walking_terrain = Some(next_val("--walking-terrain")?),
            "--walking-ml" => overrides.walking_ml = Some(next_val("--walking-ml")?),
            "--locomotion-mode" => {
                let v = next_val("--locomotion-mode")?;
                overrides.locomotion_mode =
                    Some(modding::walking_ml::LocomotionMode::from_token(&v).ok_or_else(|| {
                        format!("unknown --locomotion-mode: {v} (expected classical, hybrid, or ml)")
                    })?);
            }
            "--navigation" => overrides.navigation = Some(next_val("--navigation")?),
            "--sim" => overrides.sim = Some(next_val("--sim")?),
            "--spider" => overrides.spider = Some(next_val("--spider")?),
            "--walker-rig" => overrides.walker_rig = Some(next_val("--walker-rig")?),
            "--walking-gate" => overrides.walking_gate = Some(next_val("--walking-gate")?),
            "--batch" => batch_in = Some(PathBuf::from(next_val("--batch")?)),
            "--batch-out" => batch_out = Some(PathBuf::from(next_val("--batch-out")?)),
            "--sever-legs" => {
                let v = next_val("--sever-legs")?;
                sever_legs.clear();
                for tok in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let idx = tok
                        .parse::<usize>()
                        .map_err(|_| format!("invalid leg index in --sever-legs: {tok}"))?;
                    if !sever_legs.contains(&idx) {
                        sever_legs.push(idx);
                    }
                }
            }
            "--shove" => {
                let v = next_val("--shove")?;
                let parts: Vec<&str> = v.split(',').map(str::trim).collect();
                if parts.len() != 2 {
                    return Err(format!("--shove expects <vx,vz>, got: {v}"));
                }
                let vx = parts[0]
                    .parse::<f64>()
                    .map_err(|_| format!("invalid vx in --shove: {}", parts[0]))?;
                let vz = parts[1]
                    .parse::<f64>()
                    .map_err(|_| format!("invalid vz in --shove: {}", parts[1]))?;
                shove_xz = Some([vx, vz]);
            }
            "--fault-tick" => {
                let v = next_val("--fault-tick")?;
                fault_tick = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --fault-tick: {v}"))?;
            }
            "--json-out" => json_out = Some(PathBuf::from(next_val("--json-out")?)),
            "--trace-out" => trace_out = Some(PathBuf::from(next_val("--trace-out")?)),
            "--trace-terrain" => trace_terrain = true,
            "--snapshot-dir" => snapshot_dir = Some(PathBuf::from(next_val("--snapshot-dir")?)),
            "--quiet" => quiet = true,
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }

    if list {
        return Ok(CliArgs {
            list: true,
            walkers: Vec::new(),
            walkers_explicit: false,
            surfaces: Vec::new(),
            scenario: ScenarioKind::Solo,
            ticks_override: None,
            jobs: 1,
            profile_cpu: false,
            replay_check: false,
            overrides: OverridePaths::default(),
            batch_in: None,
            batch_out: None,
            sever_legs: Vec::new(),
            shove_xz: None,
            fault_tick: 90,
            json_out: None,
            trace_out: None,
            trace_terrain: false,
            snapshot_dir: None,
            quiet: false,
        });
    }

    if batch_in.is_some() && batch_out.is_none() {
        return Err("--batch requires --batch-out <path>".to_string());
    }

    if profile_cpu {
        jobs = 1;
    }

    let mut walkers: Vec<RangeUnitKind> = Vec::new();
    for tok in walkers_spec
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if tok.eq_ignore_ascii_case("all") {
            for &w in &WALKERS {
                if !walkers.contains(&w) {
                    walkers.push(w);
                }
            }
        } else {
            let w = parse_walker_token(tok)
                .ok_or_else(|| format!("unknown walker token: {tok}"))?;
            if !walkers.contains(&w) {
                walkers.push(w);
            }
        }
    }
    if walkers.is_empty() {
        return Err("no walkers selected".to_string());
    }

    let mut surfaces: Vec<EngineSurface> = Vec::new();
    if let Some(spec) = surfaces_spec {
        for tok in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if tok.eq_ignore_ascii_case("all") {
                for &s in &EngineSurface::STOCK_12 {
                    if !surfaces.contains(&s) {
                        surfaces.push(s);
                    }
                }
            } else if tok.eq_ignore_ascii_case("torture") {
                for &s in &EngineSurface::TORTURE_PRESET {
                    if !surfaces.contains(&s) {
                        surfaces.push(s);
                    }
                }
            } else {
                let s = EngineSurface::from_token(tok)
                    .ok_or_else(|| format!("unknown surface token: {tok}"))?;
                if !surfaces.contains(&s) {
                    surfaces.push(s);
                }
            }
        }
    } else if scenario == ScenarioKind::Metronome {
        surfaces.push(EngineSurface::MetronomeFlat);
    } else if !preset_explicit {
        match scenario {
            ScenarioKind::Pivot => surfaces.push(EngineSurface::SoilGrass),
            ScenarioKind::StrafeAim => {
                surfaces.extend_from_slice(&[
                    EngineSurface::SoilGrass,
                    EngineSurface::DebrisRubbleHeaps,
                ]);
            }
            ScenarioKind::Slalom => {
                surfaces.extend_from_slice(&[
                    EngineSurface::RockyBoulders,
                    EngineSurface::CratersDynamic,
                    EngineSurface::TerracedHills,
                ]);
            }
            ScenarioKind::StopReverseSpam => {
                surfaces.extend_from_slice(&[
                    EngineSurface::SoilGrass,
                    EngineSurface::RockyBoulders,
                    EngineSurface::CratersDynamic,
                ]);
            }
            ScenarioKind::Bridge2v2 => {
                surfaces.extend_from_slice(&[
                    EngineSurface::SCanyonCauseway,
                    EngineSurface::SoilGrass,
                ]);
            }
            _ => surfaces.extend_from_slice(&EngineSurface::QUICK_PRESET),
        }
    } else {
        let preset_slice: &[EngineSurface] =
            match preset_spec.trim().to_ascii_lowercase().as_str() {
                "quick" => &EngineSurface::QUICK_PRESET,
                "hard" => &EngineSurface::HARD_PRESET,
                "all" => &EngineSurface::STOCK_12,
                "torture" => &EngineSurface::TORTURE_PRESET,
                other => {
                    return Err(format!(
                        "unknown --preset: {other} (expected quick, hard, all, or torture)"
                    ))
                }
            };
        surfaces.extend_from_slice(preset_slice);
    }
    if surfaces.is_empty() {
        return Err("no surfaces selected".to_string());
    }

    Ok(CliArgs {
        list: false,
        walkers,
        walkers_explicit,
        surfaces,
        scenario,
        ticks_override,
        jobs,
        profile_cpu,
        replay_check,
        overrides,
        batch_in,
        batch_out,
        sever_legs,
        shove_xz,
        fault_tick,
        json_out,
        trace_out,
        trace_terrain,
        snapshot_dir,
        quiet,
    })
}

fn run_batch_mode(args: &CliArgs, batch_path: &Path, batch_out_path: &Path) -> Result<(), String> {
    let t_wall = Instant::now();
    let specs = parse_batch_file(batch_path, &args.overrides)?;
    let mut cache = OverrideCache::default();
    let mut loaded_per_point: Vec<LoadedOverrides> = Vec::with_capacity(specs.len());
    for pt in &specs {
        loaded_per_point.push(cache.load(&pt.overrides)?);
    }

    let tasks_per_point = build_tasks(args);
    let mut flat_jobs: Vec<(usize, usize)> =
        Vec::with_capacity(specs.len() * tasks_per_point.len());
    for pi in 0..specs.len() {
        for ti in 0..tasks_per_point.len() {
            flat_jobs.push((pi, ti));
        }
    }

    let mut batch_args = args.clone();
    batch_args.trace_out = None;
    batch_args.snapshot_dir = None;

    let flat_results: Vec<(Vec<RunSummary>, u64)> = if args.jobs <= 1 || flat_jobs.len() <= 1 {
        flat_jobs
            .iter()
            .map(|&(pi, ti)| {
                let t0 = Instant::now();
                let (runs, _) =
                    run_arena_task(tasks_per_point[ti], &batch_args, &loaded_per_point[pi]);
                (runs, t0.elapsed().as_millis() as u64)
            })
            .collect()
    } else {
        let worker_count = args.jobs.min(flat_jobs.len());
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<(Vec<RunSummary>, u64)>>> =
            (0..flat_jobs.len()).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|s| {
            for _ in 0..worker_count {
                s.spawn(|| loop {
                    let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= flat_jobs.len() {
                        break;
                    }
                    let (pi, ti) = flat_jobs[idx];
                    let t0 = Instant::now();
                    let (runs, _) =
                        run_arena_task(tasks_per_point[ti], &batch_args, &loaded_per_point[pi]);
                    *slots[idx].lock().expect("batch slot lock") =
                        Some((runs, t0.elapsed().as_millis() as u64));
                });
            }
        });
        slots
            .into_iter()
            .map(|m| m.into_inner().expect("slot inner").expect("batch task"))
            .collect()
    };

    let n_tasks = tasks_per_point.len();
    let mut assembled: Vec<(BatchPointSpec, Vec<RunSummary>, u64)> =
        Vec::with_capacity(specs.len());
    for (pi, spec) in specs.into_iter().enumerate() {
        let mut pt_runs = Vec::new();
        let mut pt_wall_ms = 0u64;
        for ti in 0..n_tasks {
            let (ref r_part, task_ms) = flat_results[pi * n_tasks + ti];
            pt_runs.extend_from_slice(r_part);
            pt_wall_ms = pt_wall_ms.max(task_ms);
        }
        assembled.push((spec, pt_runs, pt_wall_ms));
    }

    let wall_ms_f64 = t_wall.elapsed().as_secs_f64() * 1000.0;
    if !args.quiet {
        println!(
            "walking_lab batch: points={} tasks={} jobs={} wall={:.1}ms",
            assembled.len(),
            flat_jobs.len(),
            args.jobs,
            wall_ms_f64
        );
    }
    let json_text = render_batch_json(args, &assembled, wall_ms_f64);
    write_parent_and_file(batch_out_path, &json_text)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(err) => {
            eprintln!("walking_lab error: {err}");
            std::process::exit(1);
        }
    };

    if args.list {
        println!("{}", render_list_json());
        return;
    }

    if let (Some(batch_in), Some(batch_out)) = (&args.batch_in, &args.batch_out) {
        if let Err(err) = run_batch_mode(&args, batch_in, batch_out) {
            eprintln!("walking_lab batch error: {err}");
            std::process::exit(1);
        }
        return;
    }

    let mut cache = OverrideCache::default();
    let overrides = match cache.load(&args.overrides) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("walking_lab override error: {err}");
            std::process::exit(1);
        }
    };

    let tasks = build_tasks(&args);
    let t_wall = Instant::now();
    let results: Vec<(Vec<RunSummary>, Vec<CaseTrace>)> = if args.jobs <= 1 || tasks.len() <= 1 {
        tasks
            .iter()
            .map(|&task| run_arena_task(task, &args, &overrides))
            .collect()
    } else {
        let worker_count = args.jobs.min(tasks.len());
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<(Vec<RunSummary>, Vec<CaseTrace>)>>> =
            (0..tasks.len()).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|s| {
            for _ in 0..worker_count {
                s.spawn(|| loop {
                    let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= tasks.len() {
                        break;
                    }
                    let res = run_arena_task(tasks[idx], &args, &overrides);
                    *slots[idx].lock().expect("slot lock") = Some(res);
                });
            }
        });
        slots
            .into_iter()
            .map(|m| m.into_inner().expect("slot inner").expect("case result"))
            .collect()
    };
    let wall_ms = t_wall.elapsed().as_millis() as u64;

    let mut runs: Vec<RunSummary> = Vec::new();
    let mut traces: Vec<CaseTrace> = Vec::new();
    for (r_part, t_part) in results {
        runs.extend(r_part);
        traces.extend(t_part);
    }

    if !args.quiet {
        print_stdout_table(&runs, args.scenario, wall_ms, args.jobs, args.replay_check);
    }

    if let Some(json_path) = &args.json_out {
        let mut text = render_summary_json(&args, &args.overrides, &runs, wall_ms);
        text.push('\n');
        if let Err(err) = write_parent_and_file(json_path, &text) {
            eprintln!("walking_lab json write error: {err}");
            std::process::exit(1);
        }
    }

    if let Some(trace_path) = &args.trace_out {
        let text = render_trace_json(&traces);
        if let Err(err) = write_parent_and_file(trace_path, &text) {
            eprintln!("walking_lab trace write error: {err}");
            std::process::exit(1);
        }
    }
}
