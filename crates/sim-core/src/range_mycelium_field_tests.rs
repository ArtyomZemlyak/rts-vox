//! Search and transport on the same graph, without a renderer or authored path.
use super::super::water::Water;
use super::*;
use voxel::{Edit, Generator};
const ROOT: Cell = [128, 4, 128];
const PATCHES: [Cell; 12] = [
    [214, 3, 128],
    [42, 3, 128],
    [128, 3, 42],
    [128, 3, 214],
    [205, 3, 172],
    [172, 3, 205],
    [84, 3, 205],
    [51, 3, 172],
    [51, 3, 84],
    [84, 3, 51],
    [172, 3, 51],
    [205, 3, 84],
];
struct Floor(Vec<Cell>);
impl Generator for Floor {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        if y > 3 {
            return 0;
        }
        if y == 3 && self.0.contains(&[x as i32, 3, z as i32]) {
            17
        } else {
            2
        }
    }
}
fn world(goals: &[Cell]) -> World {
    World::new(256, 32, 256, 256, Box::new(Floor(goals.to_vec())))
}
fn network() -> Network {
    Network::foraging(
        ROOT,
        Config {
            max_nodes: 4096,
            search_budget: 384,
            growth_budget: 18,
            packet_limit: 96,
            hops_per_tick: 8,
            reinforcement: 96,
            decay: 1,
        },
        124,
    )
    .unwrap()
}
fn saved(n: &Network) -> Vec<u8> {
    let mut b = Blob::new();
    n.save(&mut b);
    b.v
}
fn restore(n: &Network) -> Network {
    let bytes = saved(n);
    let mut s = Scan::new(&bytes);
    let other = Network::load(&mut s).expect("complete exploratory frontier");
    assert_eq!(s.left(), 0);
    assert_eq!(&other, n);
    other
}
#[test]
fn mycelium_remote_ore_cannot_bias_the_first_fans_or_their_loops() {
    let a = &PATCHES[..1];
    let b = &PATCHES[1..];
    let (wa, wb, empty) = (world(a), world(b), world(&[]));
    let (mut left, mut right, mut third) = (network(), network(), network());
    for _ in 0..16 {
        left.grow(&wa, a);
        right.grow(&wb, b);
        third.grow(&empty, &[]);
        assert_eq!(left, right);
        assert_eq!(left, third);
        assert!(left.routes.is_empty());
        assert!(left.request().is_none());
    }
    let mut children = vec![0usize; left.nodes.len()];
    for n in &left.nodes {
        if let Some(p) = n.parent {
            children[p as usize] += 1;
            assert!(n.scout && n.strength == 1 && n.live && n.connected);
        }
    }
    assert!(left.nodes.iter().filter(|n| n.front).count() >= 8);
    assert!(children.iter().skip(1).filter(|&&c| c > 1).count() >= 5);
    assert!(left.nodes.iter().map(|n| n.links.len()).sum::<usize>() > 2 * left.nodes.len());
    let mut twin = restore(&left);
    twin.grow(&wa, a);
    left.grow(&wa, a);
    assert_eq!(left, twin);
}

#[test]
fn mycelium_local_fans_find_distinct_veins_and_only_paid_edges_thicken() {
    for count in [1, 3, 10, 12] {
        let mut goals = PATCHES[..count].to_vec();
        let mut w = world(&goals);
        let mut n = network();
        let mut paid = 0;
        let mut lost = 0;
        let mut mined = 0;
        let mut strongest = 0;
        let mut simultaneous = 0;
        let mut replay = None;
        for t in 0..420 {
            let old = n.nodes.len();
            n.grow(&w, &goals);
            assert!(n.nodes.len() <= old + n.cfg.growth_budget as usize);
            if let Some(mut other) = replay.take() {
                goals.reverse();
                Network::grow(&mut other, &w, &goals);
                assert_eq!(n, other);
            }
            if let Some(p) = n.request() {
                let [x, y, z] = p.map(|v| v as u32);
                assert_eq!(w.material(x, y, z), 17);
                w.queue_edit(Edit::dig_if(x, y, z, 17));
                w.flush();
                assert_eq!(w.material(x, y, z), 0);
                goals.retain(|&g| g != p);
                assert!(n.resolve(p, 17, 420));
                mined += 420;
            }
            while let Some((_, _, amount)) = n.take_stranded() {
                lost += amount;
            }
            while let Some((_, amount)) = n.delivery() {
                assert!(n.accept(amount));
                paid += amount;
            }
            if t == 7 || t == 41 || t == 83 {
                replay = Some(restore(&n));
            }
            let mut flow = 0;
            for node in &n.nodes {
                if node.flow {
                    assert!(!node.scout && node.strength > n.cfg.reinforcement);
                    strongest = strongest.max(node.strength);
                    flow += 1;
                }
                if node.scout {
                    assert_eq!(node.strength, 1);
                }
            }
            simultaneous = simultaneous.max(flow);
            assert_eq!(mined, paid + lost + n.cargo().map(|p| p.2).sum::<u64>());
            if goals.is_empty() && paid == mined {
                break;
            }
        }
        assert_eq!(paid, 420 * count as u64, "missed {goals:?}, lost {lost}");
        assert!(strongest > n.cfg.reinforcement);
        if count > 1 {
            assert!(simultaneous > n.cfg.hops_per_tick);
        }
    }
}

#[test]
fn mycelium_water_removes_a_real_crossing_and_never_mints_a_second_packet() {
    let goal = [150, 3, 128];
    let w = world(&[goal]);
    let mut n = network();
    n.cfg.hops_per_tick = 1;
    let mut water = Water::new();
    for _ in 0..20 {
        n.grow_known(&w, Some(&water), &[goal], &[]);
        if n.request().is_some() {
            break;
        }
    }
    assert!(n.resolve(goal, 17, 420));
    let cut = [138, 4, 128];
    assert!(water.edit_volume(cut.map(|v| v as u32), true));
    n.grow_known(&w, Some(&water), &[], &[]);
    assert!(n.nodes.iter().all(|q| !q.live || q.at != cut));
    let mut twin = restore(&n);
    for _ in 0..60 {
        n.grow_known(&w, Some(&water), &[], &[]);
        twin.grow_known(&w, Some(&water), &[], &[]);
        assert_eq!(n, twin);
        if n.delivery().is_some() {
            break;
        }
    }
    assert_eq!(n.delivery(), Some((17, 420)));
    assert!(n.accept(420));
    assert!(n.cargo().next().is_none());
}

