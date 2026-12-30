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
    assert!(bud.id > tips[1] && bud.id < tips[2]);
    assert_eq!(n.nodes.len(), n.cfg.max_nodes as usize);
    n.restore_tips();
    restore(&n);
}
