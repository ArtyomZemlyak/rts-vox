//! Self-contained versioned stream. The host saves this alongside its world,
//! dig reservations and ledger. Never reconstruct the frontier from wall time.
use super::field::{Tip, BEARINGS, LATERALS, LEADERS};
use super::route::{Mark, MAX_VISITED};
use super::*;
use fx::rng::Rng;
use modding::range_colony::Growth;

const SURVEYED: u32 = u32::from_le_bytes(*b"MYC1");
const FORAGING: u32 = u32::from_le_bytes(*b"MYC2");
const LIVING: u32 = u32::from_le_bytes(*b"MYC3");
const GRAFTING: u32 = u32::from_le_bytes(*b"MYC4");

fn put(b: &mut Blob, p: Cell) {
    for a in p {
        b.u16(a as u16);
    }
}

fn cell(s: &mut Scan<'_>) -> Option<Cell> {
    let p = [i32::from(s.u16()), i32::from(s.u16()), i32::from(s.u16())];
    valid(p).then_some(p)
}

fn bit(s: &mut Scan<'_>) -> Option<bool> {
    match s.u8() {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn count(s: &mut Scan<'_>, limit: usize) -> Option<usize> {
    let n = s.u32() as usize;
    (n <= limit && n <= s.left()).then_some(n)
}

impl Network {
    pub fn save(&self, b: &mut Blob) {
        b.u32(if let Some(f) = &self.field {
            if f.graft.is_some() {
                GRAFTING
            } else if f.legacy {
                FORAGING
            } else {
                LIVING
            }
        } else {
            SURVEYED
        });
        let c = self.cfg;
        for a in [
            c.max_nodes,
            c.search_budget,
            c.growth_budget,
            c.packet_limit,
            c.hops_per_tick,
        ] {
            b.u32(a);
        }
        b.u16(c.reinforcement);
        b.u16(c.decay);
        b.u32(self.turn);
        b.u32(self.nodes.len() as u32);
        for n in &self.nodes {
            put(b, n.at);
            b.u32(n.parent.unwrap_or(Id::MAX));
            b.u16(n.strength);
            for flag in [n.live, n.connected, n.front, n.source, n.flow] {
                b.bool(flag);
            }
            b.u32s(&n.links);
            if self.field.is_some() {
                b.bool(n.scout);
                b.u16(n.idle);
            }
        }
        b.bool(self.last_source.is_some());
        if let Some(p) = self.last_source {
            put(b, p);
        }
        for pickup in [self.offer, self.pending] {
            b.bool(pickup.is_some());
            if let Some(p) = pickup {
                put(b, p.source);
                b.u32(p.id);
                b.u16(p.material);
            }
        }
        b.u32(self.packets.len() as u32);
        for p in &self.packets {
            b.u32(p.id);
            b.u16(p.material);
            b.u64(p.amount);
        }
        for set in [&self.waiting, &self.blocked] {
            b.u32(set.len() as u32);
            for &p in set {
                put(b, p);
            }
        }
        b.u32(self.routes.len() as u32);
        for r in &self.routes {
            put(b, r.goal);
            b.bool(r.rescue);
            b.u32(r.tip);
            b.u32(r.path.len() as u32);
            for &p in &r.path {
                put(b, p);
            }
            b.u32(r.seen.len() as u32);
            for (&p, m) in &r.seen {
                put(b, p);
                b.u32(m.cost);
                put(b, m.from);
                b.bool(m.open);
            }
        }
        if let Some(f) = &self.field {
            b.u32(f.reach);
            let t = f.tuning;
            for v in [
                t.smell,
                t.range_limit,
                t.fork_interval,
                t.frond,
                t.idle_ticks,
                t.side_stride,
            ] {
                b.u16(v);
            }
            if !f.legacy {
                for v in [t.bend, t.bud_ticks, t.renewal_percent] {
                    b.u16(v);
                }
            }
            b.u32(f.steps);
            b.u32(f.sweep);
            let (state, inc) = f.rng.state();
            b.u64(state);
            b.u64(inc);
            for q in [&f.leaders, &f.laterals] {
                b.u32(q.len() as u32);
                for t in q {
                    b.u32(t.id);
                    b.u8(t.bearing);
                    b.u16(t.age);
                    b.u16(t.span);
                    b.u16(t.fork);
                    b.u8(t.depth);
                    if !f.legacy {
                        b.u16(t.phase);
                        b.u16(t.error as u16);
                    }
                }
            }
            if let Some(graft) = f.graft {
                b.u32(graft.base);
                b.u32(graft.tip);
                b.u32(graft.end);
            }
        }
    }

    pub fn load(s: &mut Scan<'_>) -> Option<Self> {
        let version = s.u32();
        let exploring = match version {
            LIVING | FORAGING | GRAFTING => true,
            SURVEYED => false,
            _ => return None,
        };
        let cfg = Config {
            max_nodes: s.u32(),
            search_budget: s.u32(),
            growth_budget: s.u32(),
            packet_limit: s.u32(),
            hops_per_tick: s.u32(),
            reinforcement: s.u16(),
            decay: s.u16(),
        };
        let turn = s.u32();
        if !cfg.valid() {
            return None;
        }
        let n = count(s, cfg.max_nodes as usize)?;
        if n == 0 {
            return None;
        }
        let mut nodes = Vec::with_capacity(n);
        let mut index = BTreeMap::new();
        for i in 0..n {
            let at = cell(s)?;
            if index.insert(at, i as Id).is_some() {
                return None;
            }
            let parent = match s.u32() {
                Id::MAX => None,
                id if (id as usize) < n => Some(id),
                _ => return None,
            };
            let strength = s.u16();
            let (live, connected, front, source, flow) =
                (bit(s)?, bit(s)?, bit(s)?, bit(s)?, bit(s)?);
            let mut links = Vec::new();
            for _ in 0..count(s, NEIGHBOURS.len() * 3)? {
                let id = s.u32();
                if id as usize >= n || links.last().is_some_and(|&last| id <= last) {
                    return None;
                }
                links.push(id);
            }
            let (scout, idle) = if exploring {
                (bit(s)?, s.u16())
            } else {
                (false, 0)
            };
            if (scout && (strength != 1 || flow || i == 0))
                || strength == 0
                || (!live && (!links.is_empty() || connected))
                || (!connected && (front || source || flow || parent.is_some()))
                || (flow && parent.is_none())
                || parent.is_some_and(|a| !links.contains(&a))
            {
                return None;
            }
            nodes.push(Node {
                at,
                parent,
                strength,
                scout,
                idle,
                live,
                connected,
                front,
                source,
                flow,
                links,
            });
        }
        for (i, node) in nodes.iter().enumerate() {
            for &id in &node.links {
                let other = &nodes[id as usize];
                if !adjacent(node.at, other.at) || !other.links.contains(&(i as Id)) {
                    return None;
                }
            }
        }
        let mut net = Self::new(nodes[0].at, cfg)?;
        net.turn = turn;
        net.index = index;
        net.nodes = nodes.clone();
        let costs = net.reconnect();
        for (i, node) in nodes.iter().enumerate() {
            if net.nodes[i].connected != node.connected {
                return None;
            }
            // Parent ties may have changed strength since the last routing pass.
            // Enforce a strictly descending shortest-path gradient, allowing ties.
            match node.parent {
                Some(id)
                    if node.connected
                        && costs[id as usize]
                            .checked_add(distance(node.at, nodes[id as usize].at))
                            == Some(costs[i]) => {}
                None if i == 0 || !node.connected => {}
                _ => return None,
            }
        }
        net.nodes = nodes;
        if bit(s)? {
            net.last_source = Some(cell(s)?);
        }
        for slot in [&mut net.offer, &mut net.pending] {
            if bit(s)? {
                let p = Pickup {
                    source: cell(s)?,
                    id: s.u32(),
                    material: s.u16(),
                };
                let node = net.nodes.get(p.id as usize)?;
                if p.material == 0 || !contact(node.at, p.source) {
                    return None;
                }
                *slot = Some(p);
            }
        }
        if net
            .pending
            .is_some_and(|p| Some(p.source) != net.last_source || net.offer.is_some())
            || net.offer.is_some_and(|p| !net.nodes[p.id as usize].source)
        {
            return None;
        }
        let room = cfg.packet_limit as usize - usize::from(net.pending.is_some());
        let mut total = 0_u64;
        for _ in 0..count(s, room)? {
            let p = Packet {
                id: s.u32(),
                material: s.u16(),
                amount: s.u64(),
            };
            if p.id as usize >= n || p.amount == 0 || p.material == 0 {
                return None;
            }
            total = total.checked_add(p.amount)?;
            net.packets.push_back(p);
        }
        for (set, max) in [
            (&mut net.waiting, MAX_TARGETS),
            (&mut net.blocked, MAX_TARGETS + cfg.packet_limit as usize),
        ] {
            for _ in 0..count(s, max)? {
                if !set.insert(cell(s)?) {
                    return None;
                }
            }
        }
        if [net.offer, net.pending]
            .into_iter()
            .flatten()
            .any(|p| net.waiting.contains(&p.source) || net.waiting.len() >= MAX_TARGETS)
        {
            return None;
        }
        let mut fronts = BTreeSet::new();
        for _ in 0..count(s, FRONTS)? {
            let r = Route::load(s, &net)?;
            if net
                .routes
                .last()
                .is_some_and(|last| key(last.goal) >= key(r.goal))
                || net.blocked.contains(&r.goal)
            {
                return None;
            }
            fronts.insert(r.tip);
            net.routes.push(r);
        }
        if exploring {
            let reach = s.u32();
            if !(4..=1024).contains(&reach) {
                return None;
            }
            let mut tuning = Growth {
                smell: s.u16(),
                range_limit: s.u16(),
                fork_interval: s.u16(),
                frond: s.u16(),
                idle_ticks: s.u16(),
                side_stride: s.u16(),
                ..Growth::stock()
            };
            if version != FORAGING {
                tuning.bend = s.u16();
                tuning.bud_ticks = s.u16();
                tuning.renewal_percent = s.u16();
            }
            if !tuning.valid() {
                return None;
            }
            let mut f = Field::new(net.root(), reach);
            f.tuning = tuning;
            f.legacy = version == FORAGING;
            f.costs = costs;
            f.steps = s.u32();
            f.sweep = s.u32();
            let (state, inc) = (s.u64(), s.u64());
            if inc % 2 == 0 {
                return None;
            }
            f.rng = Rng::from_state(state, inc);
            f.leaders.clear();
            for (q, limit, leader) in [
                (&mut f.leaders, LEADERS, true),
                (&mut f.laterals, LATERALS, false),
            ] {
                for _ in 0..count(s, limit)? {
                    let t = Tip {
                        id: s.u32(),
                        bearing: s.u8(),
                        age: s.u16(),
                        span: s.u16(),
                        fork: s.u16(),
                        depth: s.u8(),
                        phase: if version != FORAGING { s.u16() } else { 0 },
                        error: if version != FORAGING {
                            s.u16() as i16
                        } else {
                            0
                        },
                    };
                    if t.error.unsigned_abs() > 64
                        || t.bearing >= BEARINGS
                        || t.age >= t.span
                        || t.depth > 2
                        || (t.depth == 0) != leader
                        || (leader && u32::from(t.span) != 2 * reach)
                        || (!leader && t.span > 2 * tuning.frond)
                        || !net.nodes.get(t.id as usize)?.connected
                    {
                        return None;
                    }
                    fronts.insert(t.id);
                    q.push_back(t);
                }
            }
            if version == GRAFTING {
                let graft = field::Graft {
                    base: s.u32(),
                    tip: s.u32(),
                    end: s.u32(),
                };
                if !graft.valid(&net.nodes, tuning) {
                    return None;
                }
                fronts.insert(graft.tip);
                f.graft = Some(graft);
            }
            let bounds = field::Sensor {
                at: net.root(),
                radius: reach,
            };
            if net.nodes.iter().any(|n| !bounds.contains(n.at)) {
                return None;
            }
            net.field = Some(f);
        }
        if net
            .nodes
            .iter()
            .enumerate()
            .any(|(i, node)| node.front != fronts.contains(&(i as Id)))
        {
            return None;
        }
        s.ok().then_some(net)
    }
}

impl Route {
    fn load(s: &mut Scan<'_>, net: &Network) -> Option<Self> {
        let goal = cell(s)?;
        let rescue = bit(s)?;
        let tip = s.u32();
        let start = net.nodes.get(tip as usize)?;
        if !start.connected {
            return None;
        }
        let mut route = Self {
            goal,
            rescue,
            tip,
            path: VecDeque::new(),
            seen: BTreeMap::new(),
            open: BTreeSet::new(),
            deferred: BTreeSet::new(),
        };
        let mut prev = start.at;
        for _ in 0..count(s, MAX_VISITED)? {
            let next = cell(s)?;
            if !adjacent(prev, next) {
                return None;
            }
            route.path.push_back(next);
            prev = next;
        }
        let seen = count(s, MAX_VISITED)?;
        if !route.path.is_empty() {
            return (seen == 0 && route.reached(prev)).then_some(route);
        }
        for _ in 0..seen {
            let p = cell(s)?;
            let mark = Mark {
                cost: s.u32(),
                from: cell(s)?,
                open: bit(s)?,
            };
            if mark.cost > 18 * MAX_VISITED as u32 || route.seen.insert(p, mark).is_some() {
                return None;
            }
            if mark.open {
                let defer =
                    net.nodes.len() < net.cfg.max_nodes as usize && net.dead_at(p).is_some();
                route.enqueue(start.at, p, mark.cost, defer);
            }
        }
        if (route.open.is_empty() && route.deferred.is_empty())
            || !route.seen.contains_key(&start.at)
        {
            return None;
        }
        for (&p, m) in &route.seen {
            let parent = route.seen.get(&m.from)?;
            if p == start.at {
                if m.cost != 0 || m.from != p {
                    return None;
                }
            } else if !adjacent(p, m.from)
                || parent.open
                || m.cost != parent.cost + distance(p, m.from)
            {
                return None;
            }
        }
        Some(route)
    }
}
