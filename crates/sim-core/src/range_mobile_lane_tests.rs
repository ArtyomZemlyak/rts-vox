//! Admission only. Already launched rounds retain their real collision,
//! historical side and kinetic continuation.
use super::*;
use modding::range::RangeUnitDef;

fn arena(kind: RangeUnitKind, allied: bool) -> BlastRange {
    let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    map.battle = true;
    map.size = [640, 192, 640];
    map.blocks.clear();
    map.shields.clear();
    map.course = None;
    map.clear_min = [64, 64];
    map.clear_max = [600, 600];
    let actor = |kind, allied, x| RangeUnitDef {
        kind,
        allied,
        weapon: None,
        at: [x, 16, 192],
    };
    map.units = vec![
        actor(kind, allied, 132),
        actor(RangeUnitKind::Base, allied, 260),
        actor(RangeUnitKind::Tank, !allied, 490),
        RangeUnitDef {
            at: [132, 16, 460],
            ..actor(RangeUnitKind::Tank, allied, 132)
        },
    ];
    let mut r = BlastRange::with_layout(
        ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap(),
        map,
    )
    .unwrap();
    r.set_navigation_workers(1);
    r.set_physics_workers(1);
    r.start_battle().unwrap();
    r.battle.actors[1].order = Order::Hold;
    r.battle.actors[2].order = Order::Hold;
    r.battle.actors[3].order = Order::Hold;
    r.battle.trace_shots(true);
    r.battle.trace_fire(true);
    r
}

fn orders(r: &mut BlastRange) {
    let mut b = std::mem::replace(&mut r.battle, Battle::new(&r.units, 1));
    r.battle_orders(&mut b, |_| {}, &|_, _| {});
    r.battle = b;
}

#[test]
fn mobile_lane_distinguishes_autofire_from_manual_attack_and_direct_control() {
    use fire_lane::guard_mobile;
    let pilot = Order::Pilot {
        throttle: 0,
        turn: 0,
        aim: [190, 20, 80],
        fire: true,
    };
    for allied in [false, true] {
        for autonomous in [false, true] {
            for (kind, weapon) in [
                (RangeUnitKind::Tank, Weapon::Kinetic),
                (RangeUnitKind::Commander, Weapon::Energy),
                (RangeUnitKind::EidolonTank, Weapon::Kinetic),
                (RangeUnitKind::EclipseT1, Weapon::Kinetic),
                (RangeUnitKind::Strider, Weapon::MachineGun),
                (RangeUnitKind::NimbusT4, Weapon::Annihilation),
                (RangeUnitKind::Artillery, Weapon::Blast),
            ] {
                let guard = |order| guard_mobile(kind, weapon, order, autonomous, allied);
                assert!(guard(Order::Auto) && guard(Order::Move));
                assert_eq!(guard(Order::Attack(2)), autonomous || !allied);
                assert!(!guard(Order::Ground([1, 2, 3])) && !guard(pilot) && !guard(Order::Hold));
            }
        }
    }
    for (kind, weapon) in [
        (RangeUnitKind::TurretT1, Weapon::Kinetic),
        (RangeUnitKind::TurretT2, Weapon::Energy),
        (RangeUnitKind::Spider, Weapon::Laser),
        (RangeUnitKind::ArtilleryT2, Weapon::Canister),
        (RangeUnitKind::NuclearSilo, Weapon::Nuclear),
    ] {
        assert!(!guard_mobile(kind, weapon, Order::Auto, true, true));
    }
}

fn front(r: &BlastRange) -> [i32; 3] {
    let u = &r.units[1];
    let [_, y, z] = aim_point(u);
    let (lo, hi) = u.bounds();
    let x = (lo[0]..=hi[0])
        .find(|&x| u.solid([x, y, z]))
        .expect("ally's front face");
    [x, y, z]
}

