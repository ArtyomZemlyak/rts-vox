//! Exercise the actual presentation controller with ordinary SIM commands.
use super::*;
use modding::range_skirmish::{self, MissionGoal};
use sim_core::blast::{
    battle::{Order, Phase},
    read_model::View,
};

fn setup(id: usize) -> (BlastRange, MissionRun) {
    let preset = range_skirmish::stock(id).unwrap();
    let base = RangeLayout::from_ron(include_str!("../../../../../../data/range-km.ron")).unwrap();
    let cfg =
        ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron")).unwrap();
    // These finite campaign fixtures assert Victory, unlike the endless menu sandbox.
    let mut layout = preset.apply_to(base).unwrap();
    layout.endless_battle = false;
    let mut sim = BlastRange::with_layout(cfg, layout).unwrap();
    sim.set_physics_workers(2);
    sim.set_navigation_workers(2);
    sim.start_battle().unwrap();
    let mut run = MissionRun::new(preset.mission.unwrap());
    run.begin(&mut sim, 1);
    (sim, run)
}

#[test]
fn mission_terminal_result_does_not_leave_an_unreachable_waypoint() {
    let (mut sim, mut run) = setup(6);
    let mut view = View::new(&sim, 1);
    for unit in view.units.iter_mut().filter(|u| !u.allied) {
        unit.status.alive = false;
    }
    view.phase = Phase::Victory;
    run.update(&view);
    assert!(run.failure.is_some());
    assert!(run.readout().contains("РУБЕЖ НЕ ДОСТИГНУТ"));
    assert!(run.waypoint().is_none());
    // The final publication can contain arrival and victory together.
    run.begin(&mut sim, 1);
    let (point, _) = run.waypoint().unwrap();
    view.units[0].position[0] = fx::Fx::from_int(point[0]);
    view.units[0].position[2] = fx::Fx::from_int(point[1]);
    run.update(&view);
    assert!(run.failure.is_none());
    assert_eq!(run.step, run.definition.steps.len());
    assert!(run.readout().contains("ВЫПОЛНЕНА"));
    run.begin(&mut sim, 2);
    assert!(run.failure.is_none());
    assert_eq!(run.step, 0);
    view.generation = 2;
    view.phase = Phase::Defeat;
    view.units[0].status.alive = false;
    view.units[1].status.alive = false;
    run.update(&view);
    assert!(run.failure.is_some());
    assert!(run.waypoint().is_none());
}

#[test]
fn mission_protection_remains_active_until_in_flight_combat_finishes() {
    let (mut sim, mut run) = setup(13);
    let mut view = View::new(&sim, 1);
    let MissionGoal::Reach { actors, point, .. } = run.definition.steps[0].goal.clone() else {
        panic!()
    };
    for id in actors {
        view.units[id].position[0] = fx::Fx::from_int(point[0]);
        view.units[id].position[2] = fx::Fx::from_int(point[1]);
    }
    for unit in view.units.iter_mut().filter(|u| !u.allied) {
        unit.status.alive = false;
    }
    run.update(&view);
    assert_eq!(run.step, run.definition.steps.len());
    assert!(!run.complete);
    assert!(run.readout().contains("дождитесь завершения боя"));
    view.units[run.definition.protect[0]].status.alive = false;
    run.update(&view);
    assert!(run.readout().contains("потерян защищаемый объект"));
    assert!(!run.complete);
    // Even without a protected actor, mutually lethal final shots are a draw.
    run.begin(&mut sim, 1);
    run.definition.protect.clear();
    view.phase = Phase::Draw;
    run.update(&view);
    assert!(run.failure.is_some());
    assert!(!run.complete);
}

