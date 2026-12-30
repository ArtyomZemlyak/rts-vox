use super::*;
use voxel::{Edit, Generator};

struct Site;

impl Generator for Site {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        if y < 3 {
            return 2;
        }
        if y > 3 {
            return 0;
        }
        match (x, z) {
            (28, 12) | (218, 12) => 17,
            (12, 28) => 18,
            (3, 12) => 19,
            _ => 2,
        }
    }
}

fn site() -> World {
    World::new(32, 32, 32, 128, Box::new(Site))
}

const ROOT: Cell = [12, 4, 12];
const ORE: Cell = [28, 3, 12];

fn config() -> Config {
    Config {
        max_nodes: 2048,
        growth_budget: 9,
        search_budget: 240,
        hops_per_tick: 1,
        packet_limit: 64,
        reinforcement: 96,
        decay: 1,
    }
}

fn encode(net: &Network) -> Vec<u8> {
    let mut b = Blob::new();
    net.save(&mut b);
    b.v
}

fn replay(net: &Network) -> Network {
    let bytes = encode(net);
    let mut s = Scan::new(&bytes);
    let restored = Network::load(&mut s).expect("valid snapshot");
    assert!(s.ok());
    assert_eq!(s.left(), 0);
    assert_eq!(*net, restored);
    restored
}

fn reach(world: &World, net: &mut Network, goal: Cell) {
    for _ in 0..150 {
        net.grow(world, &[goal]);
        if net.request() == Some(goal) {
            return;
        }
    }
    panic!("no physical contact");
}

#[test]
fn growing_branches_are_order_independent_and_match_replay() {
    let world = site();
    let mut a = Network::new(
        ROOT,
        Config {
            growth_budget: 3,
            search_budget: 6,
            ..config()
        },
    )
    .unwrap();
    let mut b = a.clone();
    let goals = [ORE, [3, 3, 12], [12, 3, 28]];
    let mut multiple = false;
    for tick in 0..48 {
        let count = a.nodes().len();
        a.grow(&world, &goals);
        b.grow(&world, &[goals[2], goals[1], goals[0], goals[1]]);
        assert!(a.nodes().len() <= count + 3);
        assert_eq!(encode(&a), encode(&b));
        if tick == 0 || tick == 11 {
            b = replay(&a);
        }
        multiple |= a.nodes().iter().filter(|n| n.front).count() >= 2;
    }
    assert!(multiple);
    assert!(goals.iter().all(|&g| a.collector(g).is_some()));
    assert!(a.nodes().iter().filter(|n| n.source).count() >= 3);
    assert!(a.nodes()[0].neighbours().len() >= 3);
}

#[test]
fn flat_two_hundred_cells_first_delivery_within_one_hundred_fifty_steps() {
    let mut world = World::new(256, 32, 32, 128, Box::new(Site));
    let mut net = Network::new(
        ROOT,
        Config {
            hops_per_tick: 6,
            ..config()
        },
    )
    .unwrap();
    let target = [218, 3, 12];
    for _ in 0..150 {
        net.grow(&world, &[target]);
        if let Some(source) = net.request() {
            assert_eq!(source, target);
            world.queue_edit(Edit::dig_if(218, 3, 12, 17));
            world.flush();
            assert_eq!(world.material(218, 3, 12), 0);
            assert!(net.resolve(source, 17, 100));
        }
        if net.delivery() == Some((17, 100)) {
            assert_eq!(net.nodes().len(), 206);
            assert!(net.accept(100));
            return;
        }
    }
    panic!("shortest flat route missed its delivery deadline");
}

#[test]
fn actual_obstacle_gap_steps_and_diagonals() {
    let mut world = site();
    for z in 0..32 {
        if z != 21 {
            for y in 4..6 {
                world.queue_edit(Edit::put(20, y, z, 2));
            }
        }
    }
    world.queue_edit(Edit::put(20, 4, 21, 2));
    world.flush();
    assert!(!clear(&world, [19, 4, 20], [20, 5, 21]));
    let mut net = Network::new(ROOT, config()).unwrap();
    reach(&world, &mut net, ORE);
    assert!(net.nodes().iter().any(|n| n.at == [20, 5, 21]));
    for n in net.nodes() {
        assert!(supported(&world, n.at));
        if let Some(id) = n.parent {
            let parent = &net.nodes()[id as usize];
            assert!(adjacent(n.at, parent.at) && clear(&world, n.at, parent.at));
        }
    }
    // A real support disappears while the reservation is still outstanding.
    world.queue_edit(Edit::dig(20, 4, 21));
    world.flush();
    net.grow(&world, &[]);
    assert!(!net.nodes()[net.index[&[20, 5, 21]] as usize].live);
    assert_eq!(net.pending(), Some(ORE));
    assert!(net.resolve(ORE, 0, 0));
    assert_eq!(net.cargo().count(), 0);
}

