//! Deterministic fixed-point feature extraction and evaluation for `modding::walking_ml`.
//!
//! All arithmetic is pure integer / `Fx` (`Q32.32`), `#![forbid(unsafe_code)]`,
//! stateless across ticks (zero snapshot bytes), and morphology-agnostic across
//! arbitrary leg counts `1..=256`.

use crate::damage::Frame;
use crate::gait::{Contact, Foot, LegRig};
use fx::{angle, Fx};
use modding::walking_ml::{
    Tuning, DMG_ROUTE_IN, FOOT_IN, LEG_EMB, LEG_IN, LIMP_HULL_IN, LIMP_LEG_IN, MOTOR_IN, NAV_IN,
};
use nav::vehicle::transition::Reason as TransitionReason;
use phys::V3;
use voxel::World;

const STACK_LEGS: usize = 16;

/// Effective safety caps applied inside `MotorPrefs::adjust_*_cost` and `score_foothold_candidate`
/// (kept separate from `modding::walking_ml::Tuning::validate` bounds so legacy/modded RON weights
/// remain valid while runtime perturbation stays strictly bounded).
pub const MAX_ARC_TRIAL_WEIGHT_MILLI: i32 = 180;
pub const MAX_ARC_BIAS_WEIGHT_MILLI: i32 = 120;
pub const MAX_FOOTHOLD_WEIGHT_MILLI: i32 = 80;

#[inline]
pub fn fx_ratio_i8(num: Fx, den: Fx) -> i8 {
    let d = (den.raw() as i128).abs().max(1);
    let n = (num.raw() as i128).wrapping_mul(127);
    (n / d).clamp(-127, 127) as i8
}

#[inline]
fn to_local(root: &Frame, p: V3) -> V3 {
    let d = p.sub(root.base);
    V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z))
}

