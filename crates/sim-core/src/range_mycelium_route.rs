//! Incremental searches share the per-tick expansion and extension budgets.
//! Their starts lie on the connected graph. An accepted route is followed
//! one physical edge at a time, rechecking the terrain before every step.
use super::*;

pub(super) const MAX_VISITED: usize = 16384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub cost: u32,
    pub from: Cell,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub goal: Cell,
    pub rescue: bool,
    pub tip: Id,
    pub path: VecDeque<Cell>,
    pub seen: BTreeMap<Cell, Mark>,
    pub open: BTreeSet<(u32, u32, Cell)>,
    pub deferred: BTreeSet<(u32, u32, Cell)>,
}

impl Route {
    fn new(goal: Cell, rescue: bool, tip: Id, start: Cell) -> Self {
        let mut route = Self {
            goal,
            rescue,
            tip,
            path: VecDeque::new(),
            seen: BTreeMap::from([(
                start,
                Mark {
                    cost: 0,
                    from: start,
                    open: true,
                },
            )]),
            open: BTreeSet::new(),
            deferred: BTreeSet::new(),
        };
        route.open.insert(route.queue_key(start, start, 0));
        route
    }

    pub(super) fn rank(&self, p: Cell, cost: u32) -> (u32, u32, Cell) {
        let h = if self.rescue {
            distance(p, self.goal)
        } else {
            // Distance to the *set* accepted by contact(), ignoring obstacles.
            // Subtracting a fixed step and climb leaves all shortest prefixes
            // on flat ground cheaper than the goal. A* then floods the entire
            // shortest-path corridor before considering a single contact.
            let [x, y, z] = self.goal;
            let dx = p[0].abs_diff(x);
            let dz = p[2].abs_diff(z);
            let (major, minor) = (dx.max(dz), dx.min(dz));
            let horizontal = if major == 0 {
                10 // Directly above the ore, still need a cardinal neighbour.
            } else if major == minor {
                14 * major - 4 // One diagonal becomes a cardinal.
            } else {
                10 * (major - 1) + 4 * minor
            };
            horizontal + 4 * p[1].abs_diff(y + 1).saturating_sub(1)
        };
        (cost + h, h, key(p))
    }

    // Never change the A* cost. On an unobstructed run both a cardinal and
    // a diagonal step may make the same progress for the same total cost.
    // Prefer advancing along the long axis, then taper the transverse rate
    // towards the collector, instead of spending all diagonals at once.
    // The start is the existing connected tip throughout the search.
    pub(super) fn queue_key(&self, start: Cell, p: Cell, cost: u32) -> (u32, u32, Cell) {
        let rank = self.rank(p, cost);
        if self.rescue {
            return rank;
        }
        let dx = start[0].abs_diff(self.goal[0]);
        let dz = start[2].abs_diff(self.goal[2]);
        let span = dx.max(dz).saturating_sub(1);
        let side = dx.min(dz);
        if side == 0 || side >= span {
            return rank;
        }
        let (long, short) = if dx > dz { (0, 2) } else { (2, 0) };
        let left = p[long].abs_diff(self.goal[long]).saturating_sub(1);
        let across = p[short].abs_diff(self.goal[short]);

        // At t = remaining / span, aim for side*t - bend*t*(1-t).
        // A slope in [0,1] permits a monotone digital arc using the same
        // multiset of edges. Keep all products integral for replay.
        let d = u64::from(span);
        let r = u64::from(left.min(span));
        let bend = u64::from(side.min(span - side));
        let numerator = r * (u64::from(side) * d - bend * (d - r));
        let wanted = ((numerator + d * d / 2) / (d * d)) as u32;
        // Both distances fit in 16 bits, like the validated coordinates.
        let preference = (left << 16) | across.abs_diff(wanted);
        (rank.0, preference, rank.2)
    }