#[test]
fn removal_once_partial_capacity_and_flow_decay() {
    let world = site();
    let mut net = Network::new(ROOT, config()).unwrap();
    reach(&world, &mut net, ORE);
    let mut net = replay(&net);
    assert_eq!(net.request(), None);
    assert!(!net.resolve(ROOT, 17, 12));
    assert!(!net.resolve(ORE, 18, 12));
    assert!(net.resolve(ORE, 17, 12));
    assert!(!net.resolve(ORE, 17, 12));
    assert_eq!(net.delivery(), None);
    for _ in 0..15 {
        net.grow(&world, &[ORE]);
        // Even an obsolete detector snapshot cannot yield a second packet.
        assert_eq!(net.request(), None);
        assert_eq!(net.cargo().map(|(_, _, a)| a).sum::<u64>(), 12);
    }
    let mut net = replay(&net);
    assert_eq!(net.delivery(), Some((17, 12)));
    assert!(!net.accept(0));
    assert!(!net.accept(13));
    assert!(net.accept(7));
    assert_eq!(net.delivery(), Some((17, 5)));
    assert!(net.accept(5));
    assert!(!net.accept(5));
    assert_eq!(net.cargo().count(), 0);
    let strength = net.nodes()[1].strength;
    assert!(strength > 1 && net.nodes()[1].flow);
    net.grow(&world, &[]);
    assert!(!net.nodes()[1].flow);
    assert_eq!(net.nodes()[1].strength, strength - 1);
}

#[test]
fn severed_packet_waits_then_detours_without_payment_twice() {
    let world = site();
    let mut net = Network::new(
        ROOT,
        Config {
            growth_budget: 1,
            search_budget: 1,
            ..config()
        },
    )
    .unwrap();
    reach(&world, &mut net, ORE);
    let cut = [19, 4, 12];
    assert!(net.cut(cut));
    assert!(!net.cut(cut));
    assert!(net.resolve(ORE, 17, 99));
    let location = net.cargo().next();
    net.grow(&world, &[]);
    assert_eq!(net.cargo().next(), location);
    assert_eq!(net.delivery(), None);
    let mut net = replay(&net);
    for _ in 0..40 {
        net.grow(&world, &[]);
        assert_eq!(net.cargo().count(), 1);
    }
    assert!(!net.nodes()[net.index[&cut] as usize].live);
    assert!(net.nodes().iter().any(|n| n.live && n.at[2] != 12));
    assert_eq!(net.delivery(), Some((17, 99)));
    assert!(net.accept(99));
    assert_eq!(net.delivery(), None);
    assert!(!net.accept(99));
}

#[test]
fn disconnected_root_never_accepts_and_caps_hold() {
    let world = site();
    let mut net = Network::new(
        ROOT,
        Config {
            max_nodes: 4,
            ..config()
        },
    )
    .unwrap();
    for _ in 0..8 {
        net.grow(&world, &[ORE]);
    }
    assert_eq!(net.nodes().len(), 4);
    assert_eq!(net.request(), None);
    assert!(net.cut(ROOT));
    net.grow(&world, &[ORE]);
    assert!(net.nodes().iter().all(|n| !n.connected));
    assert!(replay(&net).delivery().is_none());
}

#[test]
fn corrupt_snapshot_rejects_lengths_links_and_broken_search_chains() {
    let world = site();
    let mut net = Network::new(
        ROOT,
        Config {
            search_budget: 1,
            ..config()
        },
    )
    .unwrap();
    net.grow(&world, &[ORE]);
    let bytes = encode(&net);
    for i in 0..bytes.len() {
        assert!(Network::load(&mut Scan::new(&bytes[..i])).is_none());
    }
    let mut huge = bytes.clone();
    huge[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Network::load(&mut Scan::new(&huge)).is_none());
    let bad = |n: &Network| Network::load(&mut Scan::new(&encode(n))).is_none();
    let mut invalid = net.clone();
    invalid.nodes[0].links.push(0);
    assert!(bad(&invalid));
    net.routes[0].seen.get_mut(&ROOT).unwrap().cost = u32::MAX;
    assert!(bad(&net));
    assert!(Network::new(
        ROOT,
        Config {
            growth_budget: 0,
            ..config()
        }
    )
    .is_none());
}

#[test]
fn permanent_packet_loss_is_explicit_and_recoverable_branches_are_not_spills() {
    let world = site();
    let mut net = Network::new(ROOT, config()).unwrap();
    reach(&world, &mut net, ORE);
    assert_eq!(replay(&net).pending_material(), Some(17));
    assert!(net.cut([19, 4, 12]));
    assert!(net.resolve(ORE, 17, 90));
    assert_eq!(net.pending_material(), None);
    assert_eq!(net.take_stranded(), None);
    let at = net.cargo().next().unwrap().0;
    assert!(net.cut(at));
    let mut net = replay(&net);
    assert_eq!(net.take_stranded(), Some((at, 17, 90)));
    assert_eq!(net.take_stranded(), None);
    assert_eq!(net.cargo().count(), 0);
    assert_eq!(net.delivery(), None);
}

