use super::*;
use crate::blast::placement::Validator;
use modding::explosion::ExplosionConfig;
use modding::range_frontier::{living_veins, Faction::*};

fn encounter(player: Faction, rival: Faction) -> BlastRange {
    let m = living_veins(player, rival).expect("valid rules and layout");
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut sim = BlastRange::with_layout(cfg, m).expect("physical field");
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    sim
}

#[test]
fn frontier_seat_swaps_preserve_placement_and_roles() {
    for (a, b) in [(Terrans, Mycelium), (Mycelium, Aliens)] {
        let map = living_veins(a, b).unwrap();
        Validator::default()
            .validate(&map)
            .expect("landing clearance");
        assert_eq!(map.frontier.unwrap().player, a);
        assert_eq!(map.frontier.unwrap().rival, b);
        assert_eq!(map.colony.unwrap().allied, a == Mycelium);
    }
}

#[test]
fn frontier_only_confirmed_minerals_count_and_damage_takes_priority() {
    let r = Contest::stock();
    let mut p = Progress::default();
    for mat in [0, 1, 6, 10, 16, 20, 21, u16::MAX] {
        p.credit(true, mat, 1_000_000);
    }
    p.credit(true, MAT_ORE_RICH, 0);
    p.player.fabricated = r.machine_quota;
    assert_eq!(p.player.ore, 0);
    assert_eq!(p.outcome(r), None);
    p.credit(true, MAT_ORE_RICH, r.machine_quota);
    assert_eq!(p.outcome(r), Some((Phase::Victory, Reason::Extraction)));
    p.credit(false, MAT_ORE_ENERGY, r.colony_quota);
    assert_eq!(p.outcome(r), Some((Phase::Draw, Reason::Extraction)));
    p.lost[0] = true;
    assert_eq!(p.outcome(r), Some((Phase::Defeat, Reason::Headquarters)));
    p.lost[1] = true;
    assert_eq!(p.outcome(r), Some((Phase::Draw, Reason::Headquarters)));
}

#[test]
fn frontier_time_limit_compares_exact_quota_shares() {
    let r = Contest {
        machine_quota: 1 << 48,
        colony_quota: 1 << 46,
        ..Contest::stock()
    };
    let mut p = Progress {
        ticks: r.ticks(),
        ..Progress::default()
    };
    p.player.ore = r.machine_quota / 2;
    p.rival.ore = r.colony_quota / 2;
    assert_eq!(p.outcome(r), Some((Phase::Draw, Reason::Time)));
    p.rival.ore += 1;
    assert_eq!(p.outcome(r), Some((Phase::Defeat, Reason::Time)));
    p.player.ore += 5;
    assert_eq!(p.outcome(r), Some((Phase::Victory, Reason::Time)));
}

#[test]
fn frontier_coupler_needs_power_and_converts_the_available_flux_once() {
    let f = Contest::stock().fabricator;
    let rate = |g, d| {
        let mut carry = 0;
        (0..modding::clock::HZ)
            .map(|_| output(f, &mut carry, g, d))
            .sum::<u64>()
    };
    assert_eq!(rate(0, 10), 0);
    assert_eq!(rate(100, 0), 0);
    assert_eq!(rate(7, 11), f.flux_per_second * 7 / 11 / f.energy_per_mass);
    assert_eq!(rate(20, 10), f.flux_per_second / f.energy_per_mass);
    assert_eq!(rate(u64::MAX, u64::MAX), rate(1, 1));
}

#[test]
fn frontier_short_pulses_accumulate_paid_energy_and_serialize_the_remainder() {
    let mut f = Contest::stock().fabricator;
    f.energy_per_mass = 1000;
    f.flux_per_second = f.energy_per_mass;
    let mut p = Progress::default();
    let mut made = 0;
    for tick in 0..modding::clock::HZ {
        // One powered tick per second. Previously every such tick produced
        // a full unit if aligned to the end of a second.
        for _ in 1..modding::clock::HZ {
            assert_eq!(output(f, &mut p.subspace, 0, 1), 0);
        }
        made += output(f, &mut p.subspace, 1, 1);
        p.ticks = tick + 1;
        if tick + 1 < modding::clock::HZ {
            assert_eq!(made, 0);
            assert_eq!(p.subspace, SUB_TICK * 1000 * u64::from(tick + 1));
        }
        let mut blob = Blob::new();
        p.save(&mut blob, &Replication::default());
        let mut scan = Scan::new(&blob.v);
        assert_eq!(scan.u32(), TAG);
        let (copy, _) = Progress::read(&mut scan).unwrap();
        assert_eq!(copy, p);
        assert!(scan.ok() && scan.left() == 0);
        p = copy;
    }
    assert_eq!(made, 1);
    assert_eq!(p.subspace, 0);
}

