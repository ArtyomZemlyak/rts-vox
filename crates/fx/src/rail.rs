//! Детерминированная 3D-геометрия железнодорожных путей в `Fx` (Q32.32).
//!
//! - При укладке ребра (и восстановлении снимка) запекается таблица хорд
//!   равной 3D-длины дуги (`ChordSample`: позиция + ортонормированный базис).
//! - В горячем тике выборка позы тележки выполняется за O(1) линейной
//!   интерполяцией без `sqrt` и без тригонометрии.
//! - Поддерживает произвольную модульную ширину пути в полосах (`lanes: u8`)
//!   с единой формулой минимального радиуса поворота `min_turn_radius`.

use crate::angle::{atan2_rad, cos_rad, rad_to_bin, sin_rad, PI_FX, TWO_PI_FX};
use crate::Fx;

/// Предзапечённый ортонормированный 3D-кадр на оси пути.
/// НЕ сохраняется в снимок — восстанавливается детерминированно из `TrackCurve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordSample {
    /// Мировая позиция оси пути (1 ед. = 0.1 м).
    pub pos: [Fx; 3],
    /// Единичный вектор касательной вдоль ребра (от начала к концу).
    pub tangent: [Fx; 3],
    /// Единичный вектор вверх (перпендикулярен `tangent`, лежит в вертикальной плоскости).
    pub up: [Fx; 3],
    /// Единичный горизонтальный вектор вправо (`tangent × up`, точнее `(tz, 0, -tx)` нормированный).
    pub right: [Fx; 3],
}

/// Аналитическое описание одного сегмента ж/д-ребра (компактно сериализуется в снимок).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackCurve {
    /// Прямой участок (допускает плавный продольный уклон).
    Line {
        start: [Fx; 3],
        end: [Fx; 3],
        /// Плавный S-переход высоты (вертикальные сопрягающие кривые) вместо резкого перелома.
        smooth_grade: bool,
    },
    /// Точная круговая дуга в плоскости XZ с опциональным плавным уклоном по Y.
    Arc {
        center: [Fx; 2],
        radius: Fx,
        start_rad: Fx,
        /// Знаковый угол дуги в радианах (`> 0` против часовой в XZ, `< 0` по часовой).
        sweep_rad: Fx,
        start_y: Fx,
        end_y: Fx,
        smooth_grade: bool,
    },
}

/// Нормализация разности углов в `[-π, π]`.
pub const fn wrap_rad_diff(diff: Fx) -> Fx {
    let mut d = diff.0.wrapping_rem(TWO_PI_FX.0);
    if d > PI_FX.0 {
        d = d.wrapping_sub(TWO_PI_FX.0);
    } else if d < PI_FX.0.wrapping_neg() {
        d = d.wrapping_add(TWO_PI_FX.0);
    }
    Fx(d)
}

/// Смешение двух `Fx`: `a + (b - a) * t` (`t ∈ [0, 1]`).
#[inline]
pub const fn lerp_fx(a: Fx, b: Fx, t: Fx) -> Fx {
    a.add(b.sub(a).mul(t))
}

/// Смешение двух 3D-векторов `Fx`.
#[inline]
pub const fn lerp3(a: [Fx; 3], b: [Fx; 3], t: Fx) -> [Fx; 3] {
    [
        lerp_fx(a[0], b[0], t),
        lerp_fx(a[1], b[1], t),
        lerp_fx(a[2], b[2], t),
    ]
}

// На осевой горизонтальной прямой смещение вдоль хорды уже равно сдвигу
// координаты. Деление и обратное умножение в Q32.32 теряют младшие биты,
// и при выборе опоры целая координата 108 попадает в ячейку 107.
#[inline]
fn chord_position(a: [Fx; 3], b: [Fx; 3], span: Fx, offset: Fx, frac: Fx) -> [Fx; 3] {
    if a[1] == b[1] && span.0 > 0 && offset.0 >= 0 && offset <= span {
        let axis = if a[0] == b[0] { 2 } else { 0 };
        let delta = b[axis].sub(a[axis]);
        if a[2 - axis] == b[2 - axis] && delta.abs() == span {
            let mut p = a;
            p[axis] = if delta.0 < 0 {
                a[axis].sub(offset)
            } else {
                a[axis].add(offset)
            };
            return p;
        }
    }
    lerp3(a, b, frac)
}

/// Скалярное произведение 3D-векторов `Fx`.
#[inline]
pub const fn dot3(a: [Fx; 3], b: [Fx; 3]) -> Fx {
    a[0].mul(b[0]).add(a[1].mul(b[1])).add(a[2].mul(b[2]))
}

