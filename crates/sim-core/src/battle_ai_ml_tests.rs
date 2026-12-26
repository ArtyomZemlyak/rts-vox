use super::*;
use crate::blast::ai::Policy;
use modding::battle_ai_ml::BattleAiMode;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeBlock, RangeLayout, RangeShieldDef, RangeUnitDef, RangeUnitKind};
use std::sync::Arc;

const FLOOR: i32 = 16;

#[test]
fn mirrored_laboratory_battle_records_real_orders_without_changing_state() {
    use crate::blast::battle::commands::BattleLifecycle;
    use modding::laboratory::experiments::{self, Input};

    let experiments: Vec<_> = experiments::stock().into_iter()
        .filter(|e| e.plan.inputs.contains(&Input::Autonomy))
        .collect();
    for id in ["ai-open", "ai-cover", "ai-shields", "ai-arc", "ai-gates", "ai-siege", "ai-crossfire"] {
        assert!(experiments.iter().any(|e| e.id == id), "{id}");
    }
    for e in experiments {
        crate::blast::placement::Validator::default().validate(&e.layout)
            .unwrap_or_else(|error| panic!("{} placement: {error}", e.id));
        modding::laboratory::catalog::parts_of_layout(e.layout.clone())
            .unwrap_or_else(|error| panic!("{} editable layout: {error}", e.id));
        assert_eq!(e.layout.units.len() % 2, 0, "{}", e.id);
        assert_eq!(e.layout.unit_yaws.len(), e.layout.units.len(), "{}", e.id);
        let n = e.layout.units.len() / 2;
        assert!((1..=12).contains(&n), "{}", e.id);
        let (a, b) = e.layout.units.split_at(n);
        for (i, (left, right)) in a.iter().zip(b).enumerate() {
            assert!(left.allied && !right.allied);
            assert_eq!(left.kind, right.kind);
            assert_eq!(left.weapon, right.weapon);
            assert_eq!(left.at[0] + right.at[0], e.layout.size[0] as i32);
            assert_eq!(left.at[1], right.at[1]);
            assert_eq!(left.at[2] + right.at[2], e.layout.size[2] as i32);
            assert_eq!((e.layout.unit_yaws[i] + 2) % 4, e.layout.unit_yaws[i + n]);
        }
        let [width, _, depth] = e.layout.size.map(|n| n as i32);
        for block in &e.layout.blocks {
            let [x, y, z] = block.min;
            let [x2, y2, z2] = block.max;
            assert!(e.layout.blocks.iter().any(|b| {
                b.min == [width - x2, y, depth - z2] && b.max == [width - x, y2, depth - z]
                    && b.material == block.material
            }), "{} cover symmetry", e.id);
        }
        for shield in &e.layout.shields {
            let [x, y, z] = shield.at;
            assert!(e.layout.shields.iter().any(|s| s.at == [width - x, y, depth - z]
                && s.radius == shield.radius), "{} shield symmetry", e.id);
        }
        let create = || {
            let mut range = BlastRange::with_layout(test_config(), e.layout.clone()).unwrap();
            range.set_physics_workers(1);
            range.set_navigation_workers(1);
            let stock = Tuning::stock();
            range.set_battle_ai_ml_overrides(
                Some(Arc::new(stock.with_mode(BattleAiMode::Rules))),
                Some(Arc::new(stock)),
            );
            range.start_free_control().unwrap();
            range.execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true }).unwrap();
            range.start_battle().unwrap();
            range
        };
        let mut plain = create();
        let mut traced = create();
        let observed = traced.enemy_ai_observation().unwrap();
        traced.enable_battle_ai_trace();
        assert!(traced.battle_ai_trace().is_none());
        for _ in 0..2 {
            plain.step();
            traced.step();
            assert_eq!(traced.state_hash(), plain.state_hash());
        }
        let frame = traced.battle_ai_trace().expect(&e.id);
        assert_eq!(frame.allied.telemetry.mlp_evals, 0);
        assert!(frame.enemy.telemetry.mlp_evals > 0, "{}", e.id);
        for (side, actors) in [(true, &frame.allied.actors), (false, &frame.enemy.actors)] {
            assert_eq!(actors.len(), observed.units.iter().filter(|u| u.allied == side && u.armed).count(), "{}", e.id);
            assert!(actors.iter().any(|a| a.ranked_target.is_some()), "{}", e.id);
            for a in actors {
                assert_eq!(traced.allied(a.actor), side);
                assert_eq!(a.accepted_order(), Some(a.order), "{}", e.id);
                assert!(a.candidates.iter().all(|c| c.model.is_some() != side));
            }
        }
        let scores = || frame.enemy.actors.iter().flat_map(|a| &a.candidates).filter_map(|c| c.model);
        match e.id.as_str() {
            "ai-cover" => {
                let a = &frame.allied.actors[0];
                let b = &frame.enemy.actors[0];
                assert_ne!(a.ranked_target.map(|t| t - n), b.ranked_target);
                assert!(b.candidates.iter().any(|c| !c.model.unwrap().los.los_clear));
            }
            "ai-shields" => {
                assert!(scores().any(|m| m.inputs[22] > 0));
                assert!(scores().any(|m| m.inputs[22] < 0));
            }
            "ai-arc" => {
                let gun = frame.enemy.actors.iter().find(|a| traced.units[a.actor].kind.artillery()).unwrap();
                assert!(gun.candidates.iter().filter_map(|c| c.model)
                    .any(|m| !m.los.los_clear && m.los.arc_clear));
            }
            "ai-gates" => {
                assert!(scores().any(|m| m.los.los_clear));
                assert!(scores().any(|m| !m.los.los_clear));
            }
            "ai-siege" => {
                assert!(frame.enemy.actors.iter().any(|a| a.reason == trace::Reason::Siege));
                assert!(frame.enemy.actors.iter().any(|a| a.reason == trace::Reason::Emplacement));
            }
            "ai-crossfire" => assert!(frame.enemy.actors.iter().any(|a| a.scored >= 4)),
            _ => {}
        }
    }
}

fn test_config() -> ExplosionConfig {
    let mut c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
        .expect("explosion.ron");
    c.energy = 1800;
    c
}

#[test]
fn stock_battle_controller_defaults_to_salvo_hybrid_v18() {
    let layout = skirmish_layout(
        [640, 128, 640],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [192, FLOOR, 320],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [448, FLOOR, 320],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![],
    );
    let range = BlastRange::with_layout(test_config(), layout).unwrap();
    for allied in [true, false] {
        let tuning = range.battle_ai_ml_tuning(allied);
        assert!(tuning.enabled);
        assert_eq!(tuning.effective_mode(), BattleAiMode::Hybrid);
        assert_eq!(tuning.version, SALVO_HYBRID_VERSION);
    }
}

fn skirmish_layout(
    size: [u32; 3],
    units: Vec<RangeUnitDef>,
    blocks: Vec<RangeBlock>,
    shields: Vec<RangeShieldDef>,
) -> RangeLayout {
    let mut l =
        RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
    l.battle = true;
    l.endless_battle = true;
    l.gun_point = true;
    l.gun_kind = RangeUnitKind::Tank;
    l.gun = [size[0] as i32 - 64, FLOOR, size[2] as i32 - 64];
    l.target = [size[0] as i32 - 96, FLOOR, 96];
    l.size = size;
    l.clear_min = [0, 0];
    l.clear_max = [size[0] as i32, size[2] as i32];
    l.shields = shields;
    l.roads.clear();
    l.initial_debris.clear();
    l.zones.clear();
    l.economy = None;
    l.ready = None;
    l.unit_yaws.clear();
    l.units = units;
    l.blocks = blocks;
    l.mounds.clear();
    if let Some(c) = l.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.ramps.clear();
        c.patrols.clear();
    }
    l
}

