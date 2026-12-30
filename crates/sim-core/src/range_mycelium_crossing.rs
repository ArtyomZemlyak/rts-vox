//! Lateral fusion near another live shoulder. A selected pair produces
//! a heading, never a path or a remote terrain query. Losing the other
//! end just leaves an ordinary exploring branch.
use super::*;

impl Field {
    pub(super) fn sensor(&self, root: Cell, at: Cell) -> Sensor {
        let dx = root[0].abs_diff(at[0]);
        let dz = root[2].abs_diff(at[2]);
        let extension = dx.max(dz) + dx.min(dz) * 3 / 8;
        let radius = (u32::from(self.tuning.smell) + extension / 3)
            .min(u32::from(self.tuning.range_limit))
            .min(self.reach);
        Sensor { at, radius }
    }
}

impl Network {
    pub(super) fn quiet_interior(&self) -> bool {
        let Some(f) = &self.field else {
            return false;
        };
        let root = self.root();
        f.sweep != 0
            && !self.packets.is_empty()
            && self.cfg.growth_budget >= 2 * LEADERS as u32
            && f.tips()
                .filter(|t| distance(root, self.nodes[t.id as usize].at) < 5 * f.reach)
                .take(LEADERS / 2)
                .count()
                < LEADERS / 2
    }

    fn crossing_plan(
        &self,
        sample: &[Id],
        eligible: impl Fn(Cell) -> bool,
    ) -> Option<(Id, u8, Cell)> {
        let f = self.field.as_ref()?;
        let root = self.root();
        let g = f.tuning;
        let frond = u32::from(g.frond);
        let mut checks = LATERALS;
        let mut best = None;
        let shoulder = |id: Id| {
            let n = &self.nodes[id as usize];
            n.connected
                && (2..=3).contains(&n.links.len())
                && n.parent.is_some()
                && distance(n.at, root) > 10 * u32::from(g.smell)
        };
        let fed = |n: &Node| !n.scout && n.strength >= self.cfg.reinforcement;
        // The sample is capped at 72, regardless of the map or tissue size.
        // Use only live tissue whose local tangent runs across the gap.
        'scan: for (k, &id) in sample.iter().enumerate() {
            if !shoulder(id) {
                continue;
            }
            let a = &self.nodes[id as usize];
            for &other in &sample[..k] {
                if !shoulder(other) {
                    continue;
                }
                let b = &self.nodes[other as usize];
                let dx = b.at[0] - a.at[0];
                let dz = b.at[2] - a.at[2];
                let gap = dx.unsigned_abs().max(dz.unsigned_abs());
                if !(frond / 2..=frond * 3 / 2).contains(&gap) || a.at[1].abs_diff(b.at[1]) > gap {
                    continue;
                }
                // A single stair step can point along a neighbouring
                // vessel even when the two strands run in parallel.
                // Use a short piece of the real incoming strand.
                let across = |n: &Node| {
                    let mut k = n.parent.unwrap();
                    for _ in 1..(g.fork_interval / 3).min(4) {
                        let Some(parent) = self.nodes[k as usize].parent else { break };
                        k = parent;
                    }
                    let p = self.nodes[k as usize].at;
                    let u = n.at[0] - p[0];
                    let v = n.at[2] - p[2];
                    (u * dx + v * dz).abs() <= (u * dz - v * dx).abs()
                };
                if !across(a) || !across(b) {
                    continue;
                }
                // Reach for a stable shoulder from a quieter one. Only use
                // the normal local radius measured from the new bud.
                let mut ends = [(id, a, b), (other, b, a)];
                ends.sort_unstable_by_key(|(_, _, to)| (!fed(to), to.idle, key(to.at)));
                let Some((start, from, to)) = ends
                    .into_iter()
                    .find(|(_, from, to)| eligible(from.at) && f.sensor(root, from.at).contains(to.at))
                else {
                    continue;
                };
                if checks == 0 {
                    break 'scan;
                }
                checks -= 1;
                if !self.spans_gap(id as usize, other as usize, (gap + frond) as u16) {
                    continue;
                }
                let mid = std::array::from_fn(|axis| (a.at[axis] + b.at[axis]) / 2);
                let clearance = f
                    .tips()
                    .map(|tip| distance(self.nodes[tip.id as usize].at, mid))
                    .min()
                    .unwrap_or(u32::MAX);
                if clearance < 10 * u32::from(g.fork_interval) {
                    continue;
                }
                let rank = (
                    // A pair of cargo-bearing paths earns the first
                    // chance. Otherwise favour a real, active shoulder
                    // over a branch already folding at both ends.
                    u8::from(!fed(from)) + u8::from(!fed(to)),
                    from.idle.max(to.idle) >= g.idle_ticks / g.side_stride,
                    Reverse(clearance.min(20 * frond)),
                    to.idle,
                    Reverse(gap),
                    key(from.at),
                    key(to.at),
                    start,
                );
                if best.is_none_or(|old| rank < old) {
                    best = Some(rank);
                }
            }
        }
        let (_, _, _, _, _, _, target, id) = best?;
        let at = self.nodes[id as usize].at;
        let dest = key(target);
        let bearing = COMPASS
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| (dest[0] - at[0]) * v[0] + (dest[2] - at[2]) * v[1])
            .unwrap()
            .0 as u8;
        Some((id, bearing, dest))
    }

    #[cfg(test)]
    fn crossing_site(&self, sample: &[Id]) -> Option<(Id, u8)> {
        self.crossing_plan(sample, |_| true).map(|(id, bearing, _)| (id, bearing))
    }

    pub(super) fn cross_bud(&mut self, release: Option<usize>, gap: Option<Gap>) -> bool {
        // Preserve the ordinary draw sequence if no crossing was found.
        let Some(field) = self.field.as_ref() else {
            return false;
        };
        let mut rng = field.rng;
        // The under-served belt must get the new shoot. An existing
        // shoulder within its own sensor can be across the belt edge.
        let sample: [Id; LATERALS] = std::array::from_fn(|_| rng.below(self.nodes.len() as u32));
        let root = self.root();
        let eligible = |at| gap.is_none_or(|zone| zone.contains(root, at));
        let Some((id, bearing, dest)) = self.crossing_plan(&sample, eligible) else {
            return false;
        };
        let start = self.nodes[id as usize].at;
        let f = self.field.as_mut().unwrap();
        if let Some(i) = release {
            f.laterals.remove(i);
        }
        f.rng = rng;
        f.lateral(id, bearing, 1);
        // Give the crossing time to fork before its normal turn to retire.
        // No position, route, reservation or reinforcement is allocated.
        let g = f.tuning;
        let tip = f.laterals.back_mut().unwrap();
        tip.span = 2 * g.frond;
        tip.align_to_arm(root, start, dest, g);
        true
    }
}