#[test]
fn mycelium_idle_scouts_retract_and_reuse_slots_under_a_tight_budget() {
    let w = world(&[]);
    let mut n = network();
    n.cfg.max_nodes = 160;
    let mut reused = false;
    for t in 0..72 {
        let prev: Vec<_> = n.nodes.iter().map(|q| q.at).collect();
        n.grow(&w, &[]);
        assert!(n.nodes.len() <= 160);
        reused |= n.nodes.iter().zip(&prev).any(|(q, p)| q.at != *p);
        assert!(n.nodes.iter().all(|q| !q.live || q.connected));
        if t % 9 == 0 {
            n = restore(&n);
        }
    }
    assert!(reused);
    assert_eq!(&saved(&n)[..4], b"MYC3");
    let mut bad = n.clone();
    bad.field.as_mut().unwrap().leaders.push_back(field::Tip {
        id: 0,
        bearing: field::BEARINGS,
        age: 0,
        span: 248,
        fork: 12,
        depth: 0,
        phase: 0,
        error: 0,
    });
    assert!(Network::load(&mut Scan::new(&saved(&bad))).is_none());
    let classic = Network::new(ROOT, n.config()).unwrap();
    assert_eq!(&saved(&classic)[..4], b"MYC1");
    restore(&classic);
}

#[test]
fn mycelium_angle_error_and_old_scout_stream_resume_without_reseeding_the_world() {
    let w = world(&[]);
    let mut n = network();
    for _ in 0..12 {
        n.grow(&w, &[]);
    }
    let f = n.field.as_mut().unwrap();
    assert!(f.leaders.iter().any(|t| t.error != 0));
    // Reproduce the original MYC2 frontier record with no phase/error.
    f.legacy = true;
    for t in f.leaders.iter_mut().chain(&mut f.laterals) {
        t.error = 0;
        t.phase = 0;
    }
    let bytes = saved(&n);
    assert_eq!(&bytes[..4], b"MYC2");
    let mut twin = restore(&n);
    assert_eq!(saved(&twin), bytes);
    for _ in 0..10 {
        n.grow(&w, &[]);
        twin.grow(&w, &[]);
        assert_eq!(n, twin);
    }
    assert_eq!(&saved(&n)[..4], b"MYC3");
    restore(&n);
    let f = n.field.as_mut().unwrap();
    f.leaders.front_mut().unwrap().error = 65;
    assert!(Network::load(&mut Scan::new(&saved(&n))).is_none());
}

#[test]
fn mycelium_saturated_active_trunks_keep_budding_away_from_the_root() {
    let mut goals: Vec<Cell> = (204..216)
        .flat_map(|x| (122..134).map(move |z| [x, 3, z]))
        .collect();
    let mut w = world(&goals);
    let mut n = network();
    n.cfg.max_nodes = 1536;
    let mut paid = 0;
    let mut mined = 0;
    let mut lost = 0;
    let mut buds = BTreeSet::new();
    let mut active = 0;
    let mut observed_ticks = 0;
    for t in 0..240 {
        let previous: Vec<_> = n
            .nodes
            .iter()
            .map(|q| (q.at, q.live, !q.scout && q.strength >= n.cfg.reinforcement))
            .collect();
        n.grow(&w, &goals);
        if let Some(p) = n.request() {
            let [x, y, z] = p.map(|a| a as u32);
            w.queue_edit(Edit::dig_if(x, y, z, 17));
            w.flush();
            assert_eq!(w.material(x, y, z), 0);
            assert!(n.resolve(p, 17, 420));
            mined += 420;
            goals.retain(|&g| g != p);
        }
        while let Some((_, _, amount)) = n.take_stranded() {
            lost += amount;
        }
        while let Some((_, q)) = n.delivery() {
            assert!(n.accept(q));
            paid += q;
        }
        assert_eq!(mined, paid + lost + n.cargo().map(|p| p.2).sum::<u64>());
        if t == 121 {
            n = restore(&n);
        }
        if t < 150 {
            continue;
        }
        assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
        observed_ticks += 1;
        active += n.nodes.iter().filter(|q| q.connected && q.front).count();
        for (i, q) in n.nodes.iter().enumerate() {
            if !q.scout || !q.connected || distance(ROOT, q.at) < 220 {
                continue;
            }
            if previous[i].0 == q.at && previous[i].1 {
                continue;
            }
            if let Some(parent) = q.parent {
                let j = parent as usize;
                if previous[j].2 && previous[j].0 == n.nodes[j].at {
                    buds.insert(n.nodes[j].at);
                }
            }
        }
    }
    assert!(paid > 0);
    assert!(
        active >= 8 * observed_ticks,
        "active tips {active} over {observed_ticks} ticks"
    );
    assert!(buds.len() >= 2, "renewed trunk origins {buds:?}");
    restore(&n);
}

// Count only forks whose *second* independent child has room to run.
// Immediate crosslinks on a one-cell-wide carrier must not pass this test.
fn distant_splits(n: &Network) -> (usize, usize) {
    let mut order: Vec<_> = n
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.connected)
        .map(|(i, _)| i)
        .collect();
    let costs = &n.field.as_ref().unwrap().costs;
    order.sort_unstable_by_key(|&i| (Reverse(costs[i]), key(n.nodes[i].at)));
    let mut longest = vec![[0u32; 2]; n.nodes.len()];
    let mut nested = vec![false; n.nodes.len()];
    let mut result = (0, 0);
    for i in order {
        let Some(parent) = n.nodes[i].parent else {
            continue;
        };
        let p = parent as usize;
        let [first, second] = longest[i];
        if second >= 20 && distance(n.root(), n.nodes[i].at) >= 1000 {
            result.0 += 1;
            if nested[i] {
                result.1 += 1;
            }
            nested[i] = true;
        }
        if nested[i] {
            nested[p] = true;
        }
        let [a, b] = longest[p];
        longest[p] = [a.max(first + 1), b.max(a.min(first + 1))];
    }
    result
}