#[test]
fn voxel_los_distinguishes_open_line_from_rock_ridge_and_artillery_arc() {
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [240, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 512],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 760],
                allied: false,
                weapon: None,
            },
        ],
        // Tall solid rock ridge blocking direct fire to enemy #1 (z=512), but NOT enemy #2 (z=760)
        vec![RangeBlock {
            min: [460, FLOOR, 440],
            max: [500, FLOOR + 44, 584],
            material: 1,
        }],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();

    let blocked = terrain_los_features(&range.world, [240, 512], FLOOR, [720, 512], FLOOR);
    let clear = terrain_los_features(&range.world, [240, 512], FLOOR, [720, 760], FLOOR);
    assert!(!blocked.los_clear, "ridge must block direct LOS");
    assert!(blocked.block_excess >= 16, "ridge excess={}", blocked.block_excess);
    assert!(blocked.arc_clear, "parabolic artillery arc must clear a 44-voxel ridge");
    assert!(clear.los_clear, "flank line must have clean LOS");
    assert_eq!(clear.block_excess, 0);

    // Unpatched stock `Tuning::stock()` must prefer clear-LOS enemy #2 over closer
    // ridge-occluded enemy #1 without any manual hyperparameter patching.
    let obs = range.enemy_ai_observation().unwrap();
    let stock = Tuning::stock();
    assert!(
        stock.los_block_penalty >= 350
            && stock.focus_bonus >= 250
            && stock.wounded_finish_bonus >= 250
            && stock.kite_threshold > 0
            && stock.cover_threshold > 0,
        "stock battle-ai-ml.ron parameters must be non-collapsed: {stock:?}"
    );
    let decisions = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &stock,
    );
    let order = decisions
        .iter()
        .find(|d| d.actor == 0)
        .map(|d| d.order)
        .expect("tank 0 decision");
    assert_eq!(
        order,
        AiOrder::Attack(2),
        "stock Tuning must prefer clear-LOS target 2 over occluded target 1, got {order:?}"
    );

    let mut obs = obs;
    let actor = obs.units.iter_mut().find(|u| u.id == 0).unwrap();
    actor.ordered_target = Some(1);
    actor.attack_ranges[RangeUnitKind::Tank.index()] = 800;
    let mut policy = stock;
    policy.version = 1;
    policy.los_block_penalty = 0;
    policy.target_weight_milli = 0;
    policy.flank_threshold = 127;
    policy.kite_threshold = 127;
    policy.cover_threshold = 127;
    let select = |policy: &Tuning| {
        decide_tactical_ml(
            &range,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &obs,
            true,
            policy,
        )
        .into_iter()
        .find(|decision| decision.actor == 0)
        .unwrap()
        .order
    };
    assert_eq!(select(&policy), AiOrder::Attack(1));
    for version in [FIRE_PRIORITY_VERSION, FIRE_PRIORITY_APPROACH_VERSION] {
        policy.version = version;
        assert_eq!(select(&policy), AiOrder::Attack(2));
    }
    policy.version = PRE_CONTACT_APPROACH_VERSION;
    assert_eq!(select(&policy), select(&Tuning::disabled_zero()));
}

#[test]
fn distributed_focus_does_not_increase_the_credit_for_the_first_ally() {
    let mut policy = Tuning::stock();
    policy.focus_bonus = 400;
    assert_eq!(tactical_focus_bonus(&policy, 2), 500);
    policy.version = 1;
    assert_eq!(tactical_focus_bonus(&policy, 2), 800);
    policy.version = DISTRIBUTED_FOCUS_VERSION;
    assert_eq!(tactical_focus_bonus(&policy, 0), 0);
    assert_eq!(tactical_focus_bonus(&policy, 1), 400);
    assert_eq!(tactical_focus_bonus(&policy, 2), 500);
    assert_eq!(tactical_focus_bonus(&policy, 4), 600);
}

#[test]
fn squad_focus_fire_and_wounded_shield_retreat_trigger_cleanly() {
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [340, FLOOR, 480],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [340, FLOOR, 540],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [700, FLOOR, 480],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [700, FLOOR, 540],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![RangeShieldDef {
            at: [180, FLOOR, 510],
            radius: 92,
        }],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();

    // Mark enemy #3 as meaningfully damaged (~25% voxel ablation) so both allied tanks focus-fire #3
    // using unpatched `Tuning::stock()`!
    let dmg_cells = (unit_solid_voxels(&range.units[3]) / 4).max(200);
    let sample_cells: Vec<[u8; 3]> = (0..dmg_cells)
        .map(|i| [(i % 32) as u8, ((i / 32) % 32) as u8, ((i / 1024) % 16) as u8])
        .collect();
    range.units[3].removed.extend_from_slice(&sample_cells);

    let obs = range.enemy_ai_observation().unwrap();
    let stock = Tuning::stock();
    let decisions = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &stock,
    );
    let o0 = decisions.iter().find(|d| d.actor == 0).unwrap().order;
    let o1 = decisions.iter().find(|d| d.actor == 1).unwrap().order;
    assert_eq!(o0, AiOrder::Attack(3), "tank 0 should focus wounded enemy #3");
    assert_eq!(o1, AiOrder::Attack(3), "tank 1 should intra-tick focus wounded enemy #3");

    // Now damage allied tank #0 -> unpatched `Tuning::stock()` must retreat inside the safe
    // standing shield dome, offset away from the exact occupied dome center `[180, 510]`.
    range.units[0].removed.extend_from_slice(&sample_cells);
    let decisions2 = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &stock,
    );
    let retreat = decisions2.iter().find(|d| d.actor == 0).unwrap().order;
    match retreat {
        AiOrder::Move(wp) => {
            assert!(
                inside_any_standing_shield(&range, wp),
                "retreat waypoint {wp:?} must lie inside the standing shield dome"
            );
            assert_ne!(
                wp,
                [180, 510],
                "shield cover waypoint must be offset clear of the occupied dome center"
            );
            assert!(
                dist_euclid(wp, [700, 480]) > dist_euclid([340, 480], [700, 480]),
                "shield cover waypoint {wp:?} must move away from the threat"
            );
        }
        other => panic!(
            "wounded tank should retreat into standing shield dome with unpatched stock Tuning, got {other:?}"
        ),
    }
}

#[test]
fn battle_ai_ml_preserves_multithread_and_snapshot_determinism() {
    let build = |workers: usize| {
        let layout = skirmish_layout(
            [1152, 144, 1152],
            vec![
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [260, FLOOR, 460],
                    allied: true,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [260, FLOOR, 660],
                    allied: true,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [860, FLOOR, 460],
                    allied: false,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [860, FLOOR, 660],
                    allied: false,
                    weapon: None,
                },
            ],
            vec![RangeBlock {
                min: [540, FLOOR, 500],
                max: [580, FLOOR + 38, 620],
                material: 1,
            }],
            vec![RangeShieldDef {
                at: [180, FLOOR, 560],
                radius: 92,
            }],
        );
        let mut r = BlastRange::with_layout(test_config(), layout).unwrap();
        r.set_physics_workers(workers);
        let ml = Arc::new(Tuning::stock());
        r.set_battle_ai_ml_overrides(Some(ml.clone()), Some(ml));
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        r
    };

    let mut r1 = build(1);
    let mut r4 = build(4);
    for _ in 0..90 {
        r1.step();
        r4.step();
    }
    assert_eq!(
        r1.state_hash(),
        r4.state_hash(),
        "1-worker vs 4-worker battle_ai_ml diverged"
    );

    let snap = r1.snapshot();
    let mut restored =
        BlastRange::restore(test_config(), &snap).expect("restore battle_ai_ml snapshot");
    restored.set_physics_workers(2);
    assert_eq!(r1.state_hash(), restored.state_hash());
    for _ in 0..60 {
        r1.step();
        restored.step();
    }
    assert_eq!(
        r1.state_hash(),
        restored.state_hash(),
        "snapshot restore diverged under battle_ai_ml"
    );
}

