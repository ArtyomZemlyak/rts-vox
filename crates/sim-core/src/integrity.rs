//! Spatial operability of installed components. Exterior armour has no HP.
//! Baselines are immutable template geometry; a save stores only damage.
use fx::Fx;
use voxel::{
    topo::unit::CoreBufs,
    unit::{Status, WeaponPath},
    Part, UnitBody,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub core: Fx,
    pub engine: Fx,
    pub gears: [Fx; 8],
    pub gear_count: u8,
    pub drive: Fx,
}

#[cfg(test)]
#[path = "integrity_review_tests.rs"]
mod integrity_review_tests;

/// Whether any single 18-connected void cavity of destroyed core cells spans
/// from one face of `[min .. max)` to the opposite face along X, Y, or Z and
/// removes at least `bore_pct`% of `total_cells`. Disconnected small holes do
/// not sum together; diagonal (`30°–45°`) through-shots are caught identically
/// to cardinal ones.
fn core_cavity_breached(
    min: [usize; 3],
    max: [usize; 3],
    ny: usize,
    words: usize,
    reached: &[u64],
    organ_mask: Option<&[u64]>,
    total_cells: u32,
    bore_pct: i32,
) -> bool {
    if bore_pct >= 100 || total_cells < 8 {
        return false;
    }
    let dims = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    if dims.iter().any(|&d| d < 2) {
        return false;
    }
    let vol = dims[0] * dims[1] * dims[2];
    let mut state = vec![0u8; vol];
    let mut destroyed = 0u32;
    for iz in 0..dims[2] {
        for iy in 0..dims[1] {
            let word_base = ((min[2] + iz) * ny + (min[1] + iy)) * words;
            for ix in 0..dims[0] {
                let gx = min[0] + ix;
                let word = word_base + gx / 64;
                let bit = 1u64 << (gx % 64);
                let was_core = organ_mask.map_or(true, |m| m[word] & bit != 0);
                if was_core && (reached[word] & bit == 0) {
                    state[(iz * dims[1] + iy) * dims[0] + ix] = 1;
                    destroyed += 1;
                }
            }
        }
    }
    if u64::from(destroyed) * 100 < u64::from(total_cells) * bore_pct as u64 {
        return false;
    }
    let mut stack = Vec::new();
    for idx in 0..vol {
        if state[idx] != 1 {
            continue;
        }
        state[idx] = 2;
        stack.clear();
        stack.push(idx);
        let mut comp_cells = 0u32;
        let mut touches = [0u8; 6];
        while let Some(cur) = stack.pop() {
            comp_cells += 1;
            let ix = cur % dims[0];
            let rem = cur / dims[0];
            let iy = rem % dims[1];
            let iz = rem / dims[1];
            if ix == 0 {
                touches[0] = 1;
            }
            if ix + 1 == dims[0] {
                touches[1] = 1;
            }
            if iy == 0 {
                touches[2] = 1;
            }
            if iy + 1 == dims[1] {
                touches[3] = 1;
            }
            if iz == 0 {
                touches[4] = 1;
            }
            if iz + 1 == dims[2] {
                touches[5] = 1;
            }
            for dz in -1..=1isize {
                for dy in -1..=1isize {
                    for dx in -1..=1isize {
                        let manhattan = dx.abs() + dy.abs() + dz.abs();
                        if manhattan == 0 || manhattan > 2 {
                            continue;
                        }
                        let nx = ix as isize + dx;
                        let ny_i = iy as isize + dy;
                        let nz = iz as isize + dz;
                        if nx < 0
                            || ny_i < 0
                            || nz < 0
                            || nx as usize >= dims[0]
                            || ny_i as usize >= dims[1]
                            || nz as usize >= dims[2]
                        {
                            continue;
                        }
                        let nidx =
                            (nz as usize * dims[1] + ny_i as usize) * dims[0] + nx as usize;
                        if state[nidx] == 1 {
                            state[nidx] = 2;
                            stack.push(nidx);
                        }
                    }
                }
            }
        }
        let spans_through = (touches[0] & touches[1]) != 0
            || (touches[2] & touches[3]) != 0
            || (touches[4] & touches[5]) != 0;
        if spans_through
            && u64::from(comp_cells) * 100 >= u64::from(total_cells) * bore_pct as u64
        {
            return true;
        }
    }
    false
}

struct CoreOrgan {
    min: [u8; 3],
    max: [u8; 3],
    total: u32,
    mask: Vec<u64>,
    sections: [Vec<u32>; 3],
}

