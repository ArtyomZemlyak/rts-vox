use super::*;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef};
use modding::range_frontier::{Contest, Faction};

const HUB: usize = 1;
const ORE: [u32; 3] = [900, 15, 800];

fn scene() -> BlastRange {
    scene_with_pace(None)
}

fn scene_with_pace(drill_permille: Option<u16>) -> BlastRange {
    station(drill_permille, true, false)
}

fn station(drill_permille: Option<u16>, side: bool, short: bool) -> BlastRange {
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
    if !side {
        // Swap seats in place, just like Contest::deploy. Letting ownership
        // turn the depot through 180° puts the ore in a reserved crawler bay.
        layout.unit_yaws = (0..layout.units.len()).map(|i| layout.unit_yaw(i)).collect();
        for u in &mut layout.units {
            u.allied = !u.allied;
        }
        layout.idle_enemies = false;
    }
    let mut contest = Contest {
        player: Faction::Terrans,
        rival: Faction::Cybers,
        drill_permille,
        ..Contest::stock()
    };
    if short {
        contest.machine_quota = 1;
    }
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut r = BlastRange::with_layout(config, contest.deploy(layout).unwrap()).unwrap();
    r.set_navigation_workers(1);
    r.set_physics_workers(1);
    r.start_battle().unwrap();
    r.frontier_industry();
    r.construction_phase();
    assert_eq!(r.replication.heads(side).len(), 1);
    assert!(r.replication.heads(side)[0].powered);
    assert!(r.replication.heads(side)[0].ore_only, "seat {side}");
    assert_eq!(r.replication.heads(side)[0].center, [ORE[0] as i32, ORE[2] as i32]);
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

fn fund_expansion(r: &mut BlastRange) -> u64 {
    let batch = r.economic_rules().drone_batch;
    let store = r.mining().unwrap().haul().unwrap().store(true);
    assert_eq!(r.matter.economy.ledger.generate(store, batch), batch);
    let share = u64::from(r.replication.sides[1].share);
    r.replication.credit(true, (batch * 100).div_ceil(share));
    batch
}

fn roundtrip(r: &BlastRange) -> BlastRange {
    let bytes = r.snapshot();
    let copy = BlastRange::restore_serial(r.config, &bytes).expect("industry checkpoint");
    assert_eq!(r.state_hash(), copy.state_hash());
    copy
}

#[test]
fn replication_build_on_own_project_keeps_funded_head_and_replays_cancel() {
    use crate::blast::battle::commands::Command;
    let mut a = scene();
    let batch = fund_expansion(&mut a);
    a.frontier_industry();
    let (site, parent) = a.replication.sides[1].project.unwrap();
    assert_eq!(usize::from(parent), HUB);
    let site = usize::from(site);
    assert!(a
        .execute_command(Command::Order {
            actor: HUB,
            order: Order::Build(site),
            destination: None,
        })
        .accepted());
    assert!(a.live_mine(true, HUB));
    assert!(!a.industrial_idle(HUB));
    assert_eq!(a.growth_payment_limit(true, site), batch);
    let mut b = roundtrip(&a);
    for r in [&mut a, &mut b] {
        r.frontier_industry();
        assert_eq!(r.replication.heads(true).len(), 1);
        assert_eq!(r.growth_payment_limit(true, site), batch);
        assert!(r
            .execute_command(Command::CancelConstruction { site })
            .accepted());
        assert!(r.replication.sides[1].project.is_none());
        assert!(r.replication.sides[1].paused);
    }
    assert_eq!(a.state_hash(), b.state_hash());
    drop(b);
    let mut b = roundtrip(&a);
    for r in [&mut a, &mut b] {
        r.order_plan_phase();
        assert!(r.order_queue(HUB).is_empty());
        r.frontier_industry();
        r.construction_phase();
        assert!(r.replication.heads(true)[0].powered);
        r.step();
        assert!(r.frontier().unwrap().1.player.ore > 0);
        assert!(r.matter.economy.ledger.balanced());
    }
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
fn replication_build_dispatch_cannot_start_an_unrelated_order_or_defeat_manual_hold() {
    use crate::blast::battle::commands::Command;
    let mut r = scene();
    fund_expansion(&mut r);
    let site = r
        .create_construction_site(K::TurretT1, true, [550, 16, 1200])
        .unwrap();
    assert!(r
        .execute_command(Command::QueueOrder {
            actor: HUB,
            order: Order::Build(site),
            destination: None,
        })
        .accepted());
    assert_eq!(r.validate_replication(), Some(()));
    assert!(r.replication.heads(true)[0].powered);
    let mut replay = roundtrip(&r);
    cut(&mut replay);
    assert!(replay.mining().unwrap().mined > 0);
    drop(replay);
    r.frontier_industry();
    assert!(r.live_mine(true, HUB));
    assert!(r.replication.sides[1].project.is_none());
    assert!(r.production_front(HUB).is_none());
    assert!(r.battle_order(HUB, Order::Hold, None));
    assert!(r.replication.heads(true).is_empty());
    r.frontier_industry();
    assert!(!r.live_mine(true, HUB));
    assert!(r.replication.sides[1].project.is_none());
    let mut r = roundtrip(&r);
    assert!(r.battle_order(HUB, Order::Auto, None));
    r.units[0].status.alive = false;
    r.frontier_industry();
    r.construction_phase();
    assert!(!r.replication.heads(true)[0].powered);
    assert!(r.replication.sides[1].project.is_none());
}

#[test]
fn replication_build_excludes_a_rail_assignment_and_rejects_a_deck_factory() {
    let mut r = scene();
    assert!(!K::GrebenStorage.mountable_on_deck());
    assert!(K::RailFieldFactory.mountable_on_deck());
    r.ensure_rails();
    assert!(r.mount_unit_on_rail_deck(0, HUB, [0; 3], 0).is_err());
    assert!(r.live_mine(true, HUB));
    // The current catalogue rejects this transfer before binding. Exercise
    // the independent mining interlock using the SIM's actual consist lookup.
    let n = r.units.len();
    let bound = &mut r.ensure_rails().unit_consist_dense;
    bound.resize(n, None);
    bound[HUB] = Some(0);
    assert!(r.is_rail_bound(HUB));
    assert!(!r.live_mine(true, HUB));
    assert_eq!(r.validate_replication(), None);
    r.ensure_rails().unit_consist_dense[HUB] = None;
    r.units[HUB].kind = K::RailFieldFactory;
    assert!(!r.live_mine(true, HUB));
    assert_eq!(r.validate_replication(), None);
}

fn break_hub(r: &mut BlastRange) {
    // The loader recomputes status from real ownership. Remove actual core
    // cells and debit their physical mass.
    let u = &mut r.units[HUB];
    let before = (u.removed.len(), u.seg_removed.len());
    for z in 0..usize::from(u.body.vol.nz) {
        for y in 0..usize::from(u.body.vol.ny) {
            for x in 0..usize::from(u.body.vol.nx) {
                if u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) == voxel::Part::Core {
                    assert!(u.body.remove(x, y, z));
                    u.removed.push([x as u8, y as u8, z as u8]);
                }
            }
        }
    }
    r.matter.annihilate_removed(HUB, u, before.0, before.1);
    u.refresh_damage(HUB);
    assert!(!u.status.alive);
}

#[test]
fn replication_build_terminal_wreck_keeps_the_score_on_both_seats_and_old_snapshots() {
    for side in [true, false] {
        let mut r = station(Some(4), side, true);
        let heads = r.replication.heads(side).to_vec();
        r.step();
        assert_eq!(
            r.battle.phase,
            if side { Phase::Victory } else { Phase::Defeat }
        );
        let score = r.frontier().unwrap().1;
        assert!(score.account(side).ore > 0);
        assert_eq!(score.account(!side).ore, 0);
        let mut requests = vec![0; r.units.len()];
        r.replication_power_requests(&mut requests);
        assert_eq!(requests[HUB], 0);
        break_hub(&mut r);
        r.step();
        assert_eq!(r.frontier().unwrap().1, score);
        assert!(r.replication.heads(side).is_empty());
        let mut current = roundtrip(&r);
        // The previous writer retained the last head on terminal wrecks.
        r.replication.sides[usize::from(side)].heads = heads;
        let mut old = roundtrip(&r);
        drop(r);
        old.step();
        current.step();
        assert_eq!(old.frontier().unwrap().1, score);
        assert_eq!(old.state_hash(), current.state_hash());
        assert!(old.matter.economy.ledger.balanced());
    }
}

#[test]
fn rail_dock_refining_credits_auto_replication() {
    use crate::matter::Kind;
    let mut r = scene();
    let wagon = r.matter.economy.ledger.create(Kind::Hauler, 0, 50_000_000);
    assert_eq!(r.matter.economy.ledger.generate(wagon, 10_000_000), 10_000_000);
    let share = u64::from(r.replication.sides[1].share);
    assert!(share > 0);
    let before = r.replication.sides[1].allowance;
    let (unloaded, delivered) = r
        .refine_raw_container_at_dock(wagon, HUB, 10_000_000)
        .expect("dock refine");
    assert_eq!(unloaded, 10_000_000);
    assert!(delivered > 0);
    assert_eq!(
        r.replication.sides[1].allowance,
        before + delivered * share,
        "rail wagon dock refining must credit exact delivered * share allowance"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn live_rail_loader_unload_step_credits_auto_replication() {
    let mut r = scene();
    // Put HUB on manual Hold, clear active replication heads, and pause growth
    // spending so station ore mining cannot contaminate the live-loader delta.
    assert!(r.battle_order(HUB, Order::Hold, None));
    r.replication.sides[1].heads.clear();
    r.replication.sides[1].paused = true;
    // Place a RailLoader right beside the allied GrebenStorage (`HUB` at [550, 16, 800])
    // and run a prebuilt rail line past it so it auto-registers as `UnloadFromTrain`.
    r.place_sandbox_unit(K::RailLoader, true, [550, 16, 980], 0)
        .expect("place loader near hub");
    r.add_prebuilt_rail_for_test(&[[260, 16, 980], [920, 16, 980]], 1, true)
        .expect("prebuilt rail");
    let loader_buf = r.rails.as_ref().unwrap().loaders[0].buffer;
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        crate::blast::rail::LoaderMode::UnloadFromTrain
    );
    assert_eq!(
        r.matter.economy.ledger.generate(loader_buf, 20_000_000),
        20_000_000
    );
    let share = u64::from(r.replication.sides[1].share);
    assert!(share > 0);
    let before_allowance = r.replication.sides[1].allowance;
    let before_store = r.side_store(true).unwrap().0;
    let before_mined = r.mining().unwrap().mined;
    for _ in 0..8 {
        r.step();
    }
    assert_eq!(
        r.mining().unwrap().mined,
        before_mined,
        "station mining must remain isolated on Order::Hold"
    );
    assert!(
        r.matter.economy.ledger.held(loader_buf) < 20_000_000,
        "live UnloadFromTrain loader must drain raw ore during step()"
    );
    let store_delta = r.side_store(true).unwrap().0.saturating_sub(before_store);
    assert!(store_delta > 0, "loader refining must deliver matter to allied store");
    assert_eq!(
        r.replication.sides[1].allowance,
        before_allowance + store_delta * share,
        "live RailLoader::UnloadFromTrain step must credit exact store_delta * share once"
    );
    assert!(r.matter.economy.ledger.balanced());
}
