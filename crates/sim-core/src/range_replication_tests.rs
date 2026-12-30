use super::*;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef};
use modding::range_frontier::{Contest, Faction};

const HUB: usize = 1;
const ORE: [u32; 3] = [900, 15, 800];

fn scene() -> BlastRange {
    scene_with_pace(None)
}

fn scene_with_pace(drill_permille: Option<u16>) -> BlastRange {
    let mut layout =
        RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
    layout.size = [1600, 384, 1600];
    layout.clear_min = [1, 1];
    layout.clear_max = [1599, 1599];
    layout.ground_level = 16;
    layout.units = vec![
        RangeUnitDef {
            kind: K::Commander,
            allied: true,
            at: [550, 16, 420],
            weapon: None,
        },
        RangeUnitDef {
            kind: K::GrebenStorage,
            allied: true,
            at: [550, 16, 800],
            weapon: None,
        },
        RangeUnitDef {
            kind: K::Commander,
            allied: false,
            at: [1340, 16, 1300],
            weapon: None,
        },
        RangeUnitDef {
            kind: K::SkobaDrone,
            allied: true,
            at: [720, 16, 640],
            weapon: None,
        },
    ];
    layout.blocks = vec![
        RangeBlock {
            min: [0; 3],
            max: [1600, 384, 1600],
            material: 0,
        },
        RangeBlock {
            min: [0; 3],
            max: [1600, 16, 1600],
            material: 1,
        },
        RangeBlock {
            min: ORE.map(|v| v as i32),
            max: [if drill_permille.is_some() { 909 } else { 901 }, 16, 801],
            material: 17,
        },
    ];
    let contest = Contest {
        player: Faction::Terrans,
        rival: Faction::Cybers,
        drill_permille,
        ..Contest::stock()
    };
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut r = BlastRange::with_layout(config, contest.deploy(layout).unwrap()).unwrap();
    r.set_navigation_workers(1);
    r.set_physics_workers(1);
    r.start_battle().unwrap();
    r.frontier_industry();
    r.construction_phase();
    assert_eq!(r.replication.heads(true).len(), 1);
    assert!(r.replication.heads(true)[0].powered);
    assert!(r.replication.heads(true)[0].ore_only);
    r
}

