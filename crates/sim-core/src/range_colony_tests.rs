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
    });
    m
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
    r.step();
    let v = r.colony_view().unwrap();
    assert_eq!(raw(&r.world, ORE), 0);
    assert_eq!(v.cargo.len(), 1);
    assert_eq!((v.mined, v.delivered), (per, 0));
    assert_eq!(r.matter.economy.stock(0), bank);
    assert_eq!(r.matter.economy.ledger.initial(), mass + per);
    assert_eq!(v.tick, r.tick);
    r.export_published_frame(&mut frame);
    reader.apply_published_frame(&mut frame);
    assert_eq!(reader.colony_view().unwrap().cargo, v.cargo);
    let mut b = restore(&r);
    for _ in 0..10 {
        step_pair(&mut r, &mut b);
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
