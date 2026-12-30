//! Interior renewal uses only the colony's own living graph. A backup is
//! already present and unpowered. A bud is still only a tip in the queue.
use super::*;

impl Field {
    pub(super) fn inner_radius(&self) -> u32 {
        // Distance() is in tenths of a cell. Follow the reach of a primary
        // and its offspring but leave at least the outer half to discovery.
        (30 * u32::from(self.tuning.frond)).min(5 * self.reach)
    }
}

impl Network {
    pub(super) fn inner_lull(&self, limit: usize) -> bool {
        let Some(f) = self.field.as_ref() else {
            return false;
        };
        let g = f.tuning;
        if self.cfg.growth_budget < 2 * LEADERS as u32
            || self.turn < u32::from(g.idle_ticks)
            || (self.turn / u32::from(g.bud_ticks)) % u32::from(g.side_stride) != 0
            || f.inner_radius() <= 10 * u32::from(g.smell + g.fork_interval)
        {
            return false;
        }
        let radius = f.inner_radius();
        let stride = usize::from(g.side_stride);
        let target = (limit / (stride * stride)).max(1);
        let mut inner = 0;
        let mut outer = false;
        for t in f.tips() {
            let d = distance(self.root(), self.nodes[t.id as usize].at);
            if d <= radius {
                inner += 1;
                if inner >= target {
                    return false;
                }
            }
            outer |= d > radius + radius / 2;
        }
        // No freight check. After exhausting a deposit or losing a vein,
        // an existing inner scout may restart the search just as cheaply.
        outer
    }

