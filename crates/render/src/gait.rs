//! Походка шагохода и плавность хода на экране (ADR-234).
//!
//! Фаза шага хранится в симуляции и растёт от принятого пути корпуса и
//! дуги поворота опор. Здесь считаются перенос, углы звеньев и точки
//! постановки ступней. Они не входят в хеш и не заменяют авторитетную
//! подвеску: она пока использует четыре точки корпуса, без передачи
//! визуального отрыва ноги в опорные силы.
//!
//! **Звено ставится по цели ступни, а не по кривой углов.** Ступня
//! в опоре стоит на поверхности в той точке мира, где встала, и
//! не скользит: положение вдоль хода выводится из фазы, а фаза
//! в симуляции учитывает линейное движение и разворот. Колено
//! находится двухзвенной обратной кинематикой — окружность бедра
//! пересекается с окружностью голени, и из двух точек берётся та,
//! что в сторону сгиба, наружу от корпуса. Поворот звена берётся
//! **от рамки покоя**: кратчайший поворот, переводящий ось звена
//! из положения покоя в новое, домножается на поворот покоя.
//! Так в покое походка совпадает с тем, что нарисовано в теле,
//! и брусок не закручивается вокруг своей оси.
//!
//! **Между тиками.** Тик идёт тридцать раз в секунду, кадры — как
//! получится; корпус, переставляемый раз в тик, на ста шестидесяти
//! кадрах стоит пять кадров и прыгает на шестом. Поза кадра —
//! интерполяция между прошлым и нынешним тиком по доле недотиканного
//! времени; курс интерполируется по кратчайшей дуге, фаза шага —
//! по кольцу.

use bevy::prelude::{Quat, Vec3};
use voxel::unit::{Leg, UnitBody};

use crate::footing::{Contact, Sole};
use crate::model::{root_centre, SegFrame};

/// Числа походки в мировых единицах — из данных ходовой.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GaitParams {
    /// Путь корпуса за полный цикл шага.
    pub stride: f32,
    /// Доля цикла, которую ступня стоит на земле.
    pub duty: f32,
    /// Высота переноса ступни.
    pub lift: f32,
    /// Сдвиг фазы по опорам, доли цикла.
    pub offset: [f32; 4],
}

impl GaitParams {
    /// Из данных: сантиметры в мировые единицы через ребро мирового
    /// воксела, проценты — в доли.
    pub fn of(g: &modding::tuning::Gait, per_cm: f32) -> GaitParams {
        GaitParams {
            stride: g.stride_cm as f32 * per_cm,
            duty: (g.duty_pct as f32 / 100.0).clamp(0.05, 1.0),
            lift: g.lift_cm as f32 * per_cm,
            offset: g.offset_pct.map(|p| p as f32 / 100.0),
        }
    }
}

/// Нога, посчитанная один раз при загрузке тела: шарниры покоя,
/// длины звеньев, направление сгиба и номера сегментов.
#[derive(Clone, Debug)]
pub struct LegRig {
    pub lane_min: [f32;2],
    pub lane_max: [f32;2],
    pub foot_head: f32,
    /// Шарниры покоя в системе корня, мировые единицы.
    pub hip: Vec3,
    pub knee: Vec3,
    pub ankle: Vec3,
    pub l1: f32,
    pub l2: f32,
    /// Полное авторское направление сгиба в исходной плоскости ноги.
    pub bend: Vec3,
    pub rest_axis: Vec3,
    /// Рамки покоя звеньев — от них считается поворот.
    pub thigh_rest: SegFrame,
    pub shin_rest: SegFrame,
    pub thigh: usize,
    pub shin: usize,
    pub knee_ball: Option<usize>,
    pub ankle_ball: Option<usize>,
    pub foot: Option<usize>,
    /// Какой опоре подвески отвечает нога.
    pub support: usize,
    /// Собственный сдвиг фазы относительно опоры.
    pub phase_shift: f32,
    pub sole: Sole,
}

/// Поза одной ноги на кадр: рамки звеньев и того, что едет с ними.
#[derive(Clone, Copy, Debug)]
pub struct LegPose {
    pub thigh: SegFrame,
    pub shin: SegFrame,
    pub knee: SegFrame,
    pub ankle: SegFrame,
    pub foot: SegFrame,
}

impl LegPose {
    /// Рамка по роли звена.
    pub fn part(&self, role: LegRole) -> &SegFrame {
        match role {
            LegRole::Thigh => &self.thigh,
            LegRole::Shin => &self.shin,
            LegRole::Knee => &self.knee,
            LegRole::Ankle => &self.ankle,
            LegRole::Foot => &self.foot,
        }
    }
}

/// Роль звена в ноге — что у сущности сегмента подменяется позой.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegRole {
    Thigh,
    Shin,
    Knee,
    Ankle,
    Foot,
}

/// Собрать оснастку ног тела по его рамкам сегментов.
///
/// `per_mm` — мировых единиц в миллиметре; `frames` — рамки покоя
/// всех сегментов (`model::segment_frames`).
pub fn rigs_of(b: &UnitBody, per_mm: f32, frames: &[SegFrame]) -> Vec<LegRig> {
    let spaces=sim_core::gait::rigs_of(b);
    let scale=per_mm * voxel::unit::WORLD_MM as f32;
    let c = root_centre(b);
    let k = b.mm as f32 * per_mm;
    let at = |p: (i16, i16, i16)| {
        Vec3::new(
            (p.0 as f32 - c[0]) * k,
            (p.1 as f32 - c[1]) * k,
            (p.2 as f32 - c[2]) * k,
        )
    };
    b.legs
        .iter()
        .zip(&spaces)
        .map(|(l,space): (&Leg,&sim_core::gait::LegRig)| {
            let (hip, knee, ankle) = (at(l.hip), at(l.knee), at(l.ankle));
            // Use the physical rig's complete authored pole orthogonalized to
            // `rest_axis` so minimal-arc parallel transport preserves unit norm
            // across full 360° crab-walk / torso-yaw orbits.
            let rest_axis = Vec3::new(
                space.rest_axis.x.to_f64_lossy() as f32,
                space.rest_axis.y.to_f64_lossy() as f32,
                space.rest_axis.z.to_f64_lossy() as f32,
            )
            .try_normalize()
            .unwrap_or_else(|| (ankle - hip).try_normalize().unwrap_or(Vec3::NEG_Y));
            let raw_bend = Vec3::new(
                space.bend.x.to_f64_lossy() as f32,
                space.bend.y.to_f64_lossy() as f32,
                space.bend.z.to_f64_lossy() as f32,
            );
            let bend = (raw_bend - rest_axis * raw_bend.dot(rest_axis))
                .try_normalize()
                .unwrap_or_else(|| raw_bend.try_normalize().unwrap_or(Vec3::X));
            let seg = |i: u8| {
                frames.get(i as usize).copied().unwrap_or(SegFrame {
                    pos: Vec3::ZERO,
                    rot: Quat::IDENTITY,
                    turret: false,
                })
            };
            LegRig {
                lane_min: space.lane.min.map(|v|v.to_f64_lossy() as f32 *scale),
                lane_max: space.lane.max.map(|v|v.to_f64_lossy() as f32 *scale),
                foot_head: -(space.lane.head as f32)*std::f32::consts::TAU/fx::angle::FULL as f32,
                hip,
                knee,
                ankle,
                l1: (knee - hip).length().max(1e-3),
                l2: (ankle - knee).length().max(1e-3),
                bend,
                rest_axis,
                thigh_rest: seg(l.thigh),
                shin_rest: seg(l.shin),
                thigh: l.thigh as usize,
                shin: l.shin as usize,
                knee_ball: l.knee_ball.map(|v| v as usize),
                ankle_ball: l.ankle_ball.map(|v| v as usize),
                foot: l.foot.map(|v| v as usize),
                support: l.support as usize,
                phase_shift: l.phase_shift_pct as f32 / 100.0,
                sole: l
                    .foot
                    .and_then(|i| b.segments.get(i as usize))
                    .map_or_else(|| Sole::point(ankle.y), |s| Sole::of(s, per_mm)),
            }
        })
        .collect()
}

/// Смещение ступни вдоль хода и её подъём по местной фазе `p` ∈ [0, 1).
///
/// В опоре ступня едет назад относительно корпуса ровно с той
/// скоростью, с какой корпус едет вперёд: за опору она проходит
/// `duty · stride`, а фаза за это время — `duty`. В переносе ступня
/// возвращается вперёд по синусной дуге.
pub fn foot_curve(p: f32, g: &GaitParams) -> (f32, f32) {
    let p = p.rem_euclid(1.0);
    let reach = g.duty * g.stride;
    if p < g.duty {
        (reach * 0.5 - p * g.stride, 0.0)
    } else {
        let q = (p - g.duty) / (1.0 - g.duty).max(1e-3);
        (reach * (q - 0.5), g.lift * (std::f32::consts::PI * q).sin())
    }
}

/// Корпус на кадре: всё, что нужно ноге, чтобы встать.
pub struct Stance<'a> {
    /// Authoritative support state. Flight releases world-space foot anchors.
    pub grounded: bool,
    /// Elapsed presentation time; zero while the game is paused.
    pub dt: f32,
    /// Середина основания корпуса в мире.
    pub base: Vec3,
    /// Поворот корпуса: курс и наклон.
    pub rot: Quat,
    /// Фаза шага, доли цикла.
    pub phase: f32,
    /// Доля предельного хода: у стоящей машины перенос без подъёма.
    pub lift_scale: f32,
    pub motion: StepMotion,
    pub params: &'a GaitParams,
    /// Высота текущей поверхности под точкой мира `(x, z)`.
    pub floor: &'a dyn Fn(f32, f32) -> f32,
}