    // Keep the original search through fresh cells first. A cut across
    // the only supported bridge must not become a permanent wall just
    // because there are still unused IDs. Both queues share the same
    // marks, visit limit and expansion budget. No second search.
    pub(super) fn enqueue(&mut self, start: Cell, p: Cell, cost: u32, defer: bool) {
        let entry = self.queue_key(start, p, cost);
        if defer {
            self.deferred.insert(entry);
        } else {
            self.open.insert(entry);
        }
    }

    // A different front may restore the same point or fill the last
    // fresh slot. Keep the derived frontier identical to a reload.
    pub(super) fn reindex(&mut self, nodes: &[Node], index: &BTreeMap<Cell, Id>, limit: u32) {
        if nodes.len() == limit as usize || self.open.is_empty() {
            return;
        }
        self.open.retain(|&entry| {
            let p = key(entry.2);
            if index.get(&p).is_some_and(|&i| !nodes[i as usize].live) {
                self.deferred.insert(entry);
                false
            } else {
                true
            }
        });
    }

    pub(super) fn readmit(&mut self, net: &Network) {
        if self.deferred.is_empty() {
            return;
        }
        if net.nodes.len() == net.cfg.max_nodes as usize {
            self.open.append(&mut self.deferred);
            return;
        }
        self.deferred.retain(|&entry| {
            let p = key(entry.2);
            if net.dead_at(p).is_some() {
                return true;
            }
            self.open.insert(entry);
            false
        });
    }

    pub(super) fn reached(&self, p: Cell) -> bool {
        if self.rescue {
            p == self.goal
        } else {
            contact(p, self.goal)
        }
    }

    fn expand(
        &mut self,
        w: Surface<'_>,
        net: &Network,
        budget: &mut u32,
        slots: &Vacancies,
    ) -> bool {
        let start = net.nodes[self.tip as usize].at;
        while *budget != 0 && self.path.is_empty() {
            *budget -= 1;
            let Some((_, _, k)) = self.open.pop_first().or_else(|| self.deferred.pop_first())
            else {
                return false;
            };
            let at = key(k);
            let mark = self
                .seen
                .get_mut(&at)
                .expect("open cell must be discovered");
            mark.open = false;
            let cost = mark.cost;
            if !w.supported(at) {
                continue;
            }
            if self.reached(at) {
                let mut p = at;
                while p != net.nodes[self.tip as usize].at {
                    self.path.push_front(p);
                    p = self.seen[&p].from;
                }
                self.open.clear();
                self.deferred.clear();
                self.seen.clear();
                return !self.path.is_empty();
            }
            for [dx, dz] in NEIGHBOURS {
                for dy in [0, -1, 1] {
                    let p = [at[0] + dx, at[1] + dy, at[2] + dz];
                    if !w.supported(p) || !w.clear(at, p) {
                        continue;
                    }
                    let dead = net.dead_at(p);
                    if dead.is_some_and(|id| !slots.contains(id)) {
                        continue;
                    }
                    let next = cost + distance(at, p);
                    if let Some(old) = self.seen.get(&p) {
                        if !old.open
                            || old.cost < next
                            || (old.cost == next && key(old.from) <= key(at))
                        {
                            continue;
                        }
                        let old_key = self.queue_key(start, p, old.cost);
                        if !self.open.remove(&old_key) {
                            self.deferred.remove(&old_key);
                        }
                    } else if self.seen.len() >= MAX_VISITED {
                        return false;
                    }
                    self.seen.insert(
                        p,
                        Mark {
                            cost: next,
                            from: at,
                            open: true,
                        },
                    );
                    self.enqueue(start, p, next, dead.is_some() && !slots.relocate);
                }
            }
        }
        !self.open.is_empty() || !self.deferred.is_empty() || !self.path.is_empty()
    }

