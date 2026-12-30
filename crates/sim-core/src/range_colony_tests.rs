use super::*;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeBlock, RangeLayout},
    range_colony::Attack,
};

const ROOT: Cell = [48, 16, 60];
const ORE: Cell = [56, 15, 60];

fn scene() -> RangeLayout {
    let mut m =
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    m.blocks = vec![RangeBlock {
        min: ORE,
        max: [57, 16, 61],
        material: 17,
    }];
    m.colony = Some(Seed {
        root: ROOT,
        reach: 42,
        surveyed: true,
        allied: true,
        max_nodes: 160,
        search_budget: 96,
        growth_budget: 16,
        packet_limit: 3,
        hops_per_tick: 1,
        reinforcement: 10,
        decay: 1,
        attack: Attack::Off,
        step_ticks: 2,
        seize_ticks: 24,
        growth: None,
    });
    m
}
#[test]
fn colony_growth_profile_limits_first_scent_and_survives_a_round_trip() {
    use modding::range_colony::Growth;

    let mut map = scene();
    assert!(!map.to_ron().unwrap().contains("growth:"));
    let local = Growth { smell: 3, range_limit: 7, fork_interval: 9, ..Growth::stock() };
    let seed = map.colony.unwrap();
    let authored = Seed { growth: Some(local), ..seed };
    assert!(authored.validate(&map).is_err()); // Surveyed mode has no tips.
    let blind = Seed { surveyed: false, ..authored };
    let bad = Growth { range_limit: 2, ..local };
    assert!(Seed { growth: Some(bad), ..blind }.validate(&map).is_err());
    map.colony = Some(blind);
    let raw = map.to_ron().unwrap();
    let loaded = RangeLayout::from_ron(&raw).unwrap();
    assert_eq!(loaded.colony, Some(blind));
    let mut r = BlastRange::with_layout(cfg(), loaded).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    let c = r.colony.as_ref().unwrap();
    assert!(c.faces.is_empty());
    assert_eq!(c.net.sensors()[0].radius, 3);
    r.start_battle().unwrap();
    for _ in 0..4 {
        r.step();
    }
    let mut saved = restore(&r);
    let recorded = saved.colony.as_ref().unwrap();
    assert_eq!(recorded.net.growth_profile(), Some(local));
    assert!(recorded.net.sensors().iter().all(|s| s.radius <= 7));
    for _ in 0..12 {
        step_pair(&mut r, &mut saved);
    }
}

// Two recorded tangencies to the same thin lens, moved only in height.
// Its procedural outline depends on XZ and the seed, not on the height.
fn tangent_lens(root: Cell, radius: u16, covered: bool) -> BlastRange {
    use modding::{range::OreLenses, range_colony::Growth};
    let mut map = scene();
    map.size[2] = 448;
    let hf = map.heightfield.as_mut().unwrap();
    hf.size = [4, 7];
    hf.heights.resize(28, 16);
    hf.materials.resize(28, 0);
    map.ore_lenses = Some(OreLenses::new(39101));
    map.blocks[0] = RangeBlock {
        min: [107, 15, 313],
        max: [135, 16, 363],
        material: 18,
    };
    if covered {
        map.blocks.push(RangeBlock {
            min: [107, 16, 313],
            max: [135, 17, 363],
            material: 6,
        });
    }
    let local = Growth { smell: radius, range_limit: radius, ..Growth::stock() };
    map.colony = Some(Seed {
        root,
        reach: 120,
        surveyed: false,
        growth: Some(local),
        ..map.colony.unwrap()
    });
    let mut r = BlastRange::with_layout(cfg(), map).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r
}

#[test]
fn colony_tangent_probe_finds_live_ore_when_the_inward_ray_misses() {
    let mut r = tangent_lens([152, 16, 266], 60, false);
    let map = r.layout.as_ref().unwrap();
    let b = &map.blocks[0];
    let c = r.colony.as_ref().unwrap();
    let s = c.net.sensors()[0];
    assert!(!s.contains(map.block_top_toward(b, 152, 266)));
    assert!(s.contains([116, 15, 313]));
    assert_eq!(raw(&r.world, [116, 15, 313]), 18);
    assert_eq!(c.faces.len(), 1);
    let p = c.faces[0];
    assert!(s.contains(p) && s.contains([p[0], p[1] + 1, p[2]]));
    assert!(face(&r.world, map.colony.unwrap(), p));
    r.start_battle().unwrap();
    let mut loaded = restore(&r);
    step_pair(&mut r, &mut loaded);
}

