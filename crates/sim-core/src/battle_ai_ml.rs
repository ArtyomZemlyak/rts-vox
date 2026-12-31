//! Pure-integer deterministic tactical battle AI (`TargetHead: 24 -> 20 -> 4`, `INT8 SCReLU`).
//!
//! Combines real 3D voxel terrain LOS / ballistic-arc ray checks, intra-tick squad focus-fire
//! coordination, damaged-target finishing, standoff kiting, perpendicular terrain flanking, and
//! shield-dome / allied cover retreat — with zero floating-point arithmetic, zero hash maps,
//! and bit-exact parity with the verified `WGSL dot4I8Packed` GPU batch engine (`gpu::ml_batch`).

use crate::blast::{
    ai::{self, AiOrder, Decision, Observation, UnitObservation},
    battle::Battle,
    BlastRange, RangeUnit,
};
use modding::battle_ai::{Radii, Tuning as RulesTuning};
use modding::battle_ai_ml::{
    BattleAiMode, Tuning, AIM_WAIT_VERSION, APPROACH_FLANK_VERSION, ARTILLERY_SHIELD_EXIT_VERSION,
    ARTILLERY_STANDOFF_EXIT_VERSION, CONTACT_ORDER_APPROACH_VERSION, DISTRIBUTED_FOCUS_VERSION,
    FIRE_PRIORITY_APPROACH_VERSION, FIRE_PRIORITY_VERSION, FIRE_THEN_MOVE_VERSION, GATED_APPROACH_VERSION,
    LEARNED_FLANK_VERSION, PRE_CONTACT_APPROACH_VERSION, RULES_MOVEMENT_VERSION, SALVO_HYBRID_VERSION,
    SIEGE_FIRE_THEN_MOVE_VERSION, SNAPSHOT_FOCUS_APPROACH_VERSION, STRONG_AIM_WAIT_VERSION, TGT_IN,
};
use modding::range::RangeUnitKind;
use voxel::World;

#[path = "battle_ai_trace.rs"]
pub mod trace;
use trace::{ModelScore, Reason, SideTrace, TargetScore};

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
pub(crate) struct UnitTacticalMeta {
    ground_y: i32,
    muzzle_offset: i32,
    aim_offset: i32,
    dmg: i8,
    legs_lost: i8,
    in_shield: i8,
    shield_nearby: i8,
}

/// Deterministic work counters for `decide_tactical_ml_profiled` (`Review #5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TacticalTelemetry {
    pub pairs_considered: usize,
    pub los_probes: usize,
    pub mlp_evals: usize,
    pub decisions: usize,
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

/// Exact pure-integer 3D voxel terrain LOS + ballistic arc clearance check.
///
/// Walks every intersected voxel along `voxel::los::walk(from_3d, to_3d, ...)`
/// (endpoints excluded, matching projectile flight geometry) so neither close
/// 1-voxel walls (`dist_l1 <= 32`) nor distant thin barriers between coarse
/// samples can ever be skipped. Open terrain columns short-circuit in `O(1)`
/// via `World::column_ceiling` (`ADR-313`).
pub fn terrain_los_features(
    w: &World,
    from_xz: [i32; 2],
    from_y: i32,
    to_xz: [i32; 2],
    to_y: i32,
) -> TerrainLos {
    terrain_los_endpoints(w, from_xz, from_y + 12, to_xz, to_y + 10)
}

/// Exact 3D voxel terrain LOS + ballistic arc clearance between explicit world Y endpoints
/// (used by `SALVO_HYBRID_VERSION` with real unit weapon-muzzle and torso-aim heights).
pub fn terrain_los_endpoints(
    w: &World,
    from_xz: [i32; 2],
    from_muzzle_y: i32,
    to_xz: [i32; 2],
    to_aim_y: i32,
) -> TerrainLos {
    let from_3d = (from_xz[0], from_muzzle_y, from_xz[1]);
    let to_3d = (to_xz[0], to_aim_y, to_xz[1]);
    if from_3d == to_3d {
        return TerrainLos {
            los_clear: true,
            block_excess: 0,
            arc_clear: true,
        };
    }

    let dx = i64::from(to_3d.0 - from_3d.0);
    let dy = i64::from(to_3d.1 - from_3d.1);
    let dz = i64::from(to_3d.2 - from_3d.2);
    let dist_l1 = dx.abs() + dz.abs();
    let total_steps = dx.abs().max(dy.abs()).max(dz.abs()).max(1);
    let arc_peak = (dist_l1 / 8).clamp(32, 92);

    let mut los_clear = true;
    let mut block_excess = 0i32;
    let mut arc_clear = true;
    let mut step_k = 0i64;
    let ny_i32 = w.ny as i32;

    voxel::los::walk(from_3d, to_3d, |sx, sy, sz| {
        step_k += 1;
        if sx < 0 || sz < 0 || sx >= w.nx as i32 || sz >= w.nz as i32 {
            los_clear = false;
            block_excess = 32;
            arc_clear = false;
            return false;
        }
        let ux = sx as u32;
        let uz = sz as u32;
        let ceiling = w.column_ceiling(ux, uz) as i32;
        // Fast open-sky short-circuit: when `sy >= ceiling`, both the direct ray
        // and any higher parabolic arc point in this column lie strictly in air.
        if sy >= ceiling {
            return true;
        }
        let ly = sy.clamp(0, ny_i32 - 1);
        if ly < ceiling && w.solid(ux, ly as u32, uz) {
            los_clear = false;
            if block_excess < 32 {
                let max_scan = (ceiling - ly).clamp(1, 32);
                let mut excess = 1i32;
                while excess < max_scan {
                    if !w.solid(ux, (ly + excess) as u32, uz) {
                        break;
                    }
                    excess += 1;
                }
                block_excess = block_excess.max(excess);
            }
        }
        if arc_clear {
            let arc_bonus =
                (arc_peak * 4 * step_k * (total_steps - step_k)) / (total_steps * total_steps);
            let ay = (sy + arc_bonus as i32).clamp(0, ny_i32 - 1);
            if ay < ceiling && w.solid(ux, ay as u32, uz) {
                arc_clear = false;
            }
        }
        los_clear || block_excess < 32 || arc_clear
    });

    TerrainLos {
        los_clear,
        block_excess,
        arc_clear,
    }
}

/// Squared XZ distance in `i64` (map coordinates fit in `0..=8192`, never overflowing `i64`).
#[inline]
fn dist_sq_xz(a: [i32; 2], b: [i32; 2]) -> i64 {
    let dx = i64::from(a[0]) - i64::from(b[0]);
    let dz = i64::from(a[1]) - i64::from(b[1]);
    dx * dx + dz * dz
}

/// Exact integer check equivalent to `dist_euclid(a, b) <= radius` without `i128::isqrt`.
#[inline]
fn within_euclid_radius(a: [i32; 2], b: [i32; 2], radius: i32) -> bool {
    if radius < 0 {
        return false;
    }
    let limit = i64::from(radius) + 1;
    dist_sq_xz(a, b) < limit * limit
}

/// Fast integer Euclidean distance approximation (`L2` via `i128::isqrt`).
#[inline]
pub fn dist_euclid(a: [i32; 2], b: [i32; 2]) -> i64 {
    let dx = i128::from(a[0]) - i128::from(b[0]);
    let dz = i128::from(a[1]) - i128::from(b[1]);
    (dx * dx + dz * dz).isqrt() as i64
}

#[inline]
pub fn unit_solid_voxels(unit: &RangeUnit) -> usize {
    unit.body
        .vol
        .cols
        .iter()
        .map(|w| w.count_ones() as usize)
        .sum()
}

/// Lost voxels and original hull voxels for the match's damage metric.
/// A destroyed machine counts as a complete loss.
pub fn unit_hull_loss(unit: &RangeUnit) -> (usize, usize) {
    if !unit.status.alive {
        return (1, 1);
    }
    let lost = unit.removed.len();
    if lost == 0 {
        return (0, 1);
    }
    (lost, unit_solid_voxels(unit).saturating_add(lost))
}

/// Pure-integer voxel armor damage ratio in `[0..=127]` (`0` = pristine, `127` = heavily ablated).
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
fn unit_meta_of(
    range: &BlastRange,
    id: usize,
    unit: &RangeUnit,
    pos_xz: [i32; 2],
) -> UnitTacticalMeta {
    let ground_y = unit.motion.ground_pos()[1].to_int_trunc();
    let muzzle_y = range
        .battle_muzzles(id)
        .first()
        .map_or(ground_y + 12, |m| m[1].to_int_trunc());
    let body_center = unit.pose.world([
        fx::Fx::from_ratio(i32::from(unit.body.vol.nx), 2),
        fx::Fx::from_ratio(i32::from(unit.body.vol.ny), 2),
        fx::Fx::from_ratio(i32::from(unit.body.vol.nz), 2),
    ]);
    let aim_y = body_center.y.to_int_trunc().max(ground_y + 10);
    let (in_shield, shield_nearby) = shield_features(range, pos_xz);
    UnitTacticalMeta {
        ground_y,
        muzzle_offset: (muzzle_y - ground_y).clamp(8, 64),
        aim_offset: (aim_y - ground_y).clamp(10, 64),
        dmg: unit_damage_i8(unit),
        legs_lost: unit_legs_lost_i8(unit),
        in_shield,
        shield_nearby,
    }
}

fn shield_features(range: &BlastRange, pos_xz: [i32; 2]) -> (i8, i8) {
    if range.shields.is_empty() {
        (-127, 0)
    } else {
        let inside = if inside_any_standing_shield(range, pos_xz) {
            127
        } else {
            -127
        };
        let nearby = match nearest_cover_shield(range, pos_xz, 1200) {
            Some((_, d)) => (((1200 - d) * 127) / 1200).clamp(0, 127) as i8,
            None => 0,
        };
        (inside, nearby)
    }
}

/// Is a point protected inside any currently standing shield dome?
#[inline]
fn inside_any_standing_shield(range: &BlastRange, pos_xz: [i32; 2]) -> bool {
    within_any_standing_shield(range, pos_xz, -18)
}

fn within_any_standing_shield(range: &BlastRange, pos_xz: [i32; 2], margin: i32) -> bool {
    range.shields.iter().any(|s| {
        if !s.standing() {
            return false;
        }
        let dx = i64::from(pos_xz[0] - s.at[0]);
        let dz = i64::from(pos_xz[1] - s.at[2]);
        let r = i64::from((s.radius + margin).max(8));
        dx * dx + dz * dz <= r * r
    })
}

