//! Side-relative observations for the native skirmish training arenas.
use modding::range::RangeUnitKind;
use sim_core::{
    battle_ai_ml::{dist_euclid, terrain_los_features, unit_hull_loss},
    blast::{ai::{Observation, UnitObservation}, BlastRange},
};
use std::io;

pub(super) const TEAM_SLOTS: usize = 10;
pub(super) const SCALE: u16 = 1000;
pub(super) const GLOBAL_FIELDS: [&str; 7] = [
    "elapsed", "own_alive", "opponent_alive", "own_armed", "opponent_armed",
    "own_damage", "opponent_damage",
];
pub(super) const UNIT_FIELDS: [&str; 22] = [
    "present", "alive", "armed", "mobile", "can_reposition", "damage",
    "forward", "height", "across", "has_destination", "destination_forward", "destination_across",
    "target_slot", "opponent_in_range", "open_shot", "nearest_threat_distance", "inside_shield",
    "tank", "artillery", "commander", "spider", "strider",
];
pub(super) const FEATURE_COUNT: usize = GLOBAL_FIELDS.len() + 2 * TEAM_SLOTS * UNIT_FIELDS.len();

const DAMAGE: usize = 5;
const FORWARD: usize = 6;
const ACROSS: usize = 8;
const HAS_DESTINATION: usize = 9;
const DESTINATION_FORWARD: usize = 10;
const DESTINATION_ACROSS: usize = 11;
type UnitRow = [u16; UNIT_FIELDS.len()];

fn scaled(value: u64, extent: u64) -> u16 {
    let extent = extent.max(1);
    (value.min(extent) * u64::from(SCALE) / extent) as u16
}

fn flag(value: bool) -> u16 {
    u16::from(value) * SCALE
}

fn unit_row(
    world: &BlastRange, unit: &UnitObservation, foes: &[&UnitObservation], size: [u32; 3],
) -> UnitRow {
    let body = &world.units[unit.id];
    let coordinate = |value: i32, dimension: u32| scaled(value.max(0) as u64, u64::from(dimension));
    let [x, z] = unit.position;
    let height = body.motion.pos[1].to_int_trunc();
    let destination = body.motion.destination.filter(|_| unit.alive);
    let aim = unit.ordered_target.filter(|_| unit.alive).and_then(|id| {
        foes.iter().position(|foe| foe.id == id && foe.alive)
    });
    let mut in_range = false;
    let mut open_shot = false;
    let mut nearest_threat = None;
    if unit.alive {
        for foe in foes.iter().copied().filter(|foe| foe.alive) {
            if foe.armed {
                let distance = dist_euclid(unit.position, foe.position) as u64;
                nearest_threat = Some(nearest_threat.map_or(distance, |best: u64| best.min(distance)));
            }
            if unit.armed && !open_shot && unit.in_weapon_reach(foe) {
                in_range = true;
                let foe_height = world.units[foe.id].motion.pos[1].to_int_trunc();
                let lane = terrain_los_features(&world.world, unit.position, height, foe.position, foe_height);
                open_shot = lane.los_clear || (unit.kind.artillery() && lane.arc_clear);
            }
        }
    }
    let covered = unit.alive && world.shields.iter().any(|shield| {
        shield.standing() && dist_euclid(unit.position, [shield.at[0], shield.at[2]]) <= i64::from(shield.radius)
    });
    let (lost, total) = unit_hull_loss(body);
    let distance_limit = dist_euclid([0, 0], [size[0] as i32, size[2] as i32]) as u64;
    use RangeUnitKind::{Artillery, Commander, Spider, Strider, Tank};
    [
        SCALE, flag(unit.alive), flag(unit.alive && unit.armed), flag(unit.alive && unit.mobile),
        flag(unit.alive && unit.can_reposition), scaled(lost as u64, total as u64),
        coordinate(x, size[0]), coordinate(height, size[1]), coordinate(z, size[2]),
        flag(destination.is_some()),
        destination.map_or(0, |[x, _]| coordinate(x, size[0])),
        destination.map_or(0, |[_, z]| coordinate(z, size[2])),
        aim.map_or(0, |index| scaled(index as u64 + 1, TEAM_SLOTS as u64)),
        flag(in_range), flag(open_shot), nearest_threat.map_or(SCALE, |distance| scaled(distance, distance_limit)),
        flag(covered), flag(unit.kind == Tank), flag(unit.kind == Artillery), flag(unit.kind == Commander),
        flag(unit.kind == Spider), flag(unit.kind == Strider),
    ]
}

pub(super) fn encode(
    world: &BlastRange, observation: &Observation, start: u32, horizon: u32,
) -> io::Result<[[u16; FEATURE_COUNT]; 2]> {
    let teams: [Vec<_>; 2] = [true, false].map(|allied| {
        observation.units.iter().filter(|unit| unit.allied == allied).collect()
    });
    if teams.iter().any(|team| team.len() > TEAM_SLOTS) {
        return Err(io::Error::other("arena exceeds the roster observation's team size"));
    }
    let rows = [0, 1].map(|side| {
        teams[side].iter().map(|unit| unit_row(world, unit, &teams[1 - side], observation.size))
            .collect::<Vec<_>>()
    });
    let alive = teams.each_ref().map(|team| {
        scaled(team.iter().filter(|unit| unit.alive).count() as u64, TEAM_SLOTS as u64)
    });
    let armed = teams.each_ref().map(|team| {
        scaled(team.iter().filter(|unit| unit.alive && unit.armed).count() as u64, TEAM_SLOTS as u64)
    });
    let damage = rows.each_ref().map(|rows| {
        (rows.iter().map(|row| u32::from(row[DAMAGE])).sum::<u32>() / rows.len().max(1) as u32) as u16
    });
    let elapsed = scaled(u64::from(observation.observed_tick.saturating_sub(start)), u64::from(horizon));

    Ok([0, 1].map(|side| {
        let opponent = 1 - side;
        let mut features = [0; FEATURE_COUNT];
        features[..GLOBAL_FIELDS.len()].copy_from_slice(&[
            elapsed, alive[side], alive[opponent], armed[side], armed[opponent], damage[side], damage[opponent],
        ]);
        for (block, team) in [side, opponent].into_iter().enumerate() {
            for (slot, &source) in rows[team].iter().enumerate() {
                let mut row = source;
                if side == 1 {
                    row[FORWARD] = SCALE - row[FORWARD];
                    row[ACROSS] = SCALE - row[ACROSS];
                    if row[HAS_DESTINATION] != 0 {
                        row[DESTINATION_FORWARD] = SCALE - row[DESTINATION_FORWARD];
                        row[DESTINATION_ACROSS] = SCALE - row[DESTINATION_ACROSS];
                    }
                }
                let offset = GLOBAL_FIELDS.len() + (block * TEAM_SLOTS + slot) * UNIT_FIELDS.len();
                features[offset..offset + UNIT_FIELDS.len()].copy_from_slice(&row);
            }
        }
        features
    }))
}