    fn extend(
        &mut self,
        w: Surface<'_>,
        net: &mut Network,
        budget: &mut u32,
        slots: &mut Vacancies,
    ) -> bool {
        let paced = net.field.is_some() && !self.rescue;
        let mut remaining = FRONT_MM;
        while *budget > 0 && (net.nodes.len() < net.cfg.max_nodes as usize || slots.available()) {
            let Some(&p) = self.path.front() else {
                break;
            };
            let at = net.nodes[self.tip as usize].at;
            let previous = net.index.get(&p).copied();
            let live = previous.filter(|&i| net.nodes[i as usize].live);
            // A second route may follow cells just deposited by the
            // first. Walking them is free of deposition cost but cannot
            // give the shared tip a second physical advance this tick.
            let mut depth = 0;
            if net.field.is_some() && live.is_none() {
                let length = edge_mm(at, p);
                depth = slots.prefix_mm(self.tip) + length;
                if paced && (length > remaining || depth > FRONT_MM) {
                    // Keep the validated path in its saved queue. Return
                    // unused work to advance() and ultimately explore().
                    break;
                }
                if paced {
                    remaining -= length;
                }
            }
            self.path.pop_front();
            *budget -= 1;
            if !adjacent(at, p) || !w.supported(p) || !w.clear(at, p) {
                return false;
            }
            if let Some(id) = live {
                // Rejoin a severed component or share another tip's new path.
                if !net.nodes[self.tip as usize].links.contains(&id) {
                    for (a, b) in [(self.tip, id), (id, self.tip)] {
                        let links = &mut net.nodes[a as usize].links;
                        links.push(b);
                        links.sort_unstable();
                    }
                    net.reconnect();
                }
                self.tip = id;
            } else {
                // A queued fill or removal owns this old support until
                // drain. Do not send cargo through it on the repair tick.
                if previous.is_some() {
                    let [x, y, z] = p.map(|v| v as u32);
                    if w.world.has_pending_edit_at(x, y, z)
                        || w.world.has_pending_edit_at(x, y - 1, z)
                    {
                        return false;
                    }
                }
                self.tip = if previous.is_none() && net.nodes.len() < net.cfg.max_nodes as usize {
                    net.nodes.len() as Id
                } else if let Some(id) = slots.take(previous) {
                    id
                } else {
                    return false;
                };
                net.append(w, p, self.tip);
                // Repairs keep their prior priority and speed, but fresh
                // repair tissue cannot accelerate an ordinary branch.
                if depth != 0 {
                    slots.deposited.insert(self.tip, depth);
                }
            }
        }
        !self.path.is_empty() || !self.open.is_empty() || !self.deferred.is_empty()
    }
}

impl Network {
    pub(super) fn dead_at(&self, p: Cell) -> Option<Id> {
        self.index
            .get(&p)
            .copied()
            .filter(|&id| !self.nodes[id as usize].live)
    }