#[test]
fn shorter_gate_wins_and_loaded_packet_returns_through_second_gate_after_collapse() {
    let mut world = site();
    for z in 0..32 {
        if z != 9 && z != 20 {
            for y in 4..6 {
                world.queue_edit(Edit::put(20, y, z, 2));
            }
        }
    }
    world.flush();
    let mut net = Network::new(
        ROOT,
        Config {
            growth_budget: 1,
            search_budget: 24,
            ..config()
        },
    )
    .unwrap();
    reach(&world, &mut net, ORE);

    // A one-cell gate forces two cardinal steps. The cheapest collector
    // is (27,12). Via z=9 the planar legs cost 4*10+3*14 and 3*10+3*14.
    // Via z=20 even the nearest contact costs at least 108+20+98.
    let mut i = net.collector(ORE).expect("connected collector") as usize;
    assert_eq!(net.nodes()[i].at, [27, 4, 12]);
    let mut cost = 0;
    while let Some(parent) = net.nodes()[i].parent {
        let p = net.nodes()[i].at;
        i = parent as usize;
        let q = net.nodes()[i].at;
        assert_eq!((p[1], q[1]), (4, 4));
        cost += if p[0] != q[0] && p[2] != q[2] { 14 } else { 10 };
        assert!(cost <= 174);
    }
    assert_eq!((i, cost), (0, 174));
    assert!(net.nodes().iter().any(|n| n.at == [20, 4, 9]));

    world.queue_edit(Edit::dig_if(28, 3, 12, 17));
    world.flush();
    assert_eq!(world.material(28, 3, 12), 0);
    assert!(net.resolve(ORE, 17, 99));
    for y in 4..6 {
        world.queue_edit(Edit::put(20, y, 9, 2));
    }
    world.flush();
    net.grow(&world, &[]);
    let carrier = net.index[&[27, 4, 12]] as usize;
    assert!(net.nodes()[carrier].live && !net.nodes()[carrier].connected);
    assert!(net.take_stranded().is_none());
    let mut restored = replay(&net);
    let mut crossed = false;
    for _ in 0..120 {
        net.grow(&world, &[]);
        restored.grow(&world, &[]);
        assert_eq!(net, restored);
        assert_eq!(net.cargo().count(), 1);
        let (at, material, amount) = net.cargo().next().unwrap();
        assert_eq!((material, amount), (17, 99));
        if at[0] == 20 {
            assert_eq!(at, [20, 4, 20]);
            crossed = true;
        }
        if net.delivery().is_some() {
            break;
        }
    }
    assert!(crossed);
    assert_eq!(net.delivery(), Some((17, 99)));
    assert!(net.accept(99));
    assert!(!net.accept(99));
    assert!(net.cargo().next().is_none());
}

fn narrow_bridge() -> (World, Network) {
    struct Span;
    impl Generator for Span {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            match (x, y, z) {
                (12..=27, 3, 12) => 2,
                (28, 3, 12) => 17,
                _ => 0,
            }
        }
    }
    let world = World::new(32, 32, 32, 128, Box::new(Span));
    let mut net = Network::new(
        ROOT,
        Config {
            max_nodes: 32,
            search_budget: 1,
            growth_budget: 1,
            ..config()
        },
    )
    .unwrap();
    reach(&world, &mut net, ORE);
    assert_eq!(net.nodes().len(), 16);
    (world, net)
}

#[test]
fn narrow_bridge_reclaims_two_cuts_before_capacity_and_delivers_once_after_reload() {
    let (mut world, mut net) = narrow_bridge();
    world.queue_edit(Edit::dig_if(28, 3, 12, 17));
    world.flush();
    assert_eq!(world.material(28, 3, 12), 0);
    assert!(net.resolve(ORE, 17, 420));
    let ids = net.index.clone();
    for x in [19, 20] {
        assert!(net.cut([x, 4, 12]));
    }
    let mut copy = replay(&net);
    let mut repaired = 0;
    for _ in 0..64 {
        net.grow(&world, &[]);
        copy.grow(&world, &[]);
        assert_eq!(net, copy);
        assert_eq!(net.index, ids);
        assert_eq!(net.nodes().len(), 16);
        assert_eq!(net.cargo().count(), 1);
        assert!(net.take_stranded().is_none());
        let live = net.nodes().iter().filter(|n| n.live).count();
        assert!((14 + repaired..=15 + repaired).contains(&live));
        repaired = live - 14;
        // Include a frontier with only the cut left, then a half-repaired path.
        copy = replay(&net);
        if net.delivery().is_some() {
            break;
        }
    }
    assert_eq!(repaired, 2);
    assert_eq!(net.delivery(), Some((17, 420)));
    assert!(net.accept(420));
    let mut copy = replay(&net);
    assert!(!copy.accept(420));
    assert!(copy.cargo().next().is_none());
}

#[test]
fn narrow_bridge_rechecks_occupied_and_missing_support_before_rejoining_ore() {
    let (mut world, mut net) = narrow_bridge();
    assert!(net.resolve(ORE, 0, 0));
    let p = [19, 4, 12];
    let id = net.index[&p] as usize;
    assert!(net.cut(p));
    net.grow(&world, &[ORE]);
    let mut net = replay(&net);
    // Block the opening after the search starts. A two-cell wall is too high.
    for y in [4, 5] {
        world.queue_edit(Edit::put(19, y, 12, 2));
    }
    world.flush();
    for _ in 0..40 {
        net.grow(&world, &[ORE]);
        assert!(!net.nodes()[id].live && net.request().is_none());
    }
    // Clearing both the wall and the support leaves a genuine gap.
    for y in [5, 4, 3] {
        world.queue_edit(Edit::dig_if(19, y, 12, 2));
    }
    world.flush();
    assert!(!world.solid(19, 3, 12));
    for _ in 0..40 {
        net.grow(&world, &[ORE]);
        assert!(!net.nodes()[id].live && net.request().is_none());
    }
    world.queue_edit(Edit::put(19, 3, 12, 2));
    world.flush();
    // Another producer has already reserved the clear air cell.
    world.queue_edit(Edit::put(19, 4, 12, 2));
    for _ in 0..40 {
        net.grow(&world, &[ORE]);
        assert!(!net.nodes()[id].live && net.request().is_none());
    }
    world.flush();
    world.queue_edit(Edit::dig_if(19, 4, 12, 2));
    world.flush();
    let mut net = replay(&net);
    for _ in 0..64 {
        net.grow(&world, &[ORE]);
        if net.collector(ORE).is_some() {
            break;
        }
    }
    assert_eq!(net.request(), Some(ORE));
    assert_eq!(net.nodes()[id].at, p);
    assert!(net.nodes()[id].live && net.nodes()[id].connected);
    replay(&net);
}