#[inline]
fn lane_margin_norm(local: V3, rig: &LegRig, reach: Fx) -> i8 {
    let mut min_m = reach;
    if rig.lane.min[0] != Fx::MIN {
        min_m = min_m.min(local.x.sub(rig.lane.min[0]));
    }
    if rig.lane.max[0] != Fx::MAX {
        min_m = min_m.min(rig.lane.max[0].sub(local.x));
    }
    if rig.lane.min[1] != Fx::MIN {
        min_m = min_m.min(local.z.sub(rig.lane.min[1]));
    }
    if rig.lane.max[1] != Fx::MAX {
        min_m = min_m.min(rig.lane.max[1].sub(local.z));
    }
    let scale = reach.mul(Fx::from_ratio(1, 3)).max(Fx(1));
    let centered = min_m.sub(scale.mul(Fx::from_ratio(1, 2)));
    fx_ratio_i8(centered, scale.mul(Fx::from_ratio(1, 2)))
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub fn build_leg_features(
    rig: &LegRig,
    foot: &Foot,
    lost: bool,
    buckled: bool,
    root: &Frame,
    phase: i32,
    gait_offset: &[i32; 4],
    body_span: Fx,
) -> ([i8; LEG_IN], V3, i8, i8) {
    let reach = rig.l1.add(rig.l2).max(Fx::ONE);
    let local = foot.contact.map_or(rig.ankle, |c| to_local(root, c.pos));
    let operational = if !lost && !buckled { 127i8 } else { -127i8 };
    let state = if lost || buckled {
        -127i8
    } else if foot.ready() {
        127i8
    } else if foot.planted() {
        32i8
    } else if foot.departing() {
        -64i8
    } else {
        -127i8
    };
    let prog = if let Some((_, _, q, _)) = foot.swing_state() {
        fx_ratio_i8(q.mul(Fx::from_int(2)).sub(Fx::ONE), Fx::ONE)
    } else {
        -127i8
    };
    let dist_sq = local.sub(rig.hip).len_sq();
    let reach_sq = reach.mul(reach).max(Fx(1));
    let reach_util = fx_ratio_i8(dist_sq.mul(Fx::from_int(2)).sub(reach_sq), reach_sq);
    let margin = lane_margin_norm(local, rig, reach);
    let leg_phase = angle::norm(
        phase.wrapping_sub(gait_offset[rig.support.min(3)].wrapping_add(rig.phase_shift)),
    );
    // Sagittal-intrinsic lateral coordinates (`|hip.z|` and inward `dz`) so left and right
    // legs share exact C2 mirror-invariant embeddings in `LegEncoder`!
    let dz_inward = if rig.hip.z >= Fx::ZERO {
        local.z.sub(rig.ankle.z).neg()
    } else {
        local.z.sub(rig.ankle.z)
    };
    let feat = [
        fx_ratio_i8(rig.hip.x, body_span),
        fx_ratio_i8(rig.hip.z.abs(), body_span),
        operational,
        state,
        prog,
        fx_ratio_i8(local.x.sub(rig.ankle.x), reach),
        fx_ratio_i8(local.y.sub(rig.ankle.y), reach),
        fx_ratio_i8(dz_inward, reach),
        reach_util,
        margin,
        fx_ratio_i8(angle::cos(leg_phase), Fx::ONE),
        fx_ratio_i8(angle::sin(leg_phase), Fx::ONE),
    ];
    (feat, local, margin, reach_util)
}

#[derive(Clone, Copy)]
pub struct BodySummary {
    pub z_all: [i8; LEG_EMB],
    pub z_sup: [i8; LEG_EMB],
    pub quad_com: [i8; 2],
    pub stance_tilt_z: i8,
    pub balance: [i8; 8],
    pub leg_embs: [[i8; LEG_EMB]; STACK_LEGS],
    pub body_span: Fx,
    pub total_legs: usize,
}

#[inline]
pub fn hull_tilt_and_rate_local(hull_up: V3, hull_w: V3, head: i32) -> ([i8; 2], [i8; 2]) {
    let (hc, hs) = crate::ride::heading_of(head);
    let up_hx = hull_up.x.mul(hc).add(hull_up.z.mul(hs));
    let up_hz = hull_up.z.mul(hc).sub(hull_up.x.mul(hs));
    let du = hull_w.cross(hull_up);
    let du_hx = du.x.mul(hc).add(du.z.mul(hs));
    let du_hz = du.z.mul(hc).sub(du.x.mul(hs));
    (
        [
            fx_ratio_i8(up_hx, Fx::from_ratio(1, 2)),
            fx_ratio_i8(up_hz, Fx::from_ratio(1, 2)),
        ],
        [
            fx_ratio_i8(du_hx, Fx::from_int(2)),
            fx_ratio_i8(du_hz, Fx::from_int(2)),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
pub fn summarize_body(
    ml: &Tuning,
    rigs: &[LegRig],
    feet: &[Foot],
    lost: &[bool],
    buckled: &[bool],
    root: &Frame,
    phase: i32,
    gait_offset: &[i32; 4],
) -> BodySummary {
    let mut body_span = Fx::ONE;
    for r in rigs {
        body_span = body_span.max(r.hip.x.abs()).max(r.hip.z.abs());
    }
    let total = rigs.len().max(1);
    let mut sum_all = [0i32; LEG_EMB];
    let mut sum_sup = [0i32; LEG_EMB];
    let mut leg_embs = [[0i8; LEG_EMB]; STACK_LEGS];
    let mut healthy_cnt = 0i32;
    let mut ready_cnt = 0i32;
    let mut healthy_hip_x = Fx::ZERO;
    let mut healthy_hip_z = Fx::ZERO;
    let mut ready_com_x = Fx::ZERO;
    let mut ready_com_z = Fx::ZERO;
    let mut stance_tilt_sum = Fx::ZERO;
    let mut stance_tilt_cnt = 0i32;
    let mut min_margin = 127i8;
    let mut max_reach = -127i8;

    for (i, (rig, foot)) in rigs.iter().zip(feet.iter()).enumerate() {
        let is_lost = lost.get(i).copied().unwrap_or(false);
        let is_buckled = buckled.get(i).copied().unwrap_or(false);
        let (feat, local, margin, reach_u) = build_leg_features(
            rig,
            foot,
            is_lost,
            is_buckled,
            root,
            phase,
            gait_offset,
            body_span,
        );
        let emb = ml.encode_leg(&feat);
        if i < STACK_LEGS {
            leg_embs[i] = emb;
        }
        for k in 0..LEG_EMB {
            sum_all[k] = sum_all[k].wrapping_add(i32::from(emb[k]));
        }
        if !is_lost && !is_buckled {
            healthy_cnt += 1;
            healthy_hip_x = healthy_hip_x.add(rig.hip.x);
            healthy_hip_z = healthy_hip_z.add(rig.hip.z);
            if foot.planted() {
                min_margin = min_margin.min(margin);
            }
            if (foot.planted() || foot.ready()) && rig.hip.z != Fx::ZERO {
                let reach = rig.l1.add(rig.l2).max(Fx::ONE);
                let dy_norm = local
                    .y
                    .sub(rig.ankle.y)
                    .div(reach.mul(Fx::from_ratio(1, 3)).max(Fx(1)));
                let signed_dy = if rig.hip.z > Fx::ZERO {
                    dy_norm
                } else {
                    dy_norm.neg()
                };
                stance_tilt_sum = stance_tilt_sum.add(signed_dy);
                stance_tilt_cnt += 1;
            }
            if foot.planted() || foot.departing() {
                max_reach = max_reach.max(reach_u);
            }
            if foot.ready() {
                ready_cnt += 1;
                ready_com_x = ready_com_x.add(local.x);
                ready_com_z = ready_com_z.add(local.z);
                for k in 0..LEG_EMB {
                    sum_sup[k] = sum_sup[k].wrapping_add(i32::from(emb[k]));
                }
            }
        }
    }

    // Exact suspension quadrant imbalance matching `Motion::leg_supports` (`ride::supports_of`:
    // 0=(+x,+z), 1=(+x,-z), 2=(-x,+z), 3=(-x,-z), with `long_feet` side pairing when `rigs.len() < 4`).
    let long_feet = rigs.len() < 4;
    const QUAD_SIGN: [(i32, i32); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
    let mut q_cnt = 0i32;
    let mut q_sum_x = 0i32;
    let mut q_sum_z = 0i32;
    for (q, &(sx, sz)) in QUAD_SIGN.iter().enumerate() {
        let carried = rigs.iter().enumerate().any(|(idx, rig)| {
            let is_lost = lost.get(idx).copied().unwrap_or(false);
            let is_buckled = buckled.get(idx).copied().unwrap_or(false);
            let s = rig.support.min(3);
            !is_lost && !is_buckled && (s == q || (long_feet && s % 2 == q % 2))
        });
        if carried {
            q_cnt += 1;
            q_sum_x += sx;
            q_sum_z += sz;
        }
    }
    let quad_com = if q_cnt > 0 {
        [
            ((q_sum_x * 127) / q_cnt).clamp(-127, 127) as i8,
            ((q_sum_z * 127) / q_cnt).clamp(-127, 127) as i8,
        ]
    } else {
        [0, 0]
    };
    let stance_tilt_z = if stance_tilt_cnt > 0 {
        fx_ratio_i8(
            stance_tilt_sum.div(Fx::from_int(stance_tilt_cnt)),
            Fx::ONE,
        )
    } else {
        0
    };

    let mut z_all = [0i8; LEG_EMB];
    let mut z_sup = [0i8; LEG_EMB];
    let sup_div = ready_cnt.max(1);
    for k in 0..LEG_EMB {
        z_all[k] = (sum_all[k] / total as i32).clamp(-127, 127) as i8;
        z_sup[k] = if ready_cnt > 0 {
            (sum_sup[k] / sup_div).clamp(-127, 127) as i8
        } else {
            0
        };
    }

    let h_div = Fx::from_int(healthy_cnt.max(1));
    let r_div = Fx::from_int(ready_cnt.max(1));
    let healthy_ratio = ((healthy_cnt * 254 / total as i32) - 127).clamp(-127, 127) as i8;
    let ready_ratio = ((ready_cnt * 254 / healthy_cnt.max(1)) - 127).clamp(-127, 127) as i8;
    let balance = [
        healthy_ratio,
        ready_ratio,
        fx_ratio_i8(healthy_hip_x.div(h_div), body_span),
        fx_ratio_i8(healthy_hip_z.div(h_div), body_span),
        if ready_cnt > 0 {
            fx_ratio_i8(ready_com_x.div(r_div), body_span)
        } else {
            0
        },
        if ready_cnt > 0 {
            fx_ratio_i8(ready_com_z.div(r_div), body_span)
        } else {
            0
        },
        min_margin,
        max_reach,
    ];

    BodySummary {
        z_all,
        z_sup,
        quad_com,
        stance_tilt_z,
        balance,
        leg_embs,
        body_span,
        total_legs: total,
    }
}

#[inline]
pub fn encode_reason(reason: Option<TransitionReason>) -> i8 {
    match reason {
        None => 0,
        Some(TransitionReason::Reach) | Some(TransitionReason::StanceSpan) => 96,
        Some(TransitionReason::Lane) | Some(TransitionReason::ReachLane) => -96,
        Some(
            TransitionReason::WindowUnready
            | TransitionReason::Diagonal
            | TransitionReason::NoHandoff,
        ) => 64,
        Some(TransitionReason::LandingRejected) | Some(TransitionReason::VerticalStep) => -64,
        Some(TransitionReason::DepartingSpan) | Some(TransitionReason::DepartingHeight) => 32,
        _ => -32,
    }
}

#[derive(Clone, Copy)]
pub struct MotorPrefs {
    pub speed_share_pref: Fx,
    pub yaw_share_pref: Fx,
    pub veer_sign_pref: i32,
    pub veer_weight: Fx,
    pub turn_vs_vel_mix: Fx,
    pub hold_bias: Fx,
    /// Active weight for `window_limits` pruning and `proactive_speed_scale` (`motor_weight_milli`).
    pub weight: Fx,
    /// Active morphology-conditioned weight for trial/hold arc scoring (`2`, `4`, `5..=7`, `8+` legs).
    /// Never overwritten by `with_nav_bias` so biped `motor_l2` outputs never leak into 4/8-leg gaits.
    pub arc_weight: Fx,
    /// Active weight for `adjust_veer_cost` (initialized to `arc_weight`; may be raised independently
    /// by `with_nav_bias` / `nav_only` so Level-2 `NavHead` veer bias works without leaking Level-1 trial costs).
    pub veer_arc_weight: Fx,
    pub biped: bool,
    pub full_ml: bool,
    pub allow_fast_unready: bool,
    pub octopod_unready: bool,
    pub multipod_unready: bool,
}

/// Morphology-conditioned Level-1 `MotorHead` arc weight in thousandths (`0..=2000`).
#[inline]
pub fn morphology_motor_weight_milli(ml: &Tuning, total_legs: usize) -> i32 {
    if ml.is_classical() {
        0
    } else if total_legs < 4 {
        ml.motor_weight_milli
    } else if total_legs == 4 {
        ml.quad_motor_weight_milli
    } else if total_legs >= 8 {
        ml.octo_motor_weight_milli
    } else {
        // Linearly interpolate 5..=7 leg morphologies between quad (4) and octo (8).
        let t = (total_legs - 4) as i32;
        (ml.quad_motor_weight_milli * (4 - t) + ml.octo_motor_weight_milli * t) / 4
    }
}

#[allow(clippy::too_many_arguments)]
pub fn eval_motor_prefs(
    ml: &Tuning,
    summary: &BodySummary,
    vel: Fx,
    target_speed: Fx,
    max_speed: Fx,
    yaw_diff: i32,
    yaw_rate: i32,
    turn_limit: i32,
    head: i32,
    hull_up: V3,
    refusal: Option<TransitionReason>,
) -> MotorPrefs {
    let mut x = [0i8; MOTOR_IN];
    x[0..8].copy_from_slice(&summary.z_all);
    x[8..16].copy_from_slice(&summary.balance);
    let spd_den = max_speed.max(Fx::ONE);
    let (up_l, _) = hull_tilt_and_rate_local(hull_up, V3::ZERO, head);
    x[16] = fx_ratio_i8(vel, spd_den);
    x[17] = fx_ratio_i8(target_speed, spd_den);
    x[18] = ((i64::from(yaw_diff) * 127 / i64::from((angle::FULL / 4).max(1))).clamp(-127, 127))
        as i8;
    x[19] = ((i64::from(yaw_rate) * 127 / i64::from(turn_limit.max(1))).clamp(-127, 127)) as i8;
    x[20] = up_l[0];
    x[21] = up_l[1];
    x[22] = summary.stance_tilt_z;
    x[23] = encode_reason(refusal);

    let a = ml.eval_motor(&x);
    let mut xm = x;
    // Odd z-parity inputs: balance[3]=healthy_hip_z (11), balance[5]=ready_com_z (13),
    // yaw_diff (18), yaw_rate (19), up_l[1] (21), stance_tilt_z (22).
    for idx in [11usize, 13, 18, 19, 21, 22] {
        xm[idx] = xm[idx].saturating_neg();
    }
    let b = ml.eval_motor(&xm);
    // Exact SE(2) x C2 bilateral equivariance: speed/yaw/veer-weight/mix/hold are EVEN under `z <-> -z`,
    // while `veer_sign_pref` is ODD (`(a[2] - b[2]) / 2`).
    let o0 = (i32::from(a[0]) + i32::from(b[0])) / 2;
    let o1 = (i32::from(a[1]) + i32::from(b[1])) / 2;
    let veer_sign_pref = (i32::from(a[2]) - i32::from(b[2])) / 2;
    let o3 = (i32::from(a[3]) + i32::from(b[3])) / 2;
    let o4 = (i32::from(a[4]) + i32::from(b[4])) / 2;
    let o5 = (i32::from(a[5]) + i32::from(b[5])) / 2;

    let speed_share_pref = Fx::from_ratio(o0 + 127, 254);
    let yaw_share_pref = Fx::from_ratio(o1 + 127, 254);
    let veer_weight = Fx::from_ratio(o3 + 127, 254);
    let turn_vs_vel_mix = Fx::from_ratio(o4 + 127, 254);
    let hold_bias = Fx::from_ratio(o5, 127);
    let weight = if ml.is_classical() {
        Fx::ZERO
    } else {
        Fx::from_ratio(ml.motor_weight_milli, 1000)
    };
    let biped = summary.total_legs < 4;
    let multipod = summary.total_legs > 4;
    let arc_weight = Fx::from_ratio(morphology_motor_weight_milli(ml, summary.total_legs), 1000);
    let allow_fast_unready = biped && summary.balance[1] <= 0;
    let octopod_unready = summary.total_legs >= 8 && summary.balance[1] <= 96;
    let multipod_unready = multipod && summary.balance[1] <= 86;

    MotorPrefs {
        speed_share_pref,
        yaw_share_pref,
        veer_sign_pref,
        veer_weight,
        turn_vs_vel_mix,
        hold_bias,
        weight,
        arc_weight,
        veer_arc_weight: arc_weight,
        biped,
        full_ml: ml.is_full_ml(),
        allow_fast_unready,
        octopod_unready,
        multipod_unready,
    }
}

impl MotorPrefs {
    /// Proactive cruise-speed pacing in [`modding::walking_ml::LocomotionMode::Ml`] when navigating
    /// uneven terrain or steep turns (`[0.88..=1.00]`).
    #[inline]
    pub fn proactive_speed_scale(&self) -> Fx {
        if !self.full_ml || self.weight <= Fx::ZERO {
            return Fx::ONE;
        }
        let target = Fx::from_ratio(88, 100)
            .add(self.speed_share_pref.mul(Fx::from_ratio(16, 100)))
            .clamp(Fx::from_ratio(88, 100), Fx::ONE);
        let alpha = self.weight.min(Fx::from_ratio(75, 100));
        Fx::ONE.sub(Fx::ONE.sub(target).mul(alpha))
    }

    /// Construct a veer-only preference carrying Level-2 `NavSteering` bias when Level-1
    /// `MotorHead` is inactive for this morphology (leaves trial/hold/window_limits untouched).
    #[inline]
    pub fn nav_only(nav: NavSteering) -> Self {
        let veer_arc_weight = if nav.active && nav.veer_pref_bias != 0 {
            nav.turn_caution
                .mul(Fx::from_ratio(MAX_ARC_BIAS_WEIGHT_MILLI, 1000))
        } else {
            Fx::ZERO
        };
        Self {
            speed_share_pref: Fx::from_ratio(1, 2),
            yaw_share_pref: Fx::from_ratio(1, 2),
            veer_sign_pref: nav.veer_pref_bias.clamp(-127, 127),
            veer_weight: nav.turn_caution,
            turn_vs_vel_mix: Fx::from_ratio(1, 2),
            hold_bias: Fx::ZERO,
            weight: Fx::ZERO,
            arc_weight: Fx::ZERO,
            veer_arc_weight,
            biped: false,
            full_ml: false,
            allow_fast_unready: false,
            octopod_unready: false,
            multipod_unready: false,
        }
    }

    /// Blend Level-2 exteroceptive steering bias into Level-1 `MotorPrefs` when a step refusal
    /// still occurs, aligning footwork recovery with what the terrain/traffic eyes saw ahead
    /// without altering `arc_weight` or leaking biped `motor_l2` into 4/8-leg trial/hold costs.
    #[inline]
    pub fn with_nav_bias(mut self, nav: NavSteering) -> Self {
        if nav.active && nav.veer_pref_bias != 0 {
            if self.arc_weight > Fx::ZERO {
                self.veer_sign_pref = (self.veer_sign_pref + nav.veer_pref_bias).clamp(-127, 127);
                self.veer_weight = self.veer_weight.max(nav.turn_caution);
            } else {
                self.veer_sign_pref = nav.veer_pref_bias.clamp(-127, 127);
                self.veer_weight = nav.turn_caution;
            }
            self.veer_arc_weight = self.veer_arc_weight.max(
                nav.turn_caution
                    .mul(Fx::from_ratio(MAX_ARC_BIAS_WEIGHT_MILLI, 1000)),
            );
        }
        self
    }

    #[inline]
    pub fn window_limits(&self, refusal: Option<TransitionReason>) -> (usize, usize, usize) {
        if self.weight <= Fx::ZERO {
            return (usize::MAX, 0, usize::MAX);
        }
        if matches!(refusal, Some(TransitionReason::NoHandoff)) {
            return if self.biped && self.hold_bias < Fx::from_ratio(64, 127) {
                (0, 0, usize::MAX)
            } else if self.octopod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
                (2, 0, usize::MAX)
            } else if self.multipod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
                (4, 0, usize::MAX)
            } else {
                (usize::MAX, 0, usize::MAX)
            };
        }
        if matches!(refusal, Some(TransitionReason::LandingRejected)) {
            return if self.octopod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
                (2, 0, usize::MAX)
            } else if self.multipod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
                (4, 0, usize::MAX)
            } else {
                (usize::MAX, 0, usize::MAX)
            };
        }
        if !matches!(refusal, Some(TransitionReason::WindowUnready)) {
            (usize::MAX, 0, usize::MAX)
        } else if self.allow_fast_unready && self.hold_bias < Fx::from_ratio(-48, 127) {
            (1, 0, 1)
        } else if self.octopod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
            (2, 0, usize::MAX)
        } else if self.multipod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
            (4, 0, usize::MAX)
        } else {
            (usize::MAX, 0, usize::MAX)
        }
    }

    #[inline]
    pub fn adjust_trial_cost(&self, speed_share: Fx, yaw_share: Fx, base_cost: Fx) -> Fx {
        if self.arc_weight <= Fx::ZERO {
            return base_cost;
        }
        let w = self
            .arc_weight
            .min(Fx::from_ratio(MAX_ARC_TRIAL_WEIGHT_MILLI, 1000));
        let ds = speed_share.sub(self.speed_share_pref).abs();
        let dy = yaw_share.sub(self.yaw_share_pref).abs();
        let mix_s = Fx::ONE.add(self.turn_vs_vel_mix.neg().mul(Fx::from_ratio(1, 2)));
        let mix_y = Fx::ONE.add(self.turn_vs_vel_mix.mul(Fx::from_ratio(1, 2)));
        let penalty = ds.mul(ds).mul(mix_s).add(dy.mul(dy).mul(mix_y));
        base_cost.add(penalty.mul(w)).max(Fx::ZERO)
    }

    #[inline]
    pub fn adjust_hold_cost(&self, base_cost: Fx) -> Fx {
        if self.arc_weight <= Fx::ZERO {
            return base_cost;
        }
        let c = self.adjust_trial_cost(Fx::ONE, Fx::ZERO, base_cost);
        let hb = self.hold_bias.clamp(Fx::from_ratio(-8, 127), Fx::ONE);
        c.add(
            hb.mul(
                self.arc_weight
                    .min(Fx::from_ratio(MAX_ARC_BIAS_WEIGHT_MILLI, 1000)),
            ),
        )
        .max(Fx::ZERO)
    }

    #[inline]
    pub fn adjust_veer_cost(&self, deg: i32, base_cost: Fx) -> Fx {
        if self.veer_arc_weight <= Fx::ZERO {
            return base_cost;
        }
        let same_side =
            (deg > 0 && self.veer_sign_pref > 0) || (deg < 0 && self.veer_sign_pref < 0);
        let mag = Fx::from_ratio(self.veer_sign_pref.abs(), 127).mul(self.veer_weight);
        let bonus = mag.mul(
            self.veer_arc_weight
                .min(Fx::from_ratio(MAX_ARC_BIAS_WEIGHT_MILLI, 1000)),
        );
        if same_side {
            base_cost.sub(bonus).max(Fx::ZERO)
        } else {
            base_cost.add(bonus)
        }
    }
}