impl CoreOrgan {
    fn from_template(template: &UnitBody) -> Option<Self> {
        let (nx, ny, nz) = (
            template.vol.nx as usize,
            template.vol.ny as usize,
            template.vol.nz as usize,
        );
        let words = nx.div_ceil(64);
        let mut mask = vec![0u64; ny * nz * words];
        let mut lo = [usize::MAX; 3];
        let mut hi = [0usize; 3];
        let mut total = 0u32;
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if template.vol.get(x, y, z) && template.part_at(x, y, z) == Part::Core {
                        lo[0] = lo[0].min(x);
                        lo[1] = lo[1].min(y);
                        lo[2] = lo[2].min(z);
                        hi[0] = hi[0].max(x + 1);
                        hi[1] = hi[1].max(y + 1);
                        hi[2] = hi[2].max(z + 1);
                        mask[(z * ny + y) * words + x / 64] |= 1u64 << (x % 64);
                        total += 1;
                    }
                }
            }
        }
        if total == 0 {
            return None;
        }
        let min = lo.map(|v| v as u8);
        let max = hi.map(|v| v as u8);
        let mut sections: [Vec<u32>; 3] = Default::default();
        for axis in 0..3 {
            let a = (axis + 1) % 3;
            let b = (axis + 2) % 3;
            let len_s = hi[axis] - lo[axis];
            let len_a = hi[a] - lo[a];
            let len_b = hi[b] - lo[b];
            let mut sec = vec![0u32; len_s];
            for ia in 0..len_a {
                for ib in 0..len_b {
                    for is in 0..len_s {
                        let mut p = [0usize; 3];
                        p[axis] = lo[axis] + is;
                        p[a] = lo[a] + ia;
                        p[b] = lo[b] + ib;
                        let word = (p[2] * ny + p[1]) * words + p[0] / 64;
                        if mask[word] & (1u64 << (p[0] % 64)) != 0 {
                            sec[is] += 1;
                        }
                    }
                }
            }
            sections[axis] = sec;
        }
        Some(Self {
            min,
            max,
            total,
            mask,
            sections,
        })
    }
}

pub struct Model {
    rules: modding::integrity::Integrity,
    organ: Option<CoreOrgan>,
    engine: u32,
    paths: Vec<(WeaponPath, Vec<u32>)>,
    /// Per-leg baseline cell count and cached link endpoint test (ADR-281, ADR-304).
    legs: Vec<LegModel>,
}

struct LegModel {
    cells: u32,
    links: [LinkEnd; 2],
}

enum LinkEnd {
    /// Classic X-aligned link whose intact template connects `x = 0` to `x = nx - 1`.
    XSpan { intact_cells: Option<u32> },
    /// Oblique or padded link with fixed template contact pads nearest each joint.
    Pads {
        intact_cells: Option<u32>,
        dims: [usize; 3],
        a: Vec<(u16, u16, u16)>,
        b: Vec<(u16, u16, u16)>,
    },
}

impl LinkEnd {
    fn severed(&self, b: &UnitBody) -> bool {
        match self {
            Self::XSpan { intact_cells } => {
                if *intact_cells == Some(b.solid_count()) {
                    return false;
                }
                severed(b)
            }
            Self::Pads {
                intact_cells,
                dims,
                a,
                b: pad_b,
            } => {
                let cur = [b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize];
                if cur != *dims || a.is_empty() || pad_b.is_empty() {
                    return true;
                }
                if *intact_cells == Some(b.solid_count()) {
                    return false;
                }
                !pads_connected(b, a, pad_b)
            }
        }
    }
}

/// Whether a link's solid cells no longer join its two ends along its
/// length -- the x axis of a leg's link (ADR-304). A link cut through
/// anywhere is severed, however many cells stand on either side of the
/// cut; a link with no cell at its hip end is severed too.
fn severed(b: &UnitBody) -> bool {
    let (nx, ny, nz) = (b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize);
    if nx == 0 || ny == 0 || nz == 0 {
        return true;
    }
    let mut seen = vec![0u64; (nx * ny * nz).div_ceil(64)];
    let mut stack = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            if b.vol.get(0, y, z) {
                if nx == 1 {
                    return false;
                }
                let i = nx * (y + ny * z);
                seen[i >> 6] |= 1u64 << (i & 63);
                stack.push((0usize, y, z));
            }
        }
    }
    while let Some((x, y, z)) = stack.pop() {
        let mut push = |qx: usize, qy: usize, qz: usize| {
            let i = qx + nx * (qy + ny * qz);
            let bit = 1u64 << (i & 63);
            if seen[i >> 6] & bit == 0 && b.vol.get(qx, qy, qz) {
                if qx + 1 == nx {
                    return true;
                }
                seen[i >> 6] |= bit;
                stack.push((qx, qy, qz));
            }
            false
        };
        if (x > 0 && push(x - 1, y, z))
            || (y > 0 && push(x, y - 1, z))
            || (y + 1 < ny && push(x, y + 1, z))
            || (z > 0 && push(x, y, z - 1))
            || (z + 1 < nz && push(x, y, z + 1))
            || (x + 1 < nx && push(x + 1, y, z))
        {
            return false;
        }
    }
    true
}