#[test]
fn narrow_bridge_second_search_resumes_after_another_front_repairs_the_gate() {
    let (mut world, mut net) = narrow_bridge();
    assert!(net.resolve(ORE, 0, 0));
    let ids = net.index.clone();
    let near = [19, 3, 13];
    world.queue_edit(Edit::put(19, 3, 13, 17));
    world.flush();
    assert!(net.cut([19, 4, 12]));
    // Open the second search just before the first crosses the cut.
    for _ in 0..4 {
        net.grow(&world, &[near]);
    }
    assert!(net.collector(near).is_none());
    for _ in 0..8 {
        net.grow(&world, &[near, ORE]);
        if net.collector(near).is_some() {
            break;
        }
    }
    assert!(net.collector(near).is_some() && net.collector(ORE).is_some());
    assert!(net.seeking(ORE));
    let mut restored = replay(&net);
    for _ in 0..4 {
        net.grow(&world, &[near, ORE]);
        restored.grow(&world, &[near, ORE]);
        assert_eq!(net, restored);
        assert_eq!(net.index, ids);
    }
    assert!(net.request().is_some());
    assert_eq!(net.request(), None);
}

fn saturated_line(world: &World) -> Network {
    let mut net = Network::new(
        ROOT,
        Config {
            max_nodes: 16,
            ..config()
        },
    )
    .unwrap();
    reach(world, &mut net, ORE);
    assert_eq!(net.nodes().len(), 16);
    net
}

#[test]
fn saturated_line_survives_fourteen_cuts_without_renumbering_or_cloning_cargo() {
    let mut world = site();
    let mut net = saturated_line(&world);
    let positions: Vec<_> = net.nodes().iter().map(|n| n.at).collect();
    world.queue_edit(Edit::dig_if(28, 3, 12, 17));
    world.flush();
    assert_eq!(world.material(28, 3, 12), 0);
    assert!(net.resolve(ORE, 17, 99));
    for x in (14..=27).rev() {
        assert_eq!(net.cargo().next(), Some(([x, 4, 12], 17, 99)));
        assert!(net.cut([13, 4, 12]));
        assert!(!net.nodes()[2].connected);
        let mut copy = replay(&net);
        for n in [&mut net, &mut copy] {
            // A competing, unrelated deposit cannot waste the only slot.
            n.grow(&world, &[[12, 3, 28]]);
            assert_eq!(n.nodes().len(), 16);
            assert!(n.nodes().iter().map(|p| p.at).eq(positions.iter().copied()));
            assert!(n.nodes().iter().all(|p| p.live && p.connected));
            assert!(n.take_stranded().is_none());
            assert_eq!(n.cargo().count(), 1);
        }
        assert_eq!(encode(&net), encode(&copy));
        replay(&net);
    }
    net.grow(&world, &[]);
    assert_eq!(net.delivery(), Some((17, 99)));
    assert!(net.accept(99));
    assert!(!net.accept(99));
    assert!(net.cargo().next().is_none());
}

#[test]
fn saturated_packet_uses_the_changed_terrain_and_sorted_reciprocal_links() {
    let mut world = site();
    let mut net = saturated_line(&world);
    assert!(net.resolve(ORE, 17, 12));
    // The original coordinate no longer contains air. Its replacement
    // must climb the new support and rejoin existing IDs on both sides.
    world.queue_edit(Edit::put(13, 4, 12, 2));
    world.flush();
    net.grow(&world, &[]);
    assert!(!net.index.contains_key(&[13, 4, 12]));
    assert_eq!(net.index.get(&[13, 5, 12]), Some(&1));
    assert_eq!(net.nodes()[1].neighbours(), &[0, 2]);
    assert_eq!(net.nodes()[2].neighbours(), &[1, 3]);
    assert_eq!(net.cargo().next(), Some(([26, 4, 12], 17, 12)));
    assert!(net.nodes().iter().all(|n| supported(&world, n.at)));
    replay(&net);
}