#[test]
fn mission_publication_clears_foreign_world_and_preserves_queued_replay() {
    let mut source = hud::tests::app();
    let mut scene = source.world_mut().remove_resource::<Scene>().unwrap();
    let mut run = MissionRun::new(range_skirmish::stock(6).unwrap().mission.unwrap());
    run.begin(&mut scene.sim, scene.generation);
    scene.generation += 1;
    let mut panel = Panel::new(true, false);
    panel.mission = Some(run);
    panel.briefing = "Previous world's briefing".into();
    panel.battle_launch = true;
    let mut app = App::new();
    app.insert_resource(scene)
        .insert_resource(panel)
        .init_resource::<super::super::ui_snapshot::UiSnapshot>()
        .add_systems(Update, super::super::ui_snapshot::publish);
    app.update();
    assert!(app.world().resource::<Panel>().mission.is_some());
    app.world_mut().resource_mut::<Panel>().battle_launch = false;
    app.update();
    let panel = app.world().resource::<Panel>();
    assert!(panel.mission.is_none());
    assert!(panel.briefing.is_empty());
}

fn attack(sim: &mut BlastRange, actors: &[usize], target: usize) {
    for &id in actors {
        if sim.units[id].status.alive {
            sim.battle_order(id, Order::Attack(target), None);
        }
    }
}
fn move_group(sim: &mut BlastRange, actors: &[usize], point: [i32; 2]) {
    let slots = sim.battle_formation_destinations(actors, point);
    assert!(sim.battle_group_move(&slots, point) > 0);
}

#[test]
fn mission_progress_counts_arrivals_and_destroyed_targets() {
    let (sim, mut run) = setup(7);
    let mut view = View::new(&sim, 1);
    run.update(&view);
    assert!(run.readout().contains("Юниты в зоне: 0/2"));
    let (point, _) = run.waypoint().unwrap();
    for id in 0..2 {
        view.units[id].position[0] = fx::Fx::from_int(point[0]);
        view.units[id].position[2] = fx::Fx::from_int(point[1]);
        run.update(&view);
        if id == 0 {
            assert!(run.readout().contains("Юниты в зоне: 1/2"));
        }
    }
    assert!(run.readout().contains("Цели уничтожены: 0/2"));
    view.units[4].status.alive = false;
    run.update(&view);
    assert!(run.readout().contains("Цели уничтожены: 1/2"));
    assert!(run.waypoint().is_none());
}

#[test]
fn mission_critical_gun_failure_is_explicit_and_resets_on_replay() {
    let (mut sim, mut run) = setup(16);
    let mut view = View::new(&sim, 1);
    view.units[0].status.weapon = false;
    assert!(view.units[0].status.alive);
    run.update(&view);
    assert!(run.readout().contains("потеряно ключевое орудие"));
    assert!(run.waypoint().is_none());
    run.begin(&mut sim, 2);
    run.update(&view);
    assert!(
        run.failure.is_none(),
        "old publication cannot fail the replay"
    );
    view.generation = 2;
    view.units[0].status.weapon = true;
    run.update(&view);
    assert!(run.failure.is_none());
    assert!(run.waypoint().is_some());
}

#[test]
fn mission_navigation_tracks_live_targets_participants_and_world_generation() {
    let (sim, mut run) = setup(13);
    let mut view = View::new(&sim, 1);
    run.update(&view);
    assert_eq!(run.focus_point(&view), Some([3880, 2650]));
    assert_eq!(run.participants(&view), vec![4, 5]);
    // Losing one reserve still allows the remaining tank to complete the goal.
    view.units[4].status.alive = false;
    run.update(&view);
    assert!(run.failure.is_none());
    assert_eq!(run.participants(&view), vec![5]);
    view.units[5].position[0] = fx::Fx::from_int(3880);
    view.units[5].position[2] = fx::Fx::from_int(2650);
    run.update(&view);
    assert_eq!(run.step, 1);
    assert_eq!(run.participants(&view), vec![0, 1, 2]);
    let position = |view: &View, id: usize| {
        [
            view.units[id].position[0].to_int_trunc(),
            view.units[id].position[2].to_int_trunc(),
        ]
    };
    assert_eq!(run.focus_point(&view), Some(position(&view, 6)));
    view.units[6].status.alive = false;
    run.update(&view);
    assert_eq!(run.focus_point(&view), Some(position(&view, 7)));
    view.generation = 2;
    assert!(run.focus_point(&view).is_none());
    assert!(run.participants(&view).is_empty());
    view.generation = 1;
    view.units[3].status.alive = false;
    run.update(&view);
    assert!(run.focus_point(&view).is_none());
    assert!(run.participants(&view).is_empty());
}

