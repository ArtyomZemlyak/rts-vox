use super::*;
use crate::blast::placement::Validator;
use modding::range::RangeLayout;

#[path = "../../expedition_opening.rs"]
mod expedition_opening;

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

/// Small field integration check. The first ore is deliberately exposed here.
/// Real deployed drill, edit queue, tank credit, pause and replicated result.
#[test]
fn expedition_live_drill_orders_tank_and_replica() {
    use modding::range::RangeBlock;
    let stock = mission();
    let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    map.size = [640, 192, 640];
    map.ground_level = 48;
    map.battle = true;
    map.gun_point = true;
    map.course = None;
    map.authored_surface = true;
    map.heightfield = Some(modding::range::RangeHeightfield {
        origin: [0, 0],
        cell: 16,
        size: [40, 40],
        heights: vec![map.ground_level; 40 * 40],
        materials: vec![0; 40 * 40],
        interpolated: true,
        relief: Vec::new(),
    });
    map.procedural_relief = false;
    map.forest_regions = Some(Vec::new());
    map.strata = stock.strata;
    map.economy = stock.economy.clone();
    map.blocks = vec![RangeBlock {
        min: [345, 47, 290],
        max: [405, 48, 350],
        material: MAT_ORE_RICH,
    }];
    map.units = [0, 1, 2, 9, 12].map(|i| stock.units[i].clone()).to_vec();
    for (unit, [x, z]) in
        map.units
            .iter_mut()
            .zip([[150, 120], [280, 320], [240, 470], [530, 120], [530, 510]])
    {
        unit.at = [x, 48, z];
    }
    let mut m = stock.expedition.clone().unwrap();
    m.first_guard = 3;
    m.waves.truncate(1);
    m.waves[0].first = 4;
    m.site = [375, 320];
    m.dock = [230, 120];
    m.home_radius = 120;
    m.contest_radius = 130;
    let drill = Order::Dig(m.face(&map));
    map.expedition = Some(m);
    map.validate().expect("compact expedition layout");
    Validator::default()
        .validate(&map)
        .expect("drill placement");
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut sim = BlastRange::with_layout(config, map).unwrap();
    sim.start_battle().unwrap();
    assert!(sim.idle_enemy(4));
    assert!(!sim.battle_order(1, drill, None));
    let bytes = sim.snapshot();
    sim = BlastRange::restore(config, &bytes).expect("expedition snapshot");
    assert!(sim.snapshot() == bytes);
    let near_lip = Order::Dig([376, 42, 320]);
    assert!(
        !sim.queued_order_admitted(1, near_lip, None),
        "turret is still armed"
    );
    sim.units[3].status.weapon = false;
    assert_eq!(sim.expedition_situation().unwrap().guards, 0);
    assert!(sim.queued_order_admitted(1, near_lip, None));
    assert!(!sim.battle_order(1, Order::Dig([300, 47, 320]), None));
    assert!(!sim.battle_order(1, Order::Dig([375, -1, 320]), None));
    assert!(!sim.battle_order(1, Order::Dig([400, 47, 320]), None));
    assert!(sim.battle_order(1, near_lip, None));
    assert_eq!(
        sim.battle.actors[1].order, drill,
        "queue and application must use the same column"
    );
    sim.units[3].status.alive = false;
    assert!(sim.battle_order(2, Order::Hold, None));
    for _ in 0..(4 * modding::clock::HZ) {
        sim.step();
        if sim.expedition.unwrap().core_mass > 0 {
            break;
        }
    }
    let progress = sim.expedition.unwrap();
    assert!(progress.core_mass > 0 && progress.ticks > 0, "{progress:?}");
    assert!(sim.tank_held(1).unwrap() >= progress.core_mass);
    assert!(sim.matter.economy.ledger.balanced());
    assert!(sim.battle_order(1, Order::Hold, None));
    sim.step();
    assert_eq!(sim.expedition.unwrap().ticks, progress.ticks);
    let replica = sim.build_replica().unwrap();
    assert_eq!(replica.expedition(), sim.expedition());
    assert_eq!(replica.expedition_situation(), sim.expedition_situation());
    sim.units[1].status.alive = false;
    sim.advance_expedition();
    assert_eq!(sim.expedition.unwrap().loss, Some(Loss::Crawler));
    assert_eq!(sim.battle.phase, Phase::Defeat);
}