/// Phase-local quantized traffic observation for one nearby moving/blocking neighbor
/// in the walker's local heading frame (`4` bytes, exact `SE(2) x C2` parity).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NeighborEye {
    /// Forward distance `+x` in heading frame (`[-127..=127]`, EVEN under `z <-> -z`).
    pub dx: i8,
    /// Lateral offset `+z` in heading frame (`[-127..=127]`, ODD under `z <-> -z`).
    pub dz: i8,
    /// Relative closing speed along heading (`[-127..=127]`, EVEN under `z <-> -z`).
    pub closing_vx: i8,
    /// Relative lateral crossing speed (`[-127..=127]`, ODD under `z <-> -z`).
    pub cross_vz: i8,
}

/// Output of Level-2 exteroceptive terrain + traffic steering (`NavHead: 32 -> 20 -> 4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavSteering {
    pub active: bool,
    pub speed_scale: Fx,
    /// Proactive yaw steering offset in `angle::FULL` units (`ODD` under `z <-> -z`).
    pub steer_yaw_delta: i32,
    /// Lateral veer preference passed down to Level-1 `MotorPrefs` (`ODD` under `z <-> -z`).
    pub veer_pref_bias: i32,
    /// Caution / turning readiness weight `[0..=1]` (`EVEN` under `z <-> -z`).
    pub turn_caution: Fx,
}

impl Default for NavSteering {
    fn default() -> Self {
        Self {
            active: false,
            speed_scale: Fx::ONE,
            steer_yaw_delta: 0,
            veer_pref_bias: 0,
            turn_caution: Fx::ZERO,
        }
    }
}

#[inline]
pub fn nav_ml_active(ml: &Tuning) -> bool {
    !ml.is_classical()
        && ml.nav_weight_milli > 0
        && (ml.nav_b2.iter().any(|&b| b != 0) || ml.nav_w2.iter().any(|&w| w != 0))
}