#[test]
fn colony_tangent_probe_respects_cover_and_the_actual_sphere() {
    for (root, radius, covered) in [([107, 16, 290], 24, false), ([152, 16, 266], 60, true)] {
        let r = tangent_lens(root, radius, covered);
        let c = r.colony.as_ref().unwrap();
        assert!(c.faces.is_empty());
        let s = c.net.sensors()[0];
        let map = r.layout.as_ref().unwrap();
        let b = &map.blocks[0];
        assert!(s.contains([root[0].min(134), 15, 313]));
        for phase in 0..32 {
            if let Some(p) = edge_probe(b, root, s.radius, phase) {
                assert!(s.contains(p) && s.contains([p[0], p[1] + 1, p[2]]));
                assert!(!face(&r.world, map.colony.unwrap(), p));
            }
        }
    }
}

fn cfg() -> ExplosionConfig {
    ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap()
}
fn realm() -> BlastRange {
    let mut r = BlastRange::with_layout(cfg(), scene()).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_battle().unwrap();
    r
}
fn restore(r: &BlastRange) -> BlastRange {
    let bin = r.snapshot();
    let mut other = BlastRange::restore(r.config, &bin).expect("saved colony");
    other.set_physics_workers(1);
    other.set_navigation_workers(1);
    assert_eq!(other.state_hash(), r.state_hash());
    other
}
fn step_pair(a: &mut BlastRange, b: &mut BlastRange) {
    a.step();
    b.step();
    assert_eq!(a.state_hash(), b.state_hash());
    assert!(a.matter.economy.ledger.balanced());
}
#[test]
fn colony_credits_once_after_cas_then_transports_and_publishes() {
    let mut r = realm();
    let mut frame = crate::blast::published_frame::PublishedSimFrame::new();
    let mut reader = r.build_replica().unwrap();
    let per = r.matter.economy.per_voxel(17);
    let mass = r.matter.economy.ledger.initial();
    let bank = r.matter.economy.stock(0);
    assert_eq!(r.colony_view().unwrap().sources, vec![(ORE, 17)]);
    assert!(r.colony_pickup().is_none());
    r.step();
    let v = r.colony_view().unwrap();
    assert_eq!(raw(&r.world, ORE), 0);
    assert_eq!(v.cargo.len(), 1);
    let event = r.colony_pickup().unwrap();
    assert_eq!((event.tick, event.source, event.material, event.amount), (r.tick, ORE, 17, per));
    assert_eq!(event.packet_index, 0);
    let carrier = &v.nodes[event.carrier as usize];
    assert!(carrier.live && carrier.connected);
    assert_eq!(v.cargo[event.packet_index], (carrier.at, 17, per));
    assert_eq!((v.mined, v.delivered), (per, 0));
    assert_eq!(r.matter.economy.stock(0), bank);
    assert_eq!(r.matter.economy.ledger.initial(), mass + per);
    assert_eq!(v.tick, r.tick);
    r.export_published_frame(&mut frame);
    reader.apply_published_frame(&mut frame);
    assert_eq!(reader.colony_view().unwrap().cargo, v.cargo);
    let mut b = restore(&r);
    assert!(b.colony_pickup().is_none(), "a load must not replay an earlier extraction");
    assert_eq!(r.colony_pickup(), Some(event));
    for _ in 0..10 {
        step_pair(&mut r, &mut b);
        assert!(r.colony_pickup().is_none() && b.colony_pickup().is_none());
    }
    let v = r.colony_view().unwrap();
    assert_eq!((v.mined, v.delivered), (per, per));
    assert_eq!(r.matter.economy.stock(0), bank + per);
    assert_eq!(r.matter.economy.ledger.initial(), mass + per);
    r.export_published_frame(&mut frame);
    reader.apply_published_frame(&mut frame);
    assert!(reader.colony_view().unwrap().cargo.is_empty());
    assert_eq!(reader.colony_view().unwrap().delivered, per);
}