/// Длина 3D-вектора в `Fx` (используется ТОЛЬКО при запекании, не в горячем тике).
#[inline]
pub fn len3(v: [Fx; 3]) -> Fx {
    let x = v[0].0 as i128;
    let y = v[1].0 as i128;
    let z = v[2].0 as i128;
    // (x^2 + y^2 + z^2) в Q64.64 -> isqrt даёт Q32.32 напрямую!
    let ax = x.unsigned_abs();
    let ay = y.unsigned_abs();
    let az = z.unsigned_abs();
    let sq = ax
        .wrapping_mul(ax)
        .wrapping_add(ay.wrapping_mul(ay))
        .wrapping_add(az.wrapping_mul(az));
    Fx(sq.isqrt() as i64)
}

/// Нормировка 3D-вектора (только при запекании).
pub fn norm3(v: [Fx; 3]) -> [Fx; 3] {
    let l = len3(v);
    if l.0 <= 0 {
        return [Fx::ONE, Fx::ZERO, Fx::ZERO];
    }
    [v[0].div(l), v[1].div(l), v[2].div(l)]
}

/// Векторное произведение `a × b` в правосторонней системе координат.
#[inline]
pub const fn cross3(a: [Fx; 3], b: [Fx; 3]) -> [Fx; 3] {
    [
        a[1].mul(b[2]).sub(a[2].mul(b[1])),
        a[2].mul(b[0]).sub(a[0].mul(b[2])),
        a[0].mul(b[1]).sub(a[1].mul(b[0])),
    ]
}

/// Построение ортонормированного `ChordSample` из позиции и касательной (без крена).
pub fn frame_from_tangent(pos: [Fx; 3], raw_tangent: [Fx; 3]) -> ChordSample {
    let tangent = norm3(raw_tangent);
    // Горизонтальный вектор вправо: `world_up (0, 1, 0) × tangent`?
    // Проверим ориентацию движка: в `damage::Frame` при head=0 (+X): x=(1,0,0), y=(0,1,0), z=(0,0,1).
    // Для tangent=(1,0,0) и up=(0,1,0) правая ось (+Z) = tangent × up?
    // (1,0,0) × (0,1,0) = (0,0,1) = +Z!
    let world_up = [Fx::ZERO, Fx::ONE, Fx::ZERO];
    let raw_right = cross3(tangent, world_up);
    let right_len = len3(raw_right);
    let right = if right_len.0 > 0 {
        [
            raw_right[0].div(right_len),
            Fx::ZERO,
            raw_right[2].div(right_len),
        ]
    } else {
        [Fx::ZERO, Fx::ZERO, Fx::ONE]
    };
    // up = right × tangent: для right=(0,0,1), tangent=(1,0,0) -> (0,1,0) = +Y!
    let up = norm3(cross3(right, tangent));
    ChordSample {
        pos,
        tangent,
        up,
        right,
    }
}

/// Кубический S-профиль `3u^2 - 2u^3` (`u ∈ [0, 1]`) для плавных вертикальных сопряжений.
#[inline]
const fn smoothstep(u: Fx) -> Fx {
    let u2 = u.mul(u);
    let three = Fx::from_int(3);
    let two = Fx::from_int(2);
    u2.mul(three.sub(two.mul(u)))
}

/// Производная `smoothstep`: `6u(1 - u)`.
#[inline]
const fn smoothstep_deriv(u: Fx) -> Fx {
    Fx::from_int(6).mul(u).mul(Fx::ONE.sub(u))
}