/// Result of probing one terrain column for `NavHead` (`Review #17`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainProbe {
    /// Height delta `surface_top - floor_y` (`< -max_drop` when `!bottom_found`).
    pub dh: i32,
    /// False iff no supporting ground was found within `max_drop` below `floor_y` (or out of map).
    pub bottom_found: bool,
    /// Exact number of voxel queries (`w.solid` / `w.material`) spent by this probe.
    pub voxel_reads: u32,
}

/// Deterministic integer terrain height & drop-bottom probe (`dh = surface_top - floor_y`)
/// scaled to the walker's step height (`max_drop`), spending **2 voxel reads** on flat ground
/// (`0` extra reads vs legacy) while explicitly distinguishing a steppable drop (`bottom_found`
/// and `-dh <= step_height`) from a deep cliff / void (`!bottom_found` or `-dh > step_height`).
#[inline]
pub fn sample_terrain_probe(
    w: &World,
    yielding: &[voxel::store::Mat],
    wx: i32,
    wz: i32,
    floor_y: i32,
    max_rise: i32,
    max_drop: i32,
) -> TerrainProbe {
    if wx < 0 || wz < 0 || wx >= w.nx as i32 || wz >= w.nz as i32 {
        return TerrainProbe {
            dh: max_rise.max(12) + 1,
            bottom_found: false,
            voxel_reads: 0,
        };
    }
    let ux = wx as u32;
    let uz = wz as u32;
    let ceiling = w.column_ceiling(ux, uz);
    let bare_col = match yielding {
        [] => true,
        [a, b] => w
            .prepared_floor_tile_detail(ux / 8, uz / 8, [*a, *b])
            .is_some_and(|(bounds, bare)| bare || u32::from(bounds[0]) == ceiling),
        _ => false,
    };
    let mut mat_cursor = World::mat_cursor();
    let mut reads = 0u32;
    let mut is_solid = |y: i32| -> bool {
        reads += 1;
        if bare_col {
            w.solid(ux, y as u32, uz)
        } else {
            let m = w.material_cached(&mut mat_cursor, ux, y as u32, uz);
            m != voxel::store::AIR && !yielding.contains(&m)
        }
    };
    let max_y = w.ny as i32 - 1;
    let hi = (floor_y + max_rise.max(12)).clamp(0, max_y);
    let lo = (floor_y - max_drop.max(8)).clamp(0, hi);
    let start_y = floor_y.clamp(lo, hi);
    if is_solid(start_y) {
        let mut y = start_y;
        while y < hi && is_solid(y + 1) {
            y += 1;
        }
        TerrainProbe {
            dh: (y + 1) - floor_y,
            bottom_found: true,
            voxel_reads: reads,
        }
    } else {
        let mut y = start_y - 1;
        while y >= lo {
            if is_solid(y) {
                return TerrainProbe {
                    dh: (y + 1) - floor_y,
                    bottom_found: true,
                    voxel_reads: reads,
                };
            }
            y -= 1;
        }
        TerrainProbe {
            dh: lo - floor_y - 1,
            bottom_found: false,
            voxel_reads: reads,
        }
    }
}

/// Sample the exact `3x5` world probe coordinates `[wx, wz]`, height deltas `dh`,
/// `bottom_found` flags, `floor_y`, total voxel reads, and terrain hazard trigger
/// used by `NavHead` (`0` snapshot bytes, pure integer/`Fx`).
///
/// Reference heights chain forward along the centerline (`floor_y -> r0 -> r1 -> r2`)
/// and outward laterally (`c=2 -> 1 -> 0`, `c=2 -> 3 -> 4`) so continuous walkable
/// hills keep `|local_dh| <= step_cap` (`any_hazard = false`), while true cliffs and
/// walls (`!bottom_found` or `|local_dh| > step_cap`) trigger immediately on all frames.
pub fn inspect_nav_grid_detailed_with_local(
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    body_span: Fx,
    step_height: i32,
    solo_terrace_headroom: bool,
) -> (
    [[[i32; 2]; 5]; 3],
    [[i32; 5]; 3],
    [[i32; 5]; 3],
    [[bool; 5]; 3],
    i32,
    bool,
    u32,
) {
    let (hc, hs) = crate::ride::heading_of(head);
    let floor_y = pos[1].to_int_trunc();
    let span = body_span.max(Fx::from_int(8));
    let fwd_mults = [
        Fx::from_ratio(10, 10),
        Fx::from_ratio(20, 10),
        Fx::from_ratio(32, 10),
    ];
    let lat_mults = [
        Fx::from_ratio(-16, 10),
        Fx::from_ratio(-8, 10),
        Fx::ZERO,
        Fx::from_ratio(8, 10),
        Fx::from_ratio(16, 10),
    ];
    let mut any_hazard = false;
    let mut total_reads = 0u32;
    let step_cap = step_height.max(2);
    let span_i = span.to_int_trunc().max(8);
    let wall_cap = if solo_terrace_headroom && span_i <= 16 {
        step_cap + 3
    } else {
        step_cap.min(31)
    };
    let max_rise = if solo_terrace_headroom {
        (wall_cap + 2).clamp(12, 34)
    } else {
        (step_cap + 4).clamp(12, 34)
    };
    let center_drop = (step_cap.max(8) + 2).min(30);
    let side_drop = (step_cap.max(8) + 2).min(30);
    let steep_jump = if solo_terrace_headroom {
        (wall_cap + 1).max(span_i / 2 + 1)
    } else {
        (step_height.max(4) + 1).max(span_i / 2 + 1)
    };
    let mut prev_center_dh = 0i32;
    let mut probe_xz = [[[0i32; 2]; 5]; 3];
    let mut dh_grid = [[0i32; 5]; 3];
    let mut local_grid = [[0i32; 5]; 3];
    let mut bottom_grid = [[true; 5]; 3];
    let col_order = [2usize, 1, 0, 3, 4];
    for (r, &fm) in fwd_mults.iter().enumerate() {
        let df = span.mul(fm);
        for &c in &col_order {
            let lm = lat_mults[c];
            let dl = span.mul(lm);
            let wx = pos[0].add(df.mul(hc)).sub(dl.mul(hs)).to_int_trunc();
            let wz = pos[2].add(df.mul(hs)).add(dl.mul(hc)).to_int_trunc();
            let ref_y = if c == 2 {
                if r == 0 || !bottom_grid[r - 1][2] {
                    floor_y
                } else {
                    floor_y + dh_grid[r - 1][2]
                }
            } else {
                let inner = if c < 2 { c + 1 } else { c - 1 };
                if bottom_grid[r][inner] {
                    floor_y + dh_grid[r][inner]
                } else {
                    floor_y
                }
            };
            let drop_budget = if c == 2 { center_drop } else { side_drop };
            let sample =
                sample_terrain_probe(w, yielding, wx, wz, ref_y, max_rise, drop_budget);
            total_reads += sample.voxel_reads;
            let abs_dh = (ref_y - floor_y) + sample.dh;
            probe_xz[r][c] = [wx, wz];
            dh_grid[r][c] = abs_dh;
            local_grid[r][c] = sample.dh;
            bottom_grid[r][c] = sample.bottom_found;
            if !sample.bottom_found || sample.dh < -step_cap || sample.dh > wall_cap {
                any_hazard = true;
            }
            if c == 2 {
                if (abs_dh - prev_center_dh).abs() >= steep_jump {
                    any_hazard = true;
                }
                prev_center_dh = abs_dh;
            }
        }
    }
    let bump_thresh = (span_i / 3).max(4);
    for r in 0..2 {
        let cur = dh_grid[r][2];
        let d_left = cur - dh_grid[r][1];
        let d_right = cur - dh_grid[r][3];
        if d_left >= 2 && d_right >= 2 && d_left + d_right >= bump_thresh {
            let dh_prev = if r == 0 { 0 } else { dh_grid[r - 1][2] };
            let dh_next = dh_grid[r + 1][2];
            let d_back = cur - dh_prev;
            let d_fwd = cur - dh_next;
            if d_back >= 2 && d_fwd >= 2 && d_back + d_fwd >= bump_thresh {
                any_hazard = true;
            }
        }
    }
    (
        probe_xz,
        dh_grid,
        local_grid,
        bottom_grid,
        floor_y,
        any_hazard,
        total_reads,
    )
}

/// Sample the exact `3x5` world probe coordinates `[wx, wz]`, height deltas `dh`,
/// `bottom_found` flags, `floor_y`, total voxel reads, and terrain hazard trigger
/// used by `NavHead` (`0` snapshot bytes, pure integer/`Fx`).
pub fn inspect_nav_grid_detailed(
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    body_span: Fx,
    step_height: i32,
) -> (
    [[[i32; 2]; 5]; 3],
    [[i32; 5]; 3],
    [[bool; 5]; 3],
    i32,
    bool,
    u32,
) {
    let (probe_xz, dh_grid, _, bottom_grid, floor_y, any_hazard, total_reads) =
        inspect_nav_grid_detailed_with_local(w, yielding, pos, head, body_span, step_height, true);
    (
        probe_xz,
        dh_grid,
        bottom_grid,
        floor_y,
        any_hazard,
        total_reads,
    )
}