#[test]
fn mission_loss_of_required_arrivals_fails_without_sending_orders() {
    let (sim, mut run) = setup(7);
    let mut view = View::new(&sim, 1);
    let hash = sim.state_hash();
    for id in 0..3 {
        view.units[id].status.alive = false;
    }
    run.update(&view);
    assert!(run.readout().contains("недостаточно уцелевших"));
    assert!(run.focus_point(&view).is_none());
    assert_eq!(sim.state_hash(), hash);
}

#[test]
#[ignore = "physical T3 failure path; run explicitly in release"]
fn mission_t3_auto_reports_critical_gun_loss_without_ending_sim() {
    let (mut sim, mut run) = setup(16);
    for _ in 0..60 {
        sim.step();
    }
    let MissionGoal::Reach { actors, point, .. } = run.definition.steps[0].goal.clone() else {
        panic!()
    };
    move_group(&mut sim, &actors, point);
    attack(&mut sim, &[0], 4);
    let mut view = View::new(&sim, 1);
    while sim.tick < 9000 && sim.battle.phase == Phase::Fighting && run.step == 0 {
        sim.step();
        view.update(&sim, 1);
        run.update(&view);
    }
    assert!(run.step > 0 && run.failure.is_none());
    for id in 0..sim.units.len() {
        if sim.allied(id) {
            sim.battle_order(id, Order::Auto, None);
        }
    }
    sim.step();
    // An automatic battery can now win intact. Exercise a reproducible physical
    // loss instead of relying on the opponent hitting exactly the muzzle.
    // Charge each separated cell to debris and re-evaluate via normal load.
    let gun = &mut sim.units[0];
    assert!(gun.status.weapon && gun.articulated_siege());
    let path = *gun.weapon_path(0).unwrap();
    let x = path.max[0] - 1;
    for y in path.min[1]..path.max[1] {
        for z in path.min[2]..path.max[2] {
            let cell = [x, y, z].map(usize::from);
            let body = &gun.body.segments[0].body;
            if !body.vol.get(cell[0], cell[1], cell[2]) {
                continue;
            }
            let (total, motion) = sim.matter.body_price(body, cell);
            sim.matter.aside(total - motion, |matter| {
                assert!(matches!(
                    matter.crush(0, gun, 1, cell, &gun.seg_frames[0]),
                    sim_core::blast::matter::ClaimResult::Applied
                ));
            });
            assert!(gun.body.segments[0].body.remove(cell[0], cell[1], cell[2]));
            gun.seg_removed.push((0, [x, y, z]));
            gun.seg_detached += 1;
            gun.revision += 1;
        }
    }
    assert!(!gun.barrel_connected(0));
    let checkpoint = sim.snapshot();
    let config = sim.config.clone();
    drop(sim);
    let sim = BlastRange::restore(config, &checkpoint).expect("severed T3 checkpoint");
    view.update(&sim, 1);
    run.update(&view);
    println!(
        "CRITICAL_GUN tick={} phase={:?} own={:?} hash={:016x}",
        sim.tick,
        sim.battle.phase,
        sim.battle_counts(),
        sim.state_hash()
    );
    assert_eq!(sim.battle.phase, Phase::Fighting);
    assert!(sim.units[0].status.alive && !sim.units[0].status.weapon);
    assert!(sim.units[1].status.alive);
    assert!(run.readout().contains("потеряно ключевое орудие"));
    assert!(run.waypoint().is_none());
    assert!(sim.matter.economy.ledger.balanced());
}