#[test]
fn mycelium_long_forked_side_branches_cover_unfed_ground() {
    let w = World::new(640, 32, 640, 256, Box::new(Floor(Vec::new())));
    let mut n = Network::foraging(
        [320, 4, 320],
        Config {
            max_nodes: 8192,
            growth_budget: 48,
            ..network().config()
        },
        300,
    )
    .unwrap();
    let mut peaks = (0, 0);
    for t in 1..=216 {
        let old = n.nodes.len();
        n.grow(&w, &[]);
        assert!(n.nodes.len() <= old + 48);
        assert!(n.routes.is_empty() && n.request().is_none());
        if t == 90 {
            n = restore(&n);
        }
        if t >= 144 && t % 12 == 0 {
            let (forks, inner) = distant_splits(&n);
            peaks.0 = peaks.0.max(forks);
            peaks.1 = peaks.1.max(inner);
        }
    }
    assert!(
        peaks.0 >= 8 && peaks.1 >= 2,
        "long second arms and forks beyond them {peaks:?}"
    );
    restore(&n);
}

// Three physically grown arms. The two positive-X tips share a sector,
// while the opposing one is the sole sensor on its side of the field.
fn three_arms(w: &World) -> (Network, [Id; 3]) {
    let mut n = network();
    let ground = Surface::new(w, None, &n);
    let tips = [[1, 0], [1, 1], [-1, 0]].map(|[dx, dz]| {
        for step in 1..=20 {
            let at = [ROOT[0] + dx * step, ROOT[1], ROOT[2] + dz * step];
            assert!(ground.supported(at));
            n.append(ground, at, n.nodes.len() as Id);
        }
        (n.nodes.len() - 1) as Id
    });
    n.cfg.max_nodes = n.nodes.len() as u32;
    n.cfg.growth_budget = 3;
    let leaders = &mut n.field.as_mut().unwrap().leaders;
    leaders.truncate(tips.len());
    for (t, &id) in leaders.iter_mut().zip(tips.iter()) {
        t.id = id;
    }
    n.restore_tips();
    (n, tips)
}

#[test]
fn mycelium_pressure_keeps_the_lone_distant_sensor_across_queue_rotations() {
    let w = world(&[]);
    let (base, tips) = three_arms(&w);
    for rotation in 0..tips.len() {
        let mut n = base.clone();
        n.field.as_mut().unwrap().leaders.rotate_left(rotation);
        n.retire(&[], &[]);
        n.restore_tips();
        assert!(n.nodes[tips[2] as usize].front);
        assert!(tips[..2].iter().any(|&id| !n.nodes[id as usize].front));
        assert!(n.nodes.iter().all(|q| !q.live || q.connected));
        restore(&n);
    }
}

#[test]
fn mycelium_pressure_retracts_multiple_idle_ends_before_their_stems() {
    let w = world(&[]);
    let (mut n, tips) = three_arms(&w);
    n.field.as_mut().unwrap().leaders.clear();
    for node in &mut n.nodes[1..=tips[0] as usize] {
        node.idle = 8;
    }
    n.retire(&[], &[]);
    n.restore_tips();
    for id in tips {
        assert!(!n.nodes[id as usize].live);
        assert!(n.nodes[id as usize - 1].connected);
    }
    assert_eq!(n.nodes.iter().filter(|q| !q.live).count(), 3);
    restore(&n);
}

#[test]
fn mycelium_edge_restart_and_reused_slots_replay_from_myc3() {
    let w = world(&[]);
    let mut n = Network::foraging(
        [5, 4, 7],
        Config {
            max_nodes: 192,
            growth_budget: 12,
            ..network().config()
        },
        80,
    )
    .unwrap();
    for _ in 0..48 {
        n.grow(&w, &[]);
    }
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    assert_eq!(&saved(&n)[..4], b"MYC3");
    let mut twin = restore(&n);
    let sweep = n.field.as_ref().unwrap().sweep;
    let mut replaced = 0;
    for _ in 0..96 {
        let old: Vec<_> = n.nodes.iter().map(|q| q.at).collect();
        n.grow(&w, &[]);
        twin.grow(&w, &[]);
        assert_eq!(n, twin);
        for (i, q) in n.nodes.iter().enumerate().skip(1) {
            if q.live {
                assert!(q.scout && q.connected && q.strength == 1);
                assert!(q.at[0] > 0 && q.at[2] > 0);
                assert!(adjacent(q.at, n.nodes[q.parent.unwrap() as usize].at));
                replaced += usize::from(old[i] != q.at);
            }
        }
    }
    assert!(replaced >= n.nodes.len());
    assert!(n.field.as_ref().unwrap().sweep > sweep);
    restore(&n);
}

#[test]
fn mycelium_pressure_cannot_consume_one_idle_arm_in_a_single_pass() {
    let w = world(&[]);
    let (mut n, tips) = three_arms(&w);
    n.cfg.growth_budget = 20;
    let f = n.field.as_mut().unwrap();
    f.leaders.clear();
    let layers = usize::from(f.tuning.side_stride);
    n.retire(&[], &tips[1..]);
    n.restore_tips();
    assert_eq!(n.nodes.iter().filter(|q| !q.live).count(), layers);
    assert!(n.nodes[tips[0] as usize - layers].connected);
    assert!(tips[1..].iter().all(|&i| n.nodes[i as usize].connected));
    restore(&n);
}