#[test]
fn mobile_lane_checks_two_full_steps_only_and_a_real_first_obstruction() {
    for allied in [false, true] {
        let mut r = arena(RangeUnitKind::Tank, allied);
        let [x, y, z] = front(&r);
        let make = |gap| {
            let pos = [x - gap, y, z].map(|v| Fx::from_int(v).add(Fx::from_ratio(1, 2)));
            Round {
                owner: 0,
                switched: false,
                pos,
                previous: pos,
                weapon: Weapon::Energy,
                velocity: [
                    Fx::from_int(10 * crate::TICKS_PER_SECOND),
                    Fx::ZERO,
                    Fx::ZERO,
                ],
                distance: Fx::from_int(100),
            }
        };
        assert!(fire_lane::obstructed(&r, &[make(1)], 0));
        assert!(fire_lane::obstructed(&r, &[make(20)], 0));
        assert!(!fire_lane::obstructed(&r, &[make(21)], 0));
        // Third-step obstruction outside the mobile guard is still
        // predictable with all poses frozen at launch.
        assert_eq!(fire_lane::forecast(&r, &make(21), 0), Forecast::Hit {
            step: 3,
            receiver: ContactReceiver::Body { id: 1, allied },
            alive: Some(true),
        });
        let mut short = make(20);
        short.distance = Fx::ONE;
        assert!(!fire_lane::obstructed(&r, &[short], 0));
        assert_eq!(fire_lane::forecast(&r, &short, 0), Forecast::Expired);
        // A wreck in the path is cover, not a living ally.
        r.units[1].status.alive = false;
        assert!(!fire_lane::obstructed(&r, &[make(1)], 0));
        assert_eq!(fire_lane::forecast(&r, &make(1), 0), Forecast::Hit {
            step: 1,
            receiver: ContactReceiver::Body { id: 1, allied },
            alive: Some(false),
        });
    }
}

#[test]
fn mobile_lane_blocks_either_barrel_atomically_without_advancing_the_shot() {
    for kind in [RangeUnitKind::EclipseT1, RangeUnitKind::EidolonTank] {
        let r = arena(kind, true);
        let p = front(&r);
        let muzzle =
            |gap| [p[0] - gap, p[1], p[2]].map(|v| Fx::from_int(v).add(Fx::from_ratio(1, 2)));
        let shot = |distances: [i32; 2]| ProjectileLaunch {
            owner: 0,
            kind,
            weapon: Weapon::Kinetic,
            point: p,
            range: 400,
            angle: 0,
            shell: true,
            count: 2,
            muzzles: distances.map(muzzle).to_vec(),
            artillery_velocity: None,
            ready: 0,
        };
        let mut b = Battle::new(&r.units, 1);
        b.phase = Phase::Fighting;
        b.actors[0].order = Order::Auto;
        b.actors[0].charge = Some(0);
        b.actors[0].target = Some(2);
        b.trace_shots(true);
        b.trace_fire(true);
        let stream = &r.streams.tuning.machine_gun;
        let seed = muzzle(160);
        b.rounds.push(Round {
            switched: false,
            owner: 2,
            weapon: Weapon::Kinetic,
            pos: seed,
            previous: seed,
            velocity: [Fx::ONE, Fx::ZERO, Fx::ZERO],
            distance: Fx::from_int(12),
        });
        let prior = b.actors[0];
        for distances in [[4, 110], [110, 4]] {
            assert!(!r.launch_projectiles(1, &mut b, shot(distances), stream));
            assert_eq!(b.rounds.len(), 1);
            assert_eq!(b.rounds[0].pos, seed);
            assert_eq!(b.fire_gate(0), Some(FireGate::Hold));
            assert!(b.shot_events().is_empty());
            let a = b.actors[0];
            assert_eq!(
                (a.fired, a.next, a.charge, a.burst, a.target, a.order),
                (
                    prior.fired,
                    prior.next,
                    prior.charge,
                    prior.burst,
                    prior.target,
                    prior.order
                )
            );
        }
        assert!(r.launch_projectiles(2, &mut b, shot([110, 114]), stream));
        assert_eq!((b.actors[0].fired, b.rounds.len()), (1, 3));
        assert!(matches!(
            b.shot_events(),
            [ShotAudit::Launch {
                owner: 0,
                count: 2,
                ..
            }]
        ));
    }
}

