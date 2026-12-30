//! A physical hull can change faction while two salvos share its slot.
use super::*;
use modding::range_colony::Attack;

fn arena(mode: Attack) -> BlastRange {
    let mut map =
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-probe.ron")).unwrap();
    map.colony.as_mut().unwrap().attack = mode;
    let mut guard = map.units[1].clone();
    guard.at = [194, 16, 48];
    map.units.push(guard);
    map.unit_yaws.push(2);
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut world = BlastRange::with_layout(cfg, map).unwrap();
    world.set_physics_workers(1);
    world.set_navigation_workers(1);
    world.start_battle().unwrap();
    world
}

fn shot(owner: usize, weapon: Weapon, at: [i32; 3], velocity: [i32; 3]) -> Round {
    let pos = at.map(Fx::from_int);
    Round {
        switched: false,
        owner,
        weapon,
        pos,
        previous: pos,
        velocity: velocity.map(Fx::from_int),
        distance: Fx::from_int(120),
    }
}

fn flight(r: &mut BlastRange) {
    let mut b = std::mem::replace(&mut r.battle, Battle::new(&[], 1));
    r.battle_flight(&mut b);
    r.battle = b;
}

#[test]
fn captured_rounds_keep_launch_side_across_restore_and_owned_shield_exit() {
    let mut r = arena(Attack::Seize);
    let i = r.spawn_unit_owned_shield(1, 48).unwrap();
    let [x, y, z] = r.shields[i].at;
    let origin = [x, y + 12, z - 42];
    let outside = [x, y + 12, z - 56];
    let pellet = shot(1, Weapon::MachineGun, origin, [0, 0, -320]);
    let charge = r.shields[i].charge;
    r.battle.rounds.push(pellet);
    assert!(r.transfer_colony_control(1, true));
    assert!(!r.transfer_colony_control(1, true));
    assert_eq!(r.shields[i].allied, Some(true));
    assert_eq!(r.shields[i].charge, charge);
    assert_eq!(r.dome_crossed_for(origin, outside, Some(false)), Some(i));
    assert_eq!(r.dome_crossed_for(origin, outside, Some(true)), None);
    assert_eq!(r.dome_crossed_for(outside, origin, Some(true)), Some(i));
    r.battle.rounds.push(pellet);
    let replica = r.build_replica().unwrap();
    let mut resumed = BlastRange::restore_serial(r.config, &r.snapshot()).unwrap();
    assert_eq!(resumed.state_hash(), r.state_hash());
    for sim in [&r, &resumed, &replica] {
        let shots = &sim.battle.rounds;
        assert_eq!(shots.len(), 2);
        assert_eq!((shots[0].owner, shots[1].owner), (1, 1));
        assert!(!shots[0].fired_by_allied(sim));
        assert!(shots[1].fired_by_allied(sim));
    }
    for sim in [&mut r, &mut resumed] {
        flight(sim);
        assert_eq!(sim.shields[i].hits, 1);
        assert_eq!(sim.battle.rounds.len(), 1);
        assert!(sim.battle.rounds[0].fired_by_allied(sim));
    }
    assert_eq!(resumed.state_hash(), r.state_hash());
}

#[test]
fn captured_rounds_assign_impact_to_original_side_and_flip_each_salvo_once() {
    let mut r = arena(Attack::Mixed);
    let shell = shot(1, Weapon::Blast, [128, 20, 92], [0, -240, 0]);
    r.battle.rounds.push(shell);
    assert!(r.transfer_colony_control(1, true));
    r.battle.rounds.push(shell);
    assert!(r.transfer_colony_control(1, false));
    assert!(!r.battle.rounds[0].switched);
    assert!(r.battle.rounds[1].switched);
    assert!(!r.battle.rounds[0].fired_by_allied(&r));
    assert!(r.battle.rounds[1].fired_by_allied(&r));
    assert!(r.transfer_colony_control(1, true));
    r.battle.rounds.truncate(1);
    flight(&mut r);
    assert!(r.battle.rounds.is_empty());
    assert_eq!(r.battle.waves.len(), 1);
    assert_eq!(r.battle.waves[0].side, Some(false));
}

#[test]
fn captured_rounds_use_one_local_flag_and_reject_impossible_histories() {
    let mut r = arena(Attack::Seize);
    let shot = shot(1, Weapon::Kinetic, [120, 48, 100], [80, 0, 0]);
    r.battle.rounds.push(shot);
    let bytes = |r: &BlastRange| {
        let mut b = Blob::new();
        r.battle.save(&mut b);
        b.v
    };
    let clear = bytes(&r);
    assert!(BlastRange::restore_serial(r.config, &r.snapshot()).is_some());
    r.battle.rounds[0].switched = true;
    let marked = bytes(&r);
    assert_eq!(marked.len(), clear.len());
    let diff = clear
        .iter()
        .zip(&marked)
        .filter_map(|(&a, &b)| (a != b).then_some((a, b)))
        .collect::<Vec<_>>();
    assert_eq!(
        diff,
        vec![(
            Weapon::Kinetic as u8,
            Weapon::Kinetic as u8 | ROUND_SWITCHED
        )]
    );
    assert!(Weapon::from_code(diff[0].1).is_none());
    // A currently hostile tank and an immune drone cannot have this mark.
    assert!(BlastRange::restore_serial(r.config, &r.snapshot()).is_none());
    r.battle.rounds[0].owner = 0;
    assert!(BlastRange::restore_serial(r.config, &r.snapshot()).is_none());
    let mut off = arena(Attack::Off);
    assert!(off.transfer_colony_control(1, true));
    off.battle.rounds.push(shot);
    assert!(BlastRange::restore_serial(off.config, &off.snapshot()).is_some());
    off.battle.rounds[0].switched = true;
    assert!(BlastRange::restore_serial(off.config, &off.snapshot()).is_none());
}