#[test]
fn thin_wall_and_low_cover_block_los_with_scaled_steps() {
    // 40-voxel wall positioned between fixed 10-step samples (440 & 510), only 16 voxels tall
    // (`FLOOR..FLOOR+16`) across a 700-unit sightline: fixed 10-step rays at +18/+14 height
    // would skip over both horizontally and vertically, whereas scaled steps at +12/+10 catch it!
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [160, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [860, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![RangeBlock {
            min: [455, FLOOR, 440],
            max: [495, FLOOR + 16, 584],
            material: 1,
        }],
        vec![],
    );
    let range = BlastRange::with_layout(test_config(), layout).unwrap();
    let los = terrain_los_features(&range.world, [160, 512], FLOOR, [860, 512], FLOOR);
    assert!(
        !los.los_clear && los.block_excess >= 4,
        "thin low wall must occlude direct LOS, got {los:?}"
    );
    assert!(los.arc_clear, "artillery arc should clear low cover");
}

#[test]
fn modes_rules_and_ml_preserve_rearguard_emplacement_hysteresis_and_focus_gate() {
    let layout = skirmish_layout(
        [4096, 144, 4096],
        vec![
            // Allied side: Commander (#0), unarmed Crawler (#1), Tank (#2), T2 Turret (#3)
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                at: [400, FLOOR, 400],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                at: [560, FLOOR, 400],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 400],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT2,
                at: [1200, FLOOR, 1200],
                allied: true,
                weapon: None,
            },
            // Enemy side: 3 Tanks (outnumbering allied mobile guns 3 vs 2) far from allied base.
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [3400, FLOOR, 3400],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [3560, FLOOR, 3400],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [3720, FLOOR, 3400],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let obs = range.enemy_ai_observation().unwrap();

    // 1. BattleAiMode::Rules must match ai::Rules::decide identically.
    let mut rules_mode = Tuning::stock();
    rules_mode.mode = BattleAiMode::Rules;
    let via_ml_rules = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &rules_mode,
    );
    let direct_rules = ai::Rules {
        tuning: range.enemy_ai_tuning(),
        radii: range.enemy_ai_radii(),
        controlled_allied: true,
    }
    .decide(&obs);
    assert_eq!(
        via_ml_rules, direct_rules,
        "BattleAiMode::Rules must delegate identically to ai::Rules"
    );

    // 2. Both Hybrid and Ml must preserve rear-guard slot (Tank #2 moves to guard_post,
    //    Commander #0 attacks, unarmed Crawler #1 gets no combat order).
    for mode in [BattleAiMode::Hybrid, BattleAiMode::Ml] {
        let mut ml = Tuning::stock();
        ml.mode = mode;
        let dec = decide_tactical_ml(
            &range,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &obs,
            true,
            &ml,
        );
        assert!(
            dec.iter().all(|d| d.actor != 1),
            "{mode:?}: unarmed builder must stay out of combat/guard slot"
        );
        assert!(
            matches!(
                dec.iter().find(|d| d.actor == 2).unwrap().order,
                AiOrder::Move(_)
            ),
            "{mode:?}: outnumbered tank #2 must hold rear guard_post"
        );
        assert!(
            matches!(
                dec.iter().find(|d| d.actor == 0).unwrap().order,
                AiOrder::Attack(_)
            ),
            "{mode:?}: commander must not take the guard slot"
        );
    }

    // 3. Emplacement switch_margin target-retention hysteresis & enemy_field == 0 focus in Ml mode.
    let mut emp_obs = obs.clone();
    // Place enemy #4 (ordered target) slightly farther than enemy #5, but well within switch_margin.
    emp_obs.units[4].position = [1520, 1200];
    emp_obs.units[5].position = [1500, 1200];
    emp_obs.units[3].ordered_target = Some(4);
    let mut ml_only = Tuning::stock();
    ml_only.mode = BattleAiMode::Ml;
    ml_only.target_weight_milli = 0; // isolate pure distance + switch_margin
    let mut rt = *range.enemy_ai_tuning();
    rt.focus_fire = false;
    rt.switch_margin = 120;
    let dec_emp = decide_tactical_ml(&range, &rt, range.enemy_ai_radii(), &emp_obs, true, &ml_only);
    assert_eq!(
        dec_emp.iter().find(|d| d.actor == 3).unwrap().order,
        AiOrder::Attack(4),
        "emplacement must retain current target #4 within switch_margin"
    );

    // 4. Focus-fire gate + `radii.support` locality check:
    //    - Distant ally (> radii.support) focusing #5 must NOT bias emplacement #3 even when focus_fire=true.
    //    - Nearby ally (<= radii.support) focusing #5 must bias #3 ONLY when rules_tuning.focus_fire=true.
    let mut ff_obs = emp_obs.clone();
    ff_obs.units[0].ordered_target = Some(5); // ally #0 at [400, 400] (> radii.support=600 from #3 at [1200, 1200])
    ff_obs.units[3].ordered_target = None;
    ff_obs.units[4].position = [1480, 1200]; // #4 is closer than #5
    ff_obs.units[5].position = [1520, 1200];
    ml_only.focus_bonus = 2000;
    rt.focus_fire = true;
    let dec_far_ally =
        decide_tactical_ml(&range, &rt, range.enemy_ai_radii(), &ff_obs, true, &ml_only);
    assert_eq!(
        dec_far_ally.iter().find(|d| d.actor == 3).unwrap().order,
        AiOrder::Attack(4),
        "focus_counts must ignore allies outside radii.support"
    );
    // Move ally #0 inside radii.support (L1 = 100 <= 600) and verify focus_fire toggle!
    ff_obs.units[0].position = [1100, 1200];
    rt.focus_fire = false;
    let dec_no_ff =
        decide_tactical_ml(&range, &rt, range.enemy_ai_radii(), &ff_obs, true, &ml_only);
    assert_eq!(
        dec_no_ff.iter().find(|d| d.actor == 3).unwrap().order,
        AiOrder::Attack(4),
        "focus_bonus must be inactive when rules_tuning.focus_fire is false"
    );
    rt.focus_fire = true;
    let dec_ff = decide_tactical_ml(&range, &rt, range.enemy_ai_radii(), &ff_obs, true, &ml_only);
    assert_eq!(
        dec_ff.iter().find(|d| d.actor == 3).unwrap().order,
        AiOrder::Attack(5),
        "focus_bonus must activate for allies within radii.support when rules_tuning.focus_fire is true"
    );

    // 5. enemy_field == 0 focuses enemy Commander/Base even in BattleAiMode::Ml.
    let mut ef0_obs = obs.clone();
    ef0_obs.units[4].kind = RangeUnitKind::Base;
    ef0_obs.units[4].armed = false;
    ef0_obs.units[4].mobile = false;
    ef0_obs.units[4].position = [3800, 3800];
    ef0_obs.units[5].armed = false;
    ef0_obs.units[5].mobile = false;
    ef0_obs.units[5].position = [600, 400]; // disabled closer hulk
    ef0_obs.units[6].alive = false;
    let dec_ef0 =
        decide_tactical_ml(&range, &rt, range.enemy_ai_radii(), &ef0_obs, true, &ml_only);
    assert_eq!(
        dec_ef0.iter().find(|d| d.actor == 0).unwrap().order,
        AiOrder::Attack(4),
        "Ml mode must focus enemy Base when enemy_field == 0"
    );
}