#[test]
#[ignore = "full twelve-mission playthroughs; run explicitly in release"]
fn mission_stock_playthroughs_use_real_orders_and_reach_victory() {
    // The twelve deployment missions, from artillery through base defence.
    // Later stock entries include scripted economy scenarios without a Reach goal.
    for id in 6..=17 {
        let (mut sim, mut run) = setup(id);
        let own: Vec<_> = (0..sim.units.len()).filter(|&i| sim.allied(i)).collect();
        for _ in 0..60 {
            sim.step();
        }
        assert!(sim.battle.actors.iter().all(|a| a.fired == 0), "start {id}");
        let MissionGoal::Reach { actors, point, .. } = run.definition.steps[0].goal.clone() else {
            panic!("deployment first")
        };
        move_group(&mut sim, &actors, point);
        if id >= 13 {
            for &i in &own {
                if !actors.contains(&i) {
                    sim.battle_order(i, Order::Auto, None);
                }
            }
        }
        if id == 16 {
            attack(&mut sim, &[0], 5);
        }
        if id == 17 {
            move_group(&mut sim, &[4], [5660, 3400]);
        }
        if id == 12 {
            attack(&mut sim, &[6, 7], 11);
        }
        let mut view = View::new(&sim, 1);
        let mut previous_step = usize::MAX;
        let mut target = None;
        let mut flank = false;
        while sim.tick < 9000 && sim.battle.phase == Phase::Fighting {
            view.update(&sim, 1);
            run.update(&view);
            assert!(
                run.failure.is_none(),
                "mission {id}, tick {}: {}",
                sim.tick,
                run.readout()
            );
            if run.step != previous_step {
                println!("mission={id} tick={} step={}", sim.tick, run.step);
                previous_step = run.step;
                target = None;
                if (13..=14).contains(&id) && run.step == 1 {
                    move_group(&mut sim, &actors, [3680, 2820]);
                } else if id == 15 && run.step == 1 {
                    move_group(&mut sim, &actors, [3920, 2980]);
                } else if id == 16 && run.step == 1 {
                    move_group(&mut sim, &actors, [3400, 2980]);
                }
            }
            if let Some(range_skirmish::MissionStep {
                goal: MissionGoal::Destroy { actors: foes },
                ..
            }) = run.definition.steps.get(run.step)
            {
                let next = if id == 16 {
                    [5, 4, 6, 7]
                        .into_iter()
                        .find(|&i| foes.contains(&i) && sim.units[i].status.alive)
                        .or_else(|| foes.iter().copied().find(|&i| sim.units[i].status.alive))
                } else {
                    foes.iter().copied().find(|&i| sim.units[i].status.alive)
                };
                if (13..=16).contains(&id) {
                    if id == 15 {
                        if let Some(nearest_tank) = [4, 5, 6, 7]
                            .into_iter()
                            .filter(|&i| sim.units[i].status.alive)
                            .min_by_key(|&i| sim.units[i].motion.pos[0].to_int_trunc())
                            .or(next)
                        {
                            if sim.units[0].status.alive
                                && sim.battle.actors[0].order != Order::Attack(nearest_tank)
                            {
                                sim.battle_order(0, Order::Attack(nearest_tank), None);
                            }
                        }
                    } else if id == 16 {
                        if let Some(t) = next {
                            if sim.units[0].status.alive
                                && sim.battle.actors[0].order != Order::Attack(t)
                            {
                                sim.battle_order(0, Order::Attack(t), None);
                            }
                        }
                    }
                    let guard = match id {
                        15 => [3920, 2980],
                        16 => [3400, 2980],
                        _ => [3680, 2820],
                    };
                    let close = if id == 15 {
                        foes.iter()
                            .copied()
                            .filter(|&i| {
                                sim.units[i].status.alive
                                    && sim.units[i].motion.pos[0].to_int_trunc()
                                        <= if i == 8 { 4150 } else { 3980 }
                            })
                            .min_by_key(|&i| sim.units[i].motion.pos[0].to_int_trunc())
                    } else if id == 16 {
                        foes.iter()
                            .copied()
                            .filter(|&i| {
                                sim.units[i].status.alive
                                    && ((sim.units[i].kind == RangeUnitKind::ArtilleryT2
                                        && sim.units[i].motion.pos[0].to_int_trunc() <= 5300)
                                        || sim.units[i].motion.pos[0].to_int_trunc() <= 3980)
                            })
                            .min_by_key(|&i| sim.units[i].motion.pos[0].to_int_trunc())
                            .or_else(|| next.filter(|&t| t >= 6))
                    } else {
                        foes.iter().copied().find(|&i| {
                            sim.units[i].status.alive
                                && sim.units[i].motion.pos[0].to_int_trunc() <= 3980
                        })
                    };
                    if close != target {
                        target = close;
                        if let Some(c) = close {
                            attack(&mut sim, &actors, c);
                        } else if actors.iter().any(|&a| sim.units[a].status.alive) {
                            move_group(&mut sim, &actors, guard);
                        }
                    }
                    if id == 16 && close.is_none() {
                        for &a in &actors {
                            if sim.units[a].status.alive
                                && sim.battle.actors[a].order == Order::Auto
                            {
                                sim.battle_order(a, Order::Hold, None);
                            }
                        }
                    }
                } else if next != target {
                    target = next;
                    if let Some(t) = next {
                        if id == 8 && !flank {
                            move_group(&mut sim, &own, [6040, 3320]);
                            flank = true;
                        } else if id == 10 {
                            for (n, &i) in own.iter().enumerate() {
                                let point = [
                                    5240,
                                    sim.units[t].motion.pos[2].to_int_trunc() + (n as i32 - 1) * 80,
                                ];
                                sim.battle_order(i, Order::Move, Some(point));
                            }
                        } else if id == 17 {
                            attack(&mut sim, &[4], 9);
                            attack(&mut sim, &[1, 2, 3, 5], t);
                        } else {
                            attack(&mut sim, &own, t);
                        }
                    }
                }
            }
            sim.step();
            if sim.tick % 600 == 0 {
                println!(
                    "mission={id} tick={} counts={:?}",
                    sim.tick,
                    sim.battle_counts()
                );
            }
        }
        view.update(&sim, 1);
        run.update(&view);
        println!("RESULT mission={id} tick={} step={} phase={:?} own={} fired={:?} balanced={} hash={:016x}", sim.tick, run.step, sim.battle.phase, sim.battle_counts()[0], sim.battle.actors.iter().map(|a|a.fired).collect::<Vec<_>>(), sim.matter.economy.ledger.balanced(), sim.state_hash());
        assert_eq!(sim.battle.phase, Phase::Victory, "mission {id}");
        assert!(run.failure.is_none(), "mission {id}: {}", run.readout());
        assert_eq!(run.step, run.definition.steps.len(), "mission {id}");
        assert!(run.complete, "mission {id}");
        assert!(
            run.definition
                .protect_weapons
                .iter()
                .all(|&i| sim.units[i].status.weapon),
            "mission {id}"
        );
        if id == 13 {
            assert!(
                (0..3).filter(|&i| sim.battle.actors[i].fired > 0).count() >= 2,
                "T1 crossfire needs multiple turrets"
            );
        }
        assert!(
            run.definition
                .protect
                .iter()
                .all(|&i| sim.units[i].status.alive),
            "mission {id}"
        );
        assert!(
            own.iter()
                .any(|&i| sim.units[i].kind == run.definition.focus
                    && sim.battle.actors[i].fired > 0)
                || run.definition.focus == RangeUnitKind::Base,
            "focus weapon unused {id}"
        );
        assert!(sim.matter.economy.ledger.balanced(), "mission {id}");
    }
}