#[test]
fn colony_yields_to_prior_removal_and_never_charges_a_replacement() {
    let mut r = realm();
    let [x, y, z] = ORE.map(|n| n as u32);
    let base = r.matter.economy.ledger.initial();
    let per = r.matter.economy.per_voxel(17);
    r.world.queue_transfer(Edit::pulverize_if(x, y, z, 17));
    let mut b = restore(&r);
    step_pair(&mut r, &mut b);
    let cv = r.colony_view().unwrap();
    assert_eq!(cv.mined, 0);
    assert!(r.colony_pickup().is_none());
    assert!(cv.cargo.is_empty());
    assert!(r.colony.as_ref().unwrap().net.pending().is_none());
    assert_eq!(r.matter.economy.ledger.initial(), base + per);
    let mut r = realm();
    r.world.queue_transfer(Edit::pulverize_if(x, y, z, 17));
    r.world.queue_edit(Edit::put(x, y, z, 17));
    assert_eq!(r.world.projected_material(x, y, z), 17);
    r.step();
    assert_eq!(raw(&r.world, ORE), 17);
    assert_eq!(r.colony_view().unwrap().mined, 0);
    r.step();
    assert_eq!(r.colony_view().unwrap().mined, per);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn colony_does_not_credit_a_missing_reservation_or_fake_pipeline() {
    let mut r = realm();
    r.colony_grow();
    assert_eq!(r.colony.as_ref().unwrap().net.pending(), Some(ORE));
    assert!(BlastRange::restore(r.config, &r.snapshot()).is_none());
    r.world.flush();
    assert!(BlastRange::restore(r.config, &r.snapshot()).is_none());
    r.colony_credit();
    r.tick += 1;
    let c = r.colony.as_mut().unwrap();
    c.delivered += 1;
    c.mined += 1;
    let p = c.pipe;
    r.matter.economy.ledger.reveal(p, 1);
    assert!(BlastRange::restore(r.config, &r.snapshot()).is_none());
}

#[test]
fn colony_keeps_the_undelivered_part_and_releases_only_available_capacity() {
    let mut r = realm();
    let e = &mut r.matter.economy;
    let stock = e.banks[0].stock;
    let amount = e.per_voxel(17);
    let fill = e.ledger.room(stock) - 7;
    e.ledger.reveal(e.ground, fill);
    assert_eq!(e.ledger.transfer(e.ground, stock, fill), fill);
    for _ in 0..10 {
        r.step();
    }
    let v = r.colony_view().unwrap();
    assert_eq!(v.delivered, 7);
    assert_eq!(v.cargo, vec![(ROOT, 17, amount - 7)]);
    let mut b = restore(&r);
    for a in [&mut r, &mut b] {
        assert_eq!(
            a.matter
                .economy
                .ledger
                .sink(stock, amount, Sink::ContainerBreach),
            amount
        );
    }
    step_pair(&mut r, &mut b);
    assert_eq!(r.colony_view().unwrap().delivered, amount);
}

#[test]
fn colony_reconnects_at_a_real_cut_and_actually_loses_destroyed_cargo() {
    let mut r = realm();
    r.step();
    let per = r.matter.economy.per_voxel(17);
    let at = r.colony_view().unwrap().cargo[0].0;
    let breach = r.matter.economy.ledger.sunk(Sink::ContainerBreach);
    r.colony_hit([51, 15, 60]);
    assert!(
        !r.colony
            .as_ref()
            .unwrap()
            .net
            .nodes()
            .iter()
            .find(|n| n.at == at)
            .unwrap()
            .connected
    );
    let mut b = restore(&r);
    for _ in 0..24 {
        step_pair(&mut r, &mut b);
    }
    assert_eq!(r.colony_view().unwrap().delivered, per);
    assert_eq!(r.matter.economy.ledger.sunk(Sink::ContainerBreach), breach);
    let mut r = realm();
    r.step();
    r.colony_hit(at);
    assert_eq!(r.colony.as_ref().unwrap().lost, per);
    for _ in 0..4 {
        r.step();
    }
    assert_eq!(r.colony_view().unwrap().delivered, 0);
    assert_eq!(
        r.matter.economy.ledger.sunk(Sink::ContainerBreach),
        breach + per
    );
    assert_eq!(r.colony.as_ref().unwrap().lost, per);
    assert!(r.matter.economy.ledger.balanced());
    restore(&r);
}

#[test]
fn colony_anchors_follow_a_rebased_map_and_malformed_roots_fail() {
    let rebased = scene().with_ground_level(48).unwrap();
    assert_eq!(rebased.colony.unwrap().root[1], 48);
    assert_eq!(rebased.blocks[0].min[1], 47);
    let mut m = scene();
    m.colony.as_mut().unwrap().root[1] += 1;
    assert!(BlastRange::with_layout(cfg(), m).is_err());
    let mut m = scene();
    m.colony.as_mut().unwrap().packet_limit = 0;
    assert!(m.validate().is_err());
}

#[test]
fn colony_probe_reaches_the_only_cell_and_uses_the_short_surface_path() {
    let m = RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    let mut a = BlastRange::with_layout(cfg(), m).unwrap();
    a.set_physics_workers(1);
    a.start_battle().unwrap();
    let mass = a.matter.economy.per_voxel(17);
    for _ in 0..16 {
        a.step();
    }
    let v = a.colony_view().unwrap();
    assert!(v.nodes.len() > 1 && v.nodes.len() < 112 && v.mined == 0);
    let mut b = restore(&a);
    for _ in 0..31 {
        step_pair(&mut a, &mut b);
    }
    let v = a.colony_view().unwrap();
    assert_eq!(v.nodes.len(), 112);
    assert!(v.nodes.iter().all(|n| n.at[1..] == [16, 60]));
    assert_eq!(v.delivered, mass);
    assert!(v.cargo.is_empty() && v.sources.is_empty());
}

fn guard_probe(m: RangeLayout) -> BlastRange {
    let mut r = BlastRange::with_layout(cfg(), m).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_battle().unwrap();
    r
}

fn guard_projection(r: &BlastRange, b: &BlastRange) {
    let (v, w) = (r.colony_view().unwrap(), b.colony_view().unwrap());
    assert_eq!((v.tick, w.tick), (r.tick, r.tick));
    assert_eq!(v.root, w.root);
    assert_eq!(v.nodes, w.nodes);
    assert_eq!(v.sources, w.sources);
    assert_eq!(v.cargo, w.cargo);
    assert_eq!((v.mined, v.delivered), (w.mined, w.delivered));
    assert_eq!(v.attacks.len(), w.attacks.len());
    for (a, z) in v.attacks.iter().zip(&w.attacks) {
        assert_eq!((a.unit, a.anchor, a.kind), (z.unit, z.anchor, z.kind));
        assert_eq!((a.progress, a.captured), (z.progress, z.captured));
        assert_eq!(a.surface, z.surface);
        assert_eq!(a.bore, z.bore);
    }
    for sim in [r, b] {
        let c = sim.colony.as_ref().unwrap();
        let view = sim.colony_view().unwrap();
        let held = view.cargo.iter().map(|&(_, _, amount)| amount).sum::<u64>();
        let ledger = &sim.matter.economy.ledger;
        assert_eq!(held, ledger.held(c.pipe));
        assert_eq!(view.mined, held + view.delivered + c.lost);
        assert!(ledger.balanced());
    }
}

#[test]
fn colony_restored_capture_admits_player_move_and_the_same_hull_travels() {
    use crate::blast::battle::Order;
    let mut m =
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    // The normal probe strand crosses both tracks. No forced contact,
    // team mutation or injected movement. Keep the other idle tank as a guard.
    m.units.push(m.units[1].clone());
    m.unit_yaws.push(2);
    m.units[1].at = [113, 16, 63];
    m.unit_yaws[1] = 1;
    let seed = m.colony.as_mut().unwrap();
    seed.attack = Attack::Seize;
    seed.step_ticks = 1;
    seed.seize_ticks = 6;
    let mut r = guard_probe(m);
    let goal = Some([113, 139]);
    assert!(!r.battle_order(1, Order::Move, goal));
    let container = r.matter.body_container(1);
    let armour = r.matter.economy.ledger.held(container);
    for _ in 0..440 {
        r.step();
        if r.allied(1) {
            break;
        }
    }
    assert!(r.allied(1) && !r.allied(2));
    assert!(r.matter.economy.ledger.held(container) < armour);
    assert!(r.colony_view().unwrap().attacks.iter().any(|a| {
        a.unit == 1 && a.kind == AttackKind::Seize && a.captured && a.progress == u16::MAX
    }));
    let mut b = restore(&r);
    guard_projection(&r, &b);
    let before = r.units[1].motion.pos[2].to_int_trunc();
    for sim in [&mut r, &mut b] {
        assert_eq!(sim.matter.body_container(1), container);
        assert_eq!(sim.battle.actors[1].order, Order::Hold);
        assert!(!sim.battle_order(2, Order::Move, goal));
        assert!(sim.battle_order(1, Order::Move, goal));
    }
    for _ in 0..88 {
        r.step();
        b.step();
    }
    assert_eq!(r.state_hash(), b.state_hash());
    guard_projection(&r, &b);
    assert!(b.colony_view().unwrap().attacks.is_empty());
    assert!(b.allied(1) && b.units[1].status.alive);
    assert!(b.units[1].motion.pos[2].to_int_trunc() > before + 4);
    let saved = restore(&b);
    assert!(saved.allied(1) && !saved.allied(2));
}

#[test]
fn colony_bore_replays_from_a_wounded_live_core_through_physical_destruction() {
    // The same natural contact as the control-transfer test. Only the attack
    // mode changes. The probe's authored interval and original hull are used.
    let mut map =
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    map.units.push(map.units[1].clone());
    map.unit_yaws.push(2);
    map.units[1].at = [113, 16, 63];
    map.unit_yaws[1] = 1;
    map.colony.as_mut().unwrap().attack = Attack::Bore;
    let mut r = guard_probe(map);
    let container = r.matter.body_container(1);
    let initial = r.matter.economy.ledger.held(container);
    let wounded = |world: &BlastRange| {
        let u = &world.units[1];
        u.status.alive && u.integrity.core < fx::Fx::ONE
            && world.colony_view().unwrap().attacks.iter().any(|a| {
                a.unit == 1 && a.kind == AttackKind::Bore && !a.captured
            })
    };
    for _ in 0..880 {
        r.step();
        if wounded(&r) { break; }
    }
    assert!(wounded(&r));
    let partial = r.matter.economy.ledger.held(container);
    assert!(partial < initial);
    let mut saved = restore(&r);
    guard_projection(&r, &saved);
    assert!(wounded(&saved));
    for _ in 0..880 {
        step_pair(&mut r, &mut saved);
        if !r.units[1].status.alive { break; }
    }
    guard_projection(&r, &saved);
    for sim in [&r, &saved] {
        assert!(!sim.units[1].status.alive && !sim.allied(1));
        assert!(sim.units[2].status.alive);
        assert!(sim.battle.actors.iter().all(|actor| actor.fired == 0));
        assert!(sim.matter.economy.ledger.held(container) < partial);
        assert!(sim.matter.economy.ledger.balanced());
    }
    let after = restore(&saved);
    assert!(!after.units[1].status.alive);
    guard_projection(&saved, &after);
}

#[test]
fn colony_pipeline_survives_replay_across_a_real_ground_shot() {
    use crate::blast::battle::Order;
    use modding::range::{RangeLoadout, RangeUnitKind};
    let mut m =
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    m.units[0].kind = RangeUnitKind::Tank;
    m.units[0].at = [206, 16, 60];
    m.units[0].weapon = Some(RangeLoadout::Blast);
    m.unit_yaws[0] = 2;
    // Keep the finite deposit's only packet in transit during the flight.
    m.colony.as_mut().unwrap().hops_per_tick = 1;
    let mut r = guard_probe(m);
    let amount = r.matter.economy.per_voxel(17);
    let stock = r.matter.economy.stock(0);
    for _ in 0..50 {
        r.step();
        if r.colony_view().unwrap().mined != 0 {
            break;
        }
    }
    assert_eq!(r.colony_view().unwrap().mined, amount);
    assert!(r.battle_order(0, Order::Ground([87, 15, 60]), None));
    for _ in 0..80 {
        r.step();
        if !r.battle.rounds.is_empty() {
            break;
        }
    }
    assert!(r.battle.rounds.iter().any(|round| round.owner == 0));
    assert_eq!(r.colony_view().unwrap().cargo.len(), 1);
    assert!(r.battle_order(0, Order::Hold, None));
    let mut b = restore(&r);
    guard_projection(&r, &b);
    let mut impact_tick = None;
    for _ in 0..180 {
        r.step();
        b.step();
        guard_projection(&r, &b);
        if !r.battle.impacts.is_empty() {
            assert!(impact_tick.is_none());
            impact_tick = Some(r.tick);
            assert_eq!(r.state_hash(), b.state_hash());
            // Restore again after collision, during the damage/recovery phase.
            b = restore(&r);
            guard_projection(&r, &b);
        }
        if impact_tick.is_some_and(|t| r.tick >= t + 12)
            && r.colony_view().unwrap().cargo.is_empty()
        {
            break;
        }
    }
    assert!(impact_tick.is_some());
    assert_eq!(r.state_hash(), b.state_hash());
    assert_eq!(b.battle.actors[0].fired, 1);
    let v = b.colony_view().unwrap();
    assert!(v.nodes.iter().any(|n| !n.live && n.at[2] == 60));
    assert_eq!(v.mined, amount);
    assert_eq!(b.matter.economy.stock(0), stock + v.delivered);
    assert!(v.cargo.is_empty());
    assert_eq!(v.delivered + b.colony.as_ref().unwrap().lost, amount);
}

#[test]
fn colony_full_pipeline_reuses_the_same_gap_and_pays_only_once_after_restore() {
    let mut m = scene();
    m.colony.as_mut().unwrap().max_nodes = 8;
    let mut r = guard_probe(m);
    let bank = r.matter.economy.stock(0);
    let amount = r.matter.economy.per_voxel(17);
    let sunk = r.matter.economy.ledger.sunk(Sink::ContainerBreach);
    r.step();
    assert_eq!(r.colony_view().unwrap().nodes.len(), 8);
    for x in (50..=55).rev() {
        assert_eq!(r.colony_view().unwrap().cargo, vec![([x, 16, 60], 17, amount)]);
        // Exercise the same collision hook as a ground hit. The separate
        // ground-shot test covers arrival through the ballistic solver.
        r.colony_hit([49, 15, 60]);
        assert!(!r.colony.as_ref().unwrap().net.nodes()[1].live);
        let mut b = restore(&r);
        step_pair(&mut r, &mut b);
        guard_projection(&r, &b);
        let view = r.colony_view().unwrap();
        assert_eq!((view.mined, view.delivered), (amount, 0));
        assert_eq!(view.nodes.len(), 8);
        assert!(view.nodes.iter().all(|n| n.connected));
        assert_eq!(r.matter.economy.stock(0), bank);
    }
    let mut b = restore(&r);
    for _ in 0..3 {
        step_pair(&mut r, &mut b);
        guard_projection(&r, &b);
    }
    let view = r.colony_view().unwrap();
    assert_eq!((view.mined, view.delivered), (amount, amount));
    assert!(view.cargo.is_empty());
    assert_eq!(r.matter.economy.stock(0), bank + amount);
    assert_eq!(r.matter.economy.ledger.sunk(Sink::ContainerBreach), sunk);
}

#[test]
fn colony_full_shortlist_still_discovers_a_distant_face_and_protects_live_goals() {
    let mut m = scene();
    let seed = m.colony.unwrap();
    let far = [22, 15, 60];
    m.blocks = vec![
        RangeBlock { min: [59,15,55], max: [75,16,71], material: 17 },
        RangeBlock { min: far, max: [23,16,61], material: 18 },
    ];
    let mut sim = BlastRange::with_layout(cfg(),m).unwrap();
    let mut c = sim.colony.take().unwrap();
    c.faces.clear();
    for x in 59..75 {
        for z in 55..71 {
            c.consider(&sim.world, seed, [x,15,z]);
        }
    }
    assert_eq!(c.faces.len(), MAX_FACES);
    c.net.grow(&sim.world, &c.faces);
    let seeking: Vec<_> = c.faces.iter().copied().filter(|&p| c.net.seeking(p)).collect();
    assert!(!seeking.is_empty());
    let x = (far[0] - seed.root[0] + seed.reach as i32) as u32;
    let z = (far[2] - seed.root[2] + seed.reach as i32) as u32;
    let n = grid(seed);
    c.scan = z*n+x;
    c.discover(&sim.world, seed);
    assert_eq!(c.scan, (z*n+x+32*4099)%(n*n));
    assert_eq!(c.faces.len(),MAX_FACES);
    assert!(c.faces.contains(&far));
    assert!(seeking.iter().all(|p| c.faces.contains(p)));
}

#[test]
fn colony_full_shortlist_does_not_starve_an_observed_contact() {
    // Twenty-four samples already share the local six-cell bin. The
    // spatially balanced shortlist cannot admit a twenty-fifth even
    // though it is the only physically reachable ore at the root.
    let mut m = scene();
    let seed = m.colony.as_mut().unwrap();
    seed.surveyed = false;
    seed.max_nodes = 1;
    let seed = *seed;
    let local = [49, 15, 60];
    m.blocks = vec![
        RangeBlock { min: local, max: [50, 16, 61], material: 17 },
        RangeBlock { min: [50, 15, 60], max: [54, 16, 66], material: 18 },
        RangeBlock { min: [54, 15, 48], max: [82, 16, 72], material: 19 },
    ];
    let mut r = BlastRange::with_layout(cfg(), m).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_battle().unwrap();
    let c = r.colony.as_mut().unwrap();
    c.faces.clear();
    for x in 50..54 {
        for z in 60..66 {
            c.consider(&r.world, seed, [x, 15, z]);
        }
    }
    for x in (54..82).step_by(2) {
        for z in 48..72 {
            if c.faces.len() < MAX_FACES {
                c.consider(&r.world, seed, [x, 15, z]);
            }
        }
    }
    assert_eq!(c.faces.len(), MAX_FACES);
    c.consider(&r.world, seed, local);
    assert!(!c.faces.contains(&local));
    let bank = r.matter.economy.stock(0);
    let amount = r.matter.economy.per_voxel(17);
    let mut shadow = restore(&r);
    step_pair(&mut r, &mut shadow);
    assert_eq!(raw(&r.world, local), 0);
    assert_eq!(r.colony_view().unwrap().mined, amount);
    assert_eq!(r.matter.economy.stock(0), bank);
    let mut loaded = restore(&r);
    for _ in 0..6 {
        step_pair(&mut r, &mut loaded);
    }
    let view = r.colony_view().unwrap();
    assert_eq!((view.mined, view.delivered), (amount, amount));
    assert_eq!(r.matter.economy.stock(0), bank + amount);
    assert!(view.cargo.is_empty());
}

#[test]
fn colony_thin_one_probe_discovers_two_distinct_sites_and_keeps_exploring() {
    use modding::range_colony::Growth;
    let mut map = scene();
    // Both first sites are within the same sensor, in separate 16 dm
    // scheduling districts. A third is in reach but outside that sensor.
    let piles = [[24, 15, 60], [72, 15, 60], [88, 15, 60]];
    map.blocks = piles.map(|at| RangeBlock {
        min: at, max: at.map(|v| v+1), material: 17,
    }).to_vec();
    let seed = map.colony.as_mut().unwrap();
    seed.surveyed = false;
    seed.growth = Some(Growth { smell: 32, range_limit: 32, ..Growth::stock() });
    seed.search_budget = 1;
    seed.growth_budget = 1;
    let mut r = BlastRange::with_layout(cfg(), map).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    let c = r.colony.as_ref().unwrap();
    assert_eq!(c.faces.len(), 2);
    assert!(piles[..2].iter().all(|p| c.faces.contains(p)));
    assert!(!c.faces.contains(&piles[2]));
    r.start_battle().unwrap();
    r.step();
    let c = r.colony.as_ref().unwrap();
    assert!(piles[..2].iter().all(|p| c.net.seeking(*p)));
    assert_eq!(c.net.nodes().len(), 2);
    let mut replay = restore(&r);
    for _ in 0..6 {
        step_pair(&mut r, &mut replay);
    }
    let c = r.colony.as_ref().unwrap();
    assert!(!c.faces.contains(&piles[2]));
    assert!(c.net.nodes().len() >= 4);
    assert_eq!(c.mined, 0);
}