fn pads_connected(b: &UnitBody, pad_a: &[(u16, u16, u16)], pad_b: &[(u16, u16, u16)]) -> bool {
    let (nx, ny, nz) = (b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize);
    if nx == 0 || ny == 0 || nz == 0 {
        return false;
    }
    if !pad_a
        .iter()
        .any(|&(x, y, z)| b.vol.get(x as usize, y as usize, z as usize))
        || !pad_b
            .iter()
            .any(|&(x, y, z)| b.vol.get(x as usize, y as usize, z as usize))
    {
        return false;
    }
    // 2 bits per cell: bit 0 = visited, bit 1 = goal.
    let mut state = vec![0u64; (nx * ny * nz).div_ceil(32)];
    for &(x, y, z) in pad_b {
        let (x, y, z) = (x as usize, y as usize, z as usize);
        if b.vol.get(x, y, z) {
            let i = x + nx * (y + ny * z);
            state[i >> 5] |= 2u64 << ((i & 31) * 2);
        }
    }
    let mut stack = Vec::new();
    for &(x, y, z) in pad_a {
        let (x, y, z) = (x as usize, y as usize, z as usize);
        if b.vol.get(x, y, z) {
            let i = x + nx * (y + ny * z);
            let sh = (i & 31) * 2;
            if state[i >> 5] & (2u64 << sh) != 0 {
                return true;
            }
            if state[i >> 5] & (1u64 << sh) == 0 {
                state[i >> 5] |= 1u64 << sh;
                stack.push((x, y, z));
            }
        }
    }
    while let Some((x, y, z)) = stack.pop() {
        let mut push = |qx: usize, qy: usize, qz: usize| {
            let i = qx + nx * (qy + ny * qz);
            let sh = (i & 31) * 2;
            let w = state[i >> 5];
            if w & (1u64 << sh) == 0 && b.vol.get(qx, qy, qz) {
                if w & (2u64 << sh) != 0 {
                    return true;
                }
                state[i >> 5] = w | (1u64 << sh);
                stack.push((qx, qy, qz));
            }
            false
        };
        if (x > 0 && push(x - 1, y, z))
            || (x + 1 < nx && push(x + 1, y, z))
            || (y > 0 && push(x, y - 1, z))
            || (y + 1 < ny && push(x, y + 1, z))
            || (z > 0 && push(x, y, z - 1))
            || (z + 1 < nz && push(x, y, z + 1))
        {
            return true;
        }
    }
    false
}

fn fx_round(v: Fx) -> i64 {
    v.raw().saturating_add(fx::ONE_RAW / 2).div_euclid(fx::ONE_RAW)
}

fn joint_half(
    root: &crate::damage::Frame,
    seg: &crate::damage::Frame,
    p: (i16, i16, i16),
) -> [i64; 3] {
    let local = seg.local(root.world([
        Fx::from_int(i32::from(p.0)),
        Fx::from_int(i32::from(p.1)),
        Fx::from_int(i32::from(p.2)),
    ]));
    let two = Fx::from_int(2);
    [
        fx_round(local[0].mul(two)),
        fx_round(local[1].mul(two)),
        fx_round(local[2].mul(two)),
    ]
}