    fn begin(&self, goal: Cell, rescue: bool) -> Route {
        let (i, start) = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.connected)
            .min_by_key(|(_, n)| (distance(n.at, goal), Reverse(n.strength), key(n.at)))
            .expect("a live root starts every route");
        Route::new(goal, rescue, i as Id, start.at)
    }

    // A depression can have no entry even though a root-side A* can
    // explore thousands of unrelated cells. Inspect ONLY the terrain
    // around an already known endpoint. An open or uncertain pocket must
    // always get the normal forward search.
    fn closed_pocket(
        &self,
        ground: Surface<'_>,
        goal: Cell,
        rescue: bool,
        budget: &mut u32,
    ) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        const LIMIT: usize = NEIGHBOURS.len() * 2;
        let mut cells = [[0; 3]; LIMIT];
        let mut used = 0;
        if rescue {
            // A surviving packet must be reached at the exact carrier.
            cells[0] = goal;
            used = 1;
        } else {
            // Cover every position accepted by contact(), including
            // steps on both sides of the face's original height.
            let [x, y, z] = goal;
            for &[dx, dz] in &NEIGHBOURS[..4] {
                for dy in 0..=2 {
                    let p = [x + dx, y + dy, z + dz];
                    if ground.supported(p) {
                        cells[used] = p;
                        used += 1;
                    }
                }
            }
        }
        let mut next = 0;
        while next < used {
            let at = cells[next];
            if *budget == 0
                || self
                    .index
                    .get(&at)
                    .is_some_and(|&id| self.nodes[id as usize].connected)
            {
                return false;
            }
            *budget -= 1;
            next += 1;
            for [dx, dz] in NEIGHBOURS {
                for dy in [0, -1, 1] {
                    let p = [at[0] + dx, at[1] + dy, at[2] + dz];
                    if !ground.supported(p) || !ground.clear(at, p) || cells[..used].contains(&p) {
                        continue;
                    }
                    if used == LIMIT {
                        return false;
                    }
                    cells[used] = p;
                    used += 1;
                }
            }
        }
        true
    }

    fn choose(
        &mut self,
        goals: &[Cell],
        sites: &Sites,
        ground: Surface<'_>,
        at_capacity: bool,
        probes: &mut u32,
    ) {
        let mut fed = BTreeSet::new();
        let mut missing = BTreeSet::new();
        for &p in goals {
            if self.collector(p).is_none() {
                missing.insert(p);
            } else if sites.contended() || self.field.is_some() {
                fed.insert(sites.area(p));
            }
        }
        if let Some(last) = self
            .last_source
            .filter(|_| sites.contended() || self.field.is_some())
        {
            fed.insert(sites.area(last));
        }
        let stranded: BTreeSet<_> = self
            .packets
            .iter()
            .map(|p| &self.nodes[p.id as usize])
            .filter(|n| n.live && !n.connected)
            .map(|n| n.at)
            .collect();
        self.routes.retain(|r| {
            if r.rescue {
                stranded.contains(&r.goal)
            } else {
                missing.contains(&r.goal)
            }
        });
        self.blocked
            .retain(|p| missing.contains(p) || stranded.contains(p));
        // A different tip can keep working indefinitely after an obstacle
        // disappears. Re-admit failed sites on a bounded, saved-clock cadence.
        if self.turn.is_multiple_of(32)
            || (self.field.is_none()
                && self.routes.is_empty()
                && self.blocked.len() == missing.len() + stranded.len())
        {
            self.blocked.clear();
        }

        // Check stranded carriers first. Only a viable repair may
        // pre-empt the remaining fronts at capacity. One sealed island
        // cannot keep cancelling unrelated searches on every tick.
        let priority = at_capacity && self.field.is_some();
        let mut rejected = 0;
        let mut repairs = self.routes.iter().filter(|r| r.rescue).count();
        while repairs < FRONTS && (priority || self.routes.len() < FRONTS) {
            let Some(&p) = stranded
                .iter()
                .filter(|p| {
                    !self.blocked.contains(*p) && !self.routes.iter().any(|r| r.goal == **p)
                })
                .min_by_key(|&&p| key(p))
            else {
                break;
            };
            if self.closed_pocket(ground, p, true, probes) {
                self.blocked.insert(p);
                rejected += 1;
                if rejected == FRONTS {
                    break;
                }
                continue;
            }
            if priority {
                self.routes.retain(|r| r.rescue);
            }
            self.routes.push(self.begin(p, true));
            repairs += 1;
        }
        if priority && repairs != 0 {
            self.routes.retain(|r| r.rescue);
            return;
        }
        let mut rejected = 0;
        while self.routes.len() < FRONTS {
            let available =
                |p: &Cell| !self.blocked.contains(p) && !self.routes.iter().any(|r| r.goal == *p);
            let Some(&goal) = missing.iter().filter(|p| available(p)).min_by_key(|&&p| {
                // First the nearest site, then geographically distinct branches.
                let separation = self
                    .routes
                    .iter()
                    .map(|r| distance(r.goal, p))
                    .min()
                    .unwrap_or(0);
                let area = sites.area(p);
                let busy = (sites.contended() || self.field.is_some())
                    && self
                        .routes
                        .iter()
                        .any(|r| !r.rescue && sites.area(r.goal) == area);
                let cost = distance(self.root(), p);
                // An uncovered area beats the second face of a working
                // deposit. begin() attaches to the nearest connected node,
                // including intermediate nodes of other growing strands.
                (busy, fed.contains(&area), Reverse(separation), cost, key(p))
            }) else {
                break;
            };
            // One local search per deposit leaves the rest of the budget
            // free for new fans. Successive cuts reveal their own neighbours.
            if self.field.is_some()
                && self
                    .routes
                    .iter()
                    .any(|r| !r.rescue && sites.area(r.goal) == sites.area(goal))
            {
                break;
            }
            if self.closed_pocket(ground, goal, false, probes) {
                self.blocked.insert(goal);
                rejected += 1;
                // Bound reranking as well as terrain probes. The maximum
                // shortlist fits in one retry cycle at this cadence.
                if rejected == MAX_TARGETS.div_ceil(32) {
                    break;
                }
                continue;
            }
            self.routes.push(self.begin(goal, false));
        }
    }

    pub(super) fn advance(
        &mut self,
        w: Surface<'_>,
        goals: &[Cell],
        sites: &Sites,
        slots: &mut Vacancies,
        search_limit: u32,
        growth_limit: u32,
    ) -> (u32, u32) {
        // At capacity a new branch must not spend the only available slot
        // while a packet's return route is still being searched.
        let rescue = self.field.is_none()
            && slots.available()
            && self.packets.iter().any(|p| {
                let n = &self.nodes[p.id as usize];
                n.live && !n.connected && !self.blocked.contains(&n.at)
            });
        let allowance = if self.field.is_some() {
            search_limit / 4
        } else {
            0
        };
        let mut probes = allowance;
        self.choose(
            if rescue { &[] } else { goals },
            sites,
            w,
            slots.available(),
            &mut probes,
        );
        let spent = allowance - probes;
        let mut routes = std::mem::take(&mut self.routes);
        if routes.is_empty() {
            return (spent, 0);
        }
        let count = routes.len();
        // Sorted routes with an even count must not always offer the
        // same one the only probe or step on odd turns. Count scheduled
        // opportunities, preserving the ordinary and repair rotations.
        let paired = self.field.is_some()
            && self.cfg.growth_budget.min(self.cfg.search_budget) == 1
            && count.is_multiple_of(2)
            && !routes.iter().any(|r| r.rescue);
        let rotation = if paired { self.turn / 2 } else { self.turn };
        routes.rotate_left(rotation as usize % count);
        let mut search = search_limit - spent;
        let mut growth = growth_limit;
        for (i, mut route) in routes.into_iter().enumerate() {
            // Relocation is fixed for this pass. Once the last new ID
            // has gone, stop charging later routes for unusable work.
            if self.nodes.len() == self.cfg.max_nodes as usize && !slots.available() {
                self.routes.push(route);
                continue;
            }
            let left = (count - i) as u32;
            let quota = search.div_ceil(left);
            let mut room = quota;
            if slots.changed && !slots.relocate {
                route.readmit(self);
            }
            let ok = route.expand(w, self, &mut room, slots);
            search -= quota - room;
            if !ok {
                self.blocked.insert(route.goal);
                continue;
            }
            let quota = growth.div_ceil(left);
            let mut room = quota;
            let keep = route.extend(w, self, &mut room, slots);
            growth -= quota - room;
            if keep {
                self.routes.push(route);
            }
        }
        self.finish_routes(slots);
        self.routes.sort_unstable_by_key(|r| key(r.goal));
        (search_limit - search, growth_limit - growth)
    }

    // Available *next* tick differs from relocatable *now* on the
    // first transition to capacity. Apply the same rule whoever took
    // the last ID: a route, a scouting branch or a lateral connection.
    pub(super) fn finish_routes(&mut self, slots: &Vacancies) {
        let full = self.nodes.len() == self.cfg.max_nodes as usize;
        if full && slots.first == slots.bits.len() {
            self.routes.clear();
        } else if !slots.relocate && (slots.changed || full) {
            let mut kept = std::mem::take(&mut self.routes);
            for route in &mut kept {
                route.readmit(self);
            }
            self.routes = kept;
        }
    }
}
