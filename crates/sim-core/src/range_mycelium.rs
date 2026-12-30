//! Damageable resource conduits on the range. World coordinates refer to the
//! first air cell *above* a support. Only the host owns the dig queue and
//! ledger. A packet records matter already debited to the transit container.
//! Its location never creates a second store of spendable matter.
use fx::blob::{Blob, Scan};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use voxel::World;

#[path = "range_mycelium_route.rs"]
mod route;
use route::Route;
#[path = "range_mycelium_field.rs"]
mod field;
use field::{Field, Surface};
#[path = "range_mycelium_sites.rs"]
mod sites;
use sites::Sites;
#[path = "range_mycelium_codec.rs"]
mod codec;
#[cfg(test)]
#[path = "range_mycelium_field_tests.rs"]
mod field_tests;
#[cfg(test)]
#[path = "range_mycelium_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "range_mycelium_spread_tests.rs"]
mod spread_tests;

pub type Cell = [i32; 3];
type Id = u32;

// Structural bounds also apply to untrusted save data. Rates come from the host.
const MAX_TARGETS: usize = 256;
const FRONTS: usize = 3;
const MAX_NODES: u32 = modding::range_colony::MAX_NODES;
const NEIGHBOURS: [[i32; 2]; 8] = [
    [1, 0],
    [-1, 0],
    [0, 1],
    [0, -1],
    [1, 1],
    [-1, 1],
    [1, -1],
    [-1, -1],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub max_nodes: u32,
    pub search_budget: u32,
    pub growth_budget: u32,
    pub packet_limit: u32,
    pub hops_per_tick: u32,
    pub reinforcement: u16,
    pub decay: u16,
}

impl Config {
    fn valid(self) -> bool {
        (1..=MAX_NODES).contains(&self.max_nodes)
            && (1..=4096).contains(&self.search_budget)
            && (1..=512).contains(&self.growth_budget)
            && (1..=1024).contains(&self.packet_limit)
            && (1..=128).contains(&self.hops_per_tick)
            && self.reinforcement > 0
            && self.decay > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub at: Cell,
    pub parent: Option<Id>,
    pub strength: u16,
    /// A physical exploratory strand, never yet used for transport.
    pub scout: bool,
    idle: u16,
    pub live: bool,
    pub connected: bool,
    pub front: bool,
    pub source: bool,
    /// Positive flow from this node to its parent on the last tick.
    pub flow: bool,
    links: Vec<Id>,
}

impl Node {
    fn new(at: Cell) -> Self {
        Self {
            at,
            parent: None,
            strength: 1,
            scout: false,
            idle: 0,
            live: true,
            connected: true,
            front: false,
            source: false,
            flow: false,
            links: Vec::new(),
        }
    }