    /// Keep an existing arc only when its two ends reach genuinely
    /// separated working paths. Do not reset idle, pin a tip, add an edge
    /// or grant strength. Each pass must earn this preference anew.
    pub(super) fn backup_paths(
        &self,
        joints: &mut [(u32, Cell, usize)],
        keep: &mut [bool],
        mut allowance: usize,
    ) {
        let g = self.field.as_ref().unwrap().tuning;
        let stride = usize::from(g.side_stride);
        let frond = usize::from(g.frond);
        // A scan ordered only by root cost runs out of work on the
        // tiny triangles of the first few metres. Keep a near share,
        // then sample the rest by a stable mix of physical coordinates.
        // Slot reuse, RNG state and wall time cannot move a candidate.
        let mut checks = (self.cfg.growth_budget as usize).min(LATERALS);
        let near = checks / stride;
        if joints.len() > near {
            joints.select_nth_unstable(near);
        }
        let count = (checks * 4).min(joints.len());
        if joints.len() > count {
            joints[near..].select_nth_unstable_by_key(count - near, |&(_, at, i)| {
                let [a, b, c] = at.map(|x| x as u32);
                let bucket = a.wrapping_mul(73_856_093)
                    ^ b.wrapping_mul(19_349_663)
                    ^ c.wrapping_mul(83_492_791);
                (bucket, at, i)
            });
        }
        let joints = &mut joints[..count];
        joints.sort_unstable();
        let mut screens = checks * NEIGHBOURS.len();
        let short = g.frond.min(NEIGHBOURS.len() as u16);
        let mut arc = Vec::new();
        'joint: for &(_, _, i) in joints.iter() {
            if keep[i] {
                continue;
            }
            let n = &self.nodes[i];
            for &link in &n.links {
                let j = link as usize;
                let other = &self.nodes[j];
                if Some(link) == n.parent
                    || other.parent == n.parent
                    || other.parent == Some(i as Id)
                    || !other.connected
                {
                    continue;
                }
                if allowance == 0 || checks == 0 || screens == 0 {
                    break 'joint;
                }
                screens -= 1;
                if !self.spans_gap(i, j, short) {
                    continue;
                }
                checks -= 1;
                if !self.spans_gap(i, j, g.frond) {
                    continue;
                }
                let mark = |mut k: usize, arc: &mut Vec<usize>| -> Option<usize> {
                    for _ in 0..=frond * 3 {
                        let v = &self.nodes[k];
                        // A real supply line or the already funded trunk
                        // of a living fan is an anchor. The latter has
                        // just had idle reset by retire. An idle bypass
                        // cannot recursively sponsor its neighbours.
                        if keep[k] && (k == 0 || (!v.scout && v.strength > 1) || v.idle == 0) {
                            return Some(k);
                        }
                        if !keep[k] {
                            if arc.len() >= allowance.min(frond * stride) {
                                return None;
                            }
                            arc.push(k);
                        }
                        k = v.parent? as usize;
                    }
                    None
                };
                arc.clear();
                let Some(a) = mark(i, &mut arc) else { continue };
                let Some(b) = mark(j, &mut arc) else { continue };
                if !self.spans_gap(a, b, g.frond) {
                    continue;
                }
                for &k in &arc {
                    keep[k] = true;
                }
                allowance -= arc.len();
                continue 'joint;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::Generator;

    const ROOT: Cell = [128, 4, 128];

    struct Plain;
    impl Generator for Plain {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            if y < 4 {
                2
            } else {
                0
            }
        }
    }

    fn net() -> Network {
        Network::foraging(
            ROOT,
            Config {
                max_nodes: 512,
                growth_budget: 24,
                search_budget: 384,
                packet_limit: 8,
                hops_per_tick: 4,
                reinforcement: 96,
                decay: 1,
            },
            112,
        )
        .unwrap()
    }

    fn bridge(w: &World) -> Network {
        let mut n = net();
        let ground = Surface::new(w, None, &n);
        let timeout = n.field.as_ref().unwrap().tuning.idle_ticks;
        for side in [-1, 1] {
            for x in 1..=10 {
                n.append(ground, [128 + side * x, 4, 128], n.nodes.len() as Id);
            }
            for z in 1..=50 {
                n.append(ground, [128 + side * 10, 4, 128 + z], n.nodes.len() as Id);
            }
        }
        for v in n.nodes.iter_mut().skip(1) {
            v.scout = false;
            v.strength = n.cfg.reinforcement;
        }
        for x in -9..=9 {
            n.append(ground, [128 + x, 4, 178], n.nodes.len() as Id);
            n.nodes.last_mut().unwrap().idle = timeout;
        }
        n.packets.push_back(Packet {
            id: n.index[&[138, 4, 178]],
            material: 17,
            amount: 420,
        });
        n.reconnect();
        n.restore_tips();
        n
    }

    #[test]
    fn mycelium_lace_pays_for_a_detour_that_survives_one_physical_cut() {
        let w = World::new(256, 32, 256, 256, Box::new(Plain));
        let mut n = bridge(&w);
        let mut control = n.clone();
        control.packets.clear();
        let tip = n.index[&[118, 4, 178]] as usize;
        let joint = n.index[&[128, 4, 178]] as usize;
        for _ in 0..4 {
            n.retire(&[], &[]);
            control.retire(&[], &[]);
        }
        assert!(n.nodes[joint].live && n.nodes[joint].scout);
        assert_eq!(n.nodes[joint].strength, 1);
        assert!(!control.nodes[joint].live);
        let mut blob = Blob::new();
        n.save(&mut blob);
        let mut recovered = Network::load(&mut Scan::new(&blob.v)).unwrap();
        n.retire(&[], &[]);
        recovered.retire(&[], &[]);
        assert_eq!(n, recovered);
        for network in [&mut n, &mut control] {
            assert!(network.cut([118, 4, 155]));
        }
        assert!(n.nodes[tip].connected);
        assert!(!control.nodes[tip].connected);
        assert!(n.cut([128, 4, 178]));
        assert!(!n.nodes[tip].connected);
    }

    #[test]
    fn mycelium_lace_spends_no_partial_allowance_on_an_unfinished_bypass() {
        let w = World::new(256, 32, 256, 256, Box::new(Plain));
        let n = bridge(&w);
        let mut keep: Vec<bool> = n.nodes.iter().map(|v| !v.scout).collect();
        let old = keep.clone();
        let i = n.index[&[128, 4, 178]] as usize;
        n.backup_paths(&mut [(0, [0; 3], i)], &mut keep, 2);
        assert_eq!(old, keep);
    }

    #[test]
    fn mycelium_lace_inner_bud_returns_after_depletion_without_a_target_or_an_extra_step() {
        let w = World::new(256, 32, 256, 256, Box::new(Plain));
        let mut n = net();
        let ground = Surface::new(&w, None, &n);
        for i in 1..=100 {
            n.append(ground, [128 + i, 4, 128], n.nodes.len() as Id);
        }
        let f = n.field.as_mut().unwrap();
        f.leaders.truncate(1);
        f.leaders[0].id = 100;
        let period = u32::from(f.tuning.bud_ticks) * u32::from(f.tuning.side_stride);
        n.turn = u32::from(f.tuning.idle_ticks).div_ceil(period) * period;
        let limit = f.fan_limit(n.cfg.growth_budget);
        n.restore_tips();
        assert!(n.inner_lull(limit));
        let before = n.nodes.clone();
        n.bud(limit, false, None);
        assert_eq!(n.nodes, before);
        let f = n.field.as_ref().unwrap();
        assert_eq!(f.laterals.len(), 1);
        let at = n.nodes[f.laterals[0].id as usize].at;
        assert!(distance(at, ROOT) <= f.inner_radius());
        assert_eq!(f.leaders[0].id, 100);
        assert!(n.offer.is_none() && n.packets.is_empty());
        n.restore_tips();
        let mut blob = Blob::new();
        n.save(&mut blob);
        let mut replay = Network::load(&mut Scan::new(&blob.v)).unwrap();
        n.grow(&w, &[]);
        replay.grow(&w, &[]);
        assert_eq!(n, replay);
        assert!(n.nodes.len() <= before.len() + n.cfg.growth_budget as usize);
    }

    #[test]
    fn mycelium_lace_can_back_a_funded_explorer_without_promoting_it_to_a_carrier() {
        let w = World::new(256, 32, 256, 256, Box::new(Plain));
        let mut n = bridge(&w);
        let far = n.index[&[118, 4, 178]];
        let joint = n.index[&[128, 4, 178]] as usize;
        // Only the opposite arm carries cargo. A living scouting tip
        // keeps this shoulder, but has never been paid for transport.
        for v in n.nodes.iter_mut().skip(1).filter(|v| v.at[0] < 128) {
            v.scout = true;
            v.strength = 1;
        }
        n.field.as_mut().unwrap().lateral(far, 6, 1);
        n.restore_tips();
        let mut copy = n.clone();
        copy.field.as_mut().unwrap().laterals.clear();
        copy.restore_tips();
        for _ in 0..3 {
            n.retire(&[], &[]);
            copy.retire(&[], &[]);
        }
        assert!(n.nodes[joint].live && n.nodes[joint].scout);
        assert_eq!(n.nodes[joint].strength, 1);
        assert!(!copy.nodes[joint].live);
        assert!(n.cut([118, 4, 155]));
        assert!(n.nodes[far as usize].connected);
        assert!(n.cut([128, 4, 178]));
        assert!(!n.nodes[far as usize].connected);
    }
}
