use super::*;
use crate::blast::placement::Validator;
use modding::range::RangeLayout;

fn mission() -> &'static RangeLayout {
    static MAP: std::sync::OnceLock<RangeLayout> = std::sync::OnceLock::new();
    MAP.get_or_init(|| modding::range_expedition::layout().unwrap())
}

#[test]
fn expedition_roster_fits_original_road_above_actual_ore() {
    let map = mission();
    let original =
        RangeLayout::from_ron(include_str!("../../../data/range-proving-ground-v2.ron")).unwrap();
    assert_eq!(
        modding::ground_survey::terrain_key(map),
        modding::ground_survey::terrain_key(&original)
    );
    let m = map.expedition.as_ref().unwrap();
    let [x, z] = m.site;
    let relief = map.heightfield.as_ref().unwrap();
    for at in (m.dock[0]..=x).step_by(16) {
        assert_eq!(
            relief.height(at, at),
            Some(map.ground_level),
            "route at {at}"
        );
    }
    let strata = map.strata.unwrap();
    let top = map.ground_level;
    assert_eq!(
        strata.material_at(
            x as u32,
            (top - i32::from(strata.rich_depth)) as u32,
            z as u32,
            top as u32,
            top,
            map.size,
            false
        ),
        MAT_ORE_RICH
    );
    if let Err(error) = Validator.validate(map) {
        for i in 1..=map.units.len() {
            let mut probe = map.clone();
            probe.expedition = None;
            probe.units.truncate(i);
            assert!(
                Validator.validate(&probe).is_ok(),
                "slot {} {:?}: {error}",
                i - 1,
                probe.units[i - 1]
            );
        }
        panic!("expedition layout: {error}");
    }
}

#[test]
fn expedition_drill_pauses_and_releases_real_reserve_slots_once() {
    let m = mission().expedition.as_ref().unwrap();
    let mut p = Progress::default();
    let active = Situation {
        ordered: true,
        cutting: true,
        ..Situation::default()
    };
    assert_eq!(p.step(Phase::Setup, m, active), Phase::Setup);
    for blocked in [
        Situation {
            guards: 1,
            ..active
        },
        Situation {
            intruder: Some(m.waves[0].first),
            ..active
        },
        Situation {
            ordered: false,
            ..active
        },
        Situation {
            cutting: false,
            ..active
        },
    ] {
        let initial = p;
        assert_eq!(p.step(Phase::Fighting, m, blocked), Phase::Fighting);
        assert_eq!(p, initial);
        p.step(Phase::Fighting, m, active);
    }
    for wave in &m.waves {
        let deadline = wave.seconds * modding::clock::HZ;
        assert!(m.reserve(wave.first, deadline - 1));
        assert!(!m.reserve(wave.first, deadline));
        assert!(!m.reserve(wave.first, m.ticks()));
    }
}

#[test]
fn expedition_300_seconds_then_only_the_loaded_carrier_can_win() {
    let m = mission().expedition.as_ref().unwrap();
    let mut p = Progress::default();
    let active = Situation {
        ordered: true,
        cutting: true,
        tank: 640,
        ..Situation::default()
    };
    let home = Situation {
        home: true,
        tank: 640,
        ..Situation::default()
    };
    credit(&mut p, 1, 640);
    assert_eq!(p.core_mass, 0);
    assert_eq!(p.step(Phase::Fighting, m, home), Phase::Fighting);
    for _ in 0..300 * crate::TICKS_PER_SECOND - 1 {
        assert_eq!(p.step(Phase::Fighting, m, active), Phase::Fighting);
    }
    assert_eq!(p.ticks, m.ticks() - 1);
    let mut empty = p;
    assert_eq!(empty.step(Phase::Fighting, m, active), Phase::Defeat);
    assert_eq!(empty.loss, Some(Loss::Sample));
    credit(&mut p, MAT_ORE_RICH, 640);
    assert_eq!(p.step(Phase::Fighting, m, active), Phase::Fighting);
    assert_eq!(p.ticks, m.ticks());
    assert_eq!(
        p.step(
            Phase::Fighting,
            m,
            Situation {
                tank: 640,
                ..Situation::default()
            }
        ),
        Phase::Fighting
    );
    let mut broken = p;
    assert_eq!(
        broken.step(Phase::Fighting, m, Situation { tank: 0, ..home }),
        Phase::Defeat
    );
    assert_eq!(p.step(Phase::Fighting, m, home), Phase::Victory);
    assert_eq!(
        p.step(Phase::Victory, m, Situation::default()),
        Phase::Victory
    );
}

