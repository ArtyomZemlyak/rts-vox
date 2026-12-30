use super::*;

fn scene(order: Order) -> BlastRange {
    let mut r = arena_of([RangeUnitKind::Commander, RangeUnitKind::Tank]);
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_battle().unwrap();
    r.battle.trace_fire(true);
    r.battle.actors[1].order = Order::Hold;
    assert!(r.battle_order(0, order, None));
    assert_eq!(r.battle_weapon(0), Some(Weapon::Energy));
    r
}

fn advance(r: &mut BlastRange) {
    r.battle.ai.next_tick = r.tick + r.battle.ai.tuning.decision_ticks;
    r.step();
}

fn charging(r: &mut BlastRange) -> u32 {
    for _ in 0..140 {
        let before = r.tick;
        advance(r);
        assert_eq!(r.battle.actors[0].fired, 0);
        if let Some(due) = r.battle_charge(0) {
            assert_eq!(r.battle.fire_gate(0), Some(FireGate::Charging));
            assert_eq!(due, before + r.battle.config(Weapon::Energy).charge_ticks);
            return due;
        }
    }
    panic!("no charge, gate {:?}", r.battle.fire_gate(0));
}

// This probe can run unchanged on the previous build. Aim into open air to
// avoid terminating the comparison when the other actor loses its core.
#[test]
#[ignore = "explicit A/B timing sample"]
fn commander_cadence_probe() {
    let mut r = scene(Order::Ground([490, 95, 432]));
    let mut ticks = Vec::new();
    let mut charging = 0;
    let mut reload = 0;
    let mut peak = 0;
    for _ in 0..240 {
        let before = r.battle.actors[0].fired;
        let t = r.tick;
        advance(&mut r);
        if r.battle.actors[0].fired != before {
            ticks.push(t);
        }
        match r.battle.fire_gate(0) {
            Some(FireGate::Charging) => charging += 1,
            Some(FireGate::Reload) => reload += 1,
            _ => {}
        }
        peak = peak.max(r.battle.rounds.iter().filter(|s| s.owner == 0).count());
    }
    let min_gap = ticks.windows(2).map(|w| w[1] - w[0]).min();
    println!("COMMANDER_CADENCE ticks={} shots={} first={:?} last={:?} min_gap={min_gap:?} charging={charging} reload={reload} peak_in_flight={peak} first_ticks={:?}",
        r.tick,ticks.len(),ticks.first(),ticks.last(),&ticks[..ticks.len().min(12)]);
    assert!(!ticks.is_empty());
    assert_eq!(r.battle.phase, Phase::Fighting);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn commander_replays_live_charge_and_queued_move() {
    let mut r = scene(Order::Attack(1));
    let due = charging(&mut r);
    assert!(!r.set_battle_weapon(0, Some(Weapon::Kinetic)));
    assert!(r
        .execute_command(commands::Command::QueueOrder {
            actor: 0,
            order: Order::Move,
            destination: Some([260, 360]),
        })
        .accepted());
    assert_eq!(r.order_queue(0).len(), 2);
    assert_eq!(r.battle_charge(0), Some(due));
    let mut copy = restore_checked(&r, "commander charging", RangeUnitKind::Commander);
    copy.set_navigation_workers(1);
    copy.set_physics_workers(1);
    assert_eq!(copy.battle_charge(0), Some(due));
    assert_eq!(copy.order_queue(0), r.order_queue(0));
    let reload = r.battle.tuning.tank_reload_ticks;
    while r.tick <= due + 30 && r.battle.actors[0].fired == 0 {
        advance(&mut r);
        advance(&mut copy);
    }
    assert_eq!(r.battle.actors[0].fired, 1);
    let shot = r.tick - 1;
    assert!(shot >= due);
    assert_eq!(r.battle_charge(0), None);
    assert_eq!(r.battle_reload_until(0), Some(shot + reload));
    assert_eq!(r.battle.actors[0].burst, 0);
    assert_eq!(
        r.battle
            .rounds
            .iter()
            .filter(|s| s.owner == 0 && s.weapon == Weapon::Energy)
            .count(),
        1
    );
    assert_eq!(r.state_hash(), copy.state_hash());
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn commander_hold_cancels_real_charge_and_retarget_starts_fresh() {
    let mut r = scene(Order::Attack(1));
    let due = charging(&mut r);
    assert!(r.battle_order(0, Order::Hold, None));
    assert_eq!(r.battle_charge(0), None);
    while r.tick <= due {
        advance(&mut r);
    }
    assert_eq!(r.battle.actors[0].fired, 0);
    assert!(r.battle_order(0, Order::Attack(1), None));
    assert!(charging(&mut r) > due);
}

#[test]
fn commander_automatic_tracking_survives_route_updates_but_not_manual_aim() {
    let mut r = scene(Order::Auto);
    let due = charging(&mut r);
    assert_eq!(r.battle.actors[0].target, Some(1));
    assert!(r.battle_order(0, Order::Move, Some([340, 336])));
    assert_eq!(r.battle_charge(0), Some(due));
    assert_eq!(r.battle_group_move(&[(0, [350, 336])], [350, 336]), 1);
    assert_eq!(r.battle_charge(0), Some(due));
    assert_eq!(r.battle.actors[0].target, Some(1));
    assert!(r.battle_order(0, Order::Ground([490, 95, 432]), None));
    assert_eq!(r.battle_charge(0), None);
    assert_eq!(r.battle.actors[0].target, None);
    assert!(charging(&mut r) > due);
    assert_eq!(r.battle_group_move(&[(0, [340, 336])], [340, 336]), 1);
    assert_eq!(r.battle_charge(0), None);
}

#[test]
fn commander_legacy_burst_preserves_load_bytes_and_reload_deadline() {
    let mut r = scene(Order::Attack(1));
    let actor = &mut r.battle.actors[0];
    actor.target = Some(1);
    actor.fired = 1;
    actor.burst = 2;
    actor.next = r.tick + 8;
    let bytes = r.snapshot();
    let mut copy = restore_checked(&r, "legacy burst", RangeUnitKind::Commander);
    assert_eq!(copy.snapshot(), bytes);
    copy.set_navigation_workers(1);
    copy.set_physics_workers(1);
    advance(&mut copy);
    assert_eq!(copy.battle.actors[0].burst, 0);
    assert_eq!(copy.battle.actors[0].fired, 1);
    assert_eq!(copy.battle_reload_until(0), Some(r.tick + 8));
}
