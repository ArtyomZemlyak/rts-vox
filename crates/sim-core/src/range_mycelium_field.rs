//! Local growth on real surfaces. A leading tip does not know the positions
//! of any deposits. Its lateral tips can fuse with the rest of the graph,
//! discover minerals, carry a packet or anchor an assault just like any tip.
use super::super::water::Water;
use super::*;
use fx::rng::Rng;
use modding::range_colony::Growth;

#[path = "range_mycelium_lace.rs"]
mod lace;

#[path = "range_mycelium_renewal.rs"]
mod renewal;
use renewal::Gap;

// Only the spatial representation is fixed. Work rates are in the layout.
// Signed integer samples on a 24-sector compass, scaled by 64.
const COMPASS: [[i32; 2]; 24] = [
    [64, 0],
    [62, 17],
    [55, 32],
    [45, 45],
    [32, 55],
    [17, 62],
    [0, 64],
    [-17, 62],
    [-32, 55],
    [-45, 45],
    [-55, 32],
    [-62, 17],
    [-64, 0],
    [-62, -17],
    [-55, -32],
    [-45, -45],
    [-32, -55],
    [-17, -62],
    [0, -64],
    [17, -62],
    [32, -55],
    [45, -45],
    [55, -32],
    [62, -17],
];
pub(super) const LEADERS: usize = COMPASS.len() / 2;
pub(super) const LATERALS: usize = LEADERS * 6;
pub(super) const BEARINGS: u8 = COMPASS.len() as u8;

#[derive(Clone, Copy)]
pub(super) struct Surface<'a> {
    pub world: &'a World,
    water: Option<&'a Water>,
    bounds: Option<Sensor>,
    pub(super) focus: Option<[i32; 2]>,
}

impl<'a> Surface<'a> {
    pub(super) fn new(world: &'a World, water: Option<&'a Water>, net: &Network) -> Self {
        Self {
            world,
            water: water.filter(|w| w.has_free_water()),
            focus: None,
            bounds: net.field.as_ref().map(|f| Sensor {
                at: net.root(),
                radius: f.reach,
            }),
        }
    }

    fn dry(self, p: Cell) -> bool {
        self.water
            .is_none_or(|water| water.amount(p.map(|a| a as u32)) == 0)
    }

    pub(super) fn supported(self, p: Cell) -> bool {
        self.bounds.is_none_or(|b| b.contains(p))
            && supported(self.world, p)
            && (self.bounds.is_none()
                || !self.world.on_frame(p[0] as u32, p[1] as u32, p[2] as u32))
            && self.dry(p)
    }

    pub(super) fn clear(self, a: Cell, b: Cell) -> bool {
        if !clear(self.world, a, b) {
            return false;
        }
        if self.water.is_none() || a[0] == b[0] || a[2] == b[2] {
            return true;
        }
        let y = a[1].max(b[1]);
        [[a[0], y, b[2]], [b[0], y, a[2]]].into_iter().all(|mut p| {
            if !supported(self.world, p) {
                p[1] -= 1;
            }
            self.dry(p)
        })
    }
}

