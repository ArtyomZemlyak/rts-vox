//! Mechanical joint compilation and runtime contact socket solver for Foundry
//! (`body.json`) unit assemblies.
//!
//! Foundry definitions do not bake inter-frame sockets. Instead, each child
//! frame declares its physical `carrier` frame, pivot alignment, pad/face
//! budget, and optional explicit hold threshold. All rest-pose frames are
//! required to use axis-aligned rest transforms (`attach.rot == [0, 0, 0]`);
//! nonzero rest rotations are rejected explicitly so rest-pose cell
//! correspondence between `frame` and `carrier` stays exact in integer voxel
//! coordinates.

use super::Plan;
use modding::foundry::{Attachment, Body, Grid};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use voxel::impact::Cell;
use voxel::topo::joints::Joints;
use voxel::topo::unit::{joint_connectivity, CoreBufs, UnitVol};
use voxel::unit::{Attach, UnitBody};

const MAX_FRAMES: usize = 256;
const MAX_DRIVE_GEARS: usize = 8;

const FACE_DIRS: [(i32, i32, i32); 6] = [
    (-1, 0, 0),
    (1, 0, 0),
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
];

const EDGE_CORNER_DIRS: [(i32, i32, i32, u8); 20] = [
    (-1, -1, 0, 2),
    (-1, 1, 0, 2),
    (1, -1, 0, 2),
    (1, 1, 0, 2),
    (-1, 0, -1, 2),
    (-1, 0, 1, 2),
    (1, 0, -1, 2),
    (1, 0, 1, 2),
    (0, -1, -1, 2),
    (0, -1, 1, 2),
    (0, 1, -1, 2),
    (0, 1, 1, 2),
    (-1, -1, -1, 3),
    (-1, -1, 1, 3),
    (-1, 1, -1, 3),
    (-1, 1, 1, 3),
    (1, -1, -1, 3),
    (1, -1, 1, 3),
    (1, 1, -1, 3),
    (1, 1, 1, 3),
];

// Explicit maximum off-by-one quantization gap: linf == 2 and l1 <= 3 (d2 <= 5),
// i.e. at most one empty voxel between facing exposed plates.
const GAP_DIRS: [(i32, i32, i32, u8, u8); 30] = [
    // (dx, dy, dz, gap_d2, major_axis)
    (-2, 0, 0, 4, 0),
    (2, 0, 0, 4, 0),
    (0, -2, 0, 4, 1),
    (0, 2, 0, 4, 1),
    (0, 0, -2, 4, 2),
    (0, 0, 2, 4, 2),
    (-2, -1, 0, 5, 0),
    (-2, 1, 0, 5, 0),
    (-2, 0, -1, 5, 0),
    (-2, 0, 1, 5, 0),
    (2, -1, 0, 5, 0),
    (2, 1, 0, 5, 0),
    (2, 0, -1, 5, 0),
    (2, 0, 1, 5, 0),
    (-1, -2, 0, 5, 1),
    (1, -2, 0, 5, 1),
    (0, -2, -1, 5, 1),
    (0, -2, 1, 5, 1),
    (-1, 2, 0, 5, 1),
    (1, 2, 0, 5, 1),
    (0, 2, -1, 5, 1),
    (0, 2, 1, 5, 1),
    (-1, 0, -2, 5, 2),
    (1, 0, -2, 5, 2),
    (0, -1, -2, 5, 2),
    (0, 1, -2, 5, 2),
    (-1, 0, 2, 5, 2),
    (1, 0, 2, 5, 2),
    (0, -1, 2, 5, 2),
    (0, 1, 2, 5, 2),
];

struct FrameView<'a> {
    vol: &'a UnitVol,
    mm: u16,
    seed: (u8, u8, u8),
    core_size: u8,
    turret_y: u8,
    attach: Option<Attach>,
}

struct TurretMask {
    by_owner: [bool; 256],
    any: bool,
}

impl TurretMask {
    fn from_joints(j: Option<&Joints>) -> Self {
        let mut by_owner = [false; 256];
        let mut any = false;
        if let Some(j) = j.filter(|j| j.has_seams()) {
            for (id, name) in j.names().iter().enumerate() {
                if id < by_owner.len() && is_turret_name(name) {
                    by_owner[id] = true;
                    any = true;
                }
            }
        }
        Self { by_owner, any }
    }
}

#[derive(Clone, Copy)]
enum TurretFilter<'a> {
    Split {
        split_y: u8,
        want_turret: bool,
    },
    Named {
        joints: &'a Joints,
        mask: &'a TurretMask,
        want_turret: bool,
    },
}

impl TurretFilter<'_> {
    #[inline]
    fn matches(&self, p: Cell) -> bool {
        match *self {
            Self::Split {
                split_y,
                want_turret,
            } => (p[1] >= split_y) == want_turret,
            Self::Named {
                joints,
                mask,
                want_turret,
            } => mask.by_owner[usize::from(joints.owner(p))] == want_turret,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    not_pref: bool,
    // 0: exposed facing surfaces (l1 == 1, both facing neighbors empty)
    // 1: overlap-rim face-adjacent (l1 == 1)
    // 2: exact cell overlap (l1 == 0, e.g. ball joint)
    // 3: edge/corner contact (linf == 1, l1 in 2..=3)
    // 4: off-by-one quantization gap between exposed plates (linf == 2, l1 <= 3)
    tier: u8,
    gap_d2: u8,
    q_d2: i64,
    p_d2: i64,
    comp: u16,
    p: Cell,
    q: Cell,
}

fn is_turret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("turret")
        || lower.contains("mantlet")
        || lower.contains("breech")
        || lower.contains("cupola")
}

#[inline]
fn dist2(c: Cell, target: [i32; 3]) -> i64 {
    let dx = i64::from(c[0]) - i64::from(target[0]);
    let dy = i64::from(c[1]) - i64::from(target[1]);
    let dz = i64::from(c[2]) - i64::from(target[2]);
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn cell_dist2(a: Cell, b: Cell) -> i64 {
    let dx = i64::from(a[0]) - i64::from(b[0]);
    let dy = i64::from(a[1]) - i64::from(b[1]);
    let dz = i64::from(a[2]) - i64::from(b[2]);
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn vol_solid_count(v: &UnitVol) -> u32 {
    v.cols.iter().map(|w| w.count_ones()).sum()
}

#[inline]
fn vol_get_i32(v: &UnitVol, x: i32, y: i32, z: i32) -> bool {
    if x < 0 || y < 0 || z < 0 {
        return false;
    }
    if x >= i32::from(v.nx) || y >= i32::from(v.ny) || z >= i32::from(v.nz) {
        return false;
    }
    v.get(x as usize, y as usize, z as usize)
}

fn scan_box(v: &UnitVol, lo: [usize; 3], hi: [usize; 3], mut f: impl FnMut(Cell)) {
    let ny = usize::from(v.ny);
    let words = usize::from(v.words);
    let wx_lo = lo[0] / 64;
    let wx_hi = hi[0] / 64;
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            let base = (z * ny + y) * words;
            for wx in wx_lo..=wx_hi {
                let mut bits = v.cols[base + wx];
                if bits == 0 {
                    continue;
                }
                let x0 = wx * 64;
                let lo_bit = lo[0].saturating_sub(x0);
                let hi_bit = (hi[0] - x0).min(63);
                let hi_mask = if hi_bit == 63 {
                    u64::MAX
                } else {
                    (1u64 << (hi_bit + 1)) - 1
                };
                bits &= (u64::MAX << lo_bit) & hi_mask;
                while bits != 0 {
                    let b = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    f([(x0 + b) as u8, y as u8, z as u8]);
                }
            }
        }
    }
}

fn distinct_contact_pairs(mount: &[(Cell, Cell)]) -> usize {
    let mut ps = BTreeSet::new();
    let mut qs = BTreeSet::new();
    for &(p, q) in mount {
        ps.insert(p);
        qs.insert(q);
    }
    ps.len().min(qs.len())
}

fn frame_limb_role(def: &Body, frame: usize) -> u8 {
    let mut role = 0u8;
    for limb in &def.legs {
        let is_opt = |id: Option<u8>| id.is_some_and(|f| usize::from(f) == frame);
        if usize::from(limb.thigh) == frame
            || usize::from(limb.shin) == frame
            || is_opt(limb.knee_ball)
        {
            return 2;
        }
        if is_opt(limb.foot) || is_opt(limb.ankle_ball) {
            role = role.max(1);
        }
    }
    role
}

fn frame_subtree_load(def: &Body, frame: usize, child_solid: u32) -> (u32, usize) {
    let n = def.frames.len();
    if frame >= n {
        return (child_solid, 0);
    }
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();
    visited[frame] = true;
    queue.push_back(frame);
    let mut load_solid = child_solid;
    let mut descendants = 0usize;
    while let Some(cur) = queue.pop_front() {
        for (idx, g) in def.frames.iter().enumerate() {
            if visited[idx] {
                continue;
            }
            if g.attach
                .as_ref()
                .is_some_and(|a| usize::from(a.carrier) == cur)
            {
                visited[idx] = true;
                descendants += 1;
                let cells = u32::try_from(g.owners.len() / 2).unwrap_or(u32::MAX);
                load_solid = load_solid.saturating_add(cells);
                queue.push_back(idx);
            }
        }
    }
    (load_solid, descendants)
}

fn tune_mount_min(
    load_solid: u32,
    mount_len: usize,
    cap: usize,
    descendants: usize,
    limb_role: u8,
) -> u16 {
    let limit = mount_len.min(cap);
    if limit < 4 {
        return 1;
    }
    let base = match load_solid {
        0..=64 => 24,
        65..=256 => 32,
        257..=768 => 35,
        769..=1800 => 38,
        1801..=4500 => 42,
        _ => 44,
    };
    let role_bonus = match limb_role {
        2 => 6,
        1 => 4,
        _ => 0,
    };
    let carrier_bonus = match descendants {
        0 => 0,
        1 => 2,
        _ => 4,
    };
    let pct = (base + role_bonus + carrier_bonus).min(46);
    let want = limit.saturating_mul(pct).saturating_add(50) / 100;
    want.clamp(2, limit / 2).min(usize::from(u16::MAX)) as u16
}

fn tune_frame_mount_min(
    def: &Body,
    frame: usize,
    child_solid: u32,
    mount: &[(Cell, Cell)],
    cap: usize,
) -> u16 {
    let (load_solid, descendants) = frame_subtree_load(def, frame, child_solid);
    let limb_role = frame_limb_role(def, frame);
    let indep = distinct_contact_pairs(mount);
    tune_mount_min(load_solid, indep, cap, descendants, limb_role)
}

fn unreached_members(v: &UnitVol, reached: &[u64], joints: &Joints) -> Vec<(String, u32)> {
    let mut counts = vec![0u32; joints.names().len()];
    let ny = usize::from(v.ny);
    let nz = usize::from(v.nz);
    let words = usize::from(v.words);
    for z in 0..nz {
        for y in 0..ny {
            let base = (z * ny + y) * words;
            for wx in 0..words {
                let mut bits = v.cols[base + wx] & !reached.get(base + wx).copied().unwrap_or(0);
                if bits == 0 {
                    continue;
                }
                let x0 = wx * 64;
                while bits != 0 {
                    let b = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let c = [(x0 + b) as u8, y as u8, z as u8];
                    let owner = usize::from(joints.owner(c));
                    if let Some(slot) = counts.get_mut(owner) {
                        *slot += 1;
                    }
                }
            }
        }
    }
    counts
        .into_iter()
        .enumerate()
        .filter(|&(_, n)| n > 0)
        .map(|(i, n)| (joints.names()[i].clone(), n))
        .collect()
}