/// Deliberately explicit opt-in. No teleports, damage shortcuts or timer skips.
/// Uses only normal attack, drill and move orders and takes a mid-bore save.
#[test]
#[ignore = "full Proving Ground v2 campaign; sim-test only"]
fn expedition_playthrough() {
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let map = mission();
    let m = map.expedition.as_ref().unwrap();
    let mut sim = BlastRange::with_layout(config, map.clone()).unwrap();
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.start_battle().unwrap();
    assert!(!sim.battle_order(m.carrier, Order::Dig(m.face(map)), None));
    sim.step();
    assert!(sim.battle.actors[..m.first_guard]
        .iter()
        .all(|a| a.target.is_none()));
    assert!(sim.units[..m.first_guard]
        .iter()
        .all(|u| u.motion.destination.is_none()));
    // Opt-in evidence for native HUD, camera, replay and save-compatibility
    // checks. Re-running a playthrough must never overwrite an old fixture.
    let output = std::env::var_os("RTS_VOX_EXPEDITION_PROOF").map(std::path::PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir(path).expect("choose a fresh parented proof directory");
    }
    let capture = |label: &str, game: &BlastRange| {
        use std::io::Write;
        let Some(path) = &output else { return };
        let mut f = std::fs::File::create_new(path.join(format!("{label}.bin"))).unwrap();
        f.write_all(&game.snapshot()).unwrap();
        eprintln!(
            "checkpoint {label} tick={} hash={:016x}",
            game.tick,
            game.state_hash()
        );
    };
    capture("assembly", &sim);
    let mut bore_started = false;
    let mut intercepted = false;
    let mut guarded = false;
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
        if !guarded && now.guards == 2 {
            capture("breakthrough", &sim);
            guarded = true;
        }
        if !bore_started && now.cutting {
            capture("drill", &sim);
            bore_started = true;
        }
        if !intercepted && now.intruder.is_some() && p.ticks > 0 && !returned {
            capture("intruder", &sim);
            intercepted = true;
        }
        if sim.tick % (hz * 30) == 0 {
            let carrier = &sim.units[m.carrier];
            let armed = sim.units[2..m.first_guard]
                .iter()
                .filter(|u| u.status.alive && u.status.weapon)
                .count();
            eprintln!("tick={} escorts={} order={:?} intruder={:?} cutting={} destination={:?} block={:?} at={:?} hold={} sample={} retaliation={}",sim.tick,armed,sim.battle.actors[m.carrier].order,now.intruder,now.cutting,carrier.motion.destination,carrier.motion.blocked,carrier.at,p.ticks,p.core_mass,fought_back);
        }
        if now.next_guard.is_some() || previous.is_some() {
            expedition_opening::issue(&mut sim, map, previous, now.next_guard);
        } else if !saved && p.ticks >= m.ticks() / 2 {
            capture("midpoint", &sim);
            let bytes = sim.snapshot();
            drop(sim);
            sim = restore_with_section(config, &bytes);
            assert!(
                sim.snapshot() == bytes,
                "mid-drill snapshot did not round-trip"
            );
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            saved = true;
        } else if !returned && p.ticks == m.ticks() {
            assert!(p.core_mass > 0);
            assert!(sim.battle_order(m.carrier, Order::Move, Some(m.dock)));
            returned = true;
            capture("delivery", &sim);
        }
        previous = now.next_guard;
        // A successful defence can intercept every raider outside the
        // exclusion circle. Record actual return fire independently of a
        // breach so the checkpoint does not rely on a particular route.
        if !fought_back && sim.battle.actors[m.waves[0].first..]
            .iter()
            .any(|actor| actor.fired > 0)
        {
            capture("defend", &sim);
            fought_back = true;
        }
        sim.step();
    }
    capture(
        if sim.battle.phase == Phase::Victory {
            "victory"
        } else {
            "incomplete"
        },
        &sim,
    );
    eprintln!("terminal tick={} phase={:?} guarded={} cutting={} intercepted={} returned={} fought_back={} sample={}",sim.tick,sim.battle.phase,guarded,bore_started,intercepted,returned,fought_back,sim.expedition().unwrap().1.core_mass);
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

fn restore_with_section(config: modding::explosion::ExplosionConfig, bytes: &[u8]) -> BlastRange {
    let mut section = ("start", 0, None);
    BlastRange::restore_observed(config, bytes, |name, offset, unit| {
        section = (name, offset, unit)
    })
    .unwrap_or_else(|| {
        panic!(
            "checkpoint failed in {} starting at byte {} of {}, slot {:?}",
            section.0,
            section.1,
            bytes.len(),
            section.2
        )
    })
}

/// Inspect a checkpoint made by the live test without having to replay
/// its entire approach. Only local test artifacts from the same build.
#[test]
#[ignore = "set RTS_VOX_EXPEDITION_SAVE to an expedition_playthrough capture"]
fn expedition_restore_checkpoint() {
    let path = std::env::var_os("RTS_VOX_EXPEDITION_SAVE").expect("path to saved checkpoint");
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let bytes = std::fs::read(path).unwrap();
    let sim = restore_with_section(config, &bytes);
    let p = sim.expedition().unwrap().1;
    let second = sim.snapshot();
    let err = bytes.iter().zip(&second).position(|(a, b)| a != b);
    assert!(
        err.is_none() && bytes.len() == second.len(),
        "checkpoint diverged at {err:?}, lengths {} and {}",
        bytes.len(),
        second.len()
    );
    eprintln!(
        "restored tick={} phase={:?} drill={} mass={} hash={:016x}",
        sim.tick,
        sim.battle.phase,
        p.ticks,
        p.core_mass,
        sim.state_hash()
    );
}