#[test]
fn saturated_reservation_and_dead_carrier_pin_an_id_until_the_only_spill() {
    let world = World::new(256, 32, 32, 128, Box::new(Site));
    let mut net = Network::new(
        ROOT,
        Config {
            max_nodes: 206,
            ..config()
        },
    )
    .unwrap();
    let goal = [218, 3, 12];
    reach(&world, &mut net, goal);
    let old = [217, 4, 12];
    assert_eq!(net.index.get(&old), Some(&205));
    assert!(net.cut(old));
    net.grow(&world, &[[12, 3, 28]]);
    assert!(!net.nodes()[205].live && net.pending() == Some(goal));
    let mut net = replay(&net);
    assert!(net.resolve(goal, 17, 100));
    net.grow(&world, &[[12, 3, 28]]);
    assert_eq!(net.take_stranded(), Some((old, 17, 100)));
    assert!(net.take_stranded().is_none());
    let mut net = replay(&net);
    net.grow(&world, &[[12, 3, 28]]);
    assert_eq!(net.nodes()[205].at, [12, 4, 13]);
    assert!(net.nodes()[205].connected);
    assert!(!net.index.contains_key(&old));
    assert!(net.delivery().is_none() && net.cargo().next().is_none());
    replay(&net);
}

#[test]
fn last_unused_id_precedes_reuse_even_with_a_dead_node() {
    let world = site();
    let mut net = Network::new(
        ROOT,
        Config {
            max_nodes: 17,
            ..config()
        },
    )
    .unwrap();
    reach(&world, &mut net, ORE);
    assert!(net.resolve(ORE, 17, 9));
    assert!(net.cut([13, 4, 12]));
    net.grow(&world, &[]);
    assert_eq!(net.nodes().len(), 17);
    assert_eq!(net.nodes()[1].at, [13, 4, 12]);
    assert!(!net.nodes()[1].live);
    assert!(net.nodes()[16].live && net.nodes()[16].at[2] != 12);
    replay(&net);
}

#[test]
fn blocked_deposit_reenters_while_another_front_keeps_its_budget() {
    struct Ledge;
    impl Generator for Ledge {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if z != 8 || !(2..=152).contains(&x) {
                return 0;
            }
            match (x, y) {
                (8 | 145, 3) => 17,
                (20, 4 | 5) | (_, 3) => 2,
                _ => 0,
            }
        }
    }
    let mut w = World::new(160, 32, 16, 128, Box::new(Ledge));
    let mut n = Network::new([24, 4, 8], Config {
        search_budget: 512,
        growth_budget: 1,
        ..config()
    }).unwrap();
    let goals = [[8, 3, 8], [145, 3, 8]];
    n.grow(&w, &goals);
    assert!(n.blocked.contains(&goals[0]) && n.seeking(goals[1]));
    for y in [5, 4] {
        w.queue_edit(Edit::dig_if(20, y, 8, 2));
    }
    w.flush();
    assert!(!w.solid(20, 4, 8));
    let mut b = replay(&n);
    for _ in 0..80 {
        n.grow(&w, &goals);
        b.grow(&w, &goals);
        assert_eq!(n, b);
        if n.collector(goals[0]).is_some() {
            assert!(n.seeking(goals[1]));
            return;
        }
    }
    panic!("reopened ledge remained blacklisted");
}

#[test]
fn severed_idle_branch_reconnects_to_a_live_resource_without_a_packet() {
    let world = site();
    let mut net = Network::new(ROOT, config()).unwrap();
    for _ in 0..8 {
        net.grow(&world, &[ORE]);
    }
    assert!(net.collector(ORE).is_some());
    assert!(net.cut([19, 4, 12]));
    assert_eq!(net.cargo().count(), 0);
    assert!(net.collector(ORE).is_none());
    for _ in 0..12 {
        net.grow(&world, &[ORE]);
        assert!(net.routes.iter().all(|r| {
            let n = &net.nodes[r.tip as usize];
            n.live && n.connected
        }));
        if net.collector(ORE).is_some() {
            assert_eq!(net.request(), Some(ORE));
            return;
        }
    }
    panic!("an empty cut branch was never joined back up");
}

#[test]
fn ten_distant_faces_share_one_reservation_ring_even_beside_a_wide_patch() {
    let wide: Vec<_> = (0..10)
        .flat_map(|z| (0..10).map(move |x| [48 + x, 3, 48 + z]))
        .collect();
    let mut goals = wide.clone();
    for i in 1..10 {
        goals.push([48 + 48 * i, 3, 48]);
    }
    let sites = Sites::new(ROOT, &goals);
    let mut last = None;
    let mut hits = [0; 10];
    for _ in 0..40 {
        let p = goals.iter().copied().min_by_key(|&p| sites.order(p, last)).unwrap();
        hits[((p[0]-48)/48) as usize] += 1;
        last = Some(p);
    }
    assert_eq!(hits, [4; 10]);
}

// A large near deposit and nine smaller lenses. Distinct y=3 ore cells are
// physically removed via the voxel queue. Nothing gives the planner waypoints.
const LENSES: [(u32, u32, u32, u32); 10] = [
    (184, 154, 14, 13),
    (41, 55, 3, 2),
    (131, 31, 1, 1),
    (264, 63, 2, 2),
    (29, 158, 3, 3),
    (36, 271, 1, 2),
    (142, 279, 4, 3),
    (276, 266, 2, 1),
    (288, 168, 3, 4),
    (228, 220, 1, 3),
];

struct Plateau(usize);

impl Plateau {
    fn lens(&self, x: u32, z: u32) -> Option<usize> {
        LENSES[..self.0].iter().position(|&(a,b,w,h)| {
            (a..a+w).contains(&x) && (b..b+h).contains(&z)
        })
    }
}