/// Sample the exact `3x5` world probe coordinates `[wx, wz]`, height deltas `dh`, `floor_y`,
/// and terrain hazard trigger used by `NavHead` (`0` snapshot bytes, pure integer/`Fx`).
pub fn inspect_nav_grid(
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    body_span: Fx,
    step_height: i32,
) -> ([[[i32; 2]; 5]; 3], [[i32; 5]; 3], i32, bool) {
    let (probe_xz, dh_grid, _, floor_y, any_hazard, _) =
        inspect_nav_grid_detailed(w, yielding, pos, head, body_span, step_height);
    (probe_xz, dh_grid, floor_y, any_hazard)
}

/// Extract the `32`-element `i8` exteroceptive + traffic feature vector for `NavHead`:
/// - `[0..15]` : `3 rows (ahead 1.0x, 2.0x, 3.2x span) × 5 cols (lateral -1.6, -0.8, 0, +0.8, +1.6 span)`
/// - `[15..27]`: `3` nearest neighbors (`dx, dz, closing_vx, cross_vz`)
/// - `[27..32]`: `vel/max_speed`, `yaw_diff`, `yaw_rate`, `leg_class`, `blocked_pressure`
///
/// Returns `(features, any_rough_or_traffic)` so `Hybrid` mode can skip `NavHead` (`0.00 us`)
/// on completely flat open terrain with zero nearby traffic!
#[allow(clippy::too_many_arguments)]
pub fn build_nav_features(
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    body_span: Fx,
    step_height: i32,
    neighbors: &[Option<NeighborEye>; 3],
    vel: Fx,
    max_speed: Fx,
    yaw_diff: i32,
    yaw_rate: i32,
    turn_limit: i32,
    total_legs: usize,
    blocked_ticks: u32,
) -> ([i8; NAV_IN], bool) {
    let mut x = [0i8; NAV_IN];
    let has_nb = neighbors.iter().any(Option::is_some);
    let solo_terrace_headroom = !has_nb;
    let step_cap = step_height.max(2);
    let span_i = body_span.max(Fx::from_int(8)).to_int_trunc().max(8);
    let wall_cap = if solo_terrace_headroom && span_i <= 16 {
        step_cap + 3
    } else {
        step_cap.min(31)
    };
    let dh_scale = step_cap * 2;
    let (_, dh_grid, local_grid, bottom_grid, _, any_hazard, _) =
        inspect_nav_grid_detailed_with_local(
            w,
            yielding,
            pos,
            head,
            body_span,
            step_height,
            solo_terrace_headroom,
        );
    for r in 0..3 {
        for c in 0..5 {
            let dh = dh_grid[r][c];
            let local_dh = local_grid[r][c];
            // Separate INT8 saturation from continuous walkable grade encoding:
            // unfound bottom / unsteppable local cliff jumps (`< -step_cap`) saturate to `-127`,
            // unsteppable local walls (`> wall_cap`) saturate to `+127`, while continuous walkable
            // slopes (`-step_cap <= local_dh <= wall_cap`) map smoothly inside `[-120..=120]`.
            let q = if !bottom_grid[r][c] || local_dh < -step_cap {
                -127
            } else if local_dh > wall_cap {
                127
            } else {
                ((i64::from(dh) * 127) / i64::from(dh_scale.max(1))).clamp(-120, 120) as i8
            };
            x[r * 5 + c] = q;
        }
    }

    for (k, nb) in neighbors.iter().enumerate() {
        let Some(nb) = nb else { continue };
        let base = 15 + k * 4;
        x[base] = nb.dx;
        x[base + 1] = nb.dz;
        x[base + 2] = nb.closing_vx;
        x[base + 3] = nb.cross_vz;
    }

    let spd_den = max_speed.max(Fx::ONE);
    x[27] = fx_ratio_i8(vel, spd_den);
    x[28] = ((i64::from(yaw_diff) * 127 / i64::from((angle::FULL / 4).max(1))).clamp(-127, 127))
        as i8;
    x[29] = ((i64::from(yaw_rate) * 127 / i64::from(turn_limit.max(1))).clamp(-127, 127)) as i8;
    x[30] = if total_legs <= 2 {
        -127
    } else if total_legs <= 4 {
        0
    } else {
        127
    };
    x[31] = ((i64::from(blocked_ticks.min(30)) * 127) / 30).clamp(0, 127) as i8;

    (x, any_hazard || has_nb)
}

/// Mirror a `NavHead` `32`-dim input under `z <-> -z` (`C2` bilateral reflection):
/// - Terrain grid columns swap `0 <-> 4` and `1 <-> 3` in each of the 3 rows;
/// - Neighbor lateral offsets `dz` and lateral speeds `cross_vz` negate;
/// - `yaw_diff` (`x[28]`) and `yaw_rate` (`x[29]`) negate.
#[inline]
pub fn mirror_nav_features(x: &[i8; NAV_IN]) -> [i8; NAV_IN] {
    let mut xm = *x;
    for r in 0..3 {
        let b = r * 5;
        xm.swap(b, b + 4);
        xm.swap(b + 1, b + 3);
    }
    for k in 0..3 {
        let b = 15 + k * 4;
        xm[b + 1] = xm[b + 1].saturating_neg();
        xm[b + 3] = xm[b + 3].saturating_neg();
    }
    xm[28] = xm[28].saturating_neg();
    xm[29] = xm[29].saturating_neg();
    xm
}

/// Evaluate Level-2 exteroceptive steering with exact `SE(2) x C2` bilateral equivariance.
#[allow(clippy::too_many_arguments)]
pub fn eval_nav_steering(
    ml: &Tuning,
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    body_span: Fx,
    step_height: i32,
    neighbors: &[Option<NeighborEye>; 3],
    vel: Fx,
    max_speed: Fx,
    yaw_diff: i32,
    yaw_rate: i32,
    turn_limit: i32,
    total_legs: usize,
    blocked_ticks: u32,
) -> NavSteering {
    if !nav_ml_active(ml) {
        return NavSteering::default();
    }
    let (x, any_hazard) = build_nav_features(
        w,
        yielding,
        pos,
        head,
        body_span,
        step_height,
        neighbors,
        vel,
        max_speed,
        yaw_diff,
        yaw_rate,
        turn_limit,
        total_legs,
        blocked_ticks,
    );
    // In `Hybrid` mode, stay 100% transparent (`0` neural work, zero trajectory perturbation)
    // on completely flat, traffic-free open ground!
    if ml.is_hybrid() && !any_hazard {
        return NavSteering::default();
    }

    let xm = mirror_nav_features(&x);
    let a = ml.eval_nav(&x);
    let b = ml.eval_nav(&xm);

    // Exact C2 parity: `o0` (speed_scale) & `o3` (turn_caution) are EVEN;
    // `o1` (steer_yaw_delta) & `o2` (veer_pref_bias) are ODD -> zero drift on symmetric ground!
    let o0 = (i32::from(a[0]) + i32::from(b[0])) / 2;
    let o1 = (i32::from(a[1]) - i32::from(b[1])) / 2;
    let o2 = (i32::from(a[2]) - i32::from(b[2])) / 2;
    let o3 = (i32::from(a[3]) + i32::from(b[3])) / 2;

    let has_neighbor = neighbors.iter().any(Option::is_some);
    // Only apply the right-hand passing symmetry breaker when truly dead-center head-on
    // (`|dz| <= 4`); for any off-center neighbor (`|dz| > 4`), exact `C2` antisymmetric `o1`
    // steers away from `dz` without ever steering right into a neighbor already at `dz > 4`.
    let head_on_center = neighbors[0]
        .is_some_and(|nb| nb.dx > 0 && nb.closing_vx > 8 && nb.dz.abs() <= 4);

    let weight = Fx::from_ratio(ml.nav_weight_milli, 1000);
    // Preserve 100% climbing pace on solo uneven terrain (steer around rocks instead of braking);
    // apply learned speed moderation specifically for multi-walker traffic yield/zipper crossings.
    let min_spd = Fx::from_ratio(ml.nav_speed_min_pct, 100);
    let speed_scale = if has_neighbor && o0 < 0 {
        let slow = Fx::from_ratio(-o0, 127).mul(weight);
        Fx::ONE.sub(Fx::ONE.sub(min_spd).mul(slow)).max(min_spd)
    } else {
        Fx::ONE
    };

    // Passing symmetry breaker: when two walkers approach dead-center head-on,
    // exact C2 odd antisymmetry would yield `o1 == 0`; `-o3` commits to the exact
    // same `-correction` shoulder as classical `traffic_hint` (`across == 0`)!
    let pass_break = if head_on_center && o3 > 0 {
        -((o3 / 2).clamp(0, 64))
    } else {
        0
    };
    let steer_signal = (o1 + pass_break).clamp(-127, 127);
    // For solo protruding-boulder avoidance (`!has_neighbor`, where `Hybrid` only activates on
    // sharp center obstacles), guarantee enough deflection to clear boulders even when traffic
    // `nav_weight_milli` is gentle; keep multi-walker traffic at exact `ml.nav_weight_milli`.
    let eff_steer_weight = if !any_hazard {
        0
    } else if !has_neighbor {
        ml.nav_weight_milli.max(125)
    } else {
        ml.nav_weight_milli
    };
    let max_yaw = ml.nav_steer_max_deg * angle::FULL / 360;
    let steer_yaw_delta = (i64::from(steer_signal)
        * i64::from(max_yaw)
        * i64::from(eff_steer_weight)
        / (127 * 1000)) as i32;
    let veer_pref_bias = ((o2 + pass_break) * eff_steer_weight / 1000).clamp(-127, 127);
    let turn_caution = Fx::from_ratio((o3 + 127).clamp(0, 254), 254).mul(weight);

    NavSteering {
        active: true,
        speed_scale,
        steer_yaw_delta,
        veer_pref_bias,
        turn_caution,
    }
}