impl Tip {
    // Choose among natural curvatures by the sideways drift of five
    // heading samples. No terrain, target ID or future path is retained.
    // Obstacles still turn or stop the tip in sense(), one paid step at
    // a time. Only the ordinary, saved phase is modified.
    fn align_to_arm(&mut self, root: Cell, start: Cell, dest: Cell, g: Growth) {
        let mut best = self.phase;
        let mut error = u32::MAX;
        for k in 0..6u16 {
            let mut candidate = *self;
            candidate.phase = self.phase.wrapping_add(k * (u16::MAX / 6));
            let miss = candidate.drift(root, start, dest, g);
            if miss < error {
                error = miss;
                best = candidate.phase;
            }
        }
        self.phase = best;
    }

    fn drift(mut self, root: Cell, start: Cell, dest: Cell, g: Growth) -> u32 {
        let dx = dest[0] - start[0];
        let dz = dest[2] - start[2];
        let length = dx.abs().max(dz.abs());
        let mut cross = 0;
        for step in [1, 3, 5, 7, 9] {
            self.age = (length * step / 10) as u16;
            let [u, v] = self.heading(root, start, g);
            cross += u * dz - v * dx;
        }
        cross.unsigned_abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::Generator;

    const ROOT: Cell = [128, 4, 128];
    struct Terrace(bool);
    impl Generator for Terrace {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if y < 4 || (self.0 && x == 128 && z > 130 && y < 16) {
                2
            } else {
                0
            }
        }
    }

    fn two_arms(w: &World) -> (Network, [Id; 2]) {
        let mut n = Network::foraging(
            ROOT,
            Config {
                max_nodes: 1024,
                growth_budget: 24,
                search_budget: 384,
                packet_limit: 8,
                hops_per_tick: 4,
                reinforcement: 96,
                decay: 1,
            },
            124,
        )
        .unwrap();
        let ground = Surface::new(w, None, &n);
        let mut sample = [0; 2];
        for (i, sign) in [-1, 1].into_iter().enumerate() {
            for step in 1..=12 {
                n.append(ground, [128 + sign * step, 4, 128], n.nodes.len() as Id);
            }
            for step in 1..=105 {
                if step == 66 {
                    sample[i] = n.nodes.len() as Id;
                }
                n.append(
                    ground,
                    [128 + sign * 12, 4, 128 + step],
                    n.nodes.len() as Id,
                );
            }
        }
        let f = n.field.as_mut().unwrap();
        f.sweep = (LEADERS / 2) as u32;
        n.restore_tips();
        (n, sample)
    }

    #[test]
    fn mycelium_front_crossing_only_renews_a_quiet_working_interior() {
        let w = World::new(256, 32, 256, 256, Box::new(Terrace(false)));
        let (mut n, pair) = two_arms(&w);
        assert!(!n.quiet_interior());
        n.packets.push_back(Packet {
            id: pair[0],
            material: 17,
            amount: 1,
        });
        assert!(n.quiet_interior());
        n.field.as_mut().unwrap().sweep = 0;
        assert!(!n.quiet_interior());
        let f = n.field.as_mut().unwrap();
        f.sweep = 1;
        let t = f.leaders[0];
        f.leaders.resize(LEADERS / 2, t);
        assert!(!n.quiet_interior());
    }

