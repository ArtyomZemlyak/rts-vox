//! Pure-integer deterministic tactical battle AI (`TargetHead: 24 -> 20 -> 4`, `INT8 SCReLU`).
//!
//! Combines real 3D voxel terrain LOS / ballistic-arc ray checks, intra-tick squad focus-fire
//! coordination, damaged-target finishing, standoff kiting, perpendicular terrain flanking, and
//! shield-dome / allied cover retreat — with zero floating-point arithmetic, zero hash maps,
//! and bit-exact parity with the verified `WGSL dot4I8Packed` GPU batch engine (`gpu::ml_batch`).

use crate::blast::{
    ai::{self, AiOrder, Decision, Observation, Policy, UnitObservation},
    BlastRange, RangeUnit,
};
use modding::battle_ai::{Radii, Tuning as RulesTuning};
use modding::battle_ai_ml::{Tuning, TGT_IN};
use modding::range::RangeUnitKind;
use voxel::World;

#[cfg(test)]
#[path = "battle_ai_ml_tests.rs"]
mod battle_ai_ml_tests;

/// Pure-integer voxel terrain LOS & ballistic arc assessment between two world positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainLos {
    /// True if direct muzzle-to-target 3D line clears all solid terrain voxels.
    pub los_clear: bool,
    /// Worst solid terrain height excess above the direct line (`0..=32` voxels).
    pub block_excess: i32,
    /// True if a parabolic artillery/mortar arc clears solid terrain.
    pub arc_clear: bool,
}

#[derive(Clone, Copy)]
struct UnitTacticalMeta {
    ground_y: i32,
    dmg: i8,
    legs_lost: i8,
}

/// Fast pure-integer ground top lookup in `[y_hint - 24 ..= y_hint + 48]`.
#[inline]
pub fn ground_top_near(w: &World, wx: i32, wz: i32, y_hint: i32) -> i32 {
    if wx < 0 || wz < 0 || wx >= w.nx as i32 || wz >= w.nz as i32 {
        return w.ny as i32;
    }
    let ux = wx as u32;
    let uz = wz as u32;
    let hi = (y_hint + 48).min(w.ny as i32 - 1);
    let lo = (y_hint - 24).max(0);
    let mut y = hi;
    while y >= lo {
        if w.solid(ux, y as u32, uz) {
            return y + 1;
        }
        y -= 1;
    }
    lo
}

/// Pure-integer 3D voxel terrain LOS + ballistic arc clearance check (distance-scaled
/// `10..=32` interior ray samples at hull/muzzle heights, zero floats, deterministic on every CPU/OS).
pub fn terrain_los_features(
    w: &World,
    from_xz: [i32; 2],
    from_y: i32,
    to_xz: [i32; 2],
    to_y: i32,
) -> TerrainLos {
    let x0 = i64::from(from_xz[0]);
    let z0 = i64::from(from_xz[1]);
    let x1 = i64::from(to_xz[0]);
    let z1 = i64::from(to_xz[1]);
    let y0 = i64::from(from_y + 12);
    let y1 = i64::from(to_y + 10);

    let dx = x1 - x0;
    let dz = z1 - z0;
    let dist_l1 = dx.abs() + dz.abs();
    if dist_l1 <= 32 {
        return TerrainLos {
            los_clear: true,
            block_excess: 0,
            arc_clear: true,
        };
    }

    let steps = (dist_l1 / 32).clamp(10, 32) as i32;
    let sf = i64::from(steps);
    let arc_peak = (dist_l1 / 8).clamp(32, 92);
    let mut los_clear = true;
    let mut block_excess = 0i32;
    let mut arc_clear = true;

    for k in 1..steps {
        let kf = i64::from(k);
        let sx = (x0 + (dx * kf) / sf) as i32;
        let sz = (z0 + (dz * kf) / sf) as i32;
        let line_y = (y0 + ((y1 - y0) * kf) / sf) as i32;
        let arc_bonus = (arc_peak * 4 * kf * (sf - kf)) / (sf * sf);
        let arc_y = line_y + arc_bonus as i32;

        if sx < 0 || sz < 0 || sx >= w.nx as i32 || sz >= w.nz as i32 {
            los_clear = false;
            block_excess = 32;
            arc_clear = false;
            continue;
        }
        let ux = sx as u32;
        let uz = sz as u32;
        let ly = line_y.clamp(0, w.ny as i32 - 1);
        if w.solid(ux, ly as u32, uz) {
            los_clear = false;
            let mut excess = 1i32;
            while excess < 32 {
                let cy = ly + excess;
                if cy >= w.ny as i32 || !w.solid(ux, cy as u32, uz) {
                    break;
                }
                excess += 1;
            }
            block_excess = block_excess.max(excess);
        }
        let ay = arc_y.clamp(0, w.ny as i32 - 1);
        if w.solid(ux, ay as u32, uz) {
            arc_clear = false;
        }
    }

    TerrainLos {
        los_clear,
        block_excess,
        arc_clear,
    }
}

/// Fast integer Euclidean distance approximation (`L2` via `i128::isqrt`).
#[inline]
pub fn dist_euclid(a: [i32; 2], b: [i32; 2]) -> i64 {
    let dx = i128::from(a[0]) - i128::from(b[0]);
    let dz = i128::from(a[1]) - i128::from(b[1]);
    (dx * dx + dz * dz).isqrt() as i64
}

/// Pure-integer voxel armor damage ratio in `[0..=127]` (`0` = pristine, `127` = heavily ablated).
#[inline]
pub fn unit_solid_voxels(unit: &RangeUnit) -> usize {
    unit.body
        .vol
        .cols
        .iter()
        .map(|w| w.count_ones() as usize)
        .sum()
}

