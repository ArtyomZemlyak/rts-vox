//! Interactive locomotion proving ground: live ML/algorithm controls, time dilation,
//! anti-hesitation stopwatch, ML decision feed, and 3D skeleton/support/sensor X-ray.
use super::*;
use fx::Fx;
use modding::range::RangeUnitKind;
use modding::walking_ml::LocomotionMode;
use sim_core::blast::RangeUnit;
use sim_core::gait::{AnchorEvent, AnchorReason, AnchorTrace, FootholdComparison, FootholdTrace, Readiness};
use std::collections::VecDeque;
use std::sync::Arc;

pub const TAB_LOCOMOTION: u8 = 32;
pub const CATEGORY_TRAVERSAL: u8 = 9;

pub const TIME_SCALES: [(u16, &str); 7] = [
    (50, "0.05×"),
    (100, "0.1×"),
    (250, "0.25×"),
    (500, "0.5×"),
    (1000, "1×"),
    (2000, "2×"),
    (4000, "4×"),
];

pub const CHASSIS_ROSTER: [(RangeUnitKind, &str); 10] = [
    (RangeUnitKind::Commander, "Командир"),
    (RangeUnitKind::Walker04, "Тяжёлый шагоход"),
    (RangeUnitKind::Strider, "Шагоход"),
    (RangeUnitKind::Spider, "Паук"),
    (RangeUnitKind::Tank, "Танк"),
    (RangeUnitKind::Artillery, "Артиллерия"),
    (RangeUnitKind::ArtilleryT2, "Картечная арт."),
    (RangeUnitKind::Crawler, "Краулер"),
    (RangeUnitKind::EidolonTank, "Скат"),
    (RangeUnitKind::LightningTank, "Электротанк"),
];

const MAX_LOG_ENTRIES: usize = 16;

#[derive(Clone, Debug)]
pub struct DecisionEntry {
    pub tick: u32,
    pub tag: &'static str,
    pub text: String,
}

#[derive(Clone, Debug)]
struct UnitRunTracker {
    kind: RangeUnitKind,
    goal: Option<[i32; 2]>,
    cruise_u_s: f64,
    prev_xz: [f64; 2],
    prev_y: f64,
    prev_head: i32,
    prev_had_path: bool,
    prev_recovering: bool,
    prev_leg_pos: Vec<Option<[f64; 3]>>,
    prev_leg_planted: Vec<bool>,
    prev_swing_vel_xz: Vec<Option<[f64; 2]>>,
    prev_shin_xz: Vec<[f64; 2]>,
    stance_ticks: Vec<u32>,
    started_moving: Option<u32>,
    arrived_tick: Option<u32>,
    distance_u: f64,
    stall_ticks: u32,
    stall_window: u32,
    stall_collision: u32,
    stall_terrain: u32,
    stall_pivot: u32,
    stall_route: u32,
    window_rejections: u32,
    escape_entries: u32,
    escape_ticks: u32,
    replans: u32,
    swing_reversals: u32,
    teleports: u32,
    short_stances: u32,
    shin_flips: u32,
    hull_contacts: u32,
    min_xcom_margin_mm: f64,
    max_tilt_deg: f64,
    max_pelvis_dy_u: f64,
}

#[derive(Clone, Debug)]
pub struct BaselineSnap {
    pub label: String,
    pub experiment: String,
    pub unit_name: String,
    pub elapsed_ticks: u32,
    pub arrived_tick: Option<u32>,
    pub distance_m: f64,
    pub stall_ticks: u32,
    pub window_rejections: u32,
    pub escape_entries: u32,
    pub swing_reversals: u32,
    pub teleports: u32,
    pub min_xcom_mm: f64,
    pub mean_step_us: f64,
}

pub struct State {
    pub time_scale_milli: u16,
    pub mode: LocomotionMode,
    pub head_nav: bool,
    pub head_motor: bool,
    pub head_foothold: bool,
    pub head_limp: bool,
    pub nav_weight_milli: i32,
    pub nav_speed_min_pct: i32,
    pub nav_steer_max_deg: i32,
    pub motor_weight_milli: i32,
    pub quad_motor_weight_milli: i32,
    pub octo_motor_weight_milli: i32,
    pub foothold_weight_milli: i32,
    pub step_scale_pct: i32,
    pub sole_ready_delta: i32,
    pub min_support_delta: i32,
    pub xray_skeleton: bool,
    pub xray_support: bool,
    pub xray_sensors: bool,
    pub xray_bounds_path: bool,
    pub focus_actor: Option<usize>,
    pub follow_camera: bool,
    stock_ml: modding::walking_ml::Tuning,
    stock_terrain: modding::walking_terrain::Tuning,
    trackers: Vec<UnitRunTracker>,
    run_start_tick: Option<u32>,
    last_observed_tick: Option<u32>,
    sum_step_us: u128,
    max_step_us: u128,
    step_samples: u32,
    log: VecDeque<DecisionEntry>,
    pub baseline: Option<BaselineSnap>,
}

impl Default for State {
    fn default() -> Self {
        let stock_ml = sim_core::blast::motion::stock_walking_ml().clone();
        let stock_terrain = modding::walking_terrain::Tuning::from_ron(include_str!(
            "../../../../../../data/walking-terrain.ron"
        ))
        .expect("stock walking-terrain.ron");
        Self {
            time_scale_milli: 1000,
            mode: stock_ml.mode,
            head_nav: true,
            head_motor: true,
            head_foothold: true,
            head_limp: true,
            nav_weight_milli: stock_ml.nav_weight_milli,
            nav_speed_min_pct: stock_ml.nav_speed_min_pct,
            nav_steer_max_deg: stock_ml.nav_steer_max_deg,
            motor_weight_milli: stock_ml.motor_weight_milli,
            quad_motor_weight_milli: stock_ml.quad_motor_weight_milli,
            octo_motor_weight_milli: stock_ml.octo_motor_weight_milli,
            foothold_weight_milli: stock_ml.foothold_weight_milli,
            step_scale_pct: 100,
            sole_ready_delta: 0,
            min_support_delta: 0,
            xray_skeleton: false,
            xray_support: false,
            xray_sensors: false,
            xray_bounds_path: false,
            focus_actor: None,
            follow_camera: false,
            stock_ml,
            stock_terrain,
            trackers: Vec::new(),
            run_start_tick: None,
            last_observed_tick: None,
            sum_step_us: 0,
            max_step_us: 0,
            step_samples: 0,
            log: VecDeque::new(),
            baseline: None,
        }
    }
}

fn fx_f64(v: fx::Fx) -> f64 {
    v.to_f64_lossy()
}

fn fx_f32(v: fx::Fx) -> f32 {
    v.raw() as f32 / fx::ONE_RAW as f32
}

fn v3_vec3(v: sim_core::damage::V3) -> Vec3 {
    Vec3::new(fx_f32(v.x), fx_f32(v.y), fx_f32(v.z))
}

fn v3_f64(v: sim_core::damage::V3) -> [f64; 3] {
    [fx_f64(v.x), fx_f64(v.y), fx_f64(v.z)]
}

fn angle_deg(a: i32) -> f64 {
    (a as f64) * 360.0 / (fx::angle::FULL as f64)
}

pub fn unit_short_name(kind: RangeUnitKind) -> &'static str {
    for &(k, name) in &CHASSIS_ROSTER {
        if k == kind {
            return name;
        }
    }
    unit_names::names(kind).full
}

pub fn is_traversal_experiment(id: &str) -> bool {
    id == "traversal" || id.starts_with("walk-")
}

impl State {
    pub fn time_scale(&self) -> f32 {
        (self.time_scale_milli as f32 / 1000.0).clamp(0.05, 4.0)
    }

    pub fn time_scale_label(&self) -> &'static str {
        TIME_SCALES
            .iter()
            .find(|(m, _)| *m == self.time_scale_milli)
            .map_or("1×", |(_, s)| *s)
    }

    pub fn any_xray(&self) -> bool {
        self.xray_skeleton || self.xray_support || self.xray_sensors || self.xray_bounds_path
    }

    pub fn enable_full_xray(&mut self, on: bool) {
        self.xray_skeleton = on;
        self.xray_support = on;
        self.xray_sensors = on;
        self.xray_bounds_path = on;
    }

    pub fn reset_tuning_to_stock(&mut self) {
        let s = &self.stock_ml;
        self.mode = s.mode;
        self.head_nav = true;
        self.head_motor = true;
        self.head_foothold = true;
        self.head_limp = true;
        self.nav_weight_milli = s.nav_weight_milli;
        self.nav_speed_min_pct = s.nav_speed_min_pct;
        self.nav_steer_max_deg = s.nav_steer_max_deg;
        self.motor_weight_milli = s.motor_weight_milli;
        self.quad_motor_weight_milli = s.quad_motor_weight_milli;
        self.octo_motor_weight_milli = s.octo_motor_weight_milli;
        self.foothold_weight_milli = s.foothold_weight_milli;
        self.step_scale_pct = 100;
        self.sole_ready_delta = 0;
        self.min_support_delta = 0;
    }

    pub fn build_ml_tuning(&self) -> modding::walking_ml::Tuning {
        let mut ml = self.stock_ml.clone();
        ml.enabled = self.mode != LocomotionMode::Classical;
        ml.mode = self.mode;
        ml.nav_weight_milli = if self.head_nav {
            self.nav_weight_milli.clamp(0, 2000)
        } else {
            0
        };
        ml.nav_speed_min_pct = self.nav_speed_min_pct.clamp(10, 100);
        ml.nav_steer_max_deg = self.nav_steer_max_deg.clamp(0, 45);
        if self.head_motor {
            ml.motor_weight_milli = self.motor_weight_milli.clamp(0, 2000);
            ml.quad_motor_weight_milli = self.quad_motor_weight_milli.clamp(0, 2000);
            ml.octo_motor_weight_milli = self.octo_motor_weight_milli.clamp(0, 2000);
        } else {
            ml.motor_weight_milli = 0;
            ml.quad_motor_weight_milli = 0;
            ml.octo_motor_weight_milli = 0;
        }
        ml.foothold_weight_milli = if self.head_foothold {
            self.foothold_weight_milli.clamp(0, 2000)
        } else {
            0
        };
        if !self.head_limp {
            ml.limp_sway_max_pct = 0;
            ml.limp_speed_min_pct = 100;
            ml.limp_stance_bias_max_pct = 0;
            ml.limp_lift_max_pct = 100;
            ml.limp_deadline_bias_max_milli = 0;
            ml.limp_hull_w2.fill(0);
            ml.limp_hull_b2.fill(0);
            ml.limp_leg_w2.fill(0);
            ml.limp_leg_b2.fill(0);
        }
        ml
    }

    pub fn build_terrain_tuning(&self) -> Option<Arc<modding::walking_terrain::Tuning>> {
        if self.step_scale_pct == 100
            && self.sole_ready_delta == 0
            && self.min_support_delta == 0
        {
            return None;
        }
        let mut t = self.stock_terrain;
        let adjust = |c: &mut modding::walking_terrain::Capability| {
            c.step_pct = (c.step_pct * self.step_scale_pct / 100).clamp(25, 300);
            c.max_step_cm = (c.max_step_cm * self.step_scale_pct / 100).clamp(10, 400);
            c.sole_ready_pct = (c.sole_ready_pct + self.sole_ready_delta).clamp(5, 95);
            c.min_support_pct = (c.min_support_pct + self.min_support_delta).clamp(0, 85);
        };
        adjust(&mut t.biped);
        adjust(&mut t.multiped);
        adjust(&mut t.spider);
        Some(Arc::new(t))
    }

    pub fn is_stock_tuning(&self) -> bool {
        let s = &self.stock_ml;
        self.mode == s.mode
            && self.head_nav
            && self.head_motor
            && self.head_foothold
            && self.head_limp
            && self.nav_weight_milli == s.nav_weight_milli
            && self.nav_speed_min_pct == s.nav_speed_min_pct
            && self.nav_steer_max_deg == s.nav_steer_max_deg
            && self.motor_weight_milli == s.motor_weight_milli
            && self.quad_motor_weight_milli == s.quad_motor_weight_milli
            && self.octo_motor_weight_milli == s.octo_motor_weight_milli
            && self.foothold_weight_milli == s.foothold_weight_milli
            && self.step_scale_pct == 100
            && self.sole_ready_delta == 0
            && self.min_support_delta == 0
    }

    fn same_terrain_knobs(
        a: &modding::walking_terrain::Tuning,
        b: &modding::walking_terrain::Tuning,
    ) -> bool {
        let key = |c: &modding::walking_terrain::Capability| {
            (c.step_pct, c.max_step_cm, c.sole_ready_pct, c.min_support_pct)
        };
        [a.biped, a.multiped, a.spider].map(|c| key(&c))
            == [b.biped, b.multiped, b.spider].map(|c| key(&c))
    }

    pub fn apply_to_sim(&self, sim: &mut BlastRange, trace_active: bool) {
        let ml_ovr = (!self.is_stock_tuning()).then(|| Arc::new(self.build_ml_tuning()));
        let wt_ovr = self.build_terrain_tuning();
        let had_wt_ovr = sim
            .units
            .iter()
            .any(|u| !Self::same_terrain_knobs(u.motion.active_walking_terrain(), &self.stock_terrain));
        if ml_ovr.is_some() || wt_ovr.is_some() || had_wt_ovr {
            sim.apply_full_walking_overrides(wt_ovr, ml_ovr.clone(), None, None, None, None);
        }
        if ml_ovr.is_none() {
            sim.set_walking_ml_override(None);
        }
        sim.set_locomotion_trace(trace_active);
    }

    pub fn mode_summary_label(&self) -> String {
        let mode = match self.mode {
            LocomotionMode::Classical => "Классика",
            LocomotionMode::Hybrid => "Гибрид",
            LocomotionMode::Ml => "Полный ML",
        };
        if self.mode == LocomotionMode::Classical {
            return format!("{mode} (нейросеть выкл)");
        }
        let mut heads = Vec::with_capacity(4);
        if self.head_nav && self.nav_weight_milli > 0 {
            heads.push(format!("Nav {}‰", self.nav_weight_milli));
        }
        if self.head_motor
            && (self.motor_weight_milli > 0
                || self.quad_motor_weight_milli > 0
                || self.octo_motor_weight_milli > 0)
        {
            heads.push(format!(
                "Motor {}/{}/{}‰",
                self.motor_weight_milli, self.quad_motor_weight_milli, self.octo_motor_weight_milli
            ));
        }
        if self.head_foothold && self.foothold_weight_milli > 0 {
            heads.push(format!("Foot {}‰", self.foothold_weight_milli));
        }
        if self.head_limp {
            heads.push("Limp".into());
        }
        if heads.is_empty() {
            format!("{mode} (веса 0)")
        } else {
            format!("{mode} · {}", heads.join(" + "))
        }
    }

    pub fn reset_run(&mut self, sim: &BlastRange, plan: Option<&modding::laboratory::experiments::Plan>) {
        self.trackers.clear();
        self.run_start_tick = None;
        self.last_observed_tick = None;
        self.sum_step_us = 0;
        self.max_step_us = 0;
        self.step_samples = 0;
        self.log.clear();

        let mut goals = vec![None; sim.units.len()];
        if let Some(p) = plan {
            for input in &p.inputs {
                if let modding::laboratory::experiments::Input::Move { actor, to } = *input {
                    if actor < goals.len() {
                        goals[actor] = Some(to);
                    }
                }
            }
        }
        for (idx, u) in sim.units.iter().enumerate() {
            let xz = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
            let leg_n = u.motion.rigs().len();
            let root = u.motion.frame(&u.body);
            let mut prev_shin_xz = vec![[0.0; 2]; leg_n];
            let mut prev_leg_pos = vec![None; leg_n];
            let mut prev_leg_planted = vec![false; leg_n];
            let prev_swing_vel_xz = vec![None; leg_n];
            for i in 0..leg_n {
                if let Some(c) = u.motion.feet[i].contact {
                    let (_, knee, ankle, _) = u.motion.rigs()[i].world_joints(&root, &c);
                    prev_leg_pos[i] = Some(v3_f64(ankle));
                    let sx = fx_f64(ankle.x) - fx_f64(knee.x);
                    let sz = fx_f64(ankle.z) - fx_f64(knee.z);
                    prev_shin_xz[i] = [sx, sz];
                }
                prev_leg_planted[i] = !u.motion.legs_lost[i]
                    && !u.motion.legs_buckled[i]
                    && u.motion.feet[i].planted();
            }
            let stance_ticks: Vec<u32> = prev_leg_planted.iter().map(|&b| u32::from(b)).collect();
            self.trackers.push(UnitRunTracker {
                kind: u.kind,
                goal: goals[idx].or(u.motion.destination),
                cruise_u_s: (u.motion.speed.max(1) as f64),
                prev_xz: xz,
                prev_y: fx_f64(u.motion.hull.y),
                prev_head: u.motion.drive.head,
                prev_had_path: !u.motion.path.is_empty(),
                prev_recovering: u.motion.recovering(),
                prev_leg_pos,
                prev_leg_planted,
                prev_swing_vel_xz,
                prev_shin_xz,
                stance_ticks,
                started_moving: None,
                arrived_tick: None,
                distance_u: 0.0,
                stall_ticks: 0,
                stall_window: 0,
                stall_collision: 0,
                stall_terrain: 0,
                stall_pivot: 0,
                stall_route: 0,
                window_rejections: 0,
                escape_entries: 0,
                escape_ticks: 0,
                replans: 0,
                swing_reversals: 0,
                teleports: 0,
                short_stances: 0,
                shin_flips: 0,
                hull_contacts: 0,
                min_xcom_margin_mm: f64::INFINITY,
                max_tilt_deg: 0.0,
                max_pelvis_dy_u: 0.0,
            });
        }
        if let Some(sel) = self.focus_actor {
            if sel >= sim.units.len() {
                self.focus_actor = None;
            }
        }
    }

    pub fn push_log(&mut self, tick: u32, tag: &'static str, text: String) {
        if self
            .log
            .front()
            .is_some_and(|last| last.tag == tag && last.text == text && tick.saturating_sub(last.tick) < 6)
        {
            return;
        }
        if self.log.len() >= MAX_LOG_ENTRIES {
            self.log.pop_back();
        }
        self.log.push_front(DecisionEntry { tick, tag, text });
    }
}