#[test]
fn pick_flank_and_pick_kite_waypoints_respect_los_cliffs_and_weapon_reach() {
    // Rock ridge blocking direct line on left/center while right flank is open; cliff behind actor.
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [340, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Artillery,
                at: [620, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![
            // Ridge blocking center and +z (left) flank from [340,512] -> [620,512],
            // leaving -z (right) flank open.
            RangeBlock {
                min: [450, FLOOR, 490],
                max: [490, FLOOR + 42, 740],
                material: 1,
            },
            // High cliff blocking retreat far to -x ([80..180])
            RangeBlock {
                min: [80, FLOOR, 440],
                max: [180, FLOOR + 56, 584],
                material: 1,
            },
        ],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();

    let size = [1024, 144, 1024];

    // 1. pick_flank_waypoint chooses the open -z side (z < 512) around the asymmetric ridge.
    let cur_los = terrain_los_features(&range.world, [340, 512], FLOOR, [620, 512], FLOOR);
    let mut flank_probes = 0usize;
    let flank = pick_flank_waypoint(
        &range.world,
        size,
        [340, 512],
        FLOOR,
        [620, 512],
        FLOOR,
        cur_los,
        180,
        &mut flank_probes,
        |position, _, _| if position[1] > 512 { 127 } else { -127 },
    )
    .expect("valid flank waypoint");
    assert!(
        flank[1] < 512,
        "flank must sidestep toward open -z side, got {flank:?}"
    );

    let ranked_flank = pick_flank_waypoint(
        &range.world,
        size,
        [340, 240],
        FLOOR,
        [620, 240],
        FLOOR,
        cur_los,
        120,
        &mut flank_probes,
        |position, _, los| {
            assert!(los.los_clear, "both routes must have an open firing solution");
            if position[1] < 240 { 127 } else { -127 }
        },
    );
    assert!(ranked_flank.is_some_and(|position| position[1] < 240));

    let planned = pick_open_approach_waypoint(
        &range.world, size, [340, 240], FLOOR, 12, [620, 240], FLOOR, 10, 120, false, 4,
        |position: [i32; 2], _, _| if position[1] < 240 { 8 } else { 0 }, &mut flank_probes,
    );
    assert!(planned.is_some_and(|position| position[0] > 340 && position[1] < 240));

    let mut approach_observation = range.enemy_ai_observation().unwrap();
    approach_observation.units[0].attack_ranges = [240; RangeUnitKind::COUNT];
    let mut approach = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
    approach.kite_step = 180;
    approach.target_l2.b[2] = -64;
    let order = |model: &Tuning| {
        decide_tactical_ml(
            &range,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &approach_observation,
            true,
            model,
        )
        .into_iter()
        .find(|decision| decision.actor == 0)
        .unwrap()
        .order
    };
    approach.version = LEARNED_FLANK_VERSION;
    assert_eq!(order(&approach), AiOrder::Attack(1));
    approach.version = APPROACH_FLANK_VERSION;
    assert_eq!(order(&approach), AiOrder::Move(flank));
    for version in [GATED_APPROACH_VERSION, FIRE_PRIORITY_APPROACH_VERSION, RULES_MOVEMENT_VERSION] {
        approach.version = version;
        approach.target_l2.b[2] = -24;
        assert_eq!(order(&approach), AiOrder::Attack(1));
        approach.target_l2.b[2] = 24;
        assert_eq!(order(&approach), AiOrder::Move(flank));
    }

    // 2. pick_kite_waypoint steps away from threat on flat ground, and rejects landing on cliff.
    let kite_ok = pick_kite_waypoint(&range.world, size, [340, 512], FLOOR, [620, 512], 120)
        .expect("flat kite waypoint");
    assert!(kite_ok[0] < 340, "kite must step away from threat: {kite_ok:?}");
    let kite_cliff = pick_kite_waypoint(&range.world, size, [340, 512], FLOOR, [620, 512], 210);
    assert!(
        kite_cliff.is_none(),
        "kite waypoint landing on 56-voxel cliff must be rejected, got {kite_cliff:?}"
    );

    // 3. Kiting must NEVER step backward out of actor's own weapon reach when enemy outranges actor!
    let dmg_cells = (unit_solid_voxels(&range.units[0]) / 4).max(200);
    let sample_cells: Vec<[u8; 3]> = (0..dmg_cells)
        .map(|i| [(i % 32) as u8, ((i / 32) % 32) as u8, ((i / 1024) % 16) as u8])
        .collect();
    range.units[0].removed.extend_from_slice(&sample_cells);

    let mut obs = range.enemy_ai_observation().unwrap();
    // Tank #0 has range 300 (at dist 280 -> only 20 headroom < 24); Artillery #1 has range 1200.
    obs.units[0].attack_ranges = [300; RangeUnitKind::COUNT];
    obs.units[1].attack_ranges = [1200; RangeUnitKind::COUNT];
    let mut ml = Tuning::stock();
    ml.kite_threshold = -127; // force kite eligibility
    ml.cover_threshold = 128; // disable cover
    ml.flank_threshold = 128; // disable flank
    ml.kite_step = 120;
    let dec = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &ml,
    );
    assert_eq!(
        dec.iter().find(|d| d.actor == 0).unwrap().order,
        AiOrder::Attack(1),
        "must not kite backward out of own weapon reach against outranging enemy"
    );
}

#[test]
fn advancing_units_can_split_a_crowded_firing_lane_before_reach() {
    let layout = skirmish_layout(
        [2048, 144, 1280],
        [[456, FLOOR, 512], [280, FLOOR, 512], [1260, FLOOR, 512]]
            .into_iter()
            .enumerate()
            .map(|(index, at)| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at,
                allied: index < 2,
                weapon: None,
            })
            .collect(),
        vec![],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let mut observation = range.enemy_ai_observation().unwrap();
    for actor in &mut observation.units {
        actor.attack_ranges = [600; RangeUnitKind::COUNT];
    }
    let mut rules = range.enemy_ai_tuning().clone();
    rules.focus_fire = true;
    let mut radii = range.enemy_ai_radii().clone();
    radii.support = 600;
    let mut model = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
    model.kite_step = 192;
    let decide = |model: &Tuning| decide_tactical_ml(&range, &rules, &radii, &observation, true, model);
    let legacy = decide(&model);
    assert_eq!(legacy.len(), 2);
    assert!(legacy.iter().all(|decision| decision.order == AiOrder::Attack(2)));
    for version in [
        APPROACH_FLANK_VERSION,
        GATED_APPROACH_VERSION,
        FIRE_PRIORITY_APPROACH_VERSION,
        PRE_CONTACT_APPROACH_VERSION,
        SNAPSHOT_FOCUS_APPROACH_VERSION,
    ] {
        model.version = version;
        let decisions = decide(&model);
        assert_eq!(decisions[0].order, AiOrder::Attack(2));
        assert_eq!(decisions[1].order, AiOrder::Move([472, 608]));
    }
    for (version, expected_focus) in [
        (GATED_APPROACH_VERSION, 31),
        (SNAPSHOT_FOCUS_APPROACH_VERSION, 0),
    ] {
        model.version = version;
        let mut trace = SideTrace::default();
        decide_tactical_ml_traced(
            &range, &range.battle, &rules, &radii, &observation, true, &model, Some(&mut trace),
        );
        let candidate = trace
            .actors
            .iter()
            .find(|actor| actor.actor == 1)
            .unwrap()
            .candidates
            .iter()
            .find(|candidate| candidate.target == 2)
            .unwrap();
        assert_eq!(candidate.model.unwrap().inputs[6], expected_focus);
    }
    let mut reversed = observation.clone();
    reversed.units[0].position = observation.units[1].position;
    reversed.units[1].position = observation.units[0].position;
    model.version = CONTACT_ORDER_APPROACH_VERSION;
    let reordered = decide_tactical_ml(&range, &rules, &radii, &reversed, true, &model);
    assert_eq!(reordered[0].actor, 0);
    assert_eq!(reordered[0].order, AiOrder::Move([472, 608]));
    assert_eq!(reordered[1].actor, 1);
    assert_eq!(reordered[1].order, AiOrder::Attack(2));
    model.version = RULES_MOVEMENT_VERSION;
    assert_eq!(decide(&model), decide(&Tuning::disabled_zero()));
}

#[test]
fn discretionary_kiting_waits_for_a_clear_shot_then_can_use_the_reload() {
    let layout = skirmish_layout(
        [1152, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [352, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [632, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    range.set_physics_workers(1);
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let mut model = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
    model.kite_threshold = 0;
    model.cover_threshold = 127;
    model.flank_threshold = 127;
    let decide = |range: &BlastRange, version| {
        let mut policy = model.clone();
        policy.version = version;
        let mut observation = range.enemy_ai_observation().unwrap();
        observation.units[0].attack_ranges = [920; RangeUnitKind::COUNT];
        observation.units[1].attack_ranges = [400; RangeUnitKind::COUNT];
        decide_tactical_ml(
            range, range.enemy_ai_tuning(), range.enemy_ai_radii(), &observation, true, &policy,
        )[0].order
    };
    assert!(matches!(decide(&range, GATED_APPROACH_VERSION), AiOrder::Move(_)));
    assert_eq!(decide(&range, FIRE_THEN_MOVE_VERSION), AiOrder::Attack(1));
    for _ in 0..120 {
        range.step();
        let decision_tick = range.enemy_ai_observation().unwrap().decision_tick;
        if range.battle_reload_until(0).unwrap() > decision_tick {
            assert!(matches!(decide(&range, FIRE_THEN_MOVE_VERSION), AiOrder::Move(_)));
            return;
        }
    }
    panic!("tank did not enter reload after a clear shot");
}

#[test]
fn live_tactical_tick_reads_the_artillery_reload_state() {
    let layout = skirmish_layout(
        [1152, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Artillery,
                at: [352, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [632, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![],
    );
    let first_order = |version| {
        let mut range = BlastRange::with_layout(test_config(), layout.clone()).unwrap();
        range.set_physics_workers(1);
        assert!(range.set_ai_vs_ai(true));
        range.start_battle().unwrap();
        let mut policy = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
        policy.version = version;
        policy.kite_threshold = 0;
        policy.cover_threshold = 127;
        policy.flank_threshold = 127;
        range.set_battle_ai_ml_overrides(Some(Arc::new(policy)), None);
        range.enable_battle_ai_trace();
        range.step();
        range.battle_ai_trace().unwrap().allied.actors[0].accepted_order()
    };
    assert!(matches!(first_order(GATED_APPROACH_VERSION), Some(AiOrder::Move(_))));
    assert_eq!(first_order(FIRE_THEN_MOVE_VERSION), Some(AiOrder::Attack(1)));
}

#[test]
fn artillery_can_leave_a_standing_shield_to_fire_at_the_same_target() {
    let layout = skirmish_layout(
        [1200, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Artillery,
                at: [400, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [900, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![RangeShieldDef { at: [400, FLOOR, 512], radius: 90 }],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let mut observation = range.enemy_ai_observation().unwrap();
    observation.units[0].attack_ranges = [900; RangeUnitKind::COUNT];
    let mut model = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
    let decide = |model: &Tuning, observation: &Observation| {
        decide_tactical_ml(
            &range, range.enemy_ai_tuning(), range.enemy_ai_radii(), observation, true, model,
        )[0].order
    };
    model.version = GATED_APPROACH_VERSION;
    assert_eq!(decide(&model, &observation), AiOrder::Attack(1));
    model.version = ARTILLERY_SHIELD_EXIT_VERSION;
    assert_eq!(decide(&model, &observation), AiOrder::Move([520, 512]));
    observation.units[0].position = [477, 512];
    assert_eq!(decide(&model, &observation), AiOrder::Move([525, 512]));
    observation.units[0].position = [400, 512];
    model.version = ARTILLERY_STANDOFF_EXIT_VERSION;
    assert_eq!(decide(&model, &observation), AiOrder::Move([280, 512]));
}

#[test]
fn allied_cover_retreat_works_for_undamaged_outnumbered_unit_and_rejects_unsafe_shields() {
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            // Allied tank #0 (undamaged, forward) + Allied tank #1 (undamaged, further back)
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [420, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [240, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            // 4 Enemy tanks within 900 -> local_allies=2, local_enemies=4 -> outnumbered!
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 400],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 480],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 544],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [720, FLOOR, 624],
                allied: false,
                weapon: None,
            },
        ],
        // High cliff under shield #1 so shield #1 is unwalkable
        vec![RangeBlock {
            min: [100, FLOOR, 260],
            max: [180, FLOOR + 56, 340],
            material: 1,
        }],
        vec![
            // Unsafe shield #0: closer to enemy threats than actor #0!
            RangeShieldDef {
                at: [580, FLOOR, 512],
                radius: 80,
            },
            // Unwalkable shield #1: perched on a 56-voxel cliff!
            RangeShieldDef {
                at: [140, FLOOR, 300],
                radius: 80,
            },
        ],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let obs = range.enemy_ai_observation().unwrap();

    let mut ml = Tuning::stock().with_mode(BattleAiMode::Ml);
    ml.version = 1;
    ml.cover_threshold = -127; // trigger cover retreat check
    let dec = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &ml,
    );
    // Actor #0 must reject both the forward (toward-enemy) shield AND the cliff shield,
    // and instead pull back behind equally healthy rear ally #1 at [240, 512], offset clear of its hull!
    match dec.iter().find(|d| d.actor == 0).unwrap().order {
        AiOrder::Move(wp) => {
            assert_ne!(
                wp,
                [240, 512],
                "allied cover waypoint must offset behind cover_ally instead of onto its hull"
            );
            assert!(
                dist_euclid(wp, [240, 512]) >= 48,
                "allied cover waypoint {wp:?} must keep hull clearance from cover_ally [240, 512]"
            );
            assert!(
                dist_euclid(wp, [720, 480]) > dist_euclid([240, 512], [720, 480]),
                "allied cover waypoint {wp:?} must sit farther from the threat than cover_ally"
            );
        }
        other => panic!(
            "undamaged outnumbered actor must reject unsafe shields and retreat behind rear ally, got {other:?}"
        ),
    }
}

#[test]
fn equal_range_kiting_preserves_weapon_reach_and_uncontested_siege_stays_on_base() {
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [340, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [620, FLOOR, 512],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![RangeShieldDef {
            at: [180, FLOOR, 512],
            radius: 92,
        }],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();

    // Damage allied Tank #0 so kiting and shield-cover are both eager to trigger.
    let dmg_cells = (unit_solid_voxels(&range.units[0]) / 4).max(200);
    let sample_cells: Vec<[u8; 3]> = (0..dmg_cells)
        .map(|i| [(i % 32) as u8, ((i / 32) % 32) as u8, ((i / 1024) % 16) as u8])
        .collect();
    range.units[0].removed.extend_from_slice(&sample_cells);

    // 1. Equal-range kiting (`!enemy_outranges`, both range=390, dist=280 -> headroom=110 < kite_step=180):
    //    effective_step must clamp to headroom (<= 110) so the waypoint NEVER exits own weapon reach!
    let mut obs = range.enemy_ai_observation().unwrap();
    obs.units[0].attack_ranges = [390; RangeUnitKind::COUNT];
    obs.units[1].attack_ranges = [390; RangeUnitKind::COUNT];
    let mut ml = Tuning::stock().with_mode(BattleAiMode::Ml);
    ml.version = 1;
    ml.kite_threshold = -127;
    ml.cover_threshold = 128; // disable cover to isolate kiting
    ml.flank_threshold = 128;
    ml.kite_step = 180;
    let dec_eq = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &ml,
    );
    match dec_eq.iter().find(|d| d.actor == 0).unwrap().order {
        AiOrder::Move(wp) => {
            assert!(
                dist_euclid(wp, [620, 512]) <= 390,
                "equal-range kite waypoint {wp:?} must remain inside own weapon reach (<= 390), got dist={}",
                dist_euclid(wp, [620, 512])
            );
            assert!(
                wp[0] < 340,
                "equal-range kite waypoint {wp:?} should still step back within headroom"
            );
        }
        other => panic!("expected bounded in-reach kite Move, got {other:?}"),
    }

    // When equal-range headroom < 24 (dist=280, range=300), kiting must NOT step out of reach at all!
    obs.units[0].attack_ranges = [300; RangeUnitKind::COUNT];
    obs.units[1].attack_ranges = [300; RangeUnitKind::COUNT];
    let dec_tight = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &ml,
    );
    assert_eq!(
        dec_tight.iter().find(|d| d.actor == 0).unwrap().order,
        AiOrder::Attack(1),
        "equal-range unit near max weapon range must not kite out of reach"
    );

    // 2. Uncontested base siege (`enemy_field == 0`, enemy is unarmed Base):
    //    even when actor #0 is wounded next to a standing shield dome and cover/kite thresholds
    //    are maximally permissive, it must keep attacking the Base (never abandoning the siege!).
    let mut siege_obs = obs.clone();
    siege_obs.units[1].kind = RangeUnitKind::Base;
    siege_obs.units[1].armed = false;
    siege_obs.units[1].mobile = false;
    ml.cover_threshold = -127;
    ml.kite_threshold = -127;
    let dec_siege = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &siege_obs,
        true,
        &ml,
    );
    assert_eq!(
        dec_siege.iter().find(|d| d.actor == 0).unwrap().order,
        AiOrder::Attack(1),
        "uncontested base siege must stay on AiOrder::Attack(base) instead of retreating"
    );
}

#[test]
fn close_wall_doorway_and_distant_thin_wall_are_resolved_accurately_by_los() {
    // 1) Review #6 exact reproducer: 64^3 world, X=8 -> X=24 (`dist_l1 = 16 <= 32`),
    //    solid 1-voxel wall at X=16 across full height -> BOTH `los_clear` and `arc_clear` MUST be false!
    struct FlatFloor;
    impl voxel::Generator for FlatFloor {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            if y < 4 {
                6
            } else {
                0
            }
        }
    }
    let mut w = voxel::World::new(64, 64, 64, 8192, Box::new(FlatFloor));
    for y in 4..64u32 {
        for z in 20..=28u32 {
            w.queue_transfer(voxel::Edit::put(16, y, z, 6));
        }
    }
    w.flush_transfers();
    let full_wall = terrain_los_features(&w, [8, 24], 4, [24, 24], 4);
    assert!(
        !full_wall.los_clear && !full_wall.arc_clear && full_wall.block_excess == 32,
        "close 1-voxel full-height wall (dist_l1=16<=32) must block both direct LOS and arc: {full_wall:?}"
    );

    // 2) Carve a doorway opening (`y = 13..=19`) at `X=16, Z=24`: direct ray (`y0=16, y1=14`) clears!
    for y in 13..=19u32 {
        w.queue_transfer(voxel::Edit::put(16, y, 24, 0));
    }
    w.flush_transfers();
    let doorway = terrain_los_features(&w, [8, 24], 4, [24, 24], 4);
    assert!(
        doorway.los_clear && doorway.block_excess == 0,
        "doorway opening through 1-voxel wall must pass direct LOS: {doorway:?}"
    );

    // 3) Distant 1-voxel thin wall (`dist_l1 = 500`, previously skipped between coarse samples!)
    //    and target choice between thin-wall-occluded enemy #1 vs exposed enemy #2:
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [200, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [520, FLOOR, 512],
                allied: false,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [540, FLOOR, 640],
                allied: false,
                weapon: None,
            },
        ],
        vec![RangeBlock {
            min: [365, FLOOR, 480],
            max: [366, FLOOR + 36, 544], // 1-voxel-thin wall!
            material: 6,
        }],
        vec![],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let thin_blocked = terrain_los_features(&range.world, [200, 512], FLOOR, [520, 512], FLOOR);
    let exposed = terrain_los_features(&range.world, [200, 512], FLOOR, [540, 640], FLOOR);
    assert!(
        !thin_blocked.los_clear && thin_blocked.block_excess >= 20,
        "distant 1-voxel thin wall must never be skipped by ray walk: {thin_blocked:?}"
    );
    assert!(exposed.los_clear);
    let obs = range.enemy_ai_observation().unwrap();
    let decisions = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &Tuning::stock(),
    );
    assert_eq!(
        decisions.iter().find(|d| d.actor == 0).unwrap().order,
        AiOrder::Attack(2),
        "tactical AI must prefer exposed target 2 over closer 1-voxel-wall-occluded target 1"
    );
}

#[test]
fn stationary_range_gate_spatial_grid_and_branch_bound_preserve_exact_decisions_at_8_32_64() {
    // 1) Stationary emplacement (`can_reposition == false`) with 12 out-of-reach targets:
    //    must perform ZERO voxel LOS probes!
    let mut turret_units = vec![RangeUnitDef {
        kind: RangeUnitKind::ArtilleryTurretT2,
        at: [256, FLOOR, 512],
        allied: true,
        weapon: None,
    }];
    for k in 0..12i32 {
        turret_units.push(RangeUnitDef {
            kind: RangeUnitKind::Tank,
            at: [3700, FLOOR, 256 + k * 128],
            allied: false,
            weapon: None,
        });
    }
    let turret_layout = skirmish_layout([4096, 144, 2304], turret_units, vec![], vec![]);
    let mut turret_range = BlastRange::with_layout(test_config(), turret_layout).unwrap();
    assert!(turret_range.set_ai_vs_ai(true));
    turret_range.start_battle().unwrap();
    let turret_obs = turret_range.enemy_ai_observation().unwrap();
    assert!(!turret_obs.units[0].can_reposition);
    let (turret_dec, turret_tel) = decide_tactical_ml_profiled(
        &turret_range,
        turret_range.enemy_ai_tuning(),
        turret_range.enemy_ai_radii(),
        &turret_obs,
        true,
        &Tuning::stock(),
    );
    assert_eq!(turret_dec[0].order, AiOrder::Auto);
    assert_eq!(
        turret_tel.los_probes, 0,
        "stationary emplacement must filter weapon reach BEFORE running voxel LOS"
    );

    // 2) Review #5 formations: 8v8, 32v32, 64v64 tanks on 2816x144x2304, step 128,
    //    enemy formation shifted by +1280 along X.
    //    Compare optimized `decide_tactical_ml_profiled` against an unpruned (`target_weight_milli`
    //    unchanged, verified by forcing zero pruning via an oracle check) and assert aggressive
    //    LOS/MLP pruning on 32v32 and 64v64!
    let mut stock = Tuning::stock().with_mode(BattleAiMode::Ml);
    stock.version = 1;
    for per_side in [8usize, 32, 64] {
        let rows = 8usize;
        let cols = per_side / rows;
        let mut units = Vec::with_capacity(per_side * 2);
        for side in [true, false] {
            let base_x = if side { 256 } else { 256 + 1280 };
            for c in 0..cols {
                for r in 0..rows {
                    units.push(RangeUnitDef {
                        kind: RangeUnitKind::Tank,
                        at: [base_x + (c as i32) * 128, FLOOR, 256 + (r as i32) * 128],
                        allied: side,
                        weapon: None,
                    });
                }
            }
        }
        let layout = skirmish_layout([2816, 144, 2304], units, vec![], vec![]);
        let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
        assert!(range.set_ai_vs_ai(true));
        range.start_battle().unwrap();
        let obs = range.enemy_ai_observation().unwrap();
        let (decisions, tel) = decide_tactical_ml_profiled(
            &range,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &obs,
            true,
            &stock,
        );
        assert_eq!(decisions.len(), per_side);
        assert_eq!(tel.pairs_considered, per_side * per_side);
        if per_side == 64 {
            assert!(
                tel.los_probes < (per_side * per_side) / 2,
                "branch-and-bound must prune distant out-of-reach LOS probes on 64v64: got {} / {}",
                tel.los_probes,
                per_side * per_side
            );
            assert_eq!(tel.los_probes, tel.mlp_evals);
        }
        // Verify exact decision parity against an unpruned reference on the same observation:
        // temporarily widen `max_ml_swing` check by comparing each actor's chosen target against
        // evaluating all `per_side` targets with the exact same `focus_counts`.
        let mut focus = vec![0usize; range.units.len()];
        let mut committed: Vec<Option<usize>> = vec![None; per_side];
        for (a_idx, d) in decisions.iter().enumerate() {
            let actor = &obs.units[a_idx];
            focus.fill(0);
            for j in 0..per_side {
                if j == a_idx {
                    continue;
                }
                let other = &obs.units[j];
                let l1 = (i64::from(other.position[0] - actor.position[0])).abs()
                    + (i64::from(other.position[1] - actor.position[1])).abs();
                if l1 <= i64::from(range.enemy_ai_radii().support) {
                    if let Some(tid) = committed[j] {
                        focus[tid] += 1;
                    }
                }
            }
            let local_a = (0..per_side)
                .filter(|&j| dist_euclid(actor.position, obs.units[j].position) <= 900)
                .count();
            let local_e = (per_side..per_side * 2)
                .filter(|&j| dist_euclid(actor.position, obs.units[j].position) <= 900)
                .count();
            let mut any_clear_in_reach = false;
            for t_id in per_side..per_side * 2 {
                let target = &obs.units[t_id];
                if target.armed && actor.in_weapon_reach(target) {
                    let los = terrain_los_features(
                        &range.world,
                        actor.position,
                        FLOOR,
                        target.position,
                        FLOOR,
                    );
                    if los.los_clear {
                        any_clear_in_reach = true;
                        break;
                    }
                }
            }
            let mut ref_best: Option<(i64, usize)> = None;
            for t_id in per_side..per_side * 2 {
                let target = &obs.units[t_id];
                let los = terrain_los_features(
                    &range.world,
                    actor.position,
                    FLOOR,
                    target.position,
                    FLOOR,
                );
                let feat = build_target_features(
                    &range,
                    actor,
                    target,
                    los,
                    focus[t_id],
                    local_a,
                    local_e,
                    None,
                    range.enemy_ai_radii().defend,
                );
                let out = stock.eval_target(&feat);
                let c = pair_cost(
                    range.enemy_ai_tuning(),
                    &stock,
                    actor,
                    target,
                    unit_meta_of(&range, t_id, &range.units[t_id], target.position),
                    los,
                    focus[t_id],
                    out[0],
                    false,
                    any_clear_in_reach,
                );
                if ref_best.is_none_or(|b| (c, t_id) < b) {
                    ref_best = Some((c, t_id));
                }
            }
            let expected = AiOrder::Attack(ref_best.unwrap().1);
            assert_eq!(
                d.order, expected,
                "pruned decision diverged from exhaustive oracle at per_side={per_side}, actor={a_idx}"
            );
            if let AiOrder::Attack(tid) = d.order {
                committed[a_idx] = Some(tid);
            }
        }
    }
}

#[test]
fn battle_ai_and_locomotion_modes_and_custom_packs_survive_snapshot_restore_and_unit_spawn() {
    use modding::walking_ml::LocomotionMode;

    // 1) Review #1 exact scenario: ridge-cover 3v3 autonomous skirmish where `Rules`
    //    diverged from restored `Hybrid` on the very first step after `BlastRange::restore`.
    let make_ridge_3v3 = || {
        let layout = skirmish_layout(
            [1024, 144, 1024],
            vec![
                RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [240, FLOOR, 440],
                    allied: true,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [240, FLOOR, 512],
                    allied: true,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [240, FLOOR, 584],
                    allied: true,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [700, FLOOR, 512],
                    allied: false,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [740, FLOOR, 740],
                    allied: false,
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [740, FLOOR, 280],
                    allied: false,
                    weapon: None,
                },
            ],
            vec![RangeBlock {
                min: [450, FLOOR, 430],
                max: [490, FLOOR + 44, 594],
                material: 6,
            }],
            vec![],
        );
        let mut r = BlastRange::with_layout(test_config(), layout).unwrap();
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        r
    };

    // The stock Hybrid default emits zero policy wrapper bytes (`version != 88`).
    let stock_sim = make_ridge_3v3();
    let stock_bytes = stock_sim.snapshot();
    assert_ne!(
        u32::from_le_bytes(stock_bytes[8..12].try_into().unwrap()),
        88,
        "stock Hybrid default must emit zero extra policy envelope bytes"
    );

    // Test non-stock modes (`Rules`, `Ml`) AND custom per-side `TargetHead` + custom `walking_ml`!
    let mut custom_ai = Tuning::stock().with_mode(BattleAiMode::Ml);
    custom_ai.los_block_penalty = 1800;
    custom_ai.focus_bonus = 950;
    custom_ai.target_l2.b[0] = 42;
    custom_ai.validate().unwrap();

    let mut custom_walk = crate::blast::motion::stock_walking_ml()
        .clone()
        .with_mode(LocomotionMode::Ml);
    custom_walk.nav_weight_milli = 120;
    custom_walk.nav_b2[0] = 19;
    custom_walk.validate().unwrap();

    for case in 0..3 {
        let mut live = make_ridge_3v3();
        match case {
            0 => {
                live.set_battle_ai_mode(BattleAiMode::Rules);
                live.set_walking_ml_override(Some(Arc::new(
                    crate::blast::motion::stock_walking_ml().with_mode(LocomotionMode::Classical),
                )));
            }
            1 => {
                live.set_battle_ai_mode(BattleAiMode::Ml);
                live.set_walking_ml_override(Some(Arc::new(
                    crate::blast::motion::stock_walking_ml().with_mode(LocomotionMode::Ml),
                )));
            }
            _ => {
                live.set_battle_ai_ml_overrides(
                    Some(Arc::new(Tuning::stock().with_mode(BattleAiMode::Rules))),
                    Some(Arc::new(custom_ai.clone())),
                );
                live.set_walking_ml_override(Some(Arc::new(custom_walk.clone())));
            }
        }
        assert_ne!(
            live.state_hash(),
            stock_sim.state_hash(),
            "non-stock policy case {case} must reflect in state_hash() before stepping"
        );
        let bytes = live.snapshot();
        let mut restored = BlastRange::restore(test_config(), &bytes).unwrap();
        assert_eq!(restored.snapshot(), bytes, "canonical snapshot roundtrip failed in case {case}");
        assert_eq!(live.state_hash(), restored.state_hash());

        for step_idx in 0..20 {
            live.step();
            restored.step();
            assert_eq!(
                live.state_hash(),
                restored.state_hash(),
                "case {case} diverged after restore at step {step_idx} without manual flag re-application"
            );
        }
    }

    // 2) Verify newly spawned factory units after restore inherit the restored `walking_ml_override`!
    let mut kil_layout = skirmish_layout(
        [1536, 384, 1536],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                at: [512, FLOOR, 768],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [1120, FLOOR, 768],
                allied: false,
                weapon: None,
            },
        ],
        vec![],
        vec![],
    );
    kil_layout.economy = Some(modding::range_economy::RangeEconomy::stock());
    let mut econ = BlastRange::with_layout(test_config(), kil_layout).unwrap();
    assert!(econ.set_ai_vs_ai(true));
    econ.start_battle().unwrap();
    econ.set_battle_ai_mode(BattleAiMode::Rules);
    econ.set_walking_ml_override(Some(Arc::new(custom_walk.clone())));
    if let Some(factory_id) = econ
        .units
        .iter()
        .enumerate()
        .find(|&(id, u)| econ.allied(id) && u.kind == RangeUnitKind::KilFactoryT1)
        .map(|(id, _)| id)
    {
        let _ = econ.enqueue_product(factory_id, RangeUnitKind::Strider, true);
    }
    let snap = econ.snapshot();
    let mut econ_restored = BlastRange::restore(test_config(), &snap).unwrap();
    assert_eq!(econ_restored.snapshot(), snap);
    // Spawn a new factory Strider on BOTH `econ` and `econ_restored` after restore and verify
    // the spawned unit inherits `custom_walk` (`Review #1: включая появление нового юнита`)!
    let strider_cost = econ.production_cost(RangeUnitKind::Strider).unwrap();
    for sim in [&mut econ, &mut econ_restored] {
        let blank = sim
            .matter
            .economy
            .ledger
            .create(crate::matter::Kind::Body, 0, strider_cost);
        let ground = sim.matter.economy.ground;
        sim.matter.economy.ledger.reveal(ground, strider_cost);
        assert_eq!(
            sim.matter.economy.ledger.transfer(ground, blank, strider_cost),
            strider_cost
        );
        let new_id = sim.spawn(RangeUnitKind::Strider, true, [256, FLOOR, 256], blank);
        assert_eq!(sim.units[new_id].kind, RangeUnitKind::Strider);
        assert_eq!(*sim.units[new_id].motion.active_walking_ml(), custom_walk);
    }
    assert_eq!(econ.state_hash(), econ_restored.state_hash());
    for t in 0..10 {
        econ.step();
        econ_restored.step();
        assert_eq!(econ.state_hash(), econ_restored.state_hash(), "econ tick {t}");
    }
}