/// Оценка позиции и производной по параметру `u ∈ [0, 1]` на `TrackCurve`.
pub fn eval_curve(curve: &TrackCurve, u: Fx) -> ([Fx; 3], [Fx; 3]) {
    let u = u.max(Fx::ZERO).min(Fx::ONE);
    match *curve {
        TrackCurve::Line {
            start,
            end,
            smooth_grade,
        } => {
            let dx = end[0].sub(start[0]);
            let dy = end[1].sub(start[1]);
            let dz = end[2].sub(start[2]);
            let (y, dy_du) = if smooth_grade {
                (
                    start[1].add(dy.mul(smoothstep(u))),
                    dy.mul(smoothstep_deriv(u)),
                )
            } else {
                (start[1].add(dy.mul(u)), dy)
            };
            let pos = [start[0].add(dx.mul(u)), y, start[2].add(dz.mul(u))];
            let deriv = [dx, dy_du, dz];
            (pos, deriv)
        }
        TrackCurve::Arc {
            center,
            radius,
            start_rad,
            sweep_rad,
            start_y,
            end_y,
            smooth_grade,
        } => {
            let theta = start_rad.add(sweep_rad.mul(u));
            let c = cos_rad(theta);
            let s = sin_rad(theta);
            let dy = end_y.sub(start_y);
            let (y, dy_du) = if smooth_grade {
                (
                    start_y.add(dy.mul(smoothstep(u))),
                    dy.mul(smoothstep_deriv(u)),
                )
            } else {
                (start_y.add(dy.mul(u)), dy)
            };
            let pos = [
                center[0].add(radius.mul(c)),
                y,
                center[1].add(radius.mul(s)),
            ];
            // d/du [R cos(theta), y(u), R sin(theta)] = [-R*sweep*sin, dy_du, R*sweep*cos]
            let rs = radius.mul(sweep_rad);
            let deriv = [rs.mul(s).neg(), dy_du, rs.mul(c)];
            (pos, deriv)
        }
    }
}

/// Оценка горизонтальной длины `TrackCurve` в `Fx`.
pub fn approx_curve_len(curve: &TrackCurve) -> Fx {
    match *curve {
        TrackCurve::Line { start, end, .. } => {
            len3([end[0].sub(start[0]), end[1].sub(start[1]), end[2].sub(start[2])])
        }
        TrackCurve::Arc {
            radius,
            sweep_rad,
            start_y,
            end_y,
            ..
        } => {
            let horiz = radius.mul(sweep_rad.abs());
            let dy = end_y.sub(start_y);
            len3([horiz, dy, Fx::ZERO])
        }
    }
}

/// Запекает 3D-таблицу хорд равной 3D-длины дуги с шагом `step` (например, `8` вокселей).
/// Возвращает `(exact_3d_length, samples)`.
/// Гарантия: `samples.len() >= 2`; последний элемент точно на `end`.
pub fn bake_chords(curve: &TrackCurve, step: Fx) -> (Fx, Vec<ChordSample>) {
    let step = if step.0 <= 0 { Fx::from_int(8) } else { step };
    let est = approx_curve_len(curve);
    if est.0 <= 0 {
        let (p, d) = eval_curve(curve, Fx::ZERO);
        let f = frame_from_tangent(p, d);
        return (Fx::ZERO, vec![f, f]);
    }
    // Сначала строим плотную кумулятивную таблицу длин дуги (подшаг ~2 вокселя, 16..=512 отрезков).
    let fine_n = ((est.to_int_trunc().max(1) / 2) as usize).clamp(16, 512);
    let mut fine_pos = Vec::with_capacity(fine_n + 1);
    let mut fine_tan = Vec::with_capacity(fine_n + 1);
    let mut fine_s = Vec::with_capacity(fine_n + 1);
    let mut acc = Fx::ZERO;
    let fine_n_fx = Fx::from_int(fine_n as i32);
    for i in 0..=fine_n {
        let u = Fx::from_int(i as i32).div(fine_n_fx);
        let (p, d) = eval_curve(curve, u);
        if i > 0 {
            let prev: [Fx; 3] = fine_pos[i - 1];
            let seg = len3([p[0].sub(prev[0]), p[1].sub(prev[1]), p[2].sub(prev[2])]);
            acc = acc.add(seg);
        }
        fine_pos.push(p);
        fine_tan.push(d);
        fine_s.push(acc);
    }
    let total = acc;
    if total.0 <= 0 {
        let f = frame_from_tangent(fine_pos[0], fine_tan[0]);
        return (Fx::ZERO, vec![f, f]);
    }
    let count = ((total.div(step)).to_int_trunc().max(1) as usize).min(4096);
    let mut out = Vec::with_capacity(count + 1);
    let mut cursor = 0usize;
    for k in 0..=count {
        let target_s = if k == count {
            total
        } else {
            step.mul(Fx::from_int(k as i32)).min(total)
        };
        while cursor + 1 < fine_n && fine_s[cursor + 1].0 < target_s.0 {
            cursor += 1;
        }
        let s0 = fine_s[cursor];
        let s1 = fine_s[cursor + 1];
        let ds = s1.sub(s0);
        let offset = target_s.sub(s0);
        let frac = if ds.0 > 0 {
            offset.div(ds).max(Fx::ZERO).min(Fx::ONE)
        } else {
            Fx::ZERO
        };
        let pos = chord_position(fine_pos[cursor], fine_pos[cursor + 1], ds, offset, frac);
        let tan = lerp3(fine_tan[cursor], fine_tan[cursor + 1], frac);
        out.push(frame_from_tangent(pos, tan));
    }
    (total, out)
}