pub fn tracing_needed(lab: &Laboratory) -> bool {
    (lab.active() || lab.requested)
        && (lab.ui.tab == TAB_LOCOMOTION
            || lab.locomotion.any_xray()
            || lab.ui.category == CATEGORY_TRAVERSAL
            || lab
                .constructor
                .experiment
                .as_ref()
                .is_some_and(|p| p.name.starts_with("Проходимость:") || p.name.contains("Движение по рельефу")))
}

pub(super) const STEP_REVIEW_TICKS: u32 = 30;

#[derive(Default)]
pub(super) struct StepReview {
    actor: Option<usize>,
    events: [Option<(u32, AnchorEvent)>; 4],
    leg_events: Vec<Option<(u32, AnchorEvent)>>,
    foothold_found: Option<(u32, FootholdTrace)>,
    foothold_missing: Option<(u32, FootholdTrace)>,
    motion_refusal: Option<(u32, MotionRefusal)>,
}

#[derive(Clone, Copy)]
enum MotionRefusal {
    Obstacle,
    Support,
}

fn obstacle_contact(trace: &AnchorTrace) -> bool {
    trace.transition.as_ref().and_then(|proof| proof.first_refusal)
        .is_some_and(|reason| reason.as_str() == "obstacle")
}

pub(super) fn training_walker(sim: &BlastRange) -> Option<usize> {
    sim.units.iter().position(|u| u.status.alive && !u.motion.rigs().is_empty())
}

pub(super) fn trace_training_walker(
    sim: &mut BlastRange,
    previous: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    let actor = if enabled { training_walker(sim) } else { None };
    if let Some(old) = previous.filter(|&old| Some(old) != actor).and_then(|i| sim.units.get_mut(i)) {
        old.motion.trace_anchors(false);
    }
    if let Some(i) = actor {
        let motion = &mut sim.units[i].motion;
        motion.trace_anchors(true);
        motion.clear_anchor_trace();
        motion.compare_traced_footholds();
    }
    actor
}

fn step_reason(reason: AnchorReason) -> Option<(usize, &'static str)> {
    use AnchorReason::*;
    Some(match reason {
        LandingBlocked => (4, "Препятствие мешает опустить ногу"),
        LandingRejected => (4, "Место не прошло проверку опоры"),
        SupportRemoved => (4, "Опора исчезла"),
        SupportMoving => (4, "Опора сдвинулась"),
        SupportRejected => (4, "Опора не держит ногу"),
        SupportAlternative => (3, "Пробует соседнюю опору"),
        SupportRecovery => (3, "Восстанавливает опору"),
        SupportReady => (1, "Опора подтверждена"),
        SupportChanged => (1, "Опора сменилась"),
        GoalEnvelope => (2, "Сдвигает цель в пределы досягаемости"),
        LiftUrgent => (2, "Переставляет ногу раньше обычной фазы шага"),
        LiftPhase => (1, "Начинает перенос по фазе шага"),
        _ => return None,
    })
}

fn rejected_goal(reason: AnchorReason) -> bool {
    matches!(reason, AnchorReason::LandingBlocked | AnchorReason::LandingRejected)
}

fn recent<T: Copy>(sample: Option<(u32, T)>, tick: u32) -> Option<(u32, T)> {
    sample.filter(|(at, _)| *at <= tick && tick - *at <= STEP_REVIEW_TICKS)
}

fn foothold_review_text(foothold: FootholdTrace) -> &'static str {
    match (foothold.chosen, foothold.comparison) {
        (Some(_), Some(FootholdComparison::Same)) => "С поправкой модели и без неё выбрана одна точка",
        (None, Some(FootholdComparison::Same)) => "Поиск с поправкой модели и без неё завершился без опоры",
        (Some(_), Some(FootholdComparison::Different { without_model: Some(_) })) =>
            "Модель изменила точку · Жёлтая с поправкой · Белая с нулевым весом",
        (Some(_), Some(FootholdComparison::Different { without_model: None })) =>
            "Жёлтая точка найдена с поправкой · При нулевом весе поиск завершился без опоры",
        (None, Some(FootholdComparison::Different { without_model: Some(_) })) =>
            "С поправкой поиск завершился без опоры · Белая точка найдена при нулевом весе",
        (Some(_), None) => "Жёлтая точка найдена без поправки модели",
        (None, None | Some(FootholdComparison::Different { without_model: None })) => "Поиск завершился без опоры",
    }
}

impl StepReview {
    pub(super) fn clear(&mut self, sim: &mut BlastRange) {
        trace_training_walker(sim, self.actor, false);
        *self = Self::default();
    }

    fn select(&mut self, actor: Option<usize>) {
        if actor != self.actor {
            *self = Self { actor, ..Self::default() };
        }
    }

    pub(super) fn observe(&mut self, sim: &BlastRange) {
        self.select(training_walker(sim));
        let Some(motion) = self.actor.map(|i| &sim.units[i].motion) else { return };
        let Some(trace) = motion.anchor_trace() else { return };
        let refusal = if obstacle_contact(trace) {
            Some(MotionRefusal::Obstacle)
        } else if trace.window_unready > 0 {
            Some(MotionRefusal::Support)
        } else {
            None
        };
        self.motion_refusal = refusal.map(|reason| (sim.tick, reason));
        self.leg_events.resize(motion.rigs().len(), None);
        for event in trace.events() {
            self.record_event(sim.tick, *event);
        }
        let foothold = trace.ml.foothold;
        if foothold.chosen.is_some() {
            self.foothold_found = Some((sim.tick, foothold));
        } else if foothold.calls > 0 {
            self.foothold_missing = Some((sim.tick, foothold));
        }
    }

    fn record_event(&mut self, tick: u32, event: AnchorEvent) {
        let Some((rank, _)) = step_reason(event.reason) else { return };
        self.events[rank - 1] = Some((tick, event));
        if let Some(last) = self.leg_events.get_mut(event.leg) {
            if last.is_none_or(|(at, previous)| at != tick
                || step_reason(previous.reason).is_none_or(|(previous, _)| rank >= previous))
            {
                *last = Some((tick, event));
            }
        }
    }

    pub(super) fn event_at_for(&self, tick: u32, leg: Option<usize>) -> Option<(u32, AnchorEvent)> {
        match leg {
            Some(leg) => recent(*self.leg_events.get(leg)?, tick),
            None => self.events.iter().rev().find_map(|&event| recent(event, tick)),
        }
    }

    fn foothold_at(&self, tick: u32) -> Option<(u32, FootholdTrace)> {
        recent(self.foothold_found, tick).or_else(|| recent(self.foothold_missing, tick))
    }

    pub(super) fn motion_text(&self, sim: &BlastRange, supports: bool) -> String {
        let Some(actor) = training_walker(sim) else { return String::new() };
        let motion = &sim.units[actor].motion;
        // When seeking, use the admission result from the frame being shown.
        // The fallbacks also work when the support trace is turned off.
        let refusal = self.motion_refusal.filter(|(tick, _)| {
            supports && self.actor == Some(actor) && *tick == sim.tick
        }).map(|(_, reason)| reason);
        let velocity = motion.drive.vel;
        let status = if velocity < Fx::ZERO && motion.recovery_state()[1] > 0 {
            "Отступает, чтобы освободить путь"
        } else if velocity < Fx::ZERO {
            "Движется назад"
        } else if motion.blocked && matches!(refusal, Some(MotionRefusal::Obstacle)) {
            "Путь перекрыло препятствие"
        } else if motion.blocked {
            "Путь перекрыт"
        } else if velocity > Fx::ZERO {
            "Движется"
        } else if motion.drive.yaw_rate != 0 {
            "Поворачивается"
        } else if matches!(refusal, Some(MotionRefusal::Support)) {
            "Проверяет опоры"
        } else if motion.searching() {
            "Ищет проход"
        } else {
            "Стоит"
        };
        format!("Движение · {status}")
    }

    pub(super) fn text(&self, sim: &BlastRange, start: u32, leg: Option<usize>) -> String {
        let actor = training_walker(sim);
        let Some(walker) = actor.and_then(|i| sim.units.get(i)) else { return String::new() };
        let mut text = String::new();
        let leg = leg.filter(|&leg| leg < walker.motion.rigs().len());
        if let Some(leg) = leg {
            let motion = &walker.motion;
            let foot = &motion.feet[leg];
            let phase = if motion.legs_lost[leg] {
                "Нога потеряна".into()
            } else if motion.legs_buckled[leg] {
                "Нога подломилась".into()
            } else if let Some((_, _, progress, _)) = foot.swing_state() {
                format!("Перенос {:.0}%", fx_f64(progress) * 100.)
            } else if foot.ready() {
                "На опоре".into()
            } else if foot.planted() && foot.support.readiness == Readiness::Pending {
                "Проверка опоры".into()
            } else {
                "Ищет опору".into()
            };
            text = format!("Нога {} из {} · {phase}", leg + 1, motion.rigs().len());
        }
        if self.actor == actor {
            if let Some((tick, event)) = self.event_at_for(sim.tick, leg) {
                if let Some((_, reason)) = step_reason(event.reason) {
                    let marker = if rejected_goal(event.reason) { " (красный крест)" } else { "" };
                    let frame = tick.saturating_sub(start);
                    if leg.is_some() {
                        text.push_str(&format!("   |   {reason}{marker} · Кадр {frame}"));
                    } else {
                        text = format!("Нога {} · {reason}{marker} · Кадр {frame}", event.leg + 1);
                    }
                }
            }
            let foothold = if leg.is_none() { self.foothold_at(sim.tick) } else { None };
            if let Some((tick, foothold)) = foothold {
                if !text.is_empty() { text.push_str("   |   "); }
                text.push_str("Поиск по шагоходу · ");
                text.push_str(foothold_review_text(foothold));
                text.push_str(&format!(" · Кадр {}", tick.saturating_sub(start)));
                if foothold.sole_too_wide {
                    text.push_str(" · Ширина лапы вне диапазона оценки моделью");
                }
            }
        }
        if text.is_empty() {
            let count = walker.motion.rigs().len();
            let ready = walker.motion.feet[..count].iter().filter(|foot| foot.ready()).count();
            text = format!("Готовые опоры: {ready}/{count}");
        }
        text
    }
}

pub fn before_tick(lab: &mut Laboratory, sim: &mut BlastRange) {
    if lab.watching_training_replay() {
        let watch = &mut lab.training_watch;
        let actor = trace_training_walker(sim, watch.step_review.actor, watch.show_supports);
        watch.step_review.select(actor);
        return;
    }
    if !tracing_needed(lab) {
        return;
    }
    if lab.locomotion.trackers.len() != sim.units.len() {
        lab.locomotion
            .reset_run(sim, lab.constructor.experiment.as_ref());
    }
    for u in &mut sim.units {
        u.motion.trace_anchors(true);
        u.motion.clear_anchor_trace();
    }
}

fn convex_hull_2d(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if pts.len() <= 2 {
        return pts;
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);
    if pts.len() <= 2 {
        return pts;
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut lower: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn signed_polygon_margin(p: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    if poly.is_empty() {
        return -1000.0;
    }
    if poly.len() == 1 {
        return -((p[0] - poly[0][0]).hypot(p[1] - poly[0][1]));
    }
    if poly.len() == 2 {
        let (a, b) = (poly[0], poly[1]);
        let (abx, abz) = (b[0] - a[0], b[1] - a[1]);
        let l2 = (abx * abx + abz * abz).max(1e-9);
        let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * abz) / l2).clamp(0.0, 1.0);
        return -((p[0] - (a[0] + t * abx)).hypot(p[1] - (a[1] + t * abz)));
    }
    let mut inside = true;
    let mut min_dist = f64::INFINITY;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross < 0.0 {
            inside = false;
        }
        let (abx, abz) = (b[0] - a[0], b[1] - a[1]);
        let l2 = (abx * abx + abz * abz).max(1e-9);
        let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * abz) / l2).clamp(0.0, 1.0);
        let d = (p[0] - (a[0] + t * abx)).hypot(p[1] - (a[1] + t * abz));
        min_dist = min_dist.min(d);
    }
    if inside {
        min_dist
    } else {
        -min_dist
    }
}

