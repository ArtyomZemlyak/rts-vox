//! Attached attacks use body-local face paths and the same mechanical
//! fracture admission as vehicle collisions. A renderer only sees completed steps.
use super::colony::{AttackKind, ContactView};
use super::mycelium::{Cell, Network};
use super::{matter, BlastRange, RangeUnit};
use fx::{
    blob::{Blob, Scan},
    Fx,
};
use modding::range::RangeUnitKind;
use modding::range_colony::Attack;
use std::collections::{BTreeMap, BTreeSet};
use voxel::{Part, UnitBody};

#[path = "range_symbiosis_codec.rs"]
mod codec;
#[cfg(test)]
#[path = "range_symbiosis_tests.rs"]
mod tests;

// Structural limits. The host supplies both time intervals from its RON seed.
const ACTIVE: usize = 12;
const CONFIRM: u16 = 80;
const RETRY: u16 = 40;
const CHUNK: usize = 32;
const MAX_DEFER: u8 = 8;
const SURFACE: usize = 128;
const TUNNEL: usize = 255;
const VISITS: usize = 4096;
const PAIRS: usize = 4096;
const PROBES: usize = 128;
type Local = [u8; 3];
const DIRS: [Cell; 6] = [
    [-1, 0, 0],
    [1, 0, 0],
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Face {
    cell: Local,
    dir: u8,
}

#[derive(Clone, Debug)]
struct Strand {
    id: usize,
    part: usize,
    kind: AttackKind,
    anchor: Cell,
    skin: Vec<Face>,
    route: Vec<Local>,
    drilled: usize,
    wait: u16,
    lock: u16,
    captured: bool,
    anchor_node: Option<usize>,
    receipt_rim: Option<Face>,
    deferred: u8,
    ttl: u16,
}

#[derive(Default, Clone, Debug)]
pub(super) struct Assaults {
    step_ticks: u16,
    seize_ticks: u16,
    unit_cursor: usize,
    node_cursor: usize,
    serial: u32,
    active: Vec<Strand>,
    recent: Vec<Strand>,
    cooldown: Vec<(usize, u16)>,
}

fn body_of(u: &RangeUnit, part: usize) -> Option<&UnitBody> {
    if part == 0 {
        return Some(&u.body);
    }
    if *u.seg_gone.get(part - 1)? {
        return None;
    }
    Some(&u.body.segments.get(part - 1)?.body)
}

fn inside(body: &UnitBody, [x, y, z]: Local) -> bool {
    x < body.vol.nx && y < body.vol.ny && z < body.vol.nz
}

fn occupied(body: &UnitBody, p: Local) -> bool {
    let [x, y, z] = p.map(usize::from);
    inside(body, p) && body.vol.get(x, y, z)
}

fn role(body: &UnitBody, p: Local) -> Part {
    let [x, y, z] = p.map(usize::from);
    body.part_at(x, y, z)
}

fn shift(p: Local, dir: u8) -> Option<Local> {
    let a = usize::from(dir / 2);
    let mut next = p;
    next[a] = if dir & 1 == 0 {
        p[a].checked_sub(1)?
    } else {
        p[a].checked_add(1)?
    };
    Some(next)
}

fn key([x, y, z]: Local) -> Local {
    [z, y, x]
}

fn same_frame(body: &UnitBody, a: Local, b: Local) -> bool {
    (a[1] < body.turret_y) == (b[1] < body.turret_y)
}

fn exposed(b: &UnitBody, f: Face) -> bool {
    occupied(b, f.cell) && !shift(f.cell, f.dir).is_some_and(|p| occupied(b, p))
}

fn position(u: &RangeUnit, part: usize, p: Local, outside: Option<u8>) -> Cell {
    let frame = if part == 0 {
        u.root_frame(p[1] as usize)
    } else {
        u.seg_frames[part - 1]
    };
    let mut local = p.map(|x| Fx::from_int(i32::from(x)).add(Fx::from_ratio(1, 2)));
    if let Some(dir) = outside {
        let axis = (dir / 2) as usize;
        let offset = Fx::from_ratio(DIRS[dir as usize][axis], 2).mul(Fx::ONE.add(frame.scale));
        local[axis] = local[axis].add(offset);
    }
    let v = frame.world(local);
    [v.x, v.y, v.z].map(|x| (x.raw() >> 32) as i32)
}

fn seed_contact(u: &RangeUnit, at: Cell, kind: AttackKind) -> Option<(usize, Face)> {
    for d in std::iter::once([0; 3]).chain(DIRS) {
        let sample = std::array::from_fn(|a| at[a] + d[a]);
        let Some((part, xyz)) = u.hit(sample) else {
            continue;
        };
        let cell = xyz.map(|a| a as u8);
        let Some(body) = body_of(u, part) else {
            continue;
        };
        let core = [body.core.0, body.core.1, body.core.2];
        if !matches!(kind, AttackKind::Bind) && (part != 0 || !same_frame(body, core, cell)) {
            continue;
        }
        let face = (0..6)
            .map(|dir| Face { cell, dir })
            .filter(|&f| exposed(body, f) && !u.section_holds(part, f.cell))
            .min_by_key(|f| {
                let actual = position(u, part, f.cell, Some(f.dir));
                let d2 = (0..3)
                    .map(|a| i64::from(at[a] - actual[a]).pow(2))
                    .sum::<i64>();
                (d2, f.dir)
            });
        if let Some(f) = face {
            return Some((part, f));
        }
    }
    None
}

// Across a common edge the surface can continue, round a convex corner
// on this cell, or turn onto a concave neighbour. No jumps across gaps.
fn neighbour(body: &UnitBody, f: Face, tangent: u8) -> Option<Face> {
    if tangent / 2 == f.dir / 2 {
        return None;
    }
    let side = shift(f.cell, tangent).filter(|&p| occupied(body, p));
    let next = if let Some(p) = side {
        if let Some(q) = shift(p, f.dir).filter(|&q| occupied(body, q)) {
            Face {
                cell: q,
                dir: tangent ^ 1,
            }
        } else {
            Face {
                cell: p,
                dir: f.dir,
            }
        }
    } else {
        if shift(f.cell, f.dir)
            .and_then(|p| shift(p, tangent))
            .is_some_and(|q| occupied(body, q))
        {
            return None;
        }
        Face {
            cell: f.cell,
            dir: tangent,
        }
    };
    (same_frame(body, f.cell, next.cell) && exposed(body, next)).then_some(next)
}

fn next_face(u: &RangeUnit, part: usize, skin: &[Face]) -> Option<Face> {
    let body = body_of(u, part)?;
    let current = *skin.last()?;
    let z_dir = if u16::from(current.cell[2]) * 2 < u16::from(body.vol.nz) {
        4
    } else {
        5
    };
    (0..6)
        .filter_map(|dir| neighbour(body, current, dir).map(|f| (dir, f)))
        .filter(|(_, f)| !skin.contains(f) && !u.section_holds(part, f.cell))
        .min_by_key(|(dir, f)| {
            let priority = if *dir == 3 {
                0
            } else if *dir == z_dir {
                1
            } else if *dir == 1 {
                2
            } else if *dir == 0 {
                3
            } else {
                4
            };
            (priority, key(f.cell), f.dir)
        })
        .map(|(_, f)| f)
}

fn core_min(b: &UnitBody) -> Local {
    [b.core.0, b.core.1, b.core.2]
}
fn in_core(b: &UnitBody, p: Local) -> bool {
    let lo = core_min(b);
    (0..3).all(|a| p[a] >= lo[a] && p[a] - lo[a] < b.core_size)
}

fn intact_core(b: &UnitBody) -> bool {
    let [x, y, z] = core_min(b);
    let s = b.core_size;
    let (Some(x1), Some(y1), Some(z1)) = (x.checked_add(s), y.checked_add(s), z.checked_add(s))
    else {
        return false;
    };
    s != 0
        && (x..x1).all(|i| {
            (y..y1).all(|j| {
                (z..z1).all(|k| {
                    let c = [i, j, k];
                    occupied(b, c) && role(b, c) == Part::Core
                })
            })
        })
}

// Plan within real, occupied, face-connected material on one rigid frame.
// The last cell belongs to the buried seat. It stays intact in Seize mode.
fn tunnel(u: &RangeUnit, start: Local) -> Option<Vec<Local>> {
    let body = &u.body;
    // The entry must itself be real material. Only an already planned
    // route can follow an externally opened breach, one supported step at
    // a time in advance().
    if !occupied(body, start) || u.section_holds(0, start) {
        return None;
    }
    let lo = core_min(body);
    let goal_distance = |p: Local| -> u32 {
        (0..3)
            .map(|a| {
                let min = u32::from(lo[a]);
                let max = min + u32::from(body.core_size.max(1)) - 1;
                let v = u32::from(p[a]);
                v.abs_diff(v.clamp(min, max))
            })
            .sum()
    };
    let h = goal_distance(start);
    let mut queue = BTreeSet::from([(h, h, key(start))]);
    let mut seen = BTreeMap::from([(start, (0_u32, start))]);
    while let Some((f, h, k)) = queue.pop_first() {
        let p = key(k);
        let g = f - h;
        if g != seen[&p].0 {
            continue;
        }
        if in_core(body, p) {
            let mut tail = vec![p];
            let mut cur = p;
            while cur != start {
                cur = seen[&cur].1;
                tail.push(cur);
            }
            tail.reverse();
            return Some(tail);
        }
        if g + 1 >= TUNNEL as u32 {
            continue;
        }
        for dir in 0..6 {
            let Some(q) = shift(p, dir) else { continue };
            if !same_frame(body, p, q)
                || !occupied(body, q)
                || u.section_holds(0, q)
                || seen.get(&q).is_some_and(|&(cost, _)| cost <= g + 1)
            {
                continue;
            }
            if seen.len() >= VISITS {
                return None;
            }
            seen.insert(q, (g + 1, p));
            let h = goal_distance(q);
            queue.insert((g + 1 + h, h, key(q)));
        }
    }
    None
}

// One atomic claim. A held section or exhausted fragment pool leaves both
// the body and the drill cursor untouched. See range_contact::crush_face.
fn chip(r: &mut BlastRange, id: usize, part: usize, point: Local) -> bool {
    let u = &mut r.units[id];
    let Some(body) = body_of(u, part) else {
        return false;
    };
    if !occupied(body, point) || u.section_holds(part, point) {
        return false;
    }
    let cell = point.map(usize::from);
    let need = u.hit_resistance(Some((part, cell)), &r.config).max(1);
    let pose = if part == 0 {
        u.root_frame(cell[1])
    } else {
        u.seg_frames[part - 1]
    };
    let m = &mut r.matter;
    let room = m.claim_room();
    if room == 0 {
        return false;
    }
    let (cost, motion) = m.body_price(body, cell);
    let ok = m.aside((cost - motion).max(1), |m| {
        let previous = m.fragment_box();
        m.fragment_size(m.tuning.fragment_box);
        m.begin_body_batch_with_room(room);
        let applied = matches!(
            m.crush(id, u, part, cell, &pose),
            matter::ClaimResult::Applied
        );
        if applied {
            if part == 0 {
                u.detached += 1;
                u.receive_cell(cell, need, &r.config);
            } else {
                u.seg_detached += 1;
                u.receive_seg_cell(part - 1, cell, need, &r.config);
            }
        }
        m.finish_body_batch();
        m.fragment_size(u32::from(previous));
        applied
    });
    if ok {
        u.refresh_damage(id);
    }
    ok
}

// A tunnel is visible only while actual neighbouring armour supports it.
fn rim(u: &RangeUnit, part: usize, point: Local) -> Option<Face> {
    let b = body_of(u, part)?;
    (0..6).find_map(|dir| {
        let cell = shift(point, dir)?;
        let f = Face { cell, dir: dir ^ 1 };
        (same_frame(b, point, cell) && exposed(b, f) && !u.section_holds(part, cell)).then_some(f)
    })
}

#[derive(PartialEq, Eq, Debug)]
enum Advance {
    Continue,
    Complete,
    Abort,
}

impl Strand {
    fn make(id: usize, part: usize, kind: AttackKind, anchor: Cell, face: Face) -> Self {
        Self {
            id,
            part,
            kind,
            anchor,
            skin: vec![face],
            route: Vec::new(),
            drilled: 0,
            wait: 0,
            lock: 0,
            captured: false,
            anchor_node: None,
            receipt_rim: None,
            deferred: 0,
            ttl: 0,
        }
    }

    fn attached(&self, u: &RangeUnit) -> bool {
        let Some(b) = body_of(u, self.part) else {
            return false;
        };
        u.status.alive
            && self.skin.iter().all(|f| {
                (exposed(b, *f) && !u.section_holds(self.part, f.cell))
                    || (!occupied(b, f.cell)
                        && self.route[..(self.drilled + 1).min(self.route.len())].contains(&f.cell))
            })
            && self.route[..self.drilled].iter().all(|&p| !occupied(b, p))
    }

    fn tether(&mut self, u: &RangeUnit, net: &Network) {
        // Feeding is local to the hull after adhesion. Losing the seed
        // permanently severs only the short visible link to the ground.
        if let Some(i) = self.anchor_node {
            let connected = net
                .nodes()
                .get(i)
                .is_some_and(|n| n.live && n.connected && n.at == self.anchor);
            let first = self.skin[0];
            let at = position(u, self.part, first.cell, Some(first.dir));
            if !connected || (0..3).any(|axis| self.anchor[axis].abs_diff(at[axis]) > 3) {
                self.anchor_node = None;
            }
        }
    }

    fn abrade(&mut self, r: &mut BlastRange, at: Option<Face>) -> Advance {
        let u = &r.units[self.id];
        let Some(body) = body_of(u, self.part) else {
            return Advance::Abort;
        };
        let from = at
            .as_ref()
            .map_or(self.skin.as_slice(), std::slice::from_ref);
        let victim = from.iter().rev().find_map(|f| {
            (0..6)
                .filter_map(|dir| shift(f.cell, dir))
                .filter(|&p| {
                    occupied(body, p)
                        && same_frame(body, p, f.cell)
                        && !u.section_holds(self.part, p)
                        && role(body, p) != Part::Core
                        && !self.skin.iter().any(|q| q.cell == p)
                        && (0..6).any(|dir| exposed(body, Face { cell: p, dir }))
                })
                .min_by_key(|&p| key(p))
        });
        let Some(p) = victim else {
            return Advance::Complete;
        };
        if chip(r, self.id, self.part, p) {
            self.deferred = 0;
            if !r.units[self.id].status.alive {
                return Advance::Abort;
            }
            Advance::Continue
        } else {
            self.defer()
        }
    }

    fn defer(&mut self) -> Advance {
        self.deferred += 1;
        if self.deferred >= MAX_DEFER {
            Advance::Abort
        } else {
            Advance::Continue
        }
    }

    // A bore that has reached the core keeps cutting its connected wall.
    // Follow the incoming direction first. At the far wall turn into
    // adjacent material and, if needed, retract to a previous open junction.
    // Keep just the continuous path from the skin to the next intact cell.
    // Old cuts stay in the hull, never billed a second time. The existing
    // decoder can therefore validate every intermediate step unchanged.
    fn extend_bore(&mut self, u: &RangeUnit) -> bool {
        let body = &u.body;
        for i in (0..self.drilled).rev() {
            let p = self.route[i];
            if !in_core(body, p) {
                break;
            }
            if i + 1 >= TUNNEL {
                continue;
            }
            let straight = i.checked_sub(1).and_then(|prev| {
                (0..6).find(|&dir| shift(self.route[prev], dir) == Some(p))
            });
            let next = (0..6)
                .filter_map(|dir| shift(p, dir).map(|q| (dir, q)))
                .filter(|&(_, q)| {
                    in_core(body, q)
                        && same_frame(body, p, q)
                        && occupied(body, q)
                        && role(body, q) == Part::Core
                        && !u.section_holds(0, q)
                        && !self.skin.iter().any(|f| f.cell == q)
                })
                .min_by_key(|&(dir, q)| (Some(dir) != straight, key(q)));
            if let Some((_, q)) = next {
                self.drilled = i + 1;
                self.route.truncate(self.drilled);
                self.route.push(q);
                return true;
            }
        }
        false
    }

    fn advance(&mut self, r: &mut BlastRange, side: bool, interval: u16, duration: u16) -> Advance {
        use Advance::*;
        let Some(u) = r.units.get(self.id) else {
            return Abort;
        };
        if !self.attached(u) || r.allied(self.id) == side {
            return Abort;
        }
        let Some(body) = body_of(u, self.part) else {
            return Abort;
        };
        let seize = self.kind == AttackKind::Seize;
        if seize && !intact_core(body) {
            return Abort;
        }
        if let Some(&p) = self.route.get(self.drilled) {
            if u.section_holds(self.part, p) {
                return Abort;
            }
            if seize && in_core(body, p) {
                self.lock += 1;
                if self.lock >= duration {
                    self.captured = r.transfer_colony_control(self.id, side);
                    return if self.captured { Complete } else { Abort };
                }
                return Continue;
            }
        }
        self.wait += 1;
        if self.wait < interval {
            return Continue;
        }
        self.wait = 0;
        if self.route.is_empty() {
            let current = *self.skin.last().expect("contact has a face");
            let at_side = current.dir / 2 != 1 && current.cell[1] >= body.core.1;
            let bind = self.kind == AttackKind::Bind;
            // The side-height heuristic only looks for an entry through
            // the shell. A breach can expose the seat from above or below.
            // Do not wrap past it and pin further core cells under skin.
            if self.skin.len() < SURFACE && (bind || (!at_side && !in_core(body, current.cell))) {
                if let Some(next) = next_face(u, self.part, &self.skin) {
                    self.skin.push(next);
                    if bind {
                        return match self.abrade(r, Some(current)) {
                            // Nothing peelable here. The tip itself advanced.
                            Complete => Continue,
                            result => result,
                        };
                    }
                    return Continue;
                }
            }
            if bind {
                return self.abrade(r, None);
            }
            let Some(plan) = tunnel(u, current.cell) else {
                return Abort;
            };
            self.route = plan;
        }
        let Some(&p) = self.route.get(self.drilled) else {
            return Abort;
        };
        if seize && in_core(body, p) {
            return Continue;
        }
        // Follow a pre-existing breach by one physical cell per step.
        // Never bill a second fragment for an externally destroyed cell.
        let empty = !occupied(body, p);
        if empty && rim(u, self.part, p).is_none() {
            return Abort;
        }
        if !empty && !chip(r, self.id, self.part, p) {
            return self.defer();
        }
        self.deferred = 0;
        self.drilled += 1;
        if self.drilled == self.route.len() {
            let u = &r.units[self.id];
            if self.kind == AttackKind::Bore && u.status.alive && self.extend_bore(u) {
                Continue
            } else {
                Complete
            }
        } else if !r.units[self.id].status.alive {
            Abort
        } else {
            Continue
        }
    }
    fn view(&self, u: &RangeUnit, duration: u16) -> ContactView {
        // Allocate non-overlapping display intervals for wrap, excavation, and control.
        let progress = if self.ttl > 0 || self.captured {
            u16::MAX
        } else if self.lock > 0 {
            49152
                + ((u32::from(self.lock.min(duration)) * 16383) / u32::from(duration.max(1))) as u16
        } else if !self.route.is_empty() {
            let span = if matches!(self.kind, AttackKind::Seize) {
                32768
            } else {
                49151
            };
            16384 + ((self.drilled * span) / self.route.len()) as u16
        } else {
            let span = if matches!(self.kind, AttackKind::Bind) {
                65535
            } else {
                16383
            };
            if self.kind == AttackKind::Bind && next_face(u, self.part, &self.skin).is_none() {
                u16::MAX
            } else {
                ((self.skin.len() * span) / SURFACE) as u16
            }
        };
        let mut surface = Vec::new();
        let mut bore = Vec::new();
        if let Some(body) = body_of(u, self.part).filter(|_| self.attached(u)) {
            // Never bridge a missing face. The actual rim substitutes for
            // a drilled entry when the original patch was only one cell.
            for f in &self.skin {
                if !exposed(body, *f) || u.section_holds(self.part, f.cell) {
                    break;
                }
                surface.push(position(u, self.part, f.cell, Some(f.dir)));
            }
            if surface.is_empty() && self.drilled > 0 && self.route[0] == self.skin[0].cell {
                let support = if self.captured {
                    self.receipt_rim
                } else {
                    rim(u, self.part, self.route[0])
                };
                if let Some(f) =
                    support.filter(|f| exposed(body, *f) && !u.section_holds(self.part, f.cell))
                {
                    surface.push(position(u, self.part, f.cell, Some(f.dir)));
                }
            }
            let bridge = self.skin.get(surface.len()).is_none_or(|f| {
                self.drilled > 0 && self.route[0] == f.cell && !occupied(body, f.cell)
            });
            if !surface.is_empty() && bridge {
                for &p in &self.route[..self.drilled] {
                    if rim(u, self.part, p).is_none() {
                        break;
                    }
                    bore.push(position(u, self.part, p, None));
                }
            }
        }
        let anchor = if self.anchor_node.is_some() && self.ttl == 0 {
            self.anchor
        } else {
            surface.first().copied().unwrap_or(self.anchor)
        };
        ContactView {
            unit: self.id,
            anchor,
            kind: self.kind,
            progress,
            captured: self.captured,
            surface,
            bore,
        }
    }
}

pub(super) fn eligible(k: RangeUnitKind) -> bool {
    !k.emplacement()
        && !k.is_rail()
        && !matches!(
            k,
            RangeUnitKind::Commander | RangeUnitKind::Crawler | RangeUnitKind::SkobaDrone
        )
}

impl Assaults {
    // A hit can sever a node before growth reuses the same ID and cell.
    // An attached parasite survives, but the original tether is gone.
    pub(super) fn release_dead_anchors(&mut self, net: &Network) {
        for a in &mut self.active {
            if let Some(id) = a.anchor_node {
                if net.nodes().get(id).is_none_or(|n| !n.live || n.at != a.anchor) {
                    a.anchor_node = None;
                }
            }
        }
    }

    /// Protect physical tethers during the colony's leaf-pruning phase.
    pub(super) fn anchors(&self) -> Vec<u32> {
        self.active.iter().filter_map(|a| a.anchor_node.map(|i| i as u32)).collect()
    }

    pub(super) fn configure(&mut self, step_ticks: u16, seize_ticks: u16) {
        self.step_ticks = step_ticks;
        self.seize_ticks = seize_ticks;
    }

    fn kind(&self, mode: &Attack) -> AttackKind {
        match mode {
            Attack::Bind => AttackKind::Bind,
            Attack::Seize => AttackKind::Seize,
            Attack::Mixed => match self.serial % 3 {
                0 => AttackKind::Bind,
                1 => AttackKind::Bore,
                _ => AttackKind::Seize,
            },
            _ => AttackKind::Bore,
        }
    }

    // Visit one bounded stripe per unit before moving to another stripe.
    // Neither an impenetrable turret nor a dense patch can exhaust the
    // narrow-phase budget repeatedly without giving other units a turn.
    fn contacts(&mut self, r: &BlastRange, net: &Network, mode: &Attack, side: bool) {
        let nodes = net.nodes();
        if r.units.is_empty() || nodes.is_empty() {
            return;
        }
        let mut probes = PROBES;
        let turns = (PAIRS / CHUNK).min(r.units.len() * nodes.len().div_ceil(CHUNK));
        for _ in 0..turns {
            if probes < CHUNK || self.active.len() == ACTIVE {
                break;
            }
            let id = self.unit_cursor % r.units.len();
            let start = if self.node_cursor < nodes.len() {
                self.node_cursor
            } else {
                0
            };
            let end = (start + CHUNK).min(nodes.len());
            self.unit_cursor = (id + 1) % r.units.len();
            if self.unit_cursor == 0 {
                self.node_cursor = if end == nodes.len() { 0 } else { end };
            }
            let u = &r.units[id];
            if !u.status.alive
                || !eligible(u.kind)
                || r.allied(id) == side
                || self.active.iter().chain(&self.recent).any(|a| a.id == id)
                || self.cooldown.iter().any(|&(unit, _)| unit == id)
                || r.unit_under_construction(id)
            {
                continue;
            }
            let (lo, hi) = u.bounds();
            let kind = self.kind(mode);
            for (i, n) in nodes[start..end].iter().enumerate() {
                let p = n.at;
                if !n.live
                    || !n.connected
                    || (0..3).any(|i| {
                        p[i] < 0 || p[i] < lo[i].saturating_sub(1) || p[i] > hi[i].saturating_add(1)
                    })
                {
                    continue;
                }
                probes -= 1;
                let [x, y, z] = p.map(|v| v as u32);
                if !r.world.inside(x, y, z) || r.world.solid(x, y, z) {
                    continue;
                }
                // A surviving but damaged core cannot be seized. In Mixed
                // that must not block every later turn of the whole colony.
                // Prefer a drill on the same plate, or wrap a segment if it
                // is the only reachable surface. Explicit modes stay strict.
                let attack = if kind == AttackKind::Seize && !intact_core(&u.body) {
                    if *mode != Attack::Mixed {
                        break;
                    }
                    AttackKind::Bore
                } else {
                    kind
                };
                let hit = seed_contact(u, p, attack).map(|hit| (attack, hit)).or_else(|| {
                    if *mode != Attack::Mixed || attack == AttackKind::Bind {
                        return None;
                    }
                    seed_contact(u, p, AttackKind::Bind).map(|hit| (AttackKind::Bind, hit))
                });
                if let Some((actual, (part, face))) = hit {
                    let mut a = Strand::make(id, part, actual, p, face);
                    a.anchor_node = Some(start + i);
                    self.active.push(a);
                    self.serial = self.serial.wrapping_add(1);
                    break;
                }
            }
        }
    }

    pub(super) fn step(&mut self, r: &mut BlastRange, net: &Network, mode: Attack, allied: bool) {
        if matches!(mode, Attack::Off) || self.step_ticks == 0 || self.seize_ticks == 0 {
            self.active.clear();
            self.recent.clear();
            self.cooldown.clear();
            return;
        }
        for note in &self.recent {
            if !note.captured && note.ttl == 1 {
                if self.cooldown.len() == ACTIVE {
                    self.cooldown.remove(0);
                }
                self.cooldown.push((note.id, RETRY));
            }
        }
        self.recent.retain_mut(|a| {
            a.ttl -= 1;
            a.ttl > 0
                && r.units.get(a.id).is_some_and(|u| u.status.alive)
                && (r.allied(a.id) == allied) == a.captured
        });
        self.cooldown.retain_mut(|(_, ticks)| {
            *ticks -= 1;
            *ticks > 0
        });
        let (interval, duration) = (self.step_ticks, self.seize_ticks);
        let mut index = 0;
        while index < self.active.len() {
            let a = &mut self.active[index];
            match a.advance(r, allied, interval, duration) {
                Advance::Continue => {
                    a.tether(&r.units[a.id], net);
                    index += 1;
                }
                Advance::Abort => {
                    let a = self.active.remove(index);
                    if self.cooldown.len() == ACTIVE {
                        self.cooldown.remove(0);
                    }
                    self.cooldown.push((a.id, RETRY));
                }
                Advance::Complete => {
                    let mut a = self.active.remove(index);
                    a.anchor_node = None;
                    a.ttl = if a.captured { CONFIRM } else { 1 };
                    if a.captured && a.drilled > 0 && a.route[0] == a.skin[0].cell {
                        // Remember the physical lip, never hop to another
                        // plate if the original support subsequently detaches.
                        a.receipt_rim = rim(&r.units[a.id], a.part, a.route[0]);
                    }
                    if self.recent.len() == ACTIVE {
                        let victim = self.recent.iter().position(|x| !x.captured);
                        if !a.captured && victim.is_none() {
                            continue;
                        }
                        self.recent.remove(victim.unwrap_or(0));
                    }
                    self.recent.push(a);
                }
            }
        }
        self.contacts(r, net, &mode, allied);
    }

    pub(super) fn views(&self, r: &BlastRange) -> Vec<ContactView> {
        self.active
            .iter()
            .chain(&self.recent)
            .filter_map(|a| {
                let u = r.units.get(a.id)?;
                (a.ttl > 0 || a.attached(u)).then(|| a.view(u, self.seize_ticks))
            })
            .collect()
    }
}