#[test]
fn mycelium_paid_trunk_can_bud_even_when_every_side_slot_is_busy() {
    let w = world(&[]);
    let (mut n, tips) = three_arms(&w);
    for q in &mut n.nodes[(tips[1] + 1) as usize..] {
        q.scout = false;
        q.strength = n.cfg.reinforcement;
    }
    let f = n.field.as_mut().unwrap();
    f.tuning.frond = 16;
    let prototype = f.leaders[0];
    for i in 0..field::LEADERS {
        f.laterals.push_back(field::Tip {
            id: tips[0] - i as Id,
            age: 14,
            span: 16,
            depth: 1,
            ..prototype
        });
    }
    let ground = Surface::new(&w, None, &n);
    let mut slots = Vacancies::for_pass(&n);
    assert!(!slots.available());
    n.explore(ground, &mut slots, 1);
    let f = n.field.as_ref().unwrap();
    assert_eq!(f.laterals.len(), field::LEADERS);
    let bud = f.laterals.back().unwrap();
    assert_eq!(bud.age, 0);
    assert!(bud.span >= f.tuning.frond && bud.span <= 2 * f.tuning.frond);
    assert!(bud.id > tips[1] && bud.id < tips[2]);
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    n.restore_tips();
    restore(&n);
}

// A right-angle detour on real support, with a packet at the upstream end.
// No discovered goals are supplied to the network.
fn elbow(w: &World) -> Network {
    let mut n = network();
    n.cfg.growth_budget = 32;
    let ground = Surface::new(w, None, &n);
    let arm = i32::from(n.field.as_ref().unwrap().tuning.fork_interval);
    for k in 1..=arm * 2 {
        let p = [ROOT[0] + arm.min(k), ROOT[1], ROOT[2] + (k - arm).max(0)];
        n.append(ground, p, n.nodes.len() as Id);
    }
    n.packets.push_back(Packet {
        id: (n.nodes.len() - 1) as Id,
        material: 17,
        amount: 420,
    });
    n
}

#[test]
fn mycelium_fusion_uses_real_adjacent_nodes_and_does_not_move_cargo() {
    let w = world(&[]);
    let mut n = elbow(&w);
    let ground = Surface::new(&w, None, &n);
    let old = n.nodes.len();
    let id = n.packets[0].id as usize;
    let before = n.field.as_ref().unwrap().costs[id];
    let cargo = n.cargo().next();
    let mut used = 0;
    loop {
        let mut slots = Vacancies::for_pass(&n);
        assert_eq!(n.fuse_bend(ground, &mut slots, n.cfg.growth_budget), 1);
        used += 1;
        n.turn += 1;
        n.restore_tips();
        assert_eq!(n.nodes.len(), old + used);
        assert_eq!(n.cargo().next(), cargo);
        if n.field.as_ref().unwrap().graft.is_none() {
            break;
        }
        assert!(used < old);
        assert_eq!(&saved(&n)[..4], b"MYC4");
        if used == 1 {
            let mut broken = n.clone();
            broken.field.as_mut().unwrap().graft.as_mut().unwrap().tip = Id::MAX;
            assert!(Network::load(&mut Scan::new(&saved(&broken))).is_none());
        }
        n = restore(&n);
    }
    assert!(used > 1);
    assert_eq!(&saved(&n)[..4], b"MYC3");
    assert!(n.field.as_ref().unwrap().costs[id] < before);
    assert!(n.nodes[old..].iter().all(|q| {
        q.scout
            && q.connected
            && q.strength == 1
            && adjacent(q.at, n.nodes[q.parent.unwrap() as usize].at)
    }));
    let mut twin = restore(&n);
    n.transfer();
    twin.transfer();
    assert_eq!(n, twin);
    assert!(n.nodes[old..].iter().any(|q| q.flow && !q.scout));
    assert_eq!(n.delivery(), None);
    for _ in 0..n.nodes.len() {
        if n.delivery().is_some() {
            break;
        }
        n.transfer();
    }
    assert_eq!(n.delivery(), Some((17, 420)));
    assert!(n.accept(420));
    assert!(!n.accept(420));
}

#[test]
fn mycelium_fusion_rejects_flooding_pending_edits_and_unpaid_bends() {
    let mut w = world(&[]);
    let mut n = elbow(&w);
    let slots = |n: &Network| Vacancies::for_pass(n);
    let check = |n: &mut Network, w: &World, water: Option<&Water>, budget: u32| {
        let before = saved(n);
        let ground = Surface::new(w, water, n);
        let mut free = slots(n);
        assert_eq!(n.fuse_bend(ground, &mut free, budget), 0);
        assert_eq!(saved(n), before);
    };
    check(&mut n, &w, None, 1);
    let mut water = Water::new();
    let [x, y, z] = ROOT.map(|v| v as u32);
    assert!(water.edit_volume([x + 2, y, z + 2], true));
    check(&mut n, &w, Some(&water), 32);
    let packet = n.packets.pop_back().unwrap();
    check(&mut n, &w, None, 32);
    n.packets.push_back(packet);
    w.queue_edit(Edit::dig_if(x + 2, y - 1, z + 2, 2));
    check(&mut n, &w, None, 32);
    w.flush();
    check(&mut n, &w, None, 32);
}

#[test]
fn mycelium_fusion_skips_blocked_favourite_and_cancels_a_cut_prefix() {
    let w = world(&[]);
    let mut n = elbow(&w);
    let ground = Surface::new(&w, None, &n);
    let good = n.packets[0].id;
    let arm = i32::from(n.field.as_ref().unwrap().tuning.fork_interval);
    for k in 1..=2 * arm {
        let p = [ROOT[0] - arm.min(k), ROOT[1], ROOT[2] - (k - arm).max(0)];
        n.append(ground, p, n.nodes.len() as Id);
    }
    // The first detour also wins the spatial tie. It is underwater.
    n.packets.push_front(Packet {
        id: (n.nodes.len() - 1) as Id,
        material: 17,
        amount: 420,
    });
    let mut water = Water::new();
    let [x, y, z] = ROOT.map(|v| v as u32);
    assert!(water.edit_volume([x - 2, y, z - 2], true));
    let ground = Surface::new(&w, Some(&water), &n);
    let mut slots = Vacancies::for_pass(&n);
    assert_eq!(n.fuse_bend(ground, &mut slots, 32), 1);
    n.restore_tips();
    let graft = n.field.as_ref().unwrap().graft.unwrap();
    assert_eq!(graft.end, good);
    let cut = n.nodes[graft.tip as usize].at;
    assert_eq!(n.fuse_bend(ground, &mut slots, 32), 1);
    assert!(n.cut(cut));
    assert!(n.field.as_ref().unwrap().graft.is_none());
    assert_eq!(n.cargo().map(|p| p.2).sum::<u64>(), 840);
    assert!(n.cut(ROOT));
    assert_eq!(n.fuse_bend(ground, &mut slots, 32), 0);
    assert_eq!(n.take_stranded().unwrap().2, 420);
    assert_eq!(n.take_stranded().unwrap().2, 420);
    assert!(n.take_stranded().is_none());
}