fn validate_legs(body: &UnitBody, def: &Body) -> Result<(), String> {
    if def.legs.len() != body.legs.len() {
        return Err(format!(
            "foundry {}: leg count mismatch (def={}, body={})",
            def.kind,
            def.legs.len(),
            body.legs.len()
        ));
    }
    let frames = def.frames.len();
    let check_req = |leg_idx: usize, role: &str, id: u8, seg_idx: u8| -> Result<(), String> {
        if id == 0 || usize::from(id) >= frames {
            return Err(format!(
                "foundry {} leg {leg_idx}: {role} frame {id} out of range 1..{frames}",
                def.kind
            ));
        }
        if id - 1 != seg_idx {
            return Err(format!(
                "foundry {} leg {leg_idx}: {role} frame {id} does not match body segment frame {}",
                def.kind,
                usize::from(seg_idx) + 1
            ));
        }
        Ok(())
    };
    let check_opt =
        |leg_idx: usize, role: &str, id: Option<u8>, seg_idx: Option<u8>| -> Result<(), String> {
            match (id, seg_idx) {
                (Some(f), Some(s)) => check_req(leg_idx, role, f, s),
                (None, None) => Ok(()),
                _ => Err(format!(
                    "foundry {} leg {leg_idx}: {role} presence mismatch (def={id:?}, body={seg_idx:?})",
                    def.kind
                )),
            }
        };
    for (idx, (limb, leg)) in def.legs.iter().zip(body.legs.iter()).enumerate() {
        check_req(idx, "thigh", limb.thigh, leg.thigh)?;
        check_req(idx, "shin", limb.shin, leg.shin)?;
        if limb.thigh == limb.shin {
            return Err(format!(
                "foundry {} leg {idx}: thigh and shin share frame {}",
                def.kind, limb.thigh
            ));
        }
        check_opt(idx, "foot", limb.foot, leg.foot)?;
        check_opt(idx, "knee_ball", limb.knee_ball, leg.knee_ball)?;
        check_opt(idx, "ankle_ball", limb.ankle_ball, leg.ankle_ball)?;
        if limb.hip != [leg.hip.0, leg.hip.1, leg.hip.2]
            || limb.knee != [leg.knee.0, leg.knee.1, leg.knee.2]
            || limb.ankle != [leg.ankle.0, leg.ankle.1, leg.ankle.2]
        {
            return Err(format!(
                "foundry {} leg {idx}: rest joint coordinates do not match body leg",
                def.kind
            ));
        }
        if limb.support != leg.support || limb.phase != leg.phase_shift_pct {
            return Err(format!(
                "foundry {} leg {idx}: support/phase mismatch (def=({},{}), body=({},{}))",
                def.kind, limb.support, limb.phase, leg.support, leg.phase_shift_pct
            ));
        }
    }
    Ok(())
}

fn decode_and_validate_grid(
    kind: &str,
    frame: usize,
    v: &UnitVol,
    grid: &Grid,
) -> Result<(Vec<u8>, u32), String> {
    if v.nx == 0 || v.ny == 0 || v.nz == 0 {
        return Err(format!(
            "foundry {kind} frame {frame}: zero-sized volume [{},{},{}]",
            v.nx, v.ny, v.nz
        ));
    }
    if [v.nx, v.ny, v.nz] != grid.size {
        return Err(format!(
            "foundry {kind} frame {frame}: grid size {:?} does not match volume [{},{},{}]",
            grid.size, v.nx, v.ny, v.nz
        ));
    }
    if grid.names.is_empty() || grid.names.len() > 255 {
        return Err(format!(
            "foundry {kind} frame {frame}: invalid member count {} (expected 1..=255)",
            grid.names.len()
        ));
    }
    let mut unique_names = BTreeSet::new();
    for name in &grid.names {
        if name.trim().is_empty() {
            return Err(format!(
                "foundry {kind} frame {frame}: assembly member name must not be empty"
            ));
        }
        if !unique_names.insert(name.as_str()) {
            return Err(format!(
                "foundry {kind} frame {frame}: duplicate assembly member name '{name}'"
            ));
        }
    }
    for (bi, &(lo, hi, axis)) in grid.barrels.iter().enumerate() {
        if axis >= 3 || !(0..3).all(|a| lo[a] < hi[a] && hi[a] <= grid.size[a]) {
            return Err(format!(
                "foundry {kind} frame {frame}: invalid barrel #{bi} box {lo:?}..{hi:?} axis {axis} for size {:?}",
                grid.size
            ));
        }
    }

    let nx = usize::from(v.nx);
    let ny = usize::from(v.ny);
    let nz = usize::from(v.nz);
    let total = nx * ny * nz;

    let raw_cells = modding::foundry::decode(&grid.cells)
        .map_err(|e| format!("foundry {kind} frame {frame}: cells hex decode failed: {e}"))?;
    if raw_cells.len() != total {
        return Err(format!(
            "foundry {kind} frame {frame}: cells decoded length {} != grid volume {}",
            raw_cells.len(),
            total
        ));
    }
    let raw_owners = modding::foundry::decode(&grid.owners)
        .map_err(|e| format!("foundry {kind} frame {frame}: owners hex decode failed: {e}"))?;

    let mut dense_owners = vec![0u8; total];
    let mut member_counts = vec![0u32; grid.names.len()];
    let mut live_idx = 0usize;
    for z in 0..nz {
        for y in 0..ny {
            let row = (z * ny + y) * nx;
            for x in 0..nx {
                let idx = row + x;
                let cell_byte = raw_cells[idx];
                let occupied = v.get(x, y, z);
                if (cell_byte != 0) != occupied {
                    return Err(format!(
                        "foundry {kind} frame {frame}: occupancy mismatch at [{x},{y},{z}] (cells={cell_byte:#04x}, vol={occupied})"
                    ));
                }
                if occupied {
                    let role = cell_byte & 0x0f;
                    if !(1..=5).contains(&role) {
                        return Err(format!(
                            "foundry {kind} frame {frame}: invalid live cell role {role} at [{x},{y},{z}]"
                        ));
                    }
                    let Some(&owner) = raw_owners.get(live_idx) else {
                        return Err(format!(
                            "foundry {kind} frame {frame}: owners has {} bytes, shorter than live cell count (>={})",
                            raw_owners.len(),
                            live_idx + 1
                        ));
                    };
                    if usize::from(owner) >= grid.names.len() {
                        return Err(format!(
                            "foundry {kind} frame {frame}: owner id {owner} at [{x},{y},{z}] out of range 0..{}",
                            grid.names.len()
                        ));
                    }
                    dense_owners[idx] = owner;
                    member_counts[usize::from(owner)] += 1;
                    live_idx += 1;
                }
            }
        }
    }
    if live_idx == 0 {
        return Err(format!(
            "foundry {kind} frame {frame}: frame volume has zero occupied cells"
        ));
    }
    if live_idx != raw_owners.len() {
        return Err(format!(
            "foundry {kind} frame {frame}: owners length {} does not match live cell count {}",
            raw_owners.len(),
            live_idx
        ));
    }
    for (id, &count) in member_counts.iter().enumerate() {
        if count == 0 {
            return Err(format!(
                "foundry {kind} frame {frame}: assembly member '{}' (id {id}) has zero occupied cells",
                grid.names[id]
            ));
        }
    }

    let dims = [v.nx, v.ny, v.nz];
    let mut seen_pins = BTreeSet::new();
    for (pi, &(at, axis)) in grid.pins.iter().enumerate() {
        let a = usize::from(axis);
        if a >= 3 {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} at {at:?} has invalid axis {axis}"
            ));
        }
        if !(0..3).all(|k| at[k] < dims[k]) {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} at {at:?} is outside grid {dims:?}"
            ));
        }
        let mut hi = at;
        let Some(next) = hi[a].checked_add(1) else {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} at {at:?} axis {axis} overflows u8"
            ));
        };
        hi[a] = next;
        if hi[a] >= dims[a] {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} at {at:?} axis {axis} leaves grid {dims:?}"
            ));
        }
        let occ_lo = v.get(usize::from(at[0]), usize::from(at[1]), usize::from(at[2]));
        let occ_hi = v.get(usize::from(hi[0]), usize::from(hi[1]), usize::from(hi[2]));
        if !occ_lo || !occ_hi {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} bridging {at:?}..{hi:?} touches air"
            ));
        }
        let idx_lo = (usize::from(at[2]) * ny + usize::from(at[1])) * nx + usize::from(at[0]);
        let idx_hi = (usize::from(hi[2]) * ny + usize::from(hi[1])) * nx + usize::from(hi[0]);
        let oa = dense_owners[idx_lo];
        let ob = dense_owners[idx_hi];
        if oa == ob {
            return Err(format!(
                "foundry {kind} frame {frame}: pin #{pi} at {at:?}..{hi:?} does not bridge two distinct members (both '{}')",
                grid.names[usize::from(oa)]
            ));
        }
        if !seen_pins.insert((at, axis)) {
            return Err(format!(
                "foundry {kind} frame {frame}: duplicate pin #{pi} at {at:?} axis {axis}"
            ));
        }
    }

    Ok((dense_owners, live_idx as u32))
}

fn bind_internal_joints(
    kind: &str,
    frame: usize,
    v: &UnitVol,
    grid: &Grid,
    dense_owners: Vec<u8>,
    mount: Vec<(Cell, Cell)>,
) -> Result<Joints, String> {
    let mut bound = Joints::bind(v, grid.names.clone(), dense_owners, grid.pins.clone(), mount)
        .map_err(|e| format!("foundry {kind} frame {frame}: joints bind failed: {e}"))?;
    bound.release_base = grid.release;
    if !grid.retention.is_empty() {
        bound
            .bind_retention(v, &grid.retention)
            .map_err(|e| format!("foundry {kind} frame {frame}: retention bind failed: {e}"))?;
    }
    if !grid.drive.is_empty() {
        bound
            .bind_drive(v, &grid.drive)
            .map_err(|e| format!("foundry {kind} frame {frame}: drive bind failed: {e}"))?;
    }
    if bound.weak_seams(v) != 0 {
        return Err(format!(
            "foundry {kind} frame {frame}: pristine frame already has weak retention seams"
        ));
    }
    Ok(bound)
}

fn first_set_cell(v: &UnitVol, cols: &[u64]) -> Option<Cell> {
    let ny = usize::from(v.ny);
    let nz = usize::from(v.nz);
    let words = usize::from(v.words);
    for z in 0..nz {
        for y in 0..ny {
            let base = (z * ny + y) * words;
            for wx in 0..words {
                let bits = cols[base + wx];
                if bits != 0 {
                    let b = bits.trailing_zeros() as usize;
                    return Some([(wx * 64 + b) as u8, y as u8, z as u8]);
                }
            }
        }
    }
    None
}