#[inline]
pub fn foothold_ml_active(ml: &Tuning) -> bool {
    !ml.is_classical()
        && ml.foothold_weight_milli > 0
        && (ml.foot_b2[0] != 0 || ml.foot_w2.iter().any(|&w| w != 0))
}

#[inline]
pub(crate) fn foothold_ml_scores_width(ml: &Tuning, width: Fx) -> bool {
    let max_sole_width = Fx::from_int(if ml.is_full_ml() { 10 } else { 6 });
    width < max_sole_width && foothold_ml_active(ml)
}

/// Deterministic `sqrt`-free kinematic manipulability tie-break cost favoring
/// `~75%..85%` (`rho_opt = 0.64`) of `l1 + l2` while penalizing `> 96%`
/// hyperextension (`rho > 0.92`) and inner knee fold.
#[inline]
pub fn manipulability_cost(rig: &LegRig, local: V3, step_span: Fx) -> Fx {
    let reach = rig.l1.add(rig.l2).max(Fx::ONE);
    let reach_sq = reach.mul(reach).max(Fx(1));
    let cap = Fx::from_int(16_384);
    let dx = local.x.sub(rig.hip.x).max(cap.neg()).min(cap);
    let dy = local.y.sub(rig.hip.y).max(cap.neg()).min(cap);
    let dz = local.z.sub(rig.hip.z).max(cap.neg()).min(cap);
    let d_sq = dx.mul(dx).add(dy.mul(dy)).add(dz.mul(dz));
    let rho = d_sq.div(reach_sq).max(Fx::ZERO).min(Fx::from_int(2));

    let dev = rho.sub(Fx::from_ratio(16, 25));
    let bowl = dev.mul(dev).mul(Fx::from_ratio(1, 4));
    let over = rho.sub(Fx::from_ratio(23, 25)).max(Fx::ZERO);
    let hyper = over.mul(Fx::from_int(3));
    let min_len = rig.l1.sub(rig.l2).abs();
    let min_rho = min_len
        .mul(min_len)
        .div(reach_sq)
        .add(Fx::from_ratio(2, 25))
        .max(Fx::from_ratio(1, 5));
    let under = min_rho.sub(rho).max(Fx::ZERO);
    let fold = under.mul(Fx::from_int(2));

    let ref_span = step_span.max(Fx::from_ratio(1, 4)).min(Fx::from_int(16));
    let scale_sq = ref_span.mul(ref_span).mul(Fx::from_ratio(1, 4));
    scale_sq.mul(bowl.add(hyper).add(fold)).max(Fx::ZERO)
}

/// Evaluate candidate foothold priority adjustment inside `eval_rim_alternative`.
/// Purely spatial/kinematic (`progress`-independent -> 100% `RimTable` cache hits) and
/// bit-exactly `SE(2) x C2` bilaterally invariant across arbitrary headings and left/right legs.
#[allow(clippy::too_many_arguments)]
pub fn score_foothold_candidate(
    ml: &Tuning,
    rig: &LegRig,
    root: &Frame,
    nominal_world: Contact,
    clamped_local: V3,
    cand_world: V3,
    span: Fx,
    width: Fx,
    forward: V3,
    across: V3,
    sign_fwd: Fx,
    _progress: Fx,
    is_retracted: bool,
    base_cost: Fx,
) -> Fx {
    if ml.is_classical() {
        return base_cost;
    }
    let base_cost = base_cost.add(manipulability_cost(rig, clamped_local, span.min(width)));
    if !foothold_ml_scores_width(ml, width) {
        return base_cost;
    }
    let reach = rig.l1.add(rig.l2).max(Fx::ONE);
    let side_pos = rig.hip.z >= Fx::ZERO;
    let delta_w = cand_world.sub(nominal_world.pos);
    let dx_fwd = delta_w.dot(forward);
    let dz_across = delta_w.dot(across);
    let dz_lat_inward = if side_pos { dz_across.neg() } else { dz_across };
    let hip_dx = clamped_local.x.sub(rig.hip.x);
    let hip_dz = clamped_local.z.sub(rig.hip.z);
    let hip_sq = hip_dx.mul(hip_dx).add(hip_dz.mul(hip_dz));
    let reach_sq = reach.mul(reach).max(Fx(1));
    let min_len = rig.l1.sub(rig.l2).abs();
    let min_sq = min_len.mul(min_len);

    let mx = if rig.lane.min[0] != Fx::MIN && rig.lane.max[0] != Fx::MAX {
        let half = rig
            .lane
            .max[0]
            .sub(rig.lane.min[0])
            .mul(Fx::from_ratio(1, 2))
            .max(Fx(1));
        let mid = rig.lane.min[0].add(half);
        fx_ratio_i8(half.sub(clamped_local.x.sub(mid).abs()), half)
    } else {
        64
    };
    let mz = if rig.lane.min[1] != Fx::MIN && rig.lane.max[1] != Fx::MAX {
        let half = rig
            .lane
            .max[1]
            .sub(rig.lane.min[1])
            .mul(Fx::from_ratio(1, 2))
            .max(Fx(1));
        let mid = rig.lane.min[1].add(half);
        fx_ratio_i8(half.sub(clamped_local.z.sub(mid).abs()), half)
    } else {
        64
    };

    let up_fwd = root.y.dot(forward);
    let up_across = root.y.dot(across);
    let up_side = if side_pos { up_across } else { up_across.neg() };
    let uphill = delta_w
        .x
        .mul(root.y.x.neg())
        .add(delta_w.z.mul(root.y.z.neg()));
    let inward = if side_pos {
        clamped_local.z.sub(rig.ankle.z).neg()
    } else {
        clamped_local.z.sub(rig.ankle.z)
    };

    let x: [i8; FOOT_IN] = [
        fx_ratio_i8(dx_fwd, span.max(Fx::ONE)),
        fx_ratio_i8(dz_lat_inward, width.max(Fx::ONE)),
        fx_ratio_i8(clamped_local.x.sub(rig.ankle.x), reach),
        fx_ratio_i8(inward, reach),
        fx_ratio_i8(hip_sq.mul(Fx::from_int(2)).sub(reach_sq), reach_sq),
        mx,
        mz,
        if sign_fwd >= Fx::ZERO { 127 } else { -127 },
        fx_ratio_i8(up_fwd, Fx::from_ratio(1, 2)),
        fx_ratio_i8(up_side, Fx::from_ratio(1, 2)),
        fx_ratio_i8(rig.hip.x, reach),
        fx_ratio_i8(rig.hip.z.abs(), reach),
        fx_ratio_i8(uphill, span.max(Fx::ONE)),
        fx_ratio_i8(inward, width.max(Fx::ONE)),
        fx_ratio_i8(hip_sq.sub(min_sq), reach_sq),
        if is_retracted { 127 } else { -127 },
    ];

    let raw = ml.eval_foothold_raw(&x);
    let norm = (raw >> 6).clamp(-256, 256);
    let w_eff = if ml.is_full_ml() {
        ml.foothold_weight_milli
            .saturating_mul(2)
            .min(MAX_FOOTHOLD_WEIGHT_MILLI * 2)
    } else {
        ml.foothold_weight_milli.min(MAX_FOOTHOLD_WEIGHT_MILLI)
    };
    let frac = Fx::from_ratio(w_eff, 2000).mul(Fx::from_ratio(norm, 256));
    base_cost
        .add(base_cost.min(Fx::from_ratio(1, 8)).mul(frac))
        .max(Fx::ZERO)
}

#[derive(Clone, Copy, Default)]
pub struct LimpHullPlan {
    pub active: bool,
    pub speed_scale: Fx,
    pub sway_local_x: Fx,
    pub sway_local_z: Fx,
    pub preload_boost: Fx,
    pub lift_mult: Fx,
}

#[derive(Clone, Copy, Default)]
pub struct LimpLegMod {
    pub deadline_delta: Fx,
    pub ankle_dx: Fx,
    pub ankle_dz: Fx,
}