#[inline]
fn unit_damage_i8(unit: &RangeUnit) -> i8 {
    let orig = unit_solid_voxels(unit).saturating_add(unit.removed.len());
    if orig == 0 {
        return 0;
    }
    // Scale 50% voxel ablation -> 127 so early hull damage is strongly visible to tactical AI.
    let pct = (unit.removed.len() as i64 * 254) / (orig as i64);
    pct.clamp(0, 127) as i8
}

/// Pure-integer leg cripple ratio in `[0..=127]` (`0` = intact or non-walker, `127` = all legs lost).
#[inline]
fn unit_legs_lost_i8(unit: &RangeUnit) -> i8 {
    let total = unit.motion.rigs().len();
    if total == 0 {
        return 0;
    }
    let lost = unit.motion.legs_lost.iter().filter(|&&b| b).count();
    ((lost as i64 * 127) / total as i64).clamp(0, 127) as i8
}

#[inline]
fn unit_meta_of(unit: &RangeUnit) -> UnitTacticalMeta {
    UnitTacticalMeta {
        ground_y: unit.motion.ground_pos()[1].to_int_trunc(),
        dmg: unit_damage_i8(unit),
        legs_lost: unit_legs_lost_i8(unit),
    }
}

/// Is a point protected inside any currently standing shield dome?
#[inline]
fn inside_any_standing_shield(range: &BlastRange, pos_xz: [i32; 2]) -> bool {
    range.shields.iter().any(|s| {
        if !s.standing() {
            return false;
        }
        let dx = i64::from(pos_xz[0] - s.at[0]);
        let dz = i64::from(pos_xz[1] - s.at[2]);
        let r = i64::from((s.radius - 18).max(8));
        dx * dx + dz * dz <= r * r
    })
}

/// Nearest standing shield dome center `(xz, dist)` within `max_dist` of `pos_xz`.
fn nearest_cover_shield(
    range: &BlastRange,
    pos_xz: [i32; 2],
    max_dist: i64,
) -> Option<([i32; 2], i64)> {
    let mut best: Option<([i32; 2], i64)> = None;
    for s in &range.shields {
        if !s.standing() {
            continue;
        }
        let center = [s.at[0], s.at[2]];
        let d = dist_euclid(pos_xz, center);
        if d <= max_dist && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((center, d));
        }
    }
    best
}

/// Nearest walkable, non-advancing standing shield dome waypoint for tactical cover retreat.
/// Offsets away from the exact occupied shield center (keeping strictly inside the dome's
/// protection radius `s.radius - 18`), rejects domes on cliffs (`|sy - actor_y| > 24`), and
/// rejects waypoints that move the actor closer to the primary armed threat.
fn nearest_safe_cover_shield(
    range: &BlastRange,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    threat: Option<([i32; 2], i64)>,
    max_dist: i64,
) -> Option<[i32; 2]> {
    let mut best: Option<([i32; 2], i64)> = None;
    for s in &range.shields {
        if !s.standing() {
            continue;
        }
        let cx = i64::from(s.at[0]);
        let cz = i64::from(s.at[2]);
        let dx = i64::from(actor_pos[0]) - cx;
        let dz = i64::from(actor_pos[1]) - cz;
        let len = (dx * dx + dz * dz).isqrt().max(1);
        // Stand inside the dome protection zone (`radius - 18`) while staying clear of any unit
        // or generator occupying the exact dome center.
        let offset = i64::from(s.radius - 28).clamp(0, 56);
        let wp = clamp_waypoint(size, [cx + (dx * offset) / len, cz + (dz * offset) / len]);
        let d = dist_euclid(actor_pos, wp);
        if d <= 24 || d > max_dist {
            continue;
        }
        let sy = ground_top_near(&range.world, wp[0], wp[1], actor_y);
        if (sy - actor_y).abs() > 24 {
            continue;
        }
        if let Some((threat_pos, threat_dist)) = threat {
            if dist_euclid(wp, threat_pos) < threat_dist {
                continue;
            }
        }
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((wp, d));
        }
    }
    best.map(|(wp, _)| wp)
}

#[inline]
fn is_high_value_kind(kind: RangeUnitKind) -> i8 {
    match kind {
        RangeUnitKind::Commander
        | RangeUnitKind::Base
        | RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::Spider
        | RangeUnitKind::NuclearSilo => 127,
        RangeUnitKind::Crawler
        | RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::GrebenStorage => -64,
        _ => 0,
    }
}

#[inline]
fn is_long_range_kind(kind: RangeUnitKind) -> i8 {
    if kind.artillery()
        || matches!(
            kind,
            RangeUnitKind::Spider
                | RangeUnitKind::ArtilleryTurretT2
                | RangeUnitKind::ArtilleryTurretT3
        )
    {
        127
    } else if matches!(
        kind,
        RangeUnitKind::Tank
            | RangeUnitKind::Strider
            | RangeUnitKind::Commander
            | RangeUnitKind::LightningTank
            | RangeUnitKind::EidolonTank
    ) {
        0
    } else {
        -64
    }
}