fn sq_dist(a: [i64; 3], b: [i64; 3]) -> i64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn build_link_end(
    template: &UnitBody,
    seg_idx: u8,
    end_a: (i16, i16, i16),
    end_b: (i16, i16, i16),
    frames: &mut Option<(crate::damage::Frame, Vec<crate::damage::Frame>)>,
) -> LinkEnd {
    let Some(seg) = template.segments.get(usize::from(seg_idx)) else {
        return LinkEnd::XSpan { intact_cells: None };
    };
    let body = &seg.body;
    if !severed(body) {
        return LinkEnd::XSpan {
            intact_cells: Some(body.solid_count()),
        };
    }
    let (nx, ny, nz) = (body.vol.nx as usize, body.vol.ny as usize, body.vol.nz as usize);
    if nx == 0 || ny == 0 || nz == 0 {
        return LinkEnd::XSpan { intact_cells: None };
    }
    let (root, seg_frames) = frames.get_or_insert_with(|| {
        let root = crate::damage::Frame::new(
            template,
            crate::damage::V3::new(Fx::ZERO, Fx::ZERO, Fx::ZERO),
            0,
            crate::damage::V3::UP,
        );
        let segs = crate::damage::segment_frames(&root, template, 0, 0);
        (root, segs)
    });
    let seg_frame = &seg_frames[usize::from(seg_idx)];
    let a = joint_half(root, seg_frame, end_a);
    let b_pt = joint_half(root, seg_frame, end_b);
    let d = [b_pt[0] - a[0], b_pt[1] - a[1], b_pt[2] - a[2]];
    let len_sq = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    if len_sq == 0 {
        return LinkEnd::XSpan { intact_cells: None };
    }
    let mut best_a: Option<(i64, i64)> = None;
    let mut best_b: Option<(i64, i64)> = None;
    for z in 0..nz {
        let pz = (z as i64) * 2 + 1;
        for y in 0..ny {
            let py = (y as i64) * 2 + 1;
            for x in 0..nx {
                if !body.vol.get(x, y, z) {
                    continue;
                }
                let p = [(x as i64) * 2 + 1, py, pz];
                let proj = (p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1] + (p[2] - a[2]) * d[2];
                let da = sq_dist(p, a);
                let db = sq_dist(p, b_pt);
                if best_a.is_none_or(|cur| (da, proj) < cur) {
                    best_a = Some((da, proj));
                }
                if best_b.is_none_or(|cur| (db, -proj) < cur) {
                    best_b = Some((db, -proj));
                }
            }
        }
    }
    let (Some((min_da2, pa)), Some((min_db2, neg_pb))) = (best_a, best_b) else {
        return LinkEnd::XSpan { intact_cells: None };
    };
    let pb = -neg_pb;
    let span = pb - pa;
    if span <= 0 {
        return LinkEnd::XSpan { intact_cells: None };
    }
    let max_da = min_da2.isqrt() + 3;
    let max_db = min_db2.isqrt() + 3;
    let (max_da2, max_db2) = (max_da * max_da, max_db * max_db);
    let mut pad_a = Vec::new();
    let mut pad_b = Vec::new();
    for z in 0..nz {
        let pz = (z as i64) * 2 + 1;
        for y in 0..ny {
            let py = (y as i64) * 2 + 1;
            for x in 0..nx {
                if !body.vol.get(x, y, z) {
                    continue;
                }
                let p = [(x as i64) * 2 + 1, py, pz];
                let proj = (p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1] + (p[2] - a[2]) * d[2];
                let cell = (x as u16, y as u16, z as u16);
                if sq_dist(p, a) <= max_da2 && (proj - pa) * 5 <= span {
                    pad_a.push(cell);
                }
                if sq_dist(p, b_pt) <= max_db2 && (pb - proj) * 5 <= span {
                    pad_b.push(cell);
                }
            }
        }
    }
    let intact_cells = pads_connected(body, &pad_a, &pad_b).then(|| body.solid_count());
    LinkEnd::Pads {
        intact_cells,
        dims: [nx, ny, nz],
        a: pad_a,
        b: pad_b,
    }
}

fn build_legs(template: &UnitBody) -> Vec<LegModel> {
    let mut frames = None;
    template
        .legs
        .iter()
        .map(|l| LegModel {
            cells: leg_cells(template, l),
            links: [
                build_link_end(template, l.thigh, l.hip, l.knee, &mut frames),
                build_link_end(template, l.shin, l.knee, l.ankle, &mut frames),
            ],
        })
        .collect()
}

fn leg_severed(body: &UnitBody, leg: &voxel::unit::Leg, links: &[LinkEnd; 2]) -> bool {
    [(leg.thigh, &links[0]), (leg.shin, &links[1])]
        .iter()
        .any(|(idx, end)| {
            body.segments
                .get(usize::from(*idx))
                .is_some_and(|s| end.severed(&s.body))
        })
}

/// Cells of a leg's thigh and shin in a body.
fn leg_cells(body: &UnitBody, leg: &voxel::unit::Leg) -> u32 {
    [leg.thigh, leg.shin]
        .iter()
        .filter_map(|i| body.segments.get(usize::from(*i)))
        .map(|s| s.body.solid_count())
        .sum()
}

fn fraction(current: u32, original: u32) -> Fx {
    if original == 0 {
        Fx::ZERO
    } else {
        Fx::from_ratio(current as i32, original as i32).min(Fx::ONE)
    }
}

fn sections(body: &UnitBody, path: WeaponPath, reached: &[u64]) -> Vec<u32> {
    let axis = path.axis as usize;
    let a = (axis + 1) % 3;
    let b = (axis + 2) % 3;
    let words = body.vol.nx.div_ceil(64) as usize;
    (path.min[axis]..path.max[axis])
        .map(|slice| {
            let mut count = 0;
            for u in path.min[a]..path.max[a] {
                for v in path.min[b]..path.max[b] {
                    let mut p = [0usize; 3];
                    p[axis] = slice as usize;
                    p[a] = u as usize;
                    p[b] = v as usize;
                    let word = (p[2] * body.vol.ny as usize + p[1]) * words + p[0] / 64;
                    count += u32::from(reached[word] & (1 << (p[0] % 64)) != 0);
                }
            }
            count
        })
        .collect()
}