pub fn eval_limp_hull(
    ml: &Tuning,
    summary: &BodySummary,
    head: i32,
    hull_up: V3,
    hull_w: V3,
    gravity: Fx,
) -> LimpHullPlan {
    if ml.is_classical() {
        return LimpHullPlan {
            active: false,
            speed_scale: Fx::ONE,
            sway_local_x: Fx::ZERO,
            sway_local_z: Fx::ZERO,
            preload_boost: Fx::ZERO,
            lift_mult: Fx::ONE,
        };
    }
    let (up_l, du_l) = hull_tilt_and_rate_local(hull_up, hull_w, head);
    let mut x = [0i8; LIMP_HULL_IN];
    x[0..8].copy_from_slice(&summary.z_all);
    x[8..10].copy_from_slice(&summary.z_sup[0..2]);
    x[10..12].copy_from_slice(&summary.quad_com);
    x[12..14].copy_from_slice(&up_l);
    x[14..16].copy_from_slice(&du_l);
    x[16..24].copy_from_slice(&summary.balance);

    // Exact SE(2) x C2 bilateral equivariance across `z <-> -z` (`MorphoSymm`):
    // `quad_com[1]`, `up_l[1]`, `du_l[1]`, `balance[3]`, and `balance[5]` have odd z-parity;
    // longitudinal outputs (`out[0], out[1], out[3]`) are symmetrized (even), while lateral
    // sway (`out[2]`) is antisymmetrized (odd), guaranteeing `sway_local_z == 0` when symmetric
    // and exact mirror closed-loop counterbalance across left vs right limb loss & shoves!
    let mut xm = x;
    for idx in [11usize, 13, 15, 19, 21] {
        xm[idx] = xm[idx].saturating_neg();
    }
    let a = ml.eval_limp_hull(&x);
    let b = ml.eval_limp_hull(&xm);
    let out = [
        ((i32::from(a[0]) + i32::from(b[0])) / 2) as i8,
        ((i32::from(a[1]) + i32::from(b[1])) / 2) as i8,
        ((i32::from(a[2]) - i32::from(b[2])) / 2) as i8,
        ((i32::from(a[3]) + i32::from(b[3])) / 2) as i8,
    ];
    let min_spd = Fx::from_ratio(ml.limp_speed_min_pct, 100);
    let speed_scale = if out[0] < 0 {
        let throttle = Fx::from_ratio(-i32::from(out[0]), 127);
        Fx::ONE.sub(Fx::ONE.sub(min_spd).mul(throttle))
    } else {
        Fx::ONE
    };

    let max_sway = gravity.mul(Fx::from_ratio(ml.limp_sway_max_pct, 100));
    let sway_local_x = if out[1] >= 0 {
        max_sway.mul(Fx::from_ratio(i32::from(out[1]), 127))
    } else {
        max_sway.mul(Fx::from_ratio(-i32::from(out[1]), 127)).neg()
    };
    let sway_local_z = if out[2] >= 0 {
        max_sway.mul(Fx::from_ratio(i32::from(out[2]), 127))
    } else {
        max_sway.mul(Fx::from_ratio(-i32::from(out[2]), 127)).neg()
    };

    let lift_hi = Fx::from_ratio(ml.limp_lift_max_pct, 100);
    let lift_mult = if out[3] >= 0 {
        Fx::ONE.add(lift_hi.sub(Fx::ONE).mul(Fx::from_ratio(i32::from(out[3]), 127)))
    } else {
        Fx::ONE.sub(Fx::from_ratio(15, 100).mul(Fx::from_ratio(-i32::from(out[3]), 127)))
    };
    let preload_boost = Fx::from_ratio(i32::from(out[3]), 254);

    LimpHullPlan {
        active: true,
        speed_scale,
        sway_local_x,
        sway_local_z,
        preload_boost,
        lift_mult,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn eval_limp_leg(
    ml: &Tuning,
    summary: &BodySummary,
    leg_idx: usize,
    rig: &LegRig,
    foot: &Foot,
    is_lost: bool,
    is_buckled: bool,
    root: &Frame,
    phase: i32,
    gait_offset: &[i32; 4],
) -> LimpLegMod {
    if ml.is_classical() {
        return LimpLegMod::default();
    }
    let leg_emb = if leg_idx < STACK_LEGS {
        summary.leg_embs[leg_idx]
    } else {
        let (feat, _, _, _) = build_leg_features(
            rig,
            foot,
            is_lost,
            is_buckled,
            root,
            phase,
            gait_offset,
            summary.body_span,
        );
        ml.encode_leg(&feat)
    };
    let mut x = [0i8; LIMP_LEG_IN];
    x[0..8].copy_from_slice(&leg_emb);
    x[8..10].copy_from_slice(&summary.z_sup[0..2]);
    x[10..12].copy_from_slice(&summary.quad_com);
    x[12..16].copy_from_slice(&summary.z_sup[2..6]);
    x[16..24].copy_from_slice(&summary.balance);
    // Align global lateral CoM & quadrant offsets to this leg's own side (`+` = toward this leg's side)
    if rig.hip.z < Fx::ZERO {
        x[11] = x[11].saturating_neg();
        x[19] = x[19].saturating_neg();
        x[21] = x[21].saturating_neg();
    }

    let out = ml.eval_limp_leg(&x);
    let max_dd = Fx::from_ratio(ml.limp_deadline_bias_max_milli, 1000);
    let deadline_delta = max_dd.mul(Fx::from_ratio(i32::from(out[0]), 127));

    let reach = rig.l1.add(rig.l2);
    let span_x = if rig.lane.min[0] != Fx::MIN && rig.lane.max[0] != Fx::MAX {
        rig.lane.max[0].sub(rig.lane.min[0]).mul(Fx::from_ratio(1, 2))
    } else {
        reach.mul(Fx::from_ratio(1, 4))
    };
    let span_z = if rig.lane.min[1] != Fx::MIN && rig.lane.max[1] != Fx::MAX {
        rig.lane.max[1].sub(rig.lane.min[1]).mul(Fx::from_ratio(1, 2))
    } else {
        reach.mul(Fx::from_ratio(1, 4))
    };
    let quad_mag = i32::from(summary.quad_com[0].unsigned_abs())
        .max(i32::from(summary.quad_com[1].unsigned_abs()));
    let quad_scale = Fx::from_ratio(24 + quad_mag, 151).min(Fx::ONE);
    let cap = Fx::from_ratio(ml.limp_stance_bias_max_pct, 100).mul(quad_scale);
    let ankle_dx = span_x.mul(cap).mul(Fx::from_ratio(i32::from(out[1]), 127));
    // `out[2] > 0` shifts ankle inward toward centerline (`-sign(hip.z)`): exact left/right symmetry!
    let inward_dz = span_z.mul(cap).mul(Fx::from_ratio(i32::from(out[2]), 127));
    let ankle_dz = if rig.hip.z >= Fx::ZERO {
        inward_dz.neg()
    } else {
        inward_dz
    };

    LimpLegMod {
        deadline_delta,
        ankle_dx,
        ankle_dz,
    }
}

/// Discrete opening subgoal action selected by `DamageRouteHead` when a walker with asymmetric
/// leg damage receives a fresh `Move` order.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageRouteAction {
    Direct = 0,
    WideAway = 1,
    BackShortAway = 2,
}

/// Extracted `SE(2) x C2` heading-relative `INT8` feature vector and candidate world subgoals
/// for `DamageRouteHead` (`0` snapshot bytes, pure integer / `Fx`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRouteContext {
    pub features: [i8; DMG_ROUTE_IN],
    pub away_sign: i32,
    pub has_hip_debris: bool,
    pub wide_waypoint: [i32; 2],
    pub back_short_waypoint: Option<[i32; 2]>,
}

#[inline]
pub fn compute_damage_route_waypoint(
    w: &World,
    pos: [Fx; 3],
    head: i32,
    away_sign: i32,
    goal_fwd: Fx,
    edge: i32,
    forward: i32,
    across: i32,
) -> Option<[i32; 2]> {
    let min_fwd = (forward.max(0) + across.abs() + 58).max(240);
    if away_sign == 0 || goal_fwd < Fx::from_int(min_fwd) {
        return None;
    }
    let (hc, hs) = crate::ride::heading_of(head);
    let df = Fx::from_int(forward);
    let dl = Fx::from_int(away_sign * across);
    let wx = pos[0].add(df.mul(hc)).sub(dl.mul(hs)).to_int_trunc();
    let wz = pos[2].add(df.mul(hs)).add(dl.mul(hc)).to_int_trunc();
    let max_x = w.nx as i32 - edge;
    let max_z = w.nz as i32 - edge;
    (wx >= edge && wz >= edge && wx < max_x && wz < max_z).then_some([wx, wz])
}