#[test]
fn mycelium_fusion_yields_the_last_slot_to_transport() {
    let w = world(&[]);
    let mut n = elbow(&w);
    n.cfg.max_nodes = n.nodes.len() as u32 + 1;
    let ground = Surface::new(&w, None, &n);
    let mut slots = Vacancies::for_pass(&n);
    assert_eq!(n.fuse_bend(ground, &mut slots, 32), 1);
    n.restore_tips();
    let graft = n.field.as_ref().unwrap().graft.unwrap();
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    n.retire(&[], &[]);
    n.restore_tips();
    assert!(n.field.as_ref().unwrap().graft.is_none());
    assert!(!n.nodes[graft.tip as usize].live);
    assert!(n.nodes[graft.end as usize].connected);
    assert_eq!(n.cargo().next().unwrap().2, 420);
    assert!(Vacancies::for_pass(&n).available());
    restore(&n);
}

#[test]
fn mycelium_idle_trunk_keeps_a_grace_period_and_new_traffic_restarts_it() {
    let w = world(&[]);
    let mut n = elbow(&w);
    let packet = n.packets.pop_back().unwrap();
    let id = packet.id as usize;
    n.nodes[id].scout = false;
    n.nodes[id].strength = 4096;
    n.cfg.hops_per_tick = 1;
    let g = n.field.as_ref().unwrap().tuning;
    let grace = g.idle_ticks / g.side_stride;
    let ground = Surface::new(&w, None, &n);
    for _ in 0..grace {
        n.refresh(ground);
        n.retire(&[], &[]);
    }
    assert_eq!(n.nodes[id].strength, 4096 - grace * n.cfg.decay);
    let high = n.nodes[id].strength;
    n.refresh(ground);
    n.retire(&[], &[]);
    let faded = n.nodes[id].strength;
    assert!(faded < high - n.cfg.decay && faded > high / 2);
    n.restore_tips();
    let mut idle = restore(&n);
    for _ in grace + 1..g.idle_ticks {
        let before = idle.nodes[id].strength;
        idle.refresh(ground);
        idle.retire(&[], &[]);
        assert!(idle.nodes[id].strength <= before);
    }
    assert_eq!(idle.nodes[id].strength, 1);
    assert!(idle.delivery().is_none());
    n.packets.push_back(packet);
    n.transfer();
    assert_eq!(n.nodes[id].idle, 0);
    assert_eq!(n.nodes[id].strength, faded + n.cfg.reinforcement);
    assert_eq!(n.cargo().next().unwrap().2, 420);
    n.refresh(ground);
    n.retire(&[], &[]);
    assert_eq!(
        n.nodes[id].strength,
        faded + n.cfg.reinforcement - n.cfg.decay
    );
    n.restore_tips();
    restore(&n);
}

#[test]
fn mycelium_idle_trunk_pauses_extra_decay_during_a_real_packet_cut() {
    let w = world(&[]);
    let mut n = elbow(&w);
    let id = n.packets[0].id as usize;
    n.nodes[id].scout = false;
    n.nodes[id].strength = 4096;
    n.nodes[id].idle = n.field.as_ref().unwrap().tuning.idle_ticks - 1;
    assert!(n.cut([ROOT[0] + 4, ROOT[1], ROOT[2]]));
    assert!(!n.nodes[id].connected && n.nodes[id].live);
    let ground = Surface::new(&w, None, &n);
    n.refresh(ground);
    n.retire(&[], &[]);
    assert_eq!(n.nodes[id].strength, 4096 - n.cfg.decay);
    assert!(n.delivery().is_none() && n.take_stranded().is_none());
    assert_eq!(n.cargo().next().unwrap().2, 420);
    n.restore_tips();
    let mut twin = restore(&n);
    let at = twin.nodes[id].at;
    assert!(twin.cut(at));
    assert_eq!(twin.take_stranded().unwrap().2, 420);
    assert!(twin.take_stranded().is_none());
}

#[test]
fn mycelium_fusion_keeps_parallel_prefix_until_a_cut_or_a_cheaper_join() {
    let w = world(&[]);
    let mut n = network();
    let ground = Surface::new(&w, None, &n);
    let p = |x: i32, z: i32| [ROOT[0] + x, ROOT[1], ROOT[2] + z];
    for k in 1..=21 {
        n.append(ground, p(k.min(14), (k - 14).max(0)), n.nodes.len() as Id);
    }
    n.packets.push_back(Packet {
        id: 21,
        material: 17,
        amount: 420,
    });
    n.cfg.max_nodes = n.nodes.len() as u32 + 3;
    let mut slots = Vacancies::for_pass(&n);
    for _ in 0..2 {
        assert_eq!(n.fuse_bend(ground, &mut slots, 18), 1);
    }
    n.restore_tips();
    let first = n.index[&p(1, 1)];
    let second = n.index[&p(2, 1)];
    assert_eq!(n.nodes[second as usize].parent, Some(1));
    assert_ne!(first, 1);
    n.retire(&[], &[]);
    n.restore_tips();
    assert!(n.nodes[first as usize].live);
    assert_eq!(n.field.as_ref().unwrap().graft.unwrap().tip, second);
    let mut cut = restore(&n);
    assert!(cut.cut(p(1, 1)));
    assert!(cut.nodes[second as usize].connected);
    assert!(cut.field.as_ref().unwrap().graft.is_none());
    assert_eq!(cut.cargo().next().unwrap().2, 420);

    // A different, real branch completes the same shortcut first.
    n.cfg.max_nodes = 64;
    for x in 3..14 {
        n.append(ground, p(x, (x + 1) / 2), n.nodes.len() as Id);
    }
    let costs = &n.field.as_ref().unwrap().costs;
    assert_eq!(costs[21], distance(ROOT, p(14, 7)));
    n.retire(&[], &[]);
    n.restore_tips();
    assert!(n.field.as_ref().unwrap().graft.is_none());
    assert_eq!(n.cargo().next().unwrap().2, 420);
    restore(&n);
}