fn internal_components(
    kind: &str,
    frame: usize,
    cv: &UnitVol,
    joints: &Joints,
    max_comps: usize,
    attach: &Attachment,
    bufs: &mut CoreBufs,
) -> Result<(Vec<u16>, Vec<(u32, Vec<String>)>), String> {
    let nx = usize::from(cv.nx);
    let ny = usize::from(cv.ny);
    let nz = usize::from(cv.nz);
    let words = usize::from(cv.words);
    let mut comp_of = vec![u16::MAX; nx * ny * nz];
    let mut unassigned = cv.cols.clone();
    let mut info: Vec<(u32, Vec<String>)> = Vec::new();

    while let Some(c0) = first_set_cell(cv, &unassigned) {
        let comp_id = info.len();
        if comp_id >= max_comps {
            return Err(format!(
                "foundry {kind} frame {frame}: more than {max_comps} independent internal components (exceeds pads*faces cap {}*{})",
                attach.pads, attach.faces
            ));
        }
        joint_connectivity(cv, bufs, (c0[0], c0[1], c0[2]), 0, &[c0], joints);
        let reached = bufs.reached_cols();
        let mut count = 0u32;
        let mut members = BTreeSet::new();
        for z in 0..nz {
            for y in 0..ny {
                let base = (z * ny + y) * words;
                let row = (z * ny + y) * nx;
                for wx in 0..words {
                    let mut bits = unassigned[base + wx] & reached.get(base + wx).copied().unwrap_or(0);
                    if bits == 0 {
                        continue;
                    }
                    unassigned[base + wx] &= !bits;
                    let x0 = wx * 64;
                    while bits != 0 {
                        let b = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let x = x0 + b;
                        comp_of[row + x] = comp_id as u16;
                        count += 1;
                        let owner = usize::from(joints.owner([x as u8, y as u8, z as u8]));
                        if let Some(name) = joints.names().get(owner) {
                            members.insert(name.clone());
                        }
                    }
                }
            }
        }
        if count == 0 {
            return Err(format!(
                "foundry {kind} frame {frame}: failed to classify occupied cell {c0:?} into internal component"
            ));
        }
        info.push((count, members.into_iter().collect()));
    }

    Ok((comp_of, info))
}

fn collect_contact_candidates(
    pv: &UnitVol,
    cv: &UnitVol,
    off: [i32; 3],
    carrier_target: [i32; 3],
    child_target: [i32; 3],
    turret: Option<TurretFilter<'_>>,
    comp_of: &[u16],
) -> Vec<Candidate> {
    let lo_x = (-2 - off[0]).max(0);
    let lo_y = (-2 - off[1]).max(0);
    let lo_z = (-2 - off[2]).max(0);
    let hi_x = (i32::from(pv.nx) + 1 - off[0]).min(i32::from(cv.nx) - 1);
    let hi_y = (i32::from(pv.ny) + 1 - off[1]).min(i32::from(cv.ny) - 1);
    let hi_z = (i32::from(pv.nz) + 1 - off[2]).min(i32::from(cv.nz) - 1);
    if lo_x > hi_x || lo_y > hi_y || lo_z > hi_z {
        return Vec::new();
    }

    let nx = usize::from(cv.nx);
    let ny = usize::from(cv.ny);
    let mut out = Vec::new();

    scan_box(
        cv,
        [lo_x as usize, lo_y as usize, lo_z as usize],
        [hi_x as usize, hi_y as usize, hi_z as usize],
        |q| {
            let comp = comp_of[(usize::from(q[2]) * ny + usize::from(q[1])) * nx + usize::from(q[0])];
            let mx = i32::from(q[0]) + off[0];
            let my = i32::from(q[1]) + off[1];
            let mz = i32::from(q[2]) + off[2];
            let q_d2 = dist2(q, child_target);
            let q_in_carrier_occ = vol_get_i32(pv, mx, my, mz);
            let mut q_has_direct = false;

            // Tier 0 (exposed facing surfaces) and Tier 1 (overlap-rim faces), l1 == 1.
            for &(dx, dy, dz) in &FACE_DIRS {
                let px = mx + dx;
                let py = my + dy;
                let pz = mz + dz;
                if !vol_get_i32(pv, px, py, pz) {
                    continue;
                }
                q_has_direct = true;
                let p = [px as u8, py as u8, pz as u8];
                let q_face_exposed =
                    !vol_get_i32(cv, i32::from(q[0]) + dx, i32::from(q[1]) + dy, i32::from(q[2]) + dz);
                let tier = if !q_in_carrier_occ && q_face_exposed {
                    0
                } else {
                    1
                };
                let not_pref = turret.is_some_and(|tf| !tf.matches(p));
                out.push(Candidate {
                    not_pref,
                    tier,
                    gap_d2: 1,
                    q_d2,
                    p_d2: dist2(p, carrier_target),
                    comp,
                    p,
                    q,
                });
            }

            // Tier 2: exact cell overlap (l1 == 0, e.g. overlapping ball joint).
            if q_in_carrier_occ {
                q_has_direct = true;
                let p = [mx as u8, my as u8, mz as u8];
                let not_pref = turret.is_some_and(|tf| !tf.matches(p));
                out.push(Candidate {
                    not_pref,
                    tier: 2,
                    gap_d2: 0,
                    q_d2,
                    p_d2: dist2(p, carrier_target),
                    comp,
                    p,
                    q,
                });
            }

            // Tier 3: edge/corner contact (linf == 1, l1 in 2..=3).
            for &(dx, dy, dz, gap_d2) in &EDGE_CORNER_DIRS {
                let px = mx + dx;
                let py = my + dy;
                let pz = mz + dz;
                if !vol_get_i32(pv, px, py, pz) {
                    continue;
                }
                let p = [px as u8, py as u8, pz as u8];
                let not_pref = turret.is_some_and(|tf| !tf.matches(p));
                out.push(Candidate {
                    not_pref,
                    tier: 3,
                    gap_d2,
                    q_d2,
                    p_d2: dist2(p, carrier_target),
                    comp,
                    p,
                    q,
                });
            }

            // Tier 4: off-by-one quantization gap (linf == 2, l1 <= 3), exposed plates only.
            if !q_has_direct {
                for &(dx, dy, dz, gap_d2, axis) in &GAP_DIRS {
                    let px = mx + dx;
                    let py = my + dy;
                    let pz = mz + dz;
                    if !vol_get_i32(pv, px, py, pz) {
                        continue;
                    }
                    let d = [dx, dy, dz];
                    let step = d[usize::from(axis)].signum();
                    let mut p_mid = [px, py, pz];
                    p_mid[usize::from(axis)] -= step;
                    if vol_get_i32(pv, p_mid[0], p_mid[1], p_mid[2]) {
                        continue;
                    }
                    let mut q_mid = [i32::from(q[0]), i32::from(q[1]), i32::from(q[2])];
                    q_mid[usize::from(axis)] += step;
                    if vol_get_i32(cv, q_mid[0], q_mid[1], q_mid[2]) {
                        continue;
                    }
                    let p = [px as u8, py as u8, pz as u8];
                    let not_pref = turret.is_some_and(|tf| !tf.matches(p));
                    out.push(Candidate {
                        not_pref,
                        tier: 4,
                        gap_d2,
                        q_d2,
                        p_d2: dist2(p, carrier_target),
                        comp,
                        p,
                        q,
                    });
                }
            }
        },
    );

    out.sort_unstable_by(|a, b| {
        (
            a.not_pref,
            a.tier,
            a.gap_d2,
            a.q_d2,
            a.p_d2,
            a.q[2],
            a.q[1],
            a.q[0],
            a.p[2],
            a.p[1],
            a.p[0],
        )
            .cmp(&(
                b.not_pref,
                b.tier,
                b.gap_d2,
                b.q_d2,
                b.p_d2,
                b.q[2],
                b.q[1],
                b.q[0],
                b.p[2],
                b.p[1],
                b.p[0],
            ))
    });
    out
}

fn occupied_bbox(v: &UnitVol, filter: impl Fn(Cell) -> bool) -> Option<([i32; 3], [i32; 3])> {
    let mut lo = [i32::MAX; 3];
    let mut hi = [i32::MIN; 3];
    let mut any = false;
    scan_box(
        v,
        [0, 0, 0],
        [
            usize::from(v.nx) - 1,
            usize::from(v.ny) - 1,
            usize::from(v.nz) - 1,
        ],
        |c| {
            if !filter(c) {
                return;
            }
            any = true;
            for a in 0..3 {
                lo[a] = lo[a].min(i32::from(c[a]));
                hi[a] = hi[a].max(i32::from(c[a]));
            }
        },
    );
    any.then_some((lo, hi))
}

fn diagnose_floating_gap(
    pv: &UnitVol,
    cv: &UnitVol,
    off: [i32; 3],
    comp_of: &[u16],
    target_comp: Option<u16>,
) -> String {
    let nx = usize::from(cv.nx);
    let ny = usize::from(cv.ny);
    let Some((p_lo, p_hi)) = occupied_bbox(pv, |_| true) else {
        return "carrier has no occupied cells".into();
    };
    let Some((q_lo_raw, q_hi_raw)) = occupied_bbox(cv, |q| {
        target_comp.is_none_or(|c| {
            comp_of[(usize::from(q[2]) * ny + usize::from(q[1])) * nx + usize::from(q[0])] == c
        })
    }) else {
        return "component has no occupied cells".into();
    };
    let q_lo = [q_lo_raw[0] + off[0], q_lo_raw[1] + off[1], q_lo_raw[2] + off[2]];
    let q_hi = [q_hi_raw[0] + off[0], q_hi_raw[1] + off[1], q_hi_raw[2] + off[2]];
    let axis_gap: [i32; 3] = std::array::from_fn(|a| {
        if q_hi[a] < p_lo[a] {
            p_lo[a] - q_hi[a]
        } else if p_hi[a] < q_lo[a] {
            q_lo[a] - p_hi[a]
        } else {
            0
        }
    });
    let bbox_linf = axis_gap[0].max(axis_gap[1]).max(axis_gap[2]);
    format!(
        "nearest bbox axis separation {:?} (linf>={}, max allowed gap is 1 empty cell: linf<=2, l1<=3)",
        axis_gap, bbox_linf
    )
}

