//! Mechanical support bindings for unbound motion segments of registered
//! stock rigs. Precomputed once per stock design before caching the plan.
use super::{local, Plan};
use std::collections::BTreeSet;
use std::sync::Arc;
use voxel::impact::Cell;
use voxel::topo::joints::Joints;
use voxel::topo::unit::{joint_connectivity, CoreBufs, UnitVol};
use voxel::unit::{Segment, UnitBody};

#[derive(Clone, Copy)]
enum LegRole {
    Thigh { leg: usize },
    Shin { leg: usize, thigh: usize },
    KneeBall { leg: usize, thigh: usize },
    AnkleBall { leg: usize, shin: usize },
    Foot { leg: usize, shin: usize },
}

struct MountSpec {
    parent: usize,
    override_parent: bool,
    parent_target: [i32; 3],
    child_target: [i32; 3],
    prefer_turret: Option<bool>,
    structural_leg: bool,
    base_name: String,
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
struct TurretCtx<'a> {
    joints: &'a Joints,
    mask: &'a TurretMask,
    want_turret: bool,
}

impl TurretCtx<'_> {
    #[inline]
    fn matches(&self, c: Cell) -> bool {
        self.mask.by_owner[usize::from(self.joints.owner(c))] == self.want_turret
    }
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

fn non_empty_vol(v: &UnitVol) -> bool {
    v.nx > 0 && v.ny > 0 && v.nz > 0
}

fn distal_x_target(seg: &Segment) -> [i32; 3] {
    let v = &seg.body.vol;
    [
        i32::from(v.nx.saturating_sub(1)),
        i32::from(seg.attach.pivot.1),
        i32::from(seg.attach.pivot.2),
    ]
}

fn target_anchors(child_solid: u32, parent_solid: u32, structural_leg: bool) -> usize {
    let want = if child_solid <= 24 {
        4
    } else if child_solid <= 64 {
        6
    } else if child_solid <= 250 {
        10
    } else if child_solid <= 600 {
        if structural_leg {
            16
        } else {
            14
        }
    } else if child_solid <= 1600 {
        if structural_leg {
            20
        } else {
            18
        }
    } else {
        24
    };
    let cap = usize::try_from(child_solid.min(parent_solid)).unwrap_or(usize::MAX);
    want.min(cap)
}