#[test]
fn mycelium_feel_edges_restarts_a_full_idle_network_and_replays_the_offer() {
    let mut n = network();
    n.cfg.max_nodes = 1;
    let mut old = Vec::new();
    for x in 160..176 {
        for z in 120..136 {
            old.push([x, 3, z]);
        }
    }
    assert_eq!(old.len(), MAX_TARGETS);
    let local = [ROOT[0] + 1, 3, ROOT[2]];
    let w = world(&[old.clone(), vec![local]].concat());
    n.grow_known(&w, None, &old, &[]);
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    assert!(n.offer.is_none());
    let mut replay = restore(&n);
    for net in [&mut n, &mut replay] {
        assert_eq!(net.feel_edges(&w, None, |p| p == local), Some(local));
        assert_eq!(
            net.feel_edges(&w, None, |_| panic!("already has work")),
            None
        );
        assert!(net.cargo().next().is_none() && net.delivery().is_none());
        *net = restore(net);
        assert_eq!(net.request(), Some(local));
        assert_eq!(net.request(), None);
        assert!(net.resolve(local, 17, 420));
        assert_eq!(net.delivery(), Some((17, 420)));
        assert!(net.accept(420));
        assert!(!net.accept(420));
    }
    assert_eq!(saved(&n), saved(&replay));
}

struct ContactLedge(bool);
impl Generator for ContactLedge {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        if z == 128 && x == 129 && y == 4 {
            17
        } else if y <= 3 || self.0 && (x, y, z) == (128, 5, 128) {
            2
        } else {
            0
        }
    }
}

#[test]
fn mycelium_feel_edges_rejects_overhang_water_pending_edit_and_distant_faces() {
    let mut n = network();
    let high = [129, 4, 128];
    let ledge = |roof| World::new(256, 32, 256, 256, Box::new(ContactLedge(roof)));
    let roof = ledge(true);
    let open = ledge(false);
    let before = saved(&n);
    assert_eq!(n.feel_edges(&roof, None, |p| p == high), None);
    let mut water = Water::new();
    assert!(water.edit_volume([129, 5, 128], true));
    assert_eq!(n.feel_edges(&open, Some(&water), |p| p == high), None);
    assert_eq!(n.feel_edges(&open, None, |p| p == [130, 3, 128]), None);
    let mut pending = ledge(false);
    pending.queue_edit(Edit::dig_if(129, 4, 128, 17));
    assert_eq!(n.feel_edges(&pending, None, |p| p == high), None);
    assert_eq!(saved(&n), before);
    assert_eq!(n.feel_edges(&open, None, |p| p == high), Some(high));
    assert_eq!(n.request(), Some(high));
    assert!(n.resolve(high, 0, 0));
    assert_eq!(n.delivery(), None);
    assert!(n.cut(ROOT));
    assert_eq!(n.feel_edges(&open, None, |p| p == high), None);
}

#[test]
fn mycelium_feel_edges_avoids_freight_and_detached_tissue() {
    let busy = [129, 3, 128];
    let distant = [131, 3, 128];
    let w = world(&[busy, distant]);
    let mut n = network();
    let ground = Surface::new(&w, None, &n);
    n.append(ground, [129, 4, 128], 1);
    n.append(ground, [130, 4, 128], 2);
    n.packets.push_back(Packet {
        id: 1,
        material: 17,
        amount: 420,
    });
    assert_eq!(n.feel_edges(&w, None, |p| p == busy), None);
    assert!(n.cut([129, 4, 128]));
    assert_eq!(n.take_stranded().unwrap().2, 420);
    assert!(n.nodes[2].live && !n.nodes[2].connected);
    assert_eq!(n.feel_edges(&w, None, |p| p == distant), None);
    assert!(n.delivery().is_none());
    restore(&n);
}

struct PocketFloor;

impl Generator for PocketFloor {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        let h = match (x, z) {
            (130, 128) => 2,
            (131, 128) | (130, 132) | (131, 132) | (134, 128) => 1,
            _ => 3,
        };
        if y > h {
            return 0;
        }
        if matches!((x, y, z), (130, 1, 132) | (134, 1, 128) | (128, 3, 141)) {
            17
        } else {
            2
        }
    }
}

fn pocket_floor() -> World {
    World::new(256, 32, 256, 256, Box::new(PocketFloor))
}

#[test]
fn mycelium_pockets_skip_an_unreachable_face_and_island_but_grow_to_the_next_one() {
    let w = pocket_floor();
    let mut n = network();
    n.cfg.growth_budget = 4;
    let island = [130, 1, 132];
    let shaft = [134, 1, 128];
    let open = [128, 3, 141];
    let goals = [shaft, island, open];
    n.grow_known(&w, None, &goals, &[]);
    assert!(n.blocked.contains(&shaft));
    assert!(n.blocked.contains(&island));
    assert!(n.seeking(open));
    let mut twin = restore(&n);
    for _ in 0..16 {
        n.grow_known(&w, None, &goals, &[]);
        twin.grow_known(&w, None, &[open, island, shaft], &[]);
        assert_eq!(n, twin);
        if let Some(p) = n.request() {
            assert_eq!(p, open);
            assert!(n.cargo().next().is_none());
            return;
        }
    }
    panic!("the inaccessible faces hid the open one");
}