/// Extract the exact `24`-element `i8` feature vector for `TargetHead` (`24 -> 20 -> 4`).
/// Pure integer, deterministic, directly usable on both CPU and GPU (`gpu::ml_batch`).
#[allow(clippy::too_many_arguments)]
pub fn build_target_features(
    range: &BlastRange,
    actor_obs: &UnitObservation,
    target_obs: &UnitObservation,
    los: TerrainLos,
    allies_focusing: usize,
    local_allies: usize,
    local_enemies: usize,
    own_base: Option<[i32; 2]>,
    defend_radius: i32,
) -> [i8; TGT_IN] {
    let actor_meta = unit_meta_of(&range.units[actor_obs.id]);
    let target_meta = unit_meta_of(&range.units[target_obs.id]);
    build_target_features_cached(
        range,
        actor_obs,
        actor_meta,
        target_obs,
        target_meta,
        los,
        allies_focusing,
        local_allies,
        local_enemies,
        own_base,
        defend_radius,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn build_target_features_cached(
    range: &BlastRange,
    actor_obs: &UnitObservation,
    actor_meta: UnitTacticalMeta,
    target_obs: &UnitObservation,
    target_meta: UnitTacticalMeta,
    los: TerrainLos,
    allies_focusing: usize,
    local_allies: usize,
    local_enemies: usize,
    own_base: Option<[i32; 2]>,
    defend_radius: i32,
) -> [i8; TGT_IN] {
    let dist = dist_euclid(actor_obs.position, target_obs.position);
    let actor_range = i64::from(actor_obs.attack_ranges[target_obs.kind.index()].max(1));
    let target_range = i64::from(target_obs.attack_ranges[actor_obs.kind.index()].max(0));

    let dist_ratio = ((dist * 64) / actor_range).clamp(0, 127) as i8;
    let in_reach = if actor_obs.in_weapon_reach(target_obs) {
        127
    } else {
        -127
    };
    let is_current = if actor_obs.ordered_target == Some(target_obs.id) {
        127
    } else {
        0
    };

    let los_clear = if los.los_clear { 127 } else { -127 };
    let los_block_height = ((i64::from(los.block_excess) * 127) / 32).clamp(0, 127) as i8;
    let arc_clear = if los.arc_clear { 127 } else { -127 };

    let focus_feat = ((allies_focusing.min(4) as i64 * 127) / 4) as i8;
    let ally_feat = ((local_allies.min(8) as i64 * 127) / 8) as i8;
    let enemy_feat = ((local_enemies.min(8) as i64 * 127) / 8) as i8;
    let force_diff = (local_allies as i64 - local_enemies as i64) * 32;
    let force_ratio = force_diff.clamp(-127, 127) as i8;

    let target_dmg = target_meta.dmg;
    let target_legs = target_meta.legs_lost;
    let target_armed = if target_obs.armed { 127 } else { -127 };
    let target_mobile = if target_obs.mobile { 127 } else { -127 };
    let target_hv = is_high_value_kind(target_obs.kind);
    let target_can_hit = if target_obs.armed && target_obs.in_weapon_reach(actor_obs) {
        127
    } else {
        -127
    };

    let actor_dmg = actor_meta.dmg;
    let actor_health = (127 - i32::from(actor_dmg)).clamp(0, 127) as i8;
    let actor_leg_health = (127 - i32::from(actor_meta.legs_lost)).clamp(0, 127) as i8;
    let actor_long_range = is_long_range_kind(actor_obs.kind);
    let range_adv = (((actor_range - target_range) * 127) / 600).clamp(-127, 127) as i8;

    let actor_in_shield = if inside_any_standing_shield(range, actor_obs.position) {
        127
    } else {
        -127
    };
    let shield_nearby = match nearest_cover_shield(range, actor_obs.position, 1200) {
        Some((_, d)) => (((1200 - d) * 127) / 1200).clamp(0, 127) as i8,
        None => 0,
    };
    let target_in_shield = if inside_any_standing_shield(range, target_obs.position) {
        127
    } else {
        -127
    };
    let base_urgency = if let Some(base) = own_base {
        let db = i64::from(target_obs.position[0] - base[0]).abs()
            + i64::from(target_obs.position[1] - base[1]).abs();
        if db <= i64::from(defend_radius) {
            127
        } else {
            0
        }
    } else {
        0
    };

    [
        dist_ratio,
        in_reach,
        is_current,
        los_clear,
        los_block_height,
        arc_clear,
        focus_feat,
        ally_feat,
        enemy_feat,
        force_ratio,
        target_dmg,
        target_legs,
        target_armed,
        target_mobile,
        target_hv,
        target_can_hit,
        actor_health,
        actor_leg_health,
        actor_long_range,
        range_adv,
        actor_in_shield,
        shield_nearby,
        target_in_shield,
        base_urgency,
    ]
}

/// Clamp a tactical waypoint strictly inside navigable map bounds.
#[inline]
fn clamp_waypoint(size: [u32; 3], p: [i64; 2]) -> [i32; 2] {
    let margin = 48i64;
    let max_x = (i64::from(size[0]) - margin).max(margin);
    let max_z = (i64::from(size[2]) - margin).max(margin);
    [
        p[0].clamp(margin, max_x) as i32,
        p[1].clamp(margin, max_z) as i32,
    ]
}

/// Choose a deterministic perpendicular flank waypoint around blocking terrain by probing
/// left vs right offset points for cleaner voxel LOS to the target.
fn pick_flank_waypoint(
    w: &World,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    target_pos: [i32; 2],
    target_y: i32,
    step: i32,
) -> Option<[i32; 2]> {
    let dx = i64::from(target_pos[0] - actor_pos[0]);
    let dz = i64::from(target_pos[1] - actor_pos[1]);
    let len = (dx * dx + dz * dz).isqrt().max(1);
    let s = i64::from(step);
    // Left = (-dz, dx), Right = (dz, -dx), slight forward bias (step/4) to round ridges.
    let left = clamp_waypoint(
        size,
        [
            i64::from(actor_pos[0]) + (-dz * s + dx * (s / 4)) / len,
            i64::from(actor_pos[1]) + (dx * s + dz * (s / 4)) / len,
        ],
    );
    let right = clamp_waypoint(
        size,
        [
            i64::from(actor_pos[0]) + (dz * s + dx * (s / 4)) / len,
            i64::from(actor_pos[1]) + (-dx * s + dz * (s / 4)) / len,
        ],
    );

    let ly = ground_top_near(w, left[0], left[1], actor_y);
    let ry = ground_top_near(w, right[0], right[1], actor_y);
    let left_ok = (ly - actor_y).abs() <= 24;
    let right_ok = (ry - actor_y).abs() <= 24;
    if !left_ok && !right_ok {
        return None;
    }
    let cur_los = terrain_los_features(w, actor_pos, actor_y, target_pos, target_y);
    let los_l = terrain_los_features(w, left, ly, target_pos, target_y);
    let los_r = terrain_los_features(w, right, ry, target_pos, target_y);

    let improves = |ok: bool, los: TerrainLos| -> bool {
        ok && (los.los_clear || los.block_excess + 4 < cur_los.block_excess)
    };
    let l_imp = improves(left_ok, los_l);
    let r_imp = improves(right_ok, los_r);
    if !l_imp && !r_imp {
        return None;
    }

    let score_side = |ok: bool, los: TerrainLos| -> i32 {
        if !ok {
            return -1000;
        }
        (if los.los_clear { 200 } else { 0 }) - los.block_excess * 4
    };
    let sl = score_side(l_imp, los_l);
    let sr = score_side(r_imp, los_r);
    if sl >= sr {
        Some(left)
    } else {
        Some(right)
    }
}

/// Compute a safe standoff kiting waypoint stepping `step` world units away from `threat_pos`.
fn pick_kite_waypoint(
    w: &World,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    threat_pos: [i32; 2],
    step: i32,
) -> Option<[i32; 2]> {
    let dx = i64::from(actor_pos[0] - threat_pos[0]);
    let dz = i64::from(actor_pos[1] - threat_pos[1]);
    let len = (dx * dx + dz * dz).isqrt().max(1);
    let s = i64::from(step);
    let cand = clamp_waypoint(
        size,
        [
            i64::from(actor_pos[0]) + (dx * s) / len,
            i64::from(actor_pos[1]) + (dz * s) / len,
        ],
    );
    if dist_euclid(actor_pos, cand) < 24 {
        return None;
    }
    let cy = ground_top_near(w, cand[0], cand[1], actor_y);
    if (cy - actor_y).abs() > 28 {
        return None;
    }
    Some(cand)
}

/// Compute deterministic tactical decisions for `controlled_allied` using `TargetHead` (`INT8 SCReLU`).
/// Falls back cleanly to `ai::Rules` when `ml.mode == Rules` or `!ml.enabled`.
pub fn decide_tactical_ml(
    range: &BlastRange,
    rules_tuning: &RulesTuning,
    radii: &Radii,
    observation: &Observation,
    controlled_allied: bool,
    ml: &Tuning,
) -> Vec<Decision> {
    let rules = ai::Rules {
        tuning: rules_tuning,
        radii,
        controlled_allied,
    };
    if !ml.is_active() {
        return rules.decide(observation);
    }

    let allies: Vec<&UnitObservation> = observation
        .units
        .iter()
        .filter(|u| u.allied == controlled_allied && u.alive && u.armed)
        .collect();
    let targets: Vec<&UnitObservation> = observation
        .units
        .iter()
        .filter(|u| u.allied != controlled_allied && u.alive)
        .collect();
    if allies.is_empty() || targets.is_empty() {
        return Vec::new();
    }

    // Precompute per-unit voxel damage, leg loss, and ground floor height once per AI tick
    // (`O(U)` instead of `O(allies * targets * cols.len())`).
    let unit_meta: Vec<UnitTacticalMeta> = range.units.iter().map(unit_meta_of).collect();

    let own_base = observation
        .units
        .iter()
        .find(|u| u.allied == controlled_allied && u.alive && u.kind == RangeUnitKind::Base)
        .or_else(|| {
            observation.units.iter().find(|u| {
                u.allied == controlled_allied && u.alive && u.kind == RangeUnitKind::Commander
            })
        })
        .map(|u| u.position);

    let field_strength =
        |units: &[&UnitObservation]| units.iter().filter(|u| u.mobile && u.armed).count();
    let field_roster = |side: bool| {
        observation
            .units
            .iter()
            .filter(|u| {
                u.allied == side
                    && matches!(
                        u.kind,
                        RangeUnitKind::Tank
                            | RangeUnitKind::LightningTank
                            | RangeUnitKind::EidolonTank
                            | RangeUnitKind::Artillery
                            | RangeUnitKind::ArtilleryT2
                            | RangeUnitKind::Strider
                            | RangeUnitKind::Spider
                    )
            })
            .count()
    };
    let allied_field = field_strength(&allies);
    let enemy_field = field_strength(&targets);
    let army_outnumbered = allied_field < enemy_field
        || (allied_field == enemy_field
            && field_roster(controlled_allied) < field_roster(!controlled_allied));

    // Preserve `ai::Rules` rear-guard invariant across both `Hybrid` and `Ml`:
    // keeps builders/unarmed units, commanders, and artillery out of the guard slot.
    let guard = own_base
        .filter(|base| {
            army_outnumbered
                || targets.iter().any(|enemy| {
                    if !enemy.armed || enemy.kind == RangeUnitKind::Base {
                        return false;
                    }
                    let distance = (i64::from(enemy.position[0]) - i64::from(base[0])).abs()
                        + (i64::from(enemy.position[1]) - i64::from(base[1])).abs();
                    distance <= i64::from(radii.defend)
                        || (distance <= i64::from(radii.defend_keep)
                            && allies.iter().any(|ally| {
                                ally.mobile
                                    && !ally.kind.artillery()
                                    && ally.kind != RangeUnitKind::Commander
                                    && ally.ordered_target == Some(enemy.id)
                                    && (i64::from(ally.position[0]) - i64::from(base[0])).abs()
                                        + (i64::from(ally.position[1]) - i64::from(base[1])).abs()
                                        <= i64::from(radii.guard_pick)
                            }))
                })
        })
        .and_then(|base| {
            allies
                .iter()
                .filter(|u| {
                    u.mobile
                        && u.armed
                        && u.kind != RangeUnitKind::Commander
                        && !u.kind.artillery()
                        && (i64::from(u.position[0] - base[0]).abs()
                            + i64::from(u.position[1] - base[1]).abs())
                            <= i64::from(radii.guard_pick)
                })
                .min_by_key(|u| {
                    (
                        i64::from(u.position[0] - base[0]).abs()
                            + i64::from(u.position[1] - base[1]).abs(),
                        u.id,
                    )
                })
                .map(|u| u.id)
        });

    let guard_post = own_base.map(|base| {
        let delta = [
            i64::from(observation.size[0] / 2) - i64::from(base[0]),
            i64::from(observation.size[2] / 2) - i64::from(base[1]),
        ];
        let length = delta[0].abs().max(delta[1].abs()).max(1);
        [
            (i64::from(base[0]) + delta[0] * i64::from(radii.guard_post) / length) as i32,
            (i64::from(base[1]) + delta[1] * i64::from(radii.guard_post) / length) as i32,
        ]
    });

    // Dynamic intra-tick local focus tracker: starts with existing orders and updates as earlier
    // allies in deterministic slot order commit during this tick; gated per actor by `radii.support`
    // (`L1 <= radii.support`, matching `ai::Rules::support`).
    let focus_len = range.units.len().max(
        observation
            .units
            .iter()
            .map(|u| u.id + 1)
            .max()
            .unwrap_or(0),
    );
    let mut ally_targets: Vec<Option<usize>> = allies.iter().map(|a| a.ordered_target).collect();
    let mut focus_counts = vec![0usize; focus_len];

    let mut decisions = Vec::with_capacity(allies.len());
    for (actor_idx, actor) in allies.iter().enumerate() {
        let prev_t = actor.ordered_target;
        focus_counts.fill(0);
        if rules_tuning.focus_fire {
            for (j, other) in allies.iter().enumerate() {
                if j == actor_idx {
                    continue;
                }
                let l1 = (i64::from(other.position[0] - actor.position[0])).abs()
                    + (i64::from(other.position[1] - actor.position[1])).abs();
                if l1 <= i64::from(radii.support) {
                    if let Some(tid) = ally_targets[j] {
                        if tid < focus_counts.len() {
                            focus_counts[tid] += 1;
                        }
                    }
                }
            }
        }

        let actor_meta = unit_meta[actor.id];
        let actor_y = actor_meta.ground_y;
        let local_allies = allies
            .iter()
            .filter(|o| dist_euclid(actor.position, o.position) <= 900)
            .count();
        let local_enemies = targets
            .iter()
            .filter(|e| e.armed && dist_euclid(actor.position, e.position) <= 900)
            .count();

        let target_los: Vec<TerrainLos> = targets
            .iter()
            .map(|t| {
                terrain_los_features(
                    &range.world,
                    actor.position,
                    actor_y,
                    t.position,
                    unit_meta[t.id].ground_y,
                )
            })
            .collect();
        let any_clear_in_reach = targets.iter().zip(&target_los).any(|(t, los)| {
            t.armed
                && actor.in_weapon_reach(t)
                && if actor.kind.artillery() {
                    los.los_clear || los.arc_clear
                } else {
                    los.los_clear
                }
        });

        // Emplacements cannot reposition: only evaluate targets inside weapon reach,
        // preserving `ai::Rules` `switch_margin` target-retention hysteresis.
        if !actor.can_reposition {
            let mut best: Option<(usize, i64)> = None;
            let mut prev_eval: Option<(usize, i64)> = None;
            for (t_idx, target) in targets.iter().enumerate() {
                if !actor.in_weapon_reach(target) {
                    continue;
                }
                let target_meta = unit_meta[target.id];
                let los = target_los[t_idx];
                let focus_n = if rules_tuning.focus_fire {
                    focus_counts[target.id]
                } else {
                    0
                };
                let feat = build_target_features_cached(
                    range,
                    actor,
                    actor_meta,
                    target,
                    target_meta,
                    los,
                    focus_n,
                    local_allies,
                    local_enemies,
                    own_base,
                    radii.defend,
                );
                let out = ml.eval_target(&feat);
                let score = pair_cost(
                    rules_tuning,
                    ml,
                    actor,
                    target,
                    target_meta,
                    los,
                    focus_n,
                    out[0],
                    feat[22] > 0 && feat[20] <= 0,
                    any_clear_in_reach,
                );
                if prev_t == Some(target.id) {
                    prev_eval = Some((target.id, score));
                }
                if best.is_none_or(|(bid, bs)| (score, target.id) < (bs, bid)) {
                    best = Some((target.id, score));
                }
            }
            let order = match best {
                Some((best_id, best_score)) => {
                    let chosen_id = match prev_eval {
                        Some((old_id, old_score))
                            if old_score <= best_score + i64::from(rules_tuning.switch_margin) =>
                        {
                            old_id
                        }
                        _ => best_id,
                    };
                    AiOrder::Attack(chosen_id)
                }
                None => AiOrder::Auto,
            };
            ally_targets[actor_idx] = match order {
                AiOrder::Attack(tid) => Some(tid),
                _ => None,
            };
            decisions.push(Decision {
                actor: actor.id,
                order,
            });
            continue;
        }

        // Rear-guard slot: strictly obeys `defend` / `defend_keep` / `guard_post` invariants
        // in both `Hybrid` and `Ml`, using `TargetHead` + `pair_cost` to prioritize raiders.
        if guard == Some(actor.id) {
            let order = if let Some(base) = own_base {
                let mut best_raider: Option<(usize, i64)> = None;
                let mut prev_raider: Option<(usize, i64)> = None;
                for (t_idx, target) in targets.iter().enumerate() {
                    if !target.armed || target.kind == RangeUnitKind::Base {
                        continue;
                    }
                    let base_dist = (i64::from(target.position[0] - base[0])).abs()
                        + (i64::from(target.position[1] - base[1])).abs();
                    let limit = if prev_t == Some(target.id) {
                        i64::from(radii.defend_keep)
                    } else {
                        i64::from(radii.defend)
                    };
                    if base_dist > limit {
                        continue;
                    }
                    let target_meta = unit_meta[target.id];
                    let los = target_los[t_idx];
                    let focus_n = if rules_tuning.focus_fire {
                        focus_counts[target.id]
                    } else {
                        0
                    };
                    let feat = build_target_features_cached(
                        range,
                        actor,
                        actor_meta,
                        target,
                        target_meta,
                        los,
                        focus_n,
                        local_allies,
                        local_enemies,
                        own_base,
                        radii.defend,
                    );
                    let out = ml.eval_target(&feat);
                    let score = pair_cost(
                        rules_tuning,
                        ml,
                        actor,
                        target,
                        target_meta,
                        los,
                        focus_n,
                        out[0],
                        feat[22] > 0 && feat[20] <= 0,
                        any_clear_in_reach,
                    );
                    if prev_t == Some(target.id) {
                        prev_raider = Some((target.id, score));
                    }
                    if best_raider.is_none_or(|(bid, bs)| (score, target.id) < (bs, bid)) {
                        best_raider = Some((target.id, score));
                    }
                }
                match best_raider {
                    Some((best_id, best_score)) => {
                        let chosen_id = match prev_raider {
                            Some((old_id, old_score))
                                if old_score
                                    <= best_score + i64::from(rules_tuning.switch_margin) =>
                            {
                                old_id
                            }
                            _ => best_id,
                        };
                        AiOrder::Attack(chosen_id)
                    }
                    None => AiOrder::Move(guard_post.unwrap()),
                }
            } else {
                AiOrder::Auto
            };
            ally_targets[actor_idx] = match order {
                AiOrder::Attack(tid) => Some(tid),
                _ => None,
            };
            decisions.push(Decision {
                actor: actor.id,
                order,
            });
            continue;
        }

        // Preserve `ai::Rules` artillery siege and `enemy_field == 0` base/commander focus
        // across BOTH `Hybrid` and `Ml`.
        let siege_target = (actor.armed
            && (actor.kind.artillery() || (actor.mobile && enemy_field == 0)))
            .then(|| {
                targets
                    .iter()
                    .find(|v| v.kind == RangeUnitKind::Base)
                    .or_else(|| targets.iter().find(|v| v.kind == RangeUnitKind::Commander))
            })
            .flatten();
        let siege_threat_radius = siege_target.map(|base| {
            i64::from(
                radii.siege_threat
                    + if prev_t == Some(base.id) {
                        0
                    } else {
                        rules_tuning.switch_margin
                    },
            )
        });
        let has_siege_threat = siege_threat_radius.is_some_and(|radius| {
            targets.iter().any(|v| {
                v.kind != RangeUnitKind::Base
                    && v.armed
                    && (i64::from(actor.position[0] - v.position[0])).abs()
                        + (i64::from(actor.position[1] - v.position[1])).abs()
                        <= radius
            })
        });

        // Mobile combat actor: evaluate candidate enemy targets with `TargetHead`.
        struct CandEval {
            target_id: usize,
            target_pos: [i32; 2],
            target_y: i32,
            cost: i64,
            los: TerrainLos,
            out: [i8; 4],
            feat: [i8; TGT_IN],
            dist: i64,
            actor_range: i64,
        }

        let mut best: Option<CandEval> = None;
        let mut prev_cand: Option<CandEval> = None;
        let mut closest_armed_threat: Option<(&UnitObservation, i64)> = None;
        for (t_idx, target) in targets.iter().enumerate() {
            let dist = dist_euclid(actor.position, target.position);
            if target.armed
                && closest_armed_threat.is_none_or(|(ct, cd)| (dist, target.id) < (cd, ct.id))
            {
                closest_armed_threat = Some((target, dist));
            }
            if let (Some(base), Some(radius)) = (siege_target, siege_threat_radius) {
                if has_siege_threat {
                    let l1 = (i64::from(actor.position[0] - target.position[0])).abs()
                        + (i64::from(actor.position[1] - target.position[1])).abs();
                    if target.kind == RangeUnitKind::Base || !target.armed || l1 > radius {
                        continue;
                    }
                } else if target.id != base.id {
                    continue;
                }
            }
            let target_meta = unit_meta[target.id];
            let target_y = target_meta.ground_y;
            let los = target_los[t_idx];
            let focus_n = if rules_tuning.focus_fire {
                focus_counts[target.id]
            } else {
                0
            };
            let feat = build_target_features_cached(
                range,
                actor,
                actor_meta,
                target,
                target_meta,
                los,
                focus_n,
                local_allies,
                local_enemies,
                own_base,
                radii.defend,
            );
            let out = ml.eval_target(&feat);
            let cost = pair_cost(
                rules_tuning,
                ml,
                actor,
                target,
                target_meta,
                los,
                focus_n,
                out[0],
                feat[22] > 0 && feat[20] <= 0,
                any_clear_in_reach,
            );

            let actor_range = i64::from(actor.attack_ranges[target.kind.index()].max(1));
            let eval = CandEval {
                target_id: target.id,
                target_pos: target.position,
                target_y,
                cost,
                los,
                out,
                feat,
                dist,
                actor_range,
            };
            if prev_t == Some(target.id) {
                prev_cand = Some(CandEval {
                    target_id: eval.target_id,
                    target_pos: eval.target_pos,
                    target_y: eval.target_y,
                    cost: eval.cost,
                    los: eval.los,
                    out: eval.out,
                    feat: eval.feat,
                    dist: eval.dist,
                    actor_range: eval.actor_range,
                });
            }
            if best
                .as_ref()
                .is_none_or(|b| (eval.cost, eval.target_id) < (b.cost, b.target_id))
            {
                best = Some(eval);
            }
        }

        let best = best.expect("nonempty targets");
        // Apply `ai::Rules` `switch_margin` target-retention hysteresis cleanly.
        let best = match prev_cand {
            Some(old) if old.cost <= best.cost + i64::from(rules_tuning.switch_margin) => old,
            _ => best,
        };
        let actor_health = best.feat[16];
        let actor_leg_health = best.feat[17];
        let actor_in_shield = best.feat[20] > 0;
        let actor_damaged = actor_health < 96 || actor_leg_health < 110;
        let cover_damaged = match actor.kind {
            RangeUnitKind::Spider => actor_health < 56 || actor_leg_health < 80,
            RangeUnitKind::Commander => actor_health < 72 || actor_leg_health < 96,
            _ => actor_damaged,
        };
        let outnumbered = best.feat[9] <= -48;
        let allow_undamaged_cover = actor.kind.artillery() || ml.cover_threshold <= 0;
        let can_tactical_reposition =
            !matches!(actor.kind, RangeUnitKind::Spider | RangeUnitKind::Commander);
        // Uncontested base/commander siege (`ai::Rules` parity): never abandon the siege for
        // cover retreat or kiting (only allow terrain LOS flanking around rock blocking the base).
        let uncontested_siege = siege_target.is_some() && !has_siege_threat;

        let stabilize_wp = |wp: [i32; 2]| -> [i32; 2] {
            if actor.ordered_target.is_none() {
                if let Some(cur_dest) = range.units[actor.id].motion.destination {
                    if dist_euclid(cur_dest, wp) <= 84
                        && dist_euclid(actor.position, cur_dest) > 28
                    {
                        return cur_dest;
                    }
                }
            }
            wp
        };

        let mut chosen_order: Option<AiOrder> = None;
        let mut retreating = false;

        // 1. Shield / allied cover retreat for wounded or outnumbered units (`out[3]`).
        if !uncontested_siege
            && i32::from(best.out[3]) >= ml.cover_threshold
            && !actor_in_shield
            && (cover_damaged || (outnumbered && allow_undamaged_cover))
        {
            let threat_info = closest_armed_threat.map(|(t, d)| (t.position, d));
            if let Some(shield_wp) = nearest_safe_cover_shield(
                range,
                observation.size,
                actor.position,
                actor_y,
                threat_info,
                380,
            ) {
                chosen_order = Some(AiOrder::Move(stabilize_wp(shield_wp)));
                retreating = true;
            }
            if chosen_order.is_none() {
                if let Some((threat, my_d)) = closest_armed_threat {
                    // Retreat behind a healthier (or equally healthy when outnumbered) armed ally
                    // located farther from the primary threat, offset clear of the ally's hull.
                    let my_dmg = actor_meta.dmg;
                    if let Some(cover_ally) = allies
                        .iter()
                        .filter(|o| {
                            if o.id == actor.id {
                                return false;
                            }
                            let o_meta = unit_meta[o.id];
                            let o_dmg = o_meta.dmg;
                            let ally_health_ok = if cover_damaged {
                                o_dmg + 12 < my_dmg || (outnumbered && o_dmg <= my_dmg)
                            } else {
                                outnumbered && o_dmg <= my_dmg
                            };
                            if !ally_health_ok {
                                return false;
                            }
                            let o_y = o_meta.ground_y;
                            (o_y - actor_y).abs() <= 24
                                && dist_euclid(actor.position, o.position) <= 520
                                && dist_euclid(o.position, threat.position) > my_d + 40
                        })
                        .min_by_key(|o| (dist_euclid(actor.position, o.position), o.id))
                    {
                        let dx = i64::from(cover_ally.position[0] - threat.position[0]);
                        let dz = i64::from(cover_ally.position[1] - threat.position[1]);
                        let len = (dx * dx + dz * dz).isqrt().max(1);
                        let wp = clamp_waypoint(
                            observation.size,
                            [
                                i64::from(cover_ally.position[0]) + (dx * 72) / len,
                                i64::from(cover_ally.position[1]) + (dz * 72) / len,
                            ],
                        );
                        let wy = ground_top_near(&range.world, wp[0], wp[1], actor_y);
                        if (wy - actor_y).abs() <= 24
                            && dist_euclid(wp, threat.position) > my_d + 40
                        {
                            chosen_order = Some(AiOrder::Move(stabilize_wp(wp)));
                            retreating = true;
                        }
                    }
                }
            }
        }

        // 2. Standoff kiting (`out[1]`): pull back toward optimal weapon range when inside threat
        //    range or when outranging a closing enemy. Never kite out of a standing shield dome or
        //    backward out of own weapon reach!
        if !uncontested_siege
            && chosen_order.is_none()
            && !actor_in_shield
            && can_tactical_reposition
            && i32::from(best.out[1]) >= ml.kite_threshold
        {
            if let Some((threat, threat_dist)) = closest_armed_threat {
                let range_adv = best.feat[19];
                let target_can_hit = threat.in_weapon_reach(actor);
                let threat_range = i64::from(threat.attack_ranges[actor.kind.index()].max(0));
                let actor_range_vs_threat =
                    i64::from(actor.attack_ranges[threat.kind.index()].max(1));
                let enemy_outranges = threat_range > actor_range_vs_threat;
                let standoff_ok = best.dist < (best.actor_range * 78) / 100;
                if standoff_ok
                    && ((!enemy_outranges
                        && range_adv > 8
                        && threat_dist < (best.actor_range * 58) / 100)
                        || (actor_damaged && target_can_hit))
                {
                    let headroom = (best.actor_range - best.dist).max(0);
                    let effective_step = i64::from(ml.kite_step).min(headroom) as i32;
                    if effective_step >= 24 {
                        if let Some(wp) = pick_kite_waypoint(
                            &range.world,
                            observation.size,
                            actor.position,
                            actor_y,
                            threat.position,
                            effective_step,
                        ) {
                            let stays_in_reach =
                                dist_euclid(wp, best.target_pos) <= best.actor_range;
                            if stays_in_reach {
                                chosen_order = Some(AiOrder::Move(stabilize_wp(wp)));
                            }
                        }
                    }
                }
            }
        }

        // 3. Terrain LOS flanking (`out[2]`): sidestep perpendicular around blocking rock/ridge!
        let needs_los = if actor.kind.artillery() {
            !best.los.los_clear && !best.los.arc_clear
        } else {
            !best.los.los_clear
        };
        if chosen_order.is_none()
            && can_tactical_reposition
            && needs_los
            && best.los.block_excess >= 10
            && i32::from(best.out[2]) >= ml.flank_threshold
            && best.dist <= (best.actor_range * 85) / 100
        {
            if let Some(wp) = pick_flank_waypoint(
                &range.world,
                observation.size,
                actor.position,
                actor_y,
                best.target_pos,
                best.target_y,
                ml.kite_step,
            ) {
                chosen_order = Some(AiOrder::Move(stabilize_wp(wp)));
            }
        }

        let order = chosen_order.unwrap_or(AiOrder::Attack(best.target_id));
        ally_targets[actor_idx] = if retreating {
            None
        } else {
            Some(best.target_id)
        };
        decisions.push(Decision {
            actor: actor.id,
            order,
        });
    }

    decisions
}

/// Lower cost = more attractive target. Combines integer Rules baseline with voxel LOS,
/// dynamic focus-fire, wounded-target finish priority, and `TargetHead` `out[0]` utility.
#[allow(clippy::too_many_arguments)]
#[inline]
fn pair_cost(
    rules_tuning: &RulesTuning,
    ml: &Tuning,
    actor: &UnitObservation,
    target: &UnitObservation,
    target_meta: UnitTacticalMeta,
    los: TerrainLos,
    allies_focusing: usize,
    ml_attack_util: i8,
    shielded_from_outside: bool,
    any_clear_in_reach: bool,
) -> i64 {
    let dist_l1 = i64::from(actor.position[0] - target.position[0]).abs()
        + i64::from(actor.position[1] - target.position[1]).abs();
    let mut cost = dist_l1
        - i64::from(rules_tuning.armed_bonus) * i64::from(target.armed)
        - i64::from(rules_tuning.mobile_bonus) * i64::from(target.mobile);

    let in_reach = actor.in_weapon_reach(target);
    // Voxel LOS occlusion penalty (artillery still shoots cleanly if its parabolic arc clears!).
    let blocked = if actor.kind.artillery() {
        !los.los_clear && !los.arc_clear
    } else {
        !los.los_clear
    };
    if blocked && in_reach {
        cost += i64::from(ml.los_block_penalty);
    }
    let _ = shielded_from_outside;

    // Intra-tick focus-fire coordination (gated on `rules_tuning.focus_fire`):
    // - When `actor` has a clear firing solution (`in_reach && !blocked`) OR when ALL enemies are
    //   currently behind cover/out of reach (`!any_clear_in_reach`), apply full `ml.focus_bonus`
    //   so the squad converges around cover and executes synchronized focus fire.
    // - When `actor` ALREADY has an unobstructed enemy in weapon reach (`any_clear_in_reach`) while
    //   `target` is wall-occluded or out of reach, cap focus bias to `switch_margin` so units never
    //   ignore an exposed threat in their own lane to chase behind a canyon wall.
    if rules_tuning.focus_fire {
        if (in_reach && !blocked) || !any_clear_in_reach {
            let focus_n = allies_focusing.min(3) as i64;
            cost -= focus_n * i64::from(ml.focus_bonus);
        } else {
            let focus_n = allies_focusing.min(2) as i64;
            cost -= focus_n * i64::from(rules_tuning.switch_margin);
        }
    }

    // Wounded / leg-crippled target finishing bonus.
    let dmg = i64::from(target_meta.dmg);
    let crip = i64::from(target_meta.legs_lost);
    cost -= ((dmg + crip / 2).min(127) * i64::from(ml.wounded_finish_bonus)) / 127;

    // Learned `TargetHead` `out[0]` (`[-127..=127]`, higher = more desirable -> lower cost).
    let ml_delta = (i64::from(ml_attack_util) * i64::from(ml.target_weight_milli) * 16) / (127 * 10);
    cost - ml_delta
}
