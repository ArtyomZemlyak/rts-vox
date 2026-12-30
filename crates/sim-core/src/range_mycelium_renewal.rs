//! Old tissue can go quiet while the original outward wave is still
//! branching. Redirect a normal bud into that gap. No persistent timer,
//! world survey, additional growing slot or change to a leading tip.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Gap {
    from: u32,
    to: u32,
}

impl Gap {
    pub(super) fn contains(self, root: Cell, at: Cell) -> bool {
        let d = distance(root, at);
        self.from < d && d <= self.to
    }
}

impl Network {
    pub(super) fn renewal_gap(&self, limit: usize) -> Option<Gap> {
        let f = self.field.as_ref()?;
        let g = f.tuning;
        let core = f.inner_radius();
        let half = 5 * f.reach;
        let fork = 10 * u32::from(g.fork_interval);
        let smell = 10 * u32::from(g.smell);
        // A compact field does not have two distinct generations of
        // interior growth. Leave its whole fan to the normal scheduler.
        if self.cfg.growth_budget < 2 * LEADERS as u32
            || self.turn < u32::from(g.idle_ticks)
            || core <= smell + fork
            || half <= core + fork
        {
            return None;
        }

        // The primary advance can afford a returning offshoot once a
        // substantial share of the queue is already beyond this area.
        // Count only existing, connected growth points, never deposits.
        let root = self.root();
        let (mut central, mut middle, mut far) = (0usize, 0usize, 0usize);
        for tip in f.tips() {
            let n = &self.nodes[tip.id as usize];
            if !n.connected {
                continue;
            }
            let d = distance(root, n.at);
            if d <= core {
                central += 1;
            } else if d <= half {
                middle += 1;
            } else if d > half + fork
                && (self.nodes.len() < self.cfg.max_nodes as usize || tip.depth > 0)
            {
                // Only lateral work can yield this opportunity. On a
                // full graph, primary leaders on their own say nothing
                // about whether the outer canopy is already populated.
                far += 1;
            }
        }
        let stride = usize::from(g.side_stride);
        let belt = (limit / stride).max(1);
        if far < belt {
            return None;
        }
        // Compare relative deficits. Existing stems and their ordinary
        // offspring count equally. No slot is reserved if growth fails.
        let centre = (2 * belt / stride).min(limit / 4).max(1);
        if middle < belt && middle * centre <= central * belt {
            Some(Gap {
                from: core,
                to: half,
            })
        } else if central < centre {
            Some(Gap {
                from: smell,
                to: core,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::Generator;

    const ROOT: Cell = [64, 4, 64];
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

    fn wave(w: &World) -> (Network, usize) {
        let mut n = Network::foraging(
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
            440,
        )
        .unwrap();
        let ground = Surface::new(w, None, &n);
        for x in 1..=300 {
            n.append(ground, [ROOT[0] + x, 4, ROOT[2]], n.nodes.len() as Id);
        }
        let f = n.field.as_mut().unwrap();
        let limit = f.fan_limit(n.cfg.growth_budget);
        f.leaders.truncate(1);
        f.leaders[0].id = 300;
        for i in 0..limit {
            f.lateral(250 + i as Id, 6, 1);
            let t = f.laterals.back_mut().unwrap();
            t.age = t.span - 1;
        }
        let interval = u32::from(f.tuning.bud_ticks);
        let cycle = interval * u32::from(f.tuning.side_stride);
        n.turn = u32::from(f.tuning.idle_ticks).div_ceil(cycle) * cycle + 2 * interval;
        n.restore_tips();
        (n, limit)
    }

    #[test]
    fn mycelium_renewal_spent_wave_reseeds_the_empty_middle_then_the_core() {
        let w = World::new(512, 32, 128, 256, Box::new(Plain));
        let (mut n, limit) = wave(&w);
        let before = n.nodes.clone();
        let f = n.field.as_ref().unwrap();
        assert!(!f.returning(n.cfg.growth_budget));
        assert!(!n.focus_due());
        let mid = n.renewal_gap(limit).unwrap();
        assert_eq!(mid.from, f.inner_radius());
        let leader = f.leaders[0];
        n.bud(limit, false, None);
        let f = n.field.as_ref().unwrap();
        assert_eq!(n.nodes, before);
        assert_eq!(f.leaders[0], leader);
        assert_eq!(f.laterals.len(), limit);
        let t = f.laterals.back().unwrap();
        assert!(mid.contains(ROOT, n.nodes[t.id as usize].at));
        assert_eq!((t.age, t.depth), (0, 1));
        assert_eq!(n.renewal_gap(limit).unwrap().to, mid.from);
        assert!(n.routes.is_empty() && n.packets.is_empty() && n.request().is_none());

        n.restore_tips();
        let mut data = Blob::new();
        n.save(&mut data);
        let mut copy = Network::load(&mut Scan::new(&data.v)).unwrap();
        for _ in 0..6 {
            let old = n.nodes.len();
            n.grow(&w, &[]);
            copy.grow(&w, &[]);
            assert_eq!(n, copy);
            assert!(n.nodes.len() <= old + n.cfg.growth_budget as usize);
        }
    }

    #[test]
    fn mycelium_renewal_respects_the_marker_and_loses_the_cut_wave() {
        let w = World::new(512, 32, 128, 256, Box::new(Plain));
        let (mut n, limit) = wave(&w);
        n.turn -= u32::from(n.field.as_ref().unwrap().tuning.bud_ticks) * 2;
        assert!(n.focus_due());
        let mut ordinary = n.clone();
        let point = [440, 100];
        n.bud(limit, false, Some(point));
        let release = ordinary
            .field
            .as_ref()
            .unwrap()
            .laterals
            .iter()
            .enumerate()
            .max_by_key(|(_, t)| (u32::from(t.age) * 256 / u32::from(t.span), Reverse(t.id)))
            .map(|(i, _)| i);
        ordinary.direct_bud(point, release);
        assert_eq!(n, ordinary);
        n.restore_tips();
        assert!(n.cut([ROOT[0] + 230, 4, ROOT[2]]));
        assert!(n.renewal_gap(limit).is_none());
        let (mut fresh, _) = wave(&w);
        fresh.turn = 0;
        assert!(fresh.renewal_gap(limit).is_none());
    }

    #[test]
    fn mycelium_renewal_full_field_does_not_trade_the_last_daughter_for_a_stem() {
        let w = World::new(512, 32, 128, 256, Box::new(Plain));
        let (mut n, limit) = wave(&w);
        n.cfg.max_nodes = n.nodes.len() as u32;
        let f = n.field.as_mut().unwrap();
        f.laterals.truncate(limit / 2);
        for t in &mut f.laterals {
            t.age = t.span * 3 / 4;
        }
        f.lateral(280, 15, 2);
        let last = f.laterals.back_mut().unwrap();
        last.age = last.span - 1;
        let daughter = *last;
        n.restore_tips();
        let old = n.nodes.clone();
        n.bud(limit, true, Some([420, 100]));
        let f = n.field.as_ref().unwrap();
        assert!(f.laterals.contains(&daughter));
        assert_eq!(f.laterals.len(), limit / 2 + 1);
        assert_eq!(f.laterals.back().unwrap().age, 0);
        assert_eq!(f.laterals.back().unwrap().depth, 1);
        assert_eq!(n.nodes, old);
    }

    #[test]
    fn mycelium_renewal_counts_free_outer_fans_separately_from_primary_leaders() {
        let w = World::new(512, 32, 128, 256, Box::new(Plain));
        let (mut n, limit) = wave(&w);
        n.cfg.max_nodes = n.nodes.len() as u32;
        let f = n.field.as_mut().unwrap();
        let belt = limit / usize::from(f.tuning.side_stride);
        f.laterals.truncate(belt - 1);
        n.restore_tips();
        assert!(n.renewal_gap(limit).is_none());
        n.field.as_mut().unwrap().lateral(279, 5, 2);
        n.restore_tips();
        assert!(n.renewal_gap(limit).is_some());
    }

    #[test]
    fn mycelium_renewal_recycles_a_stale_blind_arm_before_a_fresh_fork() {
        let w = World::new(512, 32, 128, 256, Box::new(Plain));
        let (mut n, _) = wave(&w);
        let ground = Surface::new(&w, None, &n);
        for x in 1..=10 {
            n.append(ground, [ROOT[0] - x, 4, ROOT[2]], n.nodes.len() as Id);
        }
        let f = n.field.as_mut().unwrap();
        f.leaders.clear();
        f.laterals.clear();
        let grace = f.tuning.idle_ticks / f.tuning.side_stride;
        n.nodes[299].idle = grace;
        n.nodes[300].idle = grace;
        n.cfg.max_nodes = n.nodes.len() as u32;
        n.cfg.growth_budget = 2;
        n.restore_tips();
        n.retire(&[], &[]);
        assert!(n.nodes[310].live && n.nodes[310].connected);
        assert!(!n.nodes[300].live && !n.nodes[299].live);
        assert!(n.nodes[298].live);
        assert_eq!(n.nodes.iter().filter(|v| !v.live).count(), 2);
    }
}