/// Запекает цепочку из нескольких `TrackCurve` в единую таблицу хорд с равным шагом `step`.
pub fn bake_chain(curves: &[TrackCurve], step: Fx) -> (Fx, Vec<ChordSample>) {
    if curves.is_empty() {
        let f = frame_from_tangent([Fx::ZERO; 3], [Fx::ONE, Fx::ZERO, Fx::ZERO]);
        return (Fx::ZERO, vec![f, f]);
    }
    if curves.len() == 1 {
        return bake_chords(&curves[0], step);
    }
    let step = if step.0 <= 0 { Fx::from_int(8) } else { step };
    // Собираем тонкую кумулятивную полилинию по всем сегментам, затем пересэмплируем с шагом `step`.
    let mut fine_pos: Vec<[Fx; 3]> = Vec::new();
    let mut fine_tan: Vec<[Fx; 3]> = Vec::new();
    let mut fine_s: Vec<Fx> = Vec::new();
    let mut acc = Fx::ZERO;
    for (ci, curve) in curves.iter().enumerate() {
        let est = approx_curve_len(curve);
        let fine_n = ((est.to_int_trunc().max(1) / 2) as usize).clamp(8, 256);
        let fine_n_fx = Fx::from_int(fine_n as i32);
        let start_i = usize::from(ci > 0);
        for i in start_i..=fine_n {
            let u = Fx::from_int(i as i32).div(fine_n_fx);
            let (p, d) = eval_curve(curve, u);
            if let Some(&prev) = fine_pos.last() {
                let seg = len3([p[0].sub(prev[0]), p[1].sub(prev[1]), p[2].sub(prev[2])]);
                acc = acc.add(seg);
            }
            fine_pos.push(p);
            fine_tan.push(d);
            fine_s.push(acc);
        }
    }
    let total = acc;
    if total.0 <= 0 || fine_pos.len() < 2 {
        let f = frame_from_tangent(
            fine_pos.first().copied().unwrap_or([Fx::ZERO; 3]),
            fine_tan
                .first()
                .copied()
                .unwrap_or([Fx::ONE, Fx::ZERO, Fx::ZERO]),
        );
        return (Fx::ZERO, vec![f, f]);
    }
    let count = ((total.div(step)).to_int_trunc().max(1) as usize).min(8192);
    let last_idx = fine_pos.len() - 1;
    let mut out = Vec::with_capacity(count + 1);
    let mut cursor = 0usize;
    for k in 0..=count {
        let target_s = if k == count {
            total
        } else {
            step.mul(Fx::from_int(k as i32)).min(total)
        };
        while cursor + 1 < last_idx && fine_s[cursor + 1].0 < target_s.0 {
            cursor += 1;
        }
        let s0 = fine_s[cursor];
        let s1 = fine_s[cursor + 1];
        let ds = s1.sub(s0);
        let offset = target_s.sub(s0);
        let frac = if ds.0 > 0 {
            offset.div(ds).max(Fx::ZERO).min(Fx::ONE)
        } else {
            Fx::ZERO
        };
        let pos = chord_position(fine_pos[cursor], fine_pos[cursor + 1], ds, offset, frac);
        let tan = lerp3(fine_tan[cursor], fine_tan[cursor + 1], frac);
        out.push(frame_from_tangent(pos, tan));
    }
    (total, out)
}

