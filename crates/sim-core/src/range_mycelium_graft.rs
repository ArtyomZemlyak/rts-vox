//! A shortcut can grow only across a paid detour. Its two ends are real
//! nodes on a single packet path, never remote points of interest.
use super::*;

#[derive(Clone, Copy)]
struct Seam {
    a: Cell,
    b: Cell,
    steps: i32,
}

fn span(g: Growth) -> u16 {
    (2 * g.fork_interval).min(g.frond)
}

fn length(a: Cell, b: Cell) -> i32 {
    (b[0] - a[0]).abs().max((b[2] - a[2]).abs())
}

impl Seam {
    fn new(a: Cell, b: Cell, g: Growth) -> Option<Self> {
        let steps = length(a, b);
        (a[1] == b[1] && (2..=i32::from(span(g))).contains(&steps)).then_some(Self { a, b, steps })
    }

    fn at(self, k: i32) -> Cell {
        std::array::from_fn(|axis| {
            let d = self.b[axis] - self.a[axis];
            self.a[axis] + d.signum() * ((d.abs() * k + self.steps / 2) / self.steps)
        })
    }

    fn clear(self, start: i32, net: &Network, ground: Surface<'_>, slots: &Vacancies) -> bool {
        let mut prev = self.at(start);
        for k in start..=self.steps {
            let p = self.at(k);
            let [x, y, z] = p.map(|v| v as u32);
            if !ground.supported(p)
                || ground.world.has_pending_edit_at(x, y, z)
                || ground.world.has_pending_edit_at(x, y - 1, z)
                || (k > start && !ground.clear(prev, p))
                || (k > start
                    && k < self.steps
                    && net.index.get(&p).is_some_and(|&i| !slots.contains(i)))
            {
                return false;
            }
            prev = p;
        }
        true
    }
}

impl Graft {
    // The prefix must still consist of real, mutually linked cells. A
    // stale tip or reused address cannot continue growing across a cut.
    fn prefix(self, nodes: &[Node], g: Growth, mut visit: impl FnMut(Id)) -> Option<(Seam, i32)> {
        let live = |i: Id| nodes.get(i as usize).filter(|n| n.connected);
        let seam = Seam::new(live(self.base)?.at, live(self.end)?.at, g)?;
        let step = length(seam.a, live(self.tip)?.at);
        if step == 0 || step >= seam.steps - 1 {
            return None;
        }
        let mut i = self.base;
        visit(i);
        for k in 1..=step {
            let p = seam.at(k);
            i = *live(i)?
                .links
                .iter()
                .find(|&&id| live(id).is_some_and(|n| n.at == p))?;
            visit(i);
        }
        (i == self.tip).then_some((seam, step))
    }

    // Parent ties along a parallel channel can put a perfectly intact
    // earlier step off the tip's parent chain. Retain the physical prefix
    // only while the chord can still shorten the supplied route.
    pub(super) fn protected(self, nodes: &[Node], f: &Field, cap: usize) -> Option<Vec<Id>> {
        let mut path = Vec::new();
        let (seam, _) = self.prefix(nodes, f.tuning, |i| path.push(i))?;
        let projected = f.costs[self.base as usize].checked_add(distance(seam.a, seam.b))?;
        if projected >= f.costs[self.end as usize]
            || path.len() > cap / usize::from(f.tuning.side_stride)
        {
            return None;
        }
        path.push(self.end);
        Some(path)
    }

    pub(in crate::blast::mycelium) fn valid(self, nodes: &[Node], g: Growth) -> bool {
        self.prefix(nodes, g, |_| {}).is_some()
    }
}

impl Network {
    fn find_graft(
        &self,
        ground: Surface<'_>,
        slots: &Vacancies,
        g: Growth,
    ) -> Option<(Graft, Seam, i32)> {
        let cadence = u32::from(g.bud_ticks);
        let count = self.packets.len();
        if count == 0 || !self.turn.is_multiple_of(cadence) {
            return None;
        }
        // Test a rotating bounded window of packets, and up to FRONTS
        // complete corridors. A blocked best bend cannot starve the rest.
        let first = (self.turn / cadence) as usize % count;
        let mut probes = 0;
        let mut best = None;
        for offset in 0..count.min(LATERALS) {
            let end = self.packets[(first + offset) % count].id;
            let mut base = end;
            let mut cost = 0u32;
            for _ in 0..span(g) {
                let node = &self.nodes[base as usize];
                let Some(parent) = node.parent else { break };
                cost += distance(node.at, self.nodes[parent as usize].at);
                base = parent;
            }
            let a = self.nodes[base as usize].at;
            let b = self.nodes[end as usize].at;
            let gain = cost.saturating_sub(distance(a, b));
            if gain == 0 || u64::from(gain) * 2 * u64::from(g.side_stride) < u64::from(cost) {
                continue;
            }
            let Some(seam) = Seam::new(a, b, g) else {
                continue;
            };
            let rank = (Reverse(gain), key(a), key(b));
            if best.as_ref().is_some_and(|(old, _)| *old <= rank) {
                continue;
            }
            probes += 1;
            if seam.clear(0, self, ground, slots) {
                best = Some((
                    rank,
                    (
                        Graft {
                            base,
                            tip: base,
                            end,
                        },
                        seam,
                        0,
                    ),
                ));
            }
            if probes == FRONTS {
                break;
            }
        }
        best.map(|(_, chosen)| chosen)
    }

    pub(in crate::blast::mycelium) fn fuse_bend(
        &mut self,
        ground: Surface<'_>,
        slots: &mut Vacancies,
        budget: u32,
    ) -> u32 {
        if budget < 2
            || !self.nodes[0].connected
            || self
                .packets
                .iter()
                .any(|p| !self.nodes[p.id as usize].connected)
            || (self.nodes.len() >= self.cfg.max_nodes as usize && !slots.available())
        {
            return 0;
        }
        let field = self.field.as_mut().unwrap();
        let g = field.tuning;
        let active = field.graft.take();
        let next = active
            .and_then(|graft| {
                let (seam, step) = graft.prefix(&self.nodes, g, |_| {})?;
                seam.clear(step, self, ground, slots)
                    .then_some((graft, seam, step))
            })
            .or_else(|| self.find_graft(ground, slots, g));
        let Some((mut graft, seam, step)) = next else {
            return 0;
        };
        // One bud, one edge per tick. Neither packet IDs nor flow flags
        // are changed here. Only genuine passage can reinforce this edge.
        let p = seam.at(step + 1);
        let depth = slots.prefix_mm(graft.tip) + edge_mm(seam.at(step), p);
        if depth > FRONT_MM {
            // A new base can be on a route completed earlier in this
            // pass. Only an existing physical prefix is resumable.
            if step > 0 {
                self.field.as_mut().unwrap().graft = Some(graft);
            }
            return 0;
        }
        let previous = self.index.get(&p).copied();
        let id = if previous.is_none() && self.nodes.len() < self.cfg.max_nodes as usize {
            self.nodes.len() as Id
        } else if let Some(id) = slots.take(previous) {
            id
        } else {
            return 0;
        };
        self.append(ground, p, id);
        slots.deposited.insert(id, depth);
        if step + 2 < seam.steps {
            graft.tip = id;
            self.field.as_mut().unwrap().graft = Some(graft);
        }
        1
    }
}