#[derive(Clone, Copy)]
pub(in crate::blast) struct Sensor {
    pub at: Cell,
    pub radius: u32,
}
impl Sensor {
    pub(in crate::blast) fn contains(self, p: Cell) -> bool {
        let [dx, dy, dz] = std::array::from_fn(|i| self.at[i].abs_diff(p[i]));
        dx.max(dy).max(dz) <= self.radius
            && dx * dx + dy * dy + dz * dz <= self.radius * self.radius
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tip {
    pub id: Id,
    pub bearing: u8,
    pub age: u16,
    pub span: u16,
    pub fork: u16,
    pub depth: u8,
    /// Independent seed for curvature and a signed subcell steering error.
    pub phase: u16,
    pub error: i16,
}

#[path = "range_mycelium_crossing.rs"]
mod crossing;

#[path = "range_mycelium_graft.rs"]
mod graft;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Graft {
    pub base: Id,
    pub tip: Id,
    pub end: Id,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Field {
    pub graft: Option<Graft>,
    pub reach: u32,
    pub tuning: Growth,
    pub legacy: bool,
    pub leaders: VecDeque<Tip>,
    pub laterals: VecDeque<Tip>,
    pub steps: u32,
    pub sweep: u32,
    pub rng: Rng,
    /// Derived shortest distances. Additions usually affect just one tip.
    /// Loss of a real link still invalidates the entire shortest-path tree.
    pub costs: Vec<u32>,
}

impl Field {
    pub(super) fn new(root: Cell, reach: u32) -> Self {
        Self::tuned(root, reach, Growth::stock())
    }

    fn tuned(root: Cell, reach: u32, tuning: Growth) -> Self {
        let [x, y, z] = root.map(|v| v as u64);
        let mut rng = Rng::new(x | y << 16 | z << 32, u64::from(reach));
        let mut leaders = VecDeque::new();
        for bearing in [0, 12, 6, 18] {
            leaders.push_back(Tip {
                id: 0,
                bearing,
                age: 0,
                span: reach as u16 * 2,
                fork: 1 + rng.below(u32::from(tuning.fork_interval)) as u16,
                depth: 0,
                phase: rng.next_u32() as u16,
                error: 0,
            });
        }
        Self {
            reach,
            graft: None,
            tuning,
            legacy: false,
            leaders,
            laterals: VecDeque::new(),
            steps: 0,
            sweep: 0,
            rng,
            costs: vec![0],
        }
    }

    fn tips(&self) -> impl Iterator<Item = &Tip> {
        self.leaders.iter().chain(&self.laterals)
    }

    /// The old stream does not contain phases. Initialise them only at
    /// the first actual growth pass so loading a checkpoint is lossless.
    fn begin_growth(&mut self) {
        if self.legacy {
            for t in self.leaders.iter_mut().chain(&mut self.laterals) {
                t.phase = self.rng.next_u32() as u16;
            }
            self.legacy = false;
        }
    }

    fn lateral(&mut self, id: Id, bearing: u8, depth: u8) {
        if self.laterals.len() >= LATERALS {
            return;
        }
        let g = self.tuning;
        // A branch first forms a stem. Its children are long enough to
        // cross an open gap instead of immediately folding into the stem.
        let span = if depth == 1 {
            g.frond * 2 / 3 + self.rng.below(u32::from(g.frond * 2 / 3)) as u16
        } else {
            g.frond / 3 + self.rng.below(u32::from(g.frond / 2)) as u16
        };
        self.laterals.push_back(Tip {
            id,
            bearing,
            depth,
            span,
            age: 0,
            fork: (span / 4).max(1) + self.rng.below(u32::from(span / 4).max(1)) as u16,
            phase: self.rng.next_u32() as u16,
            error: 0,
        });
    }

    // A fixed queue length divided by a small side budget can strand a
    // new split for hundreds of ticks. Limit simultaneous work instead.
    fn fan_limit(&self, growth: u32) -> usize {
        let side = growth.saturating_sub(growth.div_ceil(u32::from(self.tuning.side_stride)));
        (side as usize * 3 / 2).clamp(LEADERS, LATERALS)
    }

    // Once a broad wave has had to renew a substantial share of its
    // leaders, keep room for branching on the routes it established.
    // This criterion also works on a field with little or no ore.
    fn returning(&self, growth: u32) -> bool {
        growth >= 2 * LEADERS as u32 && self.sweep >= (LEADERS / 2) as u32
    }

    // Compare only our own growing tips. A fork may leave on either
    // side of its stem. Never probe terrain, future ore or a path at
    // the projected position. Only sense() can actually leave the fork.
    fn fan_side(&mut self, stem: Tip, nodes: &[Node], ground: Surface<'_>) {
        // The stem has just advanced to a fresh slot. Only a daughter
        // created by this split can already be waiting there.
        let Some(&child) = self.laterals.back() else { return };
        if child.id != stem.id || child.age != 0 || child.depth != stem.depth + 1 {
            return;
        }
        let [x, y, z] = nodes[stem.id as usize].at;
        let span = i32::from(child.span.min(self.tuning.frond));
        let room = |bearing: u8| {
            let [u, v] = COMPASS[bearing as usize];
            let p = [x + u * span / 64, y, z + v * span / 64];
            if p[0] <= 0 || p[0] >= ground.world.nx as i32 - 1
                || p[2] <= 0 || p[2] >= ground.world.nz as i32 - 1
                || ground.bounds.is_some_and(|b| !b.contains(p))
            {
                return 0;
            }
            // Beyond one frond a neighbour cannot change the decision.
            let mut gap = 10 * span as u32;
            for t in self.tips().filter(|t| t.id != stem.id) {
                let at = nodes[t.id as usize].at;
                if at[0].abs_diff(p[0]).max(at[2].abs_diff(p[2])) * 10 < gap {
                    gap = gap.min(distance(p, at));
                }
            }
            gap
        };
        let other = (2 * stem.bearing + BEARINGS - child.bearing) % BEARINGS;
        let here = room(child.bearing);
        if here < 10 * span as u32 && room(other) > here + span as u32 {
            self.laterals.back_mut().unwrap().bearing = other;
        }
    }

    fn sprout(&mut self, tip: &mut Tip, limit: usize, spread: bool) {
        if tip.age != tip.fork || tip.depth == 2 {
            return;
        }
        let g = self.tuning;
        let spacing = g.fork_interval + self.rng.below(u32::from(g.fork_interval)) as u16;
        // A primary forks twice at different points, on alternating sides.
        // Children begin at the parent's actual position with their own bias.
        let lag = tip.phase % (1 + g.frond.min(self.reach as u16 / 12));
        if tip.depth == 0 && tip.bearing.is_multiple_of(6) && tip.fork <= 2 * g.fork_interval + lag
        {
            let first = tip.fork <= g.fork_interval;
            let offset = if first == (tip.phase & 1 == 0) {
                2
            } else {
                BEARINGS - 2
            };
            if self.leaders.len() + 1 < LEADERS {
                self.leaders.push_back(Tip {
                    bearing: (tip.bearing + offset) % BEARINGS,
                    fork: tip.age + spacing,
                    phase: self.rng.next_u32() as u16,
                    error: 0,
                    ..*tip
                });
            }
            if first {
                tip.fork = 1 + spacing + lag;
                return;
            }
        } else {
            let first = tip.depth == 0;
            let full = self.laterals.len() + usize::from(!first) >= limit;
            let stems = self.laterals.iter().filter(|t| t.depth == 1).count();
            if full || (first && stems >= limit * 3 / 5) {
                // Make room for an advancing split by releasing an already
                // established tip. Its physical branch can still carry flow.
                let candidate = self
                    .laterals
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        (!first || t.depth == 1)
                            && t.age >= g.frond * 2 / 3
                            && (!spread || t.age * 3 >= t.span * 2)
                    })
                    .max_by_key(|(_, t)| {
                        (u32::from(t.age) * 256 / u32::from(t.span), Reverse(t.id))
                    });
                if let Some((i, _)) = candidate {
                    self.laterals.remove(i);
                } else {
                    tip.fork = tip.age + spacing / 2;
                    return;
                }
            }
            let turn = 3 + self.rng.below(3) as u8;
            let offset = if self.rng.below(2) == 0 {
                turn
            } else {
                BEARINGS - turn
            };
            let old = self.laterals.len();
            self.lateral(tip.id, (tip.bearing + offset) % BEARINGS, tip.depth + 1);
            if spread && self.laterals.len() > old {
                // A fork still earns each step separately. A secondary
                // shoot needs more than a few cells to span a real gap.
                let child = self.laterals.back_mut().unwrap();
                child.span = (child.span + g.frond / 2).min(2 * g.frond);
            }
        }
        tip.fork = tip.age + spacing;
    }
}

impl Tip {
    fn heading(self, root: Cell, at: Cell, g: Growth) -> [i32; 2] {
        self.course(root, at, g, false)
    }

    fn course(self, root: Cell, at: Cell, g: Growth, broad: bool) -> [i32; 2] {
        let [u, v] = COMPASS[self.bearing as usize];
        // On a broad front siblings follow slightly different corridors.
        // Keep the saved sector for initial splitting and restart. Shift
        // its actual axis before lateral correction, or the same twelve
        // rays reappear as soon as each long bend straightens.
        let skew = if broad && self.depth == 0 {
            (i32::from(self.phase >> 5) % 33 - 16) * i32::from(g.bend) / 64
        } else {
            0
        };
        let (u, v) = (u - v * skew / 64, v + u * skew / 64);
        // Short bends ride a longer drifting course. Both waves are local
        // to a tip. No frame clock, floating point, or global radial phase.
        let phase = i32::from(self.phase);
        let wave = |period: i32, shift: i32| {
            let t = (i32::from(self.age) + shift) % (4 * period);
            ((t - 2 * period).abs() - period) * i32::from(g.bend) / period
        };
        let span = i32::from(g.fork_interval) + phase % i32::from(g.fork_interval);
        let sway = wave(span, phase) + wave(span * 2 + 1, phase / 5) / 2;
        let offset = (at[2] - root[2]) * u - (at[0] - root[0]) * v;
        let correction = if self.depth == 0 {
            // A split keeps drifting across its nominal bearing. Pull back
            // only once it leaves a corridor whose width grows with range.
            // The long bend varies per tip, including siblings.
            let along = ((at[0] - root[0]) * u + (at[2] - root[2]) * v).max(0);
            let free = along / 8;
            let excess = offset - offset.clamp(-free, free);
            let drift = wave(i32::from(g.frond) + span, phase / 3) / 3;
            (excess / (4 * i32::from(g.frond))).clamp(-24, 24) - drift
        } else {
            0
        };
        let side = sway + phase % 15 - 7 - correction;
        let [x, z] = [u - v * side / 64, v + u * side / 64];
        let scale = x.abs().max(z.abs()).max(1);
        [x * 64 / scale, z * 64 / scale]
    }
}

impl Network {
    pub fn foraging(root: Cell, cfg: Config, reach: u32) -> Option<Self> {
        Self::foraging_with_growth(root, cfg, reach, Growth::stock())
    }