#[test]
fn frontier_independent_islands_use_available_grid_before_browning_out_miners() {
    let mut f = Contest::stock().fabricator;
    f.grid_power = 100;
    f.flux_per_second = 200;
    f.energy_per_mass = 1;
    let sites = [0, 1, 2, 3, 4];
    let roots = [Some(0), Some(0), Some(1), Some(2), None];
    let reserve = |totals: &[(u64, u64)], room, carry| {
        reserve_converters(f, carry, room, &sites, &roots, totals)
    };
    for totals in [[(100, 0), (100, 0), (0, 0)], [(150, 50), (100, 0), (0, 0)]] {
        assert_eq!(reserve(&totals, 15, 0), vec![0, 2]);
        assert_eq!(reserve(&totals, 10, 0), vec![0]);
    }
    assert_eq!(reserve(&[(100, 0), (100, 0), (0, 0)], 25, 0), vec![0, 2]);
    // On a loaded island the second station may add some useful flux.
    assert_eq!(
        reserve(&[(150, 50), (100, 0), (0, 0)], 22, 0),
        vec![0, 2, 1]
    );
    let half = 10 * SUB_TICK;
    assert_eq!(reserve(&[(95, 0), (10, 0), (0, 0)], 10, half), vec![0]);
    assert_eq!(reserve(&[(95, 0), (10, 0), (0, 0)], 10, 0), vec![0, 2]);
}

#[test]
fn frontier_two_half_power_converters_preserve_fractional_ticks_through_save() {
    let mut f = Contest::stock().fabricator;
    f.grid_power = 100;
    f.flux_per_second = 1;
    f.energy_per_mass = 1;
    let mut p = Progress::default();
    let mut made = 0;
    for pulse in 0..modding::clock::HZ * 2 {
        made += output(f, &mut p.subspace, 100, 200);
        let mut blob = Blob::new();
        p.save(&mut blob, &Replication::default());
        let mut scan = Scan::new(&blob.v);
        assert_eq!(scan.u32(), TAG);
        let (copy, _) = Progress::read(&mut scan).unwrap();
        assert_eq!(copy, p);
        assert!(scan.ok() && scan.left() == 0);
        if pulse == 0 {
            assert_eq!(copy.subspace, SUB_TICK / 2);
        }
        p = copy;
    }
    assert_eq!(made, 1);
    assert_eq!(p.subspace, 0);
    f.energy_per_mass = 1_000_000;
    f.flux_per_second = 1_000_000_000_000;
    assert_eq!(output(f, &mut p.subspace, u64::MAX, u64::MAX), 50_000);
    assert_eq!(p.subspace, 0);
}

#[test]
fn frontier_nearly_full_store_requests_one_converter_and_cannot_use_unpaid_grid_power() {
    let mut sim = encounter(Aliens, Mycelium);
    let hub = (0..sim.units.len())
        .find(|&i| sim.mass_fabricator(i))
        .unwrap();
    let second = (0..sim.units.len())
        .find(|&i| sim.allied(i) && sim.units[i].kind == RangeUnitKind::KilFactoryT1)
        .unwrap();
    sim.units[second].kind = RangeUnitKind::GrebenStorage;
    assert!(sim.mass_fabricator(second));
    let store = sim
        .mining
        .as_ref()
        .unwrap()
        .haul
        .as_ref()
        .unwrap()
        .store(true);
    let spare = sim.matter.economy.ledger.room(store);
    assert!(spare > 1);
    sim.matter.economy.ledger.generate(store, spare - 1);
    let mut requests = vec![0; sim.units.len()];
    let slots = sim.fabricator_requests(&mut requests);
    assert_eq!(slots.len(), 1);
    assert!(slots[0] == hub || slots[0] == second);
    assert_eq!(
        requests.iter().sum::<u64>(),
        sim.frontier().unwrap().0.fabricator.grid_power
    );
    sim.economic_power = Some((sim.tick, sim.construction_power_networks()));
    let before = sim.frontier().unwrap();
    sim.fabricate_subspace(&[]);
    assert_eq!(sim.frontier().unwrap(), before);
    assert_eq!(sim.matter.economy.ledger.room(store), 1);
    sim.fabricate_subspace(&slots);
    assert_eq!(sim.matter.economy.ledger.room(store), 0);
    assert_eq!(sim.frontier().unwrap().1.player.fabricated, 1);
}

#[test]
fn frontier_real_island_factory_never_prints_ore_or_overfills() {
    let mut sim = encounter(Aliens, Mycelium);
    let hub = (0..sim.units.len())
        .find(|&i| sim.mass_fabricator(i))
        .unwrap();
    let (r, p) = sim.frontier().unwrap();
    let stock = sim
        .mining
        .as_ref()
        .unwrap()
        .haul
        .as_ref()
        .unwrap()
        .store(true);
    let ledger = &mut sim.matter.economy.ledger;
    let slack = ledger.room(stock);
    assert!(slack > 71);
    assert_eq!(ledger.generate(stock, slack - 71), slack - 71);
    let before = ledger.initial();
    let mut req = vec![0; sim.units.len()];
    let slots = sim.fabricator_requests(&mut req);
    assert_eq!(slots, [hub]);
    assert_eq!(req[hub], r.fabricator.grid_power);
    assert!(sim.construction_power_networks()[hub].unwrap().0 >= req[hub]);
    sim.economic_power = Some((sim.tick, vec![None; sim.units.len()]));
    sim.fabricate_subspace(&slots);
    assert_eq!(sim.frontier().unwrap().1, p);
    sim.economic_power = Some((sim.tick, sim.construction_power_networks()));
    sim.fabricate_subspace(&slots);
    let now = sim.frontier().unwrap().1;
    assert_eq!(
        now.player,
        Account {
            ore: 0,
            fabricated: 71
        }
    );
    assert_eq!(now.rival, Account::default());
    assert_eq!(sim.matter.economy.ledger.initial(), before + 71);
    assert_eq!(sim.matter.economy.ledger.room(stock), 0);
    let mut req = vec![0; sim.units.len()];
    assert!(sim.fabricator_requests(&mut req).is_empty());
    assert_eq!(req[hub], 0);
    sim.units[hub].status.alive = false;
    assert!(!sim.mass_fabricator(hub));
    assert!(sim.matter.economy.ledger.balanced());
}

