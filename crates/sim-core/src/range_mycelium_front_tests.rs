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

#[test]
fn mycelium_front_secondary_arm_extends_only_after_the_first_wave() {
    let mut field = Field::new(ROOT, 124);
    let mut first = field.leaders[0];
    first.depth = 1;
    first.span = field.tuning.frond;
    first.fork = field.tuning.fork_interval;
    first.age = first.fork;
    first.bearing = 5;
    let mut second = first;
    assert!(!field.returning(48));
    let mut broad = field.clone();
    broad.sweep = (LEADERS / 2) as u32;
    assert!(!broad.returning(1));
    assert!(broad.returning(48));
    field.sprout(&mut first, LATERALS, false);
    broad.sprout(&mut second, LATERALS, true);
    assert_eq!(first, second);
    let a = field.laterals[0];
    let b = broad.laterals[0];
    assert_eq!(a.depth, 2);
    assert_eq!(a.bearing, b.bearing);
    assert_eq!(a.id, b.id);
    assert_eq!(a.span + broad.tuning.frond / 2, b.span);
    assert!(b.span <= 2 * broad.tuning.frond);
    assert_eq!(b.age, 0);
}

#[test]
fn mycelium_front_shared_stems_survive_pressure_and_keep_replay_order() {
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let mut n = Network::foraging(
        ROOT,
        Config {
            max_nodes: 141,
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
    let ground = Surface::new(&w, None, &n);
    let mut tips = Vec::new();
    for (dx, dz, length) in [(1, 0, 104), (-1, 0, 12), (0, 1, 12), (0, -1, 12)] {
        for step in 1..=length {
            n.append(
                ground,
                [ROOT[0] + dx * step, 4, ROOT[2] + dz * step],
                n.nodes.len() as Id,
            );
        }
        tips.push(n.nodes.len() as Id - 1);
    }
    let f = n.field.as_mut().unwrap();
    let template = f.leaders[0];
    f.leaders.clear();
    f.sweep = (LEADERS / 2) as u32;
    for &id in &tips {
        f.laterals.push_back(Tip {
            id,
            depth: 1,
            span: 24,
            ..template
        });
    }
    n.retire(&[], &[]);
    n.restore_tips();
    let queued: Vec<_> = n
        .field
        .as_ref()
        .unwrap()
        .laterals
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(&queued[..], &tips[1..]);
    assert!(n.nodes.iter().all(|q| !q.live || q.connected));
    let mut bytes = Blob::new();
    n.save(&mut bytes);
    let mut replay = Network::load(&mut Scan::new(&bytes.v)).unwrap();
    assert_eq!(n, replay);
    for _ in 0..12 {
        n.grow(&w, &[]);
        replay.grow(&w, &[]);
        assert_eq!(n, replay);
        assert!(n.cargo().next().is_none() && n.delivery().is_none());
    }
}

fn loop_and_twigs(twigs: bool) -> Network {
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let mut n = Network::foraging(
        ROOT,
        Config {
            max_nodes: if twigs { 255 } else { 80 },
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
    let ground = Surface::new(&w, None, &n);
    let mut add = |x, z| {
        n.append(ground, [ROOT[0] + x, 4, ROOT[2] + z], n.nodes.len() as Id);
    };
    for side in [-1, 1] {
        for i in 1..=8 {
            add(side * i, 0);
        }
        for i in 1..=24 {
            add(side * 8, i);
        }
        for i in (0..8).rev() {
            if side < 0 || i > 0 {
                add(side * i, 24);
            }
        }
    }
    if twigs {
        for i in 1..=100 {
            add(0, -i);
            if i % 4 == 0 {
                for x in 1..=3 {
                    add(x, -i);
                }
            }
        }
    }
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    let f = n.field.as_mut().unwrap();
    f.leaders.clear();
    f.sweep = (LEADERS / 2) as u32;
    // Make this joint the oldest leaf so an ordinary age-only policy
    // would remove it even if ample blind ends were available.
    n.nodes[40].idle = f.tuning.idle_ticks / f.tuning.side_stride - 2;
    n.restore_tips();
    n
}

#[test]
fn mycelium_front_defers_only_real_loops_while_other_leaves_can_pay() {
    let mut n = loop_and_twigs(true);
    assert!(n.nodes[40].links.contains(&79));
    assert!(n.spans_gap(40, 79, 44));
    assert!(!n.spans_gap(7, 9, 44));
    let mut old = n.clone();
    old.nodes[40].idle += 2;
    old.retire(&[], &[]);
    assert!(!old.nodes[40].live);
    n.retire(&[], &[]);
    assert_eq!(n.nodes.iter().filter(|q| !q.live).count(), 24);
    assert!(n.nodes[40].live && n.nodes[79].live);
    assert!(n.cut(n.nodes[40].at));
    assert!(!n.nodes[40].live && !n.nodes[79].links.contains(&40));
    let mut alone = loop_and_twigs(false);
    alone.retire(&[], &[]);
    assert!(!alone.nodes[40].live);
}

#[test]
fn mycelium_front_blocked_packet_yields_until_the_next_real_repair() {
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let mut n = Network::foraging(
        ROOT,
        Config {
            max_nodes: 128,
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
    let ground = Surface::new(&w, None, &n);
    for i in 1..=10 {
        n.append(ground, [128 + i, 4, 128], n.nodes.len() as Id);
    }
    for i in 1..=10 {
        n.append(ground, [138, 4, 128 + i], n.nodes.len() as Id);
    }
    n.append(ground, [129, 4, 129], n.nodes.len() as Id);
    for i in 1..=6 {
        n.append(ground, [128 - i, 4, 128], n.nodes.len() as Id);
    }
    let site = [122, 4, 128];
    let stranded = n.index[&site];
    assert!(n.cut([125, 4, 128]));
    assert!(n.nodes[stranded as usize].live && !n.nodes[stranded as usize].connected);
    n.packets.push_back(Packet { id: stranded, material: 17, amount: 420 });
    n.blocked.insert(site);
    let graft = Graft {
        base: 0,
        tip: n.index[&[129, 4, 129]],
        end: n.index[&[138, 4, 138]],
    };
    n.field.as_mut().unwrap().graft = Some(graft);
    n.turn = 31;
    n.restore_tips();
    let mut ready = n.clone();
    ready.blocked.clear();
    ready.retire(&[], &[]);
    assert!(ready.field.as_ref().unwrap().graft.is_none());
    n.retire(&[], &[]);
    assert_eq!(n.field.as_ref().unwrap().graft, Some(graft));
    assert_eq!(n.packets[0].id, stranded);
    let mut cut = n.clone();
    assert!(cut.cut([129, 4, 129]));
    assert!(cut.field.as_ref().unwrap().graft.is_none());
    n.turn = 32;
    n.retire(&[], &[]);
    assert!(n.field.as_ref().unwrap().graft.is_none());
    assert_eq!(n.packets[0].amount, 420);
}

#[test]
fn mycelium_front_wall_escape_steers_only_a_stalled_unpaid_leader() {
    struct Edge(bool, bool);
    impl Generator for Edge {
        fn material(&self, _: u32, y: u32, z: u32) -> u16 {
            if y < 4 || (y < 8 && ((self.0 && z < 128) || (self.1 && z > 128))) {
                2
            } else {
                0
            }
        }
    }
    let wall = World::new(256, 32, 256, 256, Box::new(Edge(true, false)));
    let plain = World::new(256, 32, 256, 256, Box::new(Edge(false, false)));
    let slot = World::new(256, 32, 256, 256, Box::new(Edge(true, true)));
    let mut net = Network::foraging(
        ROOT,
        Config {
            max_nodes: 65,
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
    let surface = Surface::new(&wall, None, &net);
    for i in 1..=64 {
        net.append(surface, [128 + i, 4, 128], i as Id);
    }
    let field = net.field.as_ref().unwrap();
    let age = field.tuning.frond.div_ceil(field.tuning.fork_interval) * field.tuning.fork_interval;
    let tip = Tip {
        id: 64, depth: 0, age, error: -64, bearing: 21, phase: 0,
        ..field.leaders[0]
    };
    for w in [&plain, &slot] {
        let mut stopped = tip;
        net.leave_wall(Surface::new(w, None, &net), &mut stopped);
        assert_eq!(stopped, tip);
    }
    let mut guided = surface;
    guided.focus = Some([196, 128]);
    for (s, mut before) in [
        (guided, tip),
        (surface, Tip { depth: 1, ..tip }),
        (surface, Tip { error: -63, ..tip }),
        (surface, Tip { error: 64, ..tip }),
    ] {
        let old = before;
        net.leave_wall(s, &mut before);
        assert_eq!(old, before);
    }
    let mut turned = tip;
    net.leave_wall(surface, &mut turned);
    assert_eq!(turned.error, 0);
    assert_eq!(turned.age, tip.age);
    assert_eq!(turned.phase, tip.phase);
    let slots = Vacancies::for_pass(&net);
    let (q, _) = net.sense(surface, turned, &slots).unwrap();
    assert!(q[2] > 128 && q[0] >= 192);
    assert!(surface.supported(q) && surface.clear(net.nodes[64].at, q));
    assert_eq!(net.nodes.len(), 65);
    net.nodes[60].scout = false;
    let mut paid = tip;
    net.leave_wall(surface, &mut paid);
    assert_eq!(paid, tip);
    net.nodes[60].scout = true;
    net.cfg.max_nodes += 1;
    let mut young = tip;
    net.leave_wall(surface, &mut young);
    assert_eq!(young, tip);

    // A populated canopy can shed the wall well before slot pressure.
    // It still respects a player focus and cannot lay an unpaid link.
    for id in 1..=LEADERS as Id {
        net.field.as_mut().unwrap().lateral(id, 6, 1);
    }
    net.leave_wall(guided, &mut young);
    assert_eq!(young, tip);
    net.leave_wall(surface, &mut young);
    assert_eq!(young, turned);
    assert_eq!(net.nodes.len(), 65);
}

#[test]
fn mycelium_front_bare_shoulder_follows_real_transport_and_stops_at_a_fork() {
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let mut n = Network::foraging(
        ROOT,
        Config {
            max_nodes: 128,
            growth_budget: 24,
            search_budget: 384,
            packet_limit: 8,
            hops_per_tick: 96,
            reinforcement: 96,
            decay: 1,
        },
        124,
    ).unwrap();
    let ground = Surface::new(&w, None, &n);
    for x in 1..=96 {
        n.append(ground, [ROOT[0] + x, ROOT[1], ROOT[2]], x as Id);
    }
    n.reconnect();
    let score = |n: &Network, i| Network::bare_shoulder(&n.nodes, i, n.cfg.reinforcement, 14);
    assert_eq!(score(&n, 48), 0);
    n.packets.push_back(Packet { id: 96, material: 17, amount: 420 });
    n.transfer();
    assert_eq!(n.delivery(), Some((17, 420)));
    assert!(n.accept(420));
    assert_eq!(score(&n, 48), 14);
    assert_eq!(score(&n, 94), 1);

    // A single physical side step attaches to x=47,48,49. This applies
    // immediately even though the new strand has not carried any ore.
    let at = [ROOT[0] + 48, ROOT[1], ROOT[2] + 1];
    n.append(ground, at, 97);
    n.reconnect();
    assert_eq!(score(&n, 48), 0);
    assert_eq!(score(&n, 42), 4);
    assert!(score(&n, 24) > score(&n, 42));
    assert!(score(&n, 72) > score(&n, 54));
    assert!(n.cut(at));
    assert_eq!(score(&n, 48), 14);
    assert!(n.cut([ROOT[0] + 40, ROOT[1], ROOT[2]]));
    assert_eq!(score(&n, 48), 0);
    assert_eq!(score(&n, 38), 0);
    assert!(n.cargo().next().is_none());
}

#[test]
fn mycelium_front_fork_opens_away_from_a_nearby_tip_without_growing_a_cell() {
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let mut n = Network::foraging(
        ROOT,
        Config {
            max_nodes: 512,
            growth_budget: 48,
            search_budget: 384,
            packet_limit: 8,
            hops_per_tick: 4,
            reinforcement: 96,
            decay: 1,
        },
        124,
    ).unwrap();
    let ground = Surface::new(&w, None, &n);
    for dz in 1..=20 {
        n.append(ground, [128, 4, 128 + dz], dz as Id);
    }
    n.reconnect();
    let f = n.field.as_mut().unwrap();
    let stem = f.leaders[0];
    f.leaders.clear();
    f.lateral(stem.id, 6, 1);
    f.laterals[0].span = 20;
    f.laterals[0].fork = 8;
    let child = f.laterals[0];
    // Equal free space preserves the original roll.
    f.fan_side(stem, &n.nodes, ground);
    assert_eq!(f.laterals[0], child);
    f.leaders.push_back(Tip { id: 20, ..stem });
    let before = n.nodes.clone();
    let rng = f.rng;
    f.fan_side(stem, &n.nodes, ground);
    assert_eq!(f.laterals[0], Tip { bearing: 18, ..child });
    assert_eq!(f.rng, rng);
    assert_eq!(before, n.nodes);
}

#[test]
fn mycelium_front_broad_fans_pay_each_step_and_resume_before_first_contact() {
    struct Hidden;
    impl Generator for Hidden {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if [x,y,z] == [243,3,243] { 17 } else if y < 4 { 2 } else { 0 }
        }
    }
    let w = World::new(256, 32, 256, 256, Box::new(Plain));
    let other = World::new(256, 32, 256, 256, Box::new(Hidden));
    let mut g = Growth::stock();
    g.range_limit = g.smell;
    let mut n = Network::foraging_with_growth(
        ROOT,
        Config {
            max_nodes: 4096,
            growth_budget: 72,
            search_budget: 384,
            packet_limit: 8,
            hops_per_tick: 4,
            reinforcement: 96,
            decay: 1,
        },
        180, g,
    ).unwrap();
    let mut twin = n.clone();
    for _ in 0..16 {
        let len = n.nodes.len();
        n.grow(&w, &[]);
        twin.grow(&other, &[[243,3,243]]);
        assert_eq!(n, twin);
        assert!(n.nodes.len() <= len + 72 && n.request().is_none());
    }
    let mut b = Blob::new();
    n.save(&mut b);
    let mut s = Scan::new(&b.v);
    twin = Network::load(&mut s).unwrap();
    assert_eq!(s.left(), 0);
    let mut broad = false;
    for _ in 0..32 {
        let len = n.nodes.len();
        n.grow(&w, &[]);
        twin.grow(&w, &[]);
        assert_eq!(n, twin);
        assert!(n.nodes.len() <= len + 72 && n.request().is_none());
        let f = n.field.as_ref().unwrap();
        broad |= f.laterals.len() >= LATERALS / 2;
    }
    assert!(broad && n.cargo().next().is_none());
    assert!(n.nodes.iter().skip(1).all(|v| v.scout && !v.flow && v.strength == 1));
}