impl Generator for Plateau {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        match y {
            0..=2 => 2,
            3 => self.lens(x,z).map_or(2, |i| 17 + (i % 3) as u16),
            _ => 0,
        }
    }
}

#[test]
fn real_parent_forks_and_paid_shipments_across_one_three_and_ten_deposits() {
    for count in [1, 3, 10] {
        let mut w = World::new(320, 32, 320, 256, Box::new(Plateau(count)));
        let mut n = Network::new([160, 4, 160], Config {
            search_budget: 768,
            hops_per_tick: 8,
            ..config()
        }).unwrap();
        let mut goals = Vec::new();
        for &(x,z,width,height) in &LENSES[..count] {
            for a in x..x+width {
                for b in z..z+height {
                    goals.push([a as i32, 3, b as i32]);
                }
            }
        }
        assert!(goals.len() <= MAX_TARGETS);
        let mut first = vec![None; count];
        let (mut mined, mut paid, mut lost) = (0,0,0);
        let (mut forks, mut far) = (0,0);
        let mut shadow: Option<Network> = None;
        for tick in 1..=360 {
            let old = n.nodes.len();
            n.grow(&w, &goals);
            assert!(n.nodes.len() <= old + n.cfg.growth_budget as usize);
            assert!(n.routes.len() <= FRONTS);
            if let Some(mut other) = shadow.take() {
                goals.reverse();
                other.grow(&w, &goals);
                assert_eq!(n, other);
            }
            let mut children = vec![0u8; n.nodes.len()];
            for node in n.nodes().iter().filter(|n| n.live && n.connected) {
                if let Some(parent) = node.parent {
                    children[parent as usize] += 1;
                    assert!(node.links.contains(&parent));
                }
            }
            forks = forks.max(children.iter().skip(1).filter(|&&q| q >= 2).count());
            for (node, &q) in n.nodes.iter().zip(&children) {
                if q >= 2 {
                    let p = node.at;
                    far = far.max(p[0].abs_diff(160).max(p[2].abs_diff(160)));
                }
            }
            while let Some((_, _, amount)) = n.take_stranded() {
                lost += amount;
            }
            if let Some(p) = n.request() {
                let [x,y,z] = p.map(|v| v as u32);
                let i = Plateau(count).lens(x,z).unwrap();
                let mat = w.material(x,y,z);
                assert_eq!(mat,17+(i%3) as u16);
                w.queue_edit(Edit::dig_if(x,y,z,mat));
                w.flush();
                assert_eq!(w.material(x,y,z),0);
                let amount = [420u64,640,300][i%3];
                assert!(n.resolve(p,mat,amount));
                first[i].get_or_insert(tick);
                mined += amount;
                goals.retain(|&g| g != p);
            }
            if let Some((_,amount)) = n.delivery() {
                assert!(n.accept(amount));
                paid += amount;
            }
            assert_eq!(mined, paid + lost + n.cargo().map(|q| q.2).sum::<u64>());
            if tick == 7 || tick == 60 || tick == 125 {
                shadow = Some(replay(&n));
            }
            if first.iter().all(Option::is_some) && paid > 0 && tick >= 128 {
                break;
            }
        }
        eprintln!("LENSES={count} first={first:?} mined={mined} delivered={paid} lost={lost} peak_non_root_forks={forks} farthest_fork_dm={far}");
        assert!(first.iter().all(Option::is_some), "unserved: {first:?}");
        assert!(paid > 0);
        if count == 10 {
            assert!(forks >= 2 && far >= 24, "missing forks away from the root");
        }
    }
}

#[test]
fn contact_estimate_matches_all_twelve_physical_receivers() {
    let goal = [20, 10, 20];
    let route = Route {
        goal,
        rescue: false,
        tip: 0,
        path: VecDeque::new(),
        seen: BTreeMap::new(),
        open: BTreeSet::new(),
        deferred: BTreeSet::new(),
    };
    for x in 14..=26 {
        for z in 14..=26 {
            for y in 7..=15 {
                let p = [x, y, z];
                let mut best = u32::MAX;
                for [dx, dz] in NEIGHBOURS[..4].iter().copied() {
                    for dy in 0..=2 {
                        let to = [goal[0] + dx, goal[1] + dy, goal[2] + dz];
                        best = best.min(distance(p, to));
                    }
                }
                let (score, h, _) = route.rank(p, 37);
                assert_eq!((score, h), (37 + best, best), "{p:?}");
                assert_eq!(h == 0, contact(p, goal));
                for [dx, dz] in NEIGHBOURS {
                    for dy in -1..=1 {
                        let q = [x + dx, y + dy, z + dz];
                        assert!(h <= distance(p, q) + route.rank(q, 0).1);
                    }
                }
            }
        }
    }
}