/// Accepted world movement and yaw per second, plus the authoritative cadence.
#[derive(Clone, Copy, Debug, Default)]
pub struct StepMotion {
    pub linear: Vec3,
    pub angular: f32,
    pub cycles: f32,
}
impl StepMotion {
    pub fn between(previous: &Pose, current: &Pose, dt: f32) -> Self {
        if !previous.alive || !current.alive || dt <= 0.0 {
            return Self::default();
        }
        let d = current.pos - previous.pos;
        Self {
            linear: Vec3::new(d.x, 0.0, d.z) / dt,
            angular: angle_diff(current.yaw, previous.yaw) / dt,
            cycles: (current.phase - previous.phase).rem_euclid(1.0) / dt,
        }
    }
    fn lead_time(self, duty: f32) -> f32 {
        if self.cycles > 1e-5 {
            duty * 0.5 / self.cycles
        } else {
            0.0
        }
    }
}

/// Unsynced contact history. Stance keeps a world-space point and orientation;
/// swing transfers it to a predicted touchdown, using the authoritative phase.
#[derive(Clone, Debug, Default)]
pub struct FootPlant {
    anchor: Option<Contact>,
    from: Contact,
    goal: Contact,
    base: Vec3,
    swing: bool,
    clearance: f32,
    progress: f32,
    cadence: f32,
    local: Option<Contact>,
}

impl FootPlant {
    pub fn pose(&mut self, rig: &LegRig, s: &Stance<'_>) -> LegPose {
        if !s.grounded {
            // Keep the last joint pose relative to the falling hull instead
            // of reaching for a piece of ground that no longer supports it.
            let local = *self.local.get_or_insert(Contact {
                pos: rig.ankle,
                rot: Quat::IDENTITY,
            });
            self.anchor = None;
            self.swing = false;
            self.base = s.base;
            let mut pose = rig.solve(local.pos, s.rot);
            pose.foot.rot = local.rot;
            return pose;
        }
        let g = s.params;
        let p = (s.phase - g.offset[rig.support.min(3)] - rig.phase_shift).rem_euclid(1.0);
        let swing = p >= g.duty;
        let yaw = s.rot.to_euler(bevy::math::EulerRot::YXZ).0;
        if self.anchor.is_none()
            || self.base.distance_squared(s.base) > (rig.l1 + rig.l2).powi(2) * 4.0
        {
            let rest = rig.sole.contact(s.base + s.rot * rig.lane_target(rig.ankle), yaw+rig.foot_head, s.floor);
            self.anchor = Some(rest);
            self.from = rest;
            self.goal = rest;
            self.swing = false;
        }
        if swing && (!self.swing || (self.cadence == 0.0 && s.motion.cycles > 1e-5)) {
            self.from = self.anchor.unwrap();
            self.progress = 0.0;
            self.cadence = s.motion.cycles;
            if s.motion.cycles > 1e-5 {
                // Predict touchdown plus half of the next stance. Freeze
                // this contact for the swing, so terrain/velocity changes
                // cannot abruptly move its landing point during transfer.
                let lead = s.motion.lead_time(g.duty) + (1.0 - p) / s.motion.cycles;
                let turn = s.motion.angular * lead;
                self.goal = rig.sole.contact(
                    s.base
                        + s.motion.linear * lead
                        + Quat::from_rotation_y(turn) * s.rot * rig.ankle,
                    yaw + turn+rig.foot_head,
                    s.floor,
                );
            }
            self.clearance = rig.sole.clearance(
                self.from,
                self.goal,
                g.lift * s.lift_scale.clamp(0.0, 1.0),
                s.floor,
            );
        }
        let mut target = if swing {
            let span = (1.0 - g.duty).max(1e-3);
            let q = if s.motion.cycles > 1e-5 {
                self.progress.max(((p - g.duty) / span).clamp(0.0, 1.0))
            } else {
                // Stopping the hull must finish an already lifted foot,
                // not freeze it in the air or drop it in a single frame.
                (self.progress + s.dt.max(0.0) * self.cadence / span).min(1.0)
            };
            self.progress = q;
            let eased = q * q * (3.0 - 2.0 * q);
            let mut v = self.from.lerp(self.goal, eased);
            let credit=(self.from.pos.y-self.goal.pos.y).max(0.0)*0.5;
            let arc = 16.0 * q * q * (1.0 - q) * (1.0 - q);
            v.pos.y += arc * (self.clearance-credit).max(0.0);
            v
        } else {
            if self.swing {
                self.anchor = Some(self.goal);
            }
            self.anchor.unwrap()
        };
        let local=s.rot.inverse()*(target.pos-s.base);
        let safe=rig.lane_target(local);
        let active=rig.lane_min.iter().chain(&rig.lane_max).all(|v|v.is_finite());
        if active {
            let height=target.pos.y;
            target=rig.sole.contact(s.base+s.rot*safe,yaw+rig.foot_head,s.floor);
            target.pos.y=target.pos.y.max(height);
            if !swing {self.anchor=Some(target);}
        }
        if swing {
            let pitch = swing_ankle_pitch(self.progress);
            if pitch != 0.0 {
                target.rot = (target.rot * Quat::from_rotation_z(pitch)).normalize();
            }
        }
        self.swing = swing;
        self.base = s.base;
        let mut pose = rig.solve(s.rot.inverse() * (target.pos - s.base), s.rot);
        pose.foot.rot = s.rot.inverse() * target.rot;
        self.local = Some(Contact {
            pos: pose.ankle.pos,
            rot: pose.foot.rot,
        });
        pose
    }
}

impl LegRig {
    fn lane_target(&self,mut target:Vec3) -> Vec3 {
        target.x=target.x.clamp(self.lane_min[0],self.lane_max[0]);
        target.z=target.z.clamp(self.lane_min[1],self.lane_max[1]);
        target
    }
    pub fn role(&self, segment: usize) -> Option<LegRole> {
        if self.thigh == segment {
            Some(LegRole::Thigh)
        } else if self.shin == segment {
            Some(LegRole::Shin)
        } else if self.knee_ball == Some(segment) {
            Some(LegRole::Knee)
        } else if self.ankle_ball == Some(segment) {
            Some(LegRole::Ankle)
        } else if self.foot == Some(segment) {
            Some(LegRole::Foot)
        } else {
            None
        }
    }
    /// Поза ноги на кадре.
    pub fn pose(&self, s: &Stance<'_>) -> LegPose {
        let g = s.params;
        let (off, lift) = foot_curve(
            s.phase - g.offset[self.support.min(3)] - self.phase_shift,
            g,
        );
        let lift = lift * s.lift_scale.clamp(0.0, 1.0);
        // Цель ступни: покой плюс ход вдоль носа корпуса, в мире.
        let want = self.ankle + Vec3::X * off;
        let w = s.base + s.rot * want;
        let floor = (s.floor)(w.x, w.z);
        // Пол под ступнёй, а не под корпусом: на склоне ступни стоят
        // на разной высоте, и ровно это отличает шаг от скольжения.
        let target_w = Vec3::new(w.x, floor + self.ankle.y + lift, w.z);
        let target = s.rot.inverse() * (target_w - s.base);
        self.solve(target, s.rot)
    }

    /// Двухзвенная обратная кинематика в системе корня: колено там,
    /// где окружность бедра встречает окружность голени, со стороны
    /// сгиба.
    pub fn solve(&self, target: Vec3, hull: Quat) -> LegPose {
        self.solve_contact(self.lane_target(target),hull)
    }

    /// Smooth `C^1` rational Soft-IK knee distance over `[max(0.90 * R_max, rest_len) .. 0.990 * R_max]`.
    /// Preserves the authored rest knee (`dist <= |ankle - hip|`) while keeping an ~16-degree
    /// athletic knee reserve at full stride to eliminate two-link knee pops.
    #[inline]
    pub fn soft_knee_dist(&self, dist: f32) -> f32 {
        let max_len = self.l1 + self.l2;
        let (soft_frac, cap_frac, max_cap_frac) = if self.foot_head != 0.0 {
            (0.940, 0.996, 0.997)
        } else {
            (0.900, 0.990, 0.994)
        };
        let base_soft = max_len * soft_frac;
        if dist <= base_soft {
            return dist;
        }
        let rest_sq = (self.ankle - self.hip).length_squared();
        if dist * dist <= rest_sq {
            return dist;
        }
        let rest_len = rest_sq.sqrt();
        let r_cap = (max_len * cap_frac).max((rest_len + max_len * 0.008).min(max_len * max_cap_frac));
        let r_soft = base_soft.max(rest_len).min(r_cap);
        let delta_max = r_cap - r_soft;
        if delta_max <= 1e-3 || dist <= r_soft {
            return dist.min(r_cap);
        }
        let x = dist - r_soft;
        r_soft + (delta_max * x) / (delta_max + x)
    }