#[test]
fn frontier_restore_resumes_both_sides_and_rejects_bad_counters() {
    let mut a = encounter(Mycelium, Aliens);
    for _ in 0..4 {
        a.step();
    }
    let p = a.frontier().unwrap().1;
    assert_eq!(p.ticks, 4);
    assert_eq!(p.player.ore, a.colony_view().unwrap().delivered);
    assert_eq!(p.player.fabricated, 0);
    assert!(p.rival.fabricated > 0);
    assert_eq!(a.build_replica().unwrap().frontier(), a.frontier());
    let bytes = a.snapshot();
    let mut b = BlastRange::restore_serial(a.config, &bytes).expect("mid-match save");
    assert_eq!(b.worker_counts(), [1, 1]);
    assert!(!a.industry_work().is_empty());
    assert_eq!(
        a.build_replica().unwrap().industry_work(),
        a.industry_work()
    );
    assert!(b.industry_work().is_empty());
    b.set_physics_workers(1);
    b.set_navigation_workers(1);
    assert_eq!(a.state_hash(), b.state_hash());
    for _ in 0..3 {
        a.step();
        b.step();
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert!(a.matter.economy.ledger.balanced());
    let off = crate::blast::snapshot_payload_offset(&bytes);
    assert_eq!(&bytes[off..off + 4], &TAG.to_le_bytes());
    for (at, word) in [(4, u32::MAX), (8, 1), (16, 1), (36, 0xff), (37, u32::MAX)] {
        let mut invalid = bytes.clone();
        invalid[off + at..off + at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(
            BlastRange::restore(a.config, &invalid).is_none(),
            "offset {at}"
        );
    }
    assert!(BlastRange::restore(a.config, &bytes[..off + 18]).is_none());
}

#[test]
fn frontier_lost_machine_commander_and_last_living_base_end_the_match() {
    let mut sim = encounter(Terrans, Mycelium);
    let first = sim
        .units
        .iter()
        .position(|u| u.kind == RangeUnitKind::Commander)
        .unwrap();
    sim.units[first].status.alive = false;
    sim.advance_frontier();
    assert_eq!(sim.battle.phase, Phase::Defeat);
    assert_eq!(sim.frontier.unwrap().ticks, 1);
    sim.advance_frontier();
    assert_eq!(sim.frontier.unwrap().ticks, 1);
    let mut sim = encounter(Cybers, Mycelium);
    let target = (0..sim.units.len())
        .find(|&i| !sim.allied(i) && sim.units[i].kind == RangeUnitKind::Base)
        .unwrap();
    sim.units[target].status.alive = false;
    sim.advance_frontier();
    assert_eq!(sim.battle.phase, Phase::Victory);
}

#[test]
fn frontier_full_store_preserves_fractional_subspace_credit() {
    let mut sim = encounter(Aliens, Mycelium);
    let hub = (0..sim.units.len())
        .find(|&i| sim.mass_fabricator(i))
        .unwrap();
    let store = sim
        .mining
        .as_ref()
        .unwrap()
        .haul
        .as_ref()
        .unwrap()
        .store(true);
    // Preload a paid sub-unit carry and cap the store to 1 mass unit.
    {
        let p = sim.frontier.as_mut().unwrap();
        p.subspace = SUB_TICK / 2;
    }
    let spare = sim.matter.economy.ledger.room(store);
    assert!(spare > 1);
    sim.matter.economy.ledger.generate(store, spare - 1);
    sim.economic_power = Some((sim.tick, sim.construction_power_networks()));
    sim.fabricate_subspace(&[hub]);
    let after_cap = sim.frontier.unwrap();
    assert_eq!(sim.matter.economy.ledger.room(store), 0);
    assert_eq!(after_cap.player.fabricated, 1);
    assert_ne!(
        after_cap.subspace, 0,
        "capping storage must not discard paid fractional subspace energy"
    );
    // Calling again on an already-full store must leave fractional credit untouched.
    let saved_subspace = after_cap.subspace;
    sim.fabricate_subspace(&[hub]);
    assert_eq!(sim.frontier.unwrap().subspace, saved_subspace);
    assert!(sim.matter.economy.ledger.balanced());
}