#[test]
fn mycelium_pockets_real_gap_waits_without_spending_the_route_budget_and_reopens() {
    let mut w = pocket_floor();
    let mut n = network();
    n.cfg.max_nodes = 4;
    n.cfg.growth_budget = 3;
    // Close the gap on the last ordinary turn of a retry window.
    n.turn = 31;
    let ground = Surface::new(&w, None, &n);
    for p in [[129, 4, 128], [130, 3, 128], [131, 2, 128]] {
        n.append(ground, p, n.nodes.len() as Id);
    }
    assert!(n.nodes[3].connected);
    n.packets.push_back(Packet {
        id: 3,
        material: 17,
        amount: 420,
    });
    w.queue_edit(Edit::dig_if(130, 2, 128, 2));
    w.flush();
    n.grow_known(&w, None, &[], &[]);
    assert!(n.nodes[3].live && !n.nodes[3].connected);
    assert!(n.blocked.contains(&[131, 2, 128]));
    assert!(n.routes.is_empty());
    let mut twin = restore(&n);
    assert!(n.take_stranded().is_none());
    // A real cut lowers the bank by one cell to a legal stair.
    w.queue_edit(Edit::dig_if(129, 3, 128, 2));
    w.flush();
    for _ in 0..40 {
        n.grow_known(&w, None, &[], &[]);
        twin.grow_known(&w, None, &[], &[]);
        assert_eq!(n, twin);
        assert!(n.take_stranded().is_none());
        if n.delivery().is_some() {
            assert_eq!(n.delivery(), Some((17, 420)));
            assert!(n.accept(420));
            assert!(!n.accept(420));
            return;
        }
    }
    panic!("a reopened physical stair never rescued the packet");
}

#[test]
fn mycelium_pockets_small_budget_is_conservative_and_large_scan_is_charged() {
    let w = pocket_floor();
    let goal = [130, 1, 132];
    let mut n = network();
    let ground = Surface::new(&w, None, &n);
    let mut slots = Vacancies::for_pass(&n);
    let sites = Sites::new(ROOT, &[goal]);
    let mut small = n.clone();
    assert_eq!(
        small.advance(ground, &[goal], &sites, &mut slots, 1, 1),
        (1, 0)
    );
    assert!(small.seeking(goal));
    let (search, growth) = n.advance(ground, &[goal], &sites, &mut slots, 384, 4);
    assert!(search > 0 && search <= 384 / 4);
    assert_eq!(growth, 0);
    assert!(n.routes.is_empty() && n.blocked.contains(&goal));
    n.turn += 1;
    assert_eq!(
        n.advance(ground, &[goal], &sites, &mut slots, 384, 4),
        (0, 0)
    );
}

#[test]
fn mycelium_rate_saved_route_paces_a_real_approach_and_returns_unused_steps() {
    let goal = [226, 3, 128];
    let w = world(&[goal]);
    let mut n = network();
    n.cfg.growth_budget = 72;
    n.cfg.search_budget = 1536;
    let mut replay: Option<Network> = None;
    let limit = 16_000 / modding::clock::HZ / 100;
    let mut walked = 0u32;
    // The host already knows the goal. Test route work apart from the
    // explorers, which could themselves reach or cross the same line.
    let sites = Sites::new(ROOT, &[goal]);
    while walked < 97 {
        let requested = (97 - walked).min(limit);
        let step = |net: &mut Network| {
            let ground = Surface::new(&w, None, net);
            let mut slots = Vacancies::for_pass(net);
            let (search, growth) =
                net.advance(ground, &[goal], &sites, &mut slots, 1536, 36);
            assert!(search <= 1536);
            assert_eq!(growth, requested);
            // Reproduce the end-of-pass publication required by the codec.
            net.restore_tips();
            for route in &net.routes {
                net.nodes[route.tip as usize].front = true;
            }
        };
        step(&mut n);
        if let Some(mut other) = replay.take() {
            step(&mut other);
            assert_eq!(n, other);
        }
        walked += requested;
        assert_eq!(n.nodes.len(), walked as usize + 1);
        assert_eq!(n.nodes.last().unwrap().at, [128 + walked as i32, 4, 128]);
        if walked == limit {
            assert_eq!(n.routes[0].path.len(), (97 - limit) as usize);
            replay = Some(restore(&n));
        }
    }
    assert!(n.routes.is_empty());
    assert!(n.collector(goal).is_some());

    // In a whole pass, the other expanding tips are still entitled to
    // the steps not consumed by that approach.
    let mut branch = network();
    branch.cfg.growth_budget = 20;
    branch.grow_known(&w, None, &[goal], &[]);
    assert!(branch.nodes.len() <= 21);
    assert!(branch.nodes.len() > 11 + limit as usize);
    let mut twin = restore(&branch);
    branch.grow_known(&w, None, &[goal], &[]);
    twin.grow_known(&w, None, &[goal], &[]);
    assert_eq!(branch, twin);
}

#[test]
fn mycelium_rate_diagonal_cost_and_an_already_live_prefix() {
    let goal = [207, 3, 208];
    let w = world(&[goal]);
    let mut n = network();
    let sites = Sites::new(ROOT, &[goal]);
    let ground = Surface::new(&w, None, &n);
    let mut slots = Vacancies::for_pass(&n);
    let steps = 16_000 / modding::clock::HZ / 142;
    let (_, paid) = n.advance(ground, &[goal], &sites, &mut slots, 384, 24);
    assert_eq!(paid, steps);
    assert_eq!(n.nodes.len(), steps as usize + 1);
    assert_eq!(n.routes[0].path.len(), (79 - steps) as usize);
    // A different strand reached the next two cells during this pass.
    for k in 0..2 {
        let next = n.routes[0].path[k];
        n.append(ground, next, n.nodes.len() as Id);
    }
    let old = n.nodes.len();
    let (_, paid) = n.advance(ground, &[goal], &sites, &mut slots, 384, 24);
    assert_eq!(paid, 2 + steps);
    assert_eq!(n.nodes.len(), old + steps as usize);
}