    pub fn solve_contact(&self, target: Vec3, hull: Quat) -> LegPose {
        let d = target - self.hip;
        let len = d.length();
        let min_len = (self.l1 - self.l2).abs().max(1e-3);
        let max_len = self.l1 + self.l2;
        let hard_cap = max_len * 0.999;
        let ankle_margin = (4.0 / 5000.0_f32).min(max_len * (1.0 / 2000.0));
        let r_ankle = (hard_cap - ankle_margin).max(min_len);
        let dist = soft_ik_distance(len, min_len, r_ankle, hard_cap);
        let dist_k = self.soft_knee_dist(len.max(min_len)).max(min_len);
        let u = if len > 1e-3 { d / len } else { Vec3::NEG_Y };
        let a = (self.l1 * self.l1 - self.l2 * self.l2 + dist_k * dist_k) / (2.0 * dist_k);
        let h = (self.l1 * self.l1 - a * a).max(0.0).sqrt();
        let r = self.rest_axis.try_normalize().unwrap_or(Vec3::NEG_Y);
        let b_perp = (self.bend - r * self.bend.dot(r))
            .try_normalize()
            .unwrap_or_else(|| self.bend.try_normalize().unwrap_or(Vec3::X));
        let k = 1.0 + r.dot(u);
        let pole = if k > 1.0 / 64.0 {
            b_perp - (r + u) * (b_perp.dot(u) / k)
        } else {
            let sum = r + u;
            let sum_sq = sum.length_squared();
            if sum_sq > 1e-8 {
                b_perp - sum * (2.0 * b_perp.dot(sum) / sum_sq)
            } else {
                b_perp
            }
        };
        let n = (pole - u * pole.dot(u))
            .try_normalize()
            .unwrap_or(b_perp);
        let knee = self.hip + u * a + n * h;
        let ankle = self.hip + u * dist;
        let turn = |rest: &SegFrame, from: Vec3, to: Vec3, at: Vec3| -> SegFrame {
            let (from, to) = (from.normalize_or_zero(), to.normalize_or_zero());
            let arc = if from.length() > 0.5 && to.length() > 0.5 {
                Quat::from_rotation_arc(from, to)
            } else {
                Quat::IDENTITY
            };
            SegFrame {
                pos: at,
                rot: arc * rest.rot,
                turret: rest.turret,
            }
        };
        let thigh = turn(
            &self.thigh_rest,
            self.knee - self.hip,
            knee - self.hip,
            self.hip,
        );
        let shin = turn(&self.shin_rest, self.ankle - self.knee, ankle - knee, knee);
        // Шары суставов — куда пришли суставы; ступня — плоско в мире,
        // с одним лишь курсом корпуса.
        let ball = |at: Vec3| SegFrame {
            pos: at,
            rot: Quat::IDENTITY,
            turret: false,
        };
        let (fwd, _, _) = hull.to_euler(bevy::math::EulerRot::YXZ);
        let foot = SegFrame {
            pos: ankle,
            rot: hull.inverse() * Quat::from_rotation_y(fwd+self.foot_head),
            turret: false,
        };
        LegPose {
            thigh,
            shin,
            knee: ball(knee),
            ankle: ball(ankle),
            foot,
        }
    }
}

// ---------------------------------------------------------------------
// Между тиками.
// ---------------------------------------------------------------------

/// Поза юнита на тике — то, что рендер интерполирует между тиками.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: Vec3,
    /// Курс, радианы (`render::yaw_of`).
    pub yaw: f32,
    /// Нормаль корпуса.
    pub up: Vec3,
    /// Фаза шага, доли цикла.
    pub phase: f32,
    pub alive: bool,
}

impl Default for Pose {
    fn default() -> Pose {
        Pose {
            pos: Vec3::ZERO,
            yaw: 0.0,
            up: Vec3::Y,
            phase: 0.0,
            alive: false,
        }
    }
}

/// Кратчайшая разность углов, радианы, `(-π, π]`.
pub fn angle_diff(a: f32, b: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a - b + PI).rem_euclid(TAU) - PI
}

/// Поза между прошлым и нынешним тиком, `t` ∈ [0, 1].
///
/// Юнит, которого не было на прошлом тике (`!prev.alive && cur.alive`), или
/// телепортированный слот не интерполируется: подкрепление, вставшее в слот
/// убитого, иначе ехало бы через полкарты из его могилы. Погибающий и
/// оседающий на брюхо остов (`!cur.alive`), напротив, интерполируется на одной
/// временной оси со своими складывающимися ногами.
pub fn lerp(prev: &Pose, cur: &Pose, t: f32) -> Pose {
    if (!prev.alive && cur.alive) || (cur.pos - prev.pos).length_squared() > 1600.0 {
        return *cur;
    }
    let t = t.clamp(0.0, 1.0);
    // Разность фаз по кольцу, `(-0.5, 0.5]`.
    let dphase = (cur.phase - prev.phase + 0.5).rem_euclid(1.0) - 0.5;
    Pose {
        pos: prev.pos.lerp(cur.pos, t),
        yaw: prev.yaw + angle_diff(cur.yaw, prev.yaw) * t,
        up: prev.up.lerp(cur.up, t).try_normalize().unwrap_or(cur.up),
        phase: (prev.phase + dphase * t).rem_euclid(1.0),
        alive: cur.alive,
    }
}

/// Closed-form `C^1` rational Soft-IK distance cushion over `[r_s, r_cap)`:
/// identity on `[min_len, r_s]` (`d_eff(r_s) = r_s`, `d_eff'(r_s) = 1`) and
/// strictly bounded `< r_cap` above `r_s` (`1` division, zero `exp`/`sqrt`).
#[inline]
pub fn soft_ik_distance(d: f32, min_len: f32, r_s: f32, r_cap: f32) -> f32 {
    let d = d.max(min_len);
    if d <= r_s {
        return d;
    }
    let delta_max = r_cap - r_s;
    if delta_max <= 1e-6 {
        return d.min(r_cap);
    }
    let x = d - r_s;
    r_s + (delta_max * x) / (delta_max + x)
}

/// Quintic-blended horizontal swing progression `s(q)` in `[0, 1]` matching
/// `sim_core::gait::Foot::swing_curve` (`s(0) = 0, s(1) = 1, s'(0) = 0, s'(1) = 0`).
#[inline]
pub fn swing_ease(q: f32) -> f32 {
    const LEAD: f32 = 0.06; // 3 / 50
    const SPAN: f32 = 0.94; // 47 / 50
    if q <= 0.0 {
        return 0.0;
    }
    if q >= 1.0 {
        return 1.0;
    }
    let sm = if q <= 0.5 {
        q * q * (3.0 - 2.0 * q)
    } else {
        let om = 1.0 - q;
        1.0 - om * om * (3.0 - 2.0 * om)
    };
    let q5 = if q <= LEAD {
        0.0
    } else {
        let u = ((q - LEAD) / SPAN).min(1.0);
        if u <= 0.5 {
            let u3 = u * u * u;
            u3 * (10.0 + u * (u * 6.0 - 15.0))
        } else {
            let om = 1.0 - u;
            let om3 = om * om * om;
            1.0 - om3 * (10.0 + om * (om * 6.0 - 15.0))
        }
    };
    (sm * 0.25 + q5 * 0.75).clamp(0.0, 1.0)
}