fn cut(r: &mut BlastRange) {
    r.dig_phase();
    r.world.flush();
    r.credit_digs();
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn frontier_pace_reserves_only_real_ore_after_restore() {
    let mut a = scene_with_pace(Some(4));
    let mut b = BlastRange::restore(a.config, &a.snapshot()).expect("paced station");
    let raw = a.matter.economy.per_voxel(17);
    for r in [&mut a, &mut b] {
        let rules = r.layout.as_ref().unwrap().frontier.unwrap();
        assert_eq!(rules.drill_permille, Some(4));
        let rate = r
            .mining()
            .unwrap()
            .data()
            .kind(K::Commander)
            .unwrap()
            .dig_edits_per_tick;
        let cuts = rules.drill_limit(rate, r.tick);
        assert!((1..9).contains(&cuts));
        r.dig_phase();
        assert_eq!(r.mining().unwrap().reserved(HUB), raw * u64::from(cuts));
        assert_eq!(r.mining().unwrap().mined, 0);
        r.world.flush();
        r.credit_digs();
        assert_eq!(r.mining().unwrap().mined, raw * u64::from(cuts));
        assert!(r.matter.economy.ledger.balanced());
    }
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
fn replication_local_ore_is_reserved_refined_once_and_replays() {
    let mut a = scene();
    let mut b = BlastRange::restore(a.config, &a.snapshot()).expect("funded mining pass");
    let before = a.side_store(true).unwrap().0;
    let raw = a.matter.economy.per_voxel(17);
    let (num, den, _) = a.mining().unwrap().data().conversion_for(17).unwrap();
    let expected = raw * num / den;
    let [x, y, z] = ORE;
    for r in [&mut a, &mut b] {
        r.dig_phase();
        assert_eq!(r.mining().unwrap().reserved(HUB), raw);
        assert_eq!(r.side_store(true).unwrap().0, before);
        r.world.flush();
        r.credit_digs();
        assert_eq!(r.world.material(x, y, z), 0);
        assert_eq!(r.mining().unwrap().mined, raw);
        assert_eq!(r.mining().unwrap().reserved(HUB), 0);
        assert_eq!(r.side_store(true).unwrap().0, before + expected);
        let plan = &r.replication.sides[1];
        assert_eq!(plan.allowance, expected * u64::from(plan.share));
        cut(r);
        assert_eq!(r.mining().unwrap().mined, raw);
    }
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
fn replication_yields_to_prior_edits_manual_hold_and_destroyed_equipment() {
    let mut r = scene();
    let [x, y, z] = ORE;
    r.world.queue_dig(x, y, z);
    r.world.queue_edit(voxel::Edit::put(x, y, z, 17));
    cut(&mut r);
    assert_eq!(r.world.material(x, y, z), 17);
    assert_eq!(r.mining().unwrap().mined, 0);
    assert!(r.battle_order(HUB, Order::Hold, None));
    r.frontier_industry();
    cut(&mut r);
    assert_eq!(r.mining().unwrap().mined, 0);
    assert!(r.battle_order(HUB, Order::Auto, None));
    r.frontier_industry();
    r.construction_phase();
    assert_eq!(r.replication.heads(true).len(), 1);
    r.units[HUB].status.alive = false;
    cut(&mut r);
    assert_eq!(r.world.material(x, y, z), 17);
    assert_eq!(r.mining().unwrap().mined, 0);
}

#[test]
fn replication_full_store_and_disconnected_grid_protect_the_face() {
    let mut r = scene();
    let store = r.mining().unwrap().haul().unwrap().store(true);
    let room = r.matter.economy.ledger.room(store);
    assert_eq!(r.matter.economy.ledger.generate(store, room), room);
    cut(&mut r);
    assert_eq!(r.mining().unwrap().mined, 0);
    r.matter
        .economy
        .ledger
        .transfer(store, r.matter.economy.ground, room);
    r.units[0].status.alive = false;
    r.construction_phase();
    assert!(!r.replication.heads(true)[0].powered);
    cut(&mut r);
    assert_eq!(r.mining().unwrap().mined, 0);
}

#[test]
fn replication_excessive_debits_cannot_create_new_project_credit() {
    for paid in [5, 6, u64::MAX] {
        let mut book = Replication::default();
        let plan = &mut book.sides[1];
        plan.project = Some((13, 0));
        plan.share = 50;
        book.credit(true, 10);
        assert_eq!(book.project_limit(true, 13), 5);
        book.pay_project(true, 12, 5);
        assert_eq!(book.project_limit(true, 13), 5);
        book.pay_project(true, 13, paid);
        assert_eq!(book.sides[1].allowance, 0);
        assert_eq!(book.project_limit(true, 13), 0);
    }
}

#[test]
fn replication_spends_only_earned_share_and_cancellation_stops_a_replacement() {
    let mut r = scene();
    assert!(r.units[3].status.alive);
    let batch = r.economic_rules().drone_batch;
    let store = r.mining().unwrap().haul().unwrap().store(true);
    r.matter.economy.ledger.generate(store, batch);
    r.frontier_industry();
    assert!(r.replication.sides[1].project.is_none());
    let share = u64::from(r.replication.sides[1].share);
    r.replication.credit(true, (batch * 100).div_ceil(share));
    r.frontier_industry();
    let (site, home) = r.replication.sides[1]
        .project
        .expect("first paid load starts expansion");
    let site = usize::from(site);
    assert_eq!(usize::from(home), HUB);
    assert_eq!(r.growth_payment_limit(true, site), batch);
    assert_eq!(r.construction_site_state(site).unwrap().delivered, 0);
    assert_eq!(r.matter.economy.ledger.held(store), batch);
    r.units[HUB].status.alive = false;
    assert_eq!(r.growth_payment_limit(true, site), 0);
    r.units[HUB].status.alive = true;
    assert!(r.cancel_construction_plan(site).accepted());
    r.frontier_industry();
    assert!(r.replication.sides[1].project.is_none());
    assert_eq!(r.construction_sites().len(), 1);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn replication_rejects_forged_heads_and_foreign_projects() {
    let mut r = scene();
    assert_eq!(r.validate_replication(), Some(()));
    let saved = r.replication.clone();
    r.replication.sides[1].heads[0].slot = 0;
    assert_eq!(r.validate_replication(), None);
    r.replication = saved.clone();
    r.replication.sides[1].heads[0].center = [1500, 200];
    assert_eq!(r.validate_replication(), None);
    r.replication = saved.clone();
    let foreign = r
        .create_construction_site(K::GrebenStorage, false, [550, 16, 1200])
        .unwrap();
    r.replication.sides[1].project = Some((foreign as u16, HUB as u16));
    assert_eq!(r.validate_replication(), None);
    r.replication = saved;
    let head = r.replication.sides[1].heads[0];
    r.replication.sides[0].heads.push(head);
    let mut b = Blob::new();
    r.replication.save(&mut b);
    assert!(Replication::read(&mut Scan::new(&b.v), r.units.len()).is_none());
}