fn pad_components(unique_qs: &[Cell]) -> (BTreeMap<Cell, usize>, usize) {
    let mut index_of = BTreeMap::new();
    for (i, &q) in unique_qs.iter().enumerate() {
        index_of.insert(q, i);
    }
    let mut comp_of = vec![usize::MAX; unique_qs.len()];
    let mut queue = VecDeque::new();
    let mut comp_count = 0usize;
    for start in 0..unique_qs.len() {
        if comp_of[start] != usize::MAX {
            continue;
        }
        let cid = comp_count;
        comp_count += 1;
        comp_of[start] = cid;
        queue.push_back(start);
        while let Some(idx) = queue.pop_front() {
            let c = unique_qs[idx];
            for dz in -1..=1i32 {
                for dy in -1..=1i32 {
                    for dx in -1..=1i32 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let nx = i32::from(c[0]) + dx;
                        let ny = i32::from(c[1]) + dy;
                        let nz = i32::from(c[2]) + dz;
                        if !(0..=255).contains(&nx)
                            || !(0..=255).contains(&ny)
                            || !(0..=255).contains(&nz)
                        {
                            continue;
                        }
                        let nb = [nx as u8, ny as u8, nz as u8];
                        if let Some(&n_idx) = index_of.get(&nb) {
                            if comp_of[n_idx] == usize::MAX {
                                comp_of[n_idx] = cid;
                                queue.push_back(n_idx);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut map = BTreeMap::new();
    for (i, &q) in unique_qs.iter().enumerate() {
        map.insert(q, comp_of[i]);
    }
    (map, comp_count)
}

#[allow(clippy::too_many_arguments)]
fn select_mount_pairs(
    kind: &str,
    frame: usize,
    carrier: usize,
    pv: &UnitVol,
    cv: &UnitVol,
    off: [i32; 3],
    attach: &Attachment,
    comp_of: &[u16],
    comp_info: &[(u32, Vec<String>)],
    candidates: &[Candidate],
) -> Result<Vec<(Cell, Cell)>, String> {
    let pads = usize::from(attach.pads);
    let faces = usize::from(attach.faces);
    let cap = pads * faces;
    let num_comps = comp_info.len();

    if candidates.is_empty() {
        let diag = diagnose_floating_gap(pv, cv, off, comp_of, None);
        return Err(format!(
            "foundry {kind} frame {frame}: floating mount against carrier frame {carrier}; {diag}"
        ));
    }

    // Verify every internal joint-connected component has at least one real contact.
    let mut comp_counts = vec![0usize; num_comps];
    for c in candidates {
        comp_counts[usize::from(c.comp)] += 1;
    }
    for (comp_id, &cnt) in comp_counts.iter().enumerate() {
        if cnt == 0 {
            let (cells, ref members) = comp_info[comp_id];
            let diag = diagnose_floating_gap(pv, cv, off, comp_of, Some(comp_id as u16));
            return Err(format!(
                "foundry {kind} frame {frame}: unpinned internal partition #{comp_id} (members {members:?}, {cells} cells) has no valid contact with carrier frame {carrier}; {diag}"
            ));
        }
    }

    let mut mount: Vec<(Cell, Cell)> = Vec::with_capacity(cap);
    let mut used_p: BTreeSet<Cell> = BTreeSet::new();
    let mut used_q: BTreeSet<Cell> = BTreeSet::new();

    // Step A: when a child has multiple independent internal partitions, anchor
    // each partition first (fewest-options-first to avoid greedy starvation).
    if num_comps > 1 {
        let mut comp_order: Vec<usize> = (0..num_comps).collect();
        comp_order.sort_by_key(|&cid| (comp_counts[cid], cid));
        for cid in comp_order {
            let chosen = candidates.iter().find(|c| {
                usize::from(c.comp) == cid && !used_p.contains(&c.p) && !used_q.contains(&c.q)
            });
            let Some(c) = chosen else {
                let (cells, ref members) = comp_info[cid];
                return Err(format!(
                    "foundry {kind} frame {frame}: cannot assign distinct (carrier, child) contact pair to internal partition #{cid} (members {members:?}, {cells} cells) against carrier frame {carrier}"
                ));
            };
            used_p.insert(c.p);
            used_q.insert(c.q);
            mount.push((c.p, c.q));
        }
    }

    // Step B: multi-pad selection when pads > 1 and budget remains.
    if pads > 1 && mount.len() < cap {
        if let Some(first_usable) = candidates
            .iter()
            .find(|c| !used_p.contains(&c.p) && !used_q.contains(&c.q))
        {
            let best_not_pref = first_usable.not_pref;
            let tier_limit = if first_usable.tier <= 2 {
                2
            } else {
                first_usable.tier
            };
            let pool: Vec<&Candidate> = candidates
                .iter()
                .filter(|c| {
                    c.not_pref == best_not_pref
                        && c.tier <= tier_limit
                        && !used_p.contains(&c.p)
                        && !used_q.contains(&c.q)
                })
                .collect();

            let mut unique_qs: Vec<Cell> = Vec::new();
            let mut seen_q: BTreeSet<Cell> = BTreeSet::new();
            for c in &pool {
                if seen_q.insert(c.q) {
                    unique_qs.push(c.q);
                }
            }

            let (pad_of_q, pad_count) = pad_components(&unique_qs);
            if pad_count >= 2 {
                let active_pads = pad_count.min(pads);
                let mut per_pad_taken = vec![0usize; active_pads];
                for _round in 0..faces {
                    let mut progressed = false;
                    for (pad_id, taken) in per_pad_taken.iter_mut().enumerate() {
                        if mount.len() >= cap || *taken >= faces {
                            continue;
                        }
                        if let Some(c) = pool.iter().copied().find(|c| {
                            pad_of_q.get(&c.q) == Some(&pad_id)
                                && !used_p.contains(&c.p)
                                && !used_q.contains(&c.q)
                        }) {
                            used_p.insert(c.p);
                            used_q.insert(c.q);
                            mount.push((c.p, c.q));
                            *taken += 1;
                            progressed = true;
                        }
                    }
                    if !progressed || mount.len() >= cap {
                        break;
                    }
                }
            } else if unique_qs.len() >= 2 {
                let sample_cap = unique_qs.len().min(512);
                let sample = &unique_qs[..sample_cap];
                let seed_count = pads.min(sample.len());
                let mut pad_seeds: Vec<Cell> = Vec::with_capacity(seed_count);
                pad_seeds.push(sample[0]);
                while pad_seeds.len() < seed_count {
                    let mut best_q = None;
                    let mut best_min_d2 = -1i64;
                    for &q in sample {
                        if pad_seeds.contains(&q) {
                            continue;
                        }
                        let min_d2 = pad_seeds
                            .iter()
                            .map(|&s| cell_dist2(q, s))
                            .min()
                            .unwrap_or(0);
                        if min_d2 > best_min_d2 {
                            best_min_d2 = min_d2;
                            best_q = Some(q);
                        }
                    }
                    let Some(next_seed) = best_q else {
                        break;
                    };
                    pad_seeds.push(next_seed);
                }
                let mut per_pad_taken = vec![0usize; pad_seeds.len()];
                for _round in 0..faces {
                    let mut progressed = false;
                    for (s_idx, &seed_q) in pad_seeds.iter().enumerate() {
                        if mount.len() >= cap || per_pad_taken[s_idx] >= faces {
                            continue;
                        }
                        let best = pool
                            .iter()
                            .copied()
                            .filter(|c| !used_p.contains(&c.p) && !used_q.contains(&c.q))
                            .min_by_key(|c| {
                                (
                                    c.tier,
                                    c.gap_d2,
                                    cell_dist2(c.q, seed_q),
                                    c.q_d2,
                                    c.p_d2,
                                    c.q[2],
                                    c.q[1],
                                    c.q[0],
                                    c.p[2],
                                    c.p[1],
                                    c.p[0],
                                )
                            });
                        if let Some(c) = best {
                            used_p.insert(c.p);
                            used_q.insert(c.q);
                            mount.push((c.p, c.q));
                            per_pad_taken[s_idx] += 1;
                            progressed = true;
                        }
                    }
                    if !progressed || mount.len() >= cap {
                        break;
                    }
                }
            }
        }
    }

    // Step C: top up in sorted priority order up to pads*faces cap.
    for c in candidates {
        if mount.len() >= cap {
            break;
        }
        if !used_p.contains(&c.p) && !used_q.contains(&c.q) {
            used_p.insert(c.p);
            used_q.insert(c.q);
            mount.push((c.p, c.q));
        }
    }

    if mount.is_empty() {
        return Err(format!(
            "foundry {kind} frame {frame}: failed to resolve any distinct mount pair against carrier frame {carrier}"
        ));
    }

    Ok(mount)
}

fn compile_views(views: &[FrameView<'_>], def: &Body) -> Result<Plan, String> {
    if def.frames.is_empty() {
        return Err(format!("foundry {}: body defines zero frames", def.kind));
    }
    if def.frames.len() > MAX_FRAMES {
        return Err(format!(
            "foundry {}: frame count {} exceeds limit {MAX_FRAMES}",
            def.kind,
            def.frames.len()
        ));
    }
    if def.frames.len() != views.len() {
        return Err(format!(
            "foundry {}: frame count mismatch (def={}, body={})",
            def.kind,
            def.frames.len(),
            views.len()
        ));
    }
    if def.mm == 0 {
        return Err(format!("foundry {}: body voxel scale mm must be > 0", def.kind));
    }

    let root_view = &views[0];
    let root_grid = &def.frames[0];
    if root_grid.attach.is_some() {
        return Err(format!(
            "foundry {} frame 0: root frame must not declare attach",
            def.kind
        ));
    }
    if root_view.mm != def.mm {
        return Err(format!(
            "foundry {} frame 0: mm mismatch (def={}, body={})",
            def.kind, def.mm, root_view.mm
        ));
    }
    if root_view.turret_y != def.split {
        return Err(format!(
            "foundry {} frame 0: turret split mismatch (def={}, body={})",
            def.kind, def.split, root_view.turret_y
        ));
    }
    if usize::from(def.split) > usize::from(root_view.vol.ny) {
        return Err(format!(
            "foundry {} frame 0: turret split {} exceeds root ny {}",
            def.kind, def.split, root_view.vol.ny
        ));
    }
    if def.core[3] == 0
        || def.core[0] >= root_view.vol.nx
        || def.core[1] >= root_view.vol.ny
        || def.core[2] >= root_view.vol.nz
    {
        return Err(format!(
            "foundry {} frame 0: invalid core {:?} for root size [{},{},{}]",
            def.kind, def.core, root_view.vol.nx, root_view.vol.ny, root_view.vol.nz
        ));
    }
    if root_view.core_size == 0 {
        return Err(format!(
            "foundry {} frame 0: body core_size must be > 0",
            def.kind
        ));
    }
    if let Some(fuel) = def.fuel {
        if fuel[0] >= root_view.vol.nx
            || fuel[1] >= root_view.vol.ny
            || fuel[2] >= root_view.vol.nz
        {
            return Err(format!(
                "foundry {} frame 0: fuel cell {:?} outside root size [{},{},{}]",
                def.kind, fuel, root_view.vol.nx, root_view.vol.ny, root_view.vol.nz
            ));
        }
    }

    let mut bufs = CoreBufs::new();
    let mut plan: Plan = Vec::with_capacity(def.frames.len());
    let mut root_offsets: Vec<[i32; 3]> = Vec::with_capacity(def.frames.len());
    let mut total_drive_gears = 0usize;

    // Frame 0 (root).
    let (root_owners, root_solid) =
        decode_and_validate_grid(&def.kind, 0, root_view.vol, root_grid)?;
    let root_bound = bind_internal_joints(&def.kind, 0, root_view.vol, root_grid, root_owners, Vec::new())?;
    total_drive_gears += root_bound.drive().len();
    if total_drive_gears > MAX_DRIVE_GEARS {
        return Err(format!(
            "foundry {}: total drive gears {} exceeds limit {MAX_DRIVE_GEARS}",
            def.kind, total_drive_gears
        ));
    }
    let root_probe = joint_connectivity(
        root_view.vol,
        &mut bufs,
        root_view.seed,
        root_view.core_size,
        &[],
        &root_bound,
    );
    if !root_probe.core_alive || root_probe.detached != 0 || root_probe.attached != root_solid {
        let missing = unreached_members(root_view.vol, bufs.reached_cols(), &root_bound);
        return Err(format!(
            "foundry {} frame 0 (root): pristine hull not fully supported (core_alive={}, attached={}/{}, detached={}, unreached={:?})",
            def.kind,
            root_probe.core_alive,
            root_probe.attached,
            root_solid,
            root_probe.detached,
            missing
        ));
    }
    let root_joints = Arc::new(root_bound);
    let turret_mask = TurretMask::from_joints(Some(root_joints.as_ref()));
    plan.push((0, root_joints.clone()));
    root_offsets.push([0, 0, 0]);

    // Pass 1: validate child attach metadata and solve rest offsets for every
    // frame along the strictly-earlier animation parent chain.
    for frame in 1..def.frames.len() {
        let grid = &def.frames[frame];
        let view = &views[frame];
        let Some(attach) = grid.attach.as_ref() else {
            return Err(format!(
                "foundry {} frame {frame}: child frame is missing required attach block",
                def.kind
            ));
        };
        let Some(seg_attach) = view.attach else {
            return Err(format!(
                "foundry {} frame {frame}: body segment is missing attach metadata",
                def.kind
            ));
        };
        if view.mm != def.mm {
            return Err(format!(
                "foundry {} frame {frame}: mm mismatch (def={}, segment={})",
                def.kind, def.mm, view.mm
            ));
        }
        if seg_attach.parent != attach.parent
            || [seg_attach.at.0, seg_attach.at.1, seg_attach.at.2] != attach.at
            || [seg_attach.pivot.0, seg_attach.pivot.1, seg_attach.pivot.2] != attach.pivot
            || [seg_attach.roll, seg_attach.yaw, seg_attach.pitch] != attach.rot
            || seg_attach.turret != attach.turret
        {
            return Err(format!(
                "foundry {} frame {frame}: body segment attach {:?} does not match foundry attach {:?}",
                def.kind, seg_attach, attach
            ));
        }
        if attach.rot != [0, 0, 0] {
            return Err(format!(
                "foundry {} frame {frame}: nonzero rest rotation {:?} is unsupported; foundry frames require axis-aligned rest transforms rot=[0,0,0]",
                def.kind, attach.rot
            ));
        }
        let parent = usize::from(attach.parent);
        let carrier = usize::from(attach.carrier);
        if parent >= frame {
            return Err(format!(
                "foundry {} frame {frame}: attach.parent {parent} must precede frame {frame}",
                def.kind
            ));
        }
        if carrier >= def.frames.len() {
            return Err(format!(
                "foundry {} frame {frame}: attach.carrier {carrier} out of frame range 0..{}",
                def.kind,
                def.frames.len()
            ));
        }
        if carrier == frame {
            return Err(format!(
                "foundry {} frame {frame}: attach.carrier {carrier} cannot reference self",
                def.kind
            ));
        }
        if attach.pads == 0 || attach.faces == 0 {
            return Err(format!(
                "foundry {} frame {frame}: attach.pads ({}) and attach.faces ({}) must both be >= 1",
                def.kind, attach.pads, attach.faces
            ));
        }
        let cap = usize::from(attach.pads) * usize::from(attach.faces);
        if let Some(hold) = attach.hold {
            if hold == 0 {
                return Err(format!(
                    "foundry {} frame {frame}: attach.hold must be >= 1 when specified",
                    def.kind
                ));
            }
            if usize::from(hold) > cap {
                return Err(format!(
                    "foundry {} frame {frame}: attach.hold {hold} exceeds pads*faces cap {cap} ({}*{})",
                    def.kind, attach.pads, attach.faces
                ));
            }
        }

        let parent_off = root_offsets[parent];
        let mut frame_off = [0i32; 3];
        for a in 0..3 {
            frame_off[a] = parent_off[a]
                .checked_add(i32::from(attach.at[a]))
                .and_then(|v| v.checked_sub(i32::from(attach.pivot[a])))
                .ok_or_else(|| {
                    format!(
                        "foundry {} frame {frame}: rest offset overflow along axis {a}",
                        def.kind
                    )
                })?;
        }
        root_offsets.push(frame_off);
    }

    validate_carrier_dag(&def.kind, def)?;

    // Pass 2: solve joints in physical frame-slot index order using the
    // pre-solved rest offsets for both child and carrier (including forward carriers).
    for frame in 1..def.frames.len() {
        let grid = &def.frames[frame];
        let view = &views[frame];
        let Some(attach) = grid.attach.as_ref() else {
            return Err(format!(
                "foundry {} frame {frame}: child frame is missing required attach block",
                def.kind
            ));
        };
        let carrier = usize::from(attach.carrier);
        let cap = usize::from(attach.pads) * usize::from(attach.faces);
        let frame_off = root_offsets[frame];

        let carrier_view = &views[carrier];
        if carrier_view.mm != view.mm {
            return Err(format!(
                "foundry {} frame {frame}: carrier frame {carrier} mm ({}) differs from child mm ({})",
                def.kind, carrier_view.mm, view.mm
            ));
        }

        let (dense_owners, child_solid) =
            decode_and_validate_grid(&def.kind, frame, view.vol, grid)?;
        let internal_probe = bind_internal_joints(
            &def.kind,
            frame,
            view.vol,
            grid,
            dense_owners.clone(),
            Vec::new(),
        )?;
        let (comp_of, comp_info) = internal_components(
            &def.kind,
            frame,
            view.vol,
            &internal_probe,
            cap,
            attach,
            &mut bufs,
        )?;

        let carrier_off = root_offsets[carrier];
        let mut rel_off = [0i32; 3];
        for a in 0..3 {
            rel_off[a] = frame_off[a].checked_sub(carrier_off[a]).ok_or_else(|| {
                format!(
                    "foundry {} frame {frame}: relative carrier offset overflow along axis {a}",
                    def.kind
                )
            })?;
        }
        let child_target = [
            i32::from(attach.pivot[0]),
            i32::from(attach.pivot[1]),
            i32::from(attach.pivot[2]),
        ];
        let carrier_target = [
            child_target[0] + rel_off[0],
            child_target[1] + rel_off[1],
            child_target[2] + rel_off[2],
        ];
        let turret_filter = if carrier == 0 {
            if def.split > 0 {
                Some(TurretFilter::Split {
                    split_y: def.split,
                    want_turret: attach.turret,
                })
            } else if turret_mask.any {
                Some(TurretFilter::Named {
                    joints: root_joints.as_ref(),
                    mask: &turret_mask,
                    want_turret: attach.turret,
                })
            } else {
                None
            }
        } else {
            None
        };

        let candidates = collect_contact_candidates(
            carrier_view.vol,
            view.vol,
            rel_off,
            carrier_target,
            child_target,
            turret_filter,
            &comp_of,
        );
        let mount = select_mount_pairs(
            &def.kind,
            frame,
            carrier,
            carrier_view.vol,
            view.vol,
            rel_off,
            attach,
            &comp_of,
            &comp_info,
            &candidates,
        )?;

        let mount_min = match attach.hold {
            Some(h) => {
                if usize::from(h) > mount.len() {
                    return Err(format!(
                        "foundry {} frame {frame}: attach.hold {h} exceeds resolved distinct contact pairs {} against carrier frame {carrier}",
                        def.kind,
                        mount.len()
                    ));
                }
                h
            }
            None => tune_frame_mount_min(def, frame, child_solid, &mount, cap),
        };

        let mut bound = bind_internal_joints(&def.kind, frame, view.vol, grid, dense_owners, mount)?;
        total_drive_gears += bound.drive().len();
        if total_drive_gears > MAX_DRIVE_GEARS {
            return Err(format!(
                "foundry {}: total drive gears {} exceeds limit {MAX_DRIVE_GEARS}",
                def.kind, total_drive_gears
            ));
        }
        if attach.carrier != attach.parent {
            bound.mount_parent = Some(attach.carrier);
        }
        bound.mount_min = mount_min;

        let seeds: Vec<Cell> = bound.mount().iter().map(|&(_, q)| q).collect();
        if seeds.len() < usize::from(bound.mount_min.max(1)) {
            return Err(format!(
                "foundry {} frame {frame}: mount seed count {} is below mount_min {}",
                def.kind,
                seeds.len(),
                bound.mount_min
            ));
        }
        let report = joint_connectivity(view.vol, &mut bufs, view.seed, 0, &seeds, &bound);
        if !report.core_alive || report.detached != 0 || report.attached != child_solid {
            let missing = unreached_members(view.vol, bufs.reached_cols(), &bound);
            return Err(format!(
                "foundry {} frame {frame}: pristine segment not fully held via carrier frame {carrier} (core_alive={}, attached={}/{}, detached={}, unreached={:?})",
                def.kind,
                report.core_alive,
                report.attached,
                child_solid,
                report.detached,
                missing
            ));
        }

        plan.push((frame, Arc::new(bound)));
    }

    let _ = vol_solid_count(root_view.vol);
    Ok(plan)
}

fn validate_carrier_dag(kind: &str, def: &Body) -> Result<(), String> {
    let n = def.frames.len();
    // 0 = unvisited, 1 = visiting, 2 = verified acyclic to root 0.
    let mut state = vec![0u8; n];
    let mut path = Vec::with_capacity(n);
    state[0] = 2;
    for start in 1..n {
        if state[start] == 2 {
            continue;
        }
        path.clear();
        let mut cur = start;
        while state[cur] == 0 {
            state[cur] = 1;
            path.push(cur);
            let Some(att) = def.frames[cur].attach.as_ref() else {
                return Err(format!(
                    "foundry {kind} frame {cur}: child frame is missing required attach block"
                ));
            };
            let next = usize::from(att.carrier);
            if next >= n {
                return Err(format!(
                    "foundry {kind} frame {cur}: attach.carrier {next} out of frame range 0..{n}"
                ));
            }
            if next == cur {
                return Err(format!(
                    "foundry {kind} frame {cur}: attach.carrier {next} cannot reference self"
                ));
            }
            cur = next;
        }
        if state[cur] == 1 {
            return Err(format!(
                "foundry {kind} frame {start}: attach.carrier chain contains a cycle through frame {cur}"
            ));
        }
        for &node in &path {
            state[node] = 2;
        }
    }
    Ok(())
}

pub(super) fn compile(body: &UnitBody, def: &Body) -> Result<Plan, String> {
    if def.frames.is_empty() {
        return Err(format!("foundry {}: body defines zero frames", def.kind));
    }
    let expected_frames = body.segments.len() + 1;
    if def.frames.len() != expected_frames {
        return Err(format!(
            "foundry {}: frame count {} does not match body segments + root ({})",
            def.kind,
            def.frames.len(),
            expected_frames
        ));
    }
    validate_legs(body, def)?;

    let mut views = Vec::with_capacity(expected_frames);
    views.push(FrameView {
        vol: &body.vol,
        mm: body.mm,
        seed: body.core,
        core_size: body.core_size,
        turret_y: body.turret_y,
        attach: None,
    });
    for seg in &body.segments {
        views.push(FrameView {
            vol: &seg.body.vol,
            mm: seg.body.mm,
            seed: super::super::structure::pivot_seed(seg),
            core_size: 0,
            turret_y: 0,
            attach: Some(seg.attach),
        });
    }

    compile_views(&views, def)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blast::RangeUnitKind;

    fn to_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn pivot_seed_of(v: &UnitVol, pivot: [u8; 3]) -> (u8, u8, u8) {
        let dims = [v.nx, v.ny, v.nz];
        let [x, y, z]: [u8; 3] =
            std::array::from_fn(|a| pivot[a].min(dims[a].saturating_sub(1)).saturating_sub(1));
        (x, y, z)
    }

    fn build_vol_and_grid(
        dims: [u8; 3],
        cells: &[([u8; 3], u8, u8)],
        names: Vec<&str>,
        pins: Vec<([u8; 3], u8)>,
        retention: Vec<(&str, &str, u16)>,
        drive: Vec<&str>,
        attach: Option<Attachment>,
    ) -> (UnitVol, Grid) {
        let mut vol = UnitVol::new(dims[0], dims[1], dims[2]);
        let nx = usize::from(dims[0]);
        let ny = usize::from(dims[1]);
        let nz = usize::from(dims[2]);
        let mut dense_cells = vec![0u8; nx * ny * nz];
        let mut dense_owners = vec![0u8; nx * ny * nz];

        for &(c, role, owner) in cells {
            vol.set(usize::from(c[0]), usize::from(c[1]), usize::from(c[2]), true);
            let idx = (usize::from(c[2]) * ny + usize::from(c[1])) * nx + usize::from(c[0]);
            dense_cells[idx] = 0x10 | (role & 0x0f);
            dense_owners[idx] = owner;
        }
        let mut live_owners = Vec::new();
        for idx in 0..dense_cells.len() {
            if dense_cells[idx] != 0 {
                live_owners.push(dense_owners[idx]);
            }
        }
        let grid = Grid {
            size: dims,
            cells: to_hex(&dense_cells),
            owners: to_hex(&live_owners),
            names: names.into_iter().map(String::from).collect(),
            pins,
            retention: retention
                .into_iter()
                .map(|(p, c, h)| (p.to_string(), c.to_string(), h))
                .collect(),
            drive: drive.into_iter().map(String::from).collect(),
            release: false,
            barrels: Vec::new(),
            attach,
        };
        (vol, grid)
    }

    fn box_cells(
        lo: [u8; 3],
        hi: [u8; 3],
        role: u8,
        owner: u8,
    ) -> Vec<([u8; 3], u8, u8)> {
        let mut out = Vec::new();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    out.push(([x, y, z], role, owner));
                }
            }
        }
        out
    }

    fn make_attach(
        at: [i16; 3],
        pivot: [u8; 3],
        parent: u8,
        carrier: u8,
        turret: bool,
        pads: u8,
        faces: u8,
        hold: Option<u16>,
    ) -> Attachment {
        Attachment {
            at,
            pivot,
            parent,
            rot: [0, 0, 0],
            turret,
            carrier,
            pads,
            faces,
            hold,
        }
    }

    fn seg_attach_of(a: &Attachment) -> Attach {
        Attach {
            parent: a.parent,
            pivot: (a.pivot[0], a.pivot[1], a.pivot[2]),
            at: (a.at[0], a.at[1], a.at[2]),
            roll: a.rot[0],
            yaw: a.rot[1],
            pitch: a.rot[2],
            turret: a.turret,
        }
    }

    fn make_body(split: u8, core: [u8; 4], frames: Vec<Grid>) -> Body {
        Body {
            kind: "TestUnit".into(),
            mm: 100,
            core,
            split,
            fuel: None,
            wheel_radius: 0,
            rear_trailer: false,
            frames,
            legs: Vec::new(),
        }
    }

    #[test]
    fn forward_carrier_resolves_contacts_and_sets_mount_parent() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid(
            [4, 4, 4],
            &root_cells,
            vec!["hull"],
            vec![],
            vec![],
            vec![],
            None,
        );

        let block_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        // Frame 1 (upper arm): animation parent is root 0, but physically touches only frame 2 at x=6..8.
        let arm_att = make_attach([6, 1, 1], [0, 0, 0], 0, 2, false, 1, 4, None);
        let (av, ag) = build_vol_and_grid(
            [2, 2, 2],
            &block_cells,
            vec!["upper_arm"],
            vec![],
            vec![],
            vec![],
            Some(arm_att.clone()),
        );
        // Frame 2 (shoulder carrier): touches root at x=4..6 and carries frame 1 at x=5|6.
        let carrier_att = make_attach([4, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv, cg) = build_vol_and_grid(
            [2, 2, 2],
            &block_cells,
            vec!["shoulder"],
            vec![],
            vec![],
            vec![],
            Some(carrier_att.clone()),
        );
        // Frame 3 (forearm): animates and mounts on frame 1 at x=8..10.
        let fore_att = make_attach([2, 0, 0], [0, 0, 0], 1, 1, false, 1, 4, None);
        let (fv, fg) = build_vol_and_grid(
            [2, 2, 2],
            &block_cells,
            vec!["forearm"],
            vec![],
            vec![],
            vec![],
            Some(fore_att.clone()),
        );

        let def = make_body(0, [1, 1, 1, 2], vec![rg, ag, cg, fg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &av,
                mm: 100,
                seed: pivot_seed_of(&av, arm_att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&arm_att)),
            },
            FrameView {
                vol: &cv,
                mm: 100,
                seed: pivot_seed_of(&cv, carrier_att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&carrier_att)),
            },
            FrameView {
                vol: &fv,
                mm: 100,
                seed: pivot_seed_of(&fv, fore_att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&fore_att)),
            },
        ];

        let plan = compile_views(&views, &def).expect("forward carrier compiles cleanly");
        assert_eq!(plan.len(), 4);
        assert_eq!(
            plan.iter().map(|(idx, _)| *idx).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
        assert_eq!(plan[1].1.mount_parent, Some(2));
        assert_eq!(plan[1].1.mount().len(), 4);
        for &(p, q) in plan[1].1.mount() {
            assert_eq!(p[0], 1);
            assert_eq!(q[0], 0);
            assert_eq!(p[1], q[1]);
            assert_eq!(p[2], q[2]);
        }
        assert_eq!(plan[2].1.mount_parent, None);
        assert_eq!(plan[2].1.mount().len(), 4);
        assert_eq!(plan[3].1.mount_parent, None);
        assert_eq!(plan[3].1.mount().len(), 4);
    }

    #[test]
    fn walker04_forward_carrier_indices_compile_in_frame_slot_order() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid(
            [4, 4, 4],
            &root_cells,
            vec!["hull"],
            vec![],
            vec![],
            vec![],
            None,
        );

        let block_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        let unit_cells = box_cells([0, 0, 0], [1, 1, 1], 1, 0);
        let mut vols = Vec::with_capacity(31);
        let mut grids = Vec::with_capacity(31);
        let mut seg_attaches = Vec::with_capacity(31);
        let mut seeds = Vec::with_capacity(31);

        vols.push(rv);
        grids.push(rg);
        seg_attaches.push(None);
        seeds.push((1, 1, 1));

        for frame in 1..=30usize {
            let name = format!("seg_{frame}");
            let (dims, cells, att) = match frame {
                11 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([6, 0, 0], [0, 0, 0], 0, 27, false, 1, 4, None),
                ),
                15 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([6, 0, 2], [0, 0, 0], 0, 28, false, 1, 4, None),
                ),
                19 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([6, 2, 0], [0, 0, 0], 0, 29, false, 1, 4, None),
                ),
                23 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([6, 2, 2], [0, 0, 0], 0, 30, false, 1, 4, None),
                ),
                12 | 16 | 20 | 24 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach(
                        [2, 0, 0],
                        [0, 0, 0],
                        (frame - 1) as u8,
                        (frame - 1) as u8,
                        false,
                        1,
                        4,
                        None,
                    ),
                ),
                27 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([4, 0, 0], [0, 0, 0], 0, 0, false, 1, 4, None),
                ),
                28 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([4, 0, 2], [0, 0, 0], 0, 0, false, 1, 4, None),
                ),
                29 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([4, 2, 0], [0, 0, 0], 0, 0, false, 1, 4, None),
                ),
                30 => (
                    [2, 2, 2],
                    &block_cells,
                    make_attach([4, 2, 2], [0, 0, 0], 0, 0, false, 1, 4, None),
                ),
                _ => (
                    [1, 1, 1],
                    &unit_cells,
                    make_attach([4, 0, 0], [0, 0, 0], 0, 0, false, 1, 1, None),
                ),
            };
            let (v, g) = build_vol_and_grid(
                dims,
                cells,
                vec![name.as_str()],
                vec![],
                vec![],
                vec![],
                Some(att.clone()),
            );
            seeds.push(pivot_seed_of(&v, att.pivot));
            seg_attaches.push(Some(seg_attach_of(&att)));
            vols.push(v);
            grids.push(g);
        }

        let def = make_body(0, [1, 1, 1, 2], grids);
        let views: Vec<_> = (0..31)
            .map(|idx| FrameView {
                vol: &vols[idx],
                mm: 100,
                seed: seeds[idx],
                core_size: if idx == 0 { 2 } else { 0 },
                turret_y: 0,
                attach: seg_attaches[idx],
            })
            .collect();

        let plan = compile_views(&views, &def).expect("Walker04 forward carriers compile");
        assert_eq!(plan.len(), 31);
        for (idx, (slot, _)) in plan.iter().enumerate() {
            assert_eq!(*slot, idx);
        }
        for (arm, carrier) in [(11usize, 27usize), (15, 28), (19, 29), (23, 30)] {
            assert_eq!(plan[arm].1.mount_parent, Some(carrier as u8));
            assert_eq!(plan[arm].1.mount().len(), 4);
            for &(p, q) in plan[arm].1.mount() {
                assert_eq!(p[0], 1);
                assert_eq!(q[0], 0);
                assert_eq!(p[1], q[1]);
                assert_eq!(p[2], q[2]);
            }
            assert_eq!(plan[arm + 1].1.mount_parent, None);
            assert_eq!(plan[arm + 1].1.mount().len(), 4);
            assert_eq!(plan[carrier].1.mount_parent, None);
            assert_eq!(plan[carrier].1.mount().len(), 4);
        }
    }

    #[test]
    fn rejects_invalid_self_oob_cyclic_carriers_and_forward_parent() {
        let run = |links: [(u8, u8); 3]| -> Result<Plan, String> {
            let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
            let (rv, rg) = build_vol_and_grid(
                [4, 4, 4],
                &root_cells,
                vec!["hull"],
                vec![],
                vec![],
                vec![],
                None,
            );
            let seg_cells = box_cells([0, 0, 0], [1, 1, 1], 1, 0);
            let mut vols = vec![rv];
            let mut grids = vec![rg];
            let mut seg_attaches = vec![None];
            let mut seeds = vec![(1, 1, 1)];
            for (k, &(parent, carrier)) in links.iter().enumerate() {
                let name = format!("s{}", k + 1);
                let att = make_attach([4, 1, 1], [0, 0, 0], parent, carrier, false, 1, 1, None);
                let (v, g) = build_vol_and_grid(
                    [1, 1, 1],
                    &seg_cells,
                    vec![name.as_str()],
                    vec![],
                    vec![],
                    vec![],
                    Some(att.clone()),
                );
                seeds.push(pivot_seed_of(&v, att.pivot));
                seg_attaches.push(Some(seg_attach_of(&att)));
                vols.push(v);
                grids.push(g);
            }
            let def = make_body(0, [1, 1, 1, 2], grids);
            let views: Vec<_> = (0..4)
                .map(|idx| FrameView {
                    vol: &vols[idx],
                    mm: 100,
                    seed: seeds[idx],
                    core_size: if idx == 0 { 2 } else { 0 },
                    turret_y: 0,
                    attach: seg_attaches[idx],
                })
                .collect();
            compile_views(&views, &def)
        };

        let self_err = run([(0, 1), (0, 0), (0, 0)]).err().expect("self carrier");
        assert!(self_err.contains("cannot reference self"), "{self_err}");

        let oob_err = run([(0, 4), (0, 0), (0, 0)]).err().expect("oob carrier");
        assert!(oob_err.contains("out of frame range"), "{oob_err}");

        let two_cycle = run([(0, 2), (0, 1), (0, 0)]).err().expect("2-cycle carrier");
        assert!(two_cycle.contains("cycle"), "{two_cycle}");

        let three_cycle = run([(0, 2), (0, 3), (0, 1)]).err().expect("3-cycle carrier");
        assert!(three_cycle.contains("cycle"), "{three_cycle}");

        let fwd_parent = run([(2, 0), (0, 0), (0, 0)]).err().expect("forward parent");
        assert!(fwd_parent.contains("must precede"), "{fwd_parent}");
    }

    #[test]
    fn facing_surfaces_preferred_and_distinct_pairs() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        let child_cells = box_cells([0, 0, 0], [3, 2, 2], 1, 0);
        let att = make_attach([4, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv, cg) = build_vol_and_grid([3, 2, 2], &child_cells, vec!["arm"], vec![], vec![], vec![], Some(att.clone()));

        let def = make_body(0, [1, 1, 1, 2], vec![rg, cg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv,
                mm: 100,
                seed: pivot_seed_of(&cv, att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att)),
            },
        ];

        let plan = compile_views(&views, &def).expect("flush facing mount");
        assert_eq!(plan.len(), 2);
        let mount = plan[1].1.mount();
        assert_eq!(mount.len(), 4);
        let ps: BTreeSet<Cell> = mount.iter().map(|&(p, _)| p).collect();
        let qs: BTreeSet<Cell> = mount.iter().map(|&(_, q)| q).collect();
        assert_eq!(ps.len(), 4);
        assert_eq!(qs.len(), 4);
        for &(p, q) in mount {
            assert_eq!(p[0], 3);
            assert_eq!(q[0], 0);
            assert_eq!(i32::from(p[1]), i32::from(q[1]) + 1);
            assert_eq!(i32::from(p[2]), i32::from(q[2]) + 1);
        }
    }

    #[test]
    fn overlapping_ball_joint_accepted() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        // Ball completely overlaps a 2x2x2 pocket inside root at [2..4, 1..3, 1..3].
        let ball_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        let att = make_attach([2, 1, 1], [0, 0, 0], 0, 0, false, 1, 6, None);
        let (bv, bg) = build_vol_and_grid([2, 2, 2], &ball_cells, vec!["ball"], vec![], vec![], vec![], Some(att.clone()));

        let def = make_body(0, [0, 1, 1, 2], vec![rg, bg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (0, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &bv,
                mm: 100,
                seed: pivot_seed_of(&bv, att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att)),
            },
        ];

        let plan = compile_views(&views, &def).expect("overlapping ball joint should bind");
        assert_eq!(plan[1].1.mount().len(), 6);
    }

    #[test]
    fn off_by_one_gap_accepted_and_floating_mount_rejected() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        let plate_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);

        // 1 empty cell gap at x=4 (carrier ends at x=3, child starts at x=5).
        let att_gap1 = make_attach([5, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv1, cg1) = build_vol_and_grid([2, 2, 2], &plate_cells, vec!["plate"], vec![], vec![], vec![], Some(att_gap1.clone()));
        let def1 = make_body(0, [1, 1, 1, 2], vec![rg.clone(), cg1]);
        let views1 = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv1,
                mm: 100,
                seed: pivot_seed_of(&cv1, att_gap1.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_gap1)),
            },
        ];
        let plan = compile_views(&views1, &def1).expect("single-cell quantization gap should resolve");
        assert_eq!(plan[1].1.mount().len(), 4);
        for &(p, q) in plan[1].1.mount() {
            assert_eq!(p[0], 3);
            assert_eq!(q[0], 0);
        }

        // 2 empty cells gap at x=4,5 (child starts at x=6) -> floating mount rejected.
        let att_float = make_attach([6, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv2, cg2) = build_vol_and_grid([2, 2, 2], &plate_cells, vec!["plate"], vec![], vec![], vec![], Some(att_float.clone()));
        let def2 = make_body(0, [1, 1, 1, 2], vec![rg, cg2]);
        let views2 = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv2,
                mm: 100,
                seed: pivot_seed_of(&cv2, att_float.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_float)),
            },
        ];
        let err = compile_views(&views2, &def2)
            .err()
            .expect("floating mount must be rejected");
        assert!(err.contains("floating mount"), "unexpected error: {err}");
    }

    #[test]
    fn nonzero_rotation_rejected() {
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);
        let child_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        let mut att = make_attach([4, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        att.rot = [0, 1024, 0];
        let (cv, cg) = build_vol_and_grid([2, 2, 2], &child_cells, vec!["arm"], vec![], vec![], vec![], Some(att.clone()));
        let def = make_body(0, [1, 1, 1, 2], vec![rg, cg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv,
                mm: 100,
                seed: pivot_seed_of(&cv, att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att)),
            },
        ];
        let err = compile_views(&views, &def)
            .err()
            .expect("nonzero rotation must fail");
        assert!(err.contains("nonzero rest rotation"), "unexpected error: {err}");
    }

    #[test]
    fn leg_chain_with_root_animation_parent_and_physical_carrier() {
        // Root at [0..4, 4..8, 0..4] (local [0..4, 0..4, 0..4]).
        let root_cells = box_cells([0, 0, 0], [4, 4, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        // Frame 1 (thigh): parent=0, carrier=0, sits at root x=[4..7], y=[1..3], z=[1..3].
        let thigh_cells = box_cells([0, 0, 0], [3, 2, 2], 1, 0);
        let att1 = make_attach([4, 1, 1], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (tv, tg) = build_vol_and_grid([3, 2, 2], &thigh_cells, vec!["thigh"], vec![], vec![], vec![], Some(att1.clone()));

        // Frame 2 (shin): parent=0 (root animation), carrier=1 (thigh!), sits at root x=[7..9], y=[-1..2], z=[1..3].
        // Touching thigh distal face x=6 in root (x=2 in thigh) across y=1..2, z=1..2.
        let shin_cells = box_cells([0, 0, 0], [2, 3, 2], 1, 0);
        let att2 = make_attach([7, 1, 1], [0, 2, 0], 0, 1, false, 1, 4, None);
        let (sv, sg) = build_vol_and_grid([2, 3, 2], &shin_cells, vec!["shin"], vec![], vec![], vec![], Some(att2.clone()));

        // Frame 3 (foot): parent=0, carrier=2 (shin!), sits directly beneath shin at root x=[7..9], y=[-2..-1], z=[1..3].
        let foot_cells = box_cells([0, 0, 0], [2, 1, 2], 1, 0);
        let att3 = make_attach([7, -1, 1], [0, 1, 0], 0, 2, false, 1, 4, None);
        let (fv, fg) = build_vol_and_grid([2, 1, 2], &foot_cells, vec!["foot"], vec![], vec![], vec![], Some(att3.clone()));

        let def = make_body(0, [1, 1, 1, 2], vec![rg, tg, sg, fg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &tv,
                mm: 100,
                seed: pivot_seed_of(&tv, att1.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att1)),
            },
            FrameView {
                vol: &sv,
                mm: 100,
                seed: pivot_seed_of(&sv, att2.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att2)),
            },
            FrameView {
                vol: &fv,
                mm: 100,
                seed: pivot_seed_of(&fv, att3.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att3)),
            },
        ];

        let plan = compile_views(&views, &def).expect("aligned leg chain should bind");
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[1].1.mount_parent, None);
        assert_eq!(plan[2].1.mount_parent, Some(1));
        assert_eq!(plan[3].1.mount_parent, Some(2));
        // Shin must attach to thigh's distal face x=2.
        assert!(!plan[2].1.mount().is_empty());
        for &(p, q) in plan[2].1.mount() {
            assert_eq!(p[0], 2);
            assert_eq!(q[0], 0);
        }
        // Foot must attach to shin's bottom face y=0.
        assert_eq!(plan[3].1.mount().len(), 4);
        for &(p, q) in plan[3].1.mount() {
            assert_eq!(p[1], 0);
            assert_eq!(q[1], 0);
        }
    }

    #[test]
    fn turret_split_prefers_matching_root_side() {
        let root_cells = box_cells([0, 0, 0], [4, 6, 4], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 6, 4], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        // Child touches root x=3 across y=2 (hull, below split=3) and y=3 (turret, >= split=3).
        let child_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        let att_t = make_attach([4, 2, 1], [0, 0, 0], 0, 0, true, 1, 2, None);
        let (cv_t, cg_t) = build_vol_and_grid([2, 2, 2], &child_cells, vec!["gun"], vec![], vec![], vec![], Some(att_t.clone()));

        let att_h = make_attach([4, 2, 1], [0, 0, 0], 0, 0, false, 1, 2, None);
        let (cv_h, cg_h) = build_vol_and_grid([2, 2, 2], &child_cells, vec!["fender"], vec![], vec![], vec![], Some(att_h.clone()));

        let def = make_body(3, [1, 1, 1, 2], vec![rg, cg_t, cg_h]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 1),
                core_size: 2,
                turret_y: 3,
                attach: None,
            },
            FrameView {
                vol: &cv_t,
                mm: 100,
                seed: pivot_seed_of(&cv_t, att_t.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_t)),
            },
            FrameView {
                vol: &cv_h,
                mm: 100,
                seed: pivot_seed_of(&cv_h, att_h.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_h)),
            },
        ];

        let plan = compile_views(&views, &def).expect("split turret/hull binding");
        assert_eq!(plan[1].1.mount().len(), 2);
        assert!(plan[1].1.mount().iter().all(|&(p, _)| p[1] >= 3));
        assert_eq!(plan[2].1.mount().len(), 2);
        assert!(plan[2].1.mount().iter().all(|&(p, _)| p[1] < 3));
    }

    #[test]
    fn inner_partitions_pinned_unpinned_and_floating_member_rejected() {
        // Root with 2 members ("hull" + "track_l") connected by 2 pins, retention=2, drive=["track_l"].
        let mut root_cells = box_cells([0, 0, 0], [4, 4, 3], 1, 0);
        root_cells.extend(box_cells([0, 0, 3], [4, 2, 4], 1, 1));
        let (rv, rg) = build_vol_and_grid(
            [4, 4, 4],
            &root_cells,
            vec!["hull", "track_l"],
            vec![([1, 0, 2], 2), ([2, 0, 2], 2)],
            vec![("hull", "track_l", 2)],
            vec!["track_l"],
            None,
        );

        // Child 1: 2 pinned internal members ("core_seg" + "armor_cap") with retention=2.
        let mut c1_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        c1_cells.extend(box_cells([2, 0, 0], [3, 2, 2], 1, 1));
        let att1 = make_attach([4, 1, 0], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv1, cg1) = build_vol_and_grid(
            [3, 2, 2],
            &c1_cells,
            vec!["core_seg", "armor_cap"],
            vec![([1, 0, 0], 0), ([1, 1, 1], 0)],
            vec![("core_seg", "armor_cap", 2)],
            vec![],
            Some(att1.clone()),
        );

        // Child 2: 2 UNPINNED internal members both directly touching carrier.
        let mut c2_cells = box_cells([0, 0, 0], [2, 1, 2], 1, 0);
        c2_cells.extend(box_cells([0, 1, 0], [2, 2, 2], 1, 1));
        let att2 = make_attach([4, 1, 0], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv2, cg2) = build_vol_and_grid(
            [2, 2, 2],
            &c2_cells,
            vec!["lower_jaw", "upper_jaw"],
            vec![],
            vec![],
            vec![],
            Some(att2.clone()),
        );

        let def = make_body(0, [1, 1, 0, 2], vec![rg.clone(), cg1, cg2]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 0),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv1,
                mm: 100,
                seed: pivot_seed_of(&cv1, att1.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att1)),
            },
            FrameView {
                vol: &cv2,
                mm: 100,
                seed: pivot_seed_of(&cv2, att2.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att2)),
            },
        ];

        let plan = compile_views(&views, &def).expect("pinned and carrier-backed unpinned partitions");
        assert_eq!(plan[0].1.drive().len(), 1);
        assert_eq!(plan[0].1.drive()[0].name(), "track_l");
        // Child 2 must have seeds in both lower_jaw (y=0) and upper_jaw (y=1).
        assert!(plan[2].1.mount().iter().any(|&(_, q)| q[1] == 0));
        assert!(plan[2].1.mount().iter().any(|&(_, q)| q[1] == 1));

        // Child 3: unpinned outer member not touching carrier -> rejected with member name.
        let mut bad_cells = box_cells([0, 0, 0], [2, 2, 2], 1, 0);
        bad_cells.extend(box_cells([3, 0, 0], [4, 2, 2], 1, 1));
        let att_bad = make_attach([4, 1, 0], [0, 0, 0], 0, 0, false, 1, 4, None);
        let (cv_bad, cg_bad) = build_vol_and_grid(
            [4, 2, 2],
            &bad_cells,
            vec!["base_seg", "floating_cap"],
            vec![],
            vec![],
            vec![],
            Some(att_bad.clone()),
        );
        let bad_def = make_body(0, [1, 1, 0, 2], vec![rg, cg_bad]);
        let bad_views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 0),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv_bad,
                mm: 100,
                seed: pivot_seed_of(&cv_bad, att_bad.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_bad)),
            },
        ];
        let err = compile_views(&bad_views, &bad_def)
            .err()
            .expect("unpinned floating internal partition must fail");
        assert!(err.contains("floating_cap"), "unexpected error: {err}");
    }

    #[test]
    fn multi_pad_spread_pads_faces_cap_and_hold_validation() {
        // Root wall x=[0..4], y=[0..4], z=[0..10].
        let root_cells = box_cells([0, 0, 0], [4, 4, 10], 1, 0);
        let (rv, rg) = build_vol_and_grid([4, 4, 10], &root_cells, vec!["hull"], vec![], vec![], vec![], None);

        // Twin trunnion child: left lug at z=1..3, right lug at z=7..9, bridge at x=1..2 spanning z=1..9.
        let mut child_cells = box_cells([0, 0, 1], [1, 2, 3], 1, 0);
        child_cells.extend(box_cells([0, 0, 7], [1, 2, 9], 1, 0));
        child_cells.extend(box_cells([1, 0, 1], [2, 2, 9], 1, 0));

        // pads=2, faces=2 -> cap=4, explicit hold=Some(3).
        let att = make_attach([4, 1, 5], [0, 0, 5], 0, 0, false, 2, 2, Some(3));
        let (cv, cg) = build_vol_and_grid([2, 2, 10], &child_cells, vec!["mantlet"], vec![], vec![], vec![], Some(att.clone()));

        let def = make_body(0, [1, 1, 4, 2], vec![rg.clone(), cg]);
        let views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 4),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv,
                mm: 100,
                seed: pivot_seed_of(&cv, att.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att)),
            },
        ];

        let plan = compile_views(&views, &def).expect("twin pad spread");
        let mount = plan[1].1.mount();
        assert_eq!(mount.len(), 4);
        assert_eq!(plan[1].1.mount_min, 3);
        let left_count = mount.iter().filter(|&&(_, q)| q[2] < 4).count();
        let right_count = mount.iter().filter(|&&(_, q)| q[2] >= 6).count();
        assert_eq!(left_count, 2);
        assert_eq!(right_count, 2);
        for &(p, q) in mount {
            assert_eq!(p[0], 3);
            assert_eq!(q[0], 0);
            assert_eq!(i32::from(p[1]), i32::from(q[1]) + 1);
            assert_eq!(p[2], q[2]);
        }

        // Explicit hold > pads*faces cap must fail.
        let att_bad = make_attach([4, 1, 5], [0, 0, 5], 0, 0, false, 2, 2, Some(5));
        let (cv_bad, cg_bad) = build_vol_and_grid([2, 2, 10], &child_cells, vec!["mantlet"], vec![], vec![], vec![], Some(att_bad.clone()));
        let bad_def = make_body(0, [1, 1, 4, 2], vec![rg, cg_bad]);
        let bad_views = [
            FrameView {
                vol: &rv,
                mm: 100,
                seed: (1, 1, 4),
                core_size: 2,
                turret_y: 0,
                attach: None,
            },
            FrameView {
                vol: &cv_bad,
                mm: 100,
                seed: pivot_seed_of(&cv_bad, att_bad.pivot),
                core_size: 0,
                turret_y: 0,
                attach: Some(seg_attach_of(&att_bad)),
            },
        ];
        let err = compile_views(&bad_views, &bad_def)
            .err()
            .expect("hold > cap must fail");
        assert!(err.contains("exceeds pads*faces cap"), "unexpected error: {err}");
    }

    fn synth_grid(cells: usize, carrier: Option<u8>) -> Grid {
        Grid {
            size: [1, 1, 1],
            cells: String::new(),
            owners: "00".repeat(cells),
            names: Vec::new(),
            pins: Vec::new(),
            retention: Vec::new(),
            drive: Vec::new(),
            release: false,
            barrels: Vec::new(),
            attach: carrier.map(|c| Attachment {
                at: [0, 0, 0],
                pivot: [0, 0, 0],
                parent: c,
                rot: [0, 0, 0],
                turret: false,
                carrier: c,
                pads: 1,
                faces: 1,
                hold: None,
            }),
        }
    }

    fn synth_body(frames: Vec<Grid>, legs: Vec<modding::foundry::Limb>) -> Body {
        Body {
            kind: "test".into(),
            mm: 100,
            core: [0, 0, 0, 1],
            split: 0,
            fuel: None,
            wheel_radius: 0,
            rear_trailer: false,
            frames,
            legs,
        }
    }

    fn distinct_pairs(n: usize) -> Vec<(Cell, Cell)> {
        (0..n).map(|i| ([i as u8, 0, 0], [i as u8, 1, 0])).collect()
    }

    #[test]
    fn auto_mount_min_scales_with_size_and_cap() {
        assert_eq!(tune_mount_min(32, 8, 8, 0, 0), 2);
        assert_eq!(tune_mount_min(200, 8, 8, 0, 0), 3);
        assert_eq!(tune_mount_min(800, 12, 12, 0, 0), 5);
        assert_eq!(tune_mount_min(2000, 16, 16, 0, 0), 7);
        assert_eq!(tune_mount_min(2000, 16, 8, 0, 0), 3);
        assert_eq!(tune_mount_min(2000, 4, 4, 0, 0), 2);
        assert_eq!(tune_mount_min(2000, 3, 3, 0, 0), 1);
    }

    #[test]
    fn topology_mount_min_crossovers_and_caps() {
        let holds = |surviving: usize, min_hold: u16| surviving >= usize::from(min_hold);

        // 16-socket 480-cell wheel: detaches at 3/16, holds at 14/16.
        let wheel_def = synth_body(vec![synth_grid(2000, None), synth_grid(480, Some(0))], vec![]);
        let wheel_min = tune_frame_mount_min(&wheel_def, 1, 480, &distinct_pairs(16), 16);
        assert_eq!(wheel_min, 6);
        assert!(!holds(3, wheel_min) && !holds(usize::from(wheel_min) - 1, wheel_min));
        assert!(holds(usize::from(wheel_min), wheel_min) && holds(14, wheel_min));

        // Fumarole 6918 trailer (32 sockets): falls at 4/32, holds at 19/32, scales with carried wheels.
        let trailer_solo_def = synth_body(
            vec![synth_grid(4000, None), synth_grid(6918, Some(0))],
            vec![],
        );
        let trailer_loaded_def = synth_body(
            vec![
                synth_grid(4000, None),
                synth_grid(6918, Some(0)),
                synth_grid(480, Some(1)),
                synth_grid(480, Some(1)),
                synth_grid(480, Some(1)),
                synth_grid(480, Some(1)),
            ],
            vec![],
        );
        let pairs32 = distinct_pairs(32);
        let trailer_solo = tune_frame_mount_min(&trailer_solo_def, 1, 6918, &pairs32, 32);
        let trailer_loaded = tune_frame_mount_min(&trailer_loaded_def, 1, 6918, &pairs32, 32);
        assert_eq!(trailer_solo, 14);
        assert_eq!(trailer_loaded, 15);
        assert!(!holds(4, trailer_solo) && !holds(4, trailer_loaded));
        assert!(!holds(usize::from(trailer_loaded) - 1, trailer_loaded));
        assert!(holds(usize::from(trailer_loaded), trailer_loaded));
        assert!(holds(19, trailer_solo) && holds(19, trailer_loaded));

        // Walker 24-socket knee: 9..=12 hold, higher than non-limb leaf, downstream mass propagates.
        let walker_def = synth_body(
            vec![
                synth_grid(3000, None),
                synth_grid(500, Some(0)),
                synth_grid(480, Some(1)),
                synth_grid(220, Some(2)),
                synth_grid(480, Some(0)),
            ],
            vec![modding::foundry::Limb {
                hip: [0, 0, 0],
                knee: [0, 0, 0],
                ankle: [0, 0, 0],
                thigh: 1,
                shin: 2,
                foot: Some(3),
                support: 0,
                knee_ball: None,
                ankle_ball: None,
                phase: 0,
            }],
        );
        let pairs24 = distinct_pairs(24);
        let thigh_min = tune_frame_mount_min(&walker_def, 1, 500, &pairs24, 24);
        let knee_min = tune_frame_mount_min(&walker_def, 2, 480, &pairs24, 24);
        let leaf_min = tune_frame_mount_min(&walker_def, 4, 480, &pairs24, 24);
        assert_eq!(knee_min, 10);
        assert!((9..=12).contains(&knee_min));
        assert!(knee_min > leaf_min);
        assert!(thigh_min >= knee_min);
        assert!(!holds(usize::from(knee_min) - 1, knee_min) && holds(usize::from(knee_min), knee_min));

        // Shared carrier cells cap independent pairs, and cyclic carriers terminate safely.
        let shared_p: Vec<(Cell, Cell)> = (0..16u8).map(|i| ([i % 4, 0, 0], [i, 1, 0])).collect();
        assert_eq!(tune_frame_mount_min(&trailer_solo_def, 1, 6918, &shared_p, 16), 2);
        assert_eq!(tune_frame_mount_min(&trailer_solo_def, 1, 6918, &distinct_pairs(20), 12), 5);
        let cyclic = synth_body(
            vec![synth_grid(10, None), synth_grid(400, Some(2)), synth_grid(500, Some(1))],
            vec![],
        );
        assert_eq!(tune_frame_mount_min(&cyclic, 1, 400, &distinct_pairs(16), 16), 6);
    }

    #[test]
    fn truncated_owners_rejected() {
        let root_cells = box_cells([0, 0, 0], [3, 3, 3], 1, 0);
        let (rv, mut rg) = build_vol_and_grid([3, 3, 3], &root_cells, vec!["hull"], vec![], vec![], vec![], None);
        rg.owners.truncate(4);
        let def = make_body(0, [0, 0, 0, 2], vec![rg]);
        let views = [FrameView {
            vol: &rv,
            mm: 100,
            seed: (0, 0, 0),
            core_size: 2,
            turret_y: 0,
            attach: None,
        }];
        let err = compile_views(&views, &def)
            .err()
            .expect("truncated owners must fail");
        assert!(err.contains("owners"), "unexpected error: {err}");
    }

    #[test]
    fn registered_foundry_plan_if_present_is_complete() {
        if crate::blast::foundry::registered(RangeUnitKind::Tank) {
            let tpl = crate::blast::foundry::template(RangeUnitKind::Tank)
                .expect("registered foundry template");
            let plan = crate::blast::foundry::plan(RangeUnitKind::Tank)
                .expect("registered foundry plan");
            assert_eq!(plan.len(), tpl.segments.len() + 1);
            assert_eq!(plan[0].0, 0);
        }
    }
}
