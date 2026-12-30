use super::*;
use voxel::Generator;

const ROOT: Cell = [128, 4, 128];
struct Plain(Option<Cell>);
impl Generator for Plain {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        if self.0 == Some([x as i32, y as i32, z as i32]) {
            17
        } else if y < 4 {
            2
        } else {
            0
        }
    }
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

#[test]
fn mycelium_guide_does_not_probe_marked_ground_or_mint_extra_steps() {
    let far = [242, 3, 128];
    let ore = World::new(256, 32, 256, 256, Box::new(Plain(Some(far))));
    let empty = World::new(256, 32, 256, 256, Box::new(Plain(None)));
    let mut a = network();
    let mut b = network();
    let mut choices = 0;
    for _ in 0..20 {
        assert!(a.sensors().iter().all(|s| !s.contains(far)));
        let before = a.nodes.len();
        let p = Some([far[0], far[2]]);
        if a.focus_due() {
            choices += 1;
        }
        a.grow_guided(&ore, None, &[], &[], p);
        b.grow_guided(&empty, None, &[], &[], p);
        assert_eq!(a, b);
        assert!(a.nodes.len() <= before + a.cfg.growth_budget as usize);
        assert!(a.routes.is_empty() && a.request().is_none());
        assert!(a.nodes.iter().all(|n| !n.live || n.connected));
        assert!(!a.index.contains_key(&[far[0], 4, far[2]]));
    }
    assert!(choices > 0);
}

#[test]
fn mycelium_guide_changes_a_real_bearing_and_never_selects_a_cut_island() {
    let world = World::new(256, 32, 256, 256, Box::new(Plain(None)));
    let mut n = network();
    let surface = Surface::new(&world, None, &n);
    for x in 129..=150 {
        n.append(surface, [x, 4, 128], n.nodes.len() as Id);
    }
    assert!(n.cut([139, 4, 128]));
    let mut other = n.clone();
    let old = n.nodes.clone();
    n.direct_bud([150, 240], None);
    other.direct_bud([150, 16], None);
    let tip = |q: &Network| q.field.as_ref().unwrap().laterals[0];
    let (a, b) = (tip(&n), tip(&other));
    assert_eq!(a.id, b.id);
    assert!(n.nodes[a.id as usize].connected);
    assert!(n.nodes[a.id as usize].at[0] < 139);
    assert!(COMPASS[a.bearing as usize][1] > 0 && COMPASS[b.bearing as usize][1] < 0);
    assert_eq!(n.nodes, old);
    assert_eq!(other.nodes, old);
    assert_eq!((a.depth, a.age), (1, 0));
}