#[test]
fn wide_flat_corridors_do_not_starve_far_mixed_ore() {
    // Full-length horizontal offsets on a shallow synthetic floor. For the
    // first far patch alone, the old rank had >50k prefixes ahead of a goal.
    // Keep the real per-tick budgets and one physical pickup per tick.
    const PATCHES: [(u32, u32, u32, u32); 10] = [
        (721, 512, 16, 11),
        (131, 354, 3, 2),
        (1130, 320, 3, 2),
        (176, 769, 3, 2),
        (1082, 756, 3, 2),
        (642, 111, 3, 2),
        (610, 845, 3, 2),
        (885, 219, 3, 2),
        (420, 217, 3, 2),
        (838, 652, 3, 2),
    ];
    struct Floor(usize);
    impl Floor {
        fn deposit(&self, x: u32, z: u32) -> Option<usize> {
            PATCHES[..self.0].iter().position(|&(a, b, w, h)| {
                (a..a + w).contains(&x) && (b..b + h).contains(&z)
            })
        }
    }
    impl Generator for Floor {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            match y {
                0..=2 => 2,
                3 => self.deposit(x, z).map_or(2, |i| 17 + (i % 3) as u16),
                _ => 0,
            }
        }
    }
    for count in [3, 10] {
        let mut w = World::new(1216, 8, 896, 128, Box::new(Floor(count)));
        let mut net = Network::new(
            [640, 4, 512],
            Config {
                max_nodes: 6144,
                search_budget: 1536,
                growth_budget: 12,
                packet_limit: 160,
                hops_per_tick: 8,
                ..config()
            },
        )
        .unwrap();
        let mut goals = Vec::new();
        for &(x, z, width, depth) in &PATCHES[..count] {
            for a in x..x + width {
                for b in z..z + depth {
                    goals.push([a as i32, 3, b as i32]);
                }
            }
        }
        assert!(goals.len() <= MAX_TARGETS);
        let mut hits = vec![0u32; count];
        let mut initial = vec![None; count];
        let (mut mined, mut paid, mut lost) = (0u64, 0u64, 0u64);
        for tick in 1..=720 {
            let old = net.nodes.len();
            net.grow(&w, &goals);
            assert!(net.nodes.len() <= old + 12 && net.routes.len() <= FRONTS);
            while let Some((_, _, amount)) = net.take_stranded() {
                lost += amount;
            }
            if let Some(p) = net.request() {
                let [x, y, z] = p.map(|v| v as u32);
                let i = Floor(count).deposit(x, z).unwrap();
                let mat = w.material(x, y, z);
                assert_eq!(mat, 17 + (i % 3) as u16);
                w.queue_edit(Edit::dig_if(x, y, z, mat));
                w.flush();
                assert_eq!(w.material(x, y, z), 0);
                let amount = [420u64, 640, 300][i % 3];
                assert!(net.resolve(p, mat, amount));
                goals.retain(|&other| other != p);
                hits[i] += 1;
                initial[i].get_or_insert(tick);
                mined += amount;
            }
            if let Some((_, amount)) = net.delivery() {
                assert!(net.accept(amount));
                paid += amount;
            }
            assert_eq!(mined, paid + lost + net.cargo().map(|p| p.2).sum::<u64>());
            if tick == 17 || tick == 91 {
                net = replay(&net);
            }
            if hits.iter().all(|&q| q >= 2) && paid > 0 {
                break;
            }
        }
        eprintln!("sites={count} first={initial:?} hits={hits:?} paid={paid} lost={lost}");
        assert!(hits.iter().all(|&q| q >= 2), "starvation: {hits:?}");
        assert!(paid > 0);
    }
}

#[test]
fn one_pickup_rotates_even_when_each_site_can_have_its_own_front() {
    for count in [2usize, 3] {
        let mut goals = Vec::new();
        for (i, width) in [48, 8, 7].into_iter().take(count).enumerate() {
            for x in 0..width {
                goals.push([32 + i as i32 * 96 + x, 3, 48]);
            }
        }
        let mut last = None;
        let mut hits = vec![0; count];
        for _ in 0..6 {
            for _ in 0..count {
                let sites = Sites::new(ROOT, &goals);
                assert!(!sites.contended());
                let p = goals.iter().copied().min_by_key(|&q| sites.order(q, last)).unwrap();
                goals.retain(|&q| q != p);
                hits[((p[0] - 32) / 96) as usize] += 1;
                last = Some(p);
            }
            assert!(hits.iter().all(|q| *q == hits[0]), "unbalanced {hits:?}");
        }
    }
}