#[test]
fn salvo_hybrid_v18_shield_interception_mech_los_and_shared_meta_parity() {
    let layout = skirmish_layout(
        [1024, 144, 1024],
        vec![
            // Allied Tank (#0) & Strider (#1)
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [240, FLOOR, 360],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Strider,
                at: [240, FLOOR, 640],
                allied: true,
                weapon: None,
            },
            // Enemy Tank (#2) directly across from Tank #0 BUT behind a standing shield dome in mid-lane!
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [760, FLOOR, 360],
                allied: false,
                weapon: None,
            },
            // Enemy Strider (#3) across from Strider #1 behind a low 24-voxel wall (blocks Tank, clears Strider!).
            RangeUnitDef {
                kind: RangeUnitKind::Strider,
                at: [760, FLOOR, 640],
                allied: false,
                weapon: None,
            },
        ],
        vec![RangeBlock {
            min: [490, FLOOR, 590],
            max: [514, FLOOR + 24, 690],
            material: 6,
        }],
        vec![RangeShieldDef {
            at: [500, FLOOR, 360],
            radius: 96,
        }],
    );
    let mut range = BlastRange::with_layout(test_config(), layout).unwrap();
    assert!(range.set_ai_vs_ai(true));
    range.start_battle().unwrap();
    let obs = range.enemy_ai_observation().unwrap();

    // 1) Standing shield dome between [240,360] and [760,360] intercepts even when both endpoints lie outside!
    assert!(!within_any_standing_shield(&range, [240, 360], 0));
    assert!(!within_any_standing_shield(&range, [760, 360], 0));
    assert!(shot_crosses_standing_shield(&range, [240, 360], [760, 360], false, None));
    assert!(!shot_crosses_standing_shield(&range, [240, 640], [760, 640], false, None));

    // 2) Shared `UnitTacticalMeta` matches non-shared evaluation bit-for-bit, and Tank #0 avoids
    //    firing straight into the mid-lane standing shield dome when an unshielded target is in reach!
    let stock = Tuning::stock();
    assert_eq!(stock.version, SALVO_HYBRID_VERSION);
    let shared = precompute_unit_tactical_meta(&range, &obs);
    for side in [true, false] {
        let a = decide_tactical_ml_traced(
            &range,
            &range.battle,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &obs,
            side,
            &stock,
            None,
        );
        let b = decide_tactical_ml_traced_with_meta(
            &range,
            &range.battle,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &obs,
            side,
            &stock,
            Some(&shared),
            None,
        );
        assert_eq!(a, b, "shared UnitTacticalMeta must be bit-identical on side={side}");
    }

    let allied_dec = decide_tactical_ml(
        &range,
        range.enemy_ai_tuning(),
        range.enemy_ai_radii(),
        &obs,
        true,
        &stock,
    );
    let tank0 = allied_dec.iter().find(|d| d.actor == 0).unwrap().order;
    assert_eq!(
        tank0,
        AiOrder::Attack(3),
        "Tank #0 should bypass mid-lane standing shield dome to shoot exposed Enemy #3"
    );

    // 3) Batch CPU evaluation matches per-item `eval_target` bit-for-bit.
    let batch_in = [
        [32i8, 127, 0, 127, 0, 127, 63, 48, 32, 16, 64, 0, 127, 127, 0, 127, 120, 127, 0, 24, -127, 0, -127, 0],
        [90i8, -127, 127, -127, 96, 127, 0, 32, 64, -64, 0, 32, 127, 127, 127, -127, 48, 95, 127, 60, -127, 110, 127, 64],
    ];
    let mut batch_out = [[0i8; 4]; 2];
    stock.eval_target_batch(&batch_in, &mut batch_out);
    assert_eq!(batch_out[0], stock.eval_target(&batch_in[0]));
    assert_eq!(batch_out[1], stock.eval_target(&batch_in[1]));
}