/// Выборка 3D-позы на пути за O(1) без `sqrt` и без тригонометрии!
///
/// - `s`: дистанция вдоль ребра в `[0, total_len]` (клампится).
/// - `lane_offset_world`: поперечное смещение вправо от центральной оси
///   (для `lanes` полос и смещения полосы `lane_idx`: `(lane_idx - (lanes - 1)/2) * lane_width`).
pub fn sample_chord(
    chords: &[ChordSample],
    total_len: Fx,
    step: Fx,
    s: Fx,
    lane_offset_world: Fx,
) -> ChordSample {
    let n = chords.len();
    if n == 0 {
        return ChordSample {
            pos: [Fx::ZERO; 3],
            tangent: [Fx::ONE, Fx::ZERO, Fx::ZERO],
            up: [Fx::ZERO, Fx::ONE, Fx::ZERO],
            right: [Fx::ZERO, Fx::ZERO, Fx::ONE],
        };
    }
    if n == 1 || total_len.0 <= 0 {
        return shift_sample(chords[0], lane_offset_world);
    }
    let s = s.max(Fx::ZERO).min(total_len);
    let last = n - 1;
    let step = if step.0 <= 0 { Fx::from_int(8) } else { step };
    // Последний отрезок `[last-1, last]` может иметь длину `rem = total_len - (last-1)*step`.
    let idx = (s.div(step).to_int_trunc().max(0) as usize).min(last - 1);
    let base_s = step.mul(Fx::from_int(idx as i32));
    let span = if idx == last - 1 {
        total_len.sub(base_s)
    } else {
        step
    };
    let offset = s.sub(base_s);
    let frac = if span.0 > 0 {
        offset.div(span).max(Fx::ZERO).min(Fx::ONE)
    } else {
        Fx::ONE
    };
    let a = chords[idx];
    let b = chords[idx + 1];
    let sample = ChordSample {
        pos: chord_position(a.pos, b.pos, span, offset, frac),
        tangent: lerp3(a.tangent, b.tangent, frac),
        up: lerp3(a.up, b.up, frac),
        right: lerp3(a.right, b.right, frac),
    };
    shift_sample(sample, lane_offset_world)
}

#[inline]
const fn shift_sample(mut s: ChordSample, lateral: Fx) -> ChordSample {
    if lateral.0 != 0 {
        s.pos = [
            s.pos[0].add(s.right[0].mul(lateral)),
            s.pos[1].add(s.right[1].mul(lateral)),
            s.pos[2].add(s.right[2].mul(lateral)),
        ];
    }
    s
}

/// Поперечное смещение центра подпоезда шириной `train_lanes` полос,
/// едущего на пути шириной `edge_lanes` полос начиная с `lane_offset` (`0..=edge_lanes-train_lanes`).
#[inline]
pub const fn lane_center_offset(
    edge_lanes: u8,
    train_lanes: u8,
    lane_offset: u8,
    lane_width: Fx,
) -> Fx {
    // Центр полосы `lane_offset..lane_offset+train_lanes` относительно центра `0..edge_lanes`:
    // ((2 * lane_offset + train_lanes) - edge_lanes) / 2 * lane_width
    let num = (lane_offset as i32)
        .wrapping_mul(2)
        .wrapping_add(train_lanes as i32)
        .wrapping_sub(edge_lanes as i32);
    lane_width.mul(Fx::from_ratio(num, 2))
}

/// Универсальный минимальный радиус поворота центральной оси пути для произвольной
/// ширины `lanes` полос:
/// `R_min(K) = base_min_radius + (K - 1) * lane_width / 2 + clearance(K, car_len, gap)`.
pub fn min_turn_radius(
    base_min_radius: Fx,
    lane_width: Fx,
    lanes: u8,
    car_len: Fx,
    coupler_gap: Fx,
) -> Fx {
    let k = lanes.max(1) as i32;
    let half_extra = lane_width.mul(Fx::from_ratio(k.wrapping_sub(1), 2));
    // Запас на то, чтобы внутренние углы соседних широких вагонов не сталкивались на дуге:
    // при зазоре g и длине L, ширине W = K*lane_width: R >= W * L / (2 * g) (при K > 1).
    let corner_r = if k > 1 && coupler_gap.0 > 0 {
        let w = lane_width.mul(Fx::from_int(k));
        w.mul(car_len).div(coupler_gap.mul(Fx::from_int(2)))
    } else {
        Fx::ZERO
    };
    base_min_radius.add(half_extra).max(corner_r)
}

/// Компенсация усадки хорды жёсткой базы тележек `bogie_span` на дуге радиуса `radius`:
/// `Δs ≈ b + b^3 / (24 * R^2)` (без `asin`, ошибка `< 0.1 мм` при `b <= R`).
pub fn bogie_arc_span(bogie_span: Fx, radius: Option<Fx>) -> Fx {
    let Some(r) = radius else {
        return bogie_span;
    };
    if r.0 <= 0 || bogie_span.0 <= 0 {
        return bogie_span;
    }
    let ratio = bogie_span.div(r);
    let r2 = ratio.mul(ratio);
    let corr = bogie_span.mul(r2).div(Fx::from_int(24));
    bogie_span.add(corr)
}