#[test]
fn equal_cost_arcs_keep_steps_restore_the_search_and_return_real_cargo() {
    // 161 by 64 to the ore. A cardinal receiver leaves 160 edges.
    // Search includes the start, then growth spends seven edges per tick.
    for (start, goal, side_axis) in [
        ([57, 4, 76], [218, 3, 12], 2usize),
        ([189, 4, 76], [28, 3, 12], 2usize),
        ([76, 4, 189], [12, 3, 28], 0usize),
    ] {
        let mut w = World::new(256, 16, 224, 128, Box::new(Site));
        let mut net = Network::new(
            start,
            Config { search_budget: 9, growth_budget: 7, hops_per_tick: 8, ..config() },
        )
        .unwrap();
        let mut twin = net.clone();
        for tick in 1..=40 {
            net.grow(&w, &[goal]);
            twin.grow(&w, &[goal]);
            assert_eq!(net, twin);
            if tick == 4 || tick == 25 {
                twin = replay(&net);
            }
            if tick < 40 {
                assert!(net.collector(goal).is_none());
            }
        }
        assert_eq!(net.request(), Some(goal));
        assert_eq!(net.nodes.len(), 161);
        let mut total = 0;
        for edge in net.nodes.windows(2) {
            let (p, q) = (edge[0].at, edge[1].at);
            assert!(adjacent(p, q) && clear(&w, p, q));
            total += distance(p, q);
        }
        assert_eq!(total, 96 * 10 + 64 * 14);
        // The second half still contains diagonals. The old path spent all
        // 64 in one straight diagonal followed by 96 cardinal edges.
        assert_eq!(net.nodes[80].at[side_axis].abs_diff(goal[side_axis]), 16);
        let [x, y, z] = goal.map(|v| v as u32);
        let mat = w.material(x, y, z);
        let mass = match mat {
            17 => 420,
            18 => 640,
            _ => panic!("not ore"),
        };
        w.queue_edit(Edit::dig_if(x, y, z, mat));
        w.flush();
        assert_eq!(w.material(x, y, z), 0);
        assert!(net.resolve(goal, mat, mass));
        twin = replay(&net);
        for tick in 1..=20 {
            net.grow(&w, &[]);
            twin.grow(&w, &[]);
            assert_eq!(net, twin);
            if tick < 20 {
                assert_eq!(net.delivery(), None);
            }
        }
        assert_eq!(net.delivery(), Some((mat, mass)));
        assert!(net.accept(mass));
        assert_eq!(net.delivery(), None);
        assert_eq!(net.cargo().count(), 0);
    }
}

struct TrafficBed {
    overhang: bool,
}

impl Generator for TrafficBed {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        match y {
            0..=2 => 2,
            3 => 17,
            4 if self.overhang && (x, z) == (12, 12) => 2,
            5 if self.overhang && (x, z) == (13, 12) => 2,
            _ => 0,
        }
    }
}

const BUSY: Cell = [13, 3, 12];
const FREE: Cell = [12, 3, 13];

fn traffic_bed(overhang: bool) -> (World, Network) {
    let w = World::new(32, 32, 32, 128, Box::new(TrafficBed { overhang }));
    let root = if overhang { [12, 5, 12] } else { ROOT };
    let mut n = Network::new(
        root,
        Config {
            max_nodes: 3,
            ..config()
        },
    )
    .unwrap();
    let ground = Surface::new(&w, None, &n);
    n.append(ground, [13, 4, 12], 1);
    n.append(ground, [14, 4, 12], 2);
    n.reconnect();
    assert_eq!(n.nodes[1].connected, !overhang);
    n.packets.push_back(Packet {
        id: if overhang { 1 } else { 2 },
        material: 17,
        amount: 420,
    });
    (w, n)
}

#[test]
fn mycelium_traffic_reselects_before_dig_and_replays_only_one_reservation() {
    let (w, mut n) = traffic_bed(false);
    let mut twin = replay(&n);
    n.grow(&w, &[BUSY, FREE]);
    twin.grow(&w, &[FREE, BUSY]);
    assert_eq!(n, twin);
    assert_eq!(n.cargo().next().unwrap().0, [13, 4, 12]);
    let mut twin = replay(&n);
    assert_eq!(n.request(), Some(FREE));
    assert_eq!(twin.request(), Some(FREE));
    assert_eq!(n.request(), None);
    assert!(n.resolve(FREE, 17, 420));
    assert_eq!(n.cargo().map(|p| p.2).sum::<u64>(), 840);
    assert!(n.cut([13, 4, 12]));
    assert_eq!(n.take_stranded(), Some(([13, 4, 12], 17, 420)));
    assert!(n.take_stranded().is_none());
    assert_eq!(n.delivery(), Some((17, 420)));
}

#[test]
fn mycelium_traffic_single_face_waits_one_hop_at_capacity_and_excludes_root() {
    let (w, mut n) = traffic_bed(false);
    n.cfg.packet_limit = 1;
    let goals = [[12, 3, 12], BUSY];
    n.grow(&w, &goals);
    assert!(n.offer.is_none());
    assert!(n.last_source.is_none());
    let mut n = replay(&n);
    n.grow(&w, &goals);
    assert_eq!(n.delivery(), Some((17, 420)));
    assert!(n.accept(420));
    assert_eq!(n.request(), Some(BUSY));
    assert!(n.resolve(BUSY, 17, 420));
    assert!(n.take_stranded().is_none());
    assert_eq!(n.cargo().map(|p| p.2).sum::<u64>(), 420);
}

#[test]
fn mycelium_traffic_stranded_packet_prefers_alternative_but_cannot_lock_last_face() {
    let (mut w, mut n) = traffic_bed(true);
    n.grow(&w, &[BUSY, FREE]);
    assert_eq!(n.request(), Some(FREE));
    assert!(n.resolve(FREE, 0, 0));
    let mut n = replay(&n);
    n.grow(&w, &[BUSY]);
    assert_eq!(n.request(), Some(BUSY));
    w.queue_edit(Edit::dig_if(13, 3, 12, 17));
    w.flush();
    assert!(n.resolve(BUSY, 17, 420));
    n.grow(&w, &[]);
    assert_eq!(n.take_stranded(), Some(([13, 4, 12], 17, 420)));
    assert!(n.take_stranded().is_none());
    assert_eq!(n.delivery(), Some((17, 420)));
}