impl Model {
    pub fn severed_legs(&self, body: &UnitBody) -> Vec<bool> {
        body.legs
            .iter()
            .enumerate()
            .map(|(i, leg)| match self.legs.get(i) {
                Some(m) => leg_severed(body, leg, &m.links),
                None => [leg.thigh, leg.shin].iter().any(|idx| {
                    body.segments
                        .get(usize::from(*idx))
                        .is_some_and(|s| severed(&s.body))
                }),
            })
            .collect()
    }
    pub fn new(template: &UnitBody) -> Self {
        Self {
            rules: modding::integrity::Integrity::from_ron(include_str!(
                "../../../data/unit-integrity.ron"
            ))
            .expect("unit integrity tuning"),
            organ: CoreOrgan::from_template(template),
            engine: template.subsystem_count(Part::Engine),
            paths: template
                .load_paths()
                .iter()
                .map(|p| (*p, sections(template, *p, &template.vol.cols)))
                .collect(),
            legs: build_legs(template),
        }
    }

    /// Which legs have lost more than the buckling share of their thigh and
    /// shin cells (ADR-281), in leg order. A leg with no cells in the
    /// template never buckles.
    /// A leg buckles when its links lost more than the buckling share of
    /// their cells (ADR-281), or when either link is cut through (ADR-304):
    /// a thin leg severed by a bolt stands on nothing whatever is left of
    /// it.
    pub fn buckled(&self, body: &UnitBody) -> Vec<bool> {
        body.legs
            .iter()
            .zip(&self.legs)
            .map(|(leg, m)| {
                let lost = m.cells.saturating_sub(leg_cells(body, leg));
                let cut = leg_severed(body, leg, &m.links);
                m.cells > 0
                    && (cut
                        || lost as u64 * 100
                            > u64::from(m.cells) * self.rules.leg_buckle_pct as u64)
            })
            .collect()
    }

    pub fn score_drive(&self, counts: &[(u32, u32)]) -> ([Fx; 8], u8, Fx) {
        let min_share = Fx::from_ratio(self.rules.gear_section_pct, 100);
        let mut gears = [Fx::ZERO; 8];
        let mut count = 0usize;
        let mut working = 0usize;
        let mut sum = Fx::ZERO;
        for &(connected, total) in counts.iter().take(8) {
            let share = fraction(connected, total);
            if share >= min_share {
                gears[count] = share;
                working += 1;
                sum = sum.add(share);
            }
            count += 1;
        }
        let drive = if count == 0 {
            Fx::ONE
        } else if working * 100 >= count * self.rules.required_gears_pct as usize {
            sum.div(Fx::from_int(count as i32))
        } else {
            Fx::ZERO
        };
        (gears, count as u8, drive)
    }

    pub fn apply_linked_drive(&self, report: &mut Report, counts: &[(u32, u32)]) {
        if !self.paths.is_empty() || counts.is_empty() {
            return;
        }
        (report.gears, report.gear_count, report.drive) = self.score_drive(counts);
    }