    pub(in crate::blast) fn foraging_with_growth(
        root: Cell,
        cfg: Config,
        reach: u32,
        tuning: Growth,
    ) -> Option<Self> {
        if !(4..=1024).contains(&reach) || !tuning.valid() {
            return None;
        }
        let mut net = Self::new(root, cfg)?;
        net.field = Some(Field::tuned(root, reach, tuning));
        net.restore_tips();
        Some(net)
    }

    pub(in crate::blast) fn growth_profile(&self) -> Option<Growth> {
        self.field.as_ref().map(|f| f.tuning)
    }

    pub(in crate::blast) fn field_reach(&self) -> Option<u32> {
        self.field.as_ref().map(|f| f.reach)
    }

    pub(in crate::blast) fn sensors(&self) -> Vec<Sensor> {
        let Some(f) = &self.field else {
            return Vec::new();
        };
        let root = self.root();
        let mut sensors = Vec::with_capacity(1 + f.leaders.len() + f.laterals.len());
        if !self.nodes[0].live {
            return sensors;
        }
        for id in std::iter::once(0)
            .chain(f.tips().map(|t| t.id))
            .chain(f.graft.map(|g| g.tip))
            .chain(self.routes.iter().map(|r| r.tip))
        {
            let n = &self.nodes[id as usize];
            if !n.connected {
                continue;
            }
            sensors.push(f.sensor(root, n.at));
        }
        sensors.sort_unstable_by_key(|s| key(s.at));
        sensors.dedup_by_key(|s| s.at);
        sensors
    }

    pub(super) fn restore_tips(&mut self) {
        let Some(f) = self.field.as_mut() else { return };
        for n in &mut self.nodes {
            n.front = false;
        }
        let keep = |t: &Tip| self.nodes[t.id as usize].connected;
        f.leaders.retain(keep);
        f.laterals.retain(keep);
        if let Some(g) = f.graft {
            if g.valid(&self.nodes, f.tuning) {
                self.nodes[g.tip as usize].front = true;
            } else {
                f.graft = None;
            }
        }
        for t in f.tips() {
            self.nodes[t.id as usize].front = true;
        }
    }

    // Adding a node cannot increase distances. Only propagate strict
    // improvements, starting at this insertion, including any rejoined island.
    pub(super) fn link_new(&mut self, id: Id) {
        let Some(f) = self.field.as_mut() else { return };
        let i = id as usize;
        f.costs.resize(self.nodes.len(), u32::MAX);
        f.costs[i] = u32::MAX;
        let rank = |n: &Node| (Reverse(n.strength), key(n.at));
        let Some((cost, _, parent)) = self.nodes[i]
            .links
            .iter()
            .copied()
            .filter_map(|p| {
                let n = &self.nodes[p as usize];
                let cost = f.costs[p as usize].checked_add(distance(n.at, self.nodes[i].at))?;
                Some((cost, rank(n), p))
            })
            .min()
        else {
            self.nodes[i].connected = false;
            return;
        };
        f.costs[i] = cost;
        self.nodes[i].parent = Some(parent);
        let mut open =
            std::collections::BinaryHeap::from([Reverse((cost, key(self.nodes[i].at), id))]);
        while let Some(Reverse((cost, _, id))) = open.pop() {
            let i = id as usize;
            if f.costs[i] != cost {
                continue;
            }
            self.nodes[i].connected = true;
            let at = self.nodes[i].at;
            for slot in 0..self.nodes[i].links.len() {
                let j = self.nodes[i].links[slot] as usize;
                let next = self.nodes[j].at;
                let candidate = cost + distance(at, next);
                if candidate < f.costs[j] {
                    f.costs[j] = candidate;
                    self.nodes[j].parent = Some(id);
                    open.push(Reverse((candidate, key(next), j as Id)));
                } else if candidate == f.costs[j]
                    && self.nodes[j]
                        .parent
                        .is_some_and(|p| rank(&self.nodes[i]) < rank(&self.nodes[p as usize]))
                {
                    self.nodes[j].parent = Some(id);
                }
            }
        }
    }

    // The parent gradient strictly descends. Walk the more distant end
    // toward the root until the paths meet or we have proved a detour
    // at least as long as a normal frond. No world query and no new path.
    fn spans_gap(&self, mut a: usize, mut b: usize, span: u16) -> bool {
        let costs = &self.field.as_ref().unwrap().costs;
        for _ in 0..span {
            if a == b {
                return false;
            }
            if costs[a] < costs[b] {
                std::mem::swap(&mut a, &mut b);
            }
            let Some(parent) = self.nodes[a].parent else {
                return false;
            };
            a = parent as usize;
        }
        true
    }