#[test]
fn mobile_lane_held_energy_charge_resumes_after_save_and_manual_takeover() {
    let mut r = arena(RangeUnitKind::Tank, true);
    let target = aim_point(&r.units[2]);
    let actor = &mut r.battle.actors[0];
    actor.order = Order::Auto;
    actor.weapon = Some(Weapon::Energy);
    actor.target = Some(2);
    actor.turret = crate::turret::Traverse::new(0);
    actor.next = 0;
    actor.charge = Some(0);
    orders(&mut r);
    assert_eq!(r.battle.fire_gate(0), Some(FireGate::Hold));
    assert_eq!(r.battle.actors[0].charge, Some(0));
    assert_eq!(r.battle.actors[0].fired, 0);
    assert!(r.battle.rounds.is_empty() && r.battle.shot_events().is_empty());
    let mut replay = BlastRange::restore_serial(r.config, &r.snapshot()).unwrap();
    for game in [&mut r, &mut replay] {
        // A manual ground order remains allowed through this same screen.
        assert!(game.battle_order(0, Order::Ground(target), None));
        game.battle.actors[0].charge = Some(0);
        orders(game);
        assert_eq!(game.battle.actors[0].fired, 1);
        assert_eq!(game.battle.rounds.len(), 1);
        assert_eq!(game.battle.rounds[0].weapon, Weapon::Energy);
    }
    assert_eq!(r.state_hash(), replay.state_hash());
}

#[test]
fn mobile_lane_initial_block_leaves_last_slot_free_and_resumes_on_original_ticket() {
    let mut r = arena(RangeUnitKind::Tank, true);
    r.tick = 100;
    let actor = &mut r.battle.actors[0];
    actor.order = Order::Auto;
    actor.weapon = Some(Weapon::Energy);
    actor.target = Some(2);
    actor.turret = crate::turret::Traverse::new(0);
    actor.next = 0;
    actor.charge = None;
    orders(&mut r);
    let ready = 100 + r.battle.energy_config.charge_ticks;
    assert_eq!(r.battle.actors[0].charge, Some(ready));
    assert_eq!(r.battle.fire_gate(0), Some(FireGate::Charging));
    r.tick = ready + 1;
    let other = &mut r.battle.actors[3];
    other.order = Order::Ground([490, 25, 460]);
    other.turret = crate::turret::Traverse::new(0);
    other.weapon = Some(Weapon::Energy);
    other.next = 0;
    other.charge = Some(r.tick);
    let half = r.battle.tuning.max_waves / 2;
    let seed = Round {
        switched: false,
        owner: 0,
        weapon: Weapon::Energy,
        pos: [Fx::from_int(220), Fx::from_int(80), Fx::from_int(336)],
        previous: [Fx::from_int(220), Fx::from_int(80), Fx::from_int(336)],
        velocity: [Fx::ONE, Fx::ZERO, Fx::ZERO],
        distance: Fx::from_int(10),
    };
    r.battle.rounds.resize(half - 1, seed);
    orders(&mut r);
    assert_eq!(r.battle.fire_gate(0), Some(FireGate::Hold));
    assert_eq!(r.battle.fire_gate(3), Some(FireGate::Fired));
    assert_eq!(r.battle.actors[0].charge, Some(ready));
    assert_eq!(r.battle.rounds.len(), half);
    assert_eq!(r.battle.rounds.last().unwrap().owner, 3);
    // Controlled movement and one completion. The existing gun needs
    // neither a fresh charge nor a replacement command.
    r.units[1].motion.pos[2] = Fx::from_int(356);
    r.units[1].update_pose(0);
    r.battle.rounds.remove(0);
    r.tick += 1;
    orders(&mut r);
    assert_eq!(r.battle.fire_gate(0), Some(FireGate::Fired));
    assert_eq!(r.battle.actors[0].fired, 1);
    assert_eq!(r.battle.actors[0].charge, None);
    assert_eq!(r.battle.rounds.len(), half);
    assert_eq!(r.battle.rounds.last().unwrap().owner, 0);
}
