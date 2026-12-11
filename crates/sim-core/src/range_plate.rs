//! Bounded gravity failure for authored elevated plates. Connectivity alone
//! cannot tell a three-legged roof from a four-legged one: the plate can still
//! reach ground while a corner is carrying more bending load than it can bear.
use modding::range::{RangeBlock, RangeLayout};
use std::collections::{BTreeMap, BTreeSet};
use voxel::{
    bodies::Bodies,
    store::{Mat, AIR},
    world::Edit,
    World,
};

struct Support<'a> {
    block: &'a RangeBlock,
    centre: [i32; 2],
    area: u32,
}

fn support<'a>(w: &World, b: &'a RangeBlock, roof: &RangeBlock) -> Support<'a> {
    let x0 = b.min[0].max(roof.min[0]).max(0) as u32;
    let x1 = b.max[0].min(roof.max[0]).max(0) as u32;
    let z0 = b.min[2].max(roof.min[2]).max(0) as u32;
    let z1 = b.max[2].min(roof.max[2]).max(0) as u32;
    let mut area = 0;
    // Follow each column to the world foundation, including material changes.
    // A steel cap overlapping the deck is not an independent support when the
    // concrete pier below it has been severed. Stop at the first gap so empty
    // space below broad caps is cheap to reject.
    for z in z0..z1 {
        for x in x0..x1 {
            if (0..roof.min[1] as u32).rev().all(|y| w.solid(x, y, z)) {
                area += 1;
            }
        }
    }
    Support {
        block: b,
        centre: [(x0 as i32 + x1 as i32) / 2, (z0 as i32 + z1 as i32) / 2],
        area,
    }
}

/// A plate that tears crushes the supports too weak to carry it
/// (ADR-439). Their matter crumbles: each cell joins `crumbs`, which the
/// caller turns into pieces or sinks, and leaves the world through the
/// lane of transfers ahead of the plate's own digs (ADR-431) — or the
/// plate would bake onto the stump the moment it starts to fall. Inside
/// the slab's box the slab's material is the slab: it stays with a
/// quadrant that holds or falls with the one that tears. A cell already
/// leaving the world, as a body's source or as a crumb, is not taken
/// twice, and the world's frame is never taken (ADR-433).
fn collect_crush_cells<'a>(
    w: &World,
    roof: &RangeBlock,
    weak: impl Iterator<Item = &'a Support<'a>>,
    crumb_room: usize,
    canopy_pulverize_mask: u32,
) -> Result<Vec<([u32; 3], Mat)>, ()> {
    let mut leaving = BTreeSet::new();
    for e in w.transfers() {
        if e.mat == AIR {
            leaving.insert([e.x, e.y, e.z]);
        } else {
            leaving.remove(&[e.x, e.y, e.z]);
        }
    }
    // By cell, not by support: overlapping supports share cells.
    let mut cells = BTreeMap::new();
    for s in weak {
        for y in s.block.min[1].max(0)..s.block.max[1].min(roof.max[1]) {
            for z in
                s.block.min[2].max(roof.min[2] - 16).max(0)..s.block.max[2].min(roof.max[2] + 16)
            {
                for x in s.block.min[0].max(roof.min[0] - 16).max(0)
                    ..s.block.max[0].min(roof.max[0] + 16)
                {
                    let p = [x as u32, y as u32, z as u32];
                    let m = w.material(p[0], p[1], p[2]);
                    if m == s.block.material
                        && !(m == roof.material && roof.contains([x, y, z]))
                        && !w.on_frame(p[0], p[1], p[2])
                        && !leaving.contains(&p)
                    {
                        let pulverizes = canopy_pulverize_mask != 0
                            && m < 32
                            && (canopy_pulverize_mask & (1u32 << m)) != 0;
                        if crumb_room == 0 && !pulverizes {
                            return Err(());
                        }
                        cells.insert(p, m);
                    }
                }
            }
        }
    }
    Ok(cells.into_iter().collect())
}