fn min_mount_links(child_solid: u32, mount_len: usize) -> u16 {
    if child_solid <= 64 || mount_len < 4 {
        return 1;
    }
    let want = if child_solid > 600 && mount_len >= 12 {
        3
    } else {
        2
    };
    want.min(mount_len / 2).max(1) as u16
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

fn collect_near(
    v: &UnitVol,
    target: [i32; 3],
    need: usize,
    pred: &mut impl FnMut(Cell) -> bool,
) -> Vec<(i64, Cell)> {
    if need == 0 || !non_empty_vol(v) {
        return Vec::new();
    }
    let dims = [i32::from(v.nx), i32::from(v.ny), i32::from(v.nz)];
    let clamped = [
        target[0].clamp(0, dims[0] - 1),
        target[1].clamp(0, dims[1] - 1),
        target[2].clamp(0, dims[2] - 1),
    ];
    let base_d2 = dist2(
        [clamped[0] as u8, clamped[1] as u8, clamped[2] as u8],
        target,
    );
    let mut out = Vec::new();
    for &r in &[4i32, 8, 16, 32, 64, 255] {
        out.clear();
        let lo = [
            (clamped[0] - r).max(0) as usize,
            (clamped[1] - r).max(0) as usize,
            (clamped[2] - r).max(0) as usize,
        ];
        let hi = [
            (clamped[0] + r).min(dims[0] - 1) as usize,
            (clamped[1] + r).min(dims[1] - 1) as usize,
            (clamped[2] + r).min(dims[2] - 1) as usize,
        ];
        scan_box(v, lo, hi, |c| {
            if pred(c) {
                out.push((dist2(c, target), c));
            }
        });
        let full = lo == [0, 0, 0]
            && hi
                == [
                    dims[0] as usize - 1,
                    dims[1] as usize - 1,
                    dims[2] as usize - 1,
                ];
        if full {
            break;
        }
        let bound = base_d2 + i64::from(r + 1) * i64::from(r + 1);
        let guaranteed = out.iter().filter(|&&(d2, _)| d2 < bound).count();
        if guaranteed >= need {
            break;
        }
    }
    out.sort_unstable_by_key(|&(d2, c)| (d2, c[2], c[1], c[0]));
    out
}

fn pick_near_band(
    v: &UnitVol,
    target: [i32; 3],
    need: usize,
    pred: &mut impl FnMut(Cell) -> bool,
) -> Vec<(i64, Cell)> {
    let mut out = collect_near(v, target, need, pred);
    if out.is_empty() {
        return out;
    }
    if out[0].0 > 25 && need > 1 {
        let band_r = out[0].0.isqrt() + 2;
        let band_d2 = band_r * band_r;
        let dims = [i32::from(v.nx), i32::from(v.ny), i32::from(v.nz)];
        let r = i32::try_from(band_r).unwrap_or(i32::MAX);
        let lo = [
            target[0].saturating_sub(r).clamp(0, dims[0] - 1) as usize,
            target[1].saturating_sub(r).clamp(0, dims[1] - 1) as usize,
            target[2].saturating_sub(r).clamp(0, dims[2] - 1) as usize,
        ];
        let hi = [
            target[0].saturating_add(r).clamp(0, dims[0] - 1) as usize,
            target[1].saturating_add(r).clamp(0, dims[1] - 1) as usize,
            target[2].saturating_add(r).clamp(0, dims[2] - 1) as usize,
        ];
        let mut band = Vec::new();
        scan_box(v, lo, hi, |c| {
            let d2 = dist2(c, target);
            if d2 <= band_d2 && pred(c) {
                band.push((d2, c));
            }
        });
        if band.len() > need {
            band.sort_unstable_by_key(|&(_, c)| (c[2], c[0], c[1]));
            return (0..need).map(|i| band[i * band.len() / need]).collect();
        }
        if band.len() == need {
            return band;
        }
    }
    out.truncate(need);
    out
}

fn collect_parent_near(
    pv: &UnitVol,
    target: [i32; 3],
    need: usize,
    turret: Option<TurretCtx<'_>>,
    used_p: &BTreeSet<Cell>,
) -> Vec<Cell> {
    if need == 0 {
        return Vec::new();
    }
    let all = pick_near_band(pv, target, need, &mut |c| !used_p.contains(&c));
    if all.is_empty() {
        return Vec::new();
    }
    let Some(ctx) = turret else {
        return all.into_iter().map(|(_, c)| c).collect();
    };
    let max_pref_r = all[0].0.isqrt() + 4;
    let max_pref_d2 = max_pref_r * max_pref_r;
    let mut pref = pick_near_band(pv, target, need, &mut |c| {
        !used_p.contains(&c) && ctx.matches(c)
    });
    pref.retain(|&(d2, _)| d2 <= max_pref_d2);
    let mut out: Vec<Cell> = pref.into_iter().map(|(_, c)| c).collect();
    if out.len() < need {
        for (_, c) in all {
            if !out.contains(&c) {
                out.push(c);
                if out.len() == need {
                    break;
                }
            }
        }
    }
    out
}

fn collect_aligned_contacts(
    pv: &UnitVol,
    cv: &UnitVol,
    parent_target: [i32; 3],
    child_target: [i32; 3],
    need: usize,
    turret: Option<TurretCtx<'_>>,
    used_p: &mut BTreeSet<Cell>,
    used_q: &mut BTreeSet<Cell>,
) -> Vec<(Cell, Cell)> {
    const DIRS: [(i32, i32, i32, u8); 7] = [
        (0, 0, 0, 0),
        (-1, 0, 0, 1),
        (1, 0, 0, 1),
        (0, -1, 0, 1),
        (0, 1, 0, 1),
        (0, 0, -1, 1),
        (0, 0, 1, 1),
    ];
    if need == 0 || !non_empty_vol(pv) || !non_empty_vol(cv) {
        return Vec::new();
    }
    let off = [
        parent_target[0] - child_target[0],
        parent_target[1] - child_target[1],
        parent_target[2] - child_target[2],
    ];
    let p_dims = [i32::from(pv.nx), i32::from(pv.ny), i32::from(pv.nz)];
    let hi = [
        usize::from(cv.nx) - 1,
        usize::from(cv.ny) - 1,
        usize::from(cv.nz) - 1,
    ];
    let mut raw: Vec<(bool, u8, i64, i64, Cell, Cell)> = Vec::new();
    scan_box(cv, [0, 0, 0], hi, |q| {
        if used_q.contains(&q) {
            return;
        }
        let mx = i32::from(q[0]) + off[0];
        let my = i32::from(q[1]) + off[1];
        let mz = i32::from(q[2]) + off[2];
        let q_d2 = dist2(q, child_target);
        for &(dx, dy, dz, cost) in &DIRS {
            let px = mx + dx;
            let py = my + dy;
            let pz = mz + dz;
            if px < 0 || py < 0 || pz < 0 || px >= p_dims[0] || py >= p_dims[1] || pz >= p_dims[2] {
                continue;
            }
            if !pv.get(px as usize, py as usize, pz as usize) {
                continue;
            }
            let p = [px as u8, py as u8, pz as u8];
            if used_p.contains(&p) {
                continue;
            }
            let not_pref = turret.is_some_and(|ctx| !ctx.matches(p));
            raw.push((not_pref, cost, q_d2, dist2(p, parent_target), p, q));
        }
    });
    if raw.is_empty() {
        return Vec::new();
    }
    let min_q_d2 = raw.iter().map(|r| r.2).min().unwrap_or(0);
    let pref_r = min_q_d2.isqrt() + 4;
    let pref_d2 = pref_r * pref_r;
    let use_pref = turret.is_some() && raw.iter().any(|r| !r.0 && r.2 <= pref_d2);
    raw.sort_unstable_by(|a, b| {
        let pa = use_pref && a.0;
        let pb = use_pref && b.0;
        (
            pa, a.1, a.2, a.3, a.5[2], a.5[1], a.5[0], a.4[2], a.4[1], a.4[0],
        )
            .cmp(&(
                pb, b.1, b.2, b.3, b.5[2], b.5[1], b.5[0], b.4[2], b.4[1], b.4[0],
            ))
    });
    let mut picked = Vec::with_capacity(need);
    if min_q_d2 > 25 && need > 1 {
        let band_r = min_q_d2.isqrt() + 2;
        let band_d2 = band_r * band_r;
        let mut band_p = BTreeSet::new();
        let mut band_q = BTreeSet::new();
        let mut band = Vec::new();
        for &(_, _, q_d2, _, p, q) in &raw {
            if q_d2 > band_d2 || band.len() >= 256 {
                continue;
            }
            if !band_p.contains(&p) && !band_q.contains(&q) {
                band_p.insert(p);
                band_q.insert(q);
                band.push((p, q));
            }
        }
        if band.len() > need {
            band.sort_unstable_by_key(|&(p, q)| (q[2], q[0], q[1], p[2], p[0], p[1]));
            for i in 0..need {
                let (p, q) = band[i * band.len() / need];
                used_p.insert(p);
                used_q.insert(q);
                picked.push((p, q));
            }
            return picked;
        }
        for (p, q) in band {
            used_p.insert(p);
            used_q.insert(q);
            picked.push((p, q));
        }
    }
    for &(_, _, _, _, p, q) in &raw {
        if picked.len() >= need {
            break;
        }
        if used_p.insert(p) {
            if used_q.insert(q) {
                picked.push((p, q));
            } else {
                used_p.remove(&p);
            }
        }
    }
    picked
}

fn best_unreached(
    v: &UnitVol,
    reached: &[u64],
    target: [i32; 3],
    used_q: &BTreeSet<Cell>,
) -> Option<Cell> {
    let ny = usize::from(v.ny);
    let nz = usize::from(v.nz);
    let words = usize::from(v.words);
    let mut best: Option<(i64, Cell)> = None;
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
                    if used_q.contains(&c) {
                        continue;
                    }
                    let d2 = dist2(c, target);
                    if best
                        .is_none_or(|(bd2, bc)| (d2, c[2], c[1], c[0]) < (bd2, bc[2], bc[1], bc[0]))
                    {
                        best = Some((d2, c));
                    }
                }
            }
        }
    }
    best.map(|(_, c)| c)
}