fn unit_xcom_and_hull(u: &RangeUnit) -> ([f64; 3], [f64; 3], Vec<[f64; 3]>, Option<f64>) {
    let m = &u.motion;
    let tps = sim_core::TICKS_PER_SECOND as f64;
    let com = [fx_f64(m.pos[0]), fx_f64(m.hull.y), fx_f64(m.pos[2])];
    let head_rad = (m.drive.head as f64) * std::f64::consts::TAU / (fx::angle::FULL as f64);
    let vel = fx_f64(m.drive.vel);
    let vx = vel * head_rad.cos() + fx_f64(m.shove.x);
    let vz = vel * head_rad.sin() + fx_f64(m.shove.z);
    let g_u_s2 = 98.0; // ~9.8 m/s^2 in 10cm world units
    let h_u = (com[1] - fx_f64(m.pos[1])).abs().max(4.0);
    let inv_omega = (h_u / g_u_s2).sqrt();
    let _ = tps;
    let xcom = [com[0] + vx * inv_omega, com[1], com[2] + vz * inv_omega];

    let mut ready_pts_3d = Vec::new();
    let mut sole_pts_2d = Vec::new();
    let world_mm = f64::from(voxel::unit::WORLD_MM);
    for (i, rig) in m.rigs().iter().enumerate() {
        if m.legs_lost[i] || m.legs_buckled[i] {
            continue;
        }
        let f = &m.feet[i];
        if f.planted() && f.support.readiness == Readiness::Ready {
            if let Some(c) = f.contact {
                ready_pts_3d.push(v3_f64(c.pos));
                for p in rig.sole_world_probes(&c) {
                    sole_pts_2d.push([fx_f64(p.x) * world_mm, fx_f64(p.z) * world_mm]);
                }
            }
        }
    }
    let margin_mm = if !sole_pts_2d.is_empty() {
        let hull_2d = convex_hull_2d(sole_pts_2d);
        Some(signed_polygon_margin(
            [xcom[0] * world_mm, xcom[2] * world_mm],
            &hull_2d,
        ))
    } else {
        None
    };
    (com, xcom, ready_pts_3d, margin_mm)
}

fn trial_tag_label(tag: i16) -> &'static str {
    match tag {
        0 => "номинал",
        1..=10 => "лестница темпа",
        17 => "удерж. импульса",
        18..=19 => "удерж. курса",
        11..=25 => "факт. темп",
        26 => "резерв хода",
        27 => "торможение",
        28..=31 => "бинарн. уточн.",
        36 => "отход от края",
        40..=45 => "боковой обход",
        50..=55 => "малый шаг",
        _ => "стоп-удержание",
    }
}