/// Keep the existing drill order through a raid or forced repositioning.
/// Only send the player home once a full sample has actually been credited.
#[test]
#[ignore = "set RTS_VOX_EXPEDITION_SAVE to an interrupted drill checkpoint"]
fn expedition_resume_drill() {
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut sim = restore_with_section(
        config,
        &std::fs::read(std::env::var_os("RTS_VOX_EXPEDITION_SAVE").unwrap()).unwrap(),
    );
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    let (m, p) = sim.expedition().unwrap();
    let (goal, carrier, dock) = (m.ticks(), m.carrier, m.dock);
    assert!(p.ticks > 0 && p.ticks < goal);
    assert!(sim.expedition_situation().unwrap().ordered);
    let start = sim.tick;
    let mut progress = p.ticks;
    let mut first = None;
    while sim.battle.phase == Phase::Fighting && progress < goal {
        assert!(sim.tick - start < goal - p.ticks + 120 * modding::clock::HZ);
        sim.step();
        let after = sim.expedition().unwrap().1;
        assert!((progress..=progress + 1).contains(&after.ticks));
        if after.ticks > progress {
            let site = sim.expedition_situation().unwrap();
            assert_eq!(site.guards, 0);
            assert_eq!(site.intruder, None);
            if first.is_none() {
                first = Some(sim.tick);
                eprintln!(
                    "drill resumed tick={} hold={} at={:?}",
                    sim.tick, after.ticks, sim.units[carrier].at
                );
            }
        }
        progress = after.ticks;
    }
    assert!(first.is_some());
    assert_eq!(progress, goal);
    assert!(sim.expedition().unwrap().1.core_mass > 0);
    assert!(sim.battle_order(carrier, Order::Move, Some(dock)));
    check_return(sim);
}

/// Replay the order already present in a delivery checkpoint. No new
/// commands, nudges or changes to the units or their navigation profile.
#[test]
#[ignore = "set RTS_VOX_EXPEDITION_SAVE to a live delivery checkpoint"]
fn expedition_resume_delivery() {
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut sim = restore_with_section(
        config,
        &std::fs::read(std::env::var_os("RTS_VOX_EXPEDITION_SAVE").unwrap()).unwrap(),
    );
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    check_return(sim);
}

fn check_return(mut sim: BlastRange) {
    let (m, p) = sim.expedition().unwrap();
    assert_eq!(p.ticks, m.ticks());
    assert!(p.core_mass > 0);
    let (carrier, dock) = (m.carrier, m.dock);
    assert_eq!(sim.units[carrier].motion.destination, Some(dock));
    let start = sim.tick;
    let mut last = sim.units[carrier].at;
    let mut still = 0;
    let mut longest = 0;
    eprintln!(
        "replay delivery tick={start} hash={:016x}",
        sim.state_hash()
    );
    while sim.tick - start < 300 * modding::clock::HZ && sim.battle.phase == Phase::Fighting {
        let u = &sim.units[carrier];
        let state = &u.motion;
        if (u.at[0] - last[0]).abs() + (u.at[2] - last[2]).abs() > 3 {
            last = u.at;
            still = 0;
        } else {
            still += 1;
            longest = longest.max(still);
        }
        if still == 80 || sim.tick % 160 == 0 || (81..=88).contains(&still) {
            eprintln!("delivery tick={} at={:?} centre={:?} yaw={} rate={} vel={} still={} enabled={} blocked={} pending={:?} recovery={:?} wait={:?} path={}/{} partial={} next={:?}",
                sim.tick,u.at,state.pos.map(|v|v.raw()>>22),state.drive.head,state.drive.yaw_rate,state.drive.vel.raw()>>22,
                still,state.enabled,state.blocked,state.search_pending(),state.recovery_state(),state.route_wait_evidence(),state.cursor,state.path.len(),state.partial_path,state.path.iter().skip(state.cursor).take(3).collect::<Vec<_>>());
        }
        if still == 80 {
            eprintln!(
                "body {:?} floors {:?} step={} speed={} engine={} alive={}",
                state.obstacle_footprint(&u.body),
                state.floors,
                state.step,
                state.speed,
                u.status.engine,
                u.status.alive,
            );
            for (id, v) in sim.units.iter().enumerate() {
                if id != carrier && (u.at[0] - v.at[0]).abs().max((u.at[2] - v.at[2]).abs()) < 220 {
                    eprintln!(
                        "neighbour {id} kind={:?} at={:?} alive={} target={:?}",
                        v.kind, v.at, v.status.alive, v.motion.destination
                    );
                }
            }
        }
        assert!(still < 1200, "one minute without leaving a 30 cm patch");
        sim.step();
    }
    eprintln!(
        "dock tick={} phase={:?} longest_pause={} hash={:016x}",
        sim.tick,
        sim.battle.phase,
        longest,
        sim.state_hash()
    );
    assert_eq!(sim.battle.phase, Phase::Victory);
    assert!(sim.matter.economy.ledger.balanced());
}