/// Построение плавного пути `Line -> Fillet Arc -> Line` через 1 промежуточную контрольную точку
/// `mid` с гарантированным радиусом скругления `>= min_radius`.
/// Если точки почти коллинеарны, возвращает один прямой сегмент `Line`.
pub fn build_fillet_path(
    start: [Fx; 3],
    mid: Option<[Fx; 3]>,
    end: [Fx; 3],
    min_radius: Fx,
    smooth_grade: bool,
) -> Option<Vec<TrackCurve>> {
    let Some(mid) = mid else {
        let seg = TrackCurve::Line {
            start,
            end,
            smooth_grade,
        };
        if approx_curve_len(&seg).0 <= 0 {
            return None;
        }
        return Some(vec![seg]);
    };
    let d1x = mid[0].sub(start[0]);
    let d1z = mid[2].sub(start[2]);
    let d2x = end[0].sub(mid[0]);
    let d2z = end[2].sub(mid[2]);
    let l1 = len3([d1x, Fx::ZERO, d1z]);
    let l2 = len3([d2x, Fx::ZERO, d2z]);
    if l1.0 <= 0 || l2.0 <= 0 {
        return None;
    }
    let u1x = d1x.div(l1);
    let u1z = d1z.div(l1);
    let u2x = d2x.div(l2);
    let u2z = d2z.div(l2);

    // Угол поворота между направлениями u1 и u2.
    let cross = u1x.mul(u2z).sub(u1z.mul(u2x));
    let dot = u1x.mul(u2x).add(u1z.mul(u2z));
    let turn = atan2_rad(cross.0, dot.0);
    let abs_turn = turn.abs();
    // Почти прямая (< ~1.5 градуса = 0.026 рад): соединяем напрямую, только если
    // промежуточная точка `mid[1]` лежит на прямой по высоте (не срезаем гребни мостов!).
    if abs_turn.0 < Fx::from_ratio(26, 1000).0 {
        let total_l = l1.add(l2);
        let frac = if total_l.0 > 0 { l1.div(total_l) } else { Fx::from_ratio(1, 2) };
        let lin_y = lerp_fx(start[1], end[1], frac);
        if mid[1].sub(lin_y).abs() <= Fx::from_int(2) {
            return Some(vec![TrackCurve::Line {
                start,
                end,
                smooth_grade,
            }]);
        }
        return Some(vec![
            TrackCurve::Line {
                start,
                end: mid,
                smooth_grade,
            },
            TrackCurve::Line {
                start: mid,
                end,
                smooth_grade,
            },
        ]);
    }
    // Запрещаем разворот острее ~150 градусов.
    if abs_turn.0 > Fx::from_ratio(262, 100).0 {
        return None;
    }
    // Расстояние от вершины `mid` до точек касания: `t_dist = R * tan(|turn| / 2)`.
    let half_turn = Fx(abs_turn.0 >> 1);
    let sin_ht = sin_rad(half_turn);
    let cos_ht = cos_rad(half_turn);
    if cos_ht.0 <= 0 || sin_ht.0 <= 0 {
        return None;
    }
    let tan_ht = sin_ht.div(cos_ht);
    // Максимально допустимое расстояние касания (до 45% короткого плеча), но радиус >= min_radius.
    let max_t = l1.min(l2).mul(Fx::from_ratio(9, 20));
    let min_t = min_radius.mul(tan_ht);
    if min_t.0 > max_t.0 {
        return None; // Кривизна слишком крутая для `min_radius`!
    }
    // Берём максимально плавный радиус в пределах плеч (до 2 * min_radius), чтобы поворот выглядел естественно.
    let t_dist = max_t.min(min_t.mul(Fx::from_int(2)));
    let radius = t_dist.div(tan_ht);

    let frac1 = t_dist.div(l1);
    let frac2 = t_dist.div(l2);
    let y_p1 = lerp_fx(mid[1], start[1], frac1);
    let y_p2 = lerp_fx(mid[1], end[1], frac2);
    let p1 = [
        mid[0].sub(u1x.mul(t_dist)),
        y_p1,
        mid[2].sub(u1z.mul(t_dist)),
    ];
    let p2 = [
        mid[0].add(u2x.mul(t_dist)),
        y_p2,
        mid[2].add(u2z.mul(t_dist)),
    ];

    // Центр дуги: перпендикуляр к u1 в сторону поворота (sign = +1 если turn > 0 -> (-u1z, u1x), иначе (u1z, -u1x)).
    let (nx, nz) = if turn.0 > 0 {
        (u1z.neg(), u1x)
    } else {
        (u1z, u1x.neg())
    };
    let center = [p1[0].add(nx.mul(radius)), p1[2].add(nz.mul(radius))];
    let start_rad = atan2_rad(p1[2].sub(center[1]).0, p1[0].sub(center[0]).0);
    let end_rad = atan2_rad(p2[2].sub(center[1]).0, p2[0].sub(center[0]).0);
    let sweep_rad = wrap_rad_diff(end_rad.sub(start_rad));

    let mut out = Vec::with_capacity(3);
    let seg1 = TrackCurve::Line {
        start,
        end: p1,
        smooth_grade,
    };
    if approx_curve_len(&seg1).0 > Fx::ONE.0 {
        out.push(seg1);
    }
    out.push(TrackCurve::Arc {
        center,
        radius,
        start_rad,
        sweep_rad,
        start_y: y_p1,
        end_y: y_p2,
        smooth_grade,
    });
    let seg3 = TrackCurve::Line {
        start: p2,
        end,
        smooth_grade,
    };
    if approx_curve_len(&seg3).0 > Fx::ONE.0 {
        out.push(seg3);
    }
    Some(out)
}