    /// Includes redundant local links, each exposed at both endpoints.
    pub fn neighbours(&self) -> &[Id] {
        &self.links
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pickup {
    source: Cell,
    id: Id,
    material: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Packet {
    id: Id,
    material: u16,
    amount: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    cfg: Config,
    field: Option<Field>,
    nodes: Vec<Node>,
    index: BTreeMap<Cell, Id>,
    routes: Vec<Route>,
    blocked: BTreeSet<Cell>,
    waiting: BTreeSet<Cell>,
    offer: Option<Pickup>,
    pending: Option<Pickup>,
    packets: VecDeque<Packet>,
    turn: u32,
    last_source: Option<Cell>,
}

// Maximum newly deposited length of a single living front per tick.
// Round each true 3D step up to mm, independent of pathfinding cost.
const FRONT_MM: u32 = 16_000 / modding::clock::HZ;

fn edge_mm(a: Cell, b: Cell) -> u32 {
    match (a[0] != b[0]) as u8 + (a[1] != b[1]) as u8 + (a[2] != b[2]) as u8 {
        1 => 100,
        2 => 142,
        _ => 174,
    }
}

// Derived for one growth pass only. A dead ID may regrow on its original
// support if ordinary routes fail. Only a saturated network can move it
// elsewhere. A live but isolated node is never a vacancy.
#[derive(Default)]
struct Vacancies {
    bits: Vec<u64>,
    first: usize,
    changed: bool,
    relocate: bool,
    // Physical prefix from the previous live tissue, by newly occupied
    // slot. A fork, fresh route or newly assigned bud inherits that depth.
    // This small map lives for one pass, never for the whole network.
    deposited: BTreeMap<Id, u32>,
}

impl Vacancies {
    fn prefix_mm(&self, id: Id) -> u32 {
        self.deposited.get(&id).copied().unwrap_or(0)
    }

    fn for_pass(net: &Network) -> Self {
        let mut slots = Self {
            relocate: net.nodes.len() == net.cfg.max_nodes as usize,
            ..Self::default()
        };
        for (i, n) in net.nodes.iter().enumerate().skip(1) {
            if !n.live {
                if slots.bits.is_empty() {
                    slots.bits = vec![0; net.nodes.len().div_ceil(64)];
                }
                slots.bits[i / 64] |= 1u64 << (i % 64);
            }
        }
        if slots.bits.is_empty() {
            return slots;
        }
        slots.clear(0); // Skip leading occupied words, including the permanent root.
                        // A carrier can have died during refresh, before the host debits the
                        // loss. Keep its old address until the last packet or claim is gone.
        for id in net
            .packets
            .iter()
            .map(|p| p.id)
            .chain(net.pending.map(|p| p.id))
        {
            slots.clear(id);
        }
        slots
    }

    fn contains(&self, id: Id) -> bool {
        self.bits
            .get(id as usize / 64)
            .is_some_and(|&word| word & (1u64 << (id % 64)) != 0)
    }

    fn clear(&mut self, id: Id) {
        self.bits[id as usize / 64] &= !(1u64 << (id % 64));
        while self.bits.get(self.first) == Some(&0) {
            self.first += 1;
        }
    }

    fn free_count(&self) -> u32 {
        self.bits.iter().map(|word| word.count_ones()).sum()
    }

    fn available(&self) -> bool {
        self.relocate && self.first < self.bits.len()
    }

    fn take(&mut self, previous: Option<Id>) -> Option<Id> {
        // Reoccupying a supported cell must also consume its old ID.
        let id = match previous {
            Some(id) if self.contains(id) => id,
            Some(_) => return None,
            None if !self.relocate => return None,
            None => {
                let word = *self.bits.get(self.first)?;
                (self.first * 64) as Id + word.trailing_zeros()
            }
        };
        self.clear(id);
        self.changed = true;
        Some(id)
    }
}

// Canonical spatial order for equal costs. X is the fastest axis.
fn key([x, y, z]: Cell) -> Cell {
    [z, y, x]
}

fn valid(p: Cell) -> bool {
    p.iter().all(|&a| (0..=i32::from(u16::MAX)).contains(&a)) && p[1] > 0
}

fn solid(w: &World, [x, y, z]: Cell) -> bool {
    w.solid(x as u32, y as u32, z as u32)
}

fn supported(w: &World, p @ [x, y, z]: Cell) -> bool {
    valid(p) && w.inside(x as u32, y as u32, z as u32) && !solid(w, p) && solid(w, [x, y - 1, z])
}

fn adjacent(a: Cell, b: Cell) -> bool {
    a[0].abs_diff(b[0]).max(a[2].abs_diff(b[2])) == 1 && a[1].abs_diff(b[1]) <= 1
}

fn contact(a: Cell, b: Cell) -> bool {
    a[0].abs_diff(b[0]) + a[2].abs_diff(b[2]) == 1 && a[1].abs_diff(b[1] + 1) <= 1
}

// Both ends are already supported. No stepping through a ceiling or
// skipping diagonally across even a single unsupported side cell.
fn clear(w: &World, a: Cell, b: Cell) -> bool {
    let y = a[1].max(b[1]);
    if a[1] != b[1] && (solid(w, [a[0], y, a[2]]) || solid(w, [b[0], y, b[2]])) {
        return false;
    }
    if a[0] == b[0] || a[2] == b[2] {
        return true;
    }
    [[a[0], y, b[2]], [b[0], y, a[2]]]
        .into_iter()
        .all(|p| supported(w, p) || (!solid(w, p) && supported(w, [p[0], y - 1, p[2]])))
}

fn distance(a: Cell, b: Cell) -> u32 {
    let (dx, dz) = (a[0].abs_diff(b[0]), a[2].abs_diff(b[2]));
    10 * dx.max(dz) + 4 * dx.min(dz) + 4 * a[1].abs_diff(b[1])
}

impl Network {
    /// Low-level network with an already surveyed list of receivers.
    /// Use foraging() to start with no knowledge of a map.
    pub fn new(root: Cell, config: Config) -> Option<Self> {
        if !valid(root) || !config.valid() {
            return None;
        }
        Some(Self {
            cfg: config,
            field: None,
            nodes: vec![Node::new(root)],
            index: BTreeMap::from([(root, 0)]),
            routes: Vec::new(),
            blocked: BTreeSet::new(),
            waiting: BTreeSet::new(),
            offer: None,
            pending: None,
            packets: VecDeque::new(),
            turn: 0,
            last_source: None,
        })
    }

    pub fn root(&self) -> Cell {
        self.nodes[0].at
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn config(&self) -> Config {
        self.cfg
    }

    pub fn pending(&self) -> Option<Cell> {
        self.pending.map(|p| p.source)
    }

    pub fn pending_material(&self) -> Option<u16> {
        self.pending.map(|p| p.material)
    }

    /// Permanently destroyed carriers (or a destroyed root) cannot recover.
    /// The caller moves this packet from transit to a real spill or sink once.
    /// Live disconnected branches keep their packets and can be reconnected.
    pub fn take_stranded(&mut self) -> Option<(Cell, u16, u64)> {
        let i = self
            .packets
            .iter()
            .position(|p| !self.nodes[0].live || !self.nodes[p.id as usize].live)?;
        let packet = self.packets.remove(i)?;
        Some((
            self.nodes[packet.id as usize].at,
            packet.material,
            packet.amount,
        ))
    }

    /// A single reservation at a time. On failed admission the caller must
    /// immediately cancel with resolve(source, 0, 0). Never mint on enqueue.
    pub fn request(&mut self) -> Option<Cell> {
        if self.pending.is_some() || self.packets.len() >= self.cfg.packet_limit as usize {
            return None;
        }
        let candidate = self.offer.take()?;
        if !self.nodes[candidate.id as usize].connected {
            return None;
        }
        self.pending = Some(candidate);
        self.last_source = Some(candidate.source);
        Some(candidate.source)
    }

    /// A late successful removal on a severed strand is still real matter.
    /// Keep its packet in place until a surviving connection reaches it.
    pub fn resolve(&mut self, source: Cell, material: u16, amount: u64) -> bool {
        let Some(p) = self.pending else { return false };
        if p.source != source || (amount != 0 && p.material != material) {
            return false;
        }
        self.pending = None;
        if amount > 0 {
            self.waiting.insert(source);
            self.packets.push_back(Packet {
                id: p.id,
                material,
                amount,
            });
        }
        true
    }

    /// Read immediately after a successful resolve. Cargo is published in queue order.
    pub(super) fn newest_packet(&self) -> Option<(usize, Id)> {
        let packet = self.packets.back()?;
        Some((self.packets.len() - 1, packet.id))
    }

    pub fn cargo(&self) -> impl Iterator<Item = (Cell, u16, u64)> + '_ {
        self.packets
            .iter()
            .map(|p| (self.nodes[p.id as usize].at, p.material, p.amount))
    }

    fn arrived(&self) -> Option<usize> {
        self.nodes[0].connected.then_some(())?;
        self.packets.iter().position(|p| p.id == 0)
    }

    /// Peek at the first *arrived* packet. A stalled upstream packet must
    /// not block independent deliveries. Ledger capacity can split a delivery.
    pub fn delivery(&self) -> Option<(u16, u64)> {
        let p = self.packets.get(self.arrived()?)?;
        Some((p.material, p.amount))
    }

    pub fn accept(&mut self, amount: u64) -> bool {
        let Some(i) = self.arrived() else {
            return false;
        };
        if amount == 0 || amount > self.packets[i].amount {
            return false;
        }
        self.packets[i].amount -= amount;
        if self.packets[i].amount == 0 {
            self.packets.remove(i);
        }
        true
    }

    fn transfer(&mut self) {
        for packet in &mut self.packets {
            for _ in 0..self.cfg.hops_per_tick {
                let here = &mut self.nodes[packet.id as usize];
                let Some(parent) = here.parent else { break };
                here.flow = true;
                here.scout = false;
                here.idle = 0;
                here.strength = here.strength.saturating_add(self.cfg.reinforcement);
                packet.id = parent;
            }
        }
    }

    fn sever(&mut self, id: Id) {
        let dead = &mut self.nodes[id as usize];
        dead.live = false;
        dead.connected = false;
        dead.parent = None;
        dead.front = false;
        dead.source = false;
        dead.flow = false;
        for other in std::mem::take(&mut dead.links) {
            self.nodes[other as usize].links.retain(|&k| k != id);
        }
    }

    pub fn cut(&mut self, at: Cell) -> bool {
        let Some(&id) = self.index.get(&at) else {
            return false;
        };
        if !self.nodes[id as usize].live {
            return false;
        }
        self.sever(id);
        self.offer = None;
        self.routes.clear();
        self.blocked.clear();
        self.reconnect();
        self.restore_tips();
        true
    }

    // Recompute on topology changes only. Prefer a well-fed parent when
    // two physical routes have the same cost. The gradient always descends.
    fn reconnect(&mut self) -> Vec<u32> {
        for n in &mut self.nodes {
            n.parent = None;
            n.connected = false;
            n.flow = false;
            n.front = false;
            n.source = false;
        }
        let mut costs = vec![u32::MAX; self.nodes.len()];
        if !self.nodes[0].live {
            if let Some(field) = self.field.as_mut() {
                field.costs.clone_from(&costs);
            }
            return costs;
        }
        let mut queue = BTreeSet::from([(0_u32, key(self.root()), 0_u32)]);
        costs[0] = 0;
        while let Some((cost, _, id)) = queue.pop_first() {
            let i = id as usize;
            self.nodes[i].connected = true;
            let from = self.nodes[i].at;
            for slot in 0..self.nodes[i].links.len() {
                let j = self.nodes[i].links[slot] as usize;
                let next = self.nodes[j].at;
                let candidate = cost + distance(from, next);
                let rank = |p: Id| {
                    let n = &self.nodes[p as usize];
                    (Reverse(n.strength), key(n.at))
                };
                if candidate < costs[j] {
                    queue.remove(&(costs[j], key(next), j as Id));
                    costs[j] = candidate;
                    self.nodes[j].parent = Some(id);
                    queue.insert((candidate, key(next), j as Id));
                } else if candidate == costs[j]
                    && self.nodes[j].parent.is_some_and(|p| rank(id) < rank(p))
                {
                    self.nodes[j].parent = Some(id);
                }
            }
        }
        if let Some(field) = self.field.as_mut() {
            field.costs.clone_from(&costs);
        }
        costs
    }

    fn refresh(&mut self, ground: Surface<'_>) {
        let mut changed = false;
        for i in 0..self.nodes.len() {
            if !self.nodes[i].live {
                continue;
            }
            let at = self.nodes[i].at;
            if !ground.supported(at) {
                self.sever(i as Id);
                changed = true;
                continue;
            }
            let mut k = 0;
            while k < self.nodes[i].links.len() {
                let j = self.nodes[i].links[k] as usize;
                if i < j && !ground.clear(at, self.nodes[j].at) {
                    self.nodes[i].links.remove(k);
                    self.nodes[j].links.retain(|&id| id != i as Id);
                    changed = true;
                } else {
                    k += 1;
                }
            }
            let n = &mut self.nodes[i];
            n.strength = n.strength.saturating_sub(self.cfg.decay).max(1);
            n.flow = false;
            n.front = false;
            n.source = false;
        }
        if changed {
            self.routes.clear();
            // A remote dig usually removes one support every tick.
            // Keep a forager's bounded retry window across those edits;
            // disconnected carriers still have their own priority.
            if self.field.is_none() {
                self.blocked.clear();
            }
            self.reconnect();
            self.restore_tips();
        }
    }

    fn append(&mut self, ground: Surface<'_>, at: Cell, id: Id) {
        let reuse = (id as usize) < self.nodes.len();
        if reuse {
            let old = &self.nodes[id as usize];
            debug_assert!(id != 0 && !old.live && old.links.is_empty());
            self.index.remove(&old.at);
        }
        let mut node = Node::new(at);
        if self.field.is_some() {
            node.scout = true;
        } else {
            node.strength = self.cfg.reinforcement;
        }
        for [dx, dz] in NEIGHBOURS {
            for dy in -1..=1 {
                let p = [at[0] + dx, at[1] + dy, at[2] + dz];
                if let Some(&other) = self.index.get(&p) {
                    let n = &mut self.nodes[other as usize];
                    if n.live && ground.clear(at, p) {
                        n.links.push(id);
                        if reuse {
                            // The codec requires ascending, reciprocal links.
                            n.links.sort_unstable();
                        }
                        node.links.push(other);
                    }
                }
            }
        }
        node.links.sort_unstable();
        if reuse {
            self.nodes[id as usize] = node;
        } else {
            self.nodes.push(node);
        }
        self.index.insert(at, id);
        self.link_new(id);
    }

    fn collector(&self, target: Cell) -> Option<Id> {
        let [x, y, z] = target;
        NEIGHBOURS[..4]
            .iter()
            .flat_map(|&[dx, dz]| (0..=2).map(move |dy| [x + dx, y + dy, z + dz]))
            .filter_map(|p| self.index.get(&p).copied())
            .filter(|&i| self.nodes[i as usize].connected)
            .min_by_key(|&i| {
                let n = &self.nodes[i as usize];
                (Reverse(n.strength), key(n.at))
            })
    }

    pub(super) fn seeking(&self, p: Cell) -> bool {
        self.routes.iter().any(|r| !r.rescue && r.goal == p)
    }

    // Digging below a branching point removes its support on the next
    // terrain refresh. Prefer another *known* contact in the same area
    // when a child has no local way back to the parent of that point.
    // This local test is conservative: a longer bypass may still exist.
    fn undermines_arm(&self, [x, y, z]: Cell) -> bool {
        if self.field.is_none() { return false; }
        let Some(&id) = self.index.get(&[x, y + 1, z]) else { return false };
        let holder = &self.nodes[id as usize];
        let Some(parent) = holder.parent else { return false };
        holder.links.iter().any(|&child| {
            let n = &self.nodes[child as usize];
            n.parent == Some(id) && !n.links.iter().any(|&around| {
                around != id && (around == parent || self.nodes[around as usize].links.contains(&parent))
            })
        })
    }

    fn contacts(&mut self, world: &World, targets: &[Cell], sites: &Sites) {
        let mut best = None;
        for &source in targets {
            let Some(id) = self.collector(source) else {
                continue;
            };
            self.nodes[id as usize].source = true;
            if self.pending.is_some() || self.waiting.len() >= MAX_TARGETS {
                continue;
            }
            let [x, y, z] = source.map(|a| a as u32);
            if world.has_pending_dig(x, y, z) {
                continue;
            }
            let (wrap, area, cycled, point) = sites.order(source, self.last_source);
            // Area rotation outranks the preference. The last reachable
            // ledge remains legal; ordinary cargo protection still applies.
            let rank = (wrap, area, self.undermines_arm(source), cycled, point);
            if best.is_none_or(|old| rank < old) {
                let material = world.material(x, y, z);
                if material != 0 {
                    best = Some(rank);
                    self.offer = Some(Pickup {
                        source,
                        id,
                        material,
                    });
                }
            }
        }
    }

    // A full list of known deposits can consist entirely of shafts
    // without a usable ledge. Only after ordinary contact selection and
    // freight movement have failed to yield an offer, let a small rotating
    // slice of *connected* tissue feel its immediate cardinal neighbours.
    pub(super) fn feel_edges(
        &mut self,
        world: &World,
        water: Option<&super::water::Water>,
        mut exposed: impl FnMut(Cell) -> bool,
    ) -> Option<Cell> {
        if self.field.is_none()
            || !self.nodes[0].connected
            || self.pending.is_some()
            || self.offer.is_some()
            || self.packets.len() >= self.cfg.packet_limit as usize
            || self.waiting.len() >= MAX_TARGETS
        {
            return None;
        }
        let ground = Surface::new(world, water, self);
        let probes = MAX_TARGETS.isqrt().min(self.cfg.search_budget as usize);
        let band = self.nodes.len().div_ceil(probes);
        let first = self.turn as usize % band;
        for i in (first..self.nodes.len()).step_by(band) {
            let node = &self.nodes[i];
            if !node.connected {
                continue;
            }
            let [x, y, z] = node.at;
            for &[dx, dz] in &NEIGHBOURS[..4] {
                for dy in [0, -1, 1] {
                    let at = [x + dx, y + dy, z + dz];
                    let source = [at[0], at[1] - 1, at[2]];
                    if at == self.root()
                        || !valid(source)
                        || self.waiting.contains(&source)
                        || !ground.supported(at)
                        || !ground.clear(node.at, at)
                        || !exposed(source)
                        || self
                            .index
                            .get(&at)
                            .is_some_and(|&id| self.packets.iter().any(|packet| packet.id == id))
                    {
                        continue;
                    }
                    let [a, b, c] = source.map(|v| v as u32);
                    if world.has_pending_edit_at(a, b, c) || world.has_pending_edit_at(a, b + 1, c)
                    {
                        continue;
                    }
                    self.offer = Some(Pickup {
                        source,
                        id: i as Id,
                        material: world.material(a, b, c),
                    });
                    self.nodes[i].source = true;
                    return Some(source);
                }
            }
        }
        None
    }

    /// One serial step. Supply a spatially distributed shortlist of at most
    /// 256 exposed solid cells. Material eligibility belongs to the host.
    pub fn grow(&mut self, world: &World, targets: &[Cell]) {
        if self.field.is_some() {
            let sensors = self.sensors();
            let visible: Vec<_> = targets
                .iter()
                .take(MAX_TARGETS)
                .copied()
                .filter(|&p| {
                    valid(p)
                        && (self.seeking(p)
                            || self.collector(p).is_some()
                            || sensors.iter().any(|s| s.contains(p)))
                })
                .collect();
            self.grow_known(world, None, &visible, &[]);
        } else {
            self.grow_known(world, None, targets, &[]);
        }
    }

    /// The host has already filtered these faces by physical discovery.
    pub(super) fn grow_known(
        &mut self,
        world: &World,
        water: Option<&super::water::Water>,
        targets: &[Cell],
        anchors: &[Id],
    ) {
        self.grow_guided(world, water, targets, anchors, None);
    }

    // A trapped packet with a known closed destination sleeps between
    // retries. Use the same predicate to fund a repair and to decide
    // whether an in-progress lateral connection must yield its slot.
    fn repair_due(&self) -> bool {
        self.packets.iter().any(|p| {
            let n = &self.nodes[p.id as usize];
            n.live
                && !n.connected
                && (self.field.is_none()
                    || self.turn.is_multiple_of(32)
                    || !self.blocked.contains(&n.at))
        })
    }

    pub(super) fn grow_guided(
        &mut self,
        world: &World,
        water: Option<&super::water::Water>,
        targets: &[Cell],
        anchors: &[Id],
        focus: Option<[i32; 2]>,
    ) {
        let mut ground = Surface::new(world, water, self);
        ground.focus = focus;
        self.offer = None;
        self.refresh(ground);
        self.waiting.retain(|&p| solid(world, p));
        if !self.nodes[0].live {
            return;
        }
        let mut goals: Vec<_> = targets
            .iter()
            .take(MAX_TARGETS)
            .copied()
            .filter(|&p| {
                valid(p)
                    && solid(world, p)
                    && !self.waiting.contains(&p)
                    && [p[0], p[1] + 1, p[2]] != self.root()
                    && !world.on_frame(p[0] as u32, p[1] as u32, p[2] as u32)
            })
            .collect();
        goals.sort_unstable_by_key(|&p| key(p));
        goals.dedup();
        if self.field.is_some() {
            self.retire(&goals, anchors);
        }
        let sites = Sites::new(self.root(), &goals);
        let old = self.nodes.len();
        let full = old == self.cfg.max_nodes as usize;
        let mut slots = Vacancies::for_pass(self);
        if !full || slots.available() {
            // A minimum search and extension share stays with exploration
            // even while an already discovered deposit keeps exposing faces.
            let mut search = self.cfg.search_budget;
            let mut growth = self.cfg.growth_budget;
            let rescue = self.repair_due();
            if self.field.is_some() && !rescue {
                let reserved = if growth == 1 {
                    u32::from(self.turn.is_multiple_of(2))
                } else {
                    growth.div_ceil(2)
                };
                // A single search probe cannot be split. Leave it for
                // exploration on the same turns as a lone growth step.
                search -= if search == 1 {
                    u32::from(self.turn.is_multiple_of(2))
                } else {
                    reserved.min(search / 2)
                };
                growth -= reserved;
            }
            let (used_search, used_growth) =
                self.advance(ground, &goals, &sites, &mut slots, search, growth);
            // Rescue gets first access to every step. A search waiting on
            // terrain need not freeze unrelated fans with unused capacity.
            // Reserve the final vacancies while a repair is in progress.
            if self.field.is_some()
                && (!rescue || !slots.relocate || slots.free_count() > self.cfg.growth_budget)
            {
                if rescue {
                    ground.focus = None;
                }
                self.explore(
                    ground,
                    &mut slots,
                    (self.cfg.growth_budget - used_growth)
                        .min(self.cfg.search_budget - used_search),
                );
            }
        } else {
            // Also retire stale fronts inherited from a full old save.
            self.routes.clear();
        }
        if self.field.is_none() && (self.nodes.len() != old || slots.changed) {
            self.reconnect();
        }
        self.restore_tips();
        for route in &self.routes {
            self.nodes[route.tip as usize].front = true;
        }
        self.contacts(world, &goals, &sites);
        self.transfer();
        // Movement can end on the very support picked for excavation.
        // Reconsider just this reservation, using the same known faces,
        // before handing the single offer to the host.
        if let Some(chosen) = self.offer {
            let [x, y, z] = chosen.source;
            if let Some(&holder) = self.index.get(&[x, y + 1, z]) {
                let n = &self.nodes[holder as usize];
                if n.live && self.packets.iter().any(|p| p.id == holder) {
                    // A moving packet clears the last face by itself. A
                    // stranded one may never leave: defer to the normal
                    // physical loss only when no safe face remains.
                    let fallback = (!n.connected).then_some(chosen);
                    let occupied: BTreeSet<_> = self
                        .packets
                        .iter()
                        .filter_map(|p| {
                            let carrier = &self.nodes[p.id as usize];
                            let [x, y, z] = carrier.at;
                            carrier.live.then_some([x, y - 1, z])
                        })
                        .collect();
                    goals.retain(|p| !occupied.contains(p));
                    self.offer = None;
                    self.contacts(world, &goals, &sites);
                    self.offer = self.offer.or(fallback);
                }
            }
        }
        self.turn = self.turn.wrapping_add(1);
    }
}

#[cfg(test)]
mod arm_tests {
    use super::*;
    use voxel::Generator;

    struct Ore;
    impl Generator for Ore {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            if y < 4 {
                17
            } else {
                0
            }
        }
    }

    fn line(w: &World) -> Network {
        let mut n = Network::foraging(
            [32, 4, 32],
            Config {
                max_nodes: 128,
                growth_budget: 4,
                search_budget: 32,
                packet_limit: 4,
                hops_per_tick: 1,
                reinforcement: 24,
                decay: 1,
            },
            48,
        )
        .unwrap();
        let ground = Surface::new(w, None, &n);
        for x in 33..=54 {
            n.append(ground, [x, 4, 32], n.nodes.len() as Id);
        }
        n
    }

    #[test]
    fn mycelium_lace_mining_prefers_another_ledge_in_the_same_area() {
        let world = World::new(96, 32, 96, 96, Box::new(Ore));
        let mut n = line(&world);
        let cut = [35, 3, 32];
        let safe = [35, 3, 33];
        let sites = Sites::new(n.root(), &[cut, safe]);
        assert!(n.undermines_arm(cut));
        assert!(!n.undermines_arm(safe));
        n.contacts(&world, &[cut, safe], &sites);
        assert_eq!(n.offer.unwrap().source, safe);
        n.offer = None;
        n.contacts(&world, &[cut], &sites);
        assert_eq!(n.offer.unwrap().source, cut);
        assert!(n.cut([35, 4, 32]));
        assert!(!n.nodes.last().unwrap().connected);
    }

    #[test]
    fn mycelium_lace_mining_keeps_the_distinct_area_turn_and_direct_bypass() {
        let world = World::new(96, 32, 96, 96, Box::new(Ore));
        let mut n = line(&world);
        let cut = [35, 3, 32];
        // A separate scheduling area must get its own turn.
        let mut n2 = Network::foraging(n.root(), n.cfg, 56).unwrap();
        let ground = Surface::new(&world, None, &n2);
        for x in 33..=68 {
            n2.append(ground, [x, 4, 32], n2.nodes.len() as Id);
        }
        let far = [68, 3, 33];
        let sites = Sites::new(n2.root(), &[cut, far]);
        assert_ne!(sites.area(cut), sites.area(far));
        n2.contacts(&world, &[cut, far], &sites);
        assert_eq!(n2.offer.unwrap().source, cut);
        // A real second path around the held cell removes the preference.
        let ground = Surface::new(&world, None, &n);
        assert!(n.undermines_arm(cut));
        n.append(ground, [35, 4, 33], n.nodes.len() as Id);
        assert!(!n.undermines_arm(cut));
        assert!(n.cut([35, 4, 32]));
        assert!(n.nodes[n.index[&[54, 4, 32]] as usize].connected);
    }
}