fn box_touches_world_frame(
    w: &World,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    z0: i32,
    z1: i32,
    mat: Mat,
) -> bool {
    let (nx, ny, nz) = (w.nx as i32, w.ny as i32, w.nz as i32);
    let (xa, xb) = (x0.max(0), x1.min(nx));
    let (ya, yb) = (y0.max(0), y1.min(ny));
    let (za, zb) = (z0.max(0), z1.min(nz));
    if xa >= xb || ya >= yb || za >= zb {
        return false;
    }
    if ya > 0 && xa > 0 && xb < nx && za > 0 && zb < nz {
        return false;
    }
    let live = |x: i32, y: i32, z: i32| -> bool {
        let (ux, uy, uz) = (x as u32, y as u32, z as u32);
        w.on_frame(ux, uy, uz) && w.material(ux, uy, uz) == mat && !w.has_pending_dig(ux, uy, uz)
    };
    if ya == 0 {
        for z in za..zb {
            for x in xa..xb {
                if live(x, 0, z) {
                    return true;
                }
            }
        }
    }
    for &fx in &[0, nx - 1] {
        if fx >= xa && fx < xb {
            for y in ya..yb {
                for z in za..zb {
                    if live(fx, y, z) {
                        return true;
                    }
                }
            }
        }
    }
    for &fz in &[0, nz - 1] {
        if fz >= za && fz < zb {
            for y in ya..yb {
                for x in xa..xb {
                    if live(x, y, fz) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn quadrant_touches_frame(
    layout: &RangeLayout,
    w: &World,
    roof: &RangeBlock,
    x0: i32,
    x1: i32,
    z0: i32,
    z1: i32,
) -> bool {
    let foot = [
        if x0 == roof.min[0] { x0 - 16 } else { x0 },
        if x1 == roof.max[0] { x1 + 16 } else { x1 },
        if z0 == roof.min[2] { z0 - 16 } else { z0 },
        if z1 == roof.max[2] { z1 + 16 } else { z1 },
    ];
    let (nx, nz) = (w.nx as i32, w.nz as i32);
    if roof.min[1] > 0 && foot[0] > 0 && foot[1] < nx && foot[2] > 0 && foot[3] < nz {
        return false;
    }
    if box_touches_world_frame(w, x0, x1, roof.min[1], roof.max[1], z0, z1, roof.material) {
        return true;
    }
    for fitting in layout.blocks.iter().filter(|b| {
        b.material != 0
            && b.min[1] == roof.max[1]
            && b.max[1] - b.min[1] <= 32
            && b.min[0] < x1
            && b.max[0] > x0
            && b.min[2] < z1
            && b.max[2] > z0
    }) {
        if box_touches_world_frame(
            w,
            fitting.min[0].max(foot[0]),
            fitting.max[0].min(foot[1]),
            fitting.min[1],
            fitting.max[1],
            fitting.min[2].max(foot[2]),
            fitting.max[2].min(foot[3]),
            fitting.material,
        ) {
            return true;
        }
    }
    false
}

/// Fracture plate quadrants whose bending span exceeds their material limit.
/// Material strength/density and plate thickness set the allowable span;
/// support cross-section sets the compressive capacity. Only plates near this
/// tick's edits are visited, so the kilometre map has no per-frame plate pass.
/// The supports a tearing plate crushes go to `crumbs`.
fn plan_roof_quadrants(
    layout: &RangeLayout,
    w: &World,
    roof: &RangeBlock,
    thick: i32,
    failing_headers: &[(i32, i32, i32, i32, i32, i32)],
) -> Vec<(Vec<(u32, u32, u32)>, i32, i32)> {
    let mut planned_quadrants: Vec<(Vec<(u32, u32, u32)>, i32, i32)> = Vec::new();
    for &(x0, x1, z0, z1, dx, dz) in failing_headers {
        let mut cells = Vec::with_capacity(((x1 - x0) * (z1 - z0) * thick) as usize);
        for yy in roof.min[1]..roof.max[1] {
            for zz in z0..z1 {
                for xx in x0..x1 {
                    let (ux, uy, uz) = (xx as u32, yy as u32, zz as u32);
                    if w.material(ux, uy, uz) == roof.material && !w.has_pending_dig(ux, uy, uz) {
                        cells.push((ux, uy, uz));
                    }
                }
            }
        }
        if cells.is_empty() {
            continue;
        }
        let foot = [
            if x0 == roof.min[0] { x0 - 16 } else { x0 },
            if x1 == roof.max[0] { x1 + 16 } else { x1 },
            if z0 == roof.min[2] { z0 - 16 } else { z0 },
            if z1 == roof.max[2] { z1 + 16 } else { z1 },
        ];
        for fitting in layout.blocks.iter().filter(|b| {
            b.material != 0
                && b.min[1] == roof.max[1]
                && b.max[1] - b.min[1] <= 32
                && b.min[0] < x1
                && b.max[0] > x0
                && b.min[2] < z1
                && b.max[2] > z0
        }) {
            for yy in fitting.min[1]..fitting.max[1] {
                for zz in fitting.min[2].max(foot[2])..fitting.max[2].min(foot[3]) {
                    for xx in fitting.min[0].max(foot[0])..fitting.max[0].min(foot[1]) {
                        let (ux, uy, uz) = (xx as u32, yy as u32, zz as u32);
                        if w.material(ux, uy, uz) == fitting.material
                            && !w.has_pending_dig(ux, uy, uz)
                        {
                            cells.push((ux, uy, uz));
                        }
                    }
                }
            }
        }
        cells.sort_unstable();
        cells.dedup();
        if cells.iter().any(|&(x, y, z)| w.on_frame(x, y, z)) {
            continue;
        }
        if voxel::bodies::Body::from_world_cells(w, &cells).is_none() {
            continue;
        }
        planned_quadrants.push((cells, dx, dz));
    }
    planned_quadrants
}

fn count_crush_pieces(
    crush_cells: &[([u32; 3], Mat)],
    fragment_side: u8,
    canopy_pulverize_mask: u32,
) -> usize {
    if canopy_pulverize_mask == 0 {
        crate::burst::Bursts::pieces_needed(crush_cells, fragment_side)
    } else {
        let non_pulv: Vec<([u32; 3], Mat)> = crush_cells
            .iter()
            .copied()
            .filter(|&(_, m)| m >= 32 || (canopy_pulverize_mask & (1u32 << m)) == 0)
            .collect();
        if non_pulv.is_empty() {
            0
        } else {
            crate::burst::Bursts::pieces_needed(&non_pulv, fragment_side)
        }
    }
}

#[cfg(test)]
pub(super) fn fracture(
    layout: &RangeLayout,
    w: &mut World,
    bodies: &mut Bodies,
    edits: &[Edit],
    crumbs: &mut Vec<([u32; 3], Mat)>,
    material: impl Fn(u16) -> Option<(u32, u32, u32)>,
) -> usize {
    let mut room = usize::MAX;
    let mut deferred = Vec::new();
    fracture_iter_budgeted(
        layout,
        w,
        bodies,
        edits.iter().copied(),
        crumbs,
        &mut room,
        usize::MAX,
        2,
        0,
        &mut deferred,
        material,
    )
}

/// A block the plate check treats as a roof. Long narrow spans use the
/// same maximum cell budget as square roofs.
fn is_roof(roof: &RangeBlock) -> bool {
    let sx = roof.max[0] - roof.min[0];
    let sz = roof.max[2] - roof.min[2];
    let thick = roof.max[1] - roof.min[1];
    (48..=512).contains(&sx)
        && (48..=512).contains(&sz)
        && sx * sz <= 256 * 256
        && (2..=12).contains(&thick)
        && roof.min[1] > 8
}
/// Whether an edit makes the plate check look at this roof.
fn under(roof: &RangeBlock, e: &Edit) -> bool {
    (e.x as i32) >= roof.min[0]
        && (e.x as i32) < roof.max[0]
        && (e.z as i32) >= roof.min[2]
        && (e.z as i32) < roof.max[2]
        && (e.y as i32) <= roof.max[1]
}
/// The lowest edit in each tile of `1 << EditTiles::SHIFT` columns: a roof
/// over no tile that holds an edit at or below its top has no edit under
/// it, and the exact test is skipped for it.
struct EditTiles(BTreeMap<[i32; 2], i32>);
impl EditTiles {
    const SHIFT: i32 = 4;
    fn of(edits: impl Iterator<Item = Edit>) -> Self {
        let mut tiles = BTreeMap::new();
        // Edits come in runs on one tile (a drain in cell order): a run
        // is folded before it reaches the map.
        let mut run: Option<([i32; 2], i32)> = None;
        for e in edits {
            let key = [e.x as i32 >> Self::SHIFT, e.z as i32 >> Self::SHIFT];
            match &mut run {
                Some((k, low)) if *k == key => *low = (*low).min(e.y as i32),
                _ => {
                    if let Some((k, y)) = run.replace((key, e.y as i32)) {
                        let low = tiles.entry(k).or_insert(i32::MAX);
                        *low = (*low).min(y);
                    }
                }
            }
        }
        if let Some((k, y)) = run {
            let low = tiles.entry(k).or_insert(i32::MAX);
            *low = (*low).min(y);
        }
        Self(tiles)
    }
    /// False only if no edit lies under the roof.
    fn may_reach(&self, roof: &RangeBlock) -> bool {
        let lo = [roof.min[0] >> Self::SHIFT, roof.min[2] >> Self::SHIFT];
        let hi = [
            (roof.max[0] - 1) >> Self::SHIFT,
            (roof.max[2] - 1) >> Self::SHIFT,
        ];
        self.0
            .range([lo[0], i32::MIN]..=[hi[0], i32::MAX])
            .any(|(k, &y)| (lo[1]..=hi[1]).contains(&k[1]) && y <= roof.max[1])
    }
}

/// The roofs the plate check watches, picked out of the layout's blocks
/// once per pass rather than once per edit: a drain after a salvo holds
/// tens of thousands of edits, and a large map thousands of blocks.
pub(super) struct Watch<'a>(Vec<&'a RangeBlock>);
impl<'a> Watch<'a> {
    pub(super) fn of(layout: &'a RangeLayout) -> Self {
        Self(layout.blocks.iter().filter(|b| is_roof(b)).collect())
    }
    /// Whether an edit would make the plate check look at any roof
    /// (ADR-645: such an edit in a waiting region is kept for later).
    pub(super) fn watches(&self, e: &Edit) -> bool {
        self.0.iter().any(|roof| under(roof, e))
    }
}

/// Cloneable traversal keeps plate checks on the same complete batch without
/// allocating a second copy of a possibly million-cell collapse backlog.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn fracture_iter_budgeted(
    layout: &RangeLayout,
    w: &mut World,
    bodies: &mut Bodies,
    edits: impl Iterator<Item = Edit> + Clone,
    crumbs: &mut Vec<([u32; 3], Mat)>,
    crumb_room: &mut usize,
    max_crumb_capacity: usize,
    fragment_side: u8,
    canopy_pulverize_mask: u32,
    deferred: &mut Vec<Edit>,
    material: impl Fn(u16) -> Option<(u32, u32, u32)>,
) -> usize {
    fracture_iter_budgeted_lazy(
        layout,
        w,
        bodies,
        edits,
        crumbs,
        crumb_room,
        &mut (),
        |_, _, _| max_crumb_capacity,
        fragment_side,
        canopy_pulverize_mask,
        deferred,
        |_, m| material(m),
    )
}

/// Evaluates `max_crumb_capacity` lazily (and at most once per call) only when
/// an affected roof actually has failing headers and non-pulverizing weak
/// supports (`upper_bound_pieces > 0`), avoiding debris-pool scans on roof-free
/// layouts and ordinary non-plate collapse edits.
#[allow(clippy::too_many_arguments)]
pub(super) fn fracture_iter_budgeted_lazy<C>(
    layout: &RangeLayout,
    w: &mut World,
    bodies: &mut Bodies,
    edits: impl Iterator<Item = Edit> + Clone,
    crumbs: &mut Vec<([u32; 3], Mat)>,
    crumb_room: &mut usize,
    ctx: &mut C,
    mut max_crumb_capacity: impl FnMut(&mut C, &World, &Bodies) -> usize,
    fragment_side: u8,
    canopy_pulverize_mask: u32,
    deferred: &mut Vec<Edit>,
    material: impl Fn(&C, u16) -> Option<(u32, u32, u32)>,
) -> usize {
    let mut torn = 0;
    if !layout.blocks.iter().any(is_roof) {
        return torn;
    }
    let mut cached_max_crumb_cap: Option<usize> = None;
    let near = EditTiles::of(edits.clone());
    for roof in &layout.blocks {
        let sx = roof.max[0] - roof.min[0];
        let sz = roof.max[2] - roof.min[2];
        let thick = roof.max[1] - roof.min[1];
        if !is_roof(roof) {
            continue;
        }
        let Some((strength, density, bend_span)) = material(ctx, roof.material) else {
            continue;
        };
        if strength == 0 || density == 0 || !near.may_reach(roof) {
            continue;
        }
        let Some(trigger_edit) = edits.clone().find(|e| under(roof, e)) else {
            continue;
        };
        let needed = (sx as u64 * sz as u64 * thick as u64 * density as u64)
            .div_ceil(strength as u64 * 4000) as u32;
        let span = thick
            * if bend_span == 0 {
                4 + (strength / 80).min(16) as i32
            } else {
                bend_span.min(24) as i32
            };
        let supports: Vec<_> = layout
            .blocks
            .iter()
            .filter(|b| {
                b.material != 0
                    && b.max[1] >= roof.min[1]
                    && b.min[1] < roof.min[1]
                    && b.min[0] < roof.max[0]
                    && b.max[0] > roof.min[0]
                    && b.min[2] < roof.max[2]
                    && b.max[2] > roof.min[2]
            })
            .map(|b| support(w, b, roof))
            .collect();
        if supports.is_empty() {
            continue;
        }
        let live: Vec<_> = supports.iter().filter(|s| s.area >= needed).collect();
        // A wholly unsupported roof belongs to the ordinary connectivity
        // solver, which can keep it in one piece.
        if live.is_empty() {
            continue;
        }
        let mx = roof.min[0] + sx / 2;
        let mz = roof.min[2] + sz / 2;
        // First identify failing quadrant headers in O(1) before scanning any
        // 3D roof/fitting volumes or weak-support boxes.
        let mut failing_headers = Vec::with_capacity(4);
        for q in 0..4 {
            let x0 = if q & 1 == 0 { roof.min[0] } else { mx };
            let x1 = if q & 1 == 0 { mx } else { roof.max[0] };
            let z0 = if q & 2 == 0 { roof.min[2] } else { mz };
            let z1 = if q & 2 == 0 { mz } else { roof.max[2] };
            let centre = [(x0 + x1) / 2, (z0 + z1) / 2];
            let nearest = live
                .iter()
                .min_by_key(|s| {
                    let dx = centre[0] - s.centre[0];
                    let dz = centre[1] - s.centre[1];
                    dx * dx + dz * dz
                })
                .unwrap();
            let dx = centre[0] - nearest.centre[0];
            let dz = centre[1] - nearest.centre[1];
            if dx * dx + dz * dz <= span * span {
                continue;
            }
            if bodies.list.iter().any(|b| {
                b.fallen == 0
                    && b.oy <= roof.min[1] as i64
                    && (b.ox..b.ox + i64::from(b.sx)).contains(&i64::from(centre[0]))
                    && (b.oz..b.oz + i64::from(b.sz)).contains(&i64::from(centre[1]))
                    && b.voxels.iter().any(|v| {
                        b.ox + i64::from(v.x) == i64::from(centre[0])
                            && b.oy + i64::from(v.y) == i64::from(roof.min[1])
                            && b.oz + i64::from(v.z) == i64::from(centre[1])
                    })
            }) {
                continue;
            }
            let y = roof.min[1] as u32;
            if w.material(centre[0] as u32, y, centre[1] as u32) != roof.material
                || w.has_pending_dig(centre[0] as u32, y, centre[1] as u32)
            {
                continue;
            }
            if quadrant_touches_frame(layout, w, roof, x0, x1, z0, z1) {
                continue;
            }
            failing_headers.push((x0, x1, z0, z1, dx, dz));
        }
        // Count only resting bodies that still have intact vertical floor support in `w`:
        // if an earlier edit already removed (or queued a dig removing) a resting body's
        // supporting terrain, `Bodies::step` will wake that body (`resting = false`) and
        // let it fall/bake, so its slot is only transiently occupied.
        let resting_bodies = bodies
            .list
            .iter()
            .filter(|b| b.resting && !b.awaiting_removal(w) && !b.can_fall_after_pending_digs(w))
            .count();
        let usable_body_cap = bodies.max_bodies.saturating_sub(resting_bodies);
        if failing_headers.is_empty() || usable_body_cap == 0 {
            continue;
        }
        // Check BOTH permanent capacity limits (`usable_body_cap` and `max_crumb_capacity`)
        // BEFORE any transient deferral so neither a falling body nor `*crumb_room == 0`
        // can ever requeue a request that permanently exceeds total usable capacity.
        let mut planned_opt = None;
        if failing_headers.len() > usable_body_cap {
            let planned =
                plan_roof_quadrants(layout, w, roof, thick, &failing_headers);
            if planned.is_empty() || planned.len() > usable_body_cap {
                continue;
            }
            planned_opt = Some(planned);
        }
        let needed_bodies = planned_opt
            .as_ref()
            .map_or(failing_headers.len(), Vec::len);

        let has_weak = supports.iter().any(|s| s.area < needed);
        let mut upper_bound_pieces = 0usize;
        if has_weak {
            for s in supports.iter().filter(|s| s.area < needed) {
                let m = s.block.material;
                let pulverizes = canopy_pulverize_mask != 0
                    && m < 32
                    && (canopy_pulverize_mask & (1u32 << m)) != 0;
                if pulverizes {
                    continue;
                }
                let x_lo = s.block.min[0].max(roof.min[0] - 16).max(0);
                let x_hi = s.block.max[0].min(roof.max[0] + 16);
                let y_lo = s.block.min[1].max(0);
                let y_hi = s.block.max[1].min(roof.max[1]);
                let z_lo = s.block.min[2].max(roof.min[2] - 16).max(0);
                let z_hi = s.block.max[2].min(roof.max[2] + 16);
                if x_hi > x_lo && y_hi > y_lo && z_hi > z_lo {
                    let vol = (x_hi - x_lo) as usize
                        * (y_hi - y_lo) as usize
                        * (z_hi - z_lo) as usize;
                    upper_bound_pieces = upper_bound_pieces.saturating_add(vol);
                }
            }
        }
        let mut crush_opt: Option<(Vec<([u32; 3], Mat)>, usize)> = if !has_weak {
            Some((Vec::new(), 0))
        } else if upper_bound_pieces == 0 {
            None
        } else {
            let max_crumb_cap =
                *cached_max_crumb_cap.get_or_insert_with(|| max_crumb_capacity(ctx, w, bodies));
            if max_crumb_cap == 0 {
                let Ok(cells) = collect_crush_cells(
                    w,
                    roof,
                    supports.iter().filter(|s| s.area < needed),
                    0,
                    canopy_pulverize_mask,
                ) else {
                    continue;
                };
                Some((cells, 0))
            } else if upper_bound_pieces > max_crumb_cap {
                let cells = collect_crush_cells(
                    w,
                    roof,
                    supports.iter().filter(|s| s.area < needed),
                    usize::MAX,
                    canopy_pulverize_mask,
                )
                .expect("unbounded scan cannot abort");
                let pieces = count_crush_pieces(&cells, fragment_side, canopy_pulverize_mask);
                if pieces > max_crumb_cap {
                    continue;
                }
                Some((cells, pieces))
            } else {
                None
            }
        };

        // Both permanent limits are now certified (`needed_bodies <= usable_body_cap`
        // and `crush_pieces <= max_crumb_capacity`). Any remaining shortage is purely
        // transient (falling bodies or active fragments in flight).
        if bodies.list.len() + needed_bodies > bodies.max_bodies {
            deferred.push(trigger_edit);
            continue;
        }
        let (crush_cells, crush_pieces) = match crush_opt.take() {
            Some((cells, pieces)) => {
                if pieces > *crumb_room {
                    deferred.push(trigger_edit);
                    continue;
                }
                (cells, pieces)
            }
            None => {
                let scan_room = if *crumb_room == 0 { 0 } else { usize::MAX };
                let Ok(cells) = collect_crush_cells(
                    w,
                    roof,
                    supports.iter().filter(|s| s.area < needed),
                    scan_room,
                    canopy_pulverize_mask,
                ) else {
                    deferred.push(trigger_edit);
                    continue;
                };
                let pieces = count_crush_pieces(&cells, fragment_side, canopy_pulverize_mask);
                debug_assert!(cached_max_crumb_cap.is_none_or(|cap| pieces <= cap));
                if pieces > *crumb_room {
                    deferred.push(trigger_edit);
                    continue;
                }
                (cells, pieces)
            }
        };

        let planned_quadrants = planned_opt
            .unwrap_or_else(|| plan_roof_quadrants(layout, w, roof, thick, &failing_headers));
        if planned_quadrants.is_empty() || planned_quadrants.len() > usable_body_cap {
            continue;
        }
        if bodies.list.len() + planned_quadrants.len() > bodies.max_bodies {
            deferred.push(trigger_edit);
            continue;
        }
        *crumb_room -= crush_pieces;
        for &(p, _) in &crush_cells {
            w.queue_transfer(Edit::dig(p[0], p[1], p[2]));
        }
        crumbs.extend(crush_cells);
        for (cells, dx, dz) in planned_quadrants {
            let ok = bodies.detach(w, &cells);
            debug_assert!(ok, "preflighted quadrant detachment must succeed");
            if ok {
                let b = bodies.list.last_mut().unwrap();
                if dx.abs() >= dz.abs() {
                    b.tilt(2, -dx.signum());
                } else {
                    b.tilt(1, dz.signum());
                }
                torn += 1;
            }
        }
    }
    torn
}

#[cfg(test)]
mod tests {
    use super::*;
    use fx::Fx;
    use voxel::Generator;

    struct Canopy {
        blocks: Vec<RangeBlock>,
    }
    impl Generator for Canopy {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if y < 5 {
                return 1;
            }
            self.blocks
                .iter()
                .rev()
                .find(|b| b.contains([x as i32, y as i32, z as i32]))
                .map_or(0, |b| b.material)
        }
    }
    fn fixture(mat: u16) -> (RangeLayout, World, Bodies) {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.blocks = vec![
            RangeBlock {
                min: [40, 5, 35],
                max: [50, 52, 45],
                material: mat,
            },
            RangeBlock {
                min: [40, 5, 110],
                max: [50, 52, 120],
                material: mat,
            },
            RangeBlock {
                min: [140, 5, 35],
                max: [150, 52, 45],
                material: mat,
            },
            RangeBlock {
                min: [140, 5, 110],
                max: [150, 52, 120],
                material: mat,
            },
            RangeBlock {
                min: [20, 52, 20],
                max: [180, 60, 134],
                material: mat,
            },
        ];
        let world = World::new(
            224,
            80,
            160,
            100_000,
            Box::new(Canopy {
                blocks: layout.blocks.clone(),
            }),
        );
        (layout, world, Bodies::new(16, Fx::from_ratio(20, 900)))
    }
    fn cut(w: &mut World, at: [u32; 2]) {
        for z in at[1]..at[1] + 10 {
            for x in at[0]..at[0] + 10 {
                w.queue_edit(Edit::dig(x, 30, z));
            }
        }
        w.flush();
    }
    #[test]
    fn long_bridge_counts_overlapping_piers_and_not_their_floating_caps() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.blocks = vec![
            RangeBlock {
                min: [40, 5, 43],
                max: [60, 94, 103],
                material: 2,
            },
            RangeBlock {
                min: [415, 5, 52],
                max: [427, 94, 68],
                material: 2,
            },
            RangeBlock {
                min: [45, 78, 38],
                max: [70, 96, 108],
                material: 3,
            },
            RangeBlock {
                min: [405, 78, 38],
                max: [440, 96, 108],
                material: 3,
            },
            RangeBlock {
                min: [55, 90, 48],
                max: [425, 101, 98],
                material: 3,
            },
        ];
        let mut w = World::new(
            512,
            128,
            160,
            200_000,
            Box::new(Canopy {
                blocks: layout.blocks.clone(),
            }),
        );
        let mut bodies = Bodies::new(16, Fx::from_ratio(20, 900));
        let materials = |mat| match mat {
            2 => Some((140, 240, 5)),
            3 => Some((500, 785, 10)),
            _ => None,
        };
        w.queue_dig(415, 30, 52);
        w.flush();
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                materials
            ),
            0,
            "a small chip must not break the intact span"
        );
        for z in 52..68 {
            for x in 415..427 {
                w.queue_dig(x, 30, z);
            }
        }
        w.flush();
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                materials
            ),
            2,
            "the severed pier and its steel cap must not support the right half"
        );
        while w.queued() > 0 {
            w.flush();
        }
        for _ in 0..24 {
            bodies.step(&mut w);
        }
        assert!(
            bodies
                .list
                .iter()
                .any(|b| b.fallen > 0 && b.tilt_angle.abs() > 100),
            "the broken span must tip and descend"
        );
        let slab = bodies.list.iter().find(|b| b.tilt_axis == 2).unwrap();
        let end_y = |x| {
            slab.world_of(voxel::bodies::BodyVoxel {
                x,
                y: 0,
                z: 0,
                mat: 0,
            })
            .1
        };
        assert!(
            end_y(slab.sx - 1) < end_y(0),
            "free end must drop below the end next to the surviving pier"
        );
        assert_eq!(
            w.material(350, 95, 60),
            0,
            "detached deck stayed in the world"
        );
    }
    #[test]
    fn exhausted_body_pool_keeps_the_plate_and_support_stump() {
        let (layout, mut w, mut bodies) = fixture(2);
        bodies.max_bodies = 0;
        cut(&mut w, [40, 35]);
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                |_| Some((140, 240, 5))
            ),
            0
        );
        assert_eq!(w.queued(), 0, "refused fracture destroyed its support");
        assert_eq!(w.material(44, 45, 39), 2);
        assert_eq!(w.material(60, 55, 45), 2);
    }

    #[test]
    fn one_lost_concrete_support_tears_and_tips_a_corner() {
        let (layout, mut w, mut bodies) = fixture(2);
        cut(&mut w, [40, 35]);
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                |_| Some((140, 240, 5))
            ),
            1
        );
        assert_eq!(bodies.list[0].voxels.len(), 80 * 57 * 8);
        assert_ne!(bodies.list[0].tilt_axis, 0);
        for _ in 0..16 {
            if w.queued() == 0 {
                break;
            }
            w.flush();
        }
        assert_eq!(w.queued(), 0);
        for _ in 0..24 {
            bodies.step(&mut w);
        }
        assert!(
            bodies.list[0].tilt_angle.abs() > 100,
            "body: {:?}",
            (
                bodies.list[0].tilt_angle,
                bodies.list[0].fallen,
                bodies.list[0].oy,
                w.queued()
            )
        );
        assert!(bodies.list[0].fallen > 0);
    }
    fn count(w: &World, mat: Mat) -> usize {
        let mut n = 0;
        for z in 0..w.nz {
            for y in 0..w.ny {
                for x in 0..w.nx {
                    n += usize::from(w.material(x, y, z) == mat);
                }
            }
        }
        n
    }

    /// **A crushed support crumbles; it does not vanish** (ADR-439).
    /// Every cell a tearing plate takes is in the plate or in the crumbs,
    /// and a weak post under a quadrant that holds leaves the slab over it
    /// whole: inside the slab's box the slab's material is the slab.
    #[test]
    fn a_crushed_support_crumbles_and_leaves_the_slab_over_it() {
        let (mut layout, _, mut bodies) = fixture(2);
        // A post too thin to carry anything, up through the slab, under
        // the quadrant that holds.
        layout.blocks.insert(
            4,
            RangeBlock {
                min: [150, 5, 100],
                max: [152, 60, 102],
                material: 2,
            },
        );
        let mut w = World::new(
            224,
            80,
            160,
            100_000,
            Box::new(Canopy {
                blocks: layout.blocks.clone(),
            }),
        );
        cut(&mut w, [40, 35]);
        let before = count(&w, 2);
        let edits = w.edits().to_vec();
        let mut crumbs = Vec::new();
        assert_eq!(
            fracture(&layout, &mut w, &mut bodies, &edits, &mut crumbs, |_| Some(
                (140, 240, 5)
            )),
            1
        );
        while w.queued() > 0 {
            w.flush();
        }
        let held: usize = bodies.list.iter().map(|b| b.voxels.len()).sum();
        assert_eq!(
            count(&w, 2) + held + crumbs.len(),
            before,
            "matter vanished or doubled"
        );
        // The severed pier, 46 layers of 10×10, and the post below the
        // slab, 47 layers of 2×2.
        assert_eq!(crumbs.len(), 46 * 100 + 47 * 4);
        assert!(crumbs.iter().all(|&(_, m)| m == 2));
        assert_eq!(
            w.material(151, 55, 101),
            2,
            "the post took the slab over it"
        );
    }

    /// **A cell already leaving the world is not taken twice** (ADR-439).
    /// The piece of a pier the cascade tore off this tick holds its own
    /// matter; the crush must not hand the same cells to the crumbs.
    #[test]
    fn a_support_piece_already_falling_is_not_crushed_again() {
        let (layout, mut w, mut bodies) = fixture(2);
        cut(&mut w, [40, 35]);
        for z in 35..45 {
            for x in 40..50 {
                w.queue_dig(x, 20, z);
            }
        }
        w.flush();
        let before = count(&w, 2);
        let piece: Vec<_> = (21..30)
            .flat_map(|y| (35..45).flat_map(move |z| (40..50).map(move |x| (x, y, z))))
            .collect();
        assert!(bodies.detach(&mut w, &piece));
        let edits = w.edits().to_vec();
        let mut crumbs = Vec::new();
        assert_eq!(
            fracture(&layout, &mut w, &mut bodies, &edits, &mut crumbs, |_| Some(
                (140, 240, 5)
            )),
            1
        );
        while w.queued() > 0 {
            w.flush();
        }
        let held: usize = bodies.list.iter().map(|b| b.voxels.len()).sum();
        assert_eq!(
            count(&w, 2) + held + crumbs.len(),
            before,
            "matter vanished or doubled"
        );
        assert_eq!(crumbs.len(), 45 * 100 - 9 * 100);
    }

    /// **A quadrant on the world's frame crushes nothing** (ADR-433,
    /// ADR-439): the frame anchors it, so it cannot tear, and its
    /// supports stay standing.
    #[test]
    fn a_quadrant_on_the_frame_crushes_nothing() {
        let (mut layout, _, mut bodies) = fixture(2);
        layout.blocks[4].min[0] = 0;
        layout.blocks[4].max[0] = 160;
        let mut w = World::new(
            224,
            80,
            160,
            100_000,
            Box::new(Canopy {
                blocks: layout.blocks.clone(),
            }),
        );
        cut(&mut w, [40, 35]);
        let edits = w.edits().to_vec();
        let mut crumbs = Vec::new();
        assert_eq!(
            fracture(&layout, &mut w, &mut bodies, &edits, &mut crumbs, |_| Some(
                (140, 240, 5)
            )),
            0
        );
        assert!(crumbs.is_empty());
        assert_eq!(w.queued(), 0);
        assert_eq!(w.material(44, 45, 39), 2);
    }

    #[test]
    fn steel_span_holds_one_missing_support_but_not_two_on_a_side() {
        let (layout, mut w, mut bodies) = fixture(3);
        cut(&mut w, [40, 35]);
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                |_| Some((500, 785, 10))
            ),
            0
        );
        cut(&mut w, [40, 110]);
        let edits = w.edits().to_vec();
        assert_eq!(
            fracture(
                &layout,
                &mut w,
                &mut bodies,
                &edits,
                &mut Vec::new(),
                |_| Some((500, 785, 10))
            ),
            2
        );
    }

    #[test]
    fn energy_shot_can_trigger_a_plate_fracture_in_the_live_range() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [640, 128, 640];
        layout.course = None;
        layout.units.clear();
        layout.target = [345, 20, 340];
        layout.blocks = vec![RangeBlock {
            min: [320, 5, 320],
            max: [500, 17, 450],
            material: 0,
        }];
        for (x, z) in [(340, 335), (340, 410), (440, 335), (440, 410)] {
            layout.blocks.push(RangeBlock {
                min: [x, 5, z],
                max: [x + 10, 52, z + 10],
                material: 2,
            });
        }
        layout.blocks.push(RangeBlock {
            min: [320, 52, 320],
            max: [480, 60, 434],
            material: 2,
        });
        let mut config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();
        // Keep the live scenario strong enough to sever this support when
        // the stock weapon is rebalanced. The fixture has the same slab
        // thickness and column cross-section as the authored range.
        let authored = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let power = authored.zones[2].scenario.as_ref().unwrap().power_milli;
        config.energy = config.energy * power / 1000;
        config.material_energy_j =
            (u64::from(config.material_energy_j) * u64::from(power) / 1000) as u32;
        let mut sim = super::super::BlastRange::with_layout(config, layout).unwrap();
        let mut tilted = false;
        for _ in 0..300 {
            sim.step();
            tilted |= sim.bodies.list.iter().any(|b| b.tilt_axis != 0);
            if tilted {
                break;
            }
        }
        assert!(tilted, "energy shot never fractured a roof corner: tick={} impact={:?} removed={} bodies={} section={}",
            sim.tick, sim.impact, sim.removed, sim.bodies.list.len(),
            support(&sim.world, &sim.layout.as_ref().unwrap().blocks[1],
                &sim.layout.as_ref().unwrap().blocks[5]).area);
        let mut max_angle = 0;
        let mut max_fall = 0;
        for _ in 0..60 {
            sim.step();
            for b in &sim.bodies.list {
                max_angle = max_angle.max(b.tilt_angle.abs());
                max_fall = max_fall.max(b.fallen);
            }
        }
        assert!(
            max_angle > 100 && max_fall > 0,
            "fractured plate neither tipped nor descended: angle={max_angle} fall={max_fall}"
        );
    }

    #[test]
    fn zero_crumb_room_defers_weak_support_crush_without_dig_put_rollback_loop() {
        let blocks = vec![
            // Strong corner support (`area >= needed`).
            RangeBlock {
                min: [20, 5, 20],
                max: [28, 20, 28],
                material: 2,
            },
            // Weak wooden stump under the opposite corner (`area = 1 < needed`).
            RangeBlock {
                min: [70, 5, 70],
                max: [71, 20, 71],
                material: 5,
            },
            // Thin concrete roof spanning `(20..76, 20..22, 20..76)` (`sx = sz = 56 >= 48`).
            RangeBlock {
                min: [20, 20, 20],
                max: [76, 22, 76],
                material: 2,
            },
        ];
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [96, 48, 96];
        layout.blocks = blocks.clone();
        let mut w = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks }));
        let mut bodies = Bodies::new(16, Fx::from_ratio(98, 400));
        let mats = modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron")).unwrap();

        // Trigger edit under the roof while `crumb_room == 0` (`y = 4` is solid ground in `Canopy`).
        w.queue_dig(50, 4, 50);
        w.flush();
        let trigger = w.edits().to_vec();
        let mut crumbs = Vec::new();
        let mut zero_room = 0usize;
        let mut deferred = Vec::new();
        let torn = fracture_iter_budgeted(
            &layout,
            &mut w,
            &mut bodies,
            trigger.iter().copied(),
            &mut crumbs,
            &mut zero_room,
            16,
            2,
            0,
            &mut deferred,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn, 0);
        assert!(crumbs.is_empty(), "weak support must not crush when crumb_room == 0");
        assert_eq!(w.transfers_queued(), 0, "no dig/put rollback transfers allowed");
        assert_eq!(deferred.len(), 1, "roof must retain one deferred trigger edit");
        assert_eq!(w.material(70, 19, 70), 5, "weak stump stays intact while deferred");

        // Once `crumb_room` opens up, replaying the single deferred edit crushes the
        // weak stump and detaches the failing quadrant cleanly in one pass.
        let mut open_room = 16usize;
        let mut deferred_again = Vec::new();
        let torn2 = fracture_iter_budgeted(
            &layout,
            &mut w,
            &mut bodies,
            deferred.into_iter(),
            &mut crumbs,
            &mut open_room,
            16,
            2,
            0,
            &mut deferred_again,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert!(torn2 > 0);
        assert!(deferred_again.is_empty());
        assert!(!crumbs.is_empty());
        assert!(open_room < 16);
        w.flush_transfers();
        assert_eq!(w.material(70, 19, 70), AIR);
    }

    #[test]
    fn boundary_roof_with_frame_quadrant_detaches_with_single_free_body_slot() {
        struct Canopy {
            blocks: Vec<RangeBlock>,
        }
        impl voxel::Generator for Canopy {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if y < 5 {
                    return 1;
                }
                let p = [x as i32, y as i32, z as i32];
                for b in &self.blocks {
                    if b.material != 0 && b.contains(p) {
                        return b.material;
                    }
                }
                AIR
            }
        }
        // Boundary roof touching `x == 0` (`0..56`, `mx = 28`):
        // - `q = 0` (`0..28, 20..48`): supported by strong pier at `(10..22, 5..20, 26..38)`.
        // - `q = 1` (`28..56, 20..48`): supported by strong pier at `(34..46, 5..20, 26..38)`.
        // - `q = 2` (`0..28, 48..76`): failing span, BUT touches world frame `x == 0` (anchored!).
        // - `q = 3` (`28..56, 48..76`): failing span AND interior (the ONLY detachable quadrant!).
        let blocks = vec![
            RangeBlock {
                min: [10, 5, 26],
                max: [22, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [34, 5, 26],
                max: [46, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [0, 20, 20],
                max: [56, 22, 76],
                material: 2,
            },
        ];
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [96, 48, 96];
        layout.blocks = blocks.clone();
        let mut w = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks }));
        // Allow ONLY 1 body slot (`max_bodies = 1`): `q = 2` touches `x == 0` so preflight
        // must exclude it instead of overcounting 2 failing headers and deferring!
        let mut bodies = Bodies::new(1, Fx::from_ratio(98, 400));
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        w.queue_dig(40, 4, 60);
        w.flush();
        let trigger = w.edits().to_vec();
        let mut crumbs = Vec::new();
        let mut room = 16usize;
        let mut deferred = Vec::new();
        let torn = fracture_iter_budgeted(
            &layout,
            &mut w,
            &mut bodies,
            trigger.iter().copied(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn, 1, "interior quadrant must detach with 1 free body slot");
        assert!(deferred.is_empty(), "frame-anchored quadrant must not trigger false deferral");

        // With `bodies.list` now full (`len == 1 == max_bodies`), an edit under the
        // remaining supported half of the roof (`failing_headers.is_empty()`) must NOT defer!
        w.flush_transfers();
        let mut deferred_intact = Vec::new();
        let torn_intact = fracture_iter_budgeted(
            &layout,
            &mut w,
            &mut bodies,
            [Edit::dig(15, 4, 30)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_intact,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_intact, 0);
        assert!(
            deferred_intact.is_empty(),
            "intact roof with 0 failing quadrants must not defer when body pool is full"
        );

        // And an interior roof with 2 eligible quadrants when `max_bodies == 1` and
        // `bodies.list` is empty exceeds total capacity and must refuse cleanly without
        // deferring forever!
        let blocks2 = vec![
            RangeBlock {
                min: [20, 5, 26],
                max: [32, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [44, 5, 26],
                max: [56, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [10, 20, 20],
                max: [66, 22, 76],
                material: 2,
            },
        ];
        layout.blocks = blocks2.clone();
        let mut w2 = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks: blocks2 }));
        let mut bodies2 = Bodies::new(1, Fx::from_ratio(98, 400));
        let mut deferred_over_cap = Vec::new();
        let torn_over_cap = fracture_iter_budgeted(
            &layout,
            &mut w2,
            &mut bodies2,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_over_cap,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_over_cap, 0);
        assert!(
            deferred_over_cap.is_empty(),
            "2-quadrant tear exceeding total max_bodies = 1 on empty pool must not defer forever"
        );

        // Likewise, with `max_bodies = 2` and 1 retained `resting = true` body standing on
        // intact solid floor `(2, 9, 2)` (`usable_body_cap = 1`), a 2-quadrant tear must refuse
        // permanently instead of deferring; once `(2, 9, 2)` is dug out under that resting body
        // (even before `Bodies::step` clears `resting`!), `can_fall_after_pending_digs` detects
        // that the resting body will wake and defers the 2-quadrant tear instead of discarding it!
        let mut bodies_with_resting = Bodies::new(2, Fx::from_ratio(98, 400));
        w2.queue_edit(Edit::put(2, 9, 2, 2));
        w2.queue_edit(Edit::put(2, 10, 2, 2));
        w2.flush();
        assert!(bodies_with_resting.detach(&mut w2, &[(2, 10, 2)]));
        w2.flush_transfers();
        bodies_with_resting.list[0].fresh = false;
        bodies_with_resting.list[0].resting = true;
        assert!(!bodies_with_resting.list[0].can_fall_after_pending_digs(&w2));
        let mut deferred_resting = Vec::new();
        let torn_resting = fracture_iter_budgeted(
            &layout,
            &mut w2,
            &mut bodies_with_resting,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_resting,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_resting, 0);
        assert!(
            deferred_resting.is_empty(),
            "2-quadrant tear with 1 solidly supported resting body in max_bodies = 2 must not defer forever"
        );
        // A queued conditional no-op dig (`expected_material = 5 != 2`) must leave the intact
        // support classified as permanent while queued.
        w2.queue_edit(Edit::dig_if(2, 9, 2, 5));
        assert!(w2.solid(2, 9, 2) && w2.has_pending_dig(2, 9, 2));
        assert!(!bodies_with_resting.list[0].can_fall_after_pending_digs(&w2));
        let mut deferred_noop_dig = Vec::new();
        let torn_noop_dig = fracture_iter_budgeted(
            &layout,
            &mut w2,
            &mut bodies_with_resting,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_noop_dig,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_noop_dig, 0);
        assert!(
            deferred_noop_dig.is_empty(),
            "a queued mismatched dig_if must not make an intact resting-body support look temporary"
        );
        w2.flush();
        assert!(w2.solid(2, 9, 2));

        // While `(2, 9, 2)` is STILL solid in `w2` and an effective removal is queued (not yet
        // flushed), `can_fall_after_pending_digs` must classify the resting body as transient so
        // the 2-quadrant tear defers instead of permanently refusing.
        w2.queue_edit(Edit::dig_if(2, 9, 2, 2));
        assert!(
            w2.solid(2, 9, 2)
                && !bodies_with_resting.list[0].can_fall(&w2)
                && bodies_with_resting.list[0].can_fall_after_pending_digs(&w2)
        );
        let mut deferred_pending_dig = Vec::new();
        let torn_pending_dig = fracture_iter_budgeted(
            &layout,
            &mut w2,
            &mut bodies_with_resting,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_pending_dig,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_pending_dig, 0);
        assert_eq!(
            deferred_pending_dig.len(),
            1,
            "an effective queued dig on a still-solid resting-body support must defer the 2-quadrant tear"
        );

        w2.flush();
        assert!(
            bodies_with_resting.list[0].resting && bodies_with_resting.list[0].can_fall(&w2),
            "resting flag is still set prior to Bodies::step when support was just removed"
        );
        let mut deferred_undermined = Vec::new();
        let torn_undermined = fracture_iter_budgeted(
            &layout,
            &mut w2,
            &mut bodies_with_resting,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room,
            16,
            2,
            0,
            &mut deferred_undermined,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_undermined, 0);
        assert_eq!(
            deferred_undermined.len(),
            1,
            "an undermined resting body about to wake must be treated as transient so the 2-quadrant tear defers"
        );

        // And when `*crumb_room == 0` while `crush_pieces > max_crumb_capacity` (e.g. a 15-cell
        // weak stump needing 8 pieces at `side = 2` with `max_crumb_capacity = 1`), it must
        // refuse permanently without requeuing into `deferred`!
        let blocks3 = vec![
            RangeBlock {
                min: [20, 5, 20],
                max: [28, 20, 28],
                material: 2,
            },
            RangeBlock {
                min: [70, 5, 70],
                max: [71, 20, 71],
                material: 5,
            },
            RangeBlock {
                min: [20, 20, 20],
                max: [76, 22, 76],
                material: 2,
            },
        ];
        layout.blocks = blocks3.clone();
        let mut w3 = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks: blocks3 }));
        let mut bodies3 = Bodies::new(16, Fx::from_ratio(98, 400));
        let mut zero_crumb = 0usize;
        let mut deferred_crumb_over_cap = Vec::new();
        let torn_crumb_over_cap = fracture_iter_budgeted(
            &layout,
            &mut w3,
            &mut bodies3,
            [Edit::dig(50, 4, 50)].into_iter(),
            &mut crumbs,
            &mut zero_crumb,
            1,
            2,
            0,
            &mut deferred_crumb_over_cap,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_crumb_over_cap, 0);
        assert!(
            deferred_crumb_over_cap.is_empty(),
            "weak-support crush exceeding max_crumb_capacity at crumb_room == 0 must not defer forever"
        );

        // Combined Case A: a fixture with 3 strong piers and 1 weak wooden stump (`material: 5`)
        // so **exactly 1 quadrant** (`q = 3: 38..66, 48..76`) is detachable (`needed_bodies == 1`),
        // while 1 falling (`!b.resting`) body fills `max_bodies = 1` (`usable_body_cap == 1`).
        // With `max_crumb_capacity = 1` (below the 8-piece weak-support crush), permanent crush
        // refusal must win over transient body-slot deferral; raising `max_crumb_capacity` to `16`
        // on the exact same setup must defer, and clearing the falling body must tear 1 quadrant!
        let blocks_a = vec![
            RangeBlock {
                min: [20, 5, 26],
                max: [32, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [44, 5, 26],
                max: [56, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [20, 5, 58],
                max: [32, 20, 70],
                material: 2,
            },
            RangeBlock {
                min: [54, 5, 62],
                max: [55, 20, 63],
                material: 5,
            },
            RangeBlock {
                min: [10, 20, 20],
                max: [66, 22, 76],
                material: 2,
            },
        ];
        layout.blocks = blocks_a.clone();
        let mut w_a = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks: blocks_a }));
        let mut bodies_falling = Bodies::new(1, Fx::from_ratio(98, 400));
        w_a.queue_edit(Edit::put(2, 10, 2, 2));
        w_a.flush();
        assert!(bodies_falling.detach(&mut w_a, &[(2, 10, 2)]));
        w_a.flush_transfers();
        bodies_falling.list[0].fresh = false;
        bodies_falling.list[0].resting = false;
        let mut ample_room = 16usize;
        let mut deferred_combined_a = Vec::new();
        let torn_combined_a = fracture_iter_budgeted(
            &layout,
            &mut w_a,
            &mut bodies_falling,
            [Edit::dig(54, 4, 62)].into_iter(),
            &mut crumbs,
            &mut ample_room,
            1,
            2,
            0,
            &mut deferred_combined_a,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_a, 0);
        assert!(
            deferred_combined_a.is_empty(),
            "falling body must not defer a 1-quadrant roof whose weak-support crush permanently exceeds max_crumb_capacity"
        );
        let mut deferred_combined_a_raised = Vec::new();
        let torn_combined_a_raised = fracture_iter_budgeted(
            &layout,
            &mut w_a,
            &mut bodies_falling,
            [Edit::dig(54, 4, 62)].into_iter(),
            &mut crumbs,
            &mut ample_room,
            16,
            2,
            0,
            &mut deferred_combined_a_raised,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_a_raised, 0);
        assert_eq!(
            deferred_combined_a_raised.len(),
            1,
            "the exact same 1-quadrant setup must defer behind the falling body once max_crumb_capacity covers the crush"
        );
        bodies_falling.list.clear();
        let mut deferred_combined_a_freed = Vec::new();
        let torn_combined_a_freed = fracture_iter_budgeted(
            &layout,
            &mut w_a,
            &mut bodies_falling,
            deferred_combined_a_raised.into_iter(),
            &mut crumbs,
            &mut ample_room,
            16,
            2,
            0,
            &mut deferred_combined_a_freed,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_a_freed, 1);
        assert!(deferred_combined_a_freed.is_empty());

        // Combined Case B: `*crumb_room == 0` (`max_crumb_capacity = 16`) AND a 2-quadrant
        // tear has only `usable_body_cap = 1` (`max_bodies = 2` with 1 resting body):
        // permanent body-cap refusal must win over transient zero-crumb deferral!
        let blocks4 = vec![
            RangeBlock {
                min: [20, 5, 26],
                max: [32, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [44, 5, 26],
                max: [56, 20, 38],
                material: 2,
            },
            RangeBlock {
                min: [38, 5, 68],
                max: [39, 20, 69],
                material: 5,
            },
            RangeBlock {
                min: [10, 20, 20],
                max: [66, 22, 76],
                material: 2,
            },
        ];
        layout.blocks = blocks4.clone();
        let mut w4 = World::new(96, 48, 96, 100_000, Box::new(Canopy { blocks: blocks4 }));
        let mut bodies_combined_b = Bodies::new(2, Fx::from_ratio(98, 400));
        w4.queue_edit(Edit::put(2, 9, 2, 2));
        w4.queue_edit(Edit::put(2, 10, 2, 2));
        w4.flush();
        assert!(bodies_combined_b.detach(&mut w4, &[(2, 10, 2)]));
        w4.flush_transfers();
        bodies_combined_b.list[0].fresh = false;
        bodies_combined_b.list[0].resting = true;
        assert!(!bodies_combined_b.list[0].can_fall_after_pending_digs(&w4));
        let mut zero_room_b = 0usize;
        let mut deferred_combined_b = Vec::new();
        let torn_combined_b = fracture_iter_budgeted(
            &layout,
            &mut w4,
            &mut bodies_combined_b,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut zero_room_b,
            16,
            2,
            0,
            &mut deferred_combined_b,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_b, 0);
        assert!(
            deferred_combined_b.is_empty(),
            "zero crumb_room must not defer a 2-quadrant tear that permanently exceeds usable_body_cap"
        );
        // A queued mismatched `dig_if` on `(2, 9, 2)` under zero `crumb_room` must still refuse
        // permanently without deferring.
        w4.queue_edit(Edit::dig_if(2, 9, 2, 5));
        assert!(w4.solid(2, 9, 2) && w4.has_pending_dig(2, 9, 2));
        assert!(!bodies_combined_b.list[0].can_fall_after_pending_digs(&w4));
        let mut deferred_combined_noop = Vec::new();
        let torn_combined_noop = fracture_iter_budgeted(
            &layout,
            &mut w4,
            &mut bodies_combined_b,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut zero_room_b,
            16,
            2,
            0,
            &mut deferred_combined_noop,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_noop, 0);
        assert!(
            deferred_combined_noop.is_empty(),
            "a queued mismatched dig_if must not defer a permanently over-capacity tear under zero crumb_room"
        );
        w4.flush();
        assert!(w4.solid(2, 9, 2));

        // Queuing an effective removal on the still-solid support `(2, 9, 2)` without flushing
        // turns that resting body transient, raising `usable_body_cap` back to `2` so the
        // 2-quadrant tear defers even when `zero_room_b == 0`.
        w4.queue_edit(Edit::dig(2, 9, 2));
        assert!(
            w4.solid(2, 9, 2)
                && !bodies_combined_b.list[0].can_fall(&w4)
                && bodies_combined_b.list[0].can_fall_after_pending_digs(&w4)
        );
        let mut deferred_combined_pending = Vec::new();
        let torn_combined_pending = fracture_iter_budgeted(
            &layout,
            &mut w4,
            &mut bodies_combined_b,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut zero_room_b,
            16,
            2,
            0,
            &mut deferred_combined_pending,
            |m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(torn_combined_pending, 0);
        assert_eq!(
            deferred_combined_pending.len(),
            1,
            "an effective queued dig on a still-solid support must defer the 2-quadrant tear under zero crumb_room"
        );

        // Verify `fracture_iter_budgeted_lazy` never invokes the debris-pool capacity closure
        // on roof-free layouts, distant non-roof edits, or tears with no non-pulverizing weak
        // supports, and evaluates it at most once when an affected weak-support roof tears.
        let mut cap_calls = 0usize;
        let mut empty_layout = layout.clone();
        empty_layout.blocks.clear();
        let mut no_deferred = Vec::new();
        let mut room_lazy = 16usize;
        assert_eq!(
            fracture_iter_budgeted_lazy(
                &empty_layout,
                &mut w4,
                &mut bodies_combined_b,
                [Edit::dig(10, 4, 10)].into_iter(),
                &mut crumbs,
                &mut room_lazy,
                &mut cap_calls,
                |calls, _, _| {
                    *calls += 1;
                    16
                },
                2,
                0,
                &mut no_deferred,
                |_, m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
            ),
            0
        );
        assert_eq!(cap_calls, 0, "roof-free layout must never query debris-pool capacity");

        assert_eq!(
            fracture_iter_budgeted_lazy(
                &layout,
                &mut w4,
                &mut bodies_combined_b,
                [Edit::dig(90, 4, 90)].into_iter(),
                &mut crumbs,
                &mut room_lazy,
                &mut cap_calls,
                |calls, _, _| {
                    *calls += 1;
                    16
                },
                2,
                0,
                &mut no_deferred,
                |_, m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
            ),
            0
        );
        assert_eq!(cap_calls, 0, "unaffected roof must never query debris-pool capacity");

        let mut bodies_free_for_tear = Bodies::new(2, Fx::from_ratio(98, 400));
        let torn_lazy = fracture_iter_budgeted_lazy(
            &layout,
            &mut w4,
            &mut bodies_free_for_tear,
            [Edit::dig(38, 4, 60)].into_iter(),
            &mut crumbs,
            &mut room_lazy,
            &mut cap_calls,
            |calls, _, _| {
                *calls += 1;
                16
            },
            2,
            0,
            &mut no_deferred,
            |_, m| mats.get(m).map(|d| (d.strength, d.density, d.bend_span)),
        );
        assert_eq!(
            torn_lazy, 2,
            "with two free body slots and sufficient crumb_room, both failing quadrants must tear"
        );
        assert!(no_deferred.is_empty());
        assert_eq!(
            cap_calls, 1,
            "affected roof with weak non-pulverizing support must query debris-pool capacity once"
        );
    }
}