fn build_leg_roles(root: &UnitBody) -> Vec<Option<LegRole>> {
    let n = root.segments.len();
    let mut roles = vec![None; n];
    for (leg_idx, leg) in root.legs.iter().enumerate() {
        let thigh = usize::from(leg.thigh);
        let shin = usize::from(leg.shin);
        if thigh < n {
            roles[thigh] = Some(LegRole::Thigh { leg: leg_idx });
        }
        if shin < n {
            roles[shin] = Some(LegRole::Shin {
                leg: leg_idx,
                thigh,
            });
        }
        if let Some(kb) = leg.knee_ball.map(usize::from) {
            if kb < n {
                roles[kb] = Some(LegRole::KneeBall {
                    leg: leg_idx,
                    thigh,
                });
            }
        }
        if let Some(ab) = leg.ankle_ball.map(usize::from) {
            if ab < n {
                roles[ab] = Some(LegRole::AnkleBall { leg: leg_idx, shin });
            }
        }
        if let Some(f) = leg.foot.map(usize::from) {
            if f < n {
                roles[f] = Some(LegRole::Foot { leg: leg_idx, shin });
            }
        }
    }
    roles
}

fn resolve_mount(
    root: &UnitBody,
    idx: usize,
    seg: &Segment,
    role: Option<LegRole>,
    used_names: &mut BTreeSet<String>,
) -> MountSpec {
    let frame = idx + 1;
    let mut parent = usize::from(seg.attach.parent);
    let mut override_parent = false;
    let mut parent_target = [
        i32::from(seg.attach.at.0),
        i32::from(seg.attach.at.1),
        i32::from(seg.attach.at.2),
    ];
    let child_target = [
        i32::from(seg.attach.pivot.0),
        i32::from(seg.attach.pivot.1),
        i32::from(seg.attach.pivot.2),
    ];
    let mut structural_leg = false;
    let mut base_name = match role {
        Some(LegRole::Thigh { leg }) => {
            structural_leg = true;
            format!("leg.{leg}.thigh")
        }
        Some(LegRole::Shin { leg, thigh }) => {
            structural_leg = true;
            if seg.attach.parent == 0 && thigh < root.segments.len() {
                parent = thigh + 1;
                override_parent = true;
                parent_target = distal_x_target(&root.segments[thigh]);
            }
            format!("leg.{leg}.shin")
        }
        Some(LegRole::KneeBall { leg, thigh }) => {
            if seg.attach.parent == 0 && thigh < root.segments.len() {
                parent = thigh + 1;
                override_parent = true;
                parent_target = distal_x_target(&root.segments[thigh]);
            }
            format!("leg.{leg}.knee_ball")
        }
        Some(LegRole::AnkleBall { leg, shin }) => {
            if seg.attach.parent == 0 && shin < root.segments.len() {
                parent = shin + 1;
                override_parent = true;
                parent_target = distal_x_target(&root.segments[shin]);
            }
            format!("leg.{leg}.ankle_ball")
        }
        Some(LegRole::Foot { leg, shin }) => {
            structural_leg = true;
            if seg.attach.parent == 0 && shin < root.segments.len() {
                parent = shin + 1;
                override_parent = true;
                parent_target = distal_x_target(&root.segments[shin]);
            }
            format!("leg.{leg}.foot")
        }
        None => match (parent == 0, seg.attach.turret) {
            (true, true) => format!("turret.seg.{frame}"),
            (true, false) => format!("hull.seg.{frame}"),
            (false, true) => format!("turret.sub.{frame}"),
            (false, false) => format!("hull.sub.{frame}"),
        },
    };
    if !used_names.insert(base_name.clone()) {
        base_name = format!("{base_name}.f{frame}");
        used_names.insert(base_name.clone());
    }
    let prefer_turret = (parent == 0).then_some(seg.attach.turret);
    MountSpec {
        parent,
        override_parent,
        parent_target,
        child_target,
        prefer_turret,
        structural_leg,
        base_name,
    }
}