pub fn after_tick(lab: &mut Laboratory, sim: &BlastRange, step_us: u128) {
    if lab.watching_training_replay() {
        if lab.training_watch.show_supports {
            lab.training_watch.step_review.observe(sim);
        }
        return;
    }
    if !tracing_needed(lab) {
        return;
    }
    if lab.locomotion.last_observed_tick == Some(sim.tick) {
        return;
    }
    if lab.locomotion.trackers.len() != sim.units.len() {
        lab.locomotion
            .reset_run(sim, lab.constructor.experiment.as_ref());
    }
    lab.locomotion.last_observed_tick = Some(sim.tick);
    let any_active_order = sim.units.iter().enumerate().any(|(i, u)| {
        u.motion.destination.is_some()
            || sim
                .battle
                .actors
                .get(i)
                .is_some_and(|a| matches!(a.order, sim_core::blast::battle::Order::Pilot { .. }))
    });
    if any_active_order && lab.locomotion.run_start_tick.is_none() {
        lab.locomotion.run_start_tick = Some(sim.tick.saturating_sub(1));
    }
    if any_active_order {
        lab.locomotion.sum_step_us = lab.locomotion.sum_step_us.saturating_add(step_us);
        lab.locomotion.max_step_us = lab.locomotion.max_step_us.max(step_us);
        lab.locomotion.step_samples = lab.locomotion.step_samples.saturating_add(1);
    }

    let tps = sim_core::TICKS_PER_SECOND as f64;
    let world_mm = f64::from(voxel::unit::WORLD_MM);
    let focus = focused_unit_index(&lab.locomotion, sim);
    let mut pending_logs: Vec<(u32, &'static str, String)> = Vec::new();

    for (idx, u) in sim.units.iter().enumerate() {
        if !u.status.alive {
            continue;
        }
        let m = &u.motion;
        let tr = &mut lab.locomotion.trackers[idx];
        if tr.goal.is_none() && m.destination.is_some() {
            tr.goal = m.destination;
        }
        let cur_xz = [fx_f64(m.pos[0]), fx_f64(m.pos[2])];
        let disp = (cur_xz[0] - tr.prev_xz[0]).hypot(cur_xz[1] - tr.prev_xz[1]);
        let speed_u_s = disp * tps;
        let drive_vel = fx_f64(m.drive.vel.abs());
        let y = fx_f64(m.hull.y);
        let dy = (y - tr.prev_y).abs();

        let is_piloted = sim
            .battle
            .actors
            .get(idx)
            .is_some_and(|a| matches!(a.order, sim_core::blast::battle::Order::Pilot { .. }));
        let ordered = m.destination.is_some() || is_piloted;
        if tr.arrived_tick.is_none() {
            if let Some(goal) = tr.goal {
                let dist_goal = (cur_xz[0] - goal[0] as f64).hypot(cur_xz[1] - goal[1] as f64);
                let arrive_r = (m.arrival.max(12) as f64) + 6.0;
                if tr.started_moving.is_some() && (m.destination.is_none() || dist_goal <= arrive_r) {
                    let start_t = lab.locomotion.run_start_tick.unwrap_or(0);
                    let elapsed = sim.tick.saturating_sub(start_t);
                    tr.arrived_tick = Some(elapsed);
                    pending_logs.push((
                        sim.tick,
                        "ФИНИШ",
                        format!(
                            "Ю{} ({}) дошёл за {:.2} с ({} тик.), тупняков: {}",
                            idx + 1,
                            unit_short_name(u.kind),
                            elapsed as f64 / tps,
                            elapsed,
                            tr.stall_ticks
                        ),
                    ));
                }
            }
        }

        let active_transit = ordered && tr.arrived_tick.is_none();
        if active_transit {
            tr.distance_u += disp;
            tr.window_rejections = tr.window_rejections.saturating_add(m.last_window_rejections);
            tr.max_pelvis_dy_u = tr.max_pelvis_dy_u.max(dy);
            let up = v3_f64(m.hull.up);
            let n_up = (up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt().max(1e-9);
            let tilt_deg = (up[1] / n_up).clamp(-1.0, 1.0).acos().to_degrees();
            tr.max_tilt_deg = tr.max_tilt_deg.max(tilt_deg);
            if let (_, _, _, Some(margin_mm)) = unit_xcom_and_hull(u) {
                tr.min_xcom_margin_mm = tr.min_xcom_margin_mm.min(margin_mm);
            }

            if tr.started_moving.is_none() && (speed_u_s >= tr.cruise_u_s * 0.15 || disp > 0.05) {
                tr.started_moving = Some(sim.tick);
            }
            let [_esc_attempts, esc_left] = m.recovery_state();
            let rec = m.recovering();
            if (!tr.prev_recovering && rec) || (esc_left > 0 && !tr.prev_recovering) {
                tr.escape_entries += 1;
                if focus == Some(idx) {
                    pending_logs.push((
                        sim.tick,
                        "ESC",
                        format!("Ю{} начал манёвр обхода препятствия (#{})", idx + 1, tr.escape_entries),
                    ));
                }
            }
            if esc_left > 0 || rec {
                tr.escape_ticks += 1;
            }
            tr.prev_recovering = rec || esc_left > 0;

            let hit_obstacle = m.anchor_trace().is_some_and(obstacle_contact);
            let hull_contact = m.shove != sim_core::damage::V3::ZERO || hit_obstacle;
            if hull_contact {
                tr.hull_contacts += 1;
            }

            let path_nonempty = !m.path.is_empty();
            if tr.prev_had_path && !path_nonempty && m.destination.is_some() {
                tr.replans += 1;
            }
            tr.prev_had_path = path_nonempty;

            let in_transit = tr.started_moving.is_some_and(|st| sim.tick >= st + 4);
            let slow = drive_vel < tr.cruise_u_s * 0.15 || disp < (tr.cruise_u_s / tps) * 0.10;
            if in_transit && slow {
                tr.stall_ticks += 1;
                if m.path.is_empty() || esc_left > 0 || rec {
                    tr.stall_route += 1;
                } else if hit_obstacle {
                    tr.stall_collision += 1;
                } else if m.blocked {
                    tr.stall_terrain += 1;
                } else if m
                    .anchor_trace()
                    .is_some_and(|t| t.window_unready > 0 || t.window_limited > 0)
                {
                    tr.stall_window += 1;
                    if focus == Some(idx) {
                        let reason = m
                            .anchor_trace()
                            .and_then(|t| t.window_reason)
                            .unwrap_or("window_unready");
                        pending_logs.push((
                            sim.tick,
                            "WAIT",
                            format!("Ю{} задержка окна опоры ({reason})", idx + 1),
                        ));
                    }
                } else if m.drive.head != tr.prev_head || m.drive.yaw_rate != 0 {
                    tr.stall_pivot += 1;
                } else {
                    tr.stall_window += 1;
                }
            }

            // Per-leg biomechanics & anomaly checks (canonical walking_lab thresholds)
            let root = m.frame(&u.body);
            for (li, rig) in m.rigs().iter().enumerate() {
                let severed = m.legs_lost[li] || m.legs_buckled[li];
                let f = &m.feet[li];
                let planted = !severed && f.planted();
                let Some(c) = f.contact else {
                    tr.prev_leg_planted[li] = false;
                    tr.prev_swing_vel_xz[li] = None;
                    continue;
                };
                let (hip, knee, ankle, _) = rig.world_joints(&root, &c);
                let cur_p = v3_f64(ankle);
                let step_xz_mm = tr.prev_leg_pos[li].map_or([0.0, 0.0], |prev_p| {
                    [
                        (cur_p[0] - prev_p[0]) * world_mm,
                        (cur_p[2] - prev_p[2]) * world_mm,
                    ]
                });
                let step_mm = tr.prev_leg_pos[li].map_or(0.0, |prev_p| {
                    ((cur_p[0] - prev_p[0]).powi(2)
                        + (cur_p[1] - prev_p[1]).powi(2)
                        + (cur_p[2] - prev_p[2]).powi(2))
                    .sqrt()
                        * world_mm
                });
                let l1_mm = ((fx_f64(knee.x) - fx_f64(hip.x)).powi(2)
                    + (fx_f64(knee.y) - fx_f64(hip.y)).powi(2)
                    + (fx_f64(knee.z) - fx_f64(hip.z)).powi(2))
                .sqrt()
                    * world_mm;
                let l2_mm = ((fx_f64(ankle.x) - fx_f64(knee.x)).powi(2)
                    + (fx_f64(ankle.y) - fx_f64(knee.y)).powi(2)
                    + (fx_f64(ankle.z) - fx_f64(knee.z)).powi(2))
                .sqrt()
                    * world_mm;
                let l_tot_mm = (l1_mm + l2_mm).max(1000.0);
                let min_sw_ticks = match u.kind {
                    RangeUnitKind::Spider => 4.0,
                    RangeUnitKind::Strider => 5.0,
                    _ => 8.0,
                };
                let est_stride_mm = (tr.cruise_u_s * world_mm * 0.45).max(0.55 * l_tot_mm);
                let v_swing_max_mm = (2.0 * est_stride_mm / min_sw_ticks).max(0.24 * l_tot_mm);
                let teleport_thresh_mm = 1.35 * v_swing_max_mm;
                if !severed && step_mm > teleport_thresh_mm {
                    tr.teleports += 1;
                }
                let (sw, _, _) = f.swing_progress_raw();
                if !severed && sw && !hull_contact {
                    if let Some(prev_v) = tr.prev_swing_vel_xz[li] {
                        let v_now = step_xz_mm[0].hypot(step_xz_mm[1]);
                        let v_prev = prev_v[0].hypot(prev_v[1]);
                        let dot = step_xz_mm[0] * prev_v[0] + step_xz_mm[1] * prev_v[1];
                        if v_now > 30.0 && v_prev > 30.0 && dot < 0.0 {
                            tr.swing_reversals += 1;
                        }
                    }
                    tr.prev_swing_vel_xz[li] = Some(step_xz_mm);
                } else {
                    tr.prev_swing_vel_xz[li] = None;
                }
                if planted {
                    tr.stance_ticks[li] += 1;
                } else {
                    if !severed && tr.prev_leg_planted[li] && tr.stance_ticks[li] > 0 && tr.stance_ticks[li] < 3 {
                        tr.short_stances += 1;
                    }
                    tr.stance_ticks[li] = 0;
                }
                let sx = fx_f64(ankle.x) - fx_f64(knee.x);
                let sz = fx_f64(ankle.z) - fx_f64(knee.z);
                let prev_s = tr.prev_shin_xz[li];
                let n1 = (prev_s[0] * prev_s[0] + prev_s[1] * prev_s[1]).sqrt();
                let n2 = (sx * sx + sz * sz).sqrt();
                if !severed && n1 > 0.3 && n2 > 0.3 && (prev_s[0] * sx + prev_s[1] * sz) < -0.2 * n1 * n2 {
                    tr.shin_flips += 1;
                }
                tr.prev_leg_pos[li] = Some(cur_p);
                tr.prev_leg_planted[li] = planted;
                tr.prev_shin_xz[li] = [sx, sz];
            }
        }
        tr.prev_xz = cur_xz;
        tr.prev_y = y;
        tr.prev_head = m.drive.head;

        if focus == Some(idx) {
            if let Some(at) = m.anchor_trace() {
                let ml = &at.ml;
                if ml.nav.active {
                    let deg = angle_deg(ml.nav.steer_yaw_delta);
                    let spd_pct = (fx_f64(ml.nav.speed_scale) * 100.0).round() as i32;
                    let n_nb = ml.nav.neighbors.iter().filter(|n| n.valid).count();
                    if deg.abs() >= 1.5 || spd_pct < 97 {
                        pending_logs.push((
                            sim.tick,
                            "NAV",
                            format!(
                                "Ю{} NavHead: курс {:+.1}°, ход {}% (соседей: {})",
                                idx + 1,
                                deg,
                                spd_pct,
                                n_nb
                            ),
                        ));
                    }
                }
                if ml.motor.support_window && !ml.motor.nominal_accepted {
                    let rsn = ml.motor.first_refusal.unwrap_or("window");
                    pending_logs.push((
                        sim.tick,
                        if ml.motor.evaluated { "MOTOR" } else { "WIN" },
                        format!(
                            "Ю{} {}: отказ {rsn} -> {} ({} откл.)",
                            idx + 1,
                            if ml.motor.evaluated {
                                "MotorHead"
                            } else {
                                "Окно"
                            },
                            trial_tag_label(ml.motor.selected_tag),
                            ml.motor.trials_rejected
                        ),
                    ));
                }
                if ml.foothold.ml_active && ml.foothold.chosen.is_some() && ml.foothold.chosen_rank > 0 {
                    pending_logs.push((
                        sim.tick,
                        "FOOT",
                        format!(
                            "Ю{} FootholdHead: выбрал опору #{} из {} точек RimTable",
                            idx + 1,
                            ml.foothold.chosen_rank + 1,
                            ml.foothold.candidates_scored
                        ),
                    ));
                }
                if ml.limp.active {
                    pending_logs.push((
                        sim.tick,
                        "LIMP",
                        format!(
                            "Ю{} LimpHead: живых ног {}/{}, подъём ×{:.2}, крен-сдвиг Z {:+.2}",
                            idx + 1,
                            ml.limp.healthy_legs,
                            ml.limp.healthy_legs + ml.limp.damaged_legs,
                            fx_f64(ml.limp.lift_mult),
                            fx_f64(ml.limp.sway_local_z)
                        ),
                    ));
                }
            }
        }
    }

    for (t, tag, msg) in pending_logs {
        lab.locomotion.push_log(t, tag, msg);
    }
}

pub fn focused_unit_index(state: &State, sim: &BlastRange) -> Option<usize> {
    if sim.units.is_empty() {
        return None;
    }
    if let Some(i) = state.focus_actor.filter(|&i| i < sim.units.len()) {
        return Some(i);
    }
    sim.units
        .iter()
        .position(|u| u.status.alive && !u.motion.rigs().is_empty())
        .or_else(|| sim.units.iter().position(|u| u.status.alive))
        .or(Some(0))
}

pub fn capture_baseline(lab: &mut Laboratory, sim: &BlastRange) -> Result<String, String> {
    let Some(idx) = focused_unit_index(&lab.locomotion, sim) else {
        return Err("В сцене нет юнитов для эталона".into());
    };
    let Some(tr) = lab.locomotion.trackers.get(idx) else {
        return Err("Сначала запустите заезд кнопкой «Пуск · F»".into());
    };
    let elapsed_ticks = lab
        .locomotion
        .run_start_tick
        .map_or(lab.elapsed, |st| sim.tick.saturating_sub(st));
    let mean_us = if lab.locomotion.step_samples > 0 {
        lab.locomotion.sum_step_us as f64 / lab.locomotion.step_samples as f64
    } else {
        0.0
    };
    let snap = BaselineSnap {
        label: lab.locomotion.mode_summary_label(),
        experiment: lab
            .constructor
            .experiment
            .as_ref()
            .map_or_else(|| "Своя трасса".into(), |p| p.name.clone()),
        unit_name: unit_short_name(tr.kind).into(),
        elapsed_ticks,
        arrived_tick: tr.arrived_tick,
        distance_m: tr.distance_u * f64::from(voxel::unit::WORLD_MM) * 0.001,
        stall_ticks: tr.stall_ticks,
        window_rejections: tr.window_rejections,
        escape_entries: tr.escape_entries,
        swing_reversals: tr.swing_reversals,
        teleports: tr.teleports,
        min_xcom_mm: if tr.min_xcom_margin_mm.is_finite() {
            tr.min_xcom_margin_mm
        } else {
            0.0
        },
        mean_step_us: mean_us,
    };
    let msg = format!(
        "Эталон A сохранён: {} · {}",
        snap.unit_name, snap.label
    );
    lab.locomotion.baseline = Some(snap);
    Ok(msg)
}

pub fn swap_primary_unit(lab: &mut Laboratory, slot: u8) -> Result<bool, String> {
    let &(kind, ru_name) = CHASSIS_ROSTER
        .get(slot as usize)
        .ok_or("Неизвестное шасси")?;
    let unit_idx = lab
        .constructor
        .selected
        .filter(|&i| {
            lab.constructor
                .placed
                .get(i)
                .is_some_and(|p| !p.element.units.is_empty())
        })
        .or_else(|| {
            lab.constructor
                .placed
                .iter()
                .position(|p| !p.element.units.is_empty())
        });

    let mut base = lab.constructor.base_layout(&lab.definition, lab.recipe)?;
    let min_height = sim_core::blast::placement::catalogue_height(base.ground_level);
    let mut base_changed = false;
    if base.size[1] < min_height {
        base.size[1] = min_height;
        base_changed = true;
    }
    if kind == RangeUnitKind::Walker04 {
        for &(axis, clear_slot) in &[(0usize, 0usize), (2usize, 1usize)] {
            if base.size[axis] < 640 {
                base.size[axis] = 640;
                base.clear_max[clear_slot] = 639;
                base_changed = true;
            }
        }
    }
    if let Some(idx) = unit_idx {
        let old = lab.constructor.placed[idx].clone();
        let yaw = old.element.unit_yaws.first().copied().unwrap_or(0) + old.turns;
        let validator = sim_core::blast::placement::Validator::default();
        let (rel_lo, rel_hi) = validator.runtime_bounds(kind, [0; 3], yaw);
        let clamp_axis = |v: i32, axis: usize| -> i32 {
            let lo_lim = (2 - rel_lo[axis]).max(32);
            let hi_lim = (base.size[axis] as i32 - 2 - rel_hi[axis]).min(base.size[axis] as i32 - 33);
            if lo_lim <= hi_lim {
                v.clamp(lo_lim, hi_lim)
            } else {
                v
            }
        };
        let origin = [
            clamp_axis(old.at[0], 0),
            old.at[1],
            clamp_axis(old.at[2], 2),
        ];
        let mut chosen_at = None;
        'search: for radius in [0i32, 8, 16, 24, 32, 48, 64, 80, 96, 128] {
            let steps: &[(i32, i32)] = if radius == 0 {
                &[(0, 0)]
            } else {
                &[
                    (-radius, 0),
                    (radius, 0),
                    (0, -radius),
                    (0, radius),
                    (-radius, -radius),
                    (-radius, radius),
                    (radius, -radius),
                    (radius, radius),
                ]
            };
            for &(dx, dz) in steps {
                let mut candidate_items = lab.constructor.placed.clone();
                candidate_items[idx].at = [
                    clamp_axis(origin[0] + dx, 0),
                    origin[1],
                    clamp_axis(origin[2] + dz, 2),
                ];
                candidate_items[idx].element.name = ru_name.into();
                if let Some(u) = candidate_items[idx].element.units.first_mut() {
                    u.kind = kind;
                }
                if let Ok(layout) = modding::laboratory::catalog::compose(&base, &candidate_items) {
                    if validator.validate(&layout).is_ok() && scenario::validate(lab, &layout).is_ok() {
                        chosen_at = Some(candidate_items[idx].clone());
                        break 'search;
                    }
                }
            }
        }
        let Some(updated) = chosen_at else {
            lab.constructor.placed[idx] = old;
            return Err(format!(
                "Шасси «{ru_name}» не помещается на старте этой трассы"
            ));
        };
        if base_changed {
            lab.constructor.base = Some(base);
            lab.constructor.stand = false;
        }
        lab.constructor.placed[idx] = updated;
        lab.constructor.revision += 1;
        lab.notice = format!("Шасси на трассе заменено: {ru_name}. Нажмите F для пуска");
        Ok(true)
    } else {
        // Empty or block-only scene: place the requested unit + Move scenario!
        let ground = base.ground_level;
        if base.size[0] < 768 {
            base.size[0] = 768;
            base.clear_max[0] = 767;
        }
        let start = [224, ground, (base.size[2] as i32) / 2];
        let goal = [(base.size[0] as i32 - 224).max(320), start[2]];
        let elem = modding::laboratory::catalog::Element {
            id: "editable-unit".into(),
            name: ru_name.into(),
            category: modding::laboratory::catalog::Category::Unit,
            blocks: Vec::new(),
            units: vec![modding::range::RangeUnitDef {
                kind,
                at: [0; 3],
                allied: true,
                weapon: None,
            }],
            unit_yaws: vec![0],
            shields: Vec::new(),
        };
        let mut new_base = base;
        new_base.battle = true;
        new_base.laboratory = true;
        new_base.gun_point = true;
        new_base.idle_enemies = true;
        let mut candidate = lab.constructor.placed.clone();
        candidate.push(modding::laboratory::catalog::Placed {
            element: elem,
            at: start,
            turns: 0,
        });
        let layout = modding::laboratory::catalog::compose(&new_base, &candidate)?;
        sim_core::blast::placement::Validator::default()
            .validate(&layout)
            .map_err(|e| e.to_string())?;
        let actor_id = layout.units.len().saturating_sub(1);
        lab.constructor.base = Some(new_base);
        lab.constructor.stand = false;
        lab.constructor.placed = candidate;
        lab.constructor.experiment = Some(modding::laboratory::experiments::Plan {
            name: format!("Проходимость: {ru_name}"),
            description: "Свободный заезд выбранного шасси через текущую сцену.".into(),
            duration_ticks: 900,
            inputs: vec![
                modding::laboratory::experiments::Input::FreeControl,
                modding::laboratory::experiments::Input::Move {
                    actor: actor_id,
                    to: goal,
                },
            ],
        });
        lab.constructor.workspace.sources.clear();
        lab.constructor.revision += 1;
        lab.notice = format!("Добавлен «{ru_name}» с маршрутом к цели. F — пуск");
        Ok(true)
    }
}

pub fn get_number(lab: &Laboratory, id: u8) -> i64 {
    let s = &lab.locomotion;
    match id {
        90 => s.nav_weight_milli as i64,
        91 => s.nav_speed_min_pct as i64,
        92 => s.nav_steer_max_deg as i64,
        93 => s.motor_weight_milli as i64,
        94 => s.quad_motor_weight_milli as i64,
        95 => s.octo_motor_weight_milli as i64,
        96 => s.foothold_weight_milli as i64,
        97 => s.step_scale_pct as i64,
        98 => s.sole_ready_delta as i64,
        99 => s.min_support_delta as i64,
        _ => 0,
    }
}

pub fn step_number(id: u8) -> i64 {
    match id {
        90 | 93..=96 => 50,
        91 | 98 | 99 => 5,
        92 => 2,
        97 => 10,
        _ => 1,
    }
}

pub fn set_number(lab: &mut Laboratory, id: u8, value: i64, scene: &mut Scene) -> Result<bool, String> {
    let v = i32::try_from(value).map_err(|_| "Значение вне диапазона")?;
    let s = &mut lab.locomotion;
    match id {
        90 => {
            if !(0..=2000).contains(&v) {
                return Err("Вес NavHead: 0–2000 ‰".into());
            }
            s.nav_weight_milli = v;
        }
        91 => {
            if !(10..=100).contains(&v) {
                return Err("Мин. скорость Nav: 10–100 %".into());
            }
            s.nav_speed_min_pct = v;
        }
        92 => {
            if !(0..=45).contains(&v) {
                return Err("Макс. доворот Nav: 0–45°".into());
            }
            s.nav_steer_max_deg = v;
        }
        93 => {
            if !(0..=2000).contains(&v) {
                return Err("Вес Motor (2 ноги): 0–2000 ‰".into());
            }
            s.motor_weight_milli = v;
        }
        94 => {
            if !(0..=2000).contains(&v) {
                return Err("Вес Motor (4 ноги): 0–2000 ‰".into());
            }
            s.quad_motor_weight_milli = v;
        }
        95 => {
            if !(0..=2000).contains(&v) {
                return Err("Вес Motor (8 ног): 0–2000 ‰".into());
            }
            s.octo_motor_weight_milli = v;
        }
        96 => {
            if !(0..=2000).contains(&v) {
                return Err("Вес Foothold: 0–2000 ‰".into());
            }
            s.foothold_weight_milli = v;
        }
        97 => {
            if !(40..=200).contains(&v) {
                return Err("Масштаб шага: 40–200 %".into());
            }
            s.step_scale_pct = v;
        }
        98 => {
            if !(-25..=40).contains(&v) {
                return Err("Сдвиг опоры стопы: −25…+40 %".into());
            }
            s.sole_ready_delta = v;
        }
        99 => {
            if !(-30..=30).contains(&v) {
                return Err("Сдвиг доли опорных ног: −30…+30 %".into());
            }
            s.min_support_delta = v;
        }
        _ => return Err("Неизвестный параметр ходовой".into()),
    }
    let trace = tracing_needed(lab);
    lab.locomotion.apply_to_sim(&mut scene.sim, trace);
    Ok(false)
}

pub fn action(
    lab: &mut Laboratory,
    a: LabAction,
    scene: &mut Scene,
    edit: &mut Workshop,
) -> Result<bool, String> {
    match a {
        LabAction::TimeScale(milli) => {
            lab.locomotion.time_scale_milli = milli.clamp(50, 4000);
            lab.notice = format!("Скорость времени: {}", lab.locomotion.time_scale_label());
            Ok(false)
        }
        LabAction::TimeScaleStep(delta) => {
            let cur = TIME_SCALES
                .iter()
                .position(|(m, _)| *m == lab.locomotion.time_scale_milli)
                .unwrap_or(4) as i32;
            let next = if delta == 0 {
                (cur + 1) % (TIME_SCALES.len() as i32)
            } else {
                (cur + i32::from(delta)).clamp(0, TIME_SCALES.len() as i32 - 1)
            } as usize;
            lab.locomotion.time_scale_milli = TIME_SCALES[next].0;
            lab.notice = format!("Скорость времени: {}", TIME_SCALES[next].1);
            Ok(false)
        }
        LabAction::LocoMode(m) => {
            lab.locomotion.mode = match m {
                0 => LocomotionMode::Classical,
                2 => LocomotionMode::Ml,
                _ => LocomotionMode::Hybrid,
            };
            let trace = tracing_needed(lab);
            lab.locomotion.apply_to_sim(&mut scene.sim, trace);
            let label = lab.locomotion.mode_summary_label();
            lab.locomotion
                .push_log(scene.sim.tick, "РЕЖИМ", format!("Переключён контроллер: {label}"));
            lab.notice = format!("Контроллер ходьбы: {label}");
            Ok(false)
        }
        LabAction::LocoHead(head) => {
            let name = match head {
                0 => {
                    lab.locomotion.head_nav = !lab.locomotion.head_nav;
                    "NavHead 3×5"
                }
                1 => {
                    lab.locomotion.head_motor = !lab.locomotion.head_motor;
                    "MotorHead"
                }
                2 => {
                    lab.locomotion.head_foothold = !lab.locomotion.head_foothold;
                    "FootholdHead"
                }
                _ => {
                    lab.locomotion.head_limp = !lab.locomotion.head_limp;
                    "LimpHead"
                }
            };
            let trace = tracing_needed(lab);
            lab.locomotion.apply_to_sim(&mut scene.sim, trace);
            lab.locomotion.push_log(
                scene.sim.tick,
                "МОДЕЛЬ",
                format!("Переключён модуль {name} -> {}", lab.locomotion.mode_summary_label()),
            );
            lab.notice = format!("Модуль {name} обновлён на лету");
            Ok(false)
        }
        LabAction::LocoResetTuning => {
            lab.locomotion.reset_tuning_to_stock();
            let trace = tracing_needed(lab);
            lab.locomotion.apply_to_sim(&mut scene.sim, trace);
            lab.notice = "Параметры ходовой и ML возвращены к эталону data/walking-ml.ron".into();
            Ok(false)
        }
        LabAction::LocoXray(layer) => {
            match layer {
                0 => lab.locomotion.xray_skeleton = !lab.locomotion.xray_skeleton,
                1 => lab.locomotion.xray_support = !lab.locomotion.xray_support,
                2 => lab.locomotion.xray_sensors = !lab.locomotion.xray_sensors,
                3 => lab.locomotion.xray_bounds_path = !lab.locomotion.xray_bounds_path,
                _ => {
                    let next = !lab.locomotion.any_xray();
                    lab.locomotion.enable_full_xray(next);
                }
            }
            let trace = tracing_needed(lab);
            scene.sim.set_locomotion_trace(trace);
            Ok(false)
        }
        LabAction::LocoFocusCycle => {
            let n = scene.sim.units.len();
            lab.locomotion.focus_actor = match lab.locomotion.focus_actor {
                None if n > 0 => Some(0),
                Some(i) if i + 1 < n => Some(i + 1),
                _ => None,
            };
            if let Some(i) = focused_unit_index(&lab.locomotion, &scene.sim) {
                if let Some(u) = scene.sim.units.get(i) {
                    let centre = Vec3::new(
                        fx_f32(u.motion.pos[0]),
                        fx_f32(u.motion.hull.y) + 4.0,
                        fx_f32(u.motion.pos[2]),
                    );
                    if lab.tools.flying {
                        lab.tools.camera = Some(
                            Transform::from_translation(centre + Vec3::new(-48.0, 38.0, 56.0))
                                .looking_at(centre, Vec3::Y),
                        );
                    } else {
                        let map_c = Vec2::new(
                            scene.sim.size()[0] as f32 * 0.5,
                            scene.sim.size()[2] as f32 * 0.5,
                        );
                        edit.pan = Vec2::new(centre.x - map_c.x, centre.z - map_c.y) * 0.25;
                    }
                }
            }
            Ok(false)
        }
        LabAction::LocoFollowCamera => {
            lab.locomotion.follow_camera = !lab.locomotion.follow_camera;
            if lab.locomotion.follow_camera {
                lab.tools.flying = true;
            }
            lab.notice = if lab.locomotion.follow_camera {
                "Слежение камеры за выбранным шасси включено".into()
            } else {
                "Слежение камеры выключено · Home — общий вид".into()
            };
            Ok(false)
        }
        LabAction::LocoSwapUnit(slot) => swap_primary_unit(lab, slot),
        LabAction::LocoDamageLeg => {
            let Some(actor) = focused_unit_index(&lab.locomotion, &scene.sim) else {
                return Err("Нет юнита в сцене".into());
            };
            if let Some((leg, healthy)) = scene.sim.lab_buckle_next_leg(actor) {
                lab.locomotion.push_log(
                    scene.sim.tick,
                    "ПОВРЕЖД",
                    format!("Ю{}: подломлена нога L{} (осталось в строю: {healthy})", actor + 1, leg + 1),
                );
                lab.notice = format!(
                    "Юнит {}: подломлена нога №{} · активных опор: {healthy}",
                    actor + 1,
                    leg + 1
                );
            } else {
                return Err("У выбранного юнита нет целых шагающих ног".into());
            }
            Ok(false)
        }
        LabAction::LocoRepairLegs => {
            let Some(actor) = focused_unit_index(&lab.locomotion, &scene.sim) else {
                return Err("Нет юнита в сцене".into());
            };
            if scene.sim.lab_restore_legs(actor) {
                lab.locomotion
                    .push_log(scene.sim.tick, "РЕМОНТ", format!("Ю{}: все ноги восстановлены", actor + 1));
                lab.notice = format!("Юнит {}: все ноги восстановлены", actor + 1);
            } else {
                return Err("Выбранное шасси не имеет шагающих ног".into());
            }
            Ok(false)
        }
        LabAction::LocoShove(sign) => {
            let Some(actor) = focused_unit_index(&lab.locomotion, &scene.sim) else {
                return Err("Нет юнита в сцене".into());
            };
            if scene.sim.lab_shove_unit(actor, i32::from(sign)) {
                lab.locomotion.push_log(
                    scene.sim.tick,
                    "ТОЛЧОК",
                    format!(
                        "Ю{}: боковой импульс {} для проверки удержания равновесия",
                        actor + 1,
                        if sign > 0 { "влево" } else { "вправо" }
                    ),
                );
                lab.notice = "Приложен боковой импульс корпуса (shove)".into();
            }
            Ok(false)
        }
        LabAction::LocoKeepBaseline => {
            let msg = capture_baseline(lab, &scene.sim)?;
            lab.notice = msg;
            Ok(false)
        }
        _ => Ok(false),
    }
}

pub fn scoreboard_text(lab: &Laboratory, sim: &BlastRange) -> String {
    let s = &lab.locomotion;
    let Some(idx) = focused_unit_index(s, sim) else {
        return "В сцене пока нет юнитов. Откройте категорию «Проходимость» снизу или выберите шасси кнопкой выше.".into();
    };
    let u = &sim.units[idx];
    let focus_label = match s.focus_actor {
        Some(i) => format!("Юнит {} из {} · {}", i + 1, sim.units.len(), unit_short_name(u.kind)),
        None => format!("Авто (Юнит {} из {}) · {}", idx + 1, sim.units.len(), unit_short_name(u.kind)),
    };
    let tps = sim_core::TICKS_PER_SECOND as f64;
    let world_m = f64::from(voxel::unit::WORLD_MM) * 0.001;
    let elapsed_ticks = s
        .run_start_tick
        .map_or(lab.elapsed, |st| sim.tick.saturating_sub(st));
    let elapsed_s = elapsed_ticks as f64 / tps;
    let mean_us = if s.step_samples > 0 {
        s.sum_step_us as f64 / s.step_samples as f64
    } else {
        0.0
    };

    let Some(tr) = s.trackers.get(idx) else {
        return format!("{focus_label}\nРежим: {} · Скорость: {}\nНажмите «Пуск · F» для старта секундомера и замера тупняков.",
            s.mode_summary_label(), s.time_scale_label());
    };

    let status = if !u.status.alive {
        "УНИЧТОЖЕН".to_string()
    } else if let Some(at_tick) = tr.arrived_tick {
        format!("ДОШЁЛ за {:.2} с ({} тиков)", at_tick as f64 / tps, at_tick)
    } else if u.motion.destination.is_some() {
        let rem_m = u.motion.destination.map_or(0.0, |g| {
            (fx_f64(u.motion.pos[0]) - g[0] as f64).hypot(fx_f64(u.motion.pos[2]) - g[1] as f64)
                * world_m
        });
        format!("ИДЁТ К ЦЕЛИ · осталось {:.1} м (время {:.2} с)", rem_m, elapsed_s)
    } else {
        format!("ГОТОВ · время {:.2} с ({} тиков)", elapsed_s, elapsed_ticks)
    };

    let dist_m = tr.distance_u * world_m;
    let cur_spd_m_s = fx_f64(u.motion.drive.vel) * world_m;
    let avg_spd_m_s = if let Some(at_t) = tr.arrived_tick {
        dist_m / (at_t.max(1) as f64 / tps)
    } else if elapsed_s > 0.05 {
        dist_m / elapsed_s
    } else {
        0.0
    };
    let xcom_str = if tr.min_xcom_margin_mm.is_finite() {
        format!("{:+.0} мм", tr.min_xcom_margin_mm)
    } else {
        "н/д (гусеницы)".into()
    };
    let arrived_all = s.trackers.iter().filter(|t| t.arrived_tick.is_some()).count();
    let ordered_all = s.trackers.iter().filter(|t| t.goal.is_some()).count();
    let squad_line = if ordered_all > 1 {
        let total_stalls: u32 = s.trackers.iter().map(|t| t.stall_ticks).sum();
        format!("\nГруппа: дошли {arrived_all}/{ordered_all} · суммарно тупняков: {total_stalls}")
    } else {
        String::new()
    };

    format!(
        "{focus_label}\nКонтроллер: {} · Время: {}\nСтатус: {status}{squad_line}\nПройдено: {:.1} м · скорость сейчас {:.2} м/с (средн. {:.2} м/с)\nТупняки: {} тик. (окно {} · корпус {} · рельеф {} · разворот {} · путь {})\nОкно откл.: {} · обходы (esc): {} · перестр. пути: {} · контакты: {}\nСбои стоп: реверсы {} · телепорты {} · коротк. стойки {} · флипы голени {}\nМин. запас XcoM: {} · макс. крен: {:.1}° · тик симуляции: {:.0} мкс (пик {} мкс)",
        s.mode_summary_label(),
        s.time_scale_label(),
        dist_m,
        cur_spd_m_s,
        avg_spd_m_s,
        tr.stall_ticks,
        tr.stall_window,
        tr.stall_collision,
        tr.stall_terrain,
        tr.stall_pivot,
        tr.stall_route,
        tr.window_rejections,
        tr.escape_entries,
        tr.replans,
        tr.hull_contacts,
        tr.swing_reversals,
        tr.teleports,
        tr.short_stances,
        tr.shin_flips,
        xcom_str,
        tr.max_tilt_deg,
        mean_us,
        s.max_step_us
    )
}

pub fn baseline_comparison_text(lab: &Laboratory, sim: &BlastRange) -> String {
    let Some(a) = &lab.locomotion.baseline else {
        return "Эталон A не задан: проведите заезд (например в Классике), нажмите «Запомнить A», переключите на «Гибрид» и нажмите «Повторить · F5».".into();
    };
    let Some(idx) = focused_unit_index(&lab.locomotion, sim) else {
        return format!("Эталон A: {} · {}", a.unit_name, a.label);
    };
    let Some(tr) = lab.locomotion.trackers.get(idx) else {
        return format!("Эталон A: {} · {}", a.unit_name, a.label);
    };
    let tps = sim_core::TICKS_PER_SECOND as f64;
    let a_ticks = a.arrived_tick.unwrap_or(a.elapsed_ticks);
    let b_ticks = tr.arrived_tick.unwrap_or_else(|| {
        lab.locomotion
            .run_start_tick
            .map_or(lab.elapsed, |st| sim.tick.saturating_sub(st))
    });
    let dt_s = (b_ticks as f64 - a_ticks as f64) / tps;
    let d_stall = tr.stall_ticks as i64 - a.stall_ticks as i64;
    let d_win = tr.window_rejections as i64 - a.window_rejections as i64;
    let d_esc = tr.escape_entries as i64 - a.escape_entries as i64;
    let b_us = if lab.locomotion.step_samples > 0 {
        lab.locomotion.sum_step_us as f64 / lab.locomotion.step_samples as f64
    } else {
        0.0
    };
    let b_dist_m = tr.distance_u * f64::from(voxel::unit::WORLD_MM) * 0.001;
    let b_xcom = if tr.min_xcom_margin_mm.is_finite() {
        tr.min_xcom_margin_mm
    } else {
        0.0
    };
    let d_rev = tr.swing_reversals as i64 - a.swing_reversals as i64;
    let d_tp = tr.teleports as i64 - a.teleports as i64;
    format!(
        "A ({}): {} · {} ({:.2} с, {:.1} м, тупн. {}, откл. {}, XcoM {:+.0} мм, {:.0} мкс)\nB − A: время {:+.2} с · путь {:+.1} м · тупняки {:+} · откл. {:+} · обходы {:+} · реверсы/рывки {:+}/{:+} · XcoM {:+.0} мм · тик {:+.0} мкс",
        a.experiment,
        a.unit_name,
        a.label,
        a_ticks as f64 / tps,
        a.distance_m,
        a.stall_ticks,
        a.window_rejections,
        a.min_xcom_mm,
        a.mean_step_us,
        dt_s,
        b_dist_m - a.distance_m,
        d_stall,
        d_win,
        d_esc,
        d_rev,
        d_tp,
        b_xcom - a.min_xcom_mm,
        b_us - a.mean_step_us
    )
}

pub fn hud_banner_text(lab: &Laboratory, sim: &BlastRange) -> String {
    let s = &lab.locomotion;
    let Some(idx) = focused_unit_index(s, sim) else {
        return format!("{} · ожидание юнита", s.mode_summary_label());
    };
    let u = &sim.units[idx];
    let tps = sim_core::TICKS_PER_SECOND as f64;
    let world_m = f64::from(voxel::unit::WORLD_MM) * 0.001;
    let elapsed_s = s
        .run_start_tick
        .map_or(lab.elapsed, |st| sim.tick.saturating_sub(st)) as f64
        / tps;
    let live_xcom = unit_xcom_and_hull(u)
        .3
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".into(), |v| format!("{v:+.0} мм"));
    let (dist_m, stalls, win_rej) = if let Some(tr) = s.trackers.get(idx) {
        (tr.distance_u * world_m, tr.stall_ticks, tr.window_rejections)
    } else {
        (0.0, 0, 0)
    };
    let speed_m_s = fx_f64(u.motion.drive.vel.abs()) * world_m;
    let mut ml_line = String::new();
    if let Some(at) = u.motion.anchor_trace() {
        let ml = &at.ml;
        if ml.limp.active {
            ml_line.push_str(&format!(
                "LimpHead: ног {}/{}, подъём ×{:.2} · ",
                ml.limp.healthy_legs,
                ml.limp.healthy_legs + ml.limp.damaged_legs,
                fx_f64(ml.limp.lift_mult)
            ));
        }
        if ml.nav.sampled {
            if ml.nav.active {
                ml_line.push_str(&format!(
                    "Nav 3×5: руль {:+.1}°, ход {:.0}%",
                    angle_deg(ml.nav.steer_yaw_delta),
                    fx_f64(ml.nav.speed_scale) * 100.0
                ));
            } else {
                ml_line.push_str("Nav 3×5: чистая полоса");
            }
        }
        if ml.motor.support_window {
            if !ml_line.is_empty() {
                ml_line.push_str(" · ");
            }
            if ml.motor.nominal_accepted {
                ml_line.push_str("Motor: 1-я проба ОК");
            } else {
                ml_line.push_str(&format!(
                    "Motor: {} ({} проб)",
                    trial_tag_label(ml.motor.selected_tag),
                    ml.motor.trials_built
                ));
            }
        }
    }
    if ml_line.is_empty() {
        ml_line.push_str("Нажмите F (Пуск) или Тик для пошагового разбора опоры");
    }
    format!(
        "{} · {} · время {:.2} с · путь {:.1} м · скор. {:.1} м/с\nТупняков: {} · откл. окна: {} · запас XcoM: {} · темп {}\n{}",
        unit_short_name(u.kind),
        s.mode_summary_label(),
        elapsed_s,
        dist_m,
        speed_m_s,
        stalls,
        win_rej,
        live_xcom,
        s.time_scale_label(),
        ml_line
    )
}

pub fn ml_inspector_text(lab: &Laboratory, sim: &BlastRange) -> String {
    let s = &lab.locomotion;
    let Some(idx) = focused_unit_index(s, sim) else {
        return "Нет активного юнита для инспекции.".into();
    };
    let u = &sim.units[idx];
    let m = &u.motion;
    let (hunt_on, coarse_on, blocked_ticks) = m.search_pending();
    let mut out = String::with_capacity(1024);

    out.push_str(&format!(
        "Маршрут: узлов {}/{} · поиск A*: {} · блок {} тик.\n",
        m.cursor.min(m.path.len()),
        m.path.len(),
        if coarse_on {
            "Coarse + локальный"
        } else if hunt_on {
            "локальный Hunt"
        } else {
            "свободен"
        },
        blocked_ticks
    ));

    if let Some(at) = m.anchor_trace() {
        let ml = &at.ml;
        // NavHead
        if ml.nav.sampled {
            let n_nb = ml.nav.neighbors.iter().filter(|n| n.valid).count();
            if ml.nav.active {
                out.push_str(&format!(
                    "• NavHead 3×5: АКТИВЕН · доворот {:+.1}° ({}) · ход {:.0}% · соседей {n_nb}\n",
                    angle_deg(ml.nav.steer_yaw_delta),
                    if ml.nav.steer_applied { "применён" } else { "удержан коридором" },
                    fx_f64(ml.nav.speed_scale) * 100.0
                ));
            } else {
                out.push_str(&format!(
                    "• NavHead 3×5: прозрачен ({}) · преграда: {} · соседей {n_nb}\n",
                    if !ml.nav.evaluated { "выкл" } else { "чистая полоса" },
                    if ml.nav.any_hazard { "да" } else { "нет" }
                ));
            }
        } else {
            out.push_str("• NavHead 3×5: ожидание хода шагающего шасси\n");
        }

        // MotorHead
        if ml.motor.support_window {
            if ml.motor.nominal_accepted {
                out.push_str(&format!(
                    "• MotorHead: номинальный шаг принят с 1-й пробы (Rim {}/{})\n",
                    ml.motor.rim_evals_used, ml.motor.rim_evals_budget
                ));
            } else {
                out.push_str(&format!(
                    "• MotorHead: {} · отказ {} -> {} (проб {}, откл. {}, лимит окна {}/{})\n",
                    if ml.motor.evaluated { "ML-отбор" } else { "классика" },
                    ml.motor.first_refusal.unwrap_or("-"),
                    trial_tag_label(ml.motor.selected_tag),
                    ml.motor.trials_built,
                    ml.motor.trials_rejected,
                    ml.motor.nom_cap,
                    ml.motor.veer_cap
                ));
            }
        } else if m.rigs().is_empty() {
            out.push_str("• Привод: гусеничная подвеска (4 угловые опоры)\n");
        }

        // FootholdHead + LimpHead
        if ml.foothold.calls > 0 {
            out.push_str(&format!(
                "• FootholdHead: {} вызовов RimTable ({} кандидатов, ранг #{})\n",
                ml.foothold.calls,
                ml.foothold.candidates_scored,
                ml.foothold.chosen_rank + 1
            ));
        }
        if ml.limp.active {
            out.push_str(&format!(
                "• LimpHead: АКТИВЕН (целых ног {}/{}, ход {:.0}%, подъём ×{:.2})\n",
                ml.limp.healthy_legs,
                ml.limp.healthy_legs + ml.limp.damaged_legs,
                fx_f64(ml.limp.speed_scale) * 100.0,
                fx_f64(ml.limp.lift_mult)
            ));
        }
    }

    // Per-leg compact status bar
    if !m.rigs().is_empty() {
        out.push_str("Опоры ног: ");
        for i in 0..m.rigs().len() {
            if i > 0 {
                out.push_str(" · ");
            }
            if m.legs_lost[i] {
                out.push_str(&format!("L{}:НЕТ", i + 1));
            } else if m.legs_buckled[i] {
                out.push_str(&format!("L{}:СЛОМ", i + 1));
            } else if let Some((_, _, prog, _)) = m.feet[i].swing_state() {
                out.push_str(&format!("L{}:мах {:.0}%", i + 1, fx_f64(prog) * 100.0));
            } else {
                let r = match m.feet[i].support.readiness {
                    Readiness::Ready => "ОК",
                    Readiness::Pending => "ЖДЁТ",
                    Readiness::Rejected => "ОТКАЗ",
                };
                out.push_str(&format!(
                    "L{}:{r}({}т)",
                    i + 1,
                    m.feet[i].stance_age_ticks()
                ));
            }
        }
        out.push('\n');
    }

    out.push_str("\nЖурнал срабатываний ML и опоры:");
    if s.log.is_empty() {
        out.push_str("\n  (пока нет особых событий — запустите заезд F или замедлите до 0.1×)");
    } else {
        for entry in s.log.iter().take(10) {
            out.push_str(&format!("\n[т.{:04}] [{}] {}", entry.tick, entry.tag, entry.text));
        }
    }
    out
}

pub fn ideal_camera_frame(u: &RangeUnit) -> (Vec3, Vec3) {
    walker_camera_frame(u, true)
}

fn walker_camera_frame(u: &RangeUnit, look_ahead: bool) -> (Vec3, Vec3) {
    let (full_half, _, height, head) = u.motion.obstacle_footprint(&u.body);
    let r = fx_f32(full_half[0]).max(fx_f32(full_half[1])).max(26.0);
    let h = fx_f32(height).max(16.0);
    let mut centre = Vec3::new(
        fx_f32(u.motion.pos[0]),
        fx_f32(u.motion.pos[1]) + h * 0.34,
        fx_f32(u.motion.pos[2]),
    );
    if look_ahead {
        let rad = (head as f32) * std::f32::consts::TAU / (fx::angle::FULL as f32);
        centre += Vec3::new(rad.cos(), 0.0, rad.sin()) * (r * 0.28 + 8.0);
    }
    let offset = Vec3::new(-(r * 1.65 + 34.0), r * 1.22 + h * 0.38 + 20.0, r * 1.75 + 38.0);
    (centre + offset, centre)
}

fn follow_support_camera(
    (previous, previous_height): (Transform, f32),
    (target, height): (Transform, f32),
    delta_secs: f32,
) -> (Transform, f32) {
    let ease = 1. - (-8. * delta_secs).exp();
    let mut translation = previous.translation.lerp(target.translation, ease);
    let vertical_delta = target.translation.y - previous.translation.y;
    // Let the walker bob in the shot while the camera follows changes in terrain height.
    let dead_zone = height * 0.04;
    translation.y = previous.translation.y
        + (vertical_delta - vertical_delta.clamp(-dead_zone, dead_zone)) * ease;
    (
        Transform::from_translation(translation).with_rotation(previous.rotation.slerp(target.rotation, ease)),
        previous_height + (height - previous_height) * ease,
    )
}

fn support_camera_target(walker: &RangeUnit) -> (Transform, f32) {
    let (eye, centre) = walker_camera_frame(walker, false);
    let target = Transform::from_translation(eye).looking_at(centre, Vec3::Y);
    let height = (eye - centre).length() * 0.78;
    // Keep room around the feet for the playback and decision text.
    (target.with_translation(eye - *target.up() * (height * 0.075)), height)
}

pub fn update_camera(mut lab: ResMut<Laboratory>, scene: Res<Scene>, time: Res<Time>) {
    if lab.watching_training_replay() {
        let watch = &mut lab.training_watch;
        if !watch.show_supports {
            if watch.support_camera.is_some() {
                watch.support_camera = None;
            }
            return;
        }
        let walker = training_walker(&scene.sim).map(|i| &scene.sim.units[i]);
        watch.set_support_leg_count(walker.map_or(0, |walker| walker.motion.rigs().len()));
        if let Some(walker) = walker {
            if watch.support_camera_locked && watch.support_camera.is_some() {
                return;
            }
            let target = support_camera_target(walker);
            watch.support_camera = Some(follow_support_camera(
                watch.support_camera.unwrap_or(target), target, time.delta_secs(),
            ));
        }
        return;
    }
    if !lab.active() || !lab.locomotion.follow_camera {
        return;
    }
    if let Some(idx) = focused_unit_index(&lab.locomotion, &scene.sim) {
        if let Some(u) = scene.sim.units.get(idx) {
            let (default_eye, centre) = ideal_camera_frame(u);
            let default_dist = (default_eye - centre).length();
            let cam_pos = lab.tools.camera.map_or(default_eye, |c| {
                let offset = c.translation - centre;
                let dist = offset.length().clamp(default_dist * 0.45, default_dist * 2.2);
                centre + offset.normalize_or_zero() * dist
            });
            lab.tools.camera = Some(Transform::from_translation(cam_pos).looking_at(centre, Vec3::Y));
        }
    }
}

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct ReplaySupportMarkers;

pub(super) const CONTACT_RING_INK: Color = Color::srgb(0.18, 0.96, 0.52);
pub(super) const SWING_ARC_INK: Color = Color::srgb(0.35, 0.92, 1.0);
pub(super) const STEP_GOAL_INK: Color = Color::srgb(1.0, 0.65, 0.19);
pub(super) const REJECTED_STEP_INK: Color = Color::srgb(1.0, 0.27, 0.19);

pub fn register_support_markers(app: &mut App) {
    app.init_gizmo_group::<ReplaySupportMarkers>();
    let mut store = app.world_mut().resource_mut::<GizmoConfigStore>();
    let (style, _) = store.config_mut::<ReplaySupportMarkers>();
    style.depth_bias = -1.;
    style.line.width = 4.;
}

fn support_ring(markers: &mut Gizmos<ReplaySupportMarkers>, point: Vec3, radius: f32, ink: Color) {
    markers.circle(
        Isometry3d::new(point, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        radius,
        ink,
    ).resolution(16);
}

fn landing_marker(
    markers: &mut Gizmos<ReplaySupportMarkers>,
    point: Vec3,
    camera: Transform,
    rejected: bool,
    focused: bool,
) {
    let (height, radius, ink) = match (rejected, focused) {
        (true, true) => (10.5, 3.6, REJECTED_STEP_INK),
        (true, false) => (8., 2.6, REJECTED_STEP_INK),
        (false, true) => (3.8, 2.1, STEP_GOAL_INK),
        (false, false) => (2.8, 1.4, STEP_GOAL_INK.with_alpha(0.85)),
    };
    let top = point + Vec3::Y * height;
    let x = *camera.right() * radius;
    let y = *camera.up() * radius;
    support_ring(markers, point, radius * 0.65, ink);
    markers.line(point, top, ink.with_alpha(0.7));
    if rejected {
        markers.line(top - x - y, top + x + y, ink);
        markers.line(top - x + y, top + x - y, ink);
    } else {
        markers.linestrip([top + y, top + x, top - y, top - x, top + y], ink);
    }
}

pub fn draw_gizmos(
    lab: Res<Laboratory>,
    scene: Res<Scene>,
    mut gizmos: Gizmos,
    mut support_markers: Gizmos<ReplaySupportMarkers>,
) {
    let replay = lab.watching_training_replay();
    let active = if replay { lab.training_watch.show_supports } else { lab.locomotion.any_xray() };
    if !lab.active() || !active {
        return;
    }

    let focused = if replay {
        training_walker(&scene.sim)
    } else {
        focused_unit_index(&lab.locomotion, &scene.sim)
    };
    let show_skeleton = replay || lab.locomotion.xray_skeleton;
    let show_support = replay || lab.locomotion.xray_support;
    let show_sensors = !replay && lab.locomotion.xray_sensors;
    let show_bounds = !replay && lab.locomotion.xray_bounds_path;
    let only_focus = if replay { None } else { lab.locomotion.focus_actor };

    for (idx, u) in scene.sim.units.iter().enumerate() {
        if !u.status.alive || replay && u.motion.rigs().is_empty() {
            continue;
        }
        if let Some(sel) = only_focus {
            if sel != idx {
                continue;
            }
        }
        let is_primary = focused == Some(idx);
        let pinned = if replay && is_primary { lab.training_watch.support_leg } else { None };
        let marker_camera = (replay && is_primary).then(|| lab.training_watch.support_camera
            .map_or_else(|| support_camera_target(u).0, |(camera, _)| camera));
        let viewed_event = if replay && lab.training_watch.step_review.actor == Some(idx) {
            lab.training_watch.step_review.event_at_for(scene.sim.tick, pinned).map(|(_, event)| event)
        } else {
            None
        };
        let m = &u.motion;
        let root = m.frame(&u.body);
        let pos = Vec3::new(fx_f32(m.pos[0]), fx_f32(m.pos[1]), fx_f32(m.pos[2]));
        let pelvis = Vec3::new(fx_f32(m.pos[0]), fx_f32(m.hull.y), fx_f32(m.pos[2]));

        // 1. Bounds & Planned Route
        if show_bounds {
            let (full_half, eff_half, height, obs_head) = m.obstacle_footprint(&u.body);
            let yaw = -(obs_head as f32) * std::f32::consts::TAU / (fx::angle::FULL as f32);
            let rot = Quat::from_rotation_y(yaw);
            let h = fx_f32(height).max(4.0);
            let full_scale = Vec3::new(fx_f32(full_half[0]) * 2.0, h, fx_f32(full_half[1]) * 2.0);
            gizmos.cube(
                Transform::from_translation(pos + Vec3::Y * (h * 0.5))
                    .with_rotation(rot)
                    .with_scale(full_scale),
                Color::srgba(0.25, 0.78, 1.0, if is_primary { 0.55 } else { 0.25 }),
            );
            if eff_half != full_half {
                let eff_scale = Vec3::new(fx_f32(eff_half[0]) * 2.0, h * 0.85, fx_f32(eff_half[1]) * 2.0);
                gizmos.cube(
                    Transform::from_translation(pos + Vec3::Y * (h * 0.45))
                        .with_rotation(rot)
                        .with_scale(eff_scale),
                    Color::srgba(1.0, 0.72, 0.18, 0.75),
                );
            }

            if !m.path.is_empty() {
                let cur_idx = m.cursor.min(m.path.len().saturating_sub(1));
                let mut prev_pt = Vec3::new(pos.x, pos.y + 0.6, pos.z);
                for (pi, wp) in m.path.iter().enumerate().skip(cur_idx) {
                    let wy = scene
                        .sim
                        .world
                        .column_ceiling(
                            wp[0].clamp(0, scene.sim.world.nx as i32 - 1) as u32,
                            wp[1].clamp(0, scene.sim.world.nz as i32 - 1) as u32,
                        ) as f32
                        + 0.6;
                    let next_pt = Vec3::new(wp[0] as f32 + 0.5, wy, wp[1] as f32 + 0.5);
                    let col = if pi == cur_idx {
                        Color::srgb(0.2, 1.0, 0.85)
                    } else {
                        Color::srgba(0.2, 0.75, 1.0, 0.65)
                    };
                    gizmos.line(prev_pt, next_pt, col);
                    gizmos.sphere(Isometry3d::from_translation(next_pt), if pi == cur_idx { 0.9 } else { 0.45 }, col);
                    prev_pt = next_pt;
                }
            }
            if let Some(dest) = m.destination {
                let gy = scene
                    .sim
                    .world
                    .column_ceiling(
                        dest[0].clamp(0, scene.sim.world.nx as i32 - 1) as u32,
                        dest[1].clamp(0, scene.sim.world.nz as i32 - 1) as u32,
                    ) as f32;
                let flag_lo = Vec3::new(dest[0] as f32 + 0.5, gy, dest[1] as f32 + 0.5);
                gizmos.line(flag_lo, flag_lo + Vec3::Y * 14.0, Color::srgb(0.25, 1.0, 0.45));
                gizmos.sphere(
                    Isometry3d::from_translation(flag_lo + Vec3::Y * 14.0),
                    1.6,
                    Color::srgb(0.25, 1.0, 0.45),
                );
            }
        }

        // 2. 3D Skeleton, IK Joints, Swing Arcs & RimTable Foothold Candidates
        if show_skeleton {
            gizmos.sphere(
                Isometry3d::from_translation(pelvis),
                1.1,
                Color::srgb(0.95, 0.95, 1.0),
            );
            for (li, rig) in m.rigs().iter().enumerate() {
                let lost = m.legs_lost[li];
                let buckled = m.legs_buckled[li];
                let f = &m.feet[li];
                let c = f.contact.unwrap_or_default();
                let (hip_w, knee_w, ankle_w, pole_w) = rig.world_joints(&root, &c);
                let hip = v3_vec3(hip_w);
                let knee = v3_vec3(knee_w);
                let ankle = v3_vec3(ankle_w);
                let pole = v3_vec3(pole_w);
                let subdued = pinned.is_some_and(|selected| selected != li);

                let leg_col = if lost {
                    Color::srgba(0.45, 0.45, 0.50, 0.5)
                } else if buckled {
                    Color::srgb(0.95, 0.20, 0.85)
                } else if !f.planted() {
                    match f.support.readiness {
                        Readiness::Rejected => Color::srgb(1.0, 0.25, 0.20),
                        _ => Color::srgb(0.30, 0.88, 1.0),
                    }
                } else {
                    match f.support.readiness {
                        Readiness::Ready => Color::srgb(0.20, 0.95, 0.42),
                        Readiness::Pending => Color::srgb(1.0, 0.78, 0.18),
                        Readiness::Rejected => Color::srgb(1.0, 0.22, 0.22),
                    }
                };

                let leg_col = if subdued { leg_col.with_alpha(0.27) } else { leg_col };
                let outline_alpha = if subdued { 0.18 } else { 0.65 };
                gizmos.line(pelvis, hip, Color::srgba(0.82, 0.88, 0.96, outline_alpha));
                gizmos.line(hip, knee, leg_col);
                gizmos.line(knee, ankle, leg_col);
                // Knee pole indicator
                if !lost && !subdued {
                    gizmos.line(knee, knee.lerp(pole, 0.35), Color::srgba(1.0, 0.9, 0.3, 0.45));
                }
                gizmos.sphere(Isometry3d::from_translation(hip), 0.65, leg_col);
                gizmos.sphere(Isometry3d::from_translation(knee), 0.85,
                    Color::srgba(1.0, 0.92, 0.35, if subdued { 0.30 } else { 1.0 }));
                gizmos.sphere(Isometry3d::from_translation(ankle), 0.75, leg_col);
                if let Some(camera) = marker_camera.filter(|_| !lost && f.contact.is_some()
                    && (pinned == Some(li) || viewed_event.is_some_and(|event| event.leg == li))) {
                    let marker_radius = if pinned == Some(li) { 2.2 } else { 1.22 };
                    support_markers.circle(Isometry3d::new(ankle, camera.rotation), marker_radius, Color::WHITE)
                        .resolution(16);
                }

                // Sole probes on ground
                if !lost && !buckled && !subdued {
                    if let Some(contact) = f.contact.filter(|_| marker_camera.is_some() && f.ready()) {
                        let point = v3_vec3(contact.pos);
                        support_ring(&mut support_markers, point, if pinned.is_some() { 2.2 } else { 1.7 },
                                     CONTACT_RING_INK.with_alpha(0.86));
                    }
                    for sp in rig.sole_world_probes(&c) {
                        let p = v3_vec3(sp) + Vec3::Y * 0.12;
                        gizmos.cross(p, 0.42, leg_col);
                    }
                }

                // Swing trajectory arc (`from -> goal` with clearance apex)
                if !lost && !buckled && !subdued {
                    if let Some((from_c, goal_c, _prog, clr)) = f.swing_state() {
                        let p0 = v3_vec3(from_c.pos);
                        let p1 = v3_vec3(goal_c.pos);
                        let lift_h = fx_f32(clr).max(1.5);
                        let mut prev_arc = p0;
                        for seg in 1..=10 {
                            let t = seg as f32 / 10.0;
                            let base_p = p0.lerp(p1, t);
                            let arch = 4.0 * t * (1.0 - t) * lift_h;
                            let cur_arc = base_p + Vec3::Y * arch;
                            gizmos.line(prev_arc, cur_arc, SWING_ARC_INK.with_alpha(0.85));
                            prev_arc = cur_arc;
                        }
                        if let Some(camera) = marker_camera {
                            landing_marker(&mut support_markers, p1, camera, false, pinned.is_some());
                        } else {
                            gizmos.sphere(
                                Isometry3d::from_translation(p1 + Vec3::Y * 0.2),
                                0.7,
                                Color::srgb(1.0, 0.55, 0.15),
                            );
                        }
                    }
                }
            }

            // FootholdHead RimTable candidates for primary walker
            if is_primary {
                if let Some((event, camera)) = viewed_event.filter(|event| rejected_goal(event.reason)).zip(marker_camera) {
                    landing_marker(&mut support_markers, v3_vec3(event.proposed.pos), camera, true, pinned.is_some());
                }
                let foothold = if replay && pinned.is_none() && lab.training_watch.step_review.actor == Some(idx) {
                    lab.training_watch.step_review.foothold_at(scene.sim.tick).map(|(_, foothold)| foothold)
                } else if replay {
                    None
                } else {
                    m.anchor_trace().map(|trace| trace.ml.foothold)
                };
                if let Some(fh) = foothold {
                    if !replay {
                        for &candidate in &fh.candidate_pts[..usize::from(fh.candidate_len)] {
                            let pt = v3_vec3(candidate) + Vec3::Y * 0.35;
                            gizmos.cross(pt, 0.55, Color::srgba(1.0, 0.80, 0.25, 0.75));
                        }
                    }
                    if let Some(ch) = fh.chosen {
                        let pt = v3_vec3(ch) + Vec3::Y * 0.45;
                        gizmos.sphere(
                            Isometry3d::from_translation(pt),
                            0.85,
                            Color::srgb(1.0, 0.95, 0.20),
                        );
                    }
                    if replay {
                        if let Some(FootholdComparison::Different { without_model: Some(point) }) = fh.comparison {
                            gizmos.sphere(Isometry3d::from_translation(v3_vec3(point) + Vec3::Y * 0.45),
                                0.85, Color::srgb(0.94, 0.97, 1.0));
                        }
                    }
                }
            }
        }

        // 3. Support Polygon, CoM & Dynamic Capture Point (XcoM)
        if show_support {
            let (com_d, xcom_d, ready_3d, margin_opt) = unit_xcom_and_hull(u);
            let ground_y = pos.y + 0.28;
            let com_proj = Vec3::new(com_d[0] as f32, ground_y, com_d[2] as f32);
            let xcom_proj = Vec3::new(xcom_d[0] as f32, ground_y + 0.08, xcom_d[2] as f32);

            if ready_3d.len() >= 2 {
                let pts_2d: Vec<[f64; 2]> = ready_3d.iter().map(|p| [p[0], p[2]]).collect();
                let hull_2d = convex_hull_2d(pts_2d);
                let poly_col = if margin_opt.is_some_and(|mm| mm < 0.0) {
                    Color::srgb(1.0, 0.30, 0.22)
                } else {
                    Color::srgb(0.18, 0.96, 0.52)
                };
                for i in 0..hull_2d.len() {
                    let a = hull_2d[i];
                    let b = hull_2d[(i + 1) % hull_2d.len()];
                    let pa = Vec3::new(a[0] as f32, ground_y + 0.15, a[1] as f32);
                    let pb = Vec3::new(b[0] as f32, ground_y + 0.15, b[1] as f32);
                    gizmos.line(pa, pb, poly_col);
                }
            } else if m.rigs().is_empty() {
                // Tracked 4-corner suspension floors
                for (ci, &fy) in m.floors.iter().enumerate() {
                    let sx = if ci < 2 { 1.0 } else { -1.0 } * 3.0;
                    let sz = if ci % 2 == 0 { 1.0 } else { -1.0 } * 2.5;
                    let yaw = -(m.drive.head as f32) * std::f32::consts::TAU / (fx::angle::FULL as f32);
                    let p = Vec3::new(pos.x, fx_f32(fy) + 0.25, pos.z)
                        + Quat::from_rotation_y(yaw) * Vec3::new(sx, 0.0, sz);
                    gizmos.sphere(Isometry3d::from_translation(p), 0.65, Color::srgb(0.2, 0.95, 0.55));
                }
            }

            // CoM plumb line (white/cyan) & XcoM capture vector (gold/red)
            gizmos.line(pelvis, com_proj, Color::srgba(0.85, 0.95, 1.0, 0.8));
            gizmos.sphere(Isometry3d::from_translation(com_proj), 0.85, Color::srgb(0.85, 0.95, 1.0));
            let xcom_col = if margin_opt.is_some_and(|mm| mm < 0.0) {
                Color::srgb(1.0, 0.25, 0.20)
            } else {
                Color::srgb(1.0, 0.82, 0.18)
            };
            gizmos.line(com_proj, xcom_proj, xcom_col);
            gizmos.cross(xcom_proj, 1.15, xcom_col);
        }

        // 4. NavHead 3x5 Exteroceptive Sensor Grid, NeighborEye Rays & Steering Arrows
        if show_sensors {
            if let Some(at) = m.anchor_trace() {
                let nav = &at.ml.nav;
                if nav.sampled {
                    for r in 0..3 {
                        for c in 0..5 {
                            let [wx, wz] = nav.probe_xz[r][c];
                            let dh = nav.dh_grid[r][c];
                            let base_y = nav.floor_y as f32;
                            let top_y = (nav.floor_y + dh) as f32;
                            let p_lo = Vec3::new(wx as f32 + 0.5, base_y + 0.15, wz as f32 + 0.5);
                            let p_hi = Vec3::new(wx as f32 + 0.5, top_y + 0.35, wz as f32 + 0.5);
                            let col = if dh.abs() <= 1 {
                                Color::srgba(0.22, 0.90, 0.55, 0.55)
                            } else if dh.abs() <= m.step.max(4) {
                                Color::srgb(1.0, 0.80, 0.20)
                            } else {
                                Color::srgb(1.0, 0.24, 0.20)
                            };
                            gizmos.line(p_lo, p_hi, col);
                            gizmos.sphere(
                                Isometry3d::from_translation(p_hi),
                                if c == 2 { 0.58 } else { 0.38 },
                                col,
                            );
                        }
                    }

                    // NeighborEye tracking rays (`3x4`)
                    for nb in &nav.neighbors {
                        if !nb.valid {
                            continue;
                        }
                        let nb_p = Vec3::new(fx_f32(nb.world_pos[0]), pelvis.y, fx_f32(nb.world_pos[1]));
                        let closing_col = if nb.closing_vx > 12 {
                            Color::srgb(1.0, 0.35, 0.20)
                        } else {
                            Color::srgb(1.0, 0.78, 0.25)
                        };
                        gizmos.line(pelvis + Vec3::Y * 1.5, nb_p + Vec3::Y * 1.5, closing_col);
                        gizmos.sphere(Isometry3d::from_translation(nb_p + Vec3::Y * 1.5), 1.2, closing_col);
                    }

                    // Classical `raw_want` arrow (cyan) vs `NavHead` `steered_want` arrow (gold/lime)
                    let arrow_origin = pelvis + Vec3::Y * 3.2;
                    let dir_of = |ang: i32| -> Vec3 {
                        let rad = (ang as f32) * std::f32::consts::TAU / (fx::angle::FULL as f32);
                        Vec3::new(rad.cos(), 0.0, rad.sin())
                    };
                    let raw_end = arrow_origin + dir_of(nav.raw_want) * 14.0;
                    gizmos.arrow(arrow_origin, raw_end, Color::srgba(0.30, 0.85, 1.0, 0.85));
                    if nav.active {
                        let ml_end = arrow_origin
                            + Vec3::Y * 0.5
                            + dir_of(nav.steered_want) * (16.0 * fx_f32(nav.speed_scale).clamp(0.4, 1.1));
                        gizmos.arrow(
                            arrow_origin + Vec3::Y * 0.5,
                            ml_end,
                            Color::srgb(1.0, 0.88, 0.18),
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_support_event_belongs_to_the_selected_leg() {
        let mut review = StepReview { leg_events: vec![None; 2], ..default() };
        let event = |leg, reason| AnchorEvent {
            leg, reason, before: None, proposed: default(), after: None,
            planted_before: false, planted_after: false,
        };
        review.record_event(10, event(1, AnchorReason::LandingRejected));
        review.record_event(10, event(1, AnchorReason::LiftPhase));
        review.record_event(11, event(0, AnchorReason::SupportReady));
        let selected = review.event_at_for(12, Some(0)).unwrap();
        assert_eq!((selected.0, selected.1.leg, selected.1.reason), (11, 0, AnchorReason::SupportReady));
        assert_eq!(review.event_at_for(12, Some(1)).unwrap().1.reason, AnchorReason::LandingRejected);
        assert_eq!(review.event_at_for(12, None).unwrap().1.leg, 1);
        assert!(review.event_at_for(12, Some(2)).is_none());
        assert!(review.event_at_for(41, Some(1)).is_none());
    }

    #[test]
    fn support_camera_tracks_the_walker_without_chasing_a_step_or_turn() {
        let mut lab = Laboratory::new(true);
        let index = lab.experiments.iter().position(|experiment| experiment.id == "walk-boulders").unwrap();
        experiments::select(&mut lab, index).unwrap();
        let (mut sim, _) = lab.prepare().unwrap();
        let walker = &mut sim.units[0];
        let (initial, height) = support_camera_target(walker);
        let normal = ideal_camera_frame(walker);
        walker.motion.drive.head += fx::angle::QUARTER;
        assert_eq!(support_camera_target(walker), (initial, height));
        assert_ne!(ideal_camera_frame(walker), normal);

        let eye = initial.translation;
        let bob = initial.with_translation(eye + Vec3::new(30., height * 0.035, 0.));
        let (held, _) = follow_support_camera((initial, height), (bob, height), 1. / 30.);
        assert_eq!(held.translation.y, initial.translation.y);
        assert!(held.translation.x > initial.translation.x && held.translation.x < bob.translation.x);

        let hill = initial.with_translation(eye + Vec3::Y * height * 0.15);
        let mut camera = (initial, height);
        for _ in 0..60 {
            camera = follow_support_camera(camera, (hill, height), 1. / 60.);
        }
        assert!(camera.0.translation.y > initial.translation.y + height * 0.1);
        assert!((hill.translation.y - camera.0.translation.y - height * 0.04).abs() < 0.03);
    }

    #[test]
    fn all_traversal_obstacle_courses_load_launch_and_populate_ml_xray_telemetry() {
        let mut lab = Laboratory::new(true);
        let walk_indices: Vec<usize> = lab
            .experiments
            .iter()
            .enumerate()
            .filter(|(_, e)| is_traversal_experiment(&e.id))
            .map(|(i, _)| i)
            .collect();
        assert!(
            walk_indices.len() >= 11,
            "expected traversal + 10 walk-* scenarios, got {}",
            walk_indices.len()
        );

        for &idx in &walk_indices {
            experiments::select(&mut lab, idx).unwrap();
            assert_eq!(lab.ui.tab, TAB_LOCOMOTION);
            assert!(lab.locomotion.any_xray());
            let (mut sim, _) = lab.prepare().unwrap();
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            experiments::launch(lab.constructor.experiment.as_ref().unwrap(), &mut sim).unwrap();
            for _ in 0..8 {
                before_tick(&mut lab, &mut sim);
                sim.step();
                after_tick(&mut lab, &sim, 120);
            }
            let board = scoreboard_text(&lab, &sim);
            let ml_text = ml_inspector_text(&lab, &sim);
            assert!(board.contains("Контроллер:"));
            assert!(ml_text.contains("Маршрут:"));
        }
    }

    #[test]
    fn unit_swapper_live_ml_controls_limp_buckling_and_baseline_ab_work_cleanly() {
        let mut lab = Laboratory::new(true);
        let idx = lab
            .experiments
            .iter()
            .position(|e| e.id == "walk-boulders")
            .unwrap();
        experiments::select(&mut lab, idx).unwrap();

        // Verify all 10 unit chassis can be swapped onto the obstacle course
        for slot in 0..(CHASSIS_ROSTER.len() as u8) {
            assert!(
                swap_primary_unit(&mut lab, slot).unwrap(),
                "slot {slot} failed swap"
            );
            let (sim, _) = lab.prepare().unwrap();
            assert_eq!(sim.units[0].kind, CHASSIS_ROSTER[slot as usize].0);
        }

        // Swap back to Spider (slot 3), run Classical baseline A, then switch to Hybrid B
        swap_primary_unit(&mut lab, 3).unwrap();
        let (sim, edit) = lab.prepare().unwrap();
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        let mut scene = app.world_mut().remove_resource::<Scene>().unwrap();
        let mut edit = app.world_mut().remove_resource::<Workshop>().unwrap();
        scene.sim.set_physics_workers(1);
        scene.sim.set_navigation_workers(1);

        action(&mut lab, LabAction::TimeScale(100), &mut scene, &mut edit).unwrap();
        assert_eq!(lab.time_scale_label(), "0.1×");
        assert!((lab.time_scale() - 0.1).abs() < 1e-6);

        action(&mut lab, LabAction::LocoMode(0), &mut scene, &mut edit).unwrap();
        assert_eq!(lab.locomotion.mode, LocomotionMode::Classical);
        experiments::launch(lab.constructor.experiment.as_ref().unwrap(), &mut scene.sim).unwrap();
        for _ in 0..16 {
            before_tick(&mut lab, &mut scene.sim);
            scene.sim.step();
            after_tick(&mut lab, &scene.sim, 200);
        }
        action(&mut lab, LabAction::LocoKeepBaseline, &mut scene, &mut edit).unwrap();
        assert!(lab.locomotion.baseline.is_some());

        // Switch live to Hybrid, toggle heads & adjust NavHead weight, buckle & restore a leg
        action(&mut lab, LabAction::LocoMode(1), &mut scene, &mut edit).unwrap();
        assert_eq!(lab.locomotion.mode, LocomotionMode::Hybrid);
        set_number(&mut lab, 90, 600, &mut scene).unwrap();
        assert_eq!(get_number(&lab, 90), 600);
        action(&mut lab, LabAction::LocoDamageLeg, &mut scene, &mut edit).unwrap();
        assert!(scene.sim.units[0].motion.legs_buckled.iter().any(|&b| b));
        for _ in 0..4 {
            before_tick(&mut lab, &mut scene.sim);
            scene.sim.step();
            after_tick(&mut lab, &scene.sim, 180);
        }
        let trace = scene.sim.units[0].motion.anchor_trace().unwrap();
        assert!(trace.ml.limp.active);
        assert!(trace.ml.nav.sampled);
        let cmp = baseline_comparison_text(&lab, &scene.sim);
        assert!(cmp.contains("B − A:"));
        action(&mut lab, LabAction::LocoRepairLegs, &mut scene, &mut edit).unwrap();
        assert!(scene.sim.units[0].motion.legs_buckled.iter().all(|&b| !b));
    }

    #[test]
    fn locomotion_trace_is_strictly_observation_only_and_preserves_state_hash() {
        let mut lab_traced = Laboratory::new(true);
        let idx = lab_traced
            .experiments
            .iter()
            .position(|e| e.id == "walk-bridge-2v2")
            .unwrap();
        experiments::select(&mut lab_traced, idx).unwrap();
        let (mut sim_a, _) = lab_traced.prepare().unwrap();

        let mut lab_plain = Laboratory::new(false);
        experiments::select(&mut lab_plain, idx).unwrap();
        let (mut sim_b, _) = lab_plain.prepare().unwrap();
        sim_a.set_physics_workers(1);
        sim_a.set_navigation_workers(1);
        sim_b.set_physics_workers(1);
        sim_b.set_navigation_workers(1);
        sim_b.set_locomotion_trace(false);

        let plan = lab_traced.constructor.experiment.clone().unwrap();
        experiments::launch(&plan, &mut sim_a).unwrap();
        experiments::launch(&plan, &mut sim_b).unwrap();
        for _ in 0..40 {
            before_tick(&mut lab_traced, &mut sim_a);
            sim_a.step();
            after_tick(&mut lab_traced, &sim_a, 100);
            sim_b.step();
        }
        assert!(sim_a.units[0].motion.anchor_trace().is_some_and(|t| t.ml.nav.sampled));
        assert!(sim_b.units[0].motion.anchor_trace().is_none());
        assert_eq!(sim_a.state_hash(), sim_b.state_hash());
        assert_eq!(sim_a.snapshot(), sim_b.snapshot());
    }

    #[test]
    fn audit_all_new_traversal_scenarios_to_completion() {
        let mut lab = Laboratory::new(true);
        let walk_indices: Vec<usize> = lab
            .experiments
            .iter()
            .enumerate()
            .filter(|(_, e)| is_traversal_experiment(&e.id))
            .map(|(i, _)| i)
            .collect();

        let mut lines = Vec::new();
        let mut issues = Vec::new();

        for &idx in &walk_indices {
            let exp_id = lab.experiments[idx].id.clone();
            let max_ticks = lab.experiments[idx].plan.duration_ticks;
            experiments::select(&mut lab, idx).unwrap();
            lab.locomotion.reset_tuning_to_stock();
            let (mut sim, _) = lab.prepare().unwrap();
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            let plan = lab.constructor.experiment.clone().unwrap();
            experiments::launch(&plan, &mut sim).unwrap();
            lab.locomotion.reset_run(&sim, Some(&plan));

            let mut min_z = vec![f64::INFINITY; sim.units.len()];
            let mut max_z = vec![f64::NEG_INFINITY; sim.units.len()];
            let mut min_y = vec![f64::INFINITY; sim.units.len()];
            let mut max_y = vec![f64::NEG_INFINITY; sim.units.len()];

            for _ in 0..max_ticks {
                before_tick(&mut lab, &mut sim);
                sim.step();
                after_tick(&mut lab, &sim, 100);
                for (u_i, u) in sim.units.iter().enumerate() {
                    let z = fx_f64(u.motion.pos[2]);
                    let y = fx_f64(u.motion.pos[1]);
                    min_z[u_i] = min_z[u_i].min(z);
                    max_z[u_i] = max_z[u_i].max(z);
                    min_y[u_i] = min_y[u_i].min(y);
                    max_y[u_i] = max_y[u_i].max(y);
                }
                let all_done = lab
                    .locomotion
                    .trackers
                    .iter()
                    .all(|tr| tr.goal.is_none() || tr.arrived_tick.is_some());
                if all_done {
                    break;
                }
            }

            for (u_i, tr) in lab.locomotion.trackers.iter().enumerate() {
                let Some(goal) = tr.goal else {
                    continue;
                };
                let u = &sim.units[u_i];
                let fx_x = fx_f64(u.motion.pos[0]);
                let fx_z = fx_f64(u.motion.pos[2]);
                let rem = (fx_x - goal[0] as f64).hypot(fx_z - goal[1] as f64);
                let row = format!(
                    "{exp_id:16} u{u_i} {:16} arr={:>5} rem={:5.1} dist={:5.1}m z=[{:5.1}..{:5.1}] y=[{:4.1}..{:4.1}] stall={:3} (w{} c{} t{} p{} r{}) win_rej={:4} esc={} rep={} tp={} rev={} hull={}",
                    unit_short_name(u.kind),
                    tr.arrived_tick
                        .map_or_else(|| "MISS".into(), |t| format!("{t}t")),
                    rem,
                    tr.distance_u * 0.1,
                    min_z[u_i],
                    max_z[u_i],
                    min_y[u_i],
                    max_y[u_i],
                    tr.stall_ticks,
                    tr.stall_window,
                    tr.stall_collision,
                    tr.stall_terrain,
                    tr.stall_pivot,
                    tr.stall_route,
                    tr.window_rejections,
                    tr.escape_entries,
                    tr.replans,
                    tr.teleports,
                    tr.swing_reversals,
                    tr.hull_contacts,
                );
                lines.push(row.clone());
                if tr.arrived_tick.is_none() {
                    issues.push(format!("NOT ARRIVED: {row}"));
                }
                if tr.teleports > 0 {
                    issues.push(format!("TELEPORT ANOMALY: {row}"));
                }
                let max_rev = 15.max(u.motion.rigs().len() as u32 * 4);
                if tr.swing_reversals > max_rev {
                    issues.push(format!("EXCESSIVE REVERSALS: {row}"));
                }
            }
            if exp_id == "walk-stairs" && (max_y[0] - min_y[0]) < 5.5 {
                issues.push(format!("walk-stairs did not climb stairs: y=[{:.1}..{:.1}]", min_y[0], max_y[0]));
            }
            if exp_id == "walk-boulders" && (max_z[0] - min_z[0]) < 4.0 {
                issues.push(format!("walk-boulders did not steer around pinnacles: z=[{:.1}..{:.1}]", min_z[0], max_z[0]));
            }
            if exp_id == "walk-slalom" && (max_z[0] - min_z[0]) < 40.0 {
                issues.push(format!("walk-slalom did not weave S-turn: z=[{:.1}..{:.1}]", min_z[0], max_z[0]));
            }
            if exp_id == "walk-wrecks" && (max_z[0] - min_z[0]) < 25.0 {
                issues.push(format!("walk-wrecks Spider did not steer around wrecks: z=[{:.1}..{:.1}]", min_z[0], max_z[0]));
            }
        }

        // Audit swapping all 10 mobile chassis in CHASSIS_ROSTER onto key single-unit courses
        for course_id in ["walk-stairs", "walk-boulders", "walk-slalom", "walk-craters", "walk-ford"] {
            let idx = lab.experiments.iter().position(|e| e.id == course_id).unwrap();
            for slot in 0..(CHASSIS_ROSTER.len() as u8) {
                experiments::select(&mut lab, idx).unwrap();
                lab.locomotion.reset_tuning_to_stock();
                if let Err(e) = swap_primary_unit(&mut lab, slot) {
                    let msg = format!("SWAP ERR {course_id} slot {slot}: {e}");
                    lines.push(msg.clone());
                    issues.push(msg);
                    continue;
                }
                let (mut sim, _) = lab.prepare().unwrap();
                sim.set_physics_workers(1);
                sim.set_navigation_workers(1);
                let plan = lab.constructor.experiment.clone().unwrap();
                experiments::launch(&plan, &mut sim).unwrap();
                lab.locomotion.reset_run(&sim, Some(&plan));
                for _ in 0..plan.duration_ticks {
                    before_tick(&mut lab, &mut sim);
                    sim.step();
                    after_tick(&mut lab, &sim, 100);
                    if lab.locomotion.trackers[0].arrived_tick.is_some() {
                        break;
                    }
                }
                let tr = &lab.locomotion.trackers[0];
                let u = &sim.units[0];
                let goal = tr.goal.unwrap();
                let rem = (fx_f64(u.motion.pos[0]) - goal[0] as f64)
                    .hypot(fx_f64(u.motion.pos[2]) - goal[1] as f64);
                let row = format!(
                    "SWAP {course_id:13} {:16} arr={:>5} rem={:5.1} stall={:3} esc={} tp={} rev={}",
                    CHASSIS_ROSTER[slot as usize].1,
                    tr.arrived_tick
                        .map_or_else(|| "MISS".into(), |t| format!("{t}t")),
                    rem,
                    tr.stall_ticks,
                    tr.escape_entries,
                    tr.teleports,
                    tr.swing_reversals,
                );
                lines.push(row.clone());
                if tr.arrived_tick.is_none() {
                    issues.push(format!("SWAP NOT ARRIVED: {row}"));
                }
                if tr.teleports > 0 {
                    issues.push(format!("SWAP TELEPORT: {row}"));
                }
            }
        }

        // Audit Classical / Hybrid / Ml controller modes across key scenarios
        for course_id in ["walk-boulders", "walk-bridge-2v2", "walk-limp"] {
            let idx = lab.experiments.iter().position(|e| e.id == course_id).unwrap();
            for (mode, mode_name) in [
                (LocomotionMode::Classical, "Classical"),
                (LocomotionMode::Hybrid, "Hybrid"),
                (LocomotionMode::Ml, "Ml"),
            ] {
                experiments::select(&mut lab, idx).unwrap();
                lab.locomotion.reset_tuning_to_stock();
                lab.locomotion.mode = mode;
                let (mut sim, _) = lab.prepare().unwrap();
                sim.set_physics_workers(1);
                sim.set_navigation_workers(1);
                lab.locomotion.apply_to_sim(&mut sim, true);
                let plan = lab.constructor.experiment.clone().unwrap();
                experiments::launch(&plan, &mut sim).unwrap();
                lab.locomotion.reset_run(&sim, Some(&plan));
                for _ in 0..plan.duration_ticks {
                    before_tick(&mut lab, &mut sim);
                    sim.step();
                    after_tick(&mut lab, &sim, 100);
                    let all_done = lab
                        .locomotion
                        .trackers
                        .iter()
                        .all(|tr| tr.goal.is_none() || tr.arrived_tick.is_some());
                    if all_done {
                        break;
                    }
                }
                for (u_i, tr) in lab.locomotion.trackers.iter().enumerate() {
                    let Some(goal) = tr.goal else { continue };
                    let u = &sim.units[u_i];
                    let rem = (fx_f64(u.motion.pos[0]) - goal[0] as f64)
                        .hypot(fx_f64(u.motion.pos[2]) - goal[1] as f64);
                    let row = format!(
                        "MODE {course_id:15} {mode_name:9} u{u_i} {:16} arr={:>5} rem={:5.1} stall={:3} tp={} rev={}",
                        unit_short_name(u.kind),
                        tr.arrived_tick.map_or_else(|| "MISS".into(), |t| format!("{t}t")),
                        rem,
                        tr.stall_ticks,
                        tr.teleports,
                        tr.swing_reversals,
                    );
                    lines.push(row.clone());
                    if tr.arrived_tick.is_none() {
                        issues.push(format!("MODE NOT ARRIVED: {row}"));
                    }
                }
            }
        }

        let _ = std::fs::create_dir_all("out/locomotion-lab-20261124");
        let _ = std::fs::write("out/locomotion-lab-20261124/scenario-audit.txt", lines.join("\n") + "\n");
        assert!(
            issues.is_empty(),
            "Traversal scenario audit found {} issue(s):\n{}",
            issues.len(),
            issues.join("\n")
        );
    }

    #[test]
    fn resetting_locomotion_tuning_restores_stock_walking_terrain_on_live_units() {
        let mut lab = Laboratory::new(true);
        let idx = lab
            .experiments
            .iter()
            .position(|e| e.id == "walk-boulders")
            .unwrap();
        experiments::select(&mut lab, idx).unwrap();
        let (mut sim, _) = lab.prepare().unwrap();
        let stock = lab.locomotion.stock_terrain;

        lab.locomotion.step_scale_pct = 150;
        lab.locomotion.sole_ready_delta = -10;
        lab.locomotion.apply_to_sim(&mut sim, false);
        assert!(sim.units.iter().all(|u| {
            !State::same_terrain_knobs(u.motion.active_walking_terrain(), &stock)
        }));

        lab.locomotion.reset_tuning_to_stock();
        assert!(lab.locomotion.is_stock_tuning());
        lab.locomotion.apply_to_sim(&mut sim, false);
        assert!(sim.units.iter().all(|u| {
            State::same_terrain_knobs(u.motion.active_walking_terrain(), &stock)
        }));
    }
}