    pub fn evaluate(&self, body: &UnitBody, scratch: &mut CoreBufs) -> (Status, Report) {
        let mut status = body.status(scratch);
        let reached = scratch.reached_cols();
        let ny = body.vol.ny as usize;
        let words = body.vol.nx.div_ceil(64) as usize;
        let minimum = [body.core.0, body.core.1, body.core.2];
        let maximum = minimum.map(|v| v + body.core_size);
        let face_rays = u32::from(body.core_size).pow(2);
        let mut core_count = 0u32;
        let mut core_section = Fx::ONE;
        for axis in 0..3 {
            let a = (axis + 1) % 3;
            let b = (axis + 2) % 3;
            for slice in minimum[axis]..maximum[axis] {
                let mut count = 0u32;
                for u in minimum[a]..maximum[a] {
                    for v in minimum[b]..maximum[b] {
                        let mut p = [0usize; 3];
                        p[axis] = slice as usize;
                        p[a] = u as usize;
                        p[b] = v as usize;
                        let word = (p[2] * ny + p[1]) * words + p[0] / 64;
                        count += u32::from(reached[word] & (1u64 << (p[0] % 64)) != 0);
                    }
                }
                if axis == 0 {
                    core_count += count;
                }
                core_section = core_section.min(fraction(count, face_rays));
            }
        }
        let mut perforated = body.core_size >= 2
            && self.rules.core_bore_pct < 100
            && core_cavity_breached(
                minimum.map(usize::from),
                maximum.map(usize::from),
                ny,
                words,
                reached,
                None,
                u32::from(body.core_size).pow(3),
                self.rules.core_bore_pct,
            );
        let mut core = fraction(core_count, u32::from(body.core_size).pow(3));
        if let Some(organ) = &self.organ {
            if organ.mask.len() == reached.len() {
                let organ_connected: u32 = organ
                    .mask
                    .iter()
                    .zip(reached)
                    .map(|(m, r)| (m & r).count_ones())
                    .sum();
                core = core.min(fraction(organ_connected, organ.total));
                for axis in 0..3 {
                    let a = (axis + 1) % 3;
                    let b = (axis + 2) % 3;
                    let lo = organ.min.map(usize::from);
                    let hi = organ.max.map(usize::from);
                    for (is, &base) in organ.sections[axis].iter().enumerate() {
                        if base == 0 {
                            continue;
                        }
                        let mut count = 0u32;
                        for u in lo[a]..hi[a] {
                            for v in lo[b]..hi[b] {
                                let mut p = [0usize; 3];
                                p[axis] = lo[axis] + is;
                                p[a] = u;
                                p[b] = v;
                                let word = (p[2] * ny + p[1]) * words + p[0] / 64;
                                count += u32::from(
                                    (organ.mask[word] & reached[word]) & (1u64 << (p[0] % 64)) != 0,
                                );
                            }
                        }
                        core_section = core_section.min(fraction(count, base));
                    }
                }
                if !perforated && self.rules.core_bore_pct < 100 {
                    perforated = core_cavity_breached(
                        organ.min.map(usize::from),
                        organ.max.map(usize::from),
                        ny,
                        words,
                        reached,
                        Some(&organ.mask),
                        organ.total,
                        self.rules.core_bore_pct,
                    );
                }
            }
        }
        status.alive &= core >= Fx::from_ratio(self.rules.core_volume_pct, 100)
            && core_section >= Fx::from_ratio(self.rules.core_section_pct, 100)
            && !perforated;
        let engine = fraction(
            body.connected_subsystem_count(Part::Engine, scratch),
            self.engine,
        );
        status.engine &=
            status.alive && engine >= Fx::from_ratio(self.rules.engine_volume_pct, 100);
        status.weapon &= status.alive;
        status.sensor &= status.alive;
        let (gears, gear_count, drive) = if !self.paths.is_empty() {
            let mut gears = [Fx::ZERO; 8];
            let mut working = 0;
            let mut sum = Fx::ZERO;
            for (i, (path, baseline)) in self.paths.iter().enumerate() {
                let current = sections(body, *path, scratch.reached_cols());
                let weakest = current
                    .iter()
                    .zip(baseline)
                    .map(|(a, b)| fraction(*a, *b))
                    .min()
                    .unwrap_or(Fx::ZERO);
                if weakest >= Fx::from_ratio(self.rules.gear_section_pct, 100) {
                    gears[i] = weakest;
                    working += 1;
                    sum = sum.add(weakest);
                }
            }
            let drive = if working * 100 >= self.paths.len() * self.rules.required_gears_pct as usize
            {
                sum.div(Fx::from_int(self.paths.len() as i32))
            } else {
                Fx::ZERO
            };
            (gears, self.paths.len() as u8, drive)
        } else if let Some(j) = body.joints.as_deref().filter(|j| !j.drive().is_empty()) {
            let mut counts = [(0u32, 0u32); 8];
            let mut len = 0usize;
            for g in j.drive().iter().take(8) {
                counts[len] = (g.count(scratch.reached_cols()), g.total());
                len += 1;
            }
            self.score_drive(&counts[..len])
        } else {
            ([Fx::ZERO; 8], 0, Fx::ONE)
        };
        (
            status,
            Report {
                core,
                engine,
                gears,
                gear_count,
                drive,
            },
        )
    }
}