/// Курс в бинарных единицах (`0..FULL`) из 3D-касательной (учитывает `car_facing: ±1`).
#[inline]
pub fn heading_from_tangent(tangent: [Fx; 3], facing: i8) -> i32 {
    let (tx, tz) = if facing < 0 {
        (tangent[0].neg().0, tangent[2].neg().0)
    } else {
        (tangent[0].0, tangent[2].0)
    };
    rad_to_bin(atan2_rad(tz, tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: Fx) -> f64 {
        v.to_f64_lossy()
    }

    #[test]
    fn sin_cos_rad_matches_f64_across_full_circle() {
        let mut worst = 0.0f64;
        for deg in -720..=720 {
            let rad_f = (deg as f64).to_radians();
            let rad_fx = Fx((rad_f * (1i64 << 32) as f64) as i64);
            let s_err = (f(sin_rad(rad_fx)) - rad_f.sin()).abs();
            let c_err = (f(cos_rad(rad_fx)) - rad_f.cos()).abs();
            worst = worst.max(s_err).max(c_err);
        }
        assert!(worst < 1e-8, "sin_rad/cos_rad worst error = {worst}");
    }

    #[test]
    fn arc_chords_preserve_radius_and_submillimeter_accuracy() {
        // Дуга радиусом 100 м (1000 вокселей) на 90 градусов с подъёмом 2 м (20 вокселей).
        let r = Fx::from_int(1000);
        let curve = TrackCurve::Arc {
            center: [Fx::ZERO, Fx::ZERO],
            radius: r,
            start_rad: Fx::ZERO,
            sweep_rad: crate::angle::HALF_PI_FX,
            start_y: Fx::from_int(256),
            end_y: Fx::from_int(276),
            smooth_grade: true,
        };
        let step = Fx::from_int(8);
        let (total, chords) = bake_chords(&curve, step);
        // Ожидаемая 3D длина чуть больше 1000 * π/2 ≈ 1570.8
        let total_f = f(total);
        assert!(total_f > 1570.7 && total_f < 1571.5, "total={total_f}");

        // Выборка на произвольной отметке s без sqrt даёт точность радиуса < 0.02 вокселя (< 2 мм!)
        for k in 0..=100 {
            let s = total.mul(Fx::from_ratio(k, 100));
            let samp = sample_chord(&chords, total, step, s, Fx::ZERO);
            let radial = (f(samp.pos[0]).hypot(f(samp.pos[2])) - 1000.0).abs();
            assert!(radial < 0.05, "radial drift at k={k}: {radial} voxels");
            // Ортонормированность базиса
            let t_dot_r = f(dot3(samp.tangent, samp.right)).abs();
            let t_dot_u = f(dot3(samp.tangent, samp.up)).abs();
            assert!(t_dot_r < 1e-4 && t_dot_u < 1e-4);
        }
    }

    #[test]
    fn multi_lane_offsets_and_min_radius_scale_monotonically() {
        let lw = Fx::from_int(40); // 4.0 m per lane
        let r1 = min_turn_radius(Fx::from_int(180), lw, 1, Fx::from_int(120), Fx::from_int(20));
        let r3 = min_turn_radius(Fx::from_int(180), lw, 3, Fx::from_int(120), Fx::from_int(20));
        let r6 = min_turn_radius(Fx::from_int(180), lw, 6, Fx::from_int(120), Fx::from_int(20));
        assert!(r1 < r3 && r3 < r6, "r1={r1:?} r3={r3:?} r6={r6:?}");

        // 1-полосный поезд на 3-полосном пути: полосы 0, 1, 2 дают -40, 0, +40 вокселей.
        assert_eq!(lane_center_offset(3, 1, 0, lw), Fx::from_int(-40));
        assert_eq!(lane_center_offset(3, 1, 1, lw), Fx::ZERO);
        assert_eq!(lane_center_offset(3, 1, 2, lw), Fx::from_int(40));
        // 2-полосный поезд на 3-полосном пути: смещения 0 и 1 дают -20 и +20.
        assert_eq!(lane_center_offset(3, 2, 0, lw), Fx::from_int(-20));
        assert_eq!(lane_center_offset(3, 2, 1, lw), Fx::from_int(20));
    }

    #[test]
    fn fillet_path_builds_smooth_turn_and_rejects_too_tight() {
        let start = [Fx::from_int(1000), Fx::from_int(256), Fx::from_int(1000)];
        let mid = [Fx::from_int(2000), Fx::from_int(256), Fx::from_int(1000)];
        let end = [Fx::from_int(2000), Fx::from_int(266), Fx::from_int(2000)];
        let curves = build_fillet_path(start, Some(mid), end, Fx::from_int(180), true)
            .expect("90-deg turn on 100m legs fits R=18m");
        assert_eq!(curves.len(), 3);
        let (len, chords) = bake_chain(&curves, Fx::from_int(8));
        assert!(f(len) > 1700.0 && chords.len() > 200);

        // Слишком короткое плечо для R=500 -> отказ
        let tight = build_fillet_path(
            [Fx::ZERO, Fx::ZERO, Fx::ZERO],
            Some([Fx::from_int(100), Fx::ZERO, Fx::ZERO]),
            [Fx::from_int(100), Fx::ZERO, Fx::from_int(100)],
            Fx::from_int(500),
            false,
        );
        assert!(tight.is_none());
    }

    #[test]
    fn reverse_facing_flips_heading_by_half_turn() {
        let t = [Fx::ONE, Fx::ZERO, Fx::ZERO];
        let fwd = heading_from_tangent(t, 1);
        let rev = heading_from_tangent(t, -1);
        assert_eq!(crate::angle::diff(rev, fwd).abs(), crate::angle::HALF);
    }

    #[test]
    fn level_straights_hit_exact_support_cells_in_both_directions() {
        let step = Fx::from_int(8);
        for axis in [0, 2] {
            for sign in [-1, 1] {
                for length in [31, 320, 325] {
                    let at = |s: Fx| {
                        let mut p = [Fx::from_int(100), Fx::from_int(16), Fx::from_int(200)];
                        p[axis] = p[axis].add(Fx::from_int(sign).mul(s));
                        p
                    };
                    let line = |lo, hi| TrackCurve::Line {
                        start: at(Fx::from_int(lo)),
                        end: at(Fx::from_int(hi)),
                        smooth_grade: true,
                    };
                    for (len, chords) in [
                        bake_chords(&line(0, length), step),
                        bake_chain(&[line(0, 13), line(13, length)], step),
                    ] {
                        assert_eq!(len, Fx::from_int(length));
                        for i in 0..=length {
                            for sub in [Fx::ZERO, Fx::from_ratio(1, 3)] {
                                let s = Fx::from_int(i).add(sub);
                                let pos = sample_chord(&chords, len, step, s, Fx::ZERO).pos;
                                assert_eq!(pos, at(s.min(len)), "axis={axis} sign={sign} s={s:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sample_chord_is_smooth_near_end_of_non_multiple_of_step_edge() {
        let seg = TrackCurve::Line {
            start: [Fx::ZERO, Fx::from_int(16), Fx::ZERO],
            end: [Fx::from_int(103), Fx::from_int(16), Fx::ZERO],
            smooth_grade: false,
        };
        let (len, chords) = bake_chain(&[seg], Fx::from_int(8));
        assert_eq!(len, Fx::from_int(103));
        let mut prev_x = Fx::ZERO;
        for s_i in 0..=103 {
            let cs = sample_chord(&chords, len, Fx::from_int(8), Fx::from_int(s_i), Fx::ZERO);
            let step = cs.pos[0].sub(prev_x).abs();
            assert!(
                step <= Fx::from_ratio(11, 10),
                "discontinuity at s={s_i}: prev_x={prev_x:?}, x={:?}",
                cs.pos[0]
            );
            prev_x = cs.pos[0];
        }
        assert_eq!(prev_x, Fx::from_int(103));
    }
}