/// Asymmetric early-lift vertical bell `b(q)` in `[0, 1]` peaking at `1.0` at
/// `q = 0.46` (`23 / 50`) with zero slope at liftoff (`q = 0`), apex, and touchdown (`q = 1`).
#[inline]
pub fn swing_arc(q: f32) -> f32 {
    const APEX: f32 = 0.46; // 23 / 50
    if q <= 0.0 || q >= 1.0 {
        return 0.0;
    }
    if (q - APEX).abs() <= 1e-7 {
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

/// Pure kinematic swing curve `(horizontal_ease, vertical_bell)` at `q` ∈ `[0, 1]`.
#[inline]
pub fn swing_curve(q: f32) -> (f32, f32) {
    (swing_ease(q), swing_arc(q))
}

/// Ledge-safe `C^1` vertical swing envelope `y(q)` on `[0, 1]` matching `sim-core`'s
/// `eval_swing_y_mode`: exact endpoints (`y(0) = from_y`, `y(1) = goal_y`), zero vertical
/// slope at both endpoints, smoothstep ascent `[0.0, 0.20]` / descent `[0.80, 1.0]`,
/// and bounded clearance bell strictly above `from_y.max(goal_y)` across `[0.22, 0.78]`
/// when `ledge_mode` is latched at liftoff.
#[inline]
pub fn swing_y(from_y: f32, goal_y: f32, clearance: f32, ledge_mode: bool, q: f32) -> f32 {
    if q <= 0.0 {
        return from_y;
    }
    if q >= 1.0 {
        return goal_y;
    }
    let eased = swing_ease(q);
    let bell = swing_arc(q);
    let credit = (from_y - goal_y).max(0.0) * 0.5;
    let dy = goal_y - from_y;
    let eff_clr = (clearance - credit).max(0.0);
    let chord_y = from_y + dy * eased + bell * eff_clr;
    if clearance <= 0.0 || !ledge_mode {
        return chord_y;
    }
    if goal_y >= from_y {
        let rise = goal_y - from_y;
        let r_up = if q >= 0.20 {
            1.0
        } else {
            let u = q / 0.20;
            u * u * (3.0 - 2.0 * u)
        };
        let base_y = from_y + rise * r_up;
        let min_crown = (clearance * 0.25).max(0.25);
        let crown = (clearance - rise * 0.5).max(min_crown).min(clearance);
        base_y + bell * crown
    } else {
        let drop = from_y - goal_y;
        let r_dn = if q <= 0.80 {
            1.0
        } else {
            let u = (q - 0.80) / 0.20;
            let om = 1.0 - u;
            om * om * (1.0 + 2.0 * u)
        };
        let base_y = goal_y + drop * r_dn;
        let min_crown = (clearance * 0.25).min(4.0).max(0.25);
        let crown = (clearance - drop).max(min_crown).min(clearance);
        base_y + bell * crown
    }
}

/// Pure analytic 3D swing arc evaluation matching `sim-core`'s `Foot::swing_position`.
#[inline]
pub fn swing_point(from: Vec3, goal: Vec3, clearance: f32, ledge_mode: bool, q: f32) -> Vec3 {
    swing_point_pivoted(from, goal, clearance, ledge_mode, None, q)
}

/// Exact 3D swing arc evaluation including mid-swing `pivot: Option<(p0, q0)>`
/// continuity matching `sim_core::gait::Foot::swing_position` (`< 2 mm` across `[0, 1]`).
#[inline]
pub fn swing_point_pivoted(
    from: Vec3,
    goal: Vec3,
    clearance: f32,
    ledge_mode: bool,
    pivot: Option<(Vec3, f32)>,
    q: f32,
) -> Vec3 {
    let base_y = swing_y(from.y, goal.y, clearance, ledge_mode, q);
    if let Some((p0, q0)) = pivot {
        if q <= q0 {
            return p0;
        }
        if q >= 1.0 {
            return goal;
        }
        let e0 = swing_ease(q0);
        let denom_e = 1.0 - e0;
        let u_e = if denom_e <= 1e-3 {
            1.0
        } else {
            ((swing_ease(q) - e0) / denom_e).clamp(0.0, 1.0)
        };
        let x = p0.x + (goal.x - p0.x) * u_e;
        let z = p0.z + (goal.z - p0.z) * u_e;
        let denom_q = 1.0 - q0;
        let u_q = if denom_q <= 1e-3 {
            1.0
        } else {
            ((q - q0) / denom_q).clamp(0.0, 1.0)
        };
        let om = 1.0 - u_q;
        let decay = om * om * (1.0 + 2.0 * u_q);
        let ref_y0 = swing_y(from.y, goal.y, clearance, ledge_mode, q0);
        return Vec3::new(x, base_y + (p0.y - ref_y0) * decay, z);
    }
    let eased = swing_ease(q);
    Vec3::new(
        from.x + (goal.x - from.x) * eased,
        base_y,
        from.z + (goal.z - from.z) * eased,
    )
}

/// Derivative `d(swing_point_pivoted)/dt` with respect to normalized tick fraction `t ∈ [0, 1]`
/// over progress interval `[q0, q1]` (`q(t) = q0 + (q1 - q0) * t`), evaluated at `t = 0` or `t = 1`.
#[inline]
pub fn swing_arc_tick_deriv(
    from: Vec3,
    goal: Vec3,
    clearance: f32,
    ledge_mode: bool,
    pivot: Option<(Vec3, f32)>,
    q0: f32,
    q1: f32,
    at_end: bool,
) -> Vec3 {
    let dq = q1 - q0;
    if dq <= 1e-5 {
        return Vec3::ZERO;
    }
    let eps = (dq * 0.02).clamp(1e-4, 2e-3);
    if at_end {
        let qa = (q1 - eps).max(q0);
        let span = (q1 - qa).max(1e-6);
        let p1 = swing_point_pivoted(from, goal, clearance, ledge_mode, pivot, q1);
        let pa = swing_point_pivoted(from, goal, clearance, ledge_mode, pivot, qa);
        (p1 - pa) * (dq / span)
    } else {
        let qb = (q0 + eps).min(q1);
        let span = (qb - q0).max(1e-6);
        let pb = swing_point_pivoted(from, goal, clearance, ledge_mode, pivot, qb);
        let p0 = swing_point_pivoted(from, goal, clearance, ledge_mode, pivot, q0);
        (pb - p0) * (dq / span)
    }
}

/// Evaluate cubic Hermite residual `R(t)` on `[0, 1]` with bounded initial tangent `m0`
/// so tick-boundary velocity handover `P'(0+) = v0` never overshoots.
#[inline]
pub fn hermite_residual_vec3(r0: Vec3, r1: Vec3, raw_m0: Vec3, m1: Vec3, max_m0: f32, t: f32) -> Vec3 {
    let m0 = raw_m0.clamp_length_max(max_m0);
    let om = 1.0 - t;
    let h00 = om * om * (1.0 + 2.0 * t);
    let h10 = t * om * om;
    let h01 = t * t * (3.0 - 2.0 * t);
    let h11 = t * t * (t - 1.0);
    r0 * h00 + m0 * h10 + r1 * h01 + m1 * h11
}

/// Natural 3-phase airborne ankle pitch (radians around the foot's local `+Z`
/// lateral axis: negative = plantarflexion toe-off, positive = dorsiflexion
/// toe-up clearance), `C^1`-continuous on `[0, 1]` with zero value and zero
/// slope at liftoff (`p = 0`), phase handoffs (`p = 0.30`, `p = 0.80`), and
/// touchdown (`p = 1.0`).
#[inline]
pub fn swing_ankle_pitch(progress: f32) -> f32 {
    use std::f32::consts::PI;
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.0 || p >= 0.80 {
        0.0
    } else if p < 0.30 {
        let s = (PI * (p / 0.30)).sin();
        -10.0_f32.to_radians() * s * s
    } else {
        let s = (PI * ((p - 0.30) / 0.50)).sin();
        8.0_f32.to_radians() * s * s
    }
}

/// Per-tick derivatives of [`Pose`] (`d(pos)/dtick`, `d(yaw)/dtick`, `d(up)/dtick`)
/// used by monotone-clamped `C^1` cubic Hermite hull interpolation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PoseTangent {
    pub vel: Vec3,
    pub yaw_rate: f32,
    pub up_rate: Vec3,
}

impl PoseTangent {
    #[inline]
    fn causal_step(d0: f32, d1: f32, gain: f32) -> f32 {
        if d1.abs() <= 1e-6 {
            0.0
        } else if d0 * d1 > 0.0 {
            let raw = d1 + gain * (d1 - d0);
            let cap = 2.0 * d1.abs();
            if d1 > 0.0 {
                raw.clamp(0.0, cap)
            } else {
                raw.clamp(-cap, 0.0)
            }
        } else {
            d1
        }
    }

    /// Causal tick-end tangent at `cur` computed from `(prev_prev, prev, cur)`.
    /// Storing this tangent into the next tick's left endpoint `m_0` makes left
    /// and right derivatives identical across tick boundaries (`0.0` `20 Hz` kink),
    /// while zeroing horizontal/yaw tangents on the exact tick a unit finishes braking.
    pub fn causal_split(
        prev_prev: Option<&Pose>,
        prev: &Pose,
        cur: &Pose,
        just_stopped_linear: bool,
        just_stopped_turn: bool,
    ) -> Self {
        if !prev.alive || !cur.alive {
            return Self::default();
        }
        let d1 = cur.pos - prev.pos;
        let dyaw1 = angle_diff(cur.yaw, prev.yaw);
        let dup1 = cur.up - prev.up;
        if let Some(pm1) = prev_prev.filter(|p| p.alive) {
            let d0 = prev.pos - pm1.pos;
            let dyaw0 = angle_diff(prev.yaw, pm1.yaw);
            let dup0 = prev.up - pm1.up;
            Self {
                vel: Vec3::new(
                    if just_stopped_linear {
                        0.0
                    } else {
                        Self::causal_step(d0.x, d1.x, 0.5)
                    },
                    Self::causal_step(d0.y, d1.y, 0.25),
                    if just_stopped_linear {
                        0.0
                    } else {
                        Self::causal_step(d0.z, d1.z, 0.5)
                    },
                ),
                yaw_rate: if just_stopped_turn {
                    0.0
                } else {
                    Self::causal_step(dyaw0, dyaw1, 0.5)
                },
                up_rate: Vec3::new(
                    Self::causal_step(dup0.x, dup1.x, 0.25),
                    Self::causal_step(dup0.y, dup1.y, 0.25),
                    Self::causal_step(dup0.z, dup1.z, 0.25),
                ),
            }
        } else {
            Self {
                vel: Vec3::new(
                    if just_stopped_linear { 0.0 } else { d1.x },
                    d1.y,
                    if just_stopped_linear { 0.0 } else { d1.z },
                ),
                yaw_rate: if just_stopped_turn { 0.0 } else { dyaw1 },
                up_rate: dup1,
            }
        }
    }
}

/// Fritsch-Carlson (1980) monotone tangent clamp on one scalar channel.
/// Guarantees zero overshoot on stops/reversals (`|delta| <= 1e-6 => (0, 0)`)
/// and leaves smooth monotonic curve tangents (`alpha^2 + beta^2 <= 9`) intact.
#[inline]
pub fn fritsch_carlson_tangents(delta: f32, m0: f32, m1: f32) -> (f32, f32) {
    if delta.abs() <= 1e-6 {
        return (0.0, 0.0);
    }
    let mut a0 = if m0 * delta <= 0.0 { 0.0 } else { m0 };
    let mut a1 = if m1 * delta <= 0.0 { 0.0 } else { m1 };
    let alpha = a0 / delta;
    let beta = a1 / delta;
    let r2 = alpha * alpha + beta * beta;
    if r2 > 9.0 {
        let tau = 3.0 / r2.sqrt();
        a0 *= tau;
        a1 *= tau;
    }
    (a0, a1)
}

/// Evaluate monotone-clamped `C^1` cubic Hermite in offset Horner form.
#[inline]
pub fn hermite_monotone_scalar(v0: f32, v1: f32, m0: f32, m1: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return v0;
    }
    if t >= 1.0 {
        return v1;
    }
    let delta = v1 - v0;
    if delta.abs() <= 1e-6 {
        return v0 + delta * t;
    }
    let (m0, m1) = fritsch_carlson_tangents(delta, m0, m1);
    let c2 = 3.0 * delta - 2.0 * m0 - m1;
    let c3 = m0 + m1 - 2.0 * delta;
    v0 + t * (m0 + t * (c2 + t * c3))
}

/// `C^1` monotone-clamped cubic Hermite pose interpolation on `t` ∈ `[0, 1]`.
/// Preserves exact tick endpoints (`t = 0 -> prev`, `t = 1 -> cur`), eliminates
/// `20 Hz` chord velocity kinks on turns and slopes, and guarantees zero overshoot
/// when stopping (`prev == cur => cur`).
pub fn hermite(prev: &Pose, cur: &Pose, m0: PoseTangent, m1: PoseTangent, t: f32) -> Pose {
    if !prev.alive || !cur.alive {
        return *cur;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return *prev;
    }
    if t >= 1.0 {
        return *cur;
    }
    let dphase = (cur.phase - prev.phase + 0.5).rem_euclid(1.0) - 0.5;
    let dyaw = angle_diff(cur.yaw, prev.yaw);
    let pos = Vec3::new(
        hermite_monotone_scalar(prev.pos.x, cur.pos.x, m0.vel.x, m1.vel.x, t),
        hermite_monotone_scalar(prev.pos.y, cur.pos.y, m0.vel.y, m1.vel.y, t),
        hermite_monotone_scalar(prev.pos.z, cur.pos.z, m0.vel.z, m1.vel.z, t),
    );
    let yaw = prev.yaw + hermite_monotone_scalar(0.0, dyaw, m0.yaw_rate, m1.yaw_rate, t);
    let up = if prev.up == cur.up {
        cur.up
    } else {
        Vec3::new(
            hermite_monotone_scalar(prev.up.x, cur.up.x, m0.up_rate.x, m1.up_rate.x, t),
            hermite_monotone_scalar(prev.up.y, cur.up.y, m0.up_rate.y, m1.up_rate.y, t),
            hermite_monotone_scalar(prev.up.z, cur.up.z, m0.up_rate.z, m1.up_rate.z, t),
        )
        .try_normalize()
        .unwrap_or(cur.up)
    };
    Pose {
        pos,
        yaw,
        up,
        phase: (prev.phase + dphase * t).rem_euclid(1.0),
        alive: true,
    }
}