// Project the joints into the segment's own volume. A classic link is
// longitudinal in its local X axis. An authored link may be oblique in a
// full-body grid, with the grid centre completely outside the link.
#[cfg(test)]
pub(crate) fn link_cut_plane(
    body: &UnitBody,
    seg_idx: u8,
    end_a: (i16, i16, i16),
    end_b: (i16, i16, i16),
) -> (usize, usize) {
    let root = crate::damage::Frame::new(
        body,
        crate::damage::V3::new(Fx::ZERO, Fx::ZERO, Fx::ZERO),
        0,
        crate::damage::V3::UP,
    );
    let frames = crate::damage::segment_frames(&root, body, 0, 0);
    let idx = usize::from(seg_idx);
    let a = joint_half(&root, &frames[idx], end_a);
    let b = joint_half(&root, &frames[idx], end_b);
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let axis = (0..3).max_by_key(|&k| d[k].abs()).unwrap();
    let mid = ((a[axis] + b[axis]) / 4).max(0) as usize;
    (axis, mid)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inspect(model: &Model, body: &UnitBody) -> (Status, Report) {
        model.evaluate(body, &mut CoreBufs::new())
    }
    fn remove_box(body: &mut UnitBody, min: [u8; 3], max: [u8; 3]) {
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    body.remove(x as usize, y as usize, z as usize);
                }
            }
        }
    }
    #[cfg(feature = "foundry")]
    fn cut_mid_plane(
        body: &mut UnitBody,
        seg_idx: u8,
        end_a: (i16, i16, i16),
        end_b: (i16, i16, i16),
    ) -> u32 {
        let (axis, mid) = link_cut_plane(body, seg_idx, end_a, end_b);
        let idx = usize::from(seg_idx);
        let seg = &mut body.segments[idx].body;
        let (nx, ny, nz) = (seg.vol.nx as usize, seg.vol.ny as usize, seg.vol.nz as usize);
        let mut removed = 0u32;
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if [x, y, z][axis] == mid && seg.vol.get(x, y, z) {
                        seg.remove(x, y, z);
                        removed += 1;
                    }
                }
            }
        }
        removed
    }
    #[cfg(feature = "foundry")]
    #[test]
    fn oblique_foundry_legs_are_intact_and_sever_on_valid_plane_cut() {
        use modding::range::RangeUnitKind;
        let kinds = [
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Iris,
            RangeUnitKind::Walker04,
            RangeUnitKind::Commander,
        ];
        for kind in kinds {
            let tmpl = crate::blast::foundry::template(kind).expect("foundry template");
            let model = Model::new(tmpl);
            assert!(!tmpl.legs.is_empty(), "{kind:?} must have legs");
            assert!(
                model.severed_legs(tmpl).iter().all(|&s| !s),
                "{kind:?} intact legs must not be severed"
            );
            assert!(
                model.buckled(tmpl).iter().all(|&b| !b),
                "{kind:?} intact legs must not be buckled"
            );
            let leg = &tmpl.legs[0];
            for (seg_idx, end_a, end_b) in [
                (leg.thigh, leg.hip, leg.knee),
                (leg.shin, leg.knee, leg.ankle),
            ] {
                let mut cut = (**tmpl).clone();
                let removed = cut_mid_plane(&mut cut, seg_idx, end_a, end_b);
                assert!(removed > 0, "{kind:?} cut plane missed link {seg_idx}");
                let severed = model.severed_legs(&cut);
                let buckled = model.buckled(&cut);
                assert!(severed[0], "{kind:?} cut link {seg_idx} must sever leg 0");
                assert!(
                    severed[1..].iter().all(|&s| !s),
                    "{kind:?} other legs must stay intact"
                );
                assert_eq!(buckled, severed, "{kind:?} buckled and severed must agree");
            }
        }
    }
    #[test]
    fn a_core_chip_survives_but_a_severed_core_cannot_run_on_its_remaining_mass() {
        let mut tank = voxel::unit::tank();
        let model = Model::new(&tank);
        let (x, y, z) = tank.core;
        tank.remove(x as usize, y as usize, z as usize);
        assert!(inspect(&model, &tank).0.alive);
        let mut split = voxel::unit::tank();
        let size = split.core_size;
        remove_box(&mut split, [x + 1, y, z], [x + 2, y + size, z + size]);
        let (status, report) = inspect(&model, &split);
        assert!(report.core >= Fx::from_ratio(3, 4));
        assert!(!status.alive && !status.engine && !status.weapon);
        let mut remnant = voxel::unit::tank();
        let size = remnant.core_size;
        remove_box(&mut remnant, [x, y, z], [x + size, y + size, z + size]);
        remnant.set(x as usize, y as usize, z as usize, Part::Core);
        assert!(remnant.status(&mut CoreBufs::new()).alive);
        assert!(!inspect(&model, &remnant).0.alive);
    }
    #[test]
    fn a_track_break_disables_driving_without_killing_the_engine_or_weapon() {
        let mut tank = voxel::unit::tank();
        let model = Model::new(&tank);
        assert_eq!(inspect(&model, &tank).1.drive, Fx::ONE);
        remove_box(&mut tank, [30, 0, 1], [31, 10, 7]);
        let (status, report) = inspect(&model, &tank);
        assert!(status.alive && status.engine && status.weapon);
        assert_eq!(report.engine, Fx::ONE);
        assert_eq!(report.gears[0], Fx::ZERO);
        assert_eq!(report.gears[1], Fx::ONE);
        assert_eq!(report.drive, Fx::ZERO);
    }
    #[test]
    fn an_engine_remnant_is_not_a_functioning_motor() {
        let mut tank = voxel::unit::tank();
        let model = Model::new(&tank);
        for z in 0..tank.vol.nz as usize {
            for y in 0..tank.vol.ny as usize {
                for x in 0..tank.vol.nx as usize {
                    if tank.part_at(x, y, z) == Part::Engine && [x, y, z] != [19, 8, 15] {
                        tank.remove(x, y, z);
                    }
                }
            }
        }
        let (status, report) = inspect(&model, &tank);
        assert!(status.alive && status.weapon);
        assert!(report.engine > Fx::ZERO);
        assert!(!status.engine);
    }
    #[test]
    fn the_walker_limps_on_three_attachments_and_stops_on_two() {
        let mut body = voxel::unit::strider();
        let model = Model::new(&body);
        assert_eq!(inspect(&model, &body).1.drive, Fx::ONE);
        for i in 0..2 {
            let p = body.load_paths()[i];
            remove_box(&mut body, p.min, p.max);
            let (status, report) = inspect(&model, &body);
            assert!(status.alive && status.engine);
            assert_eq!(report.gears[i], Fx::ZERO);
            if i == 0 {
                assert!(report.drive > Fx::ZERO && report.drive < Fx::ONE);
            } else {
                assert_eq!(report.drive, Fx::ZERO);
            }
        }
    }
    #[test]
    fn loss_of_noncritical_armour_has_no_scalar_health_penalty() {
        let mut tank = voxel::unit::tank();
        let model = Model::new(&tank);
        let (_, whole) = inspect(&model, &tank);
        let before = tank.solid_count();
        remove_box(&mut tank, [40, 12, 8], [48, 17, 22]);
        let (status, after) = inspect(&model, &tank);
        assert!(tank.solid_count() < before);
        assert!(status.alive && status.engine);
        assert_eq!(after, whole);
    }
    #[test]
    fn disabled_drivetrain_resumes_from_geometry_and_cannot_accelerate() {
        use crate::damage::Bodies;
        use fx::blob::{Blob, Scan};
        let mut b = Bodies::new(vec![voxel::unit::tank()]);
        b.spawn_at(0, 0);
        let cells = (0..10)
            .flat_map(|y| (1..7).map(move |z| [30, y, z]))
            .collect();
        b.queue_cells(0, b.generations[0], cells, 1_000_000, 0, phys::V3::ZERO, 16);
        b.step(&[1; 5], 1000, 1000);
        let s = b.state(0).unwrap();
        assert!(s.status.alive && s.status.engine);
        assert_eq!(s.mobility.traction, Fx::ZERO);
        let limits = s.mobility.limits(
            &crate::drive::Limits::of(&crate::test_tuning().tracked, 30),
            false,
        );
        let (drive, _) = crate::drive::advance(
            crate::drive::Drive::default(),
            0,
            Fx::from_int(60),
            &limits,
            Fx::ONE,
            Fx::from_ratio(1, 30),
        );
        assert_eq!(drive.vel, Fx::ZERO);
        let mut save = Blob::new();
        b.save(&mut save);
        let mut loaded = Bodies::new(vec![voxel::unit::tank()]);
        assert!(loaded.load(&mut Scan::new(&save.v), 1, 16));
        assert_eq!(loaded.state(0).unwrap().integrity, s.integrity);
        assert_eq!(loaded.state(0).unwrap().mobility, s.mobility);
    }

    #[test]
    fn resampling_preserves_a_broken_load_path_in_physical_space() {
        for mm in [50, 100, 200] {
            let mut tank = voxel::unit::tank().resampled(mm).unwrap();
            assert_eq!(tank.load_paths().len(), 2);
            let model = Model::new(&tank);
            let p = tank.load_paths()[0];
            let mut min = p.min;
            let mut max = p.max;
            min[0] = (u16::from(p.min[0]) + u16::from(p.max[0])).div_ceil(2) as u8;
            max[0] = min[0] + 1;
            remove_box(&mut tank, min, max);
            let (status, report) = inspect(&model, &tank);
            assert!(status.alive && status.engine);
            assert_eq!(report.gears[0], Fx::ZERO, "{mm} mm track");
            assert_eq!(report.drive, Fx::ZERO);
        }
    }

    #[test]
    fn through_breach_across_core_at_cardinal_or_oblique_angle_destroys_unit() {
        let base = voxel::unit::commander();
        let model = Model::new(&base);
        let (cx, cy, cz) = (
            base.core.0 as usize,
            base.core.1 as usize,
            base.core.2 as usize,
        );
        let cs = base.core_size as usize;
        assert!(cs >= 6);

        let mut pinhole = base.clone();
        for dx in 0..cs {
            pinhole.remove(cx + dx, cy + cs / 2, cz + cs / 2);
        }
        assert!(inspect(&model, &pinhole).0.alive);

        let mut blind_dent = base.clone();
        for dx in 2..cs {
            for dy in 2..6 {
                for dz in 2..6 {
                    blind_dent.remove(cx + dx, cy + dy, cz + dz);
                }
            }
        }
        assert!(inspect(&model, &blind_dent).0.alive);

        let mut cardinal_bore = base.clone();
        for dx in 0..cs {
            for dy in 2..6 {
                for dz in 2..6 {
                    cardinal_bore.remove(cx + dx, cy + dy, cz + dz);
                }
            }
        }
        let (status, report) = inspect(&model, &cardinal_bore);
        assert!(report.core >= Fx::from_ratio(60, 100));
        assert!(!status.alive && !status.engine && !status.weapon);

        let mut oblique_bore = base;
        for dx in 0..cs {
            let z_shift = dx / 2;
            for dy in 2..6 {
                for dz in (1 + z_shift)..(4 + z_shift) {
                    if dz < cs {
                        oblique_bore.remove(cx + dx, cy + dy, cz + dz);
                    }
                }
            }
        }
        let (status_oblique, _) = inspect(&model, &oblique_bore);
        assert!(!status_oblique.alive);
    }
}
