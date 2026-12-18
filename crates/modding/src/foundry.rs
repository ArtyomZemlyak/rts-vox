//! Portable JSON schema and validator for foundry unit bodies (`body.json`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::range::RangeUnitKind;

const MAX_FRAMES: usize = 64;
const MAX_MEMBERS: usize = 255;
const MAX_NAME_LEN: usize = 64;
const MAX_GRID_CELLS: usize = 4 * 1024 * 1024;
const MAX_TOTAL_CELLS: usize = 8 * 1024 * 1024;
const MAX_PINS: usize = 4096;
const MAX_RETENTION: usize = 64;
const MAX_DRIVE: usize = 8;
const MAX_BARRELS: usize = 8;
const MAX_RECORDS: usize = 16_384;
const MAX_LEGS: usize = 32;
const MAX_ATTACH_PADS: u8 = 16;
const MAX_ATTACH_FACES: u8 = 16;
const MAX_SUPPORTS: u8 = 4;
const MAX_PHASE: u8 = 100;
const MAX_COORD: i16 = 16_383;
const TURN: i32 = 1 << 16;

const ROLE_MIN: u8 = 1;
const ROLE_CORE: u8 = 2;
const ROLE_MAX: u8 = 5;
const MAT_MIN: u8 = 1;
const MAT_MAX: u8 = 14;
const AIR_OWNER: u8 = u8::MAX;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    pub kind: String,
    pub mm: u16,
    pub core: [u8; 4],
    pub split: u8,
    pub fuel: Option<[u8; 3]>,
    pub wheel_radius: u8,
    pub rear_trailer: bool,
    pub frames: Vec<Grid>,
    pub legs: Vec<Limb>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grid {
    pub size: [u8; 3],
    pub cells: String,
    pub owners: String,
    pub names: Vec<String>,
    pub pins: Vec<([u8; 3], u8)>,
    pub retention: Vec<(String, String, u16)>,
    pub drive: Vec<String>,
    pub release: bool,
    pub barrels: Vec<([u8; 3], [u8; 3], u8)>,
    pub attach: Option<Attachment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub at: [i16; 3],
    pub pivot: [u8; 3],
    pub parent: u8,
    pub rot: [i32; 3],
    pub turret: bool,
    pub carrier: u8,
    pub pads: u8,
    pub faces: u8,
    pub hold: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limb {
    pub hip: [i16; 3],
    pub knee: [i16; 3],
    pub ankle: [i16; 3],
    pub thigh: u8,
    pub shin: u8,
    pub foot: Option<u8>,
    pub support: u8,
    pub knee_ball: Option<u8>,
    pub ankle_ball: Option<u8>,
    pub phase: u8,
}

pub fn decode(hex: &str) -> Result<Vec<u8>, String> {
    let bytes = hex.as_bytes();
    if bytes.len() % 2 != 0 {
        return Err(format!("odd hex length {}", bytes.len()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        let hi = hex_nibble(pair[0])
            .ok_or_else(|| format!("invalid hex byte at offset {}", i * 2))?;
        let lo = hex_nibble(pair[1])
            .ok_or_else(|| format!("invalid hex byte at offset {}", i * 2 + 1))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub fn parse(kind: RangeUnitKind, text: &str) -> Result<Body, String> {
    let body: Body = serde_json::from_str(text).map_err(|e| e.to_string())?;
    validate(kind, &body)?;
    Ok(body)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn cell_index(size: [u8; 3], x: u8, y: u8, z: u8) -> usize {
    (usize::from(z) * usize::from(size[1]) + usize::from(y)) * usize::from(size[0])
        + usize::from(x)
}

fn check_coord_tuple(label: &str, coords: [i16; 3]) -> Result<(), String> {
    for c in coords {
        if !(-MAX_COORD..=MAX_COORD).contains(&c) {
            return Err(format!("{label} coordinate {c} out of safe range"));
        }
    }
    Ok(())
}

fn validate(kind: RangeUnitKind, body: &Body) -> Result<(), String> {
    let expected_kind = format!("{kind:?}");
    if body.kind != expected_kind {
        return Err(format!(
            "kind mismatch: expected '{expected_kind}', got '{}'",
            body.kind
        ));
    }
    if body.mm == 0 {
        return Err("mm must be >= 1".into());
    }
    if body.wheel_radius > 0 && body.rear_trailer {
        return Err("wheel_radius > 0 cannot be combined with rear_trailer".into());
    }
    if body.frames.is_empty() || body.frames.len() > MAX_FRAMES {
        return Err(format!(
            "frame count {} out of range 1..={MAX_FRAMES}",
            body.frames.len()
        ));
    }

    let mut all_names: BTreeSet<&str> = BTreeSet::new();
    let mut total_cells: usize = 0;
    let mut total_drive: usize = 0;
    let mut total_records: usize = 0;
    let mut root_cells: Vec<u8> = Vec::new();

    for (frame_idx, grid) in body.frames.iter().enumerate() {
        let [nx, ny, nz] = grid.size;
        if nx == 0 || ny == 0 || nz == 0 {
            return Err(format!(
                "frame {frame_idx}: zero dimension in {:?}",
                grid.size
            ));
        }
        let volume = usize::from(nx) * usize::from(ny) * usize::from(nz);
        if volume > MAX_GRID_CELLS {
            return Err(format!(
                "frame {frame_idx}: cell volume {volume} exceeds cap {MAX_GRID_CELLS}"
            ));
        }
        total_cells = total_cells
            .checked_add(volume)
            .ok_or_else(|| "total cell volume overflow".to_string())?;
        if total_cells > MAX_TOTAL_CELLS {
            return Err(format!(
                "total cell volume {total_cells} exceeds cap {MAX_TOTAL_CELLS}"
            ));
        }

        if grid.names.is_empty() || grid.names.len() > MAX_MEMBERS {
            return Err(format!(
                "frame {frame_idx}: member count {} out of range 1..={MAX_MEMBERS}",
                grid.names.len()
            ));
        }
        let mut local_names: BTreeMap<&str, u8> = BTreeMap::new();
        for (m_idx, name) in grid.names.iter().enumerate() {
            if !valid_name(name) {
                return Err(format!("frame {frame_idx}: invalid member name '{name}'"));
            }
            if !all_names.insert(name.as_str()) {
                return Err(format!("frame {frame_idx}: duplicate member name '{name}'"));
            }
            local_names.insert(name.as_str(), m_idx as u8);
        }

        if grid.release && (frame_idx != 0 || grid.names.len() < 2) {
            return Err(format!(
                "frame {frame_idx}: release is only valid on a multi-member root"
            ));
        }

        if grid.cells.len() != volume * 2 {
            return Err(format!(
                "frame {frame_idx}: cells hex length {} does not match volume {}",
                grid.cells.len(),
                volume
            ));
        }
        let cells = decode(&grid.cells)
            .map_err(|e| format!("frame {frame_idx}: invalid cells hex: {e}"))?;

        let mut live_count: usize = 0;
        for (cell_idx, &b) in cells.iter().enumerate() {
            if b == 0 {
                continue;
            }
            let role = b & 0x0f;
            let mat = b >> 4;
            if !(ROLE_MIN..=ROLE_MAX).contains(&role) {
                return Err(format!(
                    "frame {frame_idx}: invalid role {role} at cell {cell_idx}"
                ));
            }
            if !(MAT_MIN..=MAT_MAX).contains(&mat) {
                return Err(format!(
                    "frame {frame_idx}: invalid material {mat} at cell {cell_idx}"
                ));
            }
            live_count += 1;
        }
        if live_count == 0 {
            return Err(format!("frame {frame_idx}: grid has no live cells"));
        }

        if grid.owners.len() != live_count * 2 {
            return Err(format!(
                "frame {frame_idx}: owners hex length {} does not match live cells {live_count}",
                grid.owners.len()
            ));
        }
        let owners = decode(&grid.owners)
            .map_err(|e| format!("frame {frame_idx}: invalid owners hex: {e}"))?;

        let mut owner_map = vec![AIR_OWNER; volume];
        let mut member_counts = vec![0usize; grid.names.len()];
        let mut live_cursor = 0usize;
        for (i, &b) in cells.iter().enumerate() {
            if b == 0 {
                continue;
            }
            let owner = owners[live_cursor];
            live_cursor += 1;
            let owner_idx = usize::from(owner);
            if owner_idx >= grid.names.len() {
                return Err(format!(
                    "frame {frame_idx}: owner index {owner} out of range 0..{}",
                    grid.names.len()
                ));
            }
            owner_map[i] = owner;
            member_counts[owner_idx] += 1;
        }
        for (m_idx, &count) in member_counts.iter().enumerate() {
            if count == 0 {
                return Err(format!(
                    "frame {frame_idx}: member '{}' owns no live cells",
                    grid.names[m_idx]
                ));
            }
        }

        if grid.pins.len() > MAX_PINS {
            return Err(format!(
                "frame {frame_idx}: pin count {} exceeds cap {MAX_PINS}",
                grid.pins.len()
            ));
        }
        let mut pin_set: BTreeSet<([u8; 3], u8)> = BTreeSet::new();
        let mut pair_pins: BTreeMap<(u8, u8), usize> = BTreeMap::new();
        for &(pos, axis) in &grid.pins {
            if axis >= 3 {
                return Err(format!("frame {frame_idx}: pin axis {axis} out of range"));
            }
            let axis_idx = usize::from(axis);
            for a in 0..3 {
                if pos[a] >= grid.size[a] {
                    return Err(format!(
                        "frame {frame_idx}: pin cell {pos:?} out of bounds {:?}",
                        grid.size
                    ));
                }
            }
            if usize::from(pos[axis_idx]) + 1 >= usize::from(grid.size[axis_idx]) {
                return Err(format!(
                    "frame {frame_idx}: pin neighbor for {pos:?} axis {axis} out of bounds"
                ));
            }
            if !pin_set.insert((pos, axis)) {
                return Err(format!("frame {frame_idx}: duplicate pin ({pos:?}, {axis})"));
            }
            let mut next = pos;
            next[axis_idx] += 1;
            let owner_a = owner_map[cell_index(grid.size, pos[0], pos[1], pos[2])];
            let owner_b = owner_map[cell_index(grid.size, next[0], next[1], next[2])];
            if owner_a == AIR_OWNER || owner_b == AIR_OWNER {
                return Err(format!(
                    "frame {frame_idx}: pin ({pos:?}, {axis}) touches air"
                ));
            }
            if owner_a == owner_b {
                return Err(format!(
                    "frame {frame_idx}: pin ({pos:?}, {axis}) joins member to itself"
                ));
            }
            let pair = if owner_a < owner_b {
                (owner_a, owner_b)
            } else {
                (owner_b, owner_a)
            };
            *pair_pins.entry(pair).or_insert(0) += 1;
        }

        if grid.retention.len() > MAX_RETENTION {
            return Err(format!(
                "frame {frame_idx}: retention count {} exceeds cap {MAX_RETENTION}",
                grid.retention.len()
            ));
        }
        let mut ret_pairs: BTreeSet<(u8, u8)> = BTreeSet::new();
        for (parent, child, min_hold) in &grid.retention {
            if *min_hold == 0 {
                return Err(format!(
                    "frame {frame_idx}: retention min_hold must be >= 1"
                ));
            }
            if parent == child {
                return Err(format!("frame {frame_idx}: self-retention on '{parent}'"));
            }
            let Some(&p_idx) = local_names.get(parent.as_str()) else {
                return Err(format!(
                    "frame {frame_idx}: unknown retention parent '{parent}'"
                ));
            };
            let Some(&c_idx) = local_names.get(child.as_str()) else {
                return Err(format!(
                    "frame {frame_idx}: unknown retention child '{child}'"
                ));
            };
            let pair = if p_idx < c_idx {
                (p_idx, c_idx)
            } else {
                (c_idx, p_idx)
            };
            if !ret_pairs.insert(pair) {
                return Err(format!(
                    "frame {frame_idx}: duplicate retention pair ('{parent}', '{child}')"
                ));
            }
            let available = pair_pins.get(&pair).copied().unwrap_or(0);
            if usize::from(*min_hold) > available {
                return Err(format!(
                    "frame {frame_idx}: retention min_hold {min_hold} exceeds {available} pins between '{parent}' and '{child}'"
                ));
            }
        }

        if grid.drive.len() > MAX_DRIVE {
            return Err(format!(
                "frame {frame_idx}: drive count {} exceeds cap {MAX_DRIVE}",
                grid.drive.len()
            ));
        }
        let mut drive_seen: BTreeSet<&str> = BTreeSet::new();
        for member in &grid.drive {
            if !local_names.contains_key(member.as_str()) {
                return Err(format!("frame {frame_idx}: unknown drive member '{member}'"));
            }
            if !drive_seen.insert(member.as_str()) {
                return Err(format!(
                    "frame {frame_idx}: duplicate drive member '{member}'"
                ));
            }
        }
        total_drive += grid.drive.len();
        if total_drive > MAX_DRIVE {
            return Err(format!(
                "total drive members {total_drive} exceeds cap {MAX_DRIVE}"
            ));
        }

        if grid.barrels.len() > MAX_BARRELS {
            return Err(format!(
                "frame {frame_idx}: barrel count {} exceeds cap {MAX_BARRELS}",
                grid.barrels.len()
            ));
        }
        let mut barrel_set: BTreeSet<([u8; 3], [u8; 3], u8)> = BTreeSet::new();
        for &(lo, hi, axis) in &grid.barrels {
            if axis >= 3 {
                return Err(format!("frame {frame_idx}: barrel axis {axis} out of range"));
            }
            for a in 0..3 {
                if lo[a] >= hi[a] || hi[a] > grid.size[a] {
                    return Err(format!(
                        "frame {frame_idx}: barrel box {lo:?}..{hi:?} out of bounds {:?}",
                        grid.size
                    ));
                }
            }
            if !barrel_set.insert((lo, hi, axis)) {
                return Err(format!(
                    "frame {frame_idx}: duplicate barrel ({lo:?}, {hi:?}, {axis})"
                ));
            }
        }

        total_records +=
            grid.pins.len() + grid.retention.len() + grid.barrels.len() + grid.drive.len();
        if total_records > MAX_RECORDS {
            return Err(format!(
                "total structural records {total_records} exceeds cap {MAX_RECORDS}"
            ));
        }

        if frame_idx == 0 {
            if grid.attach.is_some() {
                return Err("root frame 0 must have attach = null".into());
            }
            root_cells = cells;
        } else {
            let Some(att) = &grid.attach else {
                return Err(format!("frame {frame_idx}: non-root frame requires attach"));
            };
            validate_attachment(frame_idx, grid.size, att, body.frames.len())?;
        }
    }

    validate_carrier_chains(&body.frames)?;

    let root_size = body.frames[0].size;
    validate_core(root_size, &root_cells, body.core)?;

    if body.split != 0 && body.split >= root_size[1] {
        return Err(format!(
            "split plane {} out of root height 0..{}",
            body.split, root_size[1]
        ));
    }

    if let Some(fuel) = body.fuel {
        for a in 0..3 {
            if fuel[a] >= root_size[a] {
                return Err(format!(
                    "fuel cell {fuel:?} out of root bounds {root_size:?}"
                ));
            }
        }
    }

    validate_legs(&body.legs, body.frames.len())?;
    Ok(())
}

fn validate_attachment(
    frame_idx: usize,
    size: [u8; 3],
    att: &Attachment,
    frame_count: usize,
) -> Result<(), String> {
    let parent_idx = usize::from(att.parent);
    if parent_idx >= frame_idx {
        return Err(format!(
            "frame {frame_idx}: attach parent {} must reference a prior frame",
            att.parent
        ));
    }
    let carrier_idx = usize::from(att.carrier);
    if carrier_idx >= frame_count {
        return Err(format!(
            "frame {frame_idx}: attach carrier {} out of frame range 0..{frame_count}",
            att.carrier
        ));
    }
    if carrier_idx == frame_idx {
        return Err(format!(
            "frame {frame_idx}: attach carrier {} cannot reference self",
            att.carrier
        ));
    }
    check_coord_tuple(&format!("frame {frame_idx}: attach at"), att.at)?;
    for a in 0..3 {
        if att.pivot[a] > size[a] {
            return Err(format!(
                "frame {frame_idx}: attach pivot {:?} out of bounds 0..={size:?}",
                att.pivot
            ));
        }
    }
    for r in att.rot {
        if !(-TURN..=TURN).contains(&r) {
            return Err(format!(
                "frame {frame_idx}: attach rot {r} out of range -{TURN}..={TURN}"
            ));
        }
    }
    if att.pads == 0 || att.pads > MAX_ATTACH_PADS {
        return Err(format!(
            "frame {frame_idx}: attach pads {} out of range 1..={MAX_ATTACH_PADS}",
            att.pads
        ));
    }
    if att.faces == 0 || att.faces > MAX_ATTACH_FACES {
        return Err(format!(
            "frame {frame_idx}: attach faces {} out of range 1..={MAX_ATTACH_FACES}",
            att.faces
        ));
    }
    if att.hold == Some(0) {
        return Err(format!("frame {frame_idx}: attach hold must be >= 1"));
    }
    Ok(())
}

fn validate_carrier_chains(frames: &[Grid]) -> Result<(), String> {
    // 0 = unvisited, 1 = visiting, 2 = verified acyclic to root 0.
    let mut state = [0u8; MAX_FRAMES];
    let mut path = [0usize; MAX_FRAMES];
    state[0] = 2;
    for start in 1..frames.len() {
        if state[start] == 2 {
            continue;
        }
        let mut cur = start;
        let mut path_len = 0usize;
        while state[cur] == 0 {
            state[cur] = 1;
            path[path_len] = cur;
            path_len += 1;
            let Some(att) = frames[cur].attach.as_ref() else {
                return Err(format!("frame {cur}: non-root frame requires attach"));
            };
            let next = usize::from(att.carrier);
            if next >= frames.len() {
                return Err(format!(
                    "frame {cur}: attach carrier {} out of frame range 0..{}",
                    att.carrier,
                    frames.len()
                ));
            }
            cur = next;
        }
        if state[cur] == 1 {
            return Err(format!(
                "frame {start}: attach carrier chain contains a cycle through frame {cur}"
            ));
        }
        for &node in &path[..path_len] {
            state[node] = 2;
        }
    }
    Ok(())
}

fn validate_core(root_size: [u8; 3], root_cells: &[u8], core: [u8; 4]) -> Result<(), String> {
    let [cx, cy, cz, side] = core;
    if side == 0 {
        return Err("core side must be >= 1".into());
    }
    let cx = usize::from(cx);
    let cy = usize::from(cy);
    let cz = usize::from(cz);
    let side = usize::from(side);
    if cx + side > usize::from(root_size[0])
        || cy + side > usize::from(root_size[1])
        || cz + side > usize::from(root_size[2])
    {
        return Err(format!(
            "core box {core:?} out of root bounds {root_size:?}"
        ));
    }
    let mut has_core = false;
    for z in cz..cz + side {
        for y in cy..cy + side {
            for x in cx..cx + side {
                let b = root_cells[cell_index(root_size, x as u8, y as u8, z as u8)];
                if b != 0 && (b & 0x0f) == ROLE_CORE {
                    has_core = true;
                }
            }
        }
    }
    if !has_core {
        return Err(format!("core box {core:?} contains no core cell"));
    }
    Ok(())
}

fn validate_legs(legs: &[Limb], frame_count: usize) -> Result<(), String> {
    if legs.len() > MAX_LEGS {
        return Err(format!(
            "leg count {} exceeds cap {MAX_LEGS}",
            legs.len()
        ));
    }
    let mut used = [false; MAX_FRAMES];
    for (leg_idx, leg) in legs.iter().enumerate() {
        check_coord_tuple(&format!("leg {leg_idx}: hip"), leg.hip)?;
        check_coord_tuple(&format!("leg {leg_idx}: knee"), leg.knee)?;
        check_coord_tuple(&format!("leg {leg_idx}: ankle"), leg.ankle)?;
        if leg.hip == leg.knee || leg.knee == leg.ankle || leg.hip == leg.ankle {
            return Err(format!("leg {leg_idx}: degenerate joint coordinates"));
        }
        if leg.support >= MAX_SUPPORTS {
            return Err(format!(
                "leg {leg_idx}: support {} out of range 0..{MAX_SUPPORTS}",
                leg.support
            ));
        }
        if leg.phase >= MAX_PHASE {
            return Err(format!(
                "leg {leg_idx}: phase {} out of range 0..{MAX_PHASE}",
                leg.phase
            ));
        }
        claim_leg_frame(leg_idx, "thigh", leg.thigh, frame_count, &mut used)?;
        claim_leg_frame(leg_idx, "shin", leg.shin, frame_count, &mut used)?;
        if let Some(foot) = leg.foot {
            claim_leg_frame(leg_idx, "foot", foot, frame_count, &mut used)?;
        }
        if let Some(knee_ball) = leg.knee_ball {
            claim_leg_frame(leg_idx, "knee_ball", knee_ball, frame_count, &mut used)?;
        }
        if let Some(ankle_ball) = leg.ankle_ball {
            claim_leg_frame(leg_idx, "ankle_ball", ankle_ball, frame_count, &mut used)?;
        }
    }
    Ok(())
}

fn claim_leg_frame(
    leg_idx: usize,
    slot: &str,
    frame_id: u8,
    frame_count: usize,
    used: &mut [bool; MAX_FRAMES],
) -> Result<(), String> {
    if frame_id == 0 {
        return Err(format!(
            "leg {leg_idx}: {slot} frame ID must be >= 1 (0 is root)"
        ));
    }
    let idx = usize::from(frame_id);
    if idx >= frame_count {
        return Err(format!(
            "leg {leg_idx}: {slot} frame ID {frame_id} out of range 1..{frame_count}"
        ));
    }
    if used[idx] {
        return Err(format!(
            "leg {leg_idx}: {slot} reuses frame ID {frame_id}"
        ));
    }
    used[idx] = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use serde_json::{json, Value};

    use super::*;

    fn encode_hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    const fn cell(mat: u8, role: u8) -> u8 {
        (mat << 4) | role
    }

    fn grid_from_voxels(size: [u8; 3], voxels: &[([u8; 3], u8, u8)]) -> (String, String) {
        let volume = usize::from(size[0]) * usize::from(size[1]) * usize::from(size[2]);
        let mut cells = vec![0u8; volume];
        let mut owner_grid = vec![AIR_OWNER; volume];
        for &([x, y, z], byte, owner) in voxels {
            let idx = cell_index(size, x, y, z);
            cells[idx] = byte;
            owner_grid[idx] = owner;
        }
        let mut owners = Vec::new();
        for (i, &b) in cells.iter().enumerate() {
            if b != 0 {
                owners.push(owner_grid[i]);
            }
        }
        (encode_hex(&cells), encode_hex(&owners))
    }

    fn tank_json() -> Value {
        let root_size = [3, 3, 3];
        let root_voxels = [
            ([0, 0, 0], cell(4, 1), 1),
            ([1, 0, 0], cell(4, 1), 1),
            ([2, 0, 0], cell(4, 1), 1),
            ([0, 0, 1], cell(6, 3), 0),
            ([1, 0, 1], cell(5, 2), 0),
            ([2, 0, 1], cell(1, 1), 0),
            ([0, 0, 2], cell(4, 1), 2),
            ([1, 0, 2], cell(4, 1), 2),
            ([2, 0, 2], cell(4, 1), 2),
            ([1, 1, 1], cell(1, 1), 0),
            ([1, 2, 1], cell(3, 5), 0),
        ];
        let (root_cells, root_owners) = grid_from_voxels(root_size, &root_voxels);

        let gun_size = [2, 1, 1];
        let (gun_cells, gun_owners) = grid_from_voxels(
            gun_size,
            &[([0, 0, 0], cell(2, 4), 0), ([1, 0, 0], cell(2, 4), 0)],
        );

        let muzzle_size = [1, 1, 1];
        let (muzzle_cells, muzzle_owners) =
            grid_from_voxels(muzzle_size, &[([0, 0, 0], cell(2, 4), 0)]);

        json!({
            "kind": "Tank",
            "mm": 150,
            "core": [1, 0, 1, 1],
            "split": 2,
            "fuel": [0, 0, 1],
            "wheel_radius": 0,
            "rear_trailer": false,
            "frames": [
                {
                    "size": root_size,
                    "cells": root_cells,
                    "owners": root_owners,
                    "names": ["hull", "track_l", "track_r"],
                    "pins": [
                        [[0, 0, 0], 2],
                        [[1, 0, 0], 2],
                        [[0, 0, 1], 2],
                        [[1, 0, 1], 2]
                    ],
                    "retention": [
                        ["hull", "track_l", 2],
                        ["hull", "track_r", 1]
                    ],
                    "drive": ["track_l", "track_r"],
                    "release": true,
                    "barrels": [],
                    "attach": null
                },
                {
                    "size": gun_size,
                    "cells": gun_cells,
                    "owners": gun_owners,
                    "names": ["cannon"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [[[0, 0, 0], [2, 1, 1], 0]],
                    "attach": {
                        "at": [2, 2, 1],
                        "pivot": [0, 0, 0],
                        "parent": 0,
                        "rot": [0, 0, 0],
                        "turret": true,
                        "carrier": 0,
                        "pads": 1,
                        "faces": 4,
                        "hold": 2
                    }
                },
                {
                    "size": muzzle_size,
                    "cells": muzzle_cells,
                    "owners": muzzle_owners,
                    "names": ["muzzle"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": {
                        "at": [2, 0, 0],
                        "pivot": [1, 1, 1],
                        "parent": 1,
                        "rot": [0, 16384, -8192],
                        "turret": true,
                        "carrier": 0,
                        "pads": 1,
                        "faces": 1,
                        "hold": null
                    }
                }
            ],
            "legs": []
        })
    }

    fn spider_json() -> Value {
        let (root_cells, root_owners) =
            grid_from_voxels([1, 1, 1], &[([0, 0, 0], cell(5, 2), 0)]);
        let (seg2_cells, seg2_owners) = grid_from_voxels(
            [2, 1, 1],
            &[([0, 0, 0], cell(1, 1), 0), ([1, 0, 0], cell(1, 1), 0)],
        );
        let (seg1_cells, seg1_owners) =
            grid_from_voxels([1, 1, 1], &[([0, 0, 0], cell(6, 1), 0)]);

        let limb_frame = |name: &str, size: [u8; 3], cells: &str, owners: &str, parent: u8| {
            json!({
                "size": size,
                "cells": cells,
                "owners": owners,
                "names": [name],
                "pins": [],
                "retention": [],
                "drive": [],
                "release": false,
                "barrels": [],
                "attach": {
                    "at": [1, 0, 0],
                    "pivot": [0, 0, 0],
                    "parent": parent,
                    "rot": [0, 0, 0],
                    "turret": false,
                    "carrier": 0,
                    "pads": 1,
                    "faces": 2,
                    "hold": 1
                }
            })
        };

        json!({
            "kind": "Spider",
            "mm": 120,
            "core": [0, 0, 0, 1],
            "split": 0,
            "fuel": null,
            "wheel_radius": 0,
            "rear_trailer": false,
            "frames": [
                {
                    "size": [1, 1, 1],
                    "cells": root_cells,
                    "owners": root_owners,
                    "names": ["chassis"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": null
                },
                limb_frame("leg0_thigh", [2, 1, 1], &seg2_cells, &seg2_owners, 0),
                limb_frame("leg0_shin", [2, 1, 1], &seg2_cells, &seg2_owners, 1),
                limb_frame("leg0_foot", [1, 1, 1], &seg1_cells, &seg1_owners, 2),
                limb_frame("leg0_knee", [1, 1, 1], &seg1_cells, &seg1_owners, 1),
                limb_frame("leg0_ankle", [1, 1, 1], &seg1_cells, &seg1_owners, 2)
            ],
            "legs": [
                {
                    "hip": [1, 0, 1],
                    "knee": [3, 1, 2],
                    "ankle": [4, -2, 3],
                    "thigh": 1,
                    "shin": 2,
                    "foot": 3,
                    "support": 0,
                    "knee_ball": 4,
                    "ankle_ball": 5,
                    "phase": 25
                }
            ]
        })
    }

    #[test]
    fn decode_handles_valid_and_invalid_hex() {
        assert_eq!(decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode("001aFFe4").unwrap(), vec![0x00, 0x1a, 0xff, 0xe4]);
        assert!(decode("1").is_err());
        assert!(decode("1g").is_err());
        assert!(decode("zz").is_err());
        assert!(decode(" 0").is_err());
    }

    #[test]
    fn parses_real_tank_and_spider_examples() {
        let tank = parse(RangeUnitKind::Tank, &tank_json().to_string()).unwrap();
        assert_eq!(tank.frames.len(), 3);
        assert_eq!(tank.split, 2);
        assert_eq!(tank.frames[1].barrels.len(), 1);
        assert_eq!(tank.frames[2].attach.as_ref().unwrap().pivot, [1, 1, 1]);

        let spider = parse(RangeUnitKind::Spider, &spider_json().to_string()).unwrap();
        assert_eq!(spider.legs.len(), 1);
        assert_eq!(spider.legs[0].thigh, 1);
        assert_eq!(spider.legs[0].foot, Some(3));
    }

    #[test]
    fn allows_legitimate_small_and_large_mm_and_trailer() {
        for mm in [1u16, 20, 50, 150, 2500, 10_000, u16::MAX] {
            let mut wheeled = tank_json();
            wheeled["kind"] = json!("Crawler");
            wheeled["mm"] = json!(mm);
            wheeled["wheel_radius"] = json!(4);
            wheeled["rear_trailer"] = json!(false);
            assert!(parse(RangeUnitKind::Crawler, &wheeled.to_string()).is_ok());

            let mut trailer = tank_json();
            trailer["kind"] = json!("Crawler");
            trailer["mm"] = json!(mm);
            trailer["wheel_radius"] = json!(0);
            trailer["rear_trailer"] = json!(true);
            assert!(parse(RangeUnitKind::Crawler, &trailer.to_string()).is_ok());
        }
    }

    #[test]
    fn enforces_frame_cap_at_64() {
        let mut v = tank_json();
        v["frames"] = json!([{
            "size": [1, 1, 1],
            "cells": "52",
            "owners": "00",
            "names": ["f0"],
            "pins": [],
            "retention": [],
            "drive": [],
            "release": false,
            "barrels": [],
            "attach": null
        }]);
        v["core"] = json!([0, 0, 0, 1]);
        v["split"] = json!(0);
        v["fuel"] = json!(null);

        for i in 1..64 {
            v["frames"].as_array_mut().unwrap().push(json!({
                "size": [1, 1, 1],
                "cells": "11",
                "owners": "00",
                "names": [format!("f{i}")],
                "pins": [],
                "retention": [],
                "drive": [],
                "release": false,
                "barrels": [],
                "attach": {
                    "at": [0, 0, 0],
                    "pivot": [1, 0, 1],
                    "parent": 0,
                    "rot": [0, 0, 0],
                    "turret": false,
                    "carrier": 0,
                    "pads": 1,
                    "faces": 1,
                    "hold": null
                }
            }));
        }
        assert!(parse(RangeUnitKind::Tank, &v.to_string()).is_ok());

        v["frames"].as_array_mut().unwrap().push(json!({
            "size": [1, 1, 1],
            "cells": "11",
            "owners": "00",
            "names": ["f64"],
            "pins": [],
            "retention": [],
            "drive": [],
            "release": false,
            "barrels": [],
            "attach": {
                "at": [0, 0, 0],
                "pivot": [0, 0, 0],
                "parent": 0,
                "rot": [0, 0, 0],
                "turret": false,
                "carrier": 0,
                "pads": 1,
                "faces": 1,
                "hold": null
            }
        }));
        assert!(parse(RangeUnitKind::Tank, &v.to_string()).is_err());
    }

    #[test]
    fn rejects_schema_kind_and_top_level_violations() {
        let base = tank_json();
        assert!(parse(RangeUnitKind::Spider, &base.to_string()).is_err());

        let mut extra = base.clone();
        extra["unknown"] = json!(1);
        assert!(parse(RangeUnitKind::Tank, &extra.to_string()).is_err());

        let mut zero_mm = base.clone();
        zero_mm["mm"] = json!(0);
        assert!(parse(RangeUnitKind::Tank, &zero_mm.to_string()).is_err());

        let mut bad_split = base.clone();
        bad_split["split"] = json!(3);
        assert!(parse(RangeUnitKind::Tank, &bad_split.to_string()).is_err());

        let mut bad_fuel = base.clone();
        bad_fuel["fuel"] = json!([0, 3, 0]);
        assert!(parse(RangeUnitKind::Tank, &bad_fuel.to_string()).is_err());

        let mut zero_core_side = base.clone();
        zero_core_side["core"] = json!([1, 0, 1, 0]);
        assert!(parse(RangeUnitKind::Tank, &zero_core_side.to_string()).is_err());

        let mut oob_core = base.clone();
        oob_core["core"] = json!([2, 0, 1, 2]);
        assert!(parse(RangeUnitKind::Tank, &oob_core.to_string()).is_err());

        let mut non_core_box = base.clone();
        non_core_box["core"] = json!([0, 0, 0, 1]);
        assert!(parse(RangeUnitKind::Tank, &non_core_box.to_string()).is_err());

        let mut wheeled_trailer = base.clone();
        wheeled_trailer["wheel_radius"] = json!(4);
        wheeled_trailer["rear_trailer"] = json!(true);
        assert!(parse(RangeUnitKind::Tank, &wheeled_trailer.to_string()).is_err());
    }

    #[test]
    fn rejects_bad_cells_owners_pins_retention_drive_and_barrels() {
        let base = tank_json();

        let mut zero_dim = base.clone();
        zero_dim["frames"][1]["size"] = json!([2, 0, 1]);
        assert!(parse(RangeUnitKind::Tank, &zero_dim.to_string()).is_err());

        let mut bad_role = base.clone();
        bad_role["frames"][2]["cells"] = json!("16");
        assert!(parse(RangeUnitKind::Tank, &bad_role.to_string()).is_err());

        let mut bad_mat = base.clone();
        bad_mat["frames"][2]["cells"] = json!("f1");
        assert!(parse(RangeUnitKind::Tank, &bad_mat.to_string()).is_err());

        let mut zero_mat = base.clone();
        zero_mat["frames"][2]["cells"] = json!("01");
        assert!(parse(RangeUnitKind::Tank, &zero_mat.to_string()).is_err());

        let mut all_air = base.clone();
        all_air["frames"][2]["cells"] = json!("00");
        all_air["frames"][2]["owners"] = json!("");
        assert!(parse(RangeUnitKind::Tank, &all_air.to_string()).is_err());

        let mut bad_owner_len = base.clone();
        bad_owner_len["frames"][2]["owners"] = json!("0000");
        assert!(parse(RangeUnitKind::Tank, &bad_owner_len.to_string()).is_err());

        let mut bad_owner_idx = base.clone();
        bad_owner_idx["frames"][2]["owners"] = json!("01");
        assert!(parse(RangeUnitKind::Tank, &bad_owner_idx.to_string()).is_err());

        let mut unused_member = base.clone();
        unused_member["frames"][2]["names"] = json!(["muzzle", "ghost"]);
        assert!(parse(RangeUnitKind::Tank, &unused_member.to_string()).is_err());

        let mut dup_name = base.clone();
        dup_name["frames"][2]["names"] = json!(["hull"]);
        assert!(parse(RangeUnitKind::Tank, &dup_name.to_string()).is_err());

        let mut pin_axis = base.clone();
        pin_axis["frames"][0]["pins"] = json!([[[0, 0, 0], 3]]);
        assert!(parse(RangeUnitKind::Tank, &pin_axis.to_string()).is_err());

        let mut pin_oob = base.clone();
        pin_oob["frames"][0]["pins"] = json!([[[2, 0, 0], 0]]);
        assert!(parse(RangeUnitKind::Tank, &pin_oob.to_string()).is_err());

        let mut pin_air = base.clone();
        pin_air["frames"][0]["pins"] = json!([[[0, 1, 0], 0]]);
        assert!(parse(RangeUnitKind::Tank, &pin_air.to_string()).is_err());

        let mut pin_self = base.clone();
        pin_self["frames"][0]["pins"] = json!([[[0, 0, 0], 0]]);
        assert!(parse(RangeUnitKind::Tank, &pin_self.to_string()).is_err());

        let mut ret_zero = base.clone();
        ret_zero["frames"][0]["retention"] = json!([["hull", "track_l", 0]]);
        assert!(parse(RangeUnitKind::Tank, &ret_zero.to_string()).is_err());

        let mut ret_too_high = base.clone();
        ret_too_high["frames"][0]["retention"] = json!([["hull", "track_l", 3]]);
        assert!(parse(RangeUnitKind::Tank, &ret_too_high.to_string()).is_err());

        let mut ret_dup = base.clone();
        ret_dup["frames"][0]["retention"] = json!([["hull", "track_l", 1], ["track_l", "hull", 1]]);
        assert!(parse(RangeUnitKind::Tank, &ret_dup.to_string()).is_err());

        let mut bad_drive = base.clone();
        bad_drive["frames"][0]["drive"] = json!(["missing"]);
        assert!(parse(RangeUnitKind::Tank, &bad_drive.to_string()).is_err());

        let mut bad_release = base.clone();
        bad_release["frames"][1]["release"] = json!(true);
        assert!(parse(RangeUnitKind::Tank, &bad_release.to_string()).is_err());

        let mut bad_barrel = base.clone();
        bad_barrel["frames"][1]["barrels"] = json!([[[1, 0, 0], [1, 1, 1], 0]]);
        assert!(parse(RangeUnitKind::Tank, &bad_barrel.to_string()).is_err());

        let mut oob_barrel = base.clone();
        oob_barrel["frames"][1]["barrels"] = json!([[[0, 0, 0], [3, 1, 1], 0]]);
        assert!(parse(RangeUnitKind::Tank, &oob_barrel.to_string()).is_err());
    }

    #[test]
    fn rejects_bad_attachments_and_prior_carrier_indices() {
        let base = tank_json();

        let mut root_attach = base.clone();
        root_attach["frames"][0]["attach"] = base["frames"][1]["attach"].clone();
        assert!(parse(RangeUnitKind::Tank, &root_attach.to_string()).is_err());

        let mut missing_attach = base.clone();
        missing_attach["frames"][1]["attach"] = json!(null);
        assert!(parse(RangeUnitKind::Tank, &missing_attach.to_string()).is_err());

        let mut self_parent = base.clone();
        self_parent["frames"][1]["attach"]["parent"] = json!(1);
        assert!(parse(RangeUnitKind::Tank, &self_parent.to_string()).is_err());

        let mut forward_parent = base.clone();
        forward_parent["frames"][1]["attach"]["parent"] = json!(2);
        assert!(parse(RangeUnitKind::Tank, &forward_parent.to_string()).is_err());

        // Carrier is a physical frame ID (not a parent member index).
        let mut valid_frame_carrier = base.clone();
        valid_frame_carrier["frames"][2]["attach"]["carrier"] = json!(1);
        assert!(parse(RangeUnitKind::Tank, &valid_frame_carrier.to_string()).is_ok());

        let mut self_carrier = base.clone();
        self_carrier["frames"][2]["attach"]["carrier"] = json!(2);
        assert!(parse(RangeUnitKind::Tank, &self_carrier.to_string()).is_err());

        let mut oob_carrier = base.clone();
        oob_carrier["frames"][2]["attach"]["carrier"] = json!(3);
        assert!(parse(RangeUnitKind::Tank, &oob_carrier.to_string()).is_err());

        let mut cyclic_carrier = base.clone();
        cyclic_carrier["frames"][1]["attach"]["carrier"] = json!(2);
        cyclic_carrier["frames"][2]["attach"]["carrier"] = json!(1);
        assert!(parse(RangeUnitKind::Tank, &cyclic_carrier.to_string()).is_err());

        // Even though root frame 0 has 3 members, a 2-frame body only has frame IDs 0..2.
        let mut member_index_carrier = base.clone();
        member_index_carrier["frames"].as_array_mut().unwrap().pop();
        member_index_carrier["frames"][1]["attach"]["carrier"] = json!(2);
        assert!(parse(RangeUnitKind::Tank, &member_index_carrier.to_string()).is_err());

        let mut oob_pivot = base.clone();
        oob_pivot["frames"][2]["attach"]["pivot"] = json!([2, 0, 0]);
        assert!(parse(RangeUnitKind::Tank, &oob_pivot.to_string()).is_err());

        let mut bad_at = base.clone();
        bad_at["frames"][1]["attach"]["at"] = json!([i16::MIN, 0, 0]);
        assert!(parse(RangeUnitKind::Tank, &bad_at.to_string()).is_err());

        let mut bad_rot = base.clone();
        bad_rot["frames"][1]["attach"]["rot"] = json!([0, TURN + 1, 0]);
        assert!(parse(RangeUnitKind::Tank, &bad_rot.to_string()).is_err());

        let mut zero_pads = base.clone();
        zero_pads["frames"][1]["attach"]["pads"] = json!(0);
        assert!(parse(RangeUnitKind::Tank, &zero_pads.to_string()).is_err());

        let mut max_pads = base.clone();
        max_pads["frames"][1]["attach"]["pads"] = json!(MAX_ATTACH_PADS);
        assert!(parse(RangeUnitKind::Tank, &max_pads.to_string()).is_ok());

        let mut too_many_pads = base.clone();
        too_many_pads["frames"][1]["attach"]["pads"] = json!(MAX_ATTACH_PADS + 1);
        assert!(parse(RangeUnitKind::Tank, &too_many_pads.to_string()).is_err());

        let mut zero_faces = base.clone();
        zero_faces["frames"][1]["attach"]["faces"] = json!(0);
        assert!(parse(RangeUnitKind::Tank, &zero_faces.to_string()).is_err());

        let mut max_faces = base.clone();
        max_faces["frames"][1]["attach"]["faces"] = json!(MAX_ATTACH_FACES);
        assert!(parse(RangeUnitKind::Tank, &max_faces.to_string()).is_ok());

        let mut too_many_faces = base.clone();
        too_many_faces["frames"][1]["attach"]["faces"] = json!(MAX_ATTACH_FACES + 1);
        assert!(parse(RangeUnitKind::Tank, &too_many_faces.to_string()).is_err());

        let mut zero_hold = base.clone();
        zero_hold["frames"][1]["attach"]["hold"] = json!(0);
        assert!(parse(RangeUnitKind::Tank, &zero_hold.to_string()).is_err());
    }

    #[test]
    fn rejects_bad_legs_and_zero_frame_ids() {
        let base = spider_json();

        for field in ["thigh", "shin", "foot", "knee_ball", "ankle_ball"] {
            let mut zero_id = base.clone();
            zero_id["legs"][0][field] = json!(0);
            assert!(
                parse(RangeUnitKind::Spider, &zero_id.to_string()).is_err(),
                "expected zero {field} to fail"
            );

            let mut oob_id = base.clone();
            oob_id["legs"][0][field] = json!(6);
            assert!(
                parse(RangeUnitKind::Spider, &oob_id.to_string()).is_err(),
                "expected oob {field} to fail"
            );
        }

        let mut dup_frame = base.clone();
        dup_frame["legs"][0]["shin"] = json!(1);
        assert!(parse(RangeUnitKind::Spider, &dup_frame.to_string()).is_err());

        let mut bad_support = base.clone();
        bad_support["legs"][0]["support"] = json!(4);
        assert!(parse(RangeUnitKind::Spider, &bad_support.to_string()).is_err());

        let mut bad_phase = base.clone();
        bad_phase["legs"][0]["phase"] = json!(100);
        assert!(parse(RangeUnitKind::Spider, &bad_phase.to_string()).is_err());

        let mut degen_leg = base.clone();
        degen_leg["legs"][0]["knee"] = degen_leg["legs"][0]["hip"].clone();
        assert!(parse(RangeUnitKind::Spider, &degen_leg.to_string()).is_err());

        let mut bad_hip = base.clone();
        bad_hip["legs"][0]["hip"] = json!([0, i16::MIN, 0]);
        assert!(parse(RangeUnitKind::Spider, &bad_hip.to_string()).is_err());
    }

    #[test]
    fn accepts_forward_acyclic_carriers_and_walker04_frame_layout() {
        // Root has only 1 member, proving carrier=2 is a frame ID rather than a member index.
        let mut body = json!({
            "kind": "Spider",
            "mm": 120,
            "core": [0, 0, 0, 1],
            "split": 0,
            "fuel": null,
            "wheel_radius": 0,
            "rear_trailer": false,
            "frames": [
                {
                    "size": [1, 1, 1],
                    "cells": "52",
                    "owners": "00",
                    "names": ["chassis"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": null
                }
            ],
            "legs": []
        });
        let frames = body["frames"].as_array_mut().unwrap();
        for idx in 1..=30u8 {
            let (parent, carrier) = match idx {
                11 => (0, 27),
                15 => (0, 28),
                19 => (0, 29),
                23 => (0, 30),
                12 | 16 | 20 | 24 => (idx - 1, idx - 1),
                _ => (0, 0),
            };
            frames.push(json!({
                "size": [1, 1, 1],
                "cells": "11",
                "owners": "00",
                "names": [format!("seg_{idx}")],
                "pins": [],
                "retention": [],
                "drive": [],
                "release": false,
                "barrels": [],
                "attach": {
                    "at": [1, 0, 0],
                    "pivot": [0, 0, 0],
                    "parent": parent,
                    "rot": [0, 0, 0],
                    "turret": false,
                    "carrier": carrier,
                    "pads": 1,
                    "faces": 1,
                    "hold": null
                }
            }));
        }

        let parsed = parse(RangeUnitKind::Spider, &body.to_string()).unwrap();
        assert_eq!(parsed.frames.len(), 31);
        for (arm, carrier) in [(11usize, 27u8), (15, 28), (19, 29), (23, 30)] {
            let att = parsed.frames[arm].attach.as_ref().unwrap();
            assert_eq!(att.parent, 0);
            assert_eq!(att.carrier, carrier);
        }

        // Turning frame 27's carrier into forearm 12 creates cycle 11 -> 27 -> 12 -> 11.
        let mut cycled = body.clone();
        cycled["frames"][27]["attach"]["carrier"] = json!(12);
        assert!(parse(RangeUnitKind::Spider, &cycled.to_string()).is_err());
    }
}