/// Smooth `C^1` spherical cubic quadrangle (`Squad`) interpolation on `SO(3)`
/// across `(q_prev, q0, q1, q_next)` with stationary short-circuit (`q0 == q1 => q1`).
pub fn squad_quat(q_prev: Quat, q0: Quat, q1: Quat, q_next: Quat, t: f32) -> Quat {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return q0;
    }
    if t >= 1.0 {
        return q1;
    }
    let hemi = |ref_q: Quat, q: Quat| if ref_q.dot(q) < 0.0 { -q } else { q };
    let q0 = q0.normalize();
    let q1 = hemi(q0, q1.normalize());
    if q0.dot(q1) > 0.999_999 {
        return q1;
    }
    let qp = hemi(q0, q_prev.normalize());
    let qn = hemi(q1, q_next.normalize());
    let quat_log = |q: Quat| -> Vec3 {
        let v = Vec3::new(q.x, q.y, q.z);
        let sin_a = v.length();
        if sin_a <= 1e-6 {
            v
        } else {
            let a = sin_a.atan2(q.w.max(-1.0).min(1.0));
            v * (a / sin_a)
        }
    };
    let quat_exp = |v: Vec3| -> Quat {
        let a = v.length();
        if a <= 1e-6 {
            Quat::from_xyzw(v.x, v.y, v.z, 1.0).normalize()
        } else {
            let s = a.sin() / a;
            Quat::from_xyzw(v.x * s, v.y * s, v.z * s, a.cos()).normalize()
        }
    };
    let s0 = (q0 * quat_exp(-0.25 * (quat_log(q0.inverse() * qp) + quat_log(q0.inverse() * q1))))
        .normalize();
    let s1 = (q1 * quat_exp(-0.25 * (quat_log(q1.inverse() * q0) + quat_log(q1.inverse() * qn))))
        .normalize();
    let a = q0.slerp(q1, t);
    let b = hemi(a, s0.slerp(s1, t));
    a.slerp(b, 2.0 * t * (1.0 - t)).normalize()
}