/// Bind physical support sockets for unbound motion frames of a stock rig
/// whose root hull already has a registered assembly plan. Existing strict
/// baked frames (e.g. Meridian, Fumarole, Iris) are left untouched.
pub(super) fn extend_plan(root: &UnitBody, plan: &mut Plan) -> Result<(), String> {
    if root.segments.is_empty() {
        return Ok(());
    }
    let mut planned = vec![false; root.segments.len() + 1];
    let mut used_names = BTreeSet::new();
    let mut root_joints = None;
    for &(frame, ref joints) in plan.iter() {
        if frame < planned.len() {
            planned[frame] = true;
        }
        if frame == 0 {
            root_joints = Some(joints.clone());
        }
        for name in joints.names() {
            used_names.insert(name.clone());
        }
    }
    if planned[1..].iter().all(|&bound| bound) {
        return Ok(());
    }
    let turret_mask = TurretMask::from_joints(root_joints.as_deref());
    let leg_roles = build_leg_roles(root);
    let mut bufs = CoreBufs::new();
    let mut added = false;

    for idx in 0..root.segments.len() {
        let frame = idx + 1;
        if planned[frame] {
            continue;
        }
        let seg = &root.segments[idx];
        let cv = &seg.body.vol;
        let child_solid = seg.body.solid_count();
        if child_solid == 0 || !non_empty_vol(cv) {
            continue;
        }
        let spec = resolve_mount(root, idx, seg, leg_roles[idx], &mut used_names);
        if spec.parent >= frame {
            return Err(format!(
                "stock rig {} parent {} not before frame {}",
                spec.base_name, spec.parent, frame
            ));
        }
        if spec.parent != 0 && !planned[spec.parent] {
            continue;
        }
        let parent_body = local(root, spec.parent)?;
        let pv = &parent_body.vol;
        let parent_solid = parent_body.solid_count();
        if parent_solid == 0 || !non_empty_vol(pv) {
            continue;
        }
        let target = target_anchors(child_solid, parent_solid, spec.structural_leg);
        if target == 0 {
            continue;
        }
        let turret = spec
            .prefer_turret
            .filter(|_| turret_mask.any)
            .and_then(|want_turret| {
                root_joints.as_deref().map(|joints| TurretCtx {
                    joints,
                    mask: &turret_mask,
                    want_turret,
                })
            });
        let aligned = !spec.override_parent
            && seg.attach.roll == 0
            && seg.attach.yaw == 0
            && seg.attach.pitch == 0;
        let mut used_p = BTreeSet::new();
        let mut used_q = BTreeSet::new();
        let mut mount = if aligned {
            collect_aligned_contacts(
                pv,
                cv,
                spec.parent_target,
                spec.child_target,
                target,
                turret,
                &mut used_p,
                &mut used_q,
            )
        } else {
            Vec::new()
        };
        if mount.len() < target {
            let rem = target - mount.len();
            let p_near = collect_parent_near(pv, spec.parent_target, rem, turret, &used_p);
            let q_near = pick_near_band(cv, spec.child_target, rem, &mut |c| !used_q.contains(&c));
            for (p, (_, q)) in p_near.into_iter().zip(q_near.into_iter()) {
                if used_p.insert(p) {
                    if used_q.insert(q) {
                        mount.push((p, q));
                    } else {
                        used_p.remove(&p);
                    }
                }
            }
        }
        if mount.is_empty() {
            continue;
        }
        let seed = super::super::structure::pivot_seed(seg);
        let probe = Joints::bind(
            cv,
            vec![spec.base_name.clone()],
            vec![0; cv.voxels()],
            Vec::new(),
            Vec::new(),
        )?;
        let mut seeds: Vec<Cell> = mount.iter().map(|&(_, q)| q).collect();
        let mut report = joint_connectivity(cv, &mut bufs, seed, 0, &seeds, &probe);
        let mut extra = 0usize;
        while report.detached > 0 && extra < 64 {
            let Some(q_best) = best_unreached(cv, bufs.reached_cols(), spec.child_target, &used_q)
            else {
                break;
            };
            let p_want = if aligned {
                [
                    i32::from(q_best[0]) + spec.parent_target[0] - spec.child_target[0],
                    i32::from(q_best[1]) + spec.parent_target[1] - spec.child_target[1],
                    i32::from(q_best[2]) + spec.parent_target[2] - spec.child_target[2],
                ]
            } else {
                spec.parent_target
            };
            let Some(&p_best) = collect_parent_near(pv, p_want, 1, turret, &used_p).first() else {
                break;
            };
            used_p.insert(p_best);
            used_q.insert(q_best);
            mount.push((p_best, q_best));
            seeds.push(q_best);
            extra += 1;
            report = joint_connectivity(cv, &mut bufs, seed, 0, &seeds, &probe);
        }
        let mount_min = min_mount_links(child_solid, mount.len());
        let mut bound = Joints::bind(
            cv,
            vec![spec.base_name.clone()],
            vec![0; cv.voxels()],
            Vec::new(),
            mount,
        )?;
        if spec.override_parent {
            bound.mount_parent =
                Some(u8::try_from(spec.parent).map_err(|_| "parent frame exceeds u8".to_string())?);
        }
        bound.mount_min = mount_min;
        let final_report = joint_connectivity(cv, &mut bufs, seed, 0, &seeds, &bound);
        if !final_report.core_alive || final_report.detached != 0 {
            return Err(format!("unsupported stock segment {}", spec.base_name));
        }
        planned[frame] = true;
        plan.push((frame, Arc::new(bound)));
        added = true;
    }

    if added {
        plan.sort_by_key(|&(frame, _)| frame);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::blast::{BlastRange, SnapshotLimits};
    use modding::{explosion::ExplosionConfig, range::RangeLayout};

    const LEGACY_RIGS: [RangeUnitKind; 8] = [
        RangeUnitKind::Tank,
        RangeUnitKind::LightningTank,
        RangeUnitKind::Spider,
        RangeUnitKind::Commander,
        RangeUnitKind::Strider,
        RangeUnitKind::Walker04,
        RangeUnitKind::ArtilleryTurretT3,
        RangeUnitKind::GrebenStorage,
    ];

    fn field(kind: RangeUnitKind, linked: bool) -> BlastRange {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut l = RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/fleet/meridian/scene.ron"
        ))
        .unwrap();
        l.clear_unit_bodies();
        l.units[0].kind = kind;
        l.units[0].at = [256, 80, 256];
        l.linked_parts = linked;
        let mut r = BlastRange::with_layout(c, l).unwrap();
        r.control();
        r
    }

    fn restored(r: &BlastRange) -> BlastRange {
        let b = BlastRange::restore_with_limits(
            r.config.clone(),
            &r.snapshot(),
            SnapshotLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(b.state_hash(), r.state_hash());
        b
    }

    fn cut(r: &mut BlastRange, frame: usize, cells: &[Cell]) {
        let u = &mut r.units[0];
        let (a, b) = (u.removed.len(), u.seg_removed.len());
        for c in cells.iter().copied().collect::<BTreeSet<Cell>>() {
            let [x, y, z] = c.map(usize::from);
            if frame == 0 {
                assert!(u.body.remove(x, y, z));
                u.removed.push(c);
            } else {
                assert!(u.body.segments[frame - 1].body.remove(x, y, z));
                u.seg_removed.push(((frame - 1) as u8, c));
            }
            u.revision += 1;
            u.geom_rev += 1;
        }
        r.matter.annihilate_removed(0, u, a, b);
        u.refresh_damage(0);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn legacy_eight_rigs_bind_in_order_with_unique_intact_mounts() {
        for k in LEGACY_RIGS {
            let spec = modding::assembly::stock(k).expect("registered stock root plan");
            let mut a = RangeUnit::of_kind(k, [128, 80, 128]);
            let mut b = RangeUnit::of_kind(k, [128, 80, 128]);
            let mut plan = compile(&a.body, spec).unwrap();
            extend_plan(&a.body, &mut plan).unwrap();
            assert!(
                plan.windows(2).all(|w| w[0].0 < w[1].0),
                "{k:?} plan frames not strictly ordered"
            );
            a.link_stock();
            b.link_stock();
            assert!(Arc::ptr_eq(
                a.body.joints.as_ref().unwrap(),
                b.body.joints.as_ref().unwrap()
            ));
            let mut names = BTreeSet::new();
            for name in a.body.joints.as_ref().unwrap().names() {
                names.insert(name.clone());
            }
            for (i, seg) in a.body.segments.iter().enumerate() {
                if seg.body.solid_count() == 0 {
                    assert!(
                        seg.body.joints.is_none(),
                        "{k:?} empty seg {i} should fall through"
                    );
                    continue;
                }
                let j = seg
                    .body
                    .joints
                    .as_ref()
                    .unwrap_or_else(|| panic!("{k:?} seg {i} missing joints"));
                assert!(Arc::ptr_eq(
                    j,
                    b.body.segments[i].body.joints.as_ref().unwrap()
                ));
                assert!(names.insert(j.names()[0].clone()), "{k:?} duplicate name");
                let parent = a.support_parent(i);
                assert!(
                    parent <= i,
                    "{k:?} seg {i} parent {parent} not before child"
                );
                let pv = &local(&a.body, parent).unwrap().vol;
                let cv = &seg.body.vol;
                assert!(!j.mount().is_empty(), "{k:?} seg {i} empty mount");
                let mut ps = BTreeSet::new();
                let mut qs = BTreeSet::new();
                for &(p, q) in j.mount() {
                    assert!(ps.insert(p), "{k:?} seg {i} repeated parent anchor");
                    assert!(qs.insert(q), "{k:?} seg {i} repeated child anchor");
                    assert!(
                        pv.get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2])),
                        "{k:?} seg {i} unoccupied parent anchor"
                    );
                    assert!(
                        cv.get(usize::from(q[0]), usize::from(q[1]), usize::from(q[2])),
                        "{k:?} seg {i} unoccupied child anchor"
                    );
                }
                if seg.body.solid_count() > 64 {
                    assert!(
                        j.mount_min >= 2,
                        "{k:?} seg {i} metal part needs mount_min >= 2"
                    );
                } else {
                    assert_eq!(j.mount_min, 1, "{k:?} seg {i} tiny trim mount_min");
                }
                assert!(usize::from(j.mount_min) <= j.mount().len());
                assert_eq!(
                    a.segment_loose_mask(i).solid_count(),
                    0,
                    "{k:?} seg {i} not intact"
                );
            }
        }
    }

    #[test]
    fn legacy_walker_leg_parent_chains_and_independent_armor_caps() {
        for k in [
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Walker04,
            RangeUnitKind::Commander,
        ] {
            let mut u = RangeUnit::of_kind(k, [128, 80, 128]);
            u.link_stock();
            assert!(!u.body.legs.is_empty(), "{k:?}");
            for leg in &u.body.legs {
                let thigh = usize::from(leg.thigh);
                let shin = usize::from(leg.shin);
                assert_eq!(u.support_parent(thigh), 0, "{k:?}");
                assert_eq!(u.support_parent(shin), thigh + 1, "{k:?}");
                if let Some(kb) = leg.knee_ball.map(usize::from) {
                    assert_eq!(u.support_parent(kb), thigh + 1, "{k:?}");
                }
                if let Some(ab) = leg.ankle_ball.map(usize::from) {
                    assert_eq!(u.support_parent(ab), shin + 1, "{k:?}");
                }
                if let Some(foot) = leg.foot.map(usize::from) {
                    assert_eq!(u.support_parent(foot), shin + 1, "{k:?}");
                }
            }
        }

        let mut r = field(RangeUnitKind::Strider, true);
        let leg0 = r.units[0].body.legs[0];
        let kb = usize::from(leg0.knee_ball.unwrap());
        let kb_child: Vec<Cell> = r.units[0].body.segments[kb]
            .body
            .joints
            .as_ref()
            .unwrap()
            .mount()
            .iter()
            .map(|&(_, q)| q)
            .collect();
        cut(&mut r, kb + 1, &kb_child);
        assert!(r.units[0].seg_gone[kb]);
        assert!(!r.units[0].seg_gone[usize::from(leg0.thigh)]);
        assert!(!r.units[0].seg_gone[usize::from(leg0.shin)]);
        assert!(!r.units[0].seg_gone[usize::from(leg0.foot.unwrap())]);
        assert!(!r.units[0].leg_gone(&leg0));

        let leg1 = r.units[0].body.legs[1];
        let ab = usize::from(leg1.ankle_ball.unwrap());
        let ab_child: Vec<Cell> = r.units[0].body.segments[ab]
            .body
            .joints
            .as_ref()
            .unwrap()
            .mount()
            .iter()
            .map(|&(_, q)| q)
            .collect();
        cut(&mut r, ab + 1, &ab_child);
        assert!(r.units[0].seg_gone[ab]);
        assert!(!r.units[0].seg_gone[usize::from(leg1.foot.unwrap())]);
        assert!(!r.units[0].leg_gone(&leg1));
    }

    #[test]
    fn stripped_hip_and_severed_thigh_drop_descendants_in_same_tick() {
        let mut r = field(RangeUnitKind::Strider, true);
        let leg0 = r.units[0].body.legs[0];
        let thigh0 = usize::from(leg0.thigh);
        let hip_parents: Vec<Cell> = r.units[0].body.segments[thigh0]
            .body
            .joints
            .as_ref()
            .unwrap()
            .mount()
            .iter()
            .map(|&(p, _)| p)
            .collect();
        cut(&mut r, 0, &hip_parents);
        assert!(r.units[0].seg_gone[thigh0]);
        assert!(r.units[0].seg_gone[usize::from(leg0.shin)]);
        assert!(r.units[0].seg_gone[usize::from(leg0.knee_ball.unwrap())]);
        assert!(r.units[0].seg_gone[usize::from(leg0.ankle_ball.unwrap())]);
        assert!(r.units[0].seg_gone[usize::from(leg0.foot.unwrap())]);
        assert!(r.units[0].leg_gone(&leg0));
        let _ = restored(&r);

        let leg1 = r.units[0].body.legs[1];
        let thigh1 = usize::from(leg1.thigh);
        let shin1 = usize::from(leg1.shin);
        let shin_on_thigh: Vec<Cell> = r.units[0].body.segments[shin1]
            .body
            .joints
            .as_ref()
            .unwrap()
            .mount()
            .iter()
            .map(|&(p, _)| p)
            .collect();
        cut(&mut r, thigh1 + 1, &shin_on_thigh);
        assert!(!r.units[0].seg_gone[thigh1]);
        assert!(r.units[0].seg_gone[shin1]);
        assert!(r.units[0].seg_gone[usize::from(leg1.ankle_ball.unwrap())]);
        assert!(r.units[0].seg_gone[usize::from(leg1.foot.unwrap())]);
        assert!(r.units[0].leg_gone(&leg1));

        let mut tank = field(RangeUnitKind::Tank, true);
        let plate5_parents: Vec<Cell> = tank.units[0].body.segments[4]
            .body
            .joints
            .as_ref()
            .unwrap()
            .mount()
            .iter()
            .map(|&(p, _)| p)
            .collect();
        cut(&mut tank, 0, &plate5_parents);
        assert!(tank.units[0].seg_gone[4]);
        for pod in 6..=8 {
            assert!(
                tank.units[0].seg_gone[pod],
                "tank pod {pod} must drop with plate #5"
            );
        }
    }

    #[test]
    fn damage_to_one_pin_holds_and_single_cell_cannot_hold_metal_part() {
        let mut r = field(RangeUnitKind::Tank, true);
        let j = r.units[0].body.segments[0].body.joints.clone().unwrap();
        assert!(j.mount().len() >= 10);
        assert!(j.mount_min >= 2);
        cut(&mut r, 0, &[j.mount()[0].0]);
        assert!(!r.units[0].seg_gone[0]);
        assert_eq!(r.units[0].segment_loose_mask(0).solid_count(), 0);

        let all_but_one_child: Vec<Cell> = j.mount()[1..].iter().map(|&(_, q)| q).collect();
        cut(&mut r, 1, &all_but_one_child);
        assert!(
            r.units[0].seg_gone[0],
            "single remaining pin must not hold heavy plate"
        );
    }

    #[test]
    fn fall_through_for_empty_segments_and_strict_baked_plans_preserved() {
        let mut cmd = RangeUnit::of_kind(RangeUnitKind::Commander, [128, 80, 128]);
        cmd.link_stock();
        for idx in 18..26 {
            assert_eq!(cmd.body.segments[idx].body.solid_count(), 0);
            assert!(cmd.body.segments[idx].body.joints.is_none());
        }

        let spec = modding::assembly::stock(RangeUnitKind::Tank).unwrap();
        let mut body = RangeUnit::of_kind(RangeUnitKind::Tank, [128, 80, 128]).body;
        let mut plan = compile(&body, spec).unwrap();
        let (nx, ny, nz) = (
            usize::from(body.segments[4].body.vol.nx),
            usize::from(body.segments[4].body.vol.ny),
            usize::from(body.segments[4].body.vol.nz),
        );
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    body.segments[4].body.remove(x, y, z);
                }
            }
        }
        extend_plan(&body, &mut plan).unwrap();
        assert!(!plan.iter().any(|&(f, _)| f == 5));
        for child_frame in [7, 8, 9] {
            assert!(
                !plan.iter().any(|&(f, _)| f == child_frame),
                "child frame {child_frame} with empty parent should fall through"
            );
        }

        for baked in [
            RangeUnitKind::Meridian,
            RangeUnitKind::Fumarole,
            RangeUnitKind::Iris,
        ] {
            let bspec = modding::assembly::stock(baked).unwrap();
            let u = RangeUnit::of_kind(baked, [128, 80, 128]);
            let mut p = compile(&u.body, bspec).unwrap();
            let before = p.len();
            extend_plan(&u.body, &mut p).unwrap();
            assert_eq!(p.len(), before, "{baked:?} baked plan must not change");
            for &(_, ref j) in &p {
                assert_eq!(j.mount_parent, None);
                assert_eq!(j.mount_min, 1);
            }
        }
    }
}