    /// Trim from the ends inwards. Mark complete supply lines once, including
    /// tips, real pending/cargo claims, live anchors and current receivers.
    /// Leaf removals cannot invalidate a shortest path that survives them.
    pub(super) fn retire(&mut self, goals: &[Cell], anchors: &[Id]) {
        let len = self.nodes.len();
        let cap = self.cfg.max_nodes as usize;
        let free = cap - self.nodes.iter().filter(|n| n.live).count();
        let rescue = self.repair_due();
        let Some(f) = self.field.as_mut() else {
            return;
        };
        f.begin_growth();
        // A discretionary connection must never pin the last vacancy or
        // compete with a stranded packet. Its existing cells remain real.
        let protected = f.graft.and_then(|g| {
            if free == 0 || rescue {
                return None;
            }
            g.protected(&self.nodes, f, cap)
        });
        if protected.is_none() {
            f.graft = None;
        }
        let timeout = f.tuning.idle_ticks;
        let grace = timeout / f.tuning.side_stride;
        let reserve = (cap * usize::from(f.tuning.renewal_percent) / 100)
            .max((self.cfg.growth_budget as usize).min(cap / 4));
        let pressure = free < reserve;
        let mut keep = vec![false; len];
        let mut children = vec![0u8; len];
        keep[0] = true;
        let mut pinned = 1;
        for n in &self.nodes {
            if let Some(id) = n.parent {
                children[id as usize] += 1;
            }
        }
        for id in self
            .routes
            .iter()
            .map(|r| r.tip)
            .chain(self.pending.map(|p| p.id))
            .chain(self.packets.iter().map(|p| p.id))
            .chain(anchors.iter().copied())
            .chain(protected.into_iter().flatten())
            .chain(goals.iter().filter_map(|&p| self.collector(p)))
            .chain(
                self.nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.live && !n.scout && n.strength > 1)
                    .map(|(i, _)| i as Id),
            )
        {
            let mut i = id as usize;
            while i < len && !keep[i] {
                keep[i] = true;
                pinned += 1;
                let Some(parent) = self.nodes[i].parent else {
                    break;
                };
                i = parent as usize;
            }
        }
        // The scarce resource is *unshared length*, not the tip count.
        // Keep a working margin for the next generation. A bud on a paid
        // trunk is cheap, even a long way from the root. Retire only paths
        // which would consume that margin, preserving round-robin order.
        let mut room = cap.saturating_sub(pinned);
        if pressure {
            room -= reserve.min(room / 2);
        }
        let mut path = Vec::new();
        let mut admit = |t: &Tip, available: &mut usize| {
            path.clear();
            let mut i = t.id as usize;
            while !keep[i] {
                if path.len() >= *available {
                    return false;
                }
                path.push(i);
                let Some(p) = self.nodes[i].parent else {
                    break;
                };
                i = p as usize;
            }
            *available -= path.len();
            for &j in &path {
                keep[j] = true;
            }
            true
        };
        let f = self.field.as_mut().unwrap();
        let returning = pressure && f.returning(self.cfg.growth_budget);
        if pressure {
            // Reserve space in proportion to the work the sides can do.
            // A fresh carrier joining the paid network must not suddenly
            // reduce the entire scouting allowance at a density threshold.
            let stride = usize::from(f.tuning.side_stride);
            let shoots = f.fan_limit(self.cfg.growth_budget) * usize::from(f.tuning.frond);
            // Trunks become potential growth sites as traffic spreads.
            // Each additional pinned cell beyond the leading share allows
            // one more lateral cell, preserving a share for new exploration.
            let rim = (room / stride).min(shoots / 2) + pinned.saturating_sub(cap / stride);
            let rim = if returning { rim.max(shoots * 2) } else { rim };
            let rim = rim.min(room - room / stride);
            room -= rim;
            // A lone searching front is hard to replace. Shared paths are
            // charged once, in order of decreasing separation. Applying the
            // resulting mask leaves the actual growth queue in FIFO order.
            let mut priority = [(0u32, [0; 3], 0usize); LEADERS];
            for (i, t) in f.leaders.iter().enumerate() {
                let at = self.nodes[t.id as usize].at;
                let separation = f
                    .leaders
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| i != *j)
                    .map(|(_, other)| distance(at, self.nodes[other.id as usize].at))
                    .min()
                    .unwrap_or(u32::MAX);
                priority[i] = (u32::MAX - separation, key(at), i);
            }
            let order = &mut priority[..f.leaders.len()];
            order.sort_unstable();
            let mut admitted = [false; LEADERS];
            for &(_, _, i) in order.iter() {
                admitted[i] = admit(&f.leaders[i], &mut room);
            }
            let mut decision = admitted.into_iter();
            f.leaders.retain(|_| decision.next().unwrap());
            room += rim;
        } else {
            f.leaders.retain(|t| admit(t, &mut room));
        }
        if returning {
            // A small offshoot of a rejected distant leader must not pin
            // hundreds of cells ahead of many branches on supplied stems.
            // First fund short, shared paths. Spend the rest in FIFO order.
            let mut accepted = [false; LATERALS];
            let local = 2 * usize::from(f.tuning.frond);
            for (i, tip) in f.laterals.iter().enumerate() {
                let mut credit = local.min(room);
                let before = credit;
                accepted[i] = admit(tip, &mut credit);
                room -= before - credit;
            }
            let mut accepted = accepted.into_iter();
            f.laterals
                .retain(|t| accepted.next().unwrap() || admit(t, &mut room));
        } else {
            f.laterals.retain(|t| admit(t, &mut room));
        }
        // Once freight, primary growth and live buds have been admitted,
        // a small part of the unclaimed tissue may back up paid paths.
        // Reconsider only joints that are actually due to fold away.
        let allowance = if !rescue && free > 0
            && self.cfg.growth_budget >= 2 * LEADERS as u32
            && self.packets.iter().any(|p| self.nodes[p.id as usize].connected)
        {
            room.min(pinned / usize::from(f.tuning.side_stride))
        } else {
            0
        };
        let mut joints = Vec::new();
        let mut leaves = std::collections::BinaryHeap::new();
        // Withdraw one layer from many tips before folding back again
        // along a single branch. A long dead end may still free multiple
        // slots, but only through a bounded number of layers per tick.
        let rank = |i: usize, n: &Node, layer: usize, delayed: bool| {
            (
                Reverse(delayed),
                // Under pressure the thousands of idle cells in a long,
                // exhausted spoke can otherwise outlast each new fork.
                // Fold back stale wood first, still one bounded layer at
                // a time and still admitting fresh leaves as a fallback.
                pressure && n.idle >= grace,
                Reverse(layer),
                n.idle,
                Reverse(key(n.at)),
                i,
            )
        };
        for (i, n) in self.nodes.iter_mut().enumerate().skip(1) {
            if !n.live {
                continue;
            }
            if keep[i] {
                // Transport explicitly resets idle on every paid hop.
                // Preserve ordinary decay through short lulls and repairs.
                // After that, divide the *remaining* strength by the time
                // left until retirement. Reuse resets the clock at once.
                if !n.scout && n.strength > 1 {
                    if !rescue && n.connected {
                        n.idle = n.idle.saturating_add(1);
                        if n.idle > grace {
                            let remaining = timeout.saturating_sub(n.idle).saturating_add(1);
                            let loss = (n.strength - 1).div_ceil(remaining);
                            n.strength -= loss;
                        }
                    }
                } else {
                    n.idle = 0;
                }
                continue;
            }
            n.idle = n.idle.saturating_add(1);
            if children[i] == 0 && (pressure || n.idle >= timeout) {
                if allowance > 0 && n.connected && n.links.len() > 1 {
                    joints.push((f.costs[i], key(n.at), i));
                }
                leaves.push(rank(i, n, 0, false));
            }
        }
        let layers = usize::from(f.tuning.side_stride);
        let limit = self.cfg.growth_budget as usize;
        let mut left = limit;
        let span = f.tuning.frond.max(NEIGHBOURS.len() as u16);
        let mut checks = if returning && !rescue {
            limit.min(LATERALS)
        } else {
            0
        };
        if !joints.is_empty() {
            self.backup_paths(&mut joints, &mut keep, allowance);
        }
        while let Some((Reverse(delayed), _, Reverse(layer), _, _, i)) = leaves.pop() {
            if left == 0 {
                break;
            }
            let n = &self.nodes[i];
            if keep[i] || (n.idle < timeout && !pressure) {
                continue;
            }
            // A tree leaf can be the only link across a real loop. Prefer
            // to reclaim a blind end first, but never reserve a slot or
            // prevent same-tick fallback, physical damage or cargo rescue.
            if checks > 0 && !delayed && n.connected && n.idle < grace && n.links.len() > 1 {
                let joined = n.links.iter().any(|&other| {
                    if Some(other) == n.parent || checks == 0 {
                        return false;
                    }
                    checks -= 1;
                    self.spans_gap(i, other as usize, span)
                });
                if joined {
                    leaves.push(rank(i, n, layer, true));
                    continue;
                }
            }
            if let Some(parent) = n.parent {
                let p = parent as usize;
                children[p] -= 1;
                if layer + 1 < layers && children[p] == 0 && !keep[p] {
                    leaves.push(rank(p, &self.nodes[p], layer + 1, false));
                }
            }
            self.sever(i as Id);
            self.field.as_mut().unwrap().costs[i] = u32::MAX;
            left -= 1;
        }
        if left != self.cfg.growth_budget as usize {
            // A search frontier can now contain a newly vacant coordinate.
            // Rebuild only its derived queue, as the decoder would.
            for route in &mut self.routes {
                route.reindex(&self.nodes, &self.index, self.cfg.max_nodes);
            }
        }
    }

    // Score gaps between active sensors on a moving ring. Only the world
    // bounds and our own live tissue are inputs. The ring is a direction
    // sample, never a target for the route planner or a remote terrain read.
    fn restart(&mut self, world: &World) {
        let root = self.root();
        let f = self.field.as_mut().unwrap();
        let sweep = f.sweep;
        f.sweep = f.sweep.wrapping_add(1);
        let r = f.reach as i32;
        let radius = r
            - (r / 2) * ((sweep.wrapping_mul(7) % u32::from(BEARINGS)) as i32)
                / i32::from(BEARINGS);
        let bounds = [world.nx as i32, world.nz as i32];
        let sample = |index: usize| {
            let [dx, dz] = COMPASS[index];
            let mut span = radius;
            for (u, origin, extent) in [(dx, root[0], bounds[0]), (dz, root[2], bounds[1])] {
                if u != 0 {
                    let margin = if u > 0 { extent - 1 - origin } else { origin };
                    span = span.min(64 * margin.max(0) / u.abs());
                }
            }
            [root[0] + dx * span / 64, root[1], root[2] + dz * span / 64]
        };
        let stride = u32::from(f.tuning.side_stride);
        let sector = if sweep.is_multiple_of(stride) {
            // Keep a fair rotating share for previously sampled sectors.
            (sweep / stride).wrapping_mul(7) as usize % COMPASS.len()
        } else {
            (0..COMPASS.len())
                .max_by_key(|&i| {
                    let p = sample(i);
                    let gap = f
                        .tips()
                        .map(|t| distance(p, self.nodes[t.id as usize].at))
                        .fold(distance(p, root), u32::min);
                    (gap, Reverse(key(p)))
                })
                .unwrap()
        };
        let goal = sample(sector);
        // Regrow from the closest real branch, including distal shoots.
        // Prefer a short runway to restarting directly on a boundary.
        let start = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.connected)
            .min_by_key(|(_, n)| (distance(n.at, goal), key(n.at)))
            .map_or(0, |(i, _)| i as Id);
        let at = self.nodes[start as usize].at;
        let bearing = if distance(at, goal) <= 10 * u32::from(f.tuning.smell) {
            sector as u8
        } else {
            COMPASS
                .iter()
                .enumerate()
                .max_by_key(|(i, v)| {
                    (
                        (goal[0] - at[0]) * v[0] + (goal[2] - at[2]) * v[1],
                        Reverse(*i),
                    )
                })
                .unwrap()
                .0 as u8
        };
        f.leaders.push_back(Tip {
            id: start,
            bearing,
            age: 0,
            span: (f.reach * 2) as u16,
            fork: 2 * f.tuning.fork_interval + f.tuning.frond + 1,
            depth: 0,
            phase: f.rng.next_u32() as u16,
            error: 0,
        });
    }

    pub(in crate::blast) fn focus_due(&self) -> bool {
        self.turn != 0
            && self.field.as_ref().is_some_and(|field| {
                let g = field.tuning;
                self.turn
                    .is_multiple_of(u32::from(g.bud_ticks) * u32::from(g.side_stride))
            })
    }

    // A marker conveys two horizontal coordinates, never a terrain sample.
    // Sample our own live tissue within the same budget as an ordinary bud.
    // Only sense() can later advance a tip, using the ordinary growth quota.
    fn direct_bud(&mut self, point: [i32; 2], release: Option<usize>) {
        let f = self.field.as_mut().unwrap();
        let g = f.tuning;
        let mut best = None;
        for _ in 0..LATERALS {
            let id = f.rng.below(self.nodes.len() as u32);
            let n = &self.nodes[id as usize];
            if !n.connected || n.links.is_empty() || n.links.len() > 3 {
                continue;
            }
            let at = n.at;
            let toward = [point[0] - at[0], point[1] - at[2]];
            if toward == [0, 0] {
                continue;
            }
            let range = distance(at, [point[0], at[1], point[1]]);
            let bearing = COMPASS
                .iter()
                .enumerate()
                .max_by_key(|(_, v)| v[0] * toward[0] + v[1] * toward[1])
                .unwrap()
                .0 as u8;
            let [dx, dz] = COMPASS[bearing as usize];
            let crowded = [2, 4].iter().any(|&step| {
                let p = [at[0] + dx * step / 64, at[1], at[2] + dz * step / 64];
                self.index
                    .get(&p)
                    .is_some_and(|&i| self.nodes[i as usize].live)
            });
            let near = f.laterals.iter().any(|t| {
                distance(self.nodes[t.id as usize].at, at) < 10 * u32::from(g.fork_interval)
            });
            // Bounded local penalties spread competing tips across a sector
            // without sending them to a distant gap on the opposite side.
            let penalty = u32::from(crowded) * u32::from(g.frond)
                + u32::from(near) * u32::from(g.fork_interval);
            let rank = (range + 10 * penalty, key(at), id, bearing);
            if best.is_none_or(|old| rank < old) {
                best = Some(rank);
            }
        }
        if let Some((_, _, id, bearing)) = best {
            if let Some(i) = release {
                f.laterals.remove(i);
            }
            f.lateral(id, bearing, 1);
        }
    }

    // Spatial distance to a growing tip does not locate bifurcations:
    // the tip of a long side shoot can already be far from its stem.
    // Follow both sides only as far as one local spacing allowance. Every
    // counted cell must have carried freight along a parent route. Stop at crosslinks.
    fn bare_shoulder(nodes: &[Node], id: Id, gain: u16, limit: u16) -> u16 {
        let n = &nodes[id as usize];
        let &[a, b] = n.neighbours() else { return 0 };
        if id == 0 || !n.connected || n.scout || n.strength < gain {
            return 0;
        }
        let mut sides = [(id, a), (id, b)];
        for step in 0..limit {
            for (prev, at) in &mut sides {
                let node = &nodes[*at as usize];
                let &[u, v] = node.neighbours() else { return step };
                if *at == 0 || !node.connected || node.scout || node.strength < gain
                    || (node.parent != Some(*prev) && nodes[*prev as usize].parent != Some(*at))
                {
                    return step;
                }
                let next = if u == *prev { v } else { u };
                *prev = *at;
                *at = next;
            }
        }
        limit
    }

    // Visit a small bounded sample of existing carriers. A fresh bud grows
    // away from its local incoming edge, without consulting the root bearing
    // or the deposit list. No cell appears until sense() admits a real step.
    fn bud(&mut self, limit: usize, mature: bool, focus: Option<[i32; 2]>) {
        let root = self.root();
        let f = self.field.as_ref().unwrap();
        let g = f.tuning;
        if !self.turn.is_multiple_of(u32::from(g.bud_ticks)) {
            return;
        }
        // A large allowance can keep a whole generation at the edge
        // before the pool fills. Once leaders start returning, let a
        // working colony reseed the quiet inner half of its own reach.
        let inner = focus.is_none() && self.inner_lull(limit);
        // A player marker keeps every scheduled opportunity. On the
        // remaining beats a spent wave may branch back into a quiet belt
        // before its primary tips have reached the boundary and restarted.
        let gap = if !inner && focus.is_none() {
            self.renewal_gap(limit)
        } else {
            None
        };
        let renewing = inner || gap.is_some();
        let mature = mature || renewing || self.quiet_interior();
        // A mature, fully subscribed fan queue can otherwise leave paid
        // stems bare indefinitely. Only an established shoot can yield its
        // turn and only to an actual open site on a fed trunk.
        let full = f.laterals.len() >= limit;
        let stems = f.laterals.iter().filter(|t| t.depth == 1).count();
        let settled = self.nodes.len() == self.cfg.max_nodes as usize && mature;
        let crowded_queue = full || stems >= limit / 2;
        let release = if crowded_queue {
            if !mature && focus.is_none() {
                return;
            }
            let Some((i, _)) = f
                .laterals
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    // If only the stem share is full, sacrificing its
                    // daughter buys no stem space. Keep both generations.
                    (!settled || full || t.depth == 1)
                        && u32::from(t.age) * 3 >= u32::from(t.span) * 2
                })
                .max_by_key(|(_, t)| {
                    let outside = !settled && gap.is_some()
                        && distance(root, self.nodes[t.id as usize].at) > 5 * f.reach;
                    let surplus = settled && stems >= limit / 2 && t.depth == 1;
                    (outside, surplus, u32::from(t.age) * 256 / u32::from(t.span), Reverse(t.id))
                })
            else {
                return;
            };
            Some(i)
        } else {
            None
        };
        if let Some(point) = focus {
            // Replace this ordinary branching opportunity, never a leader,
            // a search reservation or a step of cargo recovery.
            self.direct_bud(point, release);
            return;
        }
        // One ordinary bud per cycle can try a lateral crossing. Keep
        // renewal and player guidance on their own earlier opportunity.
        let spreading = mature && f.returning(self.cfg.growth_budget);
        if (spreading || gap.is_some()) && !inner
            && (self.turn / u32::from(g.bud_ticks)) % u32::from(g.side_stride) == 1
            && self.cross_bud(release, gap)
        {
            return;
        }
        let f = self.field.as_mut().unwrap();
        let inner_radius = f.inner_radius();
        let mut choices = if spreading { g.side_stride } else { 1 };
        // Sometimes reuse a quiet shoulder before it becomes an idle
        // leaf. This is a priority among already sampled physical sites,
        // not an extra tip or a claim to any of the freight it carried.
        let reuse =
            mature && (self.turn / u32::from(g.bud_ticks)).is_multiple_of(u32::from(g.side_stride));
        let mut best = None;
        for _ in 0..LATERALS {
            let id = f.rng.below(self.nodes.len() as u32);
            let n = &self.nodes[id as usize];
            if !n.connected
                || n.links.len() < 2
                || n.links.len() > 3
                || distance(n.at, root) <= 10 * u32::from(g.smell)
                || (inner && distance(n.at, root) > inner_radius)
                || gap.is_some_and(|zone| !zone.contains(root, n.at))
            {
                continue;
            }
            let fed = !n.scout && n.strength >= self.cfg.reinforcement;
            let constrained = if settled { full } else { crowded_queue };
            if constrained && !renewing && !fed && !(reuse && f.returning(self.cfg.growth_budget)) {
                continue;
            }
            let Some(parent) = n.parent else {
                continue;
            };
            let from = self.nodes[parent as usize].at;
            let [dx, dz] = [n.at[0] - from[0], n.at[2] - from[2]];
            let axis = COMPASS
                .iter()
                .enumerate()
                .max_by_key(|(_, v)| v[0] * dx + v[1] * dz)
                .unwrap()
                .0 as u8;
            let turn = 4 + f.rng.below(4) as u8;
            let bearing = (axis
                + if f.rng.below(2) == 0 {
                    turn
                } else {
                    BEARINGS - turn
                })
                % BEARINGS;
            let [x, z] = COMPASS[bearing as usize];
            let at = n.at;
            let crowded = [2, 4].iter().any(|&step| {
                let p = [at[0] + x * step / 64, at[1], at[2] + z * step / 64];
                self.index
                    .get(&p)
                    .is_some_and(|&i| self.nodes[i as usize].live)
            });
            // Let mature carriers seed the quiet spaces along a route.
            // In an empty sector an unreinforced strand may do the same.
            let gap = f
                .laterals
                .iter()
                .map(|t| distance(self.nodes[t.id as usize].at, at))
                .min()
                .unwrap_or(u32::MAX);
            let near = gap < 10 * u32::from(if renewing { g.fork_interval } else { g.frond });
            if constrained && (crowded || near) {
                continue;
            }
            let fading = reuse && fed && n.idle > g.idle_ticks / g.side_stride;
            // Reorder only the existing legal candidates at capacity.
            // Keep priority for empty sectors, old traffic and guidance.
            let bare = if settled && fed && !crowded && !near {
                Self::bare_shoulder(&self.nodes, id, self.cfg.reinforcement,
                    g.frond.min(g.fork_interval * 2))
            } else {
                0
            };
            let rank = (
                crowded,
                near,
                !fed,
                reuse && !fading,
                Reverse((bare, gap)),
                n.links.len(),
                key(at),
                id,
                bearing,
            );
            if best.is_none_or(|old| rank < old) {
                best = Some(rank);
            }
            if !renewing && !crowded && !near && fed && (!reuse || fading) && n.links.len() <= 2 {
                // Spread renewed fans across open stretches of the same
                // supplied tissue, within the existing bounded sample.
                choices -= 1;
                if choices == 0 {
                    break;
                }
            }
        }
        if let Some((_, _, _, _, _, _, _, id, bearing)) = best {
            if let Some(i) = release {
                f.laterals.remove(i);
            }
            f.lateral(id, bearing, 1);
            if renewing || (mature
                && !self.nodes[id as usize].scout
                && self.nodes[id as usize].strength >= self.cfg.reinforcement)
            {
                // Let a returning bud span the gap between established stems.
                // Its first fork and the per-tick growth budget are unchanged.
                if let Some(t) = f.laterals.back_mut() {
                    t.span = (t.span + g.frond * 2 / 3).min(2 * g.frond);
                }
            }
        }
    }

    /// Accumulate the transverse error instead of snapping the instantaneous
    /// heading to an axis. Clamp after obstacles to avoid a long forced turn.
    // A mature leader can spend its remaining life sliding along a wall.
    // Only steer after a straight run of unpaid cells with saturated lateral
    // error. No geometry is inserted here. sense() must still pay for and
    // validate the next step against the current world and vacancies.
    fn leave_wall(&self, ground: Surface<'_>, tip: &mut Tip) {
        let broad = self.cfg.growth_budget >= 2 * LEADERS as u32;
        if tip.depth != 0
            || tip.error.unsigned_abs() != 64
            || (self.nodes.len() != self.cfg.max_nodes as usize
                && !(broad && self.field.as_ref().unwrap().laterals.len() >= LEADERS))
            || ground.focus.is_some()
        {
            return;
        }
        let g = self.field.as_ref().unwrap().tuning;
        if tip.age < g.frond || !tip.age.is_multiple_of(g.fork_interval) {
            return;
        }
        let mut n = &self.nodes[tip.id as usize];
        let at = n.at;
        let Some(parent) = n.parent else { return };
        let from = self.nodes[parent as usize].at;
        let (dx, dz) = (at[0] - from[0], at[2] - from[2]);
        let axis: i32 = match (dx, dz) {
            (1, 0) => 0,
            (0, 1) => 6,
            (-1, 0) => 12,
            (0, -1) => 18,
            _ => return,
        };
        // Stop at a live carrier or a change of direction. No history
        // state is added to the codec, and revisiting this costs eight IDs.
        for _ in 0..8 {
            if !n.scout || !n.connected || n.source {
                return;
            }
            let Some(id) = n.parent else { return };
            let p = &self.nodes[id as usize];
            if p.at != [n.at[0] - dx, n.at[1], n.at[2] - dz] {
                return;
            }
            n = p;
        }
        // Residual = dx*heading_z - dz*heading_x. Its sign identifies
        // the obstructed side. An occupied but walkable cell is not a wall.
        let sign = i32::from(tip.error.signum());
        let (sx, sz) = (dz * sign, -dx * sign);
        let [x, y, z] = at;
        if [0, -1, 1].into_iter().any(|dy| {
            let p = [x - sx, y + dy, z - sz];
            ground.supported(p) && ground.clear(at, p)
        }) {
            return;
        }
        let out = [x + dx + sx, y, z + dz + sz];
        if !ground.supported(out)
            || !ground.clear(at, out)
            || self.index.get(&out).is_some_and(|&i| self.nodes[i as usize].live)
        {
            return;
        }
        // Preserve the tip's phase and age. Choose the new bearing after
        // accounting for its sway, keeping some forward travel. The search
        // compares integer headings only, never four more terrain samples.
        let mut best = None;
        for change in [2, 3, 4, 5] {
            let bearing = (axis - sign * change).rem_euclid(i32::from(BEARINGS)) as u8;
            let candidate = Tip { bearing, error: 0, ..*tip };
            let [u, v] = candidate.course(self.root(), at, g, broad);
            let ahead = u * dx + v * dz;
            let away = u * sx + v * sz;
            if ahead < 16 || away < 32 {
                continue;
            }
            let rank = ((ahead - 64).pow(2) + (away - 48).pow(2), change, bearing);
            best = Some(best.map_or(rank, |old| rank.min(old)));
        }
        if let Some((_, _, bearing)) = best {
            tip.bearing = bearing;
            tip.error = 0;
        }
    }

    fn sense(&self, ground: Surface<'_>, tip: Tip, slots: &Vacancies) -> Option<(Cell, i16)> {
        let at = self.nodes[tip.id as usize].at;
        let heading = tip.course(
            self.root(), at, self.field.as_ref().unwrap().tuning,
            self.cfg.growth_budget >= 2 * LEADERS as u32,
        );
        let mut best = None;
        for [dx, dz] in NEIGHBOURS {
            let forward = dx * heading[0] + dz * heading[1];
            if forward < -32 {
                continue;
            }
            let residual = i32::from(tip.error) + dx * heading[1] - dz * heading[0];
            // Occupancy and elevation can only lower this score. A strict
            // bound keeps the same spatial tie break without probing every
            // height in a direction which cannot win.
            let ceiling = forward - 3 * residual.abs();
            if best.is_some_and(|(Reverse(score), _, _)| score > ceiling) {
                continue;
            }
            for dy in [0, -1, 1] {
                let p = [at[0] + dx, at[1] + dy, at[2] + dz];
                if !ground.supported(p) || !ground.clear(at, p) {
                    continue;
                }
                if let Some(&id) = self.index.get(&p) {
                    if !slots.contains(id) {
                        continue;
                    }
                }
                let [x, y, z] = p.map(|a| a as u32);
                if ground.world.has_pending_edit_at(x, y, z)
                    || ground.world.has_pending_edit_at(x, y - 1, z)
                {
                    continue;
                }
                // Prefer unoccupied terrain over continuous side-by-side
                // growth, but permit fusion across a real one-cell gap.
                let ahead = [p[0] + dx, p[1], p[2] + dz];
                let busy = self
                    .index
                    .get(&ahead)
                    .is_some_and(|&id| self.nodes[id as usize].live);
                // Let the old edge of a side fan grow into contact with
                // another strand. Actual reciprocal links are still made
                // only in append() after checking the ground on both sides.
                let closing = tip.depth > 0
                    && tip.age * 3 >= tip.span * 2
                    && self
                        .field
                        .as_ref()
                        .unwrap()
                        .returning(self.cfg.growth_budget);
                let favour = ceiling - 16 * dy.abs() - i32::from(busy && !closing) * 128;
                let rank = (Reverse(favour), key(p), residual.clamp(-64, 64) as i16);
                if best.is_none_or(|old| rank < old) {
                    best = Some(rank);
                }
                break;
            }
        }
        best.map(|(_, k, error)| (key(k), error))
    }

    pub(super) fn explore(&mut self, ground: Surface<'_>, slots: &mut Vacancies, budget: u32) {
        if budget == 0 {
            return;
        }
        let f = self.field.as_ref().unwrap();
        let limit = f.fan_limit(self.cfg.growth_budget);
        let dividing = f.leaders.iter().any(|t| {
            t.bearing.is_multiple_of(6)
                && t.fork
                    <= 2 * f.tuning.fork_interval
                        + t.phase % (1 + f.tuning.frond.min(f.reach as u16 / 12))
        });
        if f.leaders.is_empty()
            || (!dividing
                && f.leaders.len() < LEADERS
                && self.turn.is_multiple_of(u32::from(f.tuning.fork_interval))
                && self.turn != 0)
        {
            self.restart(ground.world);
        }
        let f = self.field.as_ref().unwrap();
        let mature = self.nodes.len() == self.cfg.max_nodes as usize
            && (f.leaders.len() < LEADERS / 2
                || self
                    .nodes
                    .iter()
                    .filter(|n| n.live && !n.scout)
                    .take(self.nodes.len() / 3)
                    .count()
                    >= self.nodes.len() / 3);
        // When a traffic-bearing field reaches its physical limit the
        // leading wave may still be far from its first return. Branch
        // along its shoulders now instead of waiting for the map edge.
        let broad = self.cfg.growth_budget >= 2 * LEADERS as u32;
        let spread = self.nodes.len() == self.cfg.max_nodes as usize
            && (f.returning(self.cfg.growth_budget)
                || (broad && !self.packets.is_empty() && self.turn >= u32::from(f.tuning.idle_ticks)));
        let limit = if spread {
            (limit + limit / usize::from(f.tuning.side_stride)).min(LATERALS)
        } else {
            limit
        };
        // As soon as a full set of side shoots can share the work,
        // let both generations extend before the first wave hits a wall.
        // A sparse queue still falls back to leaders at the normal cap.
        let wide = broad && ground.focus.is_none() && f.laterals.len() >= LEADERS;
        let busy = wide && f.laterals.len() >= LATERALS / 2;
        // A larger scene budget should buy ramification, not a faster
        // straight advance. Avoid lending unused bud slots to leaders.
        let stride = u32::from(f.tuning.side_stride);
        let weaving = mature || f.graft.is_some();
        let focus = ground.focus.filter(|_| self.focus_due());
        self.bud(limit, mature || spread, focus);
        let leading = if broad {
            self.cfg.growth_budget.div_ceil(stride)
        } else {
            self.cfg.growth_budget
        };
        let cadence = if mature || spread {
            2 * stride
        } else if busy {
            stride + stride.div_ceil(2)
        } else {
            stride
        };
        let mut leads = 0;
        let fused = if weaving {
            self.fuse_bend(ground, slots, budget)
        } else {
            0
        };
        let mut inserted = fused != 0;
        // Keep resting tips in their real queues. They still count
        // towards fan capacity, can be retired by sprout, and resume
        // next tick without a special phase or a new saved flag.
        let mut resting = Vec::new();
        for _ in fused..budget {
            if self.nodes.len() >= self.cfg.max_nodes as usize && !slots.available() {
                break;
            }
            let f = self.field.as_mut().unwrap();
            let side = if mature || spread || broad {
                !f.steps.is_multiple_of(cadence)
            } else {
                f.steps.is_multiple_of(stride)
            };
            f.steps = f.steps.wrapping_add(1);
            // A newly split child shares its parent's physical prefix.
            // Skip exhausted tips before spending a terrain probe. Keep
            // the ordinary leading quota and share work among ready tips.
            let take = |q: &mut VecDeque<Tip>| {
                let i = q.iter().position(|t| {
                    slots.prefix_mm(t.id) + 100 <= FRONT_MM && !resting.contains(t)
                })?;
                q.remove(i)
            };
            let tip = if side || leads >= leading {
                take(&mut f.laterals).or_else(|| {
                    if leads < leading { take(&mut f.leaders) } else { None }
                })
            } else {
                take(&mut f.leaders).or_else(|| take(&mut f.laterals))
            };
            let Some(mut tip) = tip else { break };
            let Some((p, error)) = self.sense(ground, tip, slots) else {
                leads += u32::from(tip.depth == 0);
                continue;
            };
            let at = self.nodes[tip.id as usize].at;
            let depth = slots.prefix_mm(tip.id) + edge_mm(at, p);
            if depth > FRONT_MM {
                // The best direction is diagonal or climbing. Do not
                // force an axial detour to spend the last millimetres.
                resting.push(tip);
                let f = self.field.as_mut().unwrap();
                if tip.depth == 0 {
                    f.leaders.push_back(tip);
                } else {
                    f.laterals.push_back(tip);
                }
                continue;
            }
            leads += u32::from(tip.depth == 0);
            let previous = self.index.get(&p).copied();
            let id = if previous.is_none() && self.nodes.len() < self.cfg.max_nodes as usize {
                self.nodes.len() as Id
            } else if let Some(id) = slots.take(previous) {
                id
            } else {
                continue;
            };
            self.append(ground, p, id);
            slots.deposited.insert(id, depth);
            inserted = true;
            tip.id = id;
            tip.error = error;
            tip.age += 1;
            if tip.age >= tip.span {
                continue;
            }
            self.leave_wall(ground, &mut tip);
            let f = self.field.as_mut().unwrap();
            f.sprout(&mut tip, limit, spread || wide);
            if wide {
                f.fan_side(tip, &self.nodes, ground);
            }
            if tip.depth == 0 {
                f.leaders.push_back(tip);
            } else if f.laterals.len() < LATERALS {
                f.laterals.push_back(tip);
            }
        }
        if inserted {
            self.finish_routes(slots);
        }
    }
}

#[cfg(test)]
#[path = "range_mycelium_front_tests.rs"]
mod front_tests;

#[cfg(test)]
#[path = "range_mycelium_guidance_tests.rs"]
mod guidance_tests;