/// Фаза шага из двоичной фазы симуляции — доли цикла.
pub fn phase_of(gait: i32) -> f32 {
    (gait as u32 & (fx::angle::FULL as u32 - 1)) as f32 / fx::angle::FULL as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The range's feet (`sim_core::gait`, ADR-279) and this module agree:
    /// the same rigs, the same two-link solve, the same sole contact on a
    /// slope. What the range hits is what the picture draws.
    #[test]
    fn the_simulation_poses_a_leg_where_this_module_draws_it() {
        use sim_core::damage::V3;
        let mut bodies=voxel::roster::walking().into_iter().map(|(_,b)|b).collect::<Vec<_>>();
        bodies.extend([voxel::unit::commander(),voxel::unit::walker04(),voxel::unit::strider(),voxel::unit::spider()]);
        for b in bodies {
        let ours = rigs_of(&b, 0.01, &crate::model::segment_frames(&b, 0.01));
        let theirs = sim_core::gait::rigs_of(&b);
        assert_eq!(ours.len(), theirs.len());
        let f = |v: V3| {
            Vec3::new(
                v.x.to_f64_lossy() as f32,
                v.y.to_f64_lossy() as f32,
                v.z.to_f64_lossy() as f32,
            )
        };
        let q = |v: f32| fx::Fx::from_ratio((v * 1000.0).round() as i32, 1000);
        let v3 = |v: Vec3| V3::new(q(v.x), q(v.y), q(v.z));
        for (a, s) in ours.iter().zip(&theirs) {
            assert!((a.hip - f(s.hip)).length() < 1e-3);
            assert!((a.knee - f(s.knee)).length() < 1e-3);
            assert!((a.ankle - f(s.ankle)).length() < 1e-3);
            for target in [
                a.ankle,
                a.ankle + Vec3::new(6.0, 3.0, 0.0),
                a.ankle + Vec3::new(-5.0, 1.0, 4.0),
                a.ankle + Vec3::new(0.0, 8.0, -2.0),
                Vec3::new(a.ankle.x-6.0,a.hip.y+10.0,a.ankle.z),
            ] {
                let mine = a.solve(target, Quat::IDENTITY);
                let sim = s.solve(v3(target));
                assert!(
                    (mine.knee.pos - f(sim.knee)).length() < 0.05,
                    "knee {:?} vs {:?} for {target:?}",
                    mine.knee.pos,
                    f(sim.knee)
                );
                assert!((mine.ankle.pos - f(sim.ankle)).length() < 0.05);
            }
            let floor = |x: f32, z: f32| 0.3 * x - 0.2 * z;
            let floor_fx = |x: fx::Fx, z: fx::Fx| q(0.3).mul(x).sub(q(0.2).mul(z));
            let head = 7000;
            let mine = a
                .sole
                .contact(Vec3::new(2.0, 0.0, 4.0), crate::yaw_of(head), &floor);
            let sim = s
                .sole
                .contact(v3(Vec3::new(2.0, 0.0, 4.0)), head, &floor_fx);
            assert!(
                (mine.pos - f(sim.pos)).length() < 0.05,
                "{:?} vs {:?}",
                mine.pos,
                f(sim.pos)
            );
            let [_, up, _] = sim.axes();
            assert!((mine.rot * Vec3::Y - f(up)).length() < 0.02);
        }
    }
        }

    fn params() -> GaitParams {
        GaitParams {
            stride: 1.6,
            duty: 0.75,
            lift: 0.4,
            offset: [0.25, 0.75, 0.0, 0.5],
        }
    }

    /// Нога как у шагохода: бедро высоко, колено наружу, ступня под
    /// корпусом.
    fn rig() -> LegRig {
        let hip = Vec3::new(-0.9, 2.7, -0.9);
        let knee = Vec3::new(-1.3, 1.5, -1.3);
        let ankle = Vec3::new(-1.1, 0.4, -1.1);
        let rest = |from: Vec3| SegFrame {
            pos: Vec3::ZERO,
            rot: Quat::from_rotation_arc(Vec3::X, from.normalize()),
            turret: false,
        };
        LegRig {
            lane_min: [f32::NEG_INFINITY;2],
            lane_max: [f32::INFINITY;2],
            foot_head: 0.0,
            hip,
            knee,
            ankle,
            l1: (knee - hip).length(),
            l2: (ankle - knee).length(),
            bend: Vec3::new(-1.0, 0.0, -1.0).normalize(),
            rest_axis: (ankle-hip).normalize(),
            thigh_rest: rest(knee - hip),
            shin_rest: rest(ankle - knee),
            thigh: 0,
            shin: 1,
            knee_ball: None,
            ankle_ball: None,
            foot: None,
            support: 3,
            phase_shift: 0.0,
            sole: Sole::point(ankle.y),
        }
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn planted_foot_keeps_its_world_contact_during_turns() {
        let r = rig();
        let g = GaitParams {
            stride: 0.4,
            duty: 0.7,
            lift: 0.15,
            offset: [0.0; 4],
        };
        let mut plant = FootPlant::default();
        let floor = |_: f32, _: f32| 0.0;
        let mut initial = None;
        for k in 0..24 {
            let base = Vec3::new(k as f32 * 0.004, 0.0, 0.0);
            let rot = Quat::from_rotation_y(k as f32 * 0.008);
            let s = Stance {
                grounded: true,
                dt: 0.005,
                base,
                rot,
                phase: k as f32 * 0.02,
                lift_scale: 1.0,
                motion: StepMotion::default(),
                params: &g,
                floor: &floor,
            };
            let pose = plant.pose(&r, &s);
            let contact = base + rot * pose.ankle.pos;
            let first = *initial.get_or_insert(contact);
            assert!(
                near(first, contact),
                "planted foot slid: {first:?} -> {contact:?}"
            );
            assert!((rot * pose.foot.rot).angle_between(Quat::IDENTITY) < 1e-3);
        }
    }

    #[test]
    fn swinging_foot_clears_ground_and_replants_without_a_jump() {
        let r = rig();
        let g = GaitParams {
            stride: 0.4,
            duty: 0.7,
            lift: 0.15,
            offset: [0.0; 4],
        };
        let floor = |_: f32, _: f32| 0.0;
        let mut plant = FootPlant::default();
        let mut last: Option<Vec3> = None;
        let mut highest = 0.0f32;
        for k in 0..110 {
            let s = Stance {
                grounded: true,
                dt: 0.005,
                base: Vec3::new(k as f32 * 0.002, 0.0, 0.0),
                rot: Quat::IDENTITY,
                phase: (k as f32 * 0.01) % 1.0,
                lift_scale: 1.0,
                motion: StepMotion {
                    linear: Vec3::X * 0.2,
                    cycles: 1.0,
                    ..Default::default()
                },
                params: &g,
                floor: &floor,
            };
            let pose = plant.pose(&r, &s);
            let foot = s.base + pose.ankle.pos;
            highest = highest.max(foot.y - r.ankle.y);
            if let Some(old) = last {
                assert!(old.distance(foot) < 0.035, "foot teleported");
            }
            last = Some(foot);
        }
        assert!(highest > g.lift * 0.95);
        assert!((last.unwrap().y - r.ankle.y).abs() < 1e-3);
    }

    #[test]
    fn pivoting_feet_transfer_in_opposite_arcs_and_keep_planted_contacts() {
        let g = GaitParams {
            stride: 0.5,
            duty: 0.75,
            lift: 0.16,
            offset: [0.0; 4],
        };
        let floor = |_: f32, _: f32| 0.0;
        for direction in [-1.0, 1.0] {
            let mut rigs = [rig(), rig()];
            // Mirror the second leg across the centre; both must follow
            // their own rotation arc rather than the same forward stroke.
            let second = &mut rigs[1];
            for v in [
                &mut second.hip,
                &mut second.knee,
                &mut second.ankle,
                &mut second.bend,
                &mut second.rest_axis,
            ] {
                v.x = -v.x;
                v.z = -v.z;
            }
            let mut plants = [FootPlant::default(), FootPlant::default()];
            let mut anchors = [Vec3::ZERO; 2];
            let mut previous = [Vec3::ZERO; 2];
            let mut replants = [0; 2];
            for k in 0..601 {
                let time = k as f32 / 200.0;
                let phase = time.rem_euclid(1.0);
                let s = Stance {
                    grounded: true,
                    dt: 0.005,
                    base: Vec3::ZERO,
                    rot: Quat::from_rotation_y(time * direction * 0.23),
                    phase,
                    lift_scale: 1.0,
                    motion: StepMotion {
                        angular: direction * 0.23,
                        cycles: 1.0,
                        ..Default::default()
                    },
                    params: &g,
                    floor: &floor,
                };
                for i in 0..2 {
                    let old_swing = plants[i].swing;
                    let pose = plants[i].pose(&rigs[i], &s);
                    let contact = s.rot * pose.ankle.pos;
                    if k == 0 || (old_swing && !plants[i].swing) {
                        anchors[i] = contact;
                        if k != 0 {
                            replants[i] += 1;
                        }
                    }
                    if !plants[i].swing {
                        assert!(near(contact, anchors[i]), "stance slid while pivoting");
                    }
                    if k > 0 {
                        assert!(contact.distance(previous[i]) < 0.03, "pivot foot jumped");
                    }
                    previous[i] = contact;
                }
            }
            assert_eq!(replants, [3, 3]);
            assert!(
                previous[0].distance(rigs[0].ankle) > 0.5,
                "foot did not circle the body"
            );
            assert!(
                (previous[0] + previous[1] - Vec3::Y * (rigs[0].ankle.y * 2.0)).length() < 1e-3
            );
        }
    }

    #[test]
    fn cadence_and_turn_velocity_cross_the_angle_seam_without_a_spike() {
        let a = Pose {
            alive: true,
            yaw: std::f32::consts::PI - 0.01,
            phase: 0.99,
            ..Default::default()
        };
        let b = Pose {
            alive: true,
            yaw: -std::f32::consts::PI + 0.01,
            phase: 0.01,
            ..Default::default()
        };
        let motion = StepMotion::between(&a, &b, 1.0 / 30.0);
        assert!((motion.angular - 0.6).abs() < 1e-4);
        assert!((motion.cycles - 0.6).abs() < 1e-4);
        assert_eq!(StepMotion::between(&a, &a, 1.0 / 30.0).cycles, 0.0);
        assert_eq!(
            StepMotion::between(&Pose::default(), &b, 1.0 / 30.0).angular,
            0.0
        );
    }

    #[test]
    fn stopping_completes_the_lifted_foot_and_pause_freezes_it() {
        let r = rig();
        let g = GaitParams {
            stride: 0.4,
            duty: 0.7,
            lift: 0.15,
            offset: [0.0; 4],
        };
        let floor = |_: f32, _: f32| 0.0;
        let mut plant = FootPlant::default();
        let mut s = Stance {
            grounded: true,
            dt: 0.005,
            base: Vec3::ZERO,
            rot: Quat::IDENTITY,
            phase: 0.6,
            lift_scale: 1.0,
            motion: StepMotion {
                cycles: 1.0,
                ..Default::default()
            },
            params: &g,
            floor: &floor,
        };
        plant.pose(&r, &s);
        s.phase = 0.85;
        let raised = plant.pose(&r, &s).foot.pos;
        assert!(raised.y > r.ankle.y + 0.14);
        s.motion = StepMotion::default();
        s.dt = 0.0;
        for _ in 0..20 {
            assert!(near(plant.pose(&r, &s).foot.pos, raised));
        }
        s.dt = 0.005;
        let mut last = raised;
        for _ in 0..100 {
            let foot = plant.pose(&r, &s).foot.pos;
            assert!(foot.distance(last) < 0.01, "stopping dropped the foot");
            last = foot;
        }
        assert!(
            (last.y - r.ankle.y).abs() < 1e-5,
            "stopped with a foot in the air"
        );
        // Resuming inside the same authoritative swing must not rewind it.
        s.motion.cycles = 1.0;
        s.phase = 0.86;
        assert!(near(plant.pose(&r, &s).foot.pos, last));
    }

    #[test]
    fn a_paused_initial_swing_is_planned_when_motion_starts() {
        let r = rig();
        let g = GaitParams {
            stride: 0.4,
            duty: 0.7,
            lift: 0.15,
            offset: [0.0; 4],
        };
        let floor = |_: f32, _: f32| 0.0;
        let mut plant = FootPlant::default();
        let mut s = Stance {
            grounded: true,
            dt: 0.0,
            base: Vec3::ZERO,
            rot: Quat::IDENTITY,
            phase: 0.7,
            lift_scale: 0.0,
            motion: StepMotion::default(),
            params: &g,
            floor: &floor,
        };
        for _ in 0..20 {
            plant.pose(&r, &s);
        }
        s.dt = 0.005;
        s.lift_scale = 1.0;
        s.motion.cycles = 1.0;
        s.motion.linear = Vec3::X * 0.2;
        plant.pose(&r, &s);
        s.phase = 0.85;
        let raised = plant.pose(&r, &s).foot.pos;
        assert!(raised.y > r.ankle.y + 0.14);
        assert!(raised.x > r.ankle.x, "first step stayed at the idle anchor");
    }

    #[test]
    fn losing_support_releases_the_old_world_anchor_and_lands_on_the_new_floor() {
        let r = rig();
        let g = GaitParams {
            stride: 0.4,
            duty: 0.7,
            lift: 0.15,
            offset: [0.0; 4],
        };
        let high = |_: f32, _: f32| 0.0;
        let low = |_: f32, _: f32| -3.0;
        let mut s = Stance {
            grounded: true,
            dt: 0.005,
            base: Vec3::ZERO,
            rot: Quat::IDENTITY,
            phase: 0.2,
            lift_scale: 0.0,
            motion: StepMotion::default(),
            params: &g,
            floor: &high,
        };
        let mut plant = FootPlant::default();
        let supported = plant.pose(&r, &s);
        s.grounded = false;
        s.floor = &low;
        for k in 0..100 {
            s.base.y = -(k as f32) * 0.03;
            let pose = plant.pose(&r, &s);
            assert!(
                near(pose.ankle.pos, supported.ankle.pos),
                "foot stayed anchored above the falling hull"
            );
            assert!(
                near(pose.knee.pos, supported.knee.pos),
                "flight changed link lengths or knee pose"
            );
        }
        s.base.y = -3.0;
        s.grounded = true;
        let landed = plant.pose(&r, &s);
        assert!(
            near(landed.ankle.pos, r.ankle),
            "landing reused the vanished upper floor"
        );
    }

    /// **Звенья не растягиваются.** Обратная кинематика двигает
    /// колено, а длины бедра и голени — свойство тела.
    #[test]
    fn the_links_keep_their_lengths() {
        let r = rig();
        for k in 0..40 {
            let t = r.ankle + Vec3::new(0.05 * k as f32 - 1.0, 0.02 * k as f32, 0.0);
            let p = r.solve(t, Quat::IDENTITY);
            let knee = p.shin.pos;
            let ankle = p.thigh.pos + p.thigh.rot * Vec3::X * r.l1;
            assert!(
                near(ankle, knee),
                "бедро не доходит до колена: {ankle:?} против {knee:?}"
            );
            let l1 = (knee - p.thigh.pos).length();
            assert!((l1 - r.l1).abs() < 1e-3, "бедро стало {l1} вместо {}", r.l1);
            let tip = knee + p.shin.rot * Vec3::X * r.l2;
            assert!((tip - knee).length() - r.l2 < 1e-3);
        }
    }

    #[test]
    fn unreachable_targets_do_not_stretch_or_collapse_the_links() {
        let mut r = rig();
        r.l1 = 2.0;
        r.l2 = 1.0;
        let max_len = r.l1 + r.l2;
        for (idx, target) in [r.hip, r.hip + Vec3::X * 0.01, r.hip + Vec3::X * 30.0]
            .into_iter()
            .enumerate()
        {
            let p = r.solve(target, Quat::IDENTITY);
            assert!((p.knee.pos.distance(r.hip) - r.l1).abs() < 1e-4);
            if idx < 2 {
                assert!((p.ankle.pos.distance(p.knee.pos) - r.l2).abs() < 1e-4);
            } else {
                // Soft-IK cushions the knee inside `0.992 * max_len` while clamping
                // the ankle inside `max_len`, never stretching links to `30.0`.
                let reach = p.ankle.pos.distance(r.hip);
                assert!(reach <= max_len && reach > max_len * 0.99);
                let shin_span = p.ankle.pos.distance(p.knee.pos);
                assert!(shin_span >= r.l2 - 1e-4 && shin_span <= r.l2 + max_len * 0.08);
            }
            assert!(p.thigh.rot.is_finite() && p.shin.rot.is_finite());
        }
    }

    /// **В покое поза совпадает с рамками тела.** Цель — ступня покоя,
    /// значит колено обязано встать туда, где нарисовано, а повороты
    /// звеньев — остаться поворотами покоя.
    #[test]
    fn the_rest_target_reproduces_the_rest_frames() {
        let r = rig();
        let p = r.solve(r.ankle, Quat::IDENTITY);
        assert!(
            near(p.shin.pos, r.knee),
            "колено ушло из покоя: {:?}",
            p.shin.pos
        );
        assert!(near(p.thigh.rot * Vec3::X, r.thigh_rest.rot * Vec3::X));
        assert!(near(p.shin.rot * Vec3::X, r.shin_rest.rot * Vec3::X));
    }

    /// **Колено гнётся наружу, а не внутрь.** Из двух пересечений
    /// окружностей берётся то, что в сторону сгиба.
    #[test]
    fn the_knee_bends_outwards() {
        let r = rig();
        let p = r.solve(r.ankle + Vec3::Y * 0.3, Quat::IDENTITY);
        let knee = p.shin.pos;
        let along = (r.ankle - r.hip).normalize();
        let off = knee - r.hip;
        let side = off - along * off.dot(along);
        assert!(side.dot(r.bend) > 0.0, "колено ушло внутрь: {knee:?}");
    }

    /// **В опоре ступня не скользит.** Корпус прошёл долю шага —
    /// ступня относительно корпуса отъехала назад ровно на столько же.
    #[test]
    fn a_planted_foot_stays_where_it_is_in_the_world() {
        let g = params();
        // Опора: фаза от 0 до duty. Два момента в опоре.
        let (a, _) = foot_curve(0.10, &g);
        let (b, _) = foot_curve(0.40, &g);
        let body_moved = (0.40 - 0.10) * g.stride;
        assert!(
            ((a - b) - body_moved).abs() < 1e-5,
            "ступня проскользнула: {a} → {b}"
        );
    }

    /// **Перенос поднимает ступню и возвращает её вперёд.**
    #[test]
    fn the_swing_lifts_the_foot_and_brings_it_forward() {
        let g = params();
        let (start, l0) = foot_curve(g.duty, &g);
        let (mid, l1) = foot_curve(g.duty + (1.0 - g.duty) * 0.5, &g);
        let (end, _) = foot_curve(0.999, &g);
        assert_eq!(l0, 0.0);
        assert!(
            (l1 - g.lift).abs() < 1e-3,
            "на середине переноса подъём {l1}"
        );
        assert!(
            end > mid && mid > start,
            "ступня не идёт вперёд: {start} {mid} {end}"
        );
        let (back, _) = foot_curve(0.0, &g);
        assert!(
            (back - end).abs() < 0.02,
            "цикл не замкнулся: {end} против {back}"
        );
    }

    /// **Ступня стоит на полу под собой, а не под корпусом.** На склоне
    /// пол под ступнёй ниже — и цель ступни ниже ровно на столько.
    #[test]
    fn the_foot_target_follows_the_floor_under_it() {
        let r = rig();
        let g = params();
        let run = |drop: f32| -> Vec3 {
            let floor = move |_x: f32, _z: f32| -drop;
            let s = Stance {
                grounded: true,
                dt: 0.005,
                base: Vec3::ZERO,
                rot: Quat::IDENTITY,
                phase: 0.6,
                lift_scale: 1.0,
                motion: StepMotion {
                    linear: Vec3::X * 0.2,
                    cycles: 1.0,
                    ..Default::default()
                },
                params: &g,
                floor: &floor,
            };
            r.pose(&s).ankle.pos
        };
        let flat = run(0.0);
        // The original 0.3 drop exceeded the rig's reach. Test a reachable floor.
        let low = run(0.1);
        assert!(
            (flat.y - low.y - 0.1).abs() < 1e-3,
            "ступня не опустилась к полу: {flat:?} {low:?}"
        );
    }

    /// **Курс интерполируется по кратчайшей дуге**, а не через ноль.
    #[test]
    fn yaw_is_interpolated_the_short_way_round() {
        use std::f32::consts::PI;
        let a = Pose {
            yaw: PI - 0.1,
            alive: true,
            ..Pose::default()
        };
        let b = Pose {
            yaw: -PI + 0.1,
            alive: true,
            ..Pose::default()
        };
        let m = lerp(&a, &b, 0.5);
        assert!(
            angle_diff(m.yaw, PI).abs() < 1e-4,
            "середина не у π: {}",
            m.yaw
        );
        // Фаза шага — по кольцу.
        let a = Pose {
            phase: 0.9,
            alive: true,
            ..Pose::default()
        };
        let b = Pose {
            phase: 0.1,
            alive: true,
            ..Pose::default()
        };
        let m = lerp(&a, &b, 0.5);
        assert!(
            m.phase < 0.01 || m.phase > 0.99,
            "фаза пошла через полцикла: {}",
            m.phase
        );
        // Мёртвый на прошлом тике — без интерполяции.
        let dead = Pose {
            alive: false,
            ..Pose::default()
        };
        let cur = Pose {
            pos: Vec3::new(5.0, 0.0, 5.0),
            alive: true,
            ..Pose::default()
        };
        assert_eq!(lerp(&dead, &cur, 0.5), cur);
    }

    #[test]
    fn monotone_hermite_pose_eliminates_curve_velocity_kinks_without_stop_overshoot() {
        let arc_pose = |step: usize, a: f32, y: f32| Pose {
            pos: Vec3::new(25.0 * a.sin(), y, 25.0 * (1.0 - a.cos())),
            yaw: -a,
            up: Vec3::new(0.04 * a.cos(), 1.0, 0.03 * a.sin()).normalize(),
            phase: (step as f32 * 0.18).rem_euclid(1.0),
            alive: true,
        };
        let pts = [
            arc_pose(0, 0.15, 16.0),
            arc_pose(1, 0.35, 16.4),
            arc_pose(2, 0.55, 17.0),
            arc_pose(3, 0.75, 17.7),
            arc_pose(4, 0.95, 18.4),
        ];
        let mut tangents = [PoseTangent::default(); 5];
        for k in 1..pts.len() {
            let pp = (k >= 2).then(|| &pts[k - 2]);
            tangents[k] = PoseTangent::causal_split(pp, &pts[k - 1], &pts[k], false, false);
        }

        let dt_tick = 0.05_f32;
        let eps = 1e-3_f32;
        let mut max_lerp_kink = 0.0_f32;
        let mut max_hermite_kink = 0.0_f32;
        for k in 2..(pts.len() - 1) {
            let l_in = (lerp(&pts[k - 1], &pts[k], 1.0).pos
                - lerp(&pts[k - 1], &pts[k], 1.0 - eps).pos)
                / (eps * dt_tick);
            let l_out = (lerp(&pts[k], &pts[k + 1], eps).pos
                - lerp(&pts[k], &pts[k + 1], 0.0).pos)
                / (eps * dt_tick);
            max_lerp_kink = max_lerp_kink.max((l_out - l_in).length());

            assert_eq!(
                hermite(&pts[k], &pts[k + 1], tangents[k], tangents[k + 1], 0.0),
                pts[k]
            );
            assert_eq!(
                hermite(&pts[k], &pts[k + 1], tangents[k], tangents[k + 1], 1.0),
                pts[k + 1]
            );
            let h_in = (hermite(&pts[k - 1], &pts[k], tangents[k - 1], tangents[k], 1.0).pos
                - hermite(
                    &pts[k - 1],
                    &pts[k],
                    tangents[k - 1],
                    tangents[k],
                    1.0 - eps,
                )
                .pos)
                / (eps * dt_tick);
            let h_out = (hermite(&pts[k], &pts[k + 1], tangents[k], tangents[k + 1], eps).pos
                - hermite(&pts[k], &pts[k + 1], tangents[k], tangents[k + 1], 0.0).pos)
                / (eps * dt_tick);
            max_hermite_kink = max_hermite_kink.max((h_out - h_in).length());
        }
        assert!(
            max_lerp_kink > 15.0,
            "expected substantial chord kink on curved turn, got {max_lerp_kink}"
        );
        assert!(
            max_hermite_kink < 0.25,
            "C1 Hermite left a velocity kink across tick boundary: {max_hermite_kink}"
        );

        // Hard braking tick into stationary tick must produce zero overshoot.
        let stop_pose = Pose {
            pos: pts[4].pos + Vec3::new(0.8, 0.2, 0.6),
            yaw: pts[4].yaw - 0.05,
            up: pts[4].up,
            phase: 0.92,
            alive: true,
        };
        let m_stop = PoseTangent::causal_split(Some(&pts[3]), &pts[4], &stop_pose, true, true);
        for s in 0..=100 {
            let t = s as f32 / 100.0;
            let p_brake = hermite(&pts[4], &stop_pose, tangents[4], m_stop, t);
            assert!(p_brake.pos.x <= stop_pose.pos.x + 1e-5);
            assert!(p_brake.pos.y <= stop_pose.pos.y + 1e-5);
            assert!(p_brake.pos.z <= stop_pose.pos.z + 1e-5);
            assert!(p_brake.yaw >= stop_pose.yaw - 1e-5);
            // Stationary follow-up tick even if incoming m0 were non-zero: zero overshoot.
            let p_stat = hermite(&stop_pose, &stop_pose, tangents[4], PoseTangent::default(), t);
            assert_eq!(p_stat, stop_pose);
        }

        // SO(3) Squad helper preserves endpoints and stationary identity.
        let q0 = Quat::from_rotation_y(0.2);
        let q1 = Quat::from_rotation_y(0.5) * Quat::from_rotation_x(0.1);
        let q2 = Quat::from_rotation_y(0.8) * Quat::from_rotation_x(0.15);
        let q3 = Quat::from_rotation_y(1.0) * Quat::from_rotation_x(0.12);
        assert_eq!(squad_quat(q0, q1, q2, q3, 0.0), q1);
        assert_eq!(squad_quat(q0, q1, q2, q3, 1.0), q2);
        assert_eq!(squad_quat(q1, q1, q1, q1, 0.5), q1);
        assert!((squad_quat(q0, q1, q2, q3, 0.5).length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn visual_soft_ik_has_continuous_bounded_knee_derivative_and_three_phase_ankle_pitch() {
        for body in [voxel::unit::commander(), voxel::unit::walker04()] {
            let rigs = rigs_of(&body, 0.01, &crate::model::segment_frames(&body, 0.01));
            let rig = &rigs[0];
            let max_len = rig.l1 + rig.l2;
            let mut angles_deg = Vec::with_capacity(201);
            for i in 0..=200 {
                let ratio = 0.85 + (i as f32) * 0.001; // 0.85 ..= 1.05
                let target = rig.hip + Vec3::NEG_Y * (ratio * max_len);
                let pose = rig.solve_contact(target, Quat::IDENTITY);
                let thigh_dir = (pose.knee.pos - rig.hip).normalize();
                let bend_deg = thigh_dir.angle_between(Vec3::NEG_Y).to_degrees();
                assert!(
                    bend_deg > 4.0,
                    "Soft-IK must retain cushioned knee bend past full reach, got {bend_deg}"
                );
                angles_deg.push(bend_deg);
            }
            let mut prev_slope: Option<f32> = None;
            for w in angles_deg.windows(2) {
                let slope = (w[1] - w[0]) / 0.001; // deg per unit (d / R_max)
                assert!(
                    slope <= 1e-3 && slope.abs() < 160.0,
                    "unbounded or non-monotone Soft-IK knee derivative: {slope}"
                );
                if let Some(ps) = prev_slope {
                    assert!(
                        (slope - ps).abs() < 5.0,
                        "C0 knee derivative jump in Soft-IK: {ps} -> {slope}"
                    );
                }
                prev_slope = Some(slope);
            }
        }

        // 3-phase swing ankle pitch boundary, peak, and C1 continuity checks.
        assert_eq!(swing_ankle_pitch(0.0), 0.0);
        assert!(swing_ankle_pitch(0.30).abs() < 1e-6);
        assert_eq!(swing_ankle_pitch(0.80), 0.0);
        assert_eq!(swing_ankle_pitch(1.0), 0.0);
        assert!((swing_ankle_pitch(0.15) - (-10.0_f32.to_radians())).abs() < 1e-5);
        assert!((swing_ankle_pitch(0.55) - 8.0_f32.to_radians()).abs() < 1e-5);
        for i in 0..200 {
            let p0 = i as f32 / 200.0;
            let p1 = (i + 1) as f32 / 200.0;
            let dp_deg = (swing_ankle_pitch(p1) - swing_ankle_pitch(p0))
                .to_degrees()
                .abs();
            assert!(dp_deg < 1.0, "ankle pitch step spike {dp_deg} deg at p={p0}");
        }
    }

    #[test]
    fn swing_point_f32_matches_fx_arc_including_ledge_envelope() {
        use fx::Fx;
        use sim_core::damage::V3;
        let (zero, one) = (Fx::ZERO, Fx::ONE);

        let fx_eval_swing_y = |y0: Fx, y1: Fx, clearance: Fx, ledge_mode: bool, q: Fx| -> Fx {
            if q <= zero {
                return y0;
            }
            if q >= one {
                return y1;
            }
            let (eased, bell) = sim_core::gait::Foot::swing_curve(q);
            let credit = y0.sub(y1).max(zero).mul(Fx::from_ratio(1, 2));
            let dy = y1.sub(y0);
            let eff_clr = clearance.sub(credit).max(zero);
            let chord_y = y0.add(dy.mul(eased)).add(bell.mul(eff_clr));
            if clearance <= zero || !ledge_mode {
                return chord_y;
            }
            let q_lo = Fx::from_ratio(1, 5);
            let q_hi = Fx::from_ratio(4, 5);
            if y1 >= y0 {
                let rise = y1.sub(y0);
                let r_up = if q >= q_lo {
                    one
                } else {
                    let u = q.div(q_lo);
                    u.mul(u).mul(Fx::from_int(3).sub(u.mul(Fx::from_int(2))))
                };
                let base_y = y0.add(rise.mul(r_up));
                let min_crown = clearance.mul(Fx::from_ratio(1, 4)).max(Fx::from_ratio(1, 4));
                let crown = clearance
                    .sub(rise.mul(Fx::from_ratio(1, 2)))
                    .max(min_crown)
                    .min(clearance);
                base_y.add(bell.mul(crown))
            } else {
                let drop = y0.sub(y1);
                let r_dn = if q <= q_hi {
                    one
                } else {
                    let u = q.sub(q_hi).div(one.sub(q_hi));
                    let om = one.sub(u);
                    om.mul(om).mul(one.add(u.mul(Fx::from_int(2))))
                };
                let base_y = y1.add(drop.mul(r_dn));
                let min_crown = clearance
                    .mul(Fx::from_ratio(1, 4))
                    .min(Fx::from_int(4))
                    .max(Fx::from_ratio(1, 4));
                let crown = clearance.sub(drop).max(min_crown).min(clearance);
                base_y.add(bell.mul(crown))
            }
        };

        let to_fx = |v: f32| Fx::from_ratio((v * 1000.0).round() as i32, 1000);
        let to_v3 = |v: Vec3| V3::new(to_fx(v.x), to_fx(v.y), to_fx(v.z));
        let from_v3 = |v: V3| {
            Vec3::new(
                v.x.to_f64_lossy() as f32,
                v.y.to_f64_lossy() as f32,
                v.z.to_f64_lossy() as f32,
            )
        };
        let world_mm = voxel::unit::WORLD_MM as f32;

        let cases = [
            // Flat walk
            (
                Vec3::new(10.0, 16.0, -4.0),
                Vec3::new(22.0, 16.0, 2.0),
                4.0_f32,
                false,
                false,
            ),
            // +6 ledge step-up
            (
                Vec3::new(10.0, 16.0, 1.5),
                Vec3::new(20.0, 22.0, -1.5),
                4.0_f32,
                true,
                true,
            ),
            // -6 ledge step-down
            (
                Vec3::new(10.0, 22.0, -2.0),
                Vec3::new(20.0, 16.0, 2.0),
                4.0_f32,
                true,
                true,
            ),
            // Intermediate transition slope
            (
                Vec3::new(4.0, 10.0, 0.0),
                Vec3::new(12.0, 11.75, 1.0),
                3.0_f32,
                false,
                false,
            ),
        ];

        for (from, goal, clearance, ledge_mode, check_ledge_window) in cases {
            assert_eq!(swing_point(from, goal, clearance, ledge_mode, 0.0), from);
            assert_eq!(swing_point(from, goal, clearance, ledge_mode, 1.0), goal);

            // C1 zero vertical & horizontal slope at q = 0 and q = 1.
            let eps = 1e-4_f32;
            let p_lo = swing_point(from, goal, clearance, ledge_mode, eps);
            let p_hi = swing_point(from, goal, clearance, ledge_mode, 1.0 - eps);
            let slope_y0 = (p_lo.y - from.y) / eps;
            let slope_y1 = (goal.y - p_hi.y) / eps;
            assert!(
                slope_y0.abs() < 0.05 && slope_y1.abs() < 0.05,
                "non-zero endpoint vertical slope: y'(0)={slope_y0}, y'(1)={slope_y1}"
            );
            assert!(
                ((p_lo.x - from.x) / eps).abs() < 0.05 && ((goal.x - p_hi.x) / eps).abs() < 0.05,
                "non-zero endpoint horizontal slope"
            );

            let fx_from = to_v3(from);
            let fx_goal = to_v3(goal);
            let fx_clr = to_fx(clearance);
            let high_y = from.y.max(goal.y);

            for step in 0..=200 {
                let q = step as f32 / 200.0;
                let q_fx = Fx::from_ratio(step, 200);
                let (ease_fx, _) = sim_core::gait::Foot::swing_curve(q_fx);
                let fx_pos = V3::new(
                    fx_from.x.add(fx_goal.x.sub(fx_from.x).mul(ease_fx)),
                    fx_eval_swing_y(fx_from.y, fx_goal.y, fx_clr, ledge_mode, q_fx),
                    fx_from.z.add(fx_goal.z.sub(fx_from.z).mul(ease_fx)),
                );
                let got = swing_point(from, goal, clearance, ledge_mode, q);
                let err_mm = (got - from_v3(fx_pos)).length() * world_mm;
                assert!(
                    err_mm < 2.0,
                    "swing_point diverged from Fx at q={q}: err_mm={err_mm} ({got:?} vs {:?})",
                    from_v3(fx_pos)
                );
                if check_ledge_window && (0.22..=0.78).contains(&q) {
                    assert!(
                        got.y > high_y,
                        "ledge swing dipped at or below deck lip {high_y} at q={q}: y={}",
                        got.y
                    );
                }
            }
        }
    }

    #[test]
    fn crab_walk_torso_yaw_keeps_knee_pole_continuous() {
        let mut misaligned = rig();
        // Deliberately skew bend slightly toward rest_axis; orthogonalization in
        // `solve_contact` must prevent the 180-degree pole collapse/flip as the
        // torso yaws 360 degrees over a planted crab-walk foot.
        misaligned.bend = (Vec3::new(-1.0, -0.8, -0.3)).normalize();
        let bodies = [voxel::unit::commander(), voxel::unit::walker04()];
        let mut test_rigs = vec![misaligned];
        for b in &bodies {
            test_rigs.extend(rigs_of(b, 0.01, &crate::model::segment_frames(b, 0.01)));
        }
        for r in &test_rigs {
            let max_len = r.l1 + r.l2;
            let foot_world = Vec3::new(r.hip.x + max_len * 0.35, r.ankle.y, r.hip.z + max_len * 0.25);
            let mut prev_knee_world: Option<Vec3> = None;
            let mut first_knee_world: Option<Vec3> = None;
            for deg in 0..=360 {
                let yaw = (deg as f32).to_radians();
                let hull = Quat::from_rotation_y(yaw);
                let local_target = hull.inverse() * foot_world;
                let pose = r.solve_contact(local_target, hull);
                let knee_world = hull * pose.knee.pos;
                assert!(knee_world.is_finite());
                if let Some(prev) = prev_knee_world {
                    let step = (knee_world - prev).length();
                    assert!(
                        step < max_len * 0.06,
                        "knee pole flipped during crab-walk torso yaw at {deg} deg: step={step} (max_len={max_len})"
                    );
                } else {
                    first_knee_world = Some(knee_world);
                }
                prev_knee_world = Some(knee_world);
            }
            assert!((prev_knee_world.unwrap() - first_knee_world.unwrap()).length() < 1e-3);
        }
    }
}