#[test]
fn tactical_ml_classifiers_and_field_roster_cover_all_35_fleet_kinds() {
    assert_eq!(RangeUnitKind::COUNT, 42);
    assert_eq!(RangeUnitKind::ALL.len(), 42);

    for kind in RangeUnitKind::ALL {
        let hv = is_high_value_kind(kind);
        let lr = is_long_range_kind(kind);
        let field = is_mobile_field_combatant(kind);
        assert!(matches!(hv, -64 | 0 | 127), "{kind:?} hv={hv}");
        assert!(matches!(lr, -64 | 0 | 127), "{kind:?} lr={lr}");

        let expected_field = !kind.emplacement()
            && !kind.rail_car()
            && !matches!(
                kind,
                RangeUnitKind::Commander
                    | RangeUnitKind::Crawler
                    | RangeUnitKind::SkobaDrone
                    | RangeUnitKind::PryahaT4
                    | RangeUnitKind::KupelT4
            );
        assert_eq!(field, expected_field, "{kind:?} field_roster mismatch");
    }

    assert_eq!(is_long_range_kind(RangeUnitKind::BehemothT3), 127);
    assert_eq!(is_long_range_kind(RangeUnitKind::Walker04), 127);
    assert_eq!(is_long_range_kind(RangeUnitKind::Spider), 127);
    assert_eq!(is_long_range_kind(RangeUnitKind::ArtilleryTurretT3), 127);
    assert_eq!(is_long_range_kind(RangeUnitKind::NimbusT4), 0);
    assert_eq!(is_long_range_kind(RangeUnitKind::EclipseT1), 0);
    assert_eq!(is_long_range_kind(RangeUnitKind::AegisVortexT1), 0);
    assert_eq!(is_long_range_kind(RangeUnitKind::Meridian), 0);
    assert_eq!(is_long_range_kind(RangeUnitKind::Iris), 0);
    assert_eq!(is_long_range_kind(RangeUnitKind::Fumarole), 0);

    for high in [
        RangeUnitKind::Commander,
        RangeUnitKind::Base,
        RangeUnitKind::BehemothT3,
        RangeUnitKind::NimbusT4,
        RangeUnitKind::Spider,
        RangeUnitKind::Walker04,
        RangeUnitKind::RazlomT3,
        RangeUnitKind::PryahaT4,
        RangeUnitKind::KupelT4,
        RangeUnitKind::ArtilleryTurretT3,
        RangeUnitKind::NuclearSilo,
    ] {
        assert_eq!(is_high_value_kind(high), 127, "{high:?}");
    }
    for low in [
        RangeUnitKind::Crawler,
        RangeUnitKind::SkobaDrone,
        RangeUnitKind::GrebenStorage,
        RangeUnitKind::KilFactoryT1,
        RangeUnitKind::KilFactoryT2,
        RangeUnitKind::KilFactoryT3,
        RangeUnitKind::KilFactoryT4,
        RangeUnitKind::PowerPlantT1,
        RangeUnitKind::PowerPlantT2,
        RangeUnitKind::PowerPlantT3,
    ] {
        assert_eq!(is_high_value_kind(low), -64, "{low:?}");
    }
}
