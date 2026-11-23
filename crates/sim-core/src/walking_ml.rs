//! Deterministic fixed-point feature extraction and evaluation for `modding::walking_ml`.
//!
//! All arithmetic is pure integer / `Fx` (`Q32.32`), `#![forbid(unsafe_code)]`,
//! stateless across ticks (zero snapshot bytes), and morphology-agnostic across
//! arbitrary leg counts `1..=256`.

use crate::damage::Frame;
use crate::gait::{Contact, Foot, LegRig};
use fx::{angle, Fx};
use modding::walking_ml::{
    Tuning, FOOT_IN, LEG_EMB, LEG_IN, LIMP_HULL_IN, LIMP_LEG_IN, MOTOR_IN,
};
use nav::vehicle::transition::Reason as TransitionReason;
use phys::V3;

const STACK_LEGS: usize = 16;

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
        Some(TransitionReason::WindowUnready) | Some(TransitionReason::Diagonal) => 64,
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
    pub weight: Fx,
    pub biped: bool,
    pub full_ml: bool,
    pub allow_fast_unready: bool,
    pub octopod_unready: bool,
    pub multipod_unready: bool,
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
    let weight = Fx::from_ratio(ml.motor_weight_milli, 1000);
    let biped = summary.total_legs < 4;
    let multipod = summary.total_legs > 4;
    let allow_fast_unready = biped && summary.balance[1] < 0;
    let octopod_unready = summary.total_legs >= 8 && summary.balance[1] <= 64;
    let multipod_unready = multipod && summary.balance[1] <= 44;

    MotorPrefs {
        speed_share_pref,
        yaw_share_pref,
        veer_sign_pref,
        veer_weight,
        turn_vs_vel_mix,
        hold_bias,
        weight,
        biped,
        full_ml: ml.is_full_ml(),
        allow_fast_unready,
        octopod_unready,
        multipod_unready,
    }
}

impl MotorPrefs {
    /// Proactive cruise-speed pacing in [`LocomotionMode::Ml`] when navigating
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

    #[inline]
    pub fn window_limits(&self, refusal: Option<TransitionReason>) -> (usize, usize, usize) {
        if self.weight <= Fx::ZERO || !matches!(refusal, Some(TransitionReason::WindowUnready)) {
            (usize::MAX, 0, usize::MAX)
        } else if self.allow_fast_unready && self.hold_bias < Fx::from_ratio(-48, 127) {
            (1, 0, 1)
        } else if self.octopod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
            (2, 0, usize::MAX)
        } else if self.multipod_unready && self.hold_bias < Fx::from_ratio(64, 127) {
            (6, 0, usize::MAX)
        } else {
            (usize::MAX, 0, usize::MAX)
        }
    }

    #[inline]
    pub fn adjust_trial_cost(&self, speed_share: Fx, yaw_share: Fx, base_cost: Fx) -> Fx {
        if self.weight <= Fx::ZERO || !self.biped {
            return base_cost;
        }
        let w = self.weight.min(Fx::from_ratio(180, 1000));
        let ds = speed_share.sub(self.speed_share_pref).abs();
        let dy = yaw_share.sub(self.yaw_share_pref).abs();
        let mix_s = Fx::ONE.add(self.turn_vs_vel_mix.neg().mul(Fx::from_ratio(1, 2)));
        let mix_y = Fx::ONE.add(self.turn_vs_vel_mix.mul(Fx::from_ratio(1, 2)));
        let penalty = ds.mul(ds).mul(mix_s).add(dy.mul(dy).mul(mix_y));
        base_cost.add(penalty.mul(w)).max(Fx::ZERO)
    }

    #[inline]
    pub fn adjust_hold_cost(&self, base_cost: Fx) -> Fx {
        if self.weight <= Fx::ZERO || !self.biped {
            return base_cost;
        }
        let c = self.adjust_trial_cost(Fx::ONE, Fx::ZERO, base_cost);
        let hb = self.hold_bias.clamp(Fx::from_ratio(-8, 127), Fx::ONE);
        c.add(hb.mul(self.weight.min(Fx::from_ratio(120, 1000))))
            .max(Fx::ZERO)
    }

    #[inline]
    pub fn adjust_veer_cost(&self, deg: i32, base_cost: Fx) -> Fx {
        if self.weight <= Fx::ZERO || !self.biped {
            return base_cost;
        }
        let same_side =
            (deg > 0 && self.veer_sign_pref > 0) || (deg < 0 && self.veer_sign_pref < 0);
        let mag = Fx::from_ratio(self.veer_sign_pref.abs(), 127).mul(self.veer_weight);
        let bonus = mag.mul(self.weight.min(Fx::from_ratio(120, 1000)));
        if same_side {
            base_cost.sub(bonus).max(Fx::ZERO)
        } else {
            base_cost.add(bonus)
        }
    }
}

#[inline]
pub fn foothold_ml_active(ml: &Tuning) -> bool {
    !ml.is_classical()
        && ml.foothold_weight_milli > 0
        && (ml.foot_b2[0] != 0 || ml.foot_w2.iter().any(|&w| w != 0))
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
    let max_sole_width = if ml.is_full_ml() {
        Fx::from_int(10)
    } else {
        Fx::from_int(6)
    };
    if !foothold_ml_active(ml) || width >= max_sole_width {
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
        ml.foothold_weight_milli.saturating_mul(2).min(160)
    } else {
        ml.foothold_weight_milli.min(80)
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

#[cfg(test)]
#[path = "walking_ml_tests.rs"]
mod walking_ml_tests;
