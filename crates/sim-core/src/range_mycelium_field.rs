//! Local growth on real surfaces. A leading tip does not know the positions
//! of any deposits. Its lateral tips can fuse with the rest of the graph,
//! discover minerals, carry a packet or anchor an assault just like any tip.
use super::super::water::Water;
use super::*;
use fx::rng::Rng;
use modding::range_colony::Growth;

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
pub(super) const LATERALS: usize = LEADERS * 4;
pub(super) const BEARINGS: u8 = COMPASS.len() as u8;

#[derive(Clone, Copy)]
pub(super) struct Surface<'a> {
    pub world: &'a World,
    water: Option<&'a Water>,
    bounds: Option<Sensor>,
}

impl<'a> Surface<'a> {
    pub(super) fn new(world: &'a World, water: Option<&'a Water>, net: &Network) -> Self {
        Self {
            world,
            water: water.filter(|w| w.has_free_water()),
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Field {
    pub reach: u32,
    pub tuning: Growth,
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
        let [x, y, z] = root.map(|v| v as u64);
        let mut rng = Rng::new(x | y << 16 | z << 32, u64::from(reach));
        let tuning = Growth::stock();
        let mut leaders = VecDeque::new();
        for bearing in [0, 12, 6, 18] {
            leaders.push_back(Tip {
                id: 0,
                bearing,
                age: 0,
                span: reach as u16 * 2,
                fork: 1 + rng.below(u32::from(tuning.fork_interval)) as u16,
                depth: 0,
            });
        }
        Self {
            reach,
            tuning,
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

    fn sprout(&mut self, tip: &mut Tip) {
        if tip.age != tip.fork || tip.depth == 2 {
            return;
        }
        let g = self.tuning;
        let spacing = g.fork_interval + self.rng.below(u32::from(g.fork_interval)) as u16;
        // Each primary divides near the centre. Successive crowns are
        // launched between the preceding bearings once an area is exhausted.
        if tip.depth == 0 && tip.bearing.is_multiple_of(6) && tip.fork <= g.fork_interval {
            for offset in [2, BEARINGS - 2] {
                if self.leaders.len() + 1 >= LEADERS {
                    break;
                }
                self.leaders.push_back(Tip {
                    bearing: (tip.bearing + offset) % BEARINGS,
                    fork: tip.age + spacing,
                    ..*tip
                });
            }
        } else if self.laterals.len() < LATERALS {
            let turn = 3 + self.rng.below(3) as u8;
            let offset = if self.rng.below(2) == 0 {
                turn
            } else {
                BEARINGS - turn
            };
            let span = if tip.depth == 0 {
                g.frond / 2 + self.rng.below(u32::from(g.frond)) as u16
            } else {
                g.frond / 3
            };
            self.laterals.push_back(Tip {
                id: tip.id,
                bearing: (tip.bearing + offset) % BEARINGS,
                age: 0,
                span,
                fork: span / 2,
                depth: tip.depth + 1,
            });
        }
        tip.fork = tip.age + spacing;
    }
}

impl Network {
    pub fn foraging(root: Cell, cfg: Config, reach: u32) -> Option<Self> {
        if !(4..=1024).contains(&reach) {
            return None;
        }
        let mut net = Self::new(root, cfg)?;
        net.field = Some(Field::new(root, reach));
        net.restore_tips();
        Some(net)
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
            .chain(self.routes.iter().map(|r| r.tip))
        {
            let n = &self.nodes[id as usize];
            if !n.connected {
                continue;
            }
            let dx = root[0].abs_diff(n.at[0]);
            let dz = root[2].abs_diff(n.at[2]);
            let extension = dx.max(dz) + dx.min(dz) * 3 / 8;
            let radius = (u32::from(f.tuning.smell) + extension / 3)
                .min(u32::from(f.tuning.range_limit))
                .min(f.reach);
            sensors.push(Sensor { at: n.at, radius });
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

    /// Trim from the ends inwards. Mark complete supply lines once, including
    /// tips, real pending/cargo claims, live anchors and current receivers.
    /// Leaf removals cannot invalidate a shortest path that survives them.
    pub(super) fn retire(&mut self, goals: &[Cell], anchors: &[Id]) {
        let len = self.nodes.len();
        let free = self.cfg.max_nodes as usize - self.nodes.iter().filter(|n| n.live).count();
        let pressure =
            free < (self.cfg.growth_budget as usize).min((self.cfg.max_nodes as usize / 8).max(1));
        let Some(f) = &mut self.field else { return };
        if pressure {
            // Relinquish the oldest unproductive directions when the living
            // graph has reached the pool limit. A later sweep can revisit them.
            f.laterals.clear();
            if let Some((i, _)) = f
                .leaders
                .iter()
                .enumerate()
                .max_by_key(|(_, t)| (t.age, key(self.nodes[t.id as usize].at)))
            {
                f.leaders.remove(i);
            }
        }
        let f = self.field.as_ref().unwrap();
        let timeout = f.tuning.idle_ticks;
        let mut keep = vec![false; len];
        let mut children = vec![0u8; len];
        keep[0] = true;
        for n in &self.nodes {
            if let Some(id) = n.parent {
                children[id as usize] += 1;
            }
        }
        for id in f
            .tips()
            .map(|t| t.id)
            .chain(self.routes.iter().map(|r| r.tip))
            .chain(self.pending.map(|p| p.id))
            .chain(self.packets.iter().map(|p| p.id))
            .chain(anchors.iter().copied())
            .chain(goals.iter().filter_map(|&p| self.collector(p)))
        {
            let mut i = id as usize;
            while i < len && !keep[i] {
                keep[i] = true;
                let Some(parent) = self.nodes[i].parent else {
                    break;
                };
                i = parent as usize;
            }
        }
        let mut leaves = VecDeque::new();
        for (i, n) in self.nodes.iter_mut().enumerate().skip(1) {
            if !n.live {
                continue;
            }
            if keep[i] {
                n.idle = 0;
                continue;
            }
            n.idle = n.idle.saturating_add(1);
            if children[i] == 0 {
                leaves.push_back(i);
            }
        }
        let mut left = self.cfg.growth_budget as usize;
        while let Some(i) = leaves.pop_front() {
            if left == 0 {
                break;
            }
            let n = &self.nodes[i];
            if keep[i] || (n.idle < timeout && !pressure) || (!n.scout && n.strength > 1) {
                continue;
            }
            if let Some(parent) = n.parent {
                let p = parent as usize;
                children[p] -= 1;
                if children[p] == 0 {
                    leaves.push_back(p);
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

    fn restart(&mut self) {
        let root = self.root();
        let f = self.field.as_mut().unwrap();
        let bearing = ((f.sweep.wrapping_mul(7).wrapping_add(1)) % u32::from(BEARINGS)) as u8;
        f.sweep = f.sweep.wrapping_add(1);
        let [dx, dz] = COMPASS[bearing as usize];
        let r = f.reach as i32;
        let goal = [root[0] + dx * r / 64, root[1], root[2] + dz * r / 64];
        let start = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.connected && distance(root, n.at) < f.reach * 7)
            .min_by_key(|(_, n)| (distance(n.at, goal), key(n.at)))
            .map_or(0, |(i, _)| i as Id);
        f.leaders.push_back(Tip {
            id: start,
            bearing,
            age: 0,
            span: (f.reach * 2) as u16,
            fork: f.tuning.fork_interval + 1,
            depth: 0,
        });
    }

    // A sector gives a persistent forward direction. A slow lateral drift,
    // in integer world coordinates, bends the strand over many steps. A local
    // comparison of legal cells lets either shoulder get around an obstacle.
    fn sense(&self, ground: Surface<'_>, tip: Tip, slots: &Vacancies) -> Option<Cell> {
        let at = self.nodes[tip.id as usize].at;
        let root = self.root();
        let [u, v] = COMPASS[tip.bearing as usize];
        let offset = (at[2] - root[2]) * u - (at[0] - root[0]) * v;
        let f = self.field.as_ref().unwrap();
        let wave = i32::from(f.tuning.fork_interval);
        let phase = (i32::from(tip.age) + i32::from(tip.bearing) * wave / 3 + root[0] + root[2])
            % (wave * 4);
        let swing = ((phase - wave * 2).abs() - wave) * 44 / wave;
        let correction = if tip.depth == 0 {
            (offset / 16).clamp(-40, 40)
        } else {
            0
        };
        let side = swing - correction;
        let heading = [u - v * side / 64, v + u * side / 64];
        let mut best = None;
        for [dx, dz] in NEIGHBOURS {
            let forward = dx * heading[0] + dz * heading[1];
            if forward < -32 {
                continue;
            }
            let horizontal = if dx == 0 || dz == 0 { 10 } else { 14 };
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
                let favour = forward * 100 / horizontal - 40 * dy.abs() - i32::from(busy) * 250;
                let rank = (Reverse(favour), key(p));
                if best.is_none_or(|old| rank < old) {
                    best = Some(rank);
                }
                break;
            }
        }
        best.map(|(_, k)| key(k))
    }

    pub(super) fn explore(&mut self, ground: Surface<'_>, slots: &mut Vacancies, budget: u32) {
        if budget == 0 {
            return;
        }
        let f = self.field.as_ref().unwrap();
        if f.leaders.is_empty()
            || (f.leaders.len() < LEADERS
                && self.turn.is_multiple_of(u32::from(f.tuning.fork_interval))
                && self.turn != 0)
        {
            self.restart();
        }
        let mut inserted = false;
        for _ in 0..budget {
            if self.nodes.len() >= self.cfg.max_nodes as usize && !slots.available() {
                break;
            }
            let f = self.field.as_mut().unwrap();
            let side = f.steps.is_multiple_of(u32::from(f.tuning.side_stride));
            f.steps = f.steps.wrapping_add(1);
            let tip = if side && !f.laterals.is_empty() || f.leaders.is_empty() {
                f.laterals.pop_front()
            } else {
                f.leaders.pop_front()
            };
            let Some(mut tip) = tip else {
                break;
            };
            let Some(p) = self.sense(ground, tip, slots) else {
                continue;
            };
            let previous = self.index.get(&p).copied();
            let id = if previous.is_none() && self.nodes.len() < self.cfg.max_nodes as usize {
                self.nodes.len() as Id
            } else if let Some(id) = slots.take(previous) {
                id
            } else {
                continue;
            };
            self.append(ground, p, id);
            inserted = true;
            tip.id = id;
            tip.age += 1;
            if tip.age >= tip.span {
                continue;
            }
            let f = self.field.as_mut().unwrap();
            f.sprout(&mut tip);
            if tip.depth == 0 {
                f.leaders.push_back(tip);
            } else if f.laterals.len() < LATERALS {
                f.laterals.push_back(tip);
            }
        }
        if inserted {
            if slots.relocate && !slots.available() {
                self.routes.clear();
            } else if slots.changed || self.nodes.len() == self.cfg.max_nodes as usize {
                let mut routes = std::mem::take(&mut self.routes);
                for route in &mut routes {
                    route.readmit(self);
                }
                self.routes = routes;
            }
        }
    }
}