/// Exact integer check matching `BlastRange::dome_crossed` (`ADR-040`): returns `true` when
/// a shot from `from_xz` to `to_xz` crosses any standing shield dome wall (either because one
/// endpoint is inside and the other outside, or because the segment passes through the dome).
fn shot_crosses_standing_shield(
    range: &BlastRange,
    from_xz: [i32; 2],
    to_xz: [i32; 2],
    high_arc: bool,
    shooter_allied: Option<bool>,
) -> bool {
    if range.shields.is_empty() {
        return false;
    }
    let ax = i128::from(from_xz[0]);
    let az = i128::from(from_xz[1]);
    let bx = i128::from(to_xz[0]);
    let bz = i128::from(to_xz[1]);
    let abx = bx - ax;
    let abz = bz - az;
    let ab_len_sq = abx * abx + abz * abz;

    for s in &range.shields {
        if !s.standing() {
            continue;
        }
        let cx = i128::from(s.at[0]);
        let cz = i128::from(s.at[2]);
        let r = i128::from(s.radius.max(8));
        let r_sq = r * r;
        let a_in = (ax - cx) * (ax - cx) + (az - cz) * (az - cz) <= r_sq;
        let b_in = (bx - cx) * (bx - cx) + (bz - cz) * (bz - cz) <= r_sq;
        if a_in != b_in {
            // One-way outbound fire from inside an owned friendly dome passes through.
            if a_in && !b_in && s.allied.is_some() && s.allied == shooter_allied {
                continue;
            }
            return true;
        }
        if a_in && b_in {
            continue;
        }
        if ab_len_sq == 0 {
            continue;
        }
        let acx = cx - ax;
        let acz = cz - az;
        let dot = acx * abx + acz * abz;
        if dot <= 0 || dot >= ab_len_sq {
            continue;
        }
        let eff_r = if high_arc { (r * 3) / 4 } else { r };
        let cross = abx * acz - abz * acx;
        if cross * cross <= (eff_r * eff_r) * ab_len_sq {
            return true;
        }
    }
    false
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
pub(crate) fn is_high_value_kind(kind: RangeUnitKind) -> i8 {
    match kind {
        RangeUnitKind::Commander
        | RangeUnitKind::Base
        | RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::Spider
        | RangeUnitKind::Walker04
        | RangeUnitKind::BehemothT3
        | RangeUnitKind::NimbusT4
        | RangeUnitKind::RazlomT3
        | RangeUnitKind::PryahaT4
        | RangeUnitKind::KupelT4
        | RangeUnitKind::NuclearSilo => 127,
        RangeUnitKind::Crawler
        | RangeUnitKind::SkobaDrone
        | RangeUnitKind::GrebenStorage
        | RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::KilFactoryT3
        | RangeUnitKind::KilFactoryT4
        | RangeUnitKind::PowerPlantT1
        | RangeUnitKind::PowerPlantT2
        | RangeUnitKind::PowerPlantT3
        | RangeUnitKind::RailLoco
        | RangeUnitKind::RailWagon
        | RangeUnitKind::RailDeck
        | RangeUnitKind::RailBorer
        | RangeUnitKind::RailLoader
        | RangeUnitKind::RailDepot
        | RangeUnitKind::RailFieldFactory => -64,
        RangeUnitKind::Tank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::EclipseT1
        | RangeUnitKind::AegisVortexT1
        | RangeUnitKind::Meridian
        | RangeUnitKind::Strider
        | RangeUnitKind::Iris
        | RangeUnitKind::LightningTank
        | RangeUnitKind::Fumarole
        | RangeUnitKind::TurretT1
        | RangeUnitKind::TurretT2 => 0,
    }
}

#[inline]
pub(crate) fn is_long_range_kind(kind: RangeUnitKind) -> i8 {
    match kind {
        RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::Spider
        | RangeUnitKind::Walker04
        | RangeUnitKind::BehemothT3
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::RazlomT3
        | RangeUnitKind::NuclearSilo => 127,
        RangeUnitKind::Tank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::EclipseT1
        | RangeUnitKind::AegisVortexT1
        | RangeUnitKind::Meridian
        | RangeUnitKind::Strider
        | RangeUnitKind::Iris
        | RangeUnitKind::LightningTank
        | RangeUnitKind::Fumarole
        | RangeUnitKind::NimbusT4
        | RangeUnitKind::Commander => 0,
        RangeUnitKind::TurretT1
        | RangeUnitKind::TurretT2
        | RangeUnitKind::Base
        | RangeUnitKind::Crawler
        | RangeUnitKind::SkobaDrone
        | RangeUnitKind::GrebenStorage
        | RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::KilFactoryT3
        | RangeUnitKind::KilFactoryT4
        | RangeUnitKind::PowerPlantT1
        | RangeUnitKind::PowerPlantT2
        | RangeUnitKind::PowerPlantT3
        | RangeUnitKind::PryahaT4
        | RangeUnitKind::KupelT4
        | RangeUnitKind::RailLoco
        | RangeUnitKind::RailWagon
        | RangeUnitKind::RailDeck
        | RangeUnitKind::RailBorer
        | RangeUnitKind::RailLoader
        | RangeUnitKind::RailDepot
        | RangeUnitKind::RailFieldFactory => -64,
    }
}

/// Count live, armed mobile field combatants on `side` for tie-breaking
/// outnumbered / rear-guard decisions across both Rules and ML tactical AI.
#[inline]
pub(crate) fn count_mobile_field_roster(units: &[UnitObservation], side: bool) -> usize {
    units
        .iter()
        .filter(|u| u.allied == side && u.alive && u.armed && is_mobile_field_combatant(u.kind))
        .count()
}

#[inline]
pub(crate) fn is_mobile_field_combatant(kind: RangeUnitKind) -> bool {
    match kind {
        RangeUnitKind::Tank
        | RangeUnitKind::LightningTank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::EclipseT1
        | RangeUnitKind::AegisVortexT1
        | RangeUnitKind::Meridian
        | RangeUnitKind::Iris
        | RangeUnitKind::Fumarole
        | RangeUnitKind::BehemothT3
        | RangeUnitKind::NimbusT4
        | RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::Strider
        | RangeUnitKind::Spider
        | RangeUnitKind::Walker04 => true,
        RangeUnitKind::Commander
        | RangeUnitKind::Crawler
        | RangeUnitKind::SkobaDrone
        | RangeUnitKind::PryahaT4
        | RangeUnitKind::KupelT4
        | RangeUnitKind::Base
        | RangeUnitKind::GrebenStorage
        | RangeUnitKind::TurretT1
        | RangeUnitKind::TurretT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::RazlomT3
        | RangeUnitKind::NuclearSilo
        | RangeUnitKind::RailLoco
        | RangeUnitKind::RailWagon
        | RangeUnitKind::RailDeck
        | RangeUnitKind::RailBorer
        | RangeUnitKind::RailLoader
        | RangeUnitKind::RailDepot
        | RangeUnitKind::RailFieldFactory
        | RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::KilFactoryT3
        | RangeUnitKind::KilFactoryT4
        | RangeUnitKind::PowerPlantT1
        | RangeUnitKind::PowerPlantT2
        | RangeUnitKind::PowerPlantT3 => false,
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
    let actor_meta = unit_meta_of(range, actor_obs.id, &range.units[actor_obs.id], actor_obs.position);
    let target_meta = unit_meta_of(range, target_obs.id, &range.units[target_obs.id], target_obs.position);
    build_target_features_cached(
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

    let actor_in_shield = actor_meta.in_shield;
    let shield_nearby = actor_meta.shield_nearby;
    let target_in_shield = target_meta.in_shield;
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
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn pick_flank_waypoint(
    w: &World,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    target_pos: [i32; 2],
    target_y: i32,
    cur_los: TerrainLos,
    step: i32,
    los_probes: &mut usize,
    learned_score: impl FnMut([i32; 2], i32, TerrainLos) -> i8,
) -> Option<[i32; 2]> {
    pick_flank_waypoint_offsets(
        w,
        size,
        actor_pos,
        actor_y,
        12,
        target_pos,
        target_y,
        10,
        cur_los,
        step,
        los_probes,
        learned_score,
    )
}

#[allow(clippy::too_many_arguments)]
fn pick_flank_waypoint_offsets(
    w: &World,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    muzzle_offset: i32,
    target_pos: [i32; 2],
    target_y: i32,
    aim_offset: i32,
    cur_los: TerrainLos,
    step: i32,
    los_probes: &mut usize,
    mut learned_score: impl FnMut([i32; 2], i32, TerrainLos) -> i8,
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
    let los_l = if left_ok {
        *los_probes += 1;
        terrain_los_endpoints(w, left, ly + muzzle_offset, target_pos, target_y + aim_offset)
    } else {
        TerrainLos {
            los_clear: false,
            block_excess: 32,
            arc_clear: false,
        }
    };
    let los_r = if right_ok {
        *los_probes += 1;
        terrain_los_endpoints(w, right, ry + muzzle_offset, target_pos, target_y + aim_offset)
    } else {
        TerrainLos {
            los_clear: false,
            block_excess: 32,
            arc_clear: false,
        }
    };

    let improves = |ok: bool, los: TerrainLos| -> bool {
        ok && (los.los_clear || los.block_excess + 4 < cur_los.block_excess)
    };
    let l_imp = improves(left_ok, los_l);
    let r_imp = improves(right_ok, los_r);
    match (l_imp, r_imp) {
        (false, false) => None,
        (true, false) => Some(left),
        (false, true) => Some(right),
        (true, true) if los_l.los_clear != los_r.los_clear => {
            Some(if los_l.los_clear { left } else { right })
        }
        (true, true) => {
            let l_rank = (learned_score(left, ly, los_l), -los_l.block_excess);
            let r_rank = (learned_score(right, ry, los_r), -los_r.block_excess);
            Some(if l_rank >= r_rank { left } else { right })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pick_open_approach_waypoint(
    world: &World,
    size: [u32; 3],
    actor_pos: [i32; 2],
    actor_y: i32,
    muzzle_offset: i32,
    target_pos: [i32; 2],
    target_y: i32,
    aim_offset: i32,
    step: i32,
    arc_weapon: bool,
    gain: i32,
    mut score: impl FnMut([i32; 2], i32, TerrainLos) -> i32,
    los_probes: &mut usize,
) -> Option<[i32; 2]> {
    let dx = i64::from(target_pos[0] - actor_pos[0]);
    let dz = i64::from(target_pos[1] - actor_pos[1]);
    let distance = (dx * dx + dz * dz).isqrt().max(1);
    let step = i64::from(step).min(distance / 2);
    if step < 24 {
        return None;
    }
    let waypoint = |lateral: i64| {
        clamp_waypoint(
            size,
            [
                i64::from(actor_pos[0]) + (dx * step - dz * lateral) / distance,
                i64::from(actor_pos[1]) + (dz * step + dx * lateral) / distance,
            ],
        )
    };
    let mut viable_score = |point: [i32; 2]| {
        let y = ground_top_near(world, point[0], point[1], actor_y);
        if (y - actor_y).abs() > 24 || dist_sq_xz(actor_pos, point) < 24 * 24 {
            return None;
        }
        *los_probes += 1;
        let los = terrain_los_endpoints(
            world,
            point,
            y + muzzle_offset,
            target_pos,
            target_y + aim_offset,
        );
        (los.los_clear || (arc_weapon && los.arc_clear)).then(|| score(point, y, los))
    };
    let direct = waypoint(0);
    let direct_score = viable_score(direct)?;
    let mut best = None;
    let mut high_score = direct_score + gain - 1;
    for lateral in [step / 2, -step / 2] {
        let point = waypoint(lateral);
        if point != direct {
            if let Some(value) = viable_score(point).filter(|&value| value > high_score) {
                best = Some(point);
                high_score = value;
            }
        }
    }
    best
}

fn direct_approach_point(size: [u32; 3], from: [i32; 2], target: [i32; 2], step: i32) -> [i32; 2] {
    let dx = i64::from(target[0] - from[0]);
    let dz = i64::from(target[1] - from[1]);
    let distance = (dx * dx + dz * dz).isqrt().max(1);
    let step = i64::from(step).min(distance / 2);
    clamp_waypoint(
        size,
        [
            i64::from(from[0]) + dx * step / distance,
            i64::from(from[1]) + dz * step / distance,
        ],
    )
}

fn artillery_shield_exit(
    range: &BlastRange,
    size: [u32; 3],
    from: [i32; 2],
    from_y: i32,
    target: [i32; 2],
    target_y: i32,
    weapon_range: i64,
) -> Option<[i32; 2]> {
    for step in (24..=288).step_by(24) {
        let point = direct_approach_point(size, from, target, step);
        if dist_euclid(point, target) > weapon_range
            || within_any_standing_shield(range, point, 12)
        {
            continue;
        }
        let ground = ground_top_near(&range.world, point[0], point[1], from_y);
        if (ground - from_y).abs() > 24 {
            continue;
        }
        let los = terrain_los_features(&range.world, point, ground, target, target_y);
        if los.los_clear || los.arc_clear {
            return Some(point);
        }
    }
    None
}

pub fn artillery_standoff_waypoint(
    range: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    target: &UnitObservation,
) -> Option<[i32; 2]> {
    let active_shield_near = |point: [i32; 2], margin: i32| {
        range.shields.iter().any(|shield| {
            shield.standing()
                && dist_euclid(point, [shield.at[0], shield.at[2]]) <= i64::from(shield.radius + margin)
        })
    };
    let ground = |unit: &UnitObservation| {
        let y = range.units[unit.id].motion.pos[1].to_int_trunc();
        ground_top_near(&range.world, unit.position[0], unit.position[1], y)
    };
    let actor_y = ground(actor);
    let target_y = ground(target);
    let dx = i64::from(target.position[0]) - i64::from(actor.position[0]);
    let dz = i64::from(target.position[1]) - i64::from(actor.position[1]);
    let length = (dx * dx + dz * dz).isqrt().max(1);
    let reach = i64::from(actor.attack_ranges[target.kind.index()]);
    let threats: Vec<_> = observation
        .units
        .iter()
        .filter(|enemy| enemy.allied != actor.allied && enemy.alive && enemy.armed)
        .filter(|enemy| !active_shield_near(enemy.position, 0))
        .map(|enemy| (enemy, ground(enemy)))
        .collect();
    let mut best = None;
    for (x_dir, z_dir) in [(-dx, -dz), (-dz, dx), (dz, -dx)] {
        for step in (24..=192).step_by(24) {
            let point = [
                (i64::from(actor.position[0]) + x_dir * step / length)
                    .clamp(0, i64::from(observation.size[0]) - 1) as i32,
                (i64::from(actor.position[1]) + z_dir * step / length)
                    .clamp(0, i64::from(observation.size[2]) - 1) as i32,
            ];
            if active_shield_near(point, 12) || dist_euclid(point, target.position) > reach {
                continue;
            }
            let y = ground_top_near(&range.world, point[0], point[1], actor_y);
            if (y - actor_y).abs() > 24 {
                continue;
            }
            let sight = terrain_los_features(&range.world, point, y, target.position, target_y);
            if !sight.los_clear && !sight.arc_clear {
                continue;
            }
            let exposed = threats.iter().filter(|(enemy, enemy_y)| {
                let enemy_reach = i64::from(enemy.attack_ranges[actor.kind.index()]);
                if dist_euclid(enemy.position, point) > enemy_reach {
                    return false;
                }
                let sight = terrain_los_features(&range.world, enemy.position, *enemy_y, point, y);
                sight.los_clear || (enemy.kind.artillery() && sight.arc_clear)
            }).count();
            let rank = (exposed, dist_euclid(actor.position, point));
            if best.is_none_or(|(old_rank, _)| rank < old_rank) {
                best = Some((rank, point));
            }
            if exposed == 0 {
                break;
            }
        }
    }
    best.map(|(_, point)| point)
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
    decide_tactical_ml_profiled(
        range,
        rules_tuning,
        radii,
        observation,
        controlled_allied,
        ml,
    )
    .0
}

/// Same policy as [`decide_tactical_ml`], also returning deterministic pair / LOS / MLP telemetry.
pub fn decide_tactical_ml_profiled(
    range: &BlastRange,
    rules_tuning: &RulesTuning,
    radii: &Radii,
    observation: &Observation,
    controlled_allied: bool,
    ml: &Tuning,
) -> (Vec<Decision>, TacticalTelemetry) {
    decide_tactical_ml_traced(
        range,
        &range.battle,
        rules_tuning,
        radii,
        observation,
        controlled_allied,
        ml,
        None,
    )
}

/// Precompute per-unit voxel damage, leg loss, ground floor height, and standing shield
/// membership once per AI decision tick so autonomous battles (`Enemy` + `Allied`) share it.
pub(crate) fn precompute_unit_tactical_meta(
    range: &BlastRange,
    observation: &Observation,
) -> Vec<UnitTacticalMeta> {
    let focus_len = range.units.len().max(
        observation
            .units
            .iter()
            .map(|u| u.id + 1)
            .max()
            .unwrap_or(0),
    );
    let mut unit_pos = vec![[0i32; 2]; focus_len];
    for u in &observation.units {
        if u.id < unit_pos.len() {
            unit_pos[u.id] = u.position;
        }
    }
    range
        .units
        .iter()
        .enumerate()
        .map(|(id, u)| {
            let pos = unit_pos.get(id).copied().unwrap_or([u.at[0], u.at[2]]);
            unit_meta_of(range, id, u, pos)
        })
        .collect()
}

pub(crate) fn decide_tactical_ml_traced(
    range: &BlastRange,
    battle: &Battle,
    rules_tuning: &RulesTuning,
    radii: &Radii,
    observation: &Observation,
    controlled_allied: bool,
    ml: &Tuning,
    trace: Option<&mut SideTrace>,
) -> (Vec<Decision>, TacticalTelemetry) {
    decide_tactical_ml_traced_with_meta(
        range,
        battle,
        rules_tuning,
        radii,
        observation,
        controlled_allied,
        ml,
        None,
        trace,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decide_tactical_ml_traced_with_meta(
    range: &BlastRange,
    battle: &Battle,
    rules_tuning: &RulesTuning,
    radii: &Radii,
    observation: &Observation,
    controlled_allied: bool,
    ml: &Tuning,
    shared_meta: Option<&[UnitTacticalMeta]>,
    mut trace: Option<&mut SideTrace>,
) -> (Vec<Decision>, TacticalTelemetry) {
    let rules = ai::Rules {
        tuning: rules_tuning,
        radii,
        controlled_allied,
    };
    let rules_decisions = |trace| {
        let out = rules.decide_traced(observation, trace);
        let tel = TacticalTelemetry {
            decisions: out.len(),
            ..TacticalTelemetry::default()
        };
        (out, tel)
    };
    if !ml.is_active() {
        return rules_decisions(trace);
    }

    let mut allies: Vec<&UnitObservation> = observation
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
        return (Vec::new(), TacticalTelemetry::default());
    }
    let salvo_hybrid = ml.version == SALVO_HYBRID_VERSION;
    let direct_brawl_contact = allies.iter().any(|actor| {
        actor.can_reposition
            && !actor.kind.artillery()
            && targets
                .iter()
                .any(|target| target.armed && actor.in_weapon_reach(target))
    });
    if ml.version == PRE_CONTACT_APPROACH_VERSION && direct_brawl_contact {
        return rules_decisions(trace);
    }
    if salvo_hybrid && ml.effective_mode() == BattleAiMode::Hybrid && direct_brawl_contact {
        return decide_anchored_contact_hybrid(
            range,
            battle,
            &rules,
            rules_tuning,
            radii,
            observation,
            controlled_allied,
            ml,
            &allies,
            &targets,
            shared_meta,
            trace,
        );
    }
    let prioritize_contact = ml.version == CONTACT_ORDER_APPROACH_VERSION || salvo_hybrid;
    if prioritize_contact {
        allies.sort_by_cached_key(|actor| {
            let nearest = targets
                .iter()
                .filter(|target| target.armed)
                .map(|target| {
                    (
                        !actor.in_weapon_reach(target),
                        dist_sq_xz(actor.position, target.position),
                    )
                })
                .min()
                .unwrap_or((true, i64::MAX));
            (nearest, actor.id)
        });
    }

    let mut telemetry = TacticalTelemetry::default();
    let focus_len = range.units.len().max(
        observation
            .units
            .iter()
            .map(|u| u.id + 1)
            .max()
            .unwrap_or(0),
    );
    let owned_meta;
    let unit_meta: &[UnitTacticalMeta] = if let Some(meta) = shared_meta {
        meta
    } else {
        owned_meta = precompute_unit_tactical_meta(range, observation);
        &owned_meta
    };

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
    let field_roster = |side: bool| count_mobile_field_roster(&observation.units, side);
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

    // Spatial grids (`crate::index::Grid`) for O(local density) queries instead of
    // quadratic `O(A^2 + A*T)` scans with `i128::isqrt`.
    let world_span = observation.size[0].max(observation.size[2]).max(64) as i32;
    let ally_xs: Vec<i32> = allies.iter().map(|a| a.position[0]).collect();
    let ally_zs: Vec<i32> = allies.iter().map(|a| a.position[1]).collect();
    let ally_ids: Vec<u32> = (0..allies.len() as u32).collect();
    let mut ally_local_grid = crate::index::Grid::new(world_span, 901, allies.len());
    ally_local_grid.rebuild(&ally_xs, &ally_zs, &ally_ids);

    let support_cell = radii.support.max(64);
    let mut ally_support_grid = crate::index::Grid::new(world_span, support_cell, allies.len());
    if rules_tuning.focus_fire {
        ally_support_grid.rebuild(&ally_xs, &ally_zs, &ally_ids);
    }

    let mut enemy_xs = Vec::with_capacity(targets.len());
    let mut enemy_zs = Vec::with_capacity(targets.len());
    let mut armed_enemy_ids = Vec::with_capacity(targets.len());
    for (idx, e) in targets.iter().enumerate() {
        enemy_xs.push(e.position[0]);
        enemy_zs.push(e.position[1]);
        if e.armed {
            armed_enemy_ids.push(idx as u32);
        }
    }
    let mut enemy_local_grid = crate::index::Grid::new(world_span, 901, armed_enemy_ids.len());
    enemy_local_grid.rebuild(&enemy_xs, &enemy_zs, &armed_enemy_ids);

    // Dynamic intra-tick local focus tracker: starts with existing orders and updates as earlier
    // allies in deterministic slot order commit during this tick; gated per actor by `radii.support`
    // (`L1 <= radii.support`, matching `ai::Rules::support`).
    let mut ally_targets: Vec<Option<usize>> = allies.iter().map(|a| a.ordered_target).collect();
    let mut focus_counts = vec![0usize; focus_len];
    let focus_from_snapshot =
        matches!(ml.version, SNAPSHOT_FOCUS_APPROACH_VERSION | SALVO_HYBRID_VERSION);
    let rules_with_moves = ml.version == RULES_MOVEMENT_VERSION;
    let mut rules_move_proposals = Vec::new();
    let mut approach_focus_counts = focus_from_snapshot.then(|| vec![0usize; focus_len]);
    let max_ml_swing = (i64::from(ml.target_weight_milli) * 16) / 10;

    let mut decisions = Vec::with_capacity(allies.len());
    let mut in_reach_buf: Vec<(usize, TerrainLos)> = Vec::with_capacity(targets.len());
    let mut out_of_reach_buf: Vec<(i64, usize, usize)> = Vec::with_capacity(targets.len());
    let prioritize_open_shots = matches!(
        ml.version,
        FIRE_PRIORITY_VERSION | FIRE_PRIORITY_APPROACH_VERSION
    );
    let plans_approach = matches!(
        ml.version,
        APPROACH_FLANK_VERSION
            | GATED_APPROACH_VERSION
            | FIRE_PRIORITY_APPROACH_VERSION
            | PRE_CONTACT_APPROACH_VERSION
            | SNAPSHOT_FOCUS_APPROACH_VERSION
            | CONTACT_ORDER_APPROACH_VERSION
            | RULES_MOVEMENT_VERSION
            | ARTILLERY_SHIELD_EXIT_VERSION
            | ARTILLERY_STANDOFF_EXIT_VERSION
            | FIRE_THEN_MOVE_VERSION
            | SIEGE_FIRE_THEN_MOVE_VERSION
            | AIM_WAIT_VERSION
            | STRONG_AIM_WAIT_VERSION
            | SALVO_HYBRID_VERSION
    );
    let mut approach_destinations = if plans_approach {
        vec![None; allies.len()]
    } else {
        Vec::new()
    };
    let aim_weight = match ml.version {
        AIM_WAIT_VERSION | SALVO_HYBRID_VERSION => 1,
        STRONG_AIM_WAIT_VERSION => 4,
        _ => 0,
    };
    for (actor_idx, actor) in allies.iter().enumerate() {
        let prev_t = actor.ordered_target;
        let aim_cost = |target: &UnitObservation, los: TerrainLos| {
            if aim_weight == 0
                || matches!(
                    actor.kind,
                    RangeUnitKind::Spider | RangeUnitKind::Commander
                        | RangeUnitKind::Walker04 | RangeUnitKind::NuclearSilo
                )
                || !actor.in_weapon_reach(target)
            {
                return 0;
            }
            let interval = rules_tuning.decision_ticks.max(1);
            let clear = los.los_clear || (actor.kind.artillery() && los.arc_clear);
            let wait = if clear {
                range.tactical_aim_wait(battle, actor.id, actor.position, target.position, observation.decision_tick)
            } else {
                interval
            };
            aim_weight * i64::from(rules_tuning.switch_margin.max(0)) * i64::from(wait.min(interval)) / i64::from(interval)
        };
        let mut actor_trace = trace::start(&trace, actor);
        let mut record = |target: &UnitObservation, cost, priority_group, los, feat, out: [i8; 4]| {
            if let Some(trace) = &mut actor_trace {
                trace.score(TargetScore {
                    target: target.id,
                    cost,
                    priority_group,
                    in_reach: actor.in_weapon_reach(target),
                    model: Some(ModelScore {
                        los,
                        inputs: feat,
                        outputs: out,
                        cost_delta: -model_bonus(ml, out[0]),
                    }),
                });
            }
        };
        focus_counts.fill(0);
        if let Some(counts) = &mut approach_focus_counts {
            counts.fill(0);
        }
        if rules_tuning.focus_fire {
            ally_support_grid.for_each_near(actor.position[0], actor.position[1], |j_u32| {
                let j = j_u32 as usize;
                if j == actor_idx {
                    return;
                }
                let other = allies[j];
                let l1 = (i64::from(other.position[0] - actor.position[0])).abs()
                    + (i64::from(other.position[1] - actor.position[1])).abs();
                if l1 <= i64::from(radii.support) {
                    let mut focus_target = ally_targets[j];
                    if let Some(counts) = &mut approach_focus_counts {
                        if let Some(tid) = focus_target.filter(|&tid| tid < counts.len()) {
                            counts[tid] += 1;
                        }
                        focus_target = other.ordered_target;
                    }
                    if let Some(tid) = focus_target.filter(|&tid| tid < focus_counts.len()) {
                        focus_counts[tid] += 1;
                    }
                }
            });
        }

        let actor_meta = unit_meta[actor.id];
        let actor_y = actor_meta.ground_y;
        let actor_muzzle_off = if salvo_hybrid {
            actor_meta.muzzle_offset
        } else {
            12
        };
        let target_aim_off = |tid: usize| -> i32 {
            if salvo_hybrid {
                unit_meta[tid].aim_offset
            } else {
                10
            }
        };
        let probe_los = |from_xz: [i32; 2], from_ground_y: i32, target: &UnitObservation| -> TerrainLos {
            let t_meta = unit_meta[target.id];
            terrain_los_endpoints(
                &range.world,
                from_xz,
                from_ground_y + actor_muzzle_off,
                target.position,
                t_meta.ground_y + target_aim_off(target.id),
            )
        };
        let mut local_allies = 0usize;
        ally_local_grid.for_each_near(actor.position[0], actor.position[1], |j_u32| {
            let other = allies[j_u32 as usize];
            if within_euclid_radius(actor.position, other.position, 900) {
                local_allies += 1;
            }
        });
        let mut local_enemies = 0usize;
        enemy_local_grid.for_each_near(actor.position[0], actor.position[1], |e_u32| {
            let enemy = targets[e_u32 as usize];
            if within_euclid_radius(actor.position, enemy.position, 900) {
                local_enemies += 1;
            }
        });

        // Emplacements cannot reposition: filter `in_weapon_reach` BEFORE voxel LOS!
        if !actor.can_reposition {
            in_reach_buf.clear();
            let mut any_clear_in_reach = false;
            for (t_idx, target) in targets.iter().enumerate() {
                telemetry.pairs_considered += 1;
                if !actor.in_weapon_reach(target) {
                    continue;
                }
                telemetry.los_probes += 1;
                let los = probe_los(actor.position, actor_y, target);
                if target.armed
                    && if actor.kind.artillery() {
                        los.los_clear || los.arc_clear
                    } else {
                        los.los_clear
                    }
                {
                    any_clear_in_reach = true;
                }
                in_reach_buf.push((t_idx, los));
            }
            let mut best: Option<(usize, i64)> = None;
            let mut prev_eval: Option<(usize, i64)> = None;
            for &(t_idx, los) in &in_reach_buf {
                let target = targets[t_idx];
                let target_meta = unit_meta[target.id];
                let focus_n = if rules_tuning.focus_fire {
                    focus_counts[target.id]
                } else {
                    0
                };
                let feat = build_target_features_cached(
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
                telemetry.mlp_evals += 1;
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
                ) + aim_cost(target, los);
                record(target, score, 0, los, feat, out);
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
            trace::finish_order(&mut trace, actor_trace, order, Reason::Emplacement);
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

        // Rear-guard slot: filter `defend`/`defend_keep` BEFORE voxel LOS on out-of-reach non-raiders!
        if guard == Some(actor.id) {
            let order = if let Some(base) = own_base {
                in_reach_buf.clear();
                let mut any_clear_in_reach = false;
                for (t_idx, target) in targets.iter().enumerate() {
                    telemetry.pairs_considered += 1;
                    let is_raider_cand = if !target.armed || target.kind == RangeUnitKind::Base {
                        false
                    } else {
                        let base_dist = (i64::from(target.position[0] - base[0])).abs()
                            + (i64::from(target.position[1] - base[1])).abs();
                        let limit = if prev_t == Some(target.id) {
                            i64::from(radii.defend_keep)
                        } else {
                            i64::from(radii.defend)
                        };
                        base_dist <= limit
                    };
                    let check_clear = target.armed && actor.in_weapon_reach(target);
                    if !is_raider_cand && !check_clear {
                        continue;
                    }
                    telemetry.los_probes += 1;
                    let los = probe_los(actor.position, actor_y, target);
                    if check_clear
                        && if actor.kind.artillery() {
                            los.los_clear || los.arc_clear
                        } else {
                            los.los_clear
                        }
                    {
                        any_clear_in_reach = true;
                    }
                    if is_raider_cand {
                        in_reach_buf.push((t_idx, los));
                    }
                }
                let mut best_raider: Option<(usize, i64)> = None;
                let mut prev_raider: Option<(usize, i64)> = None;
                for &(t_idx, los) in &in_reach_buf {
                    let target = targets[t_idx];
                    let target_meta = unit_meta[target.id];
                    let focus_n = if rules_tuning.focus_fire {
                        focus_counts[target.id]
                    } else {
                        0
                    };
                    let feat = build_target_features_cached(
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
                    telemetry.mlp_evals += 1;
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
                    ) + aim_cost(target, los);
                    record(target, score, 0, los, feat, out);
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
            trace::finish_order(&mut trace, actor_trace, order, Reason::Guard);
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

        // Mobile combat actor:
        // 1) Probe exact 3D LOS on all in-weapon-reach targets first (computes exact `any_clear_in_reach`).
        // 2) Apply siege filter BEFORE out-of-reach LOS.
        // 3) Rank out-of-reach targets by exact LOS-independent `base_cost` and prune with an
        //    exact mathematical branch-and-bound (`base_cost - max_ml_swing > best.cost`),
        //    preserving 100% bit-identical decisions while eliminating distant O(A * T) ray walks!
        #[derive(Clone, Copy)]
        struct CandEval {
            target_index: usize,
            target_id: usize,
            target_pos: [i32; 2],
            target_y: i32,
            shot_group: u8,
            cost: i64,
            los: TerrainLos,
            out: [i8; 4],
            feat: [i8; TGT_IN],
            dist: i64,
            actor_range: i64,
        }
        impl CandEval {
            fn rank(&self) -> (u8, i64, usize) {
                (self.shot_group, self.cost, self.target_id)
            }
        }

        let mut best: Option<CandEval> = None;
        let mut prev_cand: Option<CandEval> = None;
        let mut closest_armed_threat: Option<(&UnitObservation, i64)> = None;
        let mut closest_armed_hi_sq = i64::MAX;

        in_reach_buf.clear();
        let mut prev_out_of_reach_idx: Option<usize> = None;
        let mut any_clear_in_reach = false;
        out_of_reach_buf.clear();

        for (t_idx, target) in targets.iter().enumerate() {
            telemetry.pairs_considered += 1;
            if target.armed {
                let d_sq = dist_sq_xz(actor.position, target.position);
                if d_sq < closest_armed_hi_sq {
                    let dist = dist_euclid(actor.position, target.position);
                    if closest_armed_threat.is_none_or(|(ct, cd)| (dist, target.id) < (cd, ct.id)) {
                        closest_armed_threat = Some((target, dist));
                        closest_armed_hi_sq = (dist + 1).saturating_mul(dist + 1);
                    }
                }
            }
            let siege_ok = if let (Some(base), Some(radius)) = (siege_target, siege_threat_radius) {
                if has_siege_threat {
                    let l1 = (i64::from(actor.position[0] - target.position[0])).abs()
                        + (i64::from(actor.position[1] - target.position[1])).abs();
                    !(target.kind == RangeUnitKind::Base || !target.armed || l1 > radius)
                } else {
                    target.id == base.id
                }
            } else {
                true
            };

            let in_reach = actor.in_weapon_reach(target);
            if in_reach {
                if siege_ok || target.armed {
                    telemetry.los_probes += 1;
                    let los = probe_los(actor.position, actor_y, target);
                    if target.armed
                        && if actor.kind.artillery() {
                            los.los_clear || los.arc_clear
                        } else {
                            los.los_clear
                        }
                    {
                        any_clear_in_reach = true;
                    }
                    if siege_ok {
                        in_reach_buf.push((t_idx, los));
                    }
                }
            } else if siege_ok {
                if prev_t == Some(target.id) {
                    prev_out_of_reach_idx = Some(t_idx);
                } else {
                    out_of_reach_buf.push((0, target.id, t_idx));
                }
            }
        }

        let mut eval_candidate = |t_idx: usize,
                              los: TerrainLos,
                              mlp_evals: &mut usize|
         -> CandEval {
            let target = targets[t_idx];
            let target_meta = unit_meta[target.id];
            let target_y = target_meta.ground_y;
            let focus_n = if rules_tuning.focus_fire {
                focus_counts[target.id]
            } else {
                0
            };
            let feat = build_target_features_cached(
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
            *mlp_evals += 1;
            let out = ml.eval_target(&feat);
            let shielded_from_outside = if salvo_hybrid {
                shot_crosses_standing_shield(
                    range,
                    actor.position,
                    target.position,
                    actor.kind.artillery() && los.arc_clear && !los.los_clear,
                    Some(range.allied(actor.id)),
                )
            } else {
                feat[22] > 0 && feat[20] <= 0
            };
            let cost = pair_cost(
                rules_tuning,
                ml,
                actor,
                target,
                target_meta,
                los,
                focus_n,
                out[0],
                shielded_from_outside,
                any_clear_in_reach,
            ) + aim_cost(target, los);
            let dist = dist_euclid(actor.position, target.position);
            let actor_range = i64::from(actor.attack_ranges[target.kind.index()].max(1));
            let clear_armed_shot = target.armed
                && actor.in_weapon_reach(target)
                && (los.los_clear || (actor.kind.artillery() && los.arc_clear));
            let shot_group = if !prioritize_open_shots {
                0
            } else if salvo_hybrid {
                if clear_armed_shot && !shielded_from_outside {
                    0
                } else if clear_armed_shot {
                    1
                } else {
                    2
                }
            } else {
                u8::from(!clear_armed_shot)
            };
            record(target, cost, shot_group, los, feat, out);
            CandEval {
                target_index: t_idx,
                target_id: target.id,
                target_pos: target.position,
                target_y,
                shot_group,
                cost,
                los,
                out,
                feat,
                dist,
                actor_range,
            }
        };

        for &(t_idx, los) in &in_reach_buf {
            let eval = eval_candidate(t_idx, los, &mut telemetry.mlp_evals);
            if prev_t == Some(eval.target_id) {
                prev_cand = Some(eval);
            }
            if best
                .as_ref()
                .is_none_or(|b| eval.rank() < b.rank())
            {
                best = Some(eval);
            }
        }

        let max_open_group = u8::from(salvo_hybrid);
        let has_preferred_shot = prioritize_open_shots
            && best.is_some_and(|candidate| candidate.shot_group <= max_open_group);
        if let Some(t_idx) = prev_out_of_reach_idx.filter(|_| !has_preferred_shot) {
            let target = targets[t_idx];
            telemetry.los_probes += 1;
            let los = probe_los(actor.position, actor_y, target);
            let eval = eval_candidate(t_idx, los, &mut telemetry.mlp_evals);
            prev_cand = Some(eval);
            if best
                .as_ref()
                .is_none_or(|b| eval.rank() < b.rank())
            {
                best = Some(eval);
            }
        }

        if !has_preferred_shot && !out_of_reach_buf.is_empty() {
            for entry in &mut out_of_reach_buf {
                let target = targets[entry.2];
                let target_meta = unit_meta[target.id];
                let focus_n = if rules_tuning.focus_fire {
                    focus_counts[target.id]
                } else {
                    0
                };
                let dist_l1 = i64::from(actor.position[0] - target.position[0]).abs()
                    + i64::from(actor.position[1] - target.position[1]).abs();
                let mut base_cost = dist_l1
                    - i64::from(rules_tuning.armed_bonus) * i64::from(target.armed)
                    - i64::from(rules_tuning.mobile_bonus) * i64::from(target.mobile);
                if salvo_hybrid && any_clear_in_reach {
                    base_cost += 200;
                }
                if rules_tuning.focus_fire {
                    if !any_clear_in_reach {
                        base_cost -= tactical_focus_bonus(ml, focus_n);
                    } else {
                        base_cost -= (focus_n.min(2) as i64) * i64::from(rules_tuning.switch_margin);
                    }
                }
                let dmg = i64::from(target_meta.dmg);
                let crip = i64::from(target_meta.legs_lost);
                let finish_w = if salvo_hybrid && any_clear_in_reach {
                    i64::from(ml.wounded_finish_bonus).min(240)
                } else {
                    i64::from(ml.wounded_finish_bonus)
                };
                base_cost -= ((dmg + crip / 2).min(127) * finish_w) / 127;
                entry.0 = base_cost;
            }
            out_of_reach_buf.sort_unstable_by_key(|&(bc, tid, _)| (bc, tid));
            for &(base_cost, target_id, t_idx) in &out_of_reach_buf {
                if let Some(ref b) = best {
                    let lb = base_cost - max_ml_swing;
                    if lb > b.cost {
                        break;
                    }
                    if lb == b.cost && target_id > b.target_id {
                        continue;
                    }
                }
                let target = targets[t_idx];
                telemetry.los_probes += 1;
                let los = probe_los(actor.position, actor_y, target);
                let eval = eval_candidate(t_idx, los, &mut telemetry.mlp_evals);
                if best
                    .as_ref()
                    .is_none_or(|b| eval.rank() < b.rank())
                {
                    best = Some(eval);
                }
            }
        }

        let best = best.expect("nonempty targets");
        let active_discharge = salvo_hybrid && battle.active_discharge(actor.id);
        let reload_rem = battle
            .reload_until(actor.id)
            .unwrap_or(0)
            .saturating_sub(observation.decision_tick);
        // Apply target-retention hysteresis + active charge/burst & aimed-barrel lock.
        let best = match prev_cand {
            Some(old)
                if active_discharge
                    && old.dist <= old.actor_range
                    && (old.los.los_clear || (actor.kind.artillery() && old.los.arc_clear))
                    && old.shot_group <= best.shot_group =>
            {
                old
            }
            Some(old) if old.shot_group == best.shot_group => {
                let aimed_ready = salvo_hybrid
                    && old.shot_group <= 1
                    && reload_rem <= 12
                    && range.tactical_aim_wait(
                        battle,
                        actor.id,
                        actor.position,
                        old.target_pos,
                        observation.decision_tick,
                    ) == 0;
                let finishing_wounded = salvo_hybrid
                    && old.shot_group == 0
                    && unit_meta[old.target_id].dmg >= 12
                    && unit_meta[best.target_id].dmg < unit_meta[old.target_id].dmg;
                let base_margin = i64::from(rules_tuning.switch_margin);
                let margin = base_margin
                    + if aimed_ready { base_margin / 2 } else { 0 }
                    + if finishing_wounded { base_margin } else { 0 };
                if old.cost <= best.cost + margin {
                    old
                } else {
                    best
                }
            }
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
        let siege_fire_before_move = ml.version == SIEGE_FIRE_THEN_MOVE_VERSION
            && actor.kind.artillery()
            && siege_target.is_some_and(|target| target.kind == RangeUnitKind::Base);
        let shield_dome_trapped =
            within_any_standing_shield(range, actor.position, 0)
                && !within_any_standing_shield(range, best.target_pos, 0);
        let clear_shot_now = best.dist <= best.actor_range
            && (best.los.los_clear || (actor.kind.artillery() && best.los.arc_clear))
            && !shield_dome_trapped;
        let hold_fire_line = salvo_hybrid
            && (active_discharge
                || (clear_shot_now && reload_rem < rules_tuning.decision_ticks.saturating_add(12)));
        let fire_before_moving = hold_fire_line
            || ((ml.version == FIRE_THEN_MOVE_VERSION || siege_fire_before_move)
                && best.dist <= best.actor_range
                && (best.los.los_clear || (actor.kind.artillery() && best.los.arc_clear))
                && !within_any_standing_shield(range, actor.position, 0)
                && !within_any_standing_shield(range, best.target_pos, 0)
                && battle
                    .reload_until(actor.id)
                    .is_some_and(|ready| ready <= observation.decision_tick));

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

        let artillery_exit = (matches!(
            ml.version,
            ARTILLERY_SHIELD_EXIT_VERSION | ARTILLERY_STANDOFF_EXIT_VERSION | SALVO_HYBRID_VERSION
        )
            && (actor.kind.artillery() || (salvo_hybrid && can_tactical_reposition))
            && best.dist <= best.actor_range
            && shield_dome_trapped)
            .then(|| {
                if matches!(ml.version, ARTILLERY_STANDOFF_EXIT_VERSION | SALVO_HYBRID_VERSION) {
                    artillery_standoff_waypoint(
                        range, observation, actor, targets[best.target_index],
                    )
                } else {
                    artillery_shield_exit(
                        range, observation.size, actor.position, actor_y,
                        best.target_pos, best.target_y, best.actor_range,
                    )
                }
            })
            .flatten();
        let mut chosen_order = artillery_exit.map(AiOrder::Move);
        let mut retreating = false;
        let mut reason = if artillery_exit.is_some() {
            Reason::Flank
        } else if siege_target.is_some() {
            Reason::Siege
        } else {
            Reason::Ranked
        };

        // 1. Shield / allied cover retreat for wounded or outnumbered units (`out[3]`).
        let ambushed_near_shield = salvo_hybrid
            && cover_damaged
            && actor_meta.shield_nearby >= 96
            && battle.actors.get(actor.id).is_some_and(|a| a.fired == 0);
        let allow_cover = if salvo_hybrid {
            can_tactical_reposition
                && (!hold_fire_line || ambushed_near_shield)
                && if any_clear_in_reach && !ambushed_near_shield {
                    actor_meta.dmg >= 64
                } else {
                    cover_damaged || (outnumbered && allow_undamaged_cover)
                }
        } else {
            cover_damaged || (outnumbered && allow_undamaged_cover && !fire_before_moving)
        };
        if !uncontested_siege
            && chosen_order.is_none()
            && i32::from(best.out[3]) >= ml.cover_threshold
            && !actor_in_shield
            && allow_cover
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
                reason = Reason::Cover;
            }
            if chosen_order.is_none() && (!salvo_hybrid || !any_clear_in_reach || actor_meta.dmg >= 72) {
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
                            reason = Reason::Cover;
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
            && !fire_before_moving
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
                            let kite_clear = if salvo_hybrid && stays_in_reach {
                                let spacing_ok = !allies.iter().any(|o| {
                                    o.id != actor.id && within_euclid_radius(wp, o.position, 64)
                                });
                                if spacing_ok {
                                    telemetry.los_probes += 1;
                                    let wy = ground_top_near(&range.world, wp[0], wp[1], actor_y);
                                    let klos = probe_los(wp, wy, targets[best.target_index]);
                                    klos.los_clear || (actor.kind.artillery() && klos.arc_clear)
                                } else {
                                    false
                                }
                            } else {
                                stays_in_reach
                            };
                            if stays_in_reach && kite_clear {
                                chosen_order = Some(AiOrder::Move(stabilize_wp(wp)));
                                reason = Reason::Kite;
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
        let approach = plans_approach
            && best.feat[1] < 0
            && !any_clear_in_reach
            && !uncontested_siege
            && best.dist <= best.actor_range * 2;
        let flank_signal = i32::from(best.out[2]);
        let close_flank = flank_signal >= ml.flank_threshold
            && best.dist <= (best.actor_range * 85) / 100;
        let early_flank = approach && (ml.version == APPROACH_FLANK_VERSION || flank_signal > 0);
        let flank = needs_los && best.los.block_excess >= 10 && (close_flank || early_flank);
        let spread = approach
            && !needs_los
            && approach_focus_counts.as_ref().unwrap_or(&focus_counts)[best.target_id] > 0;
        if chosen_order.is_none() && can_tactical_reposition && (flank || spread) {
            let mut waypoint_evals = 0;
            let mut score_waypoint = |position: [i32; 2], ground_y, los| {
                if ml.version != LEARNED_FLANK_VERSION && !plans_approach {
                    return 0;
                }
                let prospective = UnitObservation { position, ..**actor };
                let (in_shield, shield_nearby) = shield_features(range, position);
                let prospective_meta = UnitTacticalMeta {
                    ground_y,
                    in_shield,
                    shield_nearby,
                    ..actor_meta
                };
                let mut allies_near = 1;
                ally_local_grid.for_each_near(position[0], position[1], |index| {
                    let index = index as usize;
                    if index != actor_idx && within_euclid_radius(position, allies[index].position, 900) {
                        allies_near += 1;
                    }
                });
                let mut enemies_near = 0;
                enemy_local_grid.for_each_near(position[0], position[1], |index| {
                    if within_euclid_radius(position, targets[index as usize].position, 900) {
                        enemies_near += 1;
                    }
                });
                let target = targets[best.target_index];
                let features = build_target_features_cached(
                    &prospective,
                    prospective_meta,
                    target,
                    unit_meta[target.id],
                    los,
                    focus_counts[target.id],
                    allies_near,
                    enemies_near,
                    own_base,
                    radii.defend,
                );
                waypoint_evals += 1;
                ml.eval_target(&features)[0]
            };
            let waypoint = if flank {
                pick_flank_waypoint_offsets(
                    &range.world,
                    observation.size,
                    actor.position,
                    actor_y,
                    actor_muzzle_off,
                    best.target_pos,
                    best.target_y,
                    target_aim_off(best.target_id),
                    best.los,
                    ml.kite_step,
                    &mut telemetry.los_probes,
                    score_waypoint,
                )
            } else {
                let score_approach = |position: [i32; 2], ground_y, los| {
                    let mut nearby = 0;
                    ally_local_grid.for_each_near(position[0], position[1], |index| {
                        let index = index as usize;
                        if index != actor_idx
                            && (within_euclid_radius(position, allies[index].position, ml.kite_step / 2)
                            || approach_destinations[index].is_some_and(|destination| {
                                within_euclid_radius(position, destination, ml.kite_step)
                            }))
                        {
                            nearby += 1;
                        }
                    });
                    i32::from(score_waypoint(position, ground_y, los))
                        - nearby * (ml.flank_threshold / 2)
                };
                pick_open_approach_waypoint(
                    &range.world,
                    observation.size,
                    actor.position,
                    actor_y,
                    actor_muzzle_off,
                    best.target_pos,
                    best.target_y,
                    target_aim_off(best.target_id),
                    ml.kite_step,
                    actor.kind.artillery(),
                    (ml.flank_threshold / 16).max(1),
                    score_approach,
                    &mut telemetry.los_probes,
                )
            };
            if let Some(wp) = waypoint {
                chosen_order = Some(AiOrder::Move(stabilize_wp(wp)));
                reason = Reason::Flank;
            }
            telemetry.mlp_evals += waypoint_evals;
        }

        if approach {
            approach_destinations[actor_idx] = match chosen_order {
                Some(AiOrder::Move(position)) => Some(position),
                None => Some(direct_approach_point(
                    observation.size,
                    actor.position,
                    best.target_pos,
                    ml.kite_step,
                )),
                _ => None,
            };
        }

        let order = chosen_order.unwrap_or(AiOrder::Attack(best.target_id));
        if rules_with_moves
            && matches!(order, AiOrder::Move(_))
            && ((reason == Reason::Flank && needs_los)
                || (reason == Reason::Kite && best.feat[19] > 8))
        {
            rules_move_proposals.push((actor.id, best.target_id, order));
        }
        trace::finish(&mut trace, actor_trace, order, Some(best.target_id), reason);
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

    if rules_with_moves {
        let proposed_trace = trace.as_deref_mut().map(std::mem::take);
        let mut baseline = rules.decide_traced(observation, trace.as_deref_mut());
        for decision in &mut baseline {
            let Some(&(_, target, order)) = rules_move_proposals
                .iter()
                .find(|&&(actor, _, _)| actor == decision.actor)
            else {
                continue;
            };
            if decision.order != AiOrder::Attack(target) {
                continue;
            }
            decision.order = order;
            if let (Some(model), Some(standard)) = (&proposed_trace, trace.as_deref_mut()) {
                let source = model.actors.iter().find(|actor| actor.actor == decision.actor);
                let recorded = standard.actors.iter_mut().find(|actor| actor.actor == decision.actor);
                if let (Some(source), Some(recorded)) = (source, recorded) {
                    *recorded = source.clone();
                }
            }
        }
        decisions = baseline;
    }
    if prioritize_contact {
        decisions.sort_unstable_by_key(|decision| decision.actor);
        if let Some(side) = &mut trace {
            side.actors.sort_unstable_by_key(|actor| actor.actor);
        }
    }
    telemetry.decisions = decisions.len();
    (decisions, telemetry)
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
    if ml.version == SALVO_HYBRID_VERSION {
        if !in_reach && any_clear_in_reach {
            cost += 200;
        }
        if blocked && in_reach {
            // Graduated terrain-occlusion cost: tiny 1..=3 voxel parapet/crest grazes cost less
            // than `switch_margin`, preventing turret thrashing across bridge posts or ridge crests,
            // while tall walls (`block_excess >= 16`) carry full `los_block_penalty`.
            let ex = i64::from(los.block_excess.clamp(1, 32));
            let pen = if ex <= 3 {
                ex * 20
            } else {
                60 + ((ex - 3) * i64::from(ml.los_block_penalty)) / 24
            };
            cost += pen;
        }
        if shielded_from_outside && in_reach {
            cost += 420;
        }
    } else if blocked && in_reach {
        cost += i64::from(ml.los_block_penalty);
    }

    // Intra-tick focus-fire coordination (gated on `rules_tuning.focus_fire`):
    // - When `actor` has a clear firing solution (`in_reach && !blocked`) OR when ALL enemies are
    //   currently behind cover/out of reach (`!any_clear_in_reach`), apply full `ml.focus_bonus`
    //   so the squad converges around cover and executes synchronized focus fire.
    // - When `actor` ALREADY has an unobstructed enemy in weapon reach (`any_clear_in_reach`) while
    //   `target` is wall-occluded or out of reach, cap focus bias to `switch_margin` so units never
    //   ignore an exposed threat in their own lane to chase behind a canyon wall.
    if rules_tuning.focus_fire {
        if ml.version == SALVO_HYBRID_VERSION && any_clear_in_reach {
            let focus_n = allies_focusing.min(2) as i64;
            cost -= focus_n * i64::from(rules_tuning.switch_margin);
        } else if (in_reach && !blocked) || !any_clear_in_reach {
            cost -= tactical_focus_bonus(ml, allies_focusing);
        } else {
            let focus_n = allies_focusing.min(2) as i64;
            cost -= focus_n * i64::from(rules_tuning.switch_margin);
        }
    }

    // Wounded / leg-crippled target finishing bonus.
    let dmg = i64::from(target_meta.dmg);
    let crip = i64::from(target_meta.legs_lost);
    let finish_weight = if ml.version == SALVO_HYBRID_VERSION && any_clear_in_reach {
        i64::from(ml.wounded_finish_bonus).min(240)
    } else {
        i64::from(ml.wounded_finish_bonus)
    };
    cost -= ((dmg + crip / 2).min(127) * finish_weight) / 127;

    // Learned `TargetHead` `out[0]` (`[-127..=127]`, higher = more desirable -> lower cost).
    let raw_ml = model_bonus(ml, ml_attack_util);
    let ml_delta = if ml.version == SALVO_HYBRID_VERSION && any_clear_in_reach {
        let cap = i64::from(rules_tuning.switch_margin) * 3 / 2;
        raw_ml.clamp(-cap, cap)
    } else {
        raw_ml
    };
    cost - ml_delta
}

fn tactical_focus_bonus(ml: &Tuning, allies_focusing: usize) -> i64 {
    let count = allies_focusing.min(3) as i64;
    let bonus = i64::from(ml.focus_bonus);
    if matches!(ml.version, DISTRIBUTED_FOCUS_VERSION | SALVO_HYBRID_VERSION) && count > 1 {
        bonus + (count - 1) * bonus / 4
    } else {
        count * bonus
    }
}

fn model_bonus(ml: &Tuning, attack_utility: i8) -> i64 {
    (i64::from(attack_utility) * i64::from(ml.target_weight_milli) * 16) / (127 * 10)
}

/// Anchored close-contact Hybrid policy (`SALVO_HYBRID_VERSION` + `BattleAiMode::Hybrid`):
/// keeps `ai::Rules` deterministic lane pairing, guard, emplacement, and siege invariants as the
/// close-range anchor, applying `TargetHead` (`INT8 SCReLU`) + 3D muzzle-to-torso LOS + `ADR-040`
/// shield geometry strictly where `Rules` is structurally blind.
#[allow(clippy::too_many_arguments)]
fn decide_anchored_contact_hybrid(
    range: &BlastRange,
    battle: &Battle,
    rules: &ai::Rules<'_>,
    rules_tuning: &RulesTuning,
    radii: &Radii,
    observation: &Observation,
    controlled_allied: bool,
    ml: &Tuning,
    allies: &[&UnitObservation],
    targets: &[&UnitObservation],
    shared_meta: Option<&[UnitTacticalMeta]>,
    mut trace: Option<&mut SideTrace>,
) -> (Vec<Decision>, TacticalTelemetry) {
    let mut decisions = rules.decide_traced(observation, trace.as_deref_mut());
    let mut telemetry = TacticalTelemetry {
        decisions: decisions.len(),
        ..TacticalTelemetry::default()
    };
    if decisions.is_empty() {
        return (decisions, telemetry);
    }

    let owned_meta;
    let unit_meta: &[UnitTacticalMeta] = if let Some(meta) = shared_meta {
        meta
    } else {
        owned_meta = precompute_unit_tactical_meta(range, observation);
        &owned_meta
    };

    let max_id = observation
        .units
        .iter()
        .map(|u| u.id + 1)
        .max()
        .unwrap_or(0)
        .max(range.units.len());
    let mut obs_by_id: Vec<Option<&UnitObservation>> = vec![None; max_id];
    for u in &observation.units {
        if u.id < obs_by_id.len() {
            obs_by_id[u.id] = Some(u);
        }
    }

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

    let mut committed_targets = vec![0usize; max_id];
    for a in allies {
        if let Some(tid) = a.ordered_target.filter(|&tid| tid < committed_targets.len()) {
            committed_targets[tid] += 1;
        }
    }

    let update_trace = |trace: &mut Option<&mut SideTrace>,
                        actor_id: usize,
                        order: AiOrder,
                        ranked_target: Option<usize>,
                        reason: Reason| {
        if let Some(side) = trace.as_deref_mut() {
            if let Some(rec) = side.actors.iter_mut().find(|a| a.actor == actor_id) {
                rec.order = order;
                rec.ranked_target = ranked_target;
                rec.reason = reason;
                rec.retained = ranked_target.is_some() && rec.previous == ranked_target;
            }
        }
    };

    for idx in 0..decisions.len() {
        let actor_id = decisions[idx].actor;
        let AiOrder::Attack(rules_tid) = decisions[idx].order else {
            continue;
        };
        let Some(actor) = obs_by_id.get(actor_id).copied().flatten() else {
            continue;
        };
        let Some(rules_target) = obs_by_id.get(rules_tid).copied().flatten() else {
            continue;
        };
        if !actor.can_reposition {
            continue;
        }
        let actor_meta = unit_meta[actor.id];
        let rules_target_meta = unit_meta[rules_tid];
        let probe_los = |from_xz: [i32; 2], from_ground_y: i32, target: &UnitObservation| -> TerrainLos {
            let t_meta = unit_meta[target.id];
            terrain_los_endpoints(
                &range.world,
                from_xz,
                from_ground_y + actor_meta.muzzle_offset,
                target.position,
                t_meta.ground_y + t_meta.aim_offset,
            )
        };

        telemetry.pairs_considered += 1;
        telemetry.los_probes += 1;
        let rules_los = probe_los(actor.position, actor_meta.ground_y, rules_target);
        let active_discharge = battle.active_discharge(actor.id);
        let reload_rem = battle
            .reload_until(actor.id)
            .unwrap_or(0)
            .saturating_sub(observation.decision_tick);

        // 1. Artillery trapped inside a standing shield dome (`ADR-040`): step outside to fire!
        if actor.kind.artillery()
            && actor.in_weapon_reach(rules_target)
            && within_any_standing_shield(range, actor.position, 0)
            && !within_any_standing_shield(range, rules_target.position, 0)
        {
            if let Some(wp) = artillery_standoff_waypoint(range, observation, actor, rules_target) {
                let order = AiOrder::Move(wp);
                decisions[idx].order = order;
                update_trace(&mut trace, actor.id, order, Some(rules_tid), Reason::Flank);
                continue;
            }
        }

        let local_counts = |pos: [i32; 2]| -> (usize, usize) {
            let la = allies
                .iter()
                .filter(|o| within_euclid_radius(pos, o.position, 900))
                .count();
            let le = targets
                .iter()
                .filter(|e| e.armed && within_euclid_radius(pos, e.position, 900))
                .count();
            (la, le)
        };

        let can_tactical_reposition =
            !matches!(actor.kind, RangeUnitKind::Spider | RangeUnitKind::Commander);

        // 2. Active weapon charge / burst lock: never abort an active shot on a valid target.
        if active_discharge {
            if let Some(prev_tid) = actor.ordered_target.filter(|&id| id != rules_tid) {
                if let Some(prev_target) = obs_by_id.get(prev_tid).copied().flatten() {
                    if prev_target.alive && prev_target.armed && actor.in_weapon_reach(prev_target) {
                        telemetry.los_probes += 1;
                        let plos = probe_los(actor.position, actor_meta.ground_y, prev_target);
                        let pclear = plos.los_clear || (actor.kind.artillery() && plos.arc_clear);
                        let pshield = shot_crosses_standing_shield(
                            range,
                            actor.position,
                            prev_target.position,
                            actor.kind.artillery() && plos.arc_clear && !plos.los_clear,
                            Some(range.allied(actor.id)),
                        );
                        if pclear && !pshield {
                            let order = AiOrder::Attack(prev_tid);
                            decisions[idx].order = order;
                            update_trace(&mut trace, actor.id, order, Some(prev_tid), Reason::Ranked);
                            continue;
                        }
                    }
                }
            }
            continue;
        }

        // Commander keeps `Rules` lane target to avoid diagonal crossfire trades.
        if actor.kind == RangeUnitKind::Commander {
            continue;
        }
        let sieging_base = rules_target.kind == RangeUnitKind::Base;

        let rules_clear = rules_los.los_clear || (actor.kind.artillery() && rules_los.arc_clear);
        let rules_crosses_shield = !sieging_base
            && shot_crosses_standing_shield(
                range,
                actor.position,
                rules_target.position,
                actor.kind.artillery() && rules_los.arc_clear && !rules_los.los_clear,
                Some(range.allied(actor.id)),
            );
        let rules_l1 = (i64::from(actor.position[0] - rules_target.position[0])).abs()
            + (i64::from(actor.position[1] - rules_target.position[1])).abs();

        // 4. Check if a wounded neighbor or unshielded/unblocked alternative is strictly better.
        let check_wounded_neighbor = !sieging_base
            && rules_clear
            && !rules_crosses_shield
            && rules_target_meta.dmg < 16
            && targets.iter().any(|alt| {
                alt.id != rules_tid
                    && alt.armed
                    && actor.in_weapon_reach(alt)
                    && unit_meta[alt.id].dmg >= 24
                    && ((i64::from(actor.position[0] - alt.position[0])).abs()
                        + (i64::from(actor.position[1] - alt.position[1])).abs())
                        <= rules_l1 + 90
            });
        let wall_blocked =
            !rules_clear && rules_los.block_excess >= 16 && actor.in_weapon_reach(rules_target);

        if rules_crosses_shield || wall_blocked || check_wounded_neighbor {
            let (la, le) = local_counts(actor.position);
            let max_extra_l1 = if rules_crosses_shield {
                420
            } else if wall_blocked {
                if actor.kind == RangeUnitKind::Strider {
                    100
                } else {
                    260
                }
            } else {
                90
            };
            let mut any_clear_for_actor = rules_clear;
            let mut best_alt: Option<(i64, usize)> = None;

            if !sieging_base {
                for alt in targets {
                    if !alt.armed || alt.id == rules_tid || !actor.in_weapon_reach(alt) {
                        continue;
                    }
                    telemetry.pairs_considered += 1;
                    let alt_l1 = (i64::from(actor.position[0] - alt.position[0])).abs()
                        + (i64::from(actor.position[1] - alt.position[1])).abs();
                    telemetry.los_probes += 1;
                    let alos = probe_los(actor.position, actor_meta.ground_y, alt);
                    let aclear = alos.los_clear || (actor.kind.artillery() && alos.arc_clear);
                    if aclear {
                        any_clear_for_actor = true;
                    }
                    if !aclear || alt_l1 > rules_l1 + max_extra_l1 {
                        continue;
                    }
                    if check_wounded_neighbor
                        && !rules_crosses_shield
                        && !wall_blocked
                        && unit_meta[alt.id].dmg < 24
                    {
                        continue;
                    }
                    let ashield = shot_crosses_standing_shield(
                        range,
                        actor.position,
                        alt.position,
                        actor.kind.artillery() && alos.arc_clear && !alos.los_clear,
                        Some(range.allied(actor.id)),
                    );
                    if ashield {
                        continue;
                    }
                    let alt_meta = unit_meta[alt.id];
                    let feat = build_target_features_cached(
                        actor,
                        actor_meta,
                        alt,
                        alt_meta,
                        alos,
                        committed_targets[alt.id],
                        la,
                        le,
                        own_base,
                        radii.defend,
                    );
                    telemetry.mlp_evals += 1;
                    let out = ml.eval_target(&feat);
                    let score = alt_l1
                        - ((i64::from(alt_meta.dmg) * 240) / 127)
                        - (committed_targets[alt.id].min(2) as i64)
                            * i64::from(rules_tuning.switch_margin)
                        - model_bonus(ml, out[0]).clamp(-120, 120);
                    if best_alt.is_none_or(|(bs, bid)| (score, alt.id) < (bs, bid)) {
                        best_alt = Some((score, alt.id));
                    }
                }
            }

            if let Some((alt_score, alt_id)) = best_alt {
                let switch_ok = if rules_crosses_shield || wall_blocked {
                    true
                } else {
                    let r_feat = build_target_features_cached(
                        actor,
                        actor_meta,
                        rules_target,
                        rules_target_meta,
                        rules_los,
                        committed_targets[rules_tid],
                        la,
                        le,
                        own_base,
                        radii.defend,
                    );
                    telemetry.mlp_evals += 1;
                    let r_out = ml.eval_target(&r_feat);
                    let r_score = rules_l1
                        - ((i64::from(rules_target_meta.dmg) * 240) / 127)
                        - (committed_targets[rules_tid].min(2) as i64)
                            * i64::from(rules_tuning.switch_margin)
                        - model_bonus(ml, r_out[0]).clamp(-120, 120);
                    alt_score + 20 < r_score
                };
                if switch_ok {
                    if committed_targets[rules_tid] > 0 {
                        committed_targets[rules_tid] -= 1;
                    }
                    committed_targets[alt_id] += 1;
                    let order = AiOrder::Attack(alt_id);
                    decisions[idx].order = order;
                    update_trace(&mut trace, actor.id, order, Some(alt_id), Reason::Ranked);
                }
            }

            // 5. Sidestep around blocking rock only for base siege or blocked artillery
            //    (frontline brawlers keep `Order::Attack` so pathfinding + turret tracking never pause!).
            if matches!(decisions[idx].order, AiOrder::Attack(tid) if tid == rules_tid)
                && wall_blocked
                && !any_clear_for_actor
                && can_tactical_reposition
                && (sieging_base || actor.kind.artillery())
            {
                let (la, le) = local_counts(actor.position);
                let r_feat = build_target_features_cached(
                    actor,
                    actor_meta,
                    rules_target,
                    rules_target_meta,
                    rules_los,
                    committed_targets[rules_tid],
                    la,
                    le,
                    own_base,
                    radii.defend,
                );
                telemetry.mlp_evals += 1;
                let r_out = ml.eval_target(&r_feat);
                if i32::from(r_out[2]) >= ml.flank_threshold {
                    let mut wp_evals = 0usize;
                    let score_wp = |position: [i32; 2], ground_y, los| {
                        let prospective = UnitObservation { position, ..*actor };
                        let (in_shield, shield_nearby) = shield_features(range, position);
                        let p_meta = UnitTacticalMeta {
                            ground_y,
                            in_shield,
                            shield_nearby,
                            ..actor_meta
                        };
                        let (pla, ple) = local_counts(position);
                        let f = build_target_features_cached(
                            &prospective,
                            p_meta,
                            rules_target,
                            rules_target_meta,
                            los,
                            committed_targets[rules_tid],
                            pla,
                            ple,
                            own_base,
                            radii.defend,
                        );
                        wp_evals += 1;
                        ml.eval_target(&f)[0]
                    };
                    if let Some(wp) = pick_flank_waypoint_offsets(
                        &range.world,
                        observation.size,
                        actor.position,
                        actor_meta.ground_y,
                        actor_meta.muzzle_offset,
                        rules_target.position,
                        rules_target_meta.ground_y,
                        rules_target_meta.aim_offset,
                        rules_los,
                        ml.kite_step,
                        &mut telemetry.los_probes,
                        score_wp,
                    ) {
                        telemetry.mlp_evals += wp_evals;
                        let order = AiOrder::Move(wp);
                        decisions[idx].order = order;
                        update_trace(&mut trace, actor.id, order, Some(rules_tid), Reason::Flank);
                    } else {
                        telemetry.mlp_evals += wp_evals;
                    }
                }
            }
        }

        // 6. Safe standing shield dome cover when heavily damaged during reload or ambushed unfired.
        if let AiOrder::Attack(chosen_tid) = decisions[idx].order {
            if can_tactical_reposition && actor_meta.in_shield <= 0 && !range.shields.is_empty() {
                if let Some(chosen_target) = obs_by_id.get(chosen_tid).copied().flatten() {
                    let ambushed_near_shield = actor_meta.dmg >= 32
                        && actor_meta.shield_nearby >= 96
                        && battle.actors.get(actor.id).is_some_and(|a| a.fired == 0);
                    let reload_cover = actor_meta.dmg >= 72
                        && !active_discharge
                        && reload_rem >= rules_tuning.decision_ticks.saturating_add(12);
                    if (ambushed_near_shield || reload_cover)
                        && chosen_target.kind != RangeUnitKind::Base
                    {
                        let chosen_los = if chosen_tid == rules_tid {
                            rules_los
                        } else {
                            telemetry.los_probes += 1;
                            probe_los(actor.position, actor_meta.ground_y, chosen_target)
                        };
                        let (la, le) = local_counts(actor.position);
                        let feat = build_target_features_cached(
                            actor,
                            actor_meta,
                            chosen_target,
                            unit_meta[chosen_tid],
                            chosen_los,
                            committed_targets[chosen_tid],
                            la,
                            le,
                            own_base,
                            radii.defend,
                        );
                        telemetry.mlp_evals += 1;
                        let out = ml.eval_target(&feat);
                        if i32::from(out[3]) >= ml.cover_threshold || ambushed_near_shield {
                            let closest_threat = targets
                                .iter()
                                .filter(|e| e.armed)
                                .map(|e| (e.position, dist_euclid(actor.position, e.position)))
                                .min_by_key(|&(_, d)| d);
                            if let Some(shield_wp) = nearest_safe_cover_shield(
                                range,
                                observation.size,
                                actor.position,
                                actor_meta.ground_y,
                                closest_threat,
                                380,
                            ) {
                                let order = AiOrder::Move(shield_wp);
                                decisions[idx].order = order;
                                update_trace(
                                    &mut trace,
                                    actor.id,
                                    order,
                                    Some(chosen_tid),
                                    Reason::Cover,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // Populate `ModelScore` diagnostics on traced candidates when Laboratory inspector tracing is active.
    if let Some(side) = trace {
        for actor_trace in &mut side.actors {
            let Some(actor) = obs_by_id.get(actor_trace.actor).copied().flatten() else {
                continue;
            };
            let actor_meta = unit_meta[actor.id];
            let la = allies
                .iter()
                .filter(|o| within_euclid_radius(actor.position, o.position, 900))
                .count();
            let le = targets
                .iter()
                .filter(|e| e.armed && within_euclid_radius(actor.position, e.position, 900))
                .count();
            for cand in &mut actor_trace.candidates {
                if cand.model.is_some() {
                    continue;
                }
                let Some(target) = obs_by_id.get(cand.target).copied().flatten() else {
                    continue;
                };
                let t_meta = unit_meta[target.id];
                telemetry.los_probes += 1;
                let los = terrain_los_endpoints(
                    &range.world,
                    actor.position,
                    actor_meta.ground_y + actor_meta.muzzle_offset,
                    target.position,
                    t_meta.ground_y + t_meta.aim_offset,
                );
                let feat = build_target_features_cached(
                    actor,
                    actor_meta,
                    target,
                    t_meta,
                    los,
                    committed_targets.get(target.id).copied().unwrap_or(0),
                    la,
                    le,
                    own_base,
                    radii.defend,
                );
                telemetry.mlp_evals += 1;
                let out = ml.eval_target(&feat);
                cand.model = Some(ModelScore {
                    los,
                    inputs: feat,
                    outputs: out,
                    cost_delta: -model_bonus(ml, out[0]).clamp(-120, 120),
                });
            }
        }
    }

    (decisions, telemetry)
}
