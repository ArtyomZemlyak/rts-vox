use super::*;
use voxel::Generator;

const ROOT: Cell = [128, 4, 128];

struct Floor;
impl Generator for Floor {
    fn material(&self, _: u32, y: u32, _: u32) -> u16 {
        if y < 4 { 2 } else { 0 }
    }
}

fn plain() -> (World, Network) {
    let cfg = Config {
        max_nodes: 4096,
        growth_budget: 72,
        search_budget: 1536,
        packet_limit: 16,
        hops_per_tick: 8,
        reinforcement: 96,
        decay: 1,
    };
    (
        World::new(256, 32, 256, 256, Box::new(Floor)),
        Network::foraging(ROOT, cfg, 124).unwrap(),
    )
}

#[test]
fn mycelium_spread_early_scouts_pay_shared_stems_and_replay() {
    let (w, mut n) = plain();
    let mut replay = None;
    let mut wide = false;
    for t in 1..=24 {
        let old = n.nodes.len();
        n.grow(&w, &[]);
        if let Some(mut other) = replay.take() {
            Network::grow(&mut other, &w, &[]);
            assert_eq!(n, other);
        }
        assert!(n.routes.is_empty() && n.offer.is_none());
        assert!(n.nodes.len() <= old + n.cfg.growth_budget as usize);
        wide |= n.nodes.len() - old > n.cfg.growth_budget as usize / 2;
        // Before retirement, IDs are the order of deposition. Require a
        // real path via earlier stamps only, independent of parent changes
        // and any shortcuts formed after the observed cell was deposited.
        let mut depth = vec![0u32; n.nodes.len()];
        for i in old..n.nodes.len() {
            let node = &n.nodes[i];
            assert!(node.connected && node.scout && !node.flow);
            let shortest = node.links.iter()
                .map(|&j| j as usize)
                .filter(|&j| j < i)
                .map(|j| depth[j] + edge_mm(n.nodes[j].at, node.at))
                .min()
                .expect("every fresh step starts on earlier living tissue");
            assert!(shortest <= FRONT_MM, "t={t} id={i} depth={shortest}");
            depth[i] = shortest;
        }
        if t == 6 || t == 15 {
            let mut bytes = Blob::new();
            n.save(&mut bytes);
            let mut scan = Scan::new(&bytes.v);
            replay = Some(Network::load(&mut scan).unwrap());
            assert_eq!(scan.left(), 0);
            assert_eq!(replay.as_ref(), Some(&n));
        }
    }
    // Many independent shoots can still work in parallel.
    assert!(wide);
}

#[test]
fn mycelium_spread_route_and_bud_cannot_relay_a_fresh_front() {
    let (w, mut n) = plain();
    let goal = [220, 3, 128];
    let sites = Sites::new(ROOT, &[goal]);
    let ground = Surface::new(&w, None, &n);
    let mut pass = Vacancies::for_pass(&n);
    let step = FRONT_MM / 100;
    assert_eq!(n.advance(ground, &[goal], &sites, &mut pass, 1536, 36).1, step);
    let tip = n.routes[0].tip;
    let at = n.nodes[tip as usize].at;
    assert_eq!(pass.prefix_mm(tip), step * 100);
    // Another claimant starts at the best occupied support. It inherits
    // the full fresh cost of this stem even with a separate work budget.
    n.routes.clear();
    assert_eq!(n.advance(ground, &[goal], &sites, &mut pass, 1536, 36).1, 0);
    assert_eq!(n.routes[0].tip, tip);
    // An exhausted explorer remains in the queue, without preventing
    // other shoots from expanding on their own supports.
    let f = n.field.as_mut().unwrap();
    f.leaders[0].id = tip;
    let waiting = f.leaders[0];
    let old = n.nodes.len();
    n.explore(ground, &mut pass, 12);
    assert!(n.field.as_ref().unwrap().leaders.contains(&waiting));
    assert!(n.nodes.len() > old);
    assert_eq!(n.nodes[tip as usize].at, at);
    let mut next = Vacancies::for_pass(&n);
    assert_eq!(next.prefix_mm(tip), 0);
    assert!(n.advance(ground, &[goal], &sites, &mut next, 1536, 36).1 > 0);
}

#[test]
fn mycelium_spread_3d_physical_lengths_are_conservative() {
    assert_eq!(edge_mm(ROOT, [129, 4, 128]), 100);
    assert_eq!(edge_mm(ROOT, [129, 3, 128]), 142);
    assert_eq!(edge_mm(ROOT, [129, 4, 127]), 142);
    assert_eq!(edge_mm(ROOT, [127, 5, 129]), 174);
}