    #[test]
    fn mycelium_front_crossing_needs_live_arms_and_local_range() {
        let w = World::new(256, 32, 256, 256, Box::new(Terrace(false)));
        let (mut n, pair) = two_arms(&w);
        assert!(n.crossing_site(&pair).is_some());
        assert_eq!(n.crossing_site(&pair), n.crossing_site(&[pair[1], pair[0]]));
        // Near the root the identical 24-cell gap exceeds the sensor radius.
        assert!(n.crossing_site(&pair.map(|i| i - 40)).is_none());
        assert!(n.crossing_site(&[pair[0], pair[0] + 24]).is_none());
        assert!(n.cut([116, 4, 180]));
        assert!(!n.nodes[pair[0] as usize].connected);
        assert!(n.crossing_site(&pair).is_none());
    }

    #[test]
    fn mycelium_front_crossing_checks_the_wall_one_growth_step_at_a_time() {
        let mut decisions = Vec::new();
        for wall in [false, true] {
            let w = World::new(256, 32, 256, 256, Box::new(Terrace(wall)));
            let (mut n, pair) = two_arms(&w);
            let (id, bearing) = n.crossing_site(&pair).unwrap();
            decisions.push((id, bearing));
            let opposite = if id == pair[0] { 140 } else { 116 };
            let ground = Surface::new(&w, None, &n);
            let slots = Vacancies::for_pass(&n);
            let mut tip = Tip {
                id,
                bearing,
                age: 0,
                span: 88,
                fork: 10,
                depth: 1,
                phase: 0,
                error: 0,
            };
            let mut joined = false;
            for _ in 0..44 {
                let Some((at, error)) = n.sense(ground, tip, &slots) else {
                    break;
                };
                let next = n.nodes.len() as Id;
                n.append(ground, at, next);
                let node = &n.nodes[next as usize];
                assert!(node.links.contains(&tip.id));
                assert!(node.scout && node.strength == 1 && !node.flow);
                tip.id = next;
                tip.age += 1;
                tip.error = error;
                if node
                    .links
                    .iter()
                    .any(|&i| n.nodes[i as usize].at[0] == opposite)
                {
                    joined = true;
                    break;
                }
            }
            assert_eq!(joined, !wall);
        }
        assert_eq!(decisions[0], decisions[1]);
    }

    #[test]
    fn mycelium_front_crossing_starts_as_a_saved_tip_with_no_free_nodes() {
        let w = World::new(256, 32, 256, 256, Box::new(Terrace(false)));
        let (mut n, _) = two_arms(&w);
        let before = n.nodes.clone();
        assert!(n.cross_bud(None, None));
        assert_eq!(n.nodes, before);
        assert_eq!(n.field.as_ref().unwrap().laterals.len(), 1);
        n.restore_tips();
        let mut blob = Blob::new();
        n.save(&mut blob);
        let mut replay = Network::load(&mut Scan::new(&blob.v)).unwrap();
        assert_eq!(n, replay);
        for _ in 0..8 {
            let old = n.nodes.len();
            n.grow(&w, &[]);
            replay.grow(&w, &[]);
            assert_eq!(n, replay);
            assert!(n.nodes.len() <= old + n.cfg.growth_budget as usize);
            assert!(n.cargo().next().is_none());
        }
    }

    #[test]
    fn mycelium_front_crossing_starts_in_the_gap_and_can_reach_past_its_boundary() {
        let w = World::new(256, 32, 256, 256, Box::new(Terrace(false)));
        let (n, pair) = two_arms(&w);
        assert!(n.crossing_plan(&pair, |_| false).is_none());
        for index in 0..2 {
            let start = n.nodes[pair[index] as usize].at;
            let (id, bearing, dest) = n.crossing_plan(&pair, |at| at == start).unwrap();
            assert_eq!(id, pair[index]);
            assert_eq!(dest, n.nodes[pair[1 - index] as usize].at);
            let f = n.field.as_ref().unwrap();
            assert!(f.sensor(ROOT, start).contains(dest));
            let mut trial = f.clone();
            trial.lateral(id, bearing, 1);
            let mut tip = trial.laterals[0];
            let mut improved = false;
            for phase in 0..32 {
                tip.phase = phase;
                let old = tip.drift(ROOT, start, dest, f.tuning);
                tip.align_to_arm(ROOT, start, dest, f.tuning);
                let new = tip.drift(ROOT, start, dest, f.tuning);
                assert!(new <= old);
                improved |= new < old;
            }
            assert!(improved);
        }
    }
}
