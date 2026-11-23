use super::*;
use modding::battle_ai_ml::BattleAiMode;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeBlock, RangeLayout, RangeShieldDef, RangeUnitDef, RangeUnitKind};
use std::sync::Arc;

const FLOOR: i32 = 16;

fn test_config() -> ExplosionConfig {
    let mut c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
        .expect("explosion.ron");
    c.energy = 1800;
    c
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
    let flank = pick_flank_waypoint(
        &range.world,
        size,
        [340, 512],
        FLOOR,
        [620, 512],
        FLOOR,
        180,
    )
    .expect("valid flank waypoint");
    assert!(
        flank[1] < 512,
        "flank must sidestep toward open -z side, got {flank:?}"
    );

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

    let mut ml = Tuning::stock();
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
    let mut ml = Tuning::stock();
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