#[test]
fn expedition_loss_precedes_delivery_and_progress_round_trips() {
    let m = mission().expedition.as_ref().unwrap();
    for loss in [
        Loss::Crawler,
        Loss::Base,
        Loss::Drive,
        Loss::Tool,
        Loss::Escort,
        Loss::Sample,
    ] {
        let mut p = Progress {
            ticks: m.ticks(),
            core_mass: 640,
            loss: None,
        };
        assert_eq!(
            p.step(
                Phase::Fighting,
                m,
                Situation {
                    loss: Some(loss),
                    home: true,
                    tank: 640,
                    ..Situation::default()
                }
            ),
            Phase::Defeat
        );
        assert_eq!(p.loss, Some(loss));
        let mut b = Blob::new();
        p.save(&mut b);
        let mut s = Scan::new(&b.v);
        assert_eq!(s.u32(), TAG);
        assert_eq!(Progress::read(&mut s), Some(p));
        assert_eq!(s.left(), 0);
    }
}

/// Deliberately explicit opt-in. No teleports, damage shortcuts or timer skips.
/// Uses only normal attack, drill and move orders and takes a mid-bore save.
#[test]
#[ignore = "full Proving Ground v2 campaign; sim-test only"]
fn expedition_playthrough() {
    let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
        "../../../data/energy-cannon.ron"
    ))
    .unwrap();
    let map = mission();
    let m = map.expedition.as_ref().unwrap();
    let mut sim = BlastRange::with_layout(config, map.clone()).unwrap();
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    assert!(!sim.battle_order(m.carrier, Order::Dig(m.face(map)), None));
    let mut previous = None;
    let mut saved = false;
    let mut returned = false;
    let mut fought_back = false;
    let hz = modding::clock::HZ;
    while sim.tick < hz * 900 && sim.battle.phase == Phase::Fighting {
        let p = sim.expedition().unwrap().1;
        let now = sim.expedition_situation().unwrap();
        if previous != now.next_guard || sim.tick % (hz * 60) == 0 {
            eprintln!(
                "t={} drill={} guards={} tank={} core={} carrier={:?}",
                sim.tick / hz,
                p.ticks / hz,
                now.guards,
                now.tank,
                p.core_mass,
                sim.units[m.carrier].at
            );
        }
        if let Some(guard) = now.next_guard {
            if previous != Some(guard) {
                for i in 0..m.first_guard {
                    if i != m.carrier && i != m.base && sim.units[i].status.alive {
                        sim.battle_order(i, Order::Attack(guard), None);
                    }
                }
            }
        } else if previous.is_some() {
            assert!(sim.battle_order(m.carrier, Order::Dig(m.face(map)), None));
            for i in 0..m.first_guard {
                if i != m.carrier && i != m.base && sim.units[i].status.alive {
                    let spread = (i as i32 - 5) * 110;
                    sim.battle_order(
                        i,
                        Order::Move,
                        Some([m.site[0] + 320 + spread, m.site[1] + 320 - spread]),
                    );
                }
            }
        } else if !saved && p.ticks >= m.ticks() / 2 {
            let bytes = sim.snapshot();
            drop(sim);
            sim = BlastRange::restore(config, &bytes).unwrap();
            assert_eq!(sim.snapshot(), bytes);
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            saved = true;
        } else if !returned && p.ticks == m.ticks() {
            assert!(p.core_mass > 0);
            assert!(sim.battle_order(m.carrier, Order::Move, Some(m.dock)));
            returned = true;
        }
        previous = now.next_guard;
        fought_back |= sim.battle.actors[m.waves[0].first..]
            .iter()
            .any(|actor| actor.fired > 0);
        sim.step();
    }
    assert_eq!(
        sim.battle.phase,
        Phase::Victory,
        "{:?} {:?} at {:?}",
        sim.expedition(),
        sim.expedition_situation(),
        sim.units[m.carrier].at
    );
    assert!(saved && returned && fought_back);
    assert!(sim.matter.economy.ledger.balanced());
}