/// Build the 24-dim `SE(2) x C2` `INT8` feature vector and candidate subgoals for an
/// asymmetrically damaged walker starting a move toward `to`.
/// Returns `None` for intact walkers, laterally symmetric leg loss (`net missing hip.z == 0`),
/// or short-range moves where the wide opening waypoint falls outside the arena or past `to`.
#[allow(clippy::too_many_arguments)]
pub fn build_damage_route_context(
    w: &World,
    yielding: &[voxel::store::Mat],
    pos: [Fx; 3],
    head: i32,
    to: [i32; 2],
    edge: i32,
    rigs: &[LegRig],
    lost: &[bool],
    buckled: &[bool],
    phase: i32,
    gait_offset: &[i32; 4],
    step_height: i32,
    has_hip_debris: bool,
    has_ahead_blocker: bool,
    away_flank_clear: bool,
) -> Option<DamageRouteContext> {
    if rigs.is_empty() {
        return None;
    }
    let mut body_span = Fx::from_int(8);
    let mut healthy_cnt = 0i32;
    let mut missing_cnt = 0i32;
    let mut missing_x = Fx::ZERO;
    let mut missing_z = Fx::ZERO;
    let mut primary_missing: Option<&LegRig> = None;
    let mut primary_abs_z = Fx::ZERO;

    for (i, rig) in rigs.iter().enumerate() {
        body_span = body_span.max(rig.hip.x.abs()).max(rig.hip.z.abs());
        let is_damaged = lost.get(i).copied().unwrap_or(false)
            || buckled.get(i).copied().unwrap_or(false);
        if is_damaged {
            missing_cnt += 1;
            missing_x = missing_x.add(rig.hip.x);
            missing_z = missing_z.add(rig.hip.z);
            let az = rig.hip.z.abs();
            if primary_missing.is_none() || az > primary_abs_z {
                primary_missing = Some(rig);
                primary_abs_z = az;
            }
        } else {
            healthy_cnt += 1;
        }
    }
    if missing_cnt == 0 || healthy_cnt == 0 || missing_z == Fx::ZERO {
        return None;
    }
    let away_sign = if missing_z > Fx::ZERO { -1 } else { 1 };
    let (hc, hs) = crate::ride::heading_of(head);
    let dx_w = Fx::from_int(to[0]).sub(pos[0]);
    let dz_w = Fx::from_int(to[1]).sub(pos[2]);
    let goal_fwd = dx_w.mul(hc).add(dz_w.mul(hs));
    let goal_left = dz_w.mul(hc).sub(dx_w.mul(hs));
    let goal_away = if away_sign > 0 { goal_left } else { goal_left.neg() };
    let goal_dist = dx_w.mul(dx_w).add(dz_w.mul(dz_w)).sqrt().max(Fx::ONE);

    // Wide detour: (+82 fwd, +100 away) -> clears ~62 units laterally before `rem <= 38` handover.
    let wide_waypoint =
        compute_damage_route_waypoint(w, pos, head, away_sign, goal_fwd, edge, 82, 100)?;
    // Short retreat: (-16 fwd, +72 away) -> clears ~34..38 units laterally when limb debris sits by hip.
    let back_short_waypoint = if has_hip_debris {
        compute_damage_route_waypoint(w, pos, head, away_sign, goal_fwd, edge, -16, 72)
    } else {
        None
    };

    let m_div = Fx::from_int(missing_cnt);
    let mean_mx = missing_x.div(m_div);
    let mean_mz = missing_z.div(m_div).abs();
    let total_legs = rigs.len() as i32;
    let healthy_ratio = ((healthy_cnt * 254 / total_legs.max(1)) - 127).clamp(-127, 127) as i8;

    let primary_rig = primary_missing.unwrap();
    let miss_phase = angle::norm(
        phase.wrapping_sub(
            gait_offset[primary_rig.support.min(3)].wrapping_add(primary_rig.phase_shift),
        ),
    );
    let leg_class = if total_legs <= 2 {
        -127
    } else if total_legs <= 4 {
        0
    } else {
        127
    };

    // 3D voxel corridor probes in `(u_fwd, u_away)` frame:
    // 3 lanes: `[-48 (crippled), 0 (direct), +84 (away detour)]` x 4 stations `[36, 84, 156, 240]`
    // plus the short-retreat pocket `(-18 fwd, +64 away)`.
    let floor_y = pos[1].to_int_trunc();
    let step_cap = step_height.max(4);
    let max_rise = (step_cap * 4).clamp(16, 40);
    let max_drop = (step_cap * 4).clamp(16, 40);
    let dh_scale = (step_cap * 3).max(8);
    let wall_cap = step_cap + 2;

    let lanes = [-48i32, 0, 84];
    let stations = [36i32, 84, 156, 240];
    let mut lane_dh = [[0i32; 4]; 3];
    let mut lane_local = [[0i32; 4]; 3];
    let mut lane_ok = [[true; 4]; 3];
    let mut tall_obstacles = 0i32;

    for (li, &lat_away) in lanes.iter().enumerate() {
        let dl = Fx::from_int(away_sign * lat_away);
        let mut ref_y = floor_y;
        for (si, &fwd) in stations.iter().enumerate() {
            let df = Fx::from_int(fwd);
            let wx = pos[0].add(df.mul(hc)).sub(dl.mul(hs)).to_int_trunc();
            let wz = pos[2].add(df.mul(hs)).add(dl.mul(hc)).to_int_trunc();
            let sample = sample_terrain_probe(w, yielding, wx, wz, ref_y, max_rise, max_drop);
            let abs_dh = (ref_y - floor_y) + sample.dh;
            lane_dh[li][si] = abs_dh;
            lane_local[li][si] = sample.dh;
            lane_ok[li][si] = sample.bottom_found;
            if sample.dh > wall_cap {
                if li == 1 {
                    tall_obstacles += 2;
                } else if li == 2 {
                    tall_obstacles -= 1;
                }
            }
            if sample.bottom_found {
                ref_y = floor_y + abs_dh;
            }
        }
    }

    let quant_dh = |v: i32, scale: i32| -> i8 {
        ((i64::from(v) * 127) / i64::from(scale.max(1))).clamp(-127, 127) as i8
    };
    let lane_rough = |li: usize, s0: usize, s1: usize| -> i8 {
        let mut worst = 0i32;
        for s in s0..=s1 {
            let penalty = if !lane_ok[li][s] {
                dh_scale
            } else {
                lane_local[li][s].abs()
            };
            worst = worst.max(penalty);
        }
        (((i64::from(worst) * 254) / i64::from(dh_scale.max(1))) - 127).clamp(-127, 127) as i8
    };

    let ret_df = Fx::from_int(-18);
    let ret_dl = Fx::from_int(away_sign * 64);
    let ret_wx = pos[0].add(ret_df.mul(hc)).sub(ret_dl.mul(hs)).to_int_trunc();
    let ret_wz = pos[2].add(ret_df.mul(hs)).add(ret_dl.mul(hc)).to_int_trunc();
    let ret_sample = sample_terrain_probe(w, yielding, ret_wx, ret_wz, floor_y, max_rise, max_drop);
    let retreat_pocket_safety = if !ret_sample.bottom_found
        || ret_sample.dh < -step_cap
        || ret_sample.dh > wall_cap
        || back_short_waypoint.is_none()
    {
        -127
    } else {
        (120 - (ret_sample.dh.abs() * 120 / step_cap.max(1))).clamp(-120, 120) as i8
    };

    let mut x = [0i8; DMG_ROUTE_IN];
    // [0..6]: Goal geometry in `(u_fwd, u_away)` frame
    x[0] = fx_ratio_i8(goal_fwd, Fx::from_int(512));
    x[1] = fx_ratio_i8(goal_away, Fx::from_int(240));
    x[2] = fx_ratio_i8(goal_away.abs(), Fx::from_int(240));
    x[3] = fx_ratio_i8(goal_dist, Fx::from_int(640));
    x[4] = fx_ratio_i8(goal_fwd, goal_dist);
    x[5] = fx_ratio_i8(goal_away, goal_dist);
    // [6..12]: Damaged morphology & intrinsic gait phase of missing support
    x[6] = healthy_ratio;
    x[7] = fx_ratio_i8(mean_mx, body_span);
    x[8] = fx_ratio_i8(mean_mz, body_span);
    x[9] = fx_ratio_i8(angle::cos(miss_phase), Fx::ONE);
    x[10] = fx_ratio_i8(angle::sin(miss_phase), Fx::ONE);
    x[11] = leg_class;
    // [12..15]: Real detached-limb debris & flank clearance
    x[12] = if has_hip_debris { 127 } else { -127 };
    x[13] = if has_ahead_blocker { 127 } else { -127 };
    x[14] = if away_flank_clear { 127 } else { -127 };
    // [15..24]: 3D voxel terrain corridor profile
    x[15] = lane_rough(1, 0, 1);
    x[16] = lane_rough(1, 2, 3);
    x[17] = quant_dh(lane_dh[1][3], dh_scale * 2);
    x[18] = lane_rough(0, 0, 2);
    x[19] = lane_rough(2, 0, 1);
    x[20] = quant_dh(lane_dh[2][1], dh_scale);
    x[21] = quant_dh(lane_dh[2][1] - lane_dh[0][1], dh_scale);
    x[22] = (tall_obstacles * 32).clamp(-127, 127) as i8;
    x[23] = retreat_pocket_safety;

    Some(DamageRouteContext {
        features: x,
        away_sign,
        has_hip_debris,
        wide_waypoint,
        back_short_waypoint,
    })
}

/// Evaluate `DamageRouteHead` on an extracted [`DamageRouteContext`], returning the chosen
/// [`DamageRouteAction`] and optional world subgoal `[wx, wz]`.
#[inline]
pub fn eval_damage_start_route(
    ml: &Tuning,
    ctx: &DamageRouteContext,
) -> (DamageRouteAction, Option<[i32; 2]>) {
    if !ml.damage_route_active() {
        return (DamageRouteAction::Direct, None);
    }
    let scores = ml.eval_damage_route(&ctx.features);
    let s0 = i32::from(scores[0]);
    let s1 = i32::from(scores[1]);
    let s2 = i32::from(scores[2]);
    let mut best_action = DamageRouteAction::Direct;
    let mut best_score = s0.saturating_add(ml.damage_route_margin);
    if s1 > best_score {
        best_action = DamageRouteAction::WideAway;
        best_score = s1;
    }
    if ctx.back_short_waypoint.is_some() && s2 > best_score {
        best_action = DamageRouteAction::BackShortAway;
    }
    match best_action {
        DamageRouteAction::Direct => (DamageRouteAction::Direct, None),
        DamageRouteAction::WideAway => (DamageRouteAction::WideAway, Some(ctx.wide_waypoint)),
        DamageRouteAction::BackShortAway => (DamageRouteAction::BackShortAway, ctx.back_short_waypoint),
    }
}

#[cfg(test)]
#[path = "walking_ml_tests.rs"]
mod walking_ml_tests;