#[test]
fn mycelium_rate_bypasses_rescue_and_surveyed_networks() {
    let goal = [167, 3, 128];
    let w = world(&[goal]);
    let mut legacy = Network::new(ROOT, network().config()).unwrap();
    let mut slots = Vacancies::for_pass(&legacy);
    let sites = Sites::new(ROOT, &[goal]);
    let ground = Surface::new(&w, None, &legacy);
    let (_, growth) = legacy.advance(ground, &[goal], &sites, &mut slots, 384, 24);
    assert_eq!(growth, 24);
    let mut n = network();
    let ground = Surface::new(&w, None, &n);
    for i in 1..=25 {
        n.append(ground, [128 + i, 4, 128], i as Id);
    }
    n.packets.push_back(Packet { id: 25, material: 17, amount: 420 });
    for i in 1..=24 {
        assert!(n.cut([128 + i, 4, 128]));
    }
    assert!(!n.nodes[25].connected);
    let mut slots = Vacancies::for_pass(&n);
    let (_, growth) = n.advance(ground, &[], &Sites::new(ROOT, &[]), &mut slots, 384, 30);
    assert!(growth > 8);
    assert!(n.nodes[25].connected);
    assert_eq!(n.cargo().map(|p| p.2).sum::<u64>(), 420);
}

// Real exposed mineral cells on the ordinary foraging surface. The root
// can smell both ends of separate districts. No precomputed routes or tips.
fn thin_network(max_nodes: u32, growth_budget: u32, search_budget: u32) -> Network {
    let mut g = modding::range_colony::Growth::stock();
    g.smell = 32;
    g.range_limit = 32;
    Network::foraging_with_growth(ROOT, Config {
        max_nodes, growth_budget, search_budget,
        packet_limit: 8, hops_per_tick: 4, reinforcement: 96, decay: 1,
    }, 124, g).unwrap()
}

#[test]
fn mycelium_thin_single_steps_rotate_between_visible_live_deposits_after_reload() {
    let goals = [[104, 3, 128], [152, 3, 128]];
    let w = world(&goals);
    for (growth, search, ticks) in [(1, 384, 8), (1, 1, 104), (4, 1, 12)] {
        let mut n = thin_network(512, growth, search);
        for &p in &goals {
            assert_eq!(w.material(p[0] as u32, p[1] as u32, p[2] as u32), 17);
            assert!(n.sensors().iter().any(|s| s.contains(p)));
        }
        let sites = Sites::new(ROOT, &goals);
        assert_ne!(sites.area(goals[0]), sites.area(goals[1]));
        n.grow(&w, &goals);
        assert_eq!(n.routes.len(), 2);
        assert_eq!(n.field.as_ref().unwrap().steps, 1);
        let mut replay = restore(&n);
        for t in 1..ticks {
            n.grow(&w, &goals);
            replay.grow(&w, &goals);
            assert_eq!(n, replay);
            if t == ticks / 2 {
                replay = restore(&n);
            }
        }
        assert_eq!(n.routes.len(), 2);
        assert!(n.field.as_ref().unwrap().steps >= ticks / 2);
        for route in &n.routes {
            if growth == 1 {
                assert!(!route.path.is_empty() && route.tip != 0, "{growth} {search} {:?}", route.goal);
                assert!(n.nodes[route.tip as usize].front);
            } else {
                // With six probes shared, neither search can already have
                // a complete 23-step path, but both have expanded.
                assert!(route.seen.len() > 1);
            }
        }
        restore(&n);
    }
}

#[test]
fn mycelium_thin_first_capacity_keeps_all_unfinished_routes_only_with_spare_ids() {
    let goals = [[108, 3, 108], [148, 3, 108], [128, 3, 148]];
    let w = world(&goals);
    for spare in [0, 2] {
        let mut n = thin_network(3 + spare, 6, 384);
        let ground = Surface::new(&w, None, &n);
        for k in 1..=spare {
            let at = [ROOT[0] - k as i32, ROOT[1], ROOT[2]];
            n.append(ground, at, k);
            assert!(n.cut(at));
        }
        assert!(goals.iter().all(|&p| n.sensors().iter().any(|s| s.contains(p))));
        // Three disjoint route fronts get one step each. The second
        // reaches capacity. Its unused third peer must remain unexpanded.
        n.grow(&w, &goals);
        assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
        assert_eq!(n.nodes.iter().filter(|v| v.live).count(), 3);
        if spare == 0 {
            assert!(n.routes.is_empty());
            assert!(n.nodes.iter().skip(1).all(|v| !v.front));
        } else {
            assert_eq!(n.routes.len(), 3);
            assert_eq!(n.routes.iter().filter(|r| r.tip != 0).count(), 2);
            assert_eq!(n.routes.iter().filter(|r| r.seen.len()==1).count(), 1);
        }
        let mut replay = restore(&n);
        n.grow(&w, &goals);
        replay.grow(&w, &goals);
        assert_eq!(n, replay);
        assert_eq!(n.nodes.iter().filter(|v| v.live).count(), n.cfg.max_nodes as usize);
        assert!(n.routes.is_empty());
        restore(&n);
    }
}

#[test]
fn mycelium_thin_explorer_consumes_the_final_new_or_recycled_id() {
    let goals = [[104, 3, 128]];
    let w = world(&goals);
    for recycle in [false, true] {
        let mut n = thin_network(2, 1, 2);
        if recycle {
            let at = [ROOT[0]-1, ROOT[1], ROOT[2]];
            n.append(Surface::new(&w, None, &n), at, 1);
            assert!(n.cut(at));
        }
        n.grow(&w, &goals);
        assert_eq!(n.nodes.len(), 2);
        assert!(n.nodes[1].live && n.nodes[1].scout);
        assert!(n.routes.is_empty());
        let mut replay = restore(&n);
        n.grow(&w, &goals);
        replay.grow(&w, &goals);
        assert_eq!(n, replay);
    }
}
