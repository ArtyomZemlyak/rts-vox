//! Accelerated headless self-play rollout worker & benchmark for Tactical `INT8` Battle AI
//! (`TargetHead: 24 -> 20 -> 4`, `SCReLU`, `WGSL dot4I8Packed`-compatible).
//!
//! Modes:
//! - `--serve` : Stdin/stdout league self-play batch server for `scripts/train_battle_ai_ml.py`
//!   (supports playing against `Rules` AND a Hall-of-Fame pool of past ML checkpoints!).
//! - `--serve-weights` : Read and write weight packs without constructing arenas.
//! - `--serve-battle-opening <pack.ron>...` : Two-sided opening choices on native skirmish arenas.
//! - `--serve-battle-tactics <ticks> <pack.ron>...` : Two-sided choices at repeated decision windows.
//! - `--benchmark <ml_ron> <report_csv>` : Symmetric `ML vs Rules` evaluation (both Allied and
//!   Enemy sides) across all 4 training arenas + 2 strict unseen holdout arenas.
//! - `--benchmark-extra <ml_ron> <report_csv> <seed> <variants>` : Fresh paired procedural maps.
//! - `--benchmark-mixed <ml_ron> <report_csv> <seed> <variants>` : Known and procedural maps.
//! - `--serve-diverse <seed> <variants>` : League with extra procedural training maps.
//! - `--serve-family <seed> <variants> <family> <deployment>` : Train on one procedural family.
//! - `--benchmark-approach` and `--serve-approach` : Larger maps with room to approach.
//! - `--benchmark-joint` and `--serve-both` : Evaluate or train across both deployment distances.
//! - `--benchmark-laboratory <ml_ron> <report_csv>` : Every authored AI comparison in the laboratory.
//! - `--benchmark-siege-extra <ml_ron> <report_csv> <seed> <variants>` : Fresh siege deployments.
//! - `--benchmark-arc-extra <ml_ron> <report_csv> <seed> <variants>` : Fresh terrain and deployments around the authored wall.
//! - `--benchmark-family <ml_ron> <report_csv> <seed> <variants> <family> <deployment>` : One family.
//! - Append `--opening-gate` to a benchmark to choose a controller once from opening weapon reach.
//!   `RTS_ML_REPLAY_DIR` saves both sides of the first held-out arena from that same evaluation.
//!   `RTS_ML_REPLAY_ALL_DIR` saves both sides of every held-out arena, keyed by arena and side.
//! - `--inspect-match <ml_ron> <report_tsv> <arena> <side> [<seed> <variants> [--mixed-armies]]` : Order trace.
//! - `--probe-fire-cadence <ml_ron> <opening_csv> <seed> <variants> <close|approach> [<matches_csv>] [--fire-ticks <ticks>] [--fire-life] [--opponent-model <ron>] [--mixed-armies] [--family <name>]` : First shots, actual firing gates, and optional full outcomes.
//! - `--export-target-pairs <ml_ron> <report_tsv> <seed> <variants>` : Winning decisions for imitation.
//! - `--export-target-counterfactuals <report_tsv> <seed> <variants> [--full-match] [--at-tick <tick>] [--on-policy <ml_ron>]` : Paired target trials. Use `--lab <id>` or `--siege-extra <seed> <variants>` for laboratory arenas.
//! - `--probe-target-replay <ml_ron> <report_tsv> <seed> <variants> <tick> [close|approach] [--mixed-armies]` : Cost-aware target pairs from recorded orders on both sides.
//! - `--probe-joint-actions <ml_ron> <report_tsv> <seed> <variants> <tick[,tick...]> <close|approach> [--mixed-armies] [--family <name>]` : Measure retargeting and repositioning separately and together.
//! - `--benchmark-joint-actions <ml_ron> <coefficients> <report_csv> <seed> <variants> <tick[,tick...]> <close|approach> [--mixed-armies] [--family <name>] [--singles-only]` : Run a learned plan over full mirrored matches.
//! - `--probe-formation <ml_ron> <report_tsv> <seed> <variants> <duration> <close|approach> [--mixed-armies]` : Compare opening strategies on full mirrored matches.
//! - `--benchmark-formation <ml_ron> <base|focus|left|right|coefficients> <report_csv> <seed> <variants> <duration> <close|approach> [--mixed-armies]` : Use one chosen opening strategy through several decisions.
//! - `--probe-plan-search <ml_ron> <report_tsv> <seed> <variants> <horizon> <close|approach> [--mixed-armies]` : Measure opening search branches and their full outcomes.
//!   Use `--lab <scenario> <horizon>` in place of the procedural arguments or add `--priority-targets` to measure the two extra target preferences.
//! - `--probe-replan <ml_ron> <report_tsv> <seed> <variants> <horizon> <close|approach> [--mixed-armies] --replan <ticks>` : Measure full outcomes from the first contact.
//!   Add `--after-opening <plan> --recovery-ticks <offsets>` to measure later responses from a fixed opening, with comma-separated ticks since the match began.
//! - `--benchmark-plan-search <ml_ron> <short|coefficients> <report_csv> <seed> <variants> <horizon> <close|approach>` : Play the chosen opening plan. Use `--laboratory <horizon>` in place of the procedural arguments for authored maps.
//!   Short ranking accepts `--replan <ticks>`, `--phase-report <report_tsv>`, `--rules-opening`,
//!   `--priority-targets`, and `--settle-blocked <ticks>` with optional `--settle-on-abstention`.
//!   Learned ranking accepts `--opening-only` to use only features observable before the forecast.
//! - `--replay-opening-ranks <ml_ron> <pairs_tsv> <report_tsv> <seed> <variants> [--on-policy]` : Engine ranking inputs.
//! - `--probe-squad-targets <report_csv> <seed> <variants> <tick>` : Coordinated target assignment trials.
//! - `--export-maneuver-trials <ml_ron> <report_csv> <seed> <variants> <deployment> [<family>]` : Move versus attack trials.
//! - `--probe-contact-waypoints <ml_ron> <report_csv> <seed> <variants> <tick> [close|approach]` : Compare firing with new lateral positions.
//! - `--benchmark-contact-policy <ml_ron> <coefficients> <report_csv> <seed> <variants> <tick> [close|approach]` : Play the selected move on both mirrored sides.
//!   Add `--mixed-armies` after the deployment for either contact mode and `--mirrored` for replay labels on both sides.
//!   Add `--range-axis` to test advance and retreat in the mirrored contact probe or benchmark.
//! - `--rollout-meta <learner> <opponent|rules> <trace_tsv|-> <report_csv> <seed> <variants> <epsilon> <ml_ron...>` : Self-play.
//!   Add `--mixed-armies` for uneven rosters, wider formations, and low cover.
//!   Add `--rules-opening-ticks=N` to use Rules for the first N ticks if combat begins in reach.
//!   Add `--baseline-out=<csv>` to record the frozen opponent playing both sides on those maps.
//!   Opening-order tables accept `--meta-order-plan=<tsv>` to run a sparse set of actions.
//!   Add `--meta-order-plan-partial` to omit arena sides that need no rollout.
//!   Add `--meta-order-preview` to stop at the last requested checkpoint.
//!   Add `--meta-order-save=<dir>` to save unfinished previews after the opening orders end.
//!   Add `--meta-order-resume=<dir>` to reuse those states in a terminal action table.
//!   Add `--meta-order-end-hash` to report exact end-state hashes for action tables.
//!   Add `--meta-order-context` to include initial policy features in the candidate descriptor table.
//!   Add `--meta-contact-trials` with a sparse opening plan to label one replacement after firing.
//!   Add `--meta-combined-orders` with `--meta-order-actions` to append four route-and-salvo choices.
//!   Add `--meta-paired-flanks` with `--meta-combined-orders` to append two paired flank choices.
//!   Add `--meta-reactive-flanks` with `--meta-combined-orders` to append four single-flank choices.

use fx::rng::Rng;
use modding::battle_ai_ml::{
    BattleAiMode, RawLayer, Tuning, AIM_WAIT_VERSION, APPROACH_FLANK_VERSION, ARTILLERY_SHIELD_EXIT_VERSION,
    ARTILLERY_STANDOFF_EXIT_VERSION, FIRE_THEN_MOVE_VERSION,
    CONTACT_ORDER_APPROACH_VERSION,
    DISTRIBUTED_FOCUS_VERSION, FIRE_PRIORITY_APPROACH_VERSION, FIRE_PRIORITY_VERSION, GATED_APPROACH_VERSION,
    LEARNED_FLANK_VERSION, PRE_CONTACT_APPROACH_VERSION, RULES_MOVEMENT_VERSION, SALVO_HYBRID_VERSION,
    SIEGE_FIRE_THEN_MOVE_VERSION, SNAPSHOT_FOCUS_APPROACH_VERSION, STRONG_AIM_WAIT_VERSION,
    TGT_HID, TGT_IN, TGT_OUT,
};
use modding::explosion::ExplosionConfig;
use modding::range::{
    RangeBlock, RangeLayout, RangeMound, RangeShieldDef, RangeUnitDef, RangeUnitKind,
};
use modding::shield::SHIELD_RADIUS;
use rayon::prelude::*;
use sim_core::battle_ai_ml::{
    artillery_standoff_waypoint, build_target_features, decide_tactical_ml, dist_euclid,
    ground_top_near, terrain_los_features,
    trace::{ActorTrace, DecisionFrame, Reason, TargetScore},
};
use sim_core::blast::ai::{AiOrder, Decision, Observation, Rules, UnitObservation};
use sim_core::blast::{
    battle::{commands::runtime::{AiFrame, CommandRuntime, Limits}, FireGate, Order},
    placement::Validator,
    BlastRange,
};
use sim_core::range_replay::{Tape, MAX_FILE, MAX_SNAPSHOT};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::io::{self, BufRead, BufWriter, Write};
use std::sync::Arc;

#[path = "train_battle_ai_ml/joint_actions.rs"]
mod joint_actions;
#[path = "train_battle_ai_ml/formation.rs"]
mod formation;
#[path = "train_battle_ai_ml/opening_checkpoints.rs"]
mod opening_checkpoints;
#[path = "train_battle_ai_ml/actor_telemetry.rs"]
mod actor_telemetry;
#[path = "train_battle_ai_ml/opening_env.rs"]
mod opening_env;

const FLOOR: i32 = 16;
const TARGET_PAIR_HEADER: &str =
    "arena\tside\ttick\tactor\tchosen\talternative\tchosen_features\talternative_features";
const BATTLE_RESULT_HEADER: &str =
    "arena,split,side,ml_alive,rules_alive,ml_dmg_pct,rules_dmg_pct,win,score,ml_armed,rules_armed,score_alive,score_armed,score_damage,score_outcome\n";

// Parameter vector layout (`592` total integers):
// - `target_l1.w`: 24 * 20 = 480 (`i8`, [-127..=127])
// - `target_l1.b`: 20 (`i16`, [-4096..=4096])
// - `target_l2.w`: 20 * 4 = 80 (`i8`, [-127..=127])
// - `target_l2.b`: 4 (`i16`, [-4096..=4096])
// - 8 scalar tactical hyperparameters:
//   [target_weight_milli, los_block_penalty, focus_bonus, wounded_finish_bonus,
//    kite_threshold, flank_threshold, cover_threshold, kite_step]
const W1_LEN: usize = TGT_IN * TGT_HID;
const B1_LEN: usize = TGT_HID;
const W2_LEN: usize = TGT_HID * TGT_OUT;
const B2_LEN: usize = TGT_OUT;
const PARAM_DIM: usize = W1_LEN + B1_LEN + W2_LEN + B2_LEN + 8;

fn config() -> ExplosionConfig {
    let mut c = ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))
        .expect("explosion.ron");
    c.energy = 1800;
    c
}

fn base_skirmish_layout(
    size: [u32; 3],
    units: Vec<RangeUnitDef>,
    blocks: Vec<RangeBlock>,
    mounds: Vec<RangeMound>,
    shields: Vec<RangeShieldDef>,
) -> RangeLayout {
    let mut l =
        RangeLayout::from_ron(include_str!("../../../../data/range-motion-yard.ron")).unwrap();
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
    l.mounds = mounds;
    if let Some(c) = l.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.ramps.clear();
        c.patrols.clear();
    }
    l
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Split {
    Train,
    Holdout,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Deployment {
    Close,
    Approach,
}

struct SkirmishArena {
    name: String,
    split: Split,
    snapshot: Vec<u8>,
    ticks: u32,
}

fn snapshot_arena(name: String, split: Split, layout: RangeLayout, ticks: u32) -> SkirmishArena {
    let mut range = BlastRange::with_layout(config(), layout)
        .unwrap_or_else(|error| panic!("arena {name} build failed: {error}"));
    range.set_physics_workers(1);
    assert!(range.set_ai_vs_ai(true), "arena {name} set_ai_vs_ai failed");
    range
        .start_battle()
        .unwrap_or_else(|error| panic!("arena {name} start_battle failed: {error}"));
    SkirmishArena {
        name,
        split,
        snapshot: range.snapshot(),
        ticks,
    }
}

fn laboratory_arenas(name: Option<&str>) -> Vec<SkirmishArena> {
    modding::laboratory::experiments::stock()
        .into_iter()
        .filter(|experiment| {
            experiment.plan.is_ai_comparison() && name.is_none_or(|name| experiment.id == name)
        })
        .map(|experiment| {
            snapshot_arena(
                experiment.id,
                Split::Holdout,
                experiment.layout,
                experiment.plan.duration_ticks,
            )
        })
        .collect()
}

fn siege_variants(seed: u64, variants: usize) -> Vec<SkirmishArena> {
    let experiment = modding::laboratory::experiments::stock()
        .into_iter()
        .find(|experiment| experiment.id == "ai-siege")
        .expect("authored siege scenario");
    let mut rng = Rng::new(seed, 0x31a_d7ce);
    let mut seen = BTreeSet::new();
    let validator = Validator::default();
    let mut arenas = Vec::with_capacity(variants);
    for index in 0..variants {
        let layout = (0..32)
            .find_map(|_| {
                let offset = [rng.range(-18, 18), rng.range(-28, 28)];
                if offset == [0, 0] || !seen.insert(offset) {
                    return None;
                }
                let mut layout = experiment.layout.clone();
                for unit in &mut layout.units {
                    if !unit.kind.emplacement() {
                        let side = if unit.allied { 1 } else { -1 };
                        unit.at[0] += side * offset[0];
                        unit.at[2] += side * offset[1];
                    }
                }
                validator.validate(&layout).ok().map(|()| layout)
            })
            .expect("valid distinct siege deployment");
        arenas.push(snapshot_arena(
            format!("ai-siege_{seed}_{index:02}"),
            Split::Holdout,
            layout,
            experiment.plan.duration_ticks,
        ));
    }
    arenas
}

fn arc_variants(seed: u64, variants: usize) -> Vec<SkirmishArena> {
    let experiment = modding::laboratory::experiments::stock()
        .into_iter()
        .find(|experiment| experiment.id == "ai-arc")
        .expect("authored arc scenario");
    let mut rng = Rng::new(seed, 0x61e3_70a2);
    let mut seen = BTreeSet::new();
    let validator = Validator::default();
    (0..variants)
        .map(|index| {
            let layout = (0..32)
                .find_map(|_| {
                    let variation = [
                        rng.range(-18, 19),
                        rng.range(-22, 23),
                        rng.range(-10, 11),
                        rng.range(-8, 9),
                        rng.range(-32, 33),
                    ];
                    if variation == [0; 5] || !seen.insert(variation) {
                        return None;
                    }
                    let [deploy_x, deploy_z, wall_height, wall_width, wall_z] = variation;
                    let mut layout = experiment.layout.clone();
                    for unit in &mut layout.units {
                        let side = if unit.allied { 1 } else { -1 };
                        unit.at[0] += side * deploy_x;
                        unit.at[2] += side * deploy_z;
                    }
                    for block in &mut layout.blocks {
                        block.min[0] -= wall_width;
                        block.max[0] += wall_width;
                        block.max[1] += wall_height;
                        block.min[2] += wall_z;
                        block.max[2] += wall_z;
                    }
                    validator.validate(&layout).ok().map(|()| layout)
                })
                .expect("valid distinct arc deployment");
            snapshot_arena(
                format!("ai-arc_{seed}_{index:02}"),
                Split::Holdout,
                layout,
                experiment.plan.duration_ticks,
            )
        })
        .collect()
}

fn procedural_arenas(seed: u64, variants: usize, split: Split, deployment: Deployment) -> Vec<SkirmishArena> {
    procedural_arenas_for(seed, variants, split, deployment, None)
}

fn procedural_arenas_for(
    seed: u64,
    variants: usize,
    split: Split,
    deployment: Deployment,
    family_filter: Option<&str>,
) -> Vec<SkirmishArena> {
    procedural_arenas_with_rosters(seed, variants, split, deployment, family_filter, false)
}

fn procedural_arenas_with_rosters(
    seed: u64,
    variants: usize,
    split: Split,
    deployment: Deployment,
    family_filter: Option<&str>,
    mixed_armies: bool,
) -> Vec<SkirmishArena> {
    procedural_arena_variants(seed, 0..variants, split, deployment, family_filter, mixed_armies)
}

fn procedural_arena_variants(
    seed: u64,
    variants: std::ops::Range<usize>,
    split: Split,
    deployment: Deployment,
    family_filter: Option<&str>,
    mixed_armies: bool,
) -> Vec<SkirmishArena> {
    if family_filter == Some("tanks10") {
        return tank_company_arenas(seed, variants, split, deployment);
    }
    let (size, ticks, prefix) = match deployment {
        Deployment::Close => ([1152, 144, 1024], 440, "generated"),
        Deployment::Approach => ([2048, 144, 1280], 720, "approach"),
    };
    use RangeUnitKind::{Artillery, Commander, Spider, Strider, Tank};
    let families = [
        ("ridge", [Tank, Strider, Tank]),
        ("shield", [Tank, Artillery, Strider]),
        ("crossing", [Commander, Tank, Strider]),
        ("spider", [Spider, Tank, Strider]),
        ("open", [Tank, Artillery, Tank]),
    ];
    let family_count = if family_filter.is_some() { 1 } else { families.len() };
    let mut arenas = Vec::with_capacity(family_count * variants.len());
    for (family_index, (family, composition)) in families.into_iter().enumerate() {
        if family_filter.is_some_and(|filter| family != filter) {
            continue;
        }
        for variant in variants.clone() {
            let mut rng = Rng::new(seed, (family_index * 8 + variant) as u64);
            let mut units = Vec::with_capacity(6);
            let center = size[2] as i32 / 2 + rng.range(-64, 64);
            let separation = rng.range(182, 218);
            let spawn_x = rng.range(240, 344);
            for allied in [true, false] {
                for (lane, kind) in composition.into_iter().enumerate() {
                    let inset = rng.range(-40, 40) + if lane == 1 { -28 } else { 0 };
                    let x = spawn_x + inset;
                    units.push(RangeUnitDef {
                        kind,
                        at: [
                            if allied { x } else { size[0] as i32 - x },
                            FLOOR,
                            center + (lane as i32 - 1) * separation + rng.range(-12, 12),
                        ],
                        allied,
                        weapon: None,
                    });
                }
            }
            let mut blocks = Vec::new();
            let mut shields = Vec::new();
            let ridge_x = size[0] as i32 / 2 + rng.range(-48, 48);
            let ridge_width = rng.range(60, 110);
            let mut block = |z: i32, width: i32| {
                let height = rng.range(24, 51);
                blocks.push(RangeBlock {
                    min: [ridge_x - 20, FLOOR, z - width],
                    max: [ridge_x + 20, FLOOR + height, z + width],
                    material: 1,
                });
            };
            match family {
                "ridge" | "spider" => block(center, ridge_width),
                "shield" => block(center, 46),
                "crossing" => {
                    block(center - separation, 42);
                    block(center + separation, 42);
                }
                _ => {}
            }
            if matches!(family, "shield" | "spider") {
                for x in [spawn_x - 88, size[0] as i32 - spawn_x + 88] {
                    shields.push(RangeShieldDef {
                        at: [x, FLOOR, center + rng.range(-48, 48)],
                        radius: rng.range(76, *SHIELD_RADIUS.end()),
                    });
                }
            }
            let mut layout = base_skirmish_layout(size, units, blocks, vec![], shields);
            if mixed_armies {
                let mut mix = Rng::new(seed, 0x7d13_a264 + (family_index * 8 + variant) as u64);
                vary_layout(&mut layout, center, &mut mix);
            }
            let name = format!("{prefix}_{family}_{seed}_{variant:02}");
            arenas.push(snapshot_arena(name, split, layout, ticks));
        }
    }
    arenas
}

fn tank_company_arenas(
    seed: u64,
    variants: std::ops::Range<usize>,
    split: Split,
    deployment: Deployment,
) -> Vec<SkirmishArena> {
    let (size, ticks, prefix) = match deployment {
        Deployment::Close => ([1280, 144, 1280], 540, "generated"),
        Deployment::Approach => ([1920, 144, 1280], 800, "approach"),
    };
    variants
        .map(|variant| {
            let mut rng = Rng::new(seed, variant as u64);
            let center = size[2] as i32 / 2;
            let spacing = rng.range(168, 204);
            let front = rng.range(352, 408);
            let rear = front - rng.range(132, 172);
            let mut units = Vec::with_capacity(20);
            for allied in [true, false] {
                for rank in [front, rear] {
                    for lane in -2..=2 {
                        let x = rank + rng.range(-16, 16);
                        let z = center + lane * spacing + rng.range(-20, 20);
                        units.push(RangeUnitDef {
                            kind: RangeUnitKind::Tank,
                            at: [if allied { x } else { size[0] as i32 - x }, FLOOR, z],
                            allied,
                            weapon: None,
                        });
                    }
                }
            }
            let mid_x = size[0] as i32 / 2;
            let cover_offset = rng.range(110, 260);
            let blocks = [-cover_offset, cover_offset]
                .map(|offset| {
                    let z = center + offset;
                    let width = rng.range(44, 80);
                    RangeBlock {
                        min: [mid_x - 20, FLOOR, z - width],
                        max: [mid_x + 20, FLOOR + rng.range(26, 48), z + width],
                        material: 1,
                    }
                })
                .to_vec();
            let layout = base_skirmish_layout(size, units, blocks, vec![], vec![]);
            snapshot_arena(
                format!("{prefix}_tanks10_{seed}_{variant:02}"),
                split,
                layout,
                ticks,
            )
        })
        .collect()
}

fn vary_layout(layout: &mut RangeLayout, center: i32, rng: &mut Rng) {
    let mid_x = layout.size[0] as i32 / 2;
    let offset = rng.range(138, 190);
    layout.mounds = vec![
        RangeMound {
            min: [mid_x - 104, FLOOR, center - offset - 36],
            max: [mid_x - 32, FLOOR + rng.range(6, 12), center - offset + 36],
        },
        RangeMound {
            min: [mid_x + 32, FLOOR, center + offset - 36],
            max: [mid_x + 104, FLOOR + rng.range(6, 12), center + offset + 36],
        },
    ];
    let original = layout.units.clone();
    let validator = Validator::default();
    for _ in 0..4 {
        layout.units.clone_from(&original);
        vary_formation(&mut layout.units, layout.size, rng);
        if validator.validate(layout).is_ok() {
            return;
        }
    }
    layout.units = original;
    if validator.validate(layout).is_err() {
        layout.mounds.clear();
    }
}

fn vary_formation(units: &mut Vec<RangeUnitDef>, size: [u32; 3], rng: &mut Rng) {
    use RangeUnitKind::{Artillery, Commander, Spider, Strider, Tank};
    let options = [Artillery, Commander, Spider, Strider, Tank];
    let mut original = std::mem::take(units).into_iter();
    for allied in [true, false] {
        let mut army: Vec<_> = original.by_ref().take(3).collect();
        let changed = rng.range(0, 2) as usize;
        army[changed].kind = options[rng.range(0, options.len() as i32 - 1) as usize];
        let axis = if allied { 1 } else { -1 };
        let stagger = rng.range(-46, 46);
        for (lane, unit) in army.iter_mut().enumerate() {
            unit.at[0] += axis * (lane as i32 - 1) * stagger;
            unit.at[2] += rng.range(-32, 32);
        }
        match rng.range(0, 3) {
            0 => {
                army.remove(if rng.range(0, 1) == 0 { 0 } else { 2 });
            }
            3 => {
                let rear = if allied { 150 } else { size[0] as i32 - 150 };
                army.push(RangeUnitDef {
                    kind: options[rng.range(0, options.len() as i32 - 1) as usize],
                    at: [rear, FLOOR, army[1].at[2] + 90 * if rng.range(0, 1) == 0 { -1 } else { 1 }],
                    allied,
                    weapon: None,
                });
            }
            _ => {}
        }
        units.extend(army);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tank_company_has_ten_tanks_per_side_and_varied_deployments() {
        for deployment in [Deployment::Close, Deployment::Approach] {
            let arenas = procedural_arenas_for(42, 2, Split::Holdout, deployment, Some("tanks10"));
            assert_eq!(arenas.len(), 2);
            let rosters: Vec<_> = arenas
                .iter()
                .map(|arena| {
                    let range = BlastRange::restore(config(), &arena.snapshot).unwrap();
                    assert_eq!(range.units.len(), 20);
                    assert!(range.units.iter().all(|unit| unit.kind == RangeUnitKind::Tank));
                    assert_eq!(
                        (0..range.units.len()).filter(|&id| range.allied(id)).count(),
                        10
                    );
                    range.units.iter().map(|unit| unit.at).collect::<Vec<_>>()
                })
                .collect();
            assert_ne!(rosters[0], rosters[1]);
        }
    }

    #[test]
    fn attempt_retention_resumes_after_the_highest_ordinal() {
        let directory =
            std::env::temp_dir().join(format!("rts-attempt-retention-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        for ordinal in 1..=410 {
            fs::write(directory.join(format!("attempt-{ordinal:08}.rtsr")), []).unwrap();
        }
        let watch = AttemptWatch::resume(directory.clone(), 1);
        assert_eq!(watch.completed, 410);
        assert_eq!(
            watch.recording(watch.completed + 1),
            Some(directory.join("attempt-00000411.rtsr"))
        );
        watch.prune();
        assert_eq!(AttemptWatch::recorded(&directory).len(), 400);
        assert!(directory.join("attempt-00000001.rtsr").is_file());
        assert!(!directory.join("attempt-00000002.rtsr").exists());
        assert!(directory.join("attempt-00000410.rtsr").is_file());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn exported_benchmark_replay_reproduces_the_scored_match() {
        let units = [true, false]
            .into_iter()
            .map(|allied| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [if allied { 352 } else { 632 }, FLOOR, 512],
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let mut arena = snapshot_arena("replay-test".into(), Split::Holdout, layout, 80);
        let model =
            Arc::new(Tuning::from_ron(include_str!("../../../../data/battle-ai-ml.ron")).unwrap());
        let rules = Arc::new(Tuning::disabled_zero());
        let path = std::env::temp_dir().join(format!("rts-benchmark-{}.rtsr", std::process::id()));
        for allied in [true, false] {
            let (expected, _) = benchmark_match(&arena, &model, &rules, allied, false, Some(&path), None);
            let bytes = fs::read(&path).unwrap();
            let tape = Tape::decode(&bytes).unwrap();
            let mut range = BlastRange::restore(tape.config, &tape.snapshot).unwrap();
            range.set_physics_workers(1);
            range.set_navigation_workers(1);
            while range.tick < tape.end {
                range.step();
            }
            let actual = assess_match(&range, allied);
            assert_eq!(range.state_hash(), tape.end_hash);
            assert_eq!((actual.win, actual.score), (expected.win, expected.score));
        }
        fs::remove_file(path).unwrap();

        arena.split = Split::Train;
        let directory = std::env::temp_dir().join(format!("rts-attempts-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let mut watch = AttemptWatch {
            directory: directory.clone(),
            interval: 2,
            completed: 0,
        };
        let ordinary = eval_candidate_train(
            std::slice::from_ref(&arena),
            model.clone(),
            std::slice::from_ref(&rules),
            None,
            false,
            None,
        );
        let recorded = eval_candidate_train(
            std::slice::from_ref(&arena),
            model,
            std::slice::from_ref(&rules),
            Some(&mut watch),
            false,
            Some(&mut |report| {
                let TrainReport::Match { allied, result: expected, sample, .. } = report else {
                    return;
                };
                let path = directory.join(format!("attempt-{:08}.rtsr", sample.unwrap()));
                let tape = Tape::decode(&fs::read(&path).unwrap()).unwrap();
                let mut range = BlastRange::restore(tape.config, &tape.snapshot).unwrap();
                range.set_physics_workers(1);
                range.set_navigation_workers(1);
                while range.tick < tape.end {
                    range.step();
                }
                let actual = assess_match(&range, allied);
                assert_eq!(range.state_hash(), tape.end_hash);
                assert_eq!((actual.win, actual.score), (expected.win, expected.score));
                fs::remove_file(path).unwrap();
            }),
        );
        assert_eq!(ordinary, recorded);
        assert_eq!(watch.completed, 2);
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn live_aim_cost_prefers_an_equally_good_target_along_the_barrel() {
        let units = [[380, FLOOR, 380], [380, FLOOR, 620], [620, FLOOR, 380]]
            .into_iter()
            .enumerate()
            .map(|(index, at)| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at,
                allied: index == 0,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("aim-test".to_string(), Split::Holdout, layout, 20);
        let first = |version| {
            let mut tuning = Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid);
            tuning.version = version;
            tuning.kite_threshold = 127;
            tuning.flank_threshold = 127;
            tuning.cover_threshold = 127;
            let mut range = restore_match(
                &arena,
                Arc::new(tuning),
                Arc::new(Tuning::disabled_zero()),
                true,
            );
            range.enable_battle_ai_trace();
            range.step();
            range.battle_ai_trace().unwrap().allied.actors[0].accepted_order()
        };
        assert_eq!(first(GATED_APPROACH_VERSION), Some(AiOrder::Attack(1)));
        assert_eq!(first(AIM_WAIT_VERSION), Some(AiOrder::Attack(2)));
    }

    #[test]
    fn varied_formations_fit_the_map_and_change_both_army_sizes() {
        let size = [1152, 144, 1024];
        let units: Vec<_> = [true, false]
            .into_iter()
            .flat_map(|allied| {
                (0..3).map(move |lane| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { 250 } else { 902 }, FLOOR, 302 + lane * 200],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let base = base_skirmish_layout(size, units, vec![], vec![], vec![]);
        let validator = Validator::default();
        let mut own_sizes = BTreeSet::new();
        let mut enemy_sizes = BTreeSet::new();
        for seed in 0..24 {
            let mut layout = base.clone();
            vary_layout(&mut layout, 502, &mut Rng::new(20261352, seed));
            validator.validate(&layout).expect("mixed placement");
            let own = layout.units.iter().filter(|unit| unit.allied).count();
            own_sizes.insert(own);
            enemy_sizes.insert(layout.units.len() - own);
        }
        assert_eq!(own_sizes, BTreeSet::from([2, 3, 4]));
        assert_eq!(enemy_sizes, BTreeSet::from([2, 3, 4]));
    }

    #[test]
    fn late_contact_move_replays_on_both_sides_and_abstention_preserves_outcome() {
        let units = vec![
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
        ];
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("contact-test".to_string(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let range = restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), true);
        let mut observation = range.enemy_ai_observation().unwrap();
        let target_kind = observation.units[1].kind.index();
        observation.units[0].attack_ranges[target_kind] = 232;
        let plan = [Decision { actor: 0, order: AiOrder::Attack(1) }];
        assert!(contact_waypoints(&range, &observation, &plan).is_empty());
        let advances = contact_waypoints_on_axis(&range, &observation, &plan, true);
        assert_eq!(advances.len(), 1);
        assert_eq!(advances[0].after_distance, 184);
        let mut always_move = [0; 15];
        always_move[0] = 10_000;
        for allied in [true, false] {
            let ordinary = eval_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            let (abstained, applied) =
                contact_policy_match(&arena, &model, &rules, &[0; 15], allied, 40, false);
            assert!(!applied);
            assert_eq!(abstained.score_parts, ordinary.score_parts);
            assert_eq!(abstained.win, ordinary.win);
            let (moved, applied) =
                contact_policy_match(&arena, &model, &rules, &always_move, allied, 40, false);
            assert!(applied);
            let rows = replay_contact_trials(&arena, &model, &rules, 40, allied, false);
            let selected = rows
                .lines()
                .map(|row| row.split(',').collect::<Vec<_>>())
                .max_by_key(|row| (std::cmp::Reverse(row[2].parse::<usize>().unwrap()),
                                   row[5].parse::<i32>().unwrap()))
                .expect("accepted replay label");
            assert_eq!(selected[8].parse::<i32>().unwrap(), ordinary.win);
            assert_eq!(selected[9].parse::<i32>().unwrap(), moved.win);
            assert_eq!(selected[10], format!("{:.3}", ordinary.score));
            assert_eq!(selected[11], format!("{:.3}", moved.score));
            assert_eq!(selected[20], if allied { "Allied" } else { "Enemy" });
            let range_rows = replay_contact_trials(&arena, &model, &rules, 40, allied, true);
            assert!(range_rows.lines().any(|row| {
                let columns: Vec<_> = row.split(',').collect();
                columns[19].parse::<i64>().unwrap() < columns[18].parse::<i64>().unwrap()
            }));
            assert!(contact_policy_match(&arena, &model, &rules, &always_move, allied, 40, true).1);
        }
    }

    #[test]
    fn contact_interaction_matches_python_integer_truncation() {
        let option = ContactWaypoint {
            actor: 0,
            target: 1,
            kind: RangeUnitKind::Tank,
            step: 96,
            point: [100, 100],
            reload: 0,
            clear: true,
            incoming: 1,
            incoming_after: 1,
            auto_switch: false,
            friendly_gap: 200,
            distance: 300,
            after_distance: 299,
        };
        let mut weights = [0; CONTACT_INTERACTION_FEATURES];
        weights[CONTACT_LINEAR_FEATURES + 8] = 1000;
        assert_eq!(option.score(1, &weights), -1000);
    }
}

fn build_arenas() -> Vec<SkirmishArena> {
    let specs: Vec<(&'static str, Split, RangeLayout, u32)> = vec![
        // 1. Central cover ridge splitting direct fire: rewards voxel LOS flanking + focus fire!
        (
            "skirmish_ridge_cover_3v3",
            Split::Train,
            base_skirmish_layout(
                [1152, 144, 1024],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [280, FLOOR, 440], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [280, FLOOR, 580], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [220, FLOOR, 510], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [860, FLOOR, 440], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [860, FLOOR, 580], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [920, FLOOR, 510], allied: false, weapon: None },
                ],
                vec![
                    RangeBlock { min: [552, FLOOR, 420], max: [596, FLOOR + 44, 600], material: 1 },
                ],
                vec![],
                vec![],
            ),
            420,
        ),
        // 2. Symmetric standing shields + mixed Artillery / Tank / Strider: rewards kiting + shield cover!
        (
            "skirmish_shield_kite_3v3",
            Split::Train,
            base_skirmish_layout(
                [1280, 144, 1024],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [360, FLOOR, 450], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [360, FLOOR, 580], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Artillery, at: [220, FLOOR, 512], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [920, FLOOR, 450], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [920, FLOOR, 580], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Artillery, at: [1060, FLOOR, 512], allied: false, weapon: None },
                ],
                vec![
                    RangeBlock { min: [620, FLOOR, 470], max: [660, FLOOR + 32, 554], material: 1 },
                ],
                vec![],
                vec![
                    RangeShieldDef { at: [220, FLOOR, 512], radius: 92 },
                    RangeShieldDef { at: [1060, FLOOR, 512], radius: 92 },
                ],
            ),
            440,
        ),
        // 3. Mixed walkers & tanks over rocky cover pillars: rewards focus-firing damaged units & LOS!
        (
            "skirmish_walkers_pillars_3v3",
            Split::Train,
            base_skirmish_layout(
                [1152, 144, 1024],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Commander, at: [260, FLOOR, 512], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [310, FLOOR, 390], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [310, FLOOR, 634], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Commander, at: [890, FLOOR, 512], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [840, FLOOR, 390], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [840, FLOOR, 634], allied: false, weapon: None },
                ],
                vec![
                    RangeBlock { min: [520, FLOOR, 340], max: [556, FLOOR + 40, 440], material: 1 },
                    RangeBlock { min: [596, FLOOR, 584], max: [632, FLOOR + 40, 684], material: 1 },
                ],
                vec![
                    RangeMound { min: [500, FLOOR, 440], max: [652, FLOOR + 10, 584] },
                ],
                vec![],
            ),
            420,
        ),
        // 4. Close-quarters double-shield clash: rewards focus-fire & wounded retreat into shields!
        (
            "skirmish_brawl_shields_3v3",
            Split::Train,
            base_skirmish_layout(
                [1024, 144, 1024],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [280, FLOOR, 400], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [280, FLOOR, 512], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [280, FLOOR, 624], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [744, FLOOR, 400], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [744, FLOOR, 512], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [744, FLOOR, 624], allied: false, weapon: None },
                ],
                vec![],
                vec![],
                vec![
                    RangeShieldDef { at: [160, FLOOR, 512], radius: 92 },
                    RangeShieldDef { at: [864, FLOOR, 512], radius: 92 },
                ],
            ),
            400,
        ),
        // 5. UNSEEN HOLDOUT: Canyon twin ridges + 4v4 combined arms!
        (
            "holdout_canyon_ambush_4v4",
            Split::Holdout,
            base_skirmish_layout(
                [1280, 144, 1152],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [300, FLOOR, 460], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [300, FLOOR, 690], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [240, FLOOR, 576], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Artillery, at: [180, FLOOR, 576], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [980, FLOOR, 460], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [980, FLOOR, 690], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [1040, FLOOR, 576], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Artillery, at: [1100, FLOOR, 576], allied: false, weapon: None },
                ],
                vec![
                    RangeBlock { min: [610, FLOOR, 340], max: [660, FLOOR + 46, 510], material: 1 },
                    RangeBlock { min: [610, FLOOR, 642], max: [660, FLOOR + 46, 812], material: 1 },
                ],
                vec![],
                vec![
                    RangeShieldDef { at: [180, FLOOR, 576], radius: 92 },
                    RangeShieldDef { at: [1100, FLOOR, 576], radius: 92 },
                ],
            ),
            450,
        ),
        // 6. UNSEEN HOLDOUT: Spider + Tank + Strider over uneven cover!
        (
            "holdout_spider_mix_3v3",
            Split::Holdout,
            base_skirmish_layout(
                [1280, 144, 1152],
                vec![
                    RangeUnitDef { kind: RangeUnitKind::Spider, at: [280, FLOOR, 576], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [340, FLOOR, 430], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [340, FLOOR, 720], allied: true, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Spider, at: [1000, FLOOR, 576], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Tank, at: [940, FLOOR, 430], allied: false, weapon: None },
                    RangeUnitDef { kind: RangeUnitKind::Strider, at: [940, FLOOR, 720], allied: false, weapon: None },
                ],
                vec![
                    RangeBlock { min: [620, FLOOR, 500], max: [660, FLOOR + 42, 652], material: 1 },
                ],
                vec![
                    RangeMound { min: [576, FLOOR, 316], max: [704, FLOOR + 8, 444] },
                    RangeMound { min: [576, FLOOR, 708], max: [704, FLOOR + 8, 836] },
                ],
                vec![
                    RangeShieldDef { at: [200, FLOOR, 576], radius: 92 },
                    RangeShieldDef { at: [1080, FLOOR, 576], radius: 92 },
                ],
            ),
            440,
        ),
    ];

    specs
        .into_iter()
        .map(|(name, split, layout, ticks)| snapshot_arena(name.to_owned(), split, layout, ticks))
        .collect()
}

fn tuning_from_vec(vals: &[i32], version: u32) -> Tuning {
    assert_eq!(vals.len(), PARAM_DIM, "expected {PARAM_DIM} params");
    let mut off = 0;
    let w1: Vec<i8> = vals[off..off + W1_LEN]
        .iter()
        .map(|&v| v.clamp(-127, 127) as i8)
        .collect();
    off += W1_LEN;
    let b1: Vec<i16> = vals[off..off + B1_LEN]
        .iter()
        .map(|&v| v.clamp(-4096, 4096) as i16)
        .collect();
    off += B1_LEN;
    let w2: Vec<i8> = vals[off..off + W2_LEN]
        .iter()
        .map(|&v| v.clamp(-127, 127) as i8)
        .collect();
    off += W2_LEN;
    let b2: Vec<i16> = vals[off..off + B2_LEN]
        .iter()
        .map(|&v| v.clamp(-4096, 4096) as i16)
        .collect();
    off += B2_LEN;

    Tuning {
        enabled: true,
        mode: BattleAiMode::Hybrid,
        version,
        target_weight_milli: vals[off].clamp(0, 1000),
        los_block_penalty: vals[off + 1].clamp(0, 4000),
        focus_bonus: vals[off + 2].clamp(0, 2000),
        wounded_finish_bonus: vals[off + 3].clamp(0, 2000),
        kite_threshold: vals[off + 4].clamp(0, 127),
        flank_threshold: vals[off + 5].clamp(0, 127),
        cover_threshold: vals[off + 6].clamp(0, 127),
        kite_step: vals[off + 7].clamp(40, 600),
        target_l1: RawLayer {
            in_dim: TGT_IN,
            out_dim: TGT_HID,
            w: w1,
            b: b1,
        },
        target_l2: RawLayer {
            in_dim: TGT_HID,
            out_dim: TGT_OUT,
            w: w2,
            b: b2,
        },
    }
}

fn tuning_vector(tuning: &Tuning) -> Vec<i32> {
    tuning
        .target_l1
        .w
        .iter()
        .map(|&v| i32::from(v))
        .chain(tuning.target_l1.b.iter().map(|&v| i32::from(v)))
        .chain(tuning.target_l2.w.iter().map(|&v| i32::from(v)))
        .chain(tuning.target_l2.b.iter().map(|&v| i32::from(v)))
        .chain([
            tuning.target_weight_milli,
            tuning.los_block_penalty,
            tuning.focus_bonus,
            tuning.wounded_finish_bonus,
            tuning.kite_threshold,
            tuning.flank_threshold,
            tuning.cover_threshold,
            tuning.kite_step,
        ])
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct MatchOutcome {
    score: f64,
    own_alive: i32,
    opp_alive: i32,
    own_armed: i32,
    opp_armed: i32,
    own_dmg_pct: f64,
    opp_dmg_pct: f64,
    win: i32, // +1 win, 0 draw, -1 loss
    score_parts: [f64; 4],
    failed: bool,
}

impl MatchOutcome {
    /// Broadcast metrics always use blue first and red second.
    fn battle_progress(self) -> String {
        format!(
            "{{\"alive\":[{},{}],\"armed\":[{},{}],\"damage\":[{:.8},{:.8}]}}",
            self.own_alive, self.opp_alive, self.own_armed, self.opp_armed,
            self.own_dmg_pct, self.opp_dmg_pct,
        )
    }
}

type MatchObserver<'a> = dyn FnMut(&BlastRange, &DecisionFrame) + 'a;
type StepController<'a> = dyn FnMut(&mut BlastRange) + 'a;
type StepObserver<'a> = dyn FnMut(&BlastRange) + 'a;
type MatchProgress<'a> = &'a mut (dyn FnMut(u32, Option<u64>, MatchOutcome) + 'a);
type ReplayProgress<'path, 'callback> = (&'path Path, MatchProgress<'callback>);

fn eval_match(
    arena: &SkirmishArena,
    cand: Arc<Tuning>,
    opp: Arc<Tuning>,
    cand_is_allied: bool,
) -> MatchOutcome {
    simulate_match(arena, cand, opp, cand_is_allied, None)
}

fn benchmark_match(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    allied: bool,
    opening_gate: bool,
    replay: Option<&Path>,
    progress: Option<MatchProgress<'_>>,
) -> (MatchOutcome, bool) {
    let mut range = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let mut gated_to_rules = false;
    if opening_gate {
        let observation = range.enemy_ai_observation().expect("opening observation");
        let close_start = opening_weapon_contact(&observation, allied);
        if close_start {
            range.set_battle_ai_ml_overrides(Some(Arc::clone(rules)), Some(Arc::clone(rules)));
        }
        gated_to_rules = close_start || !model.is_active();
    }
    let final_range = if let Some(path) = replay {
        let live_path = path.with_extension("live.rtsr");
        let (world, tape) = record_match(range, arena.ticks, progress.map(|send| (live_path.as_path(), send)));
        if let Err(error) = save_replay_tape(path, &tape) {
            eprintln!("benchmark replay {}: {error}", path.display());
        }
        world
    } else {
        simulate_controlled_world(range, arena.ticks, None, None, None)
    };
    (assess_match(&final_range, allied), gated_to_rules)
}

fn record_match(
    range: BlastRange,
    ticks: u32,
    progress: Option<ReplayProgress<'_, '_>>,
) -> (BlastRange, Tape) {
    let start = range.tick;
    let mut tape = Tape {
        snapshot: range.snapshot(), config: range.config, start, end: start,
        records: Vec::new(), tactics: None, end_hash: 0,
    };
    let world = if let Some((path, send)) = progress {
        tape.end_hash = range.state_hash();
        if save_replay_tape(path, &tape).is_ok() {
            send(start, None, assess_match(&range, true));
            let mut observe = |world: &BlastRange| {
                if (world.tick - start) % 24 == 0 && world.tick - start < ticks
                    && both_sides_armed(world)
                {
                    send(world.tick, None, assess_match(world, true));
                }
            };
            let world = simulate_controlled_world(range, ticks, None, None, Some(&mut observe));
            tape.end = world.tick;
            tape.end_hash = world.state_hash();
            send(tape.end, Some(tape.end_hash), assess_match(&world, true));
            return (world, tape);
        }
        simulate_controlled_world(range, ticks, None, None, None)
    } else {
        simulate_controlled_world(range, ticks, None, None, None)
    };
    tape.end = world.tick;
    tape.end_hash = world.state_hash();
    (world, tape)
}

fn record_training_duel<'a>(
    arenas: &'a [SkirmishArena],
    opponents: &[Arc<Tuning>],
    input: &str,
    version: u32,
) -> Result<(&'a str, MatchOutcome), String> {
    let arena = arenas.iter().find(|arena| arena.split == Split::Train)
        .ok_or("no training arena")?;
    let mut fields = input.splitn(3, '\t');
    let (Some(path), Some(candidate), Some(reference)) =
        (fields.next(), fields.next(), fields.next()) else {
            return Err("expected path and two models".into());
        };
    let (reference, allied) = if let Some(index) = reference.strip_prefix('@') {
        let index: usize = index.parse().map_err(|_| "invalid league opponent")?;
        (Arc::clone(opponents.get(index).ok_or("league opponent not found")?), index % 2 == 0)
    } else {
        (Arc::new(tuning_from_vec(&parse_vec(reference), version)), true)
    };
    let world = restore_match(arena, Arc::new(tuning_from_vec(&parse_vec(candidate), version)), reference, allied);
    let (world, tape) = record_match(world, arena.ticks, None);
    save_replay_tape(Path::new(path), &tape).map_err(|error| error.to_string())?;
    Ok((&arena.name, assess_match(&world, allied)))
}

fn save_replay_tape(path: &Path, tape: &Tape) -> std::io::Result<()> {
    if tape.snapshot.len() > MAX_SNAPSHOT {
        return Err(std::io::Error::other("snapshot exceeds the replay limit"));
    }
    let bytes = tape.encode();
    if bytes.len() > MAX_FILE {
        return Err(std::io::Error::other("file exceeds the replay limit"));
    }
    let staging = path.with_added_extension(format!("rtsr.partial.{}", std::process::id()));
    let mut file = fs::File::create(&staging)?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| {
        for retry in 0..=5 {
            match fs::rename(&staging, path) {
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && retry < 5 => {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                result => return result,
            }
        }
        unreachable!()
    });
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

fn opening_weapon_contact(observation: &Observation, allied: bool) -> bool {
    observation.units.iter().any(|actor| {
        actor.allied == allied
            && actor.alive
            && actor.armed
            && actor.can_reposition
            && !actor.kind.artillery()
            && observation.units.iter().any(|target| {
                target.allied != allied && target.alive && target.armed && actor.in_weapon_reach(target)
            })
    })
}

fn simulate_match(
    arena: &SkirmishArena,
    cand: Arc<Tuning>,
    opp: Arc<Tuning>,
    cand_is_allied: bool,
    observer: Option<&mut MatchObserver<'_>>,
) -> MatchOutcome {
    let range = restore_match(arena, cand, opp, cand_is_allied);
    simulate_restored_match(range, arena.ticks, cand_is_allied, observer)
}

fn restore_match(
    arena: &SkirmishArena,
    cand: Arc<Tuning>,
    opp: Arc<Tuning>,
    cand_is_allied: bool,
) -> BlastRange {
    let mut r = BlastRange::restore(config(), &arena.snapshot).expect("restore skirmish snapshot");
    r.set_physics_workers(1);
    if cand_is_allied {
        r.set_battle_ai_ml_overrides(Some(cand), Some(opp));
    } else {
        r.set_battle_ai_ml_overrides(Some(opp), Some(cand));
    }
    r
}

fn simulate_restored_match(
    r: BlastRange,
    ticks: u32,
    cand_is_allied: bool,
    observer: Option<&mut MatchObserver<'_>>,
) -> MatchOutcome {
    simulate_controlled_match(r, ticks, cand_is_allied, observer, None, None)
}

fn both_sides_armed(range: &BlastRange) -> bool {
    let mut sides = 0u8;
    for (id, unit) in range.units.iter().enumerate() {
        if unit.status.alive && unit.status.weapon {
            sides |= if range.allied(id) { 1 } else { 2 };
            if sides == 3 {
                return true;
            }
        }
    }
    false
}

fn simulate_controlled_match(
    r: BlastRange,
    ticks: u32,
    cand_is_allied: bool,
    observer: Option<&mut MatchObserver<'_>>,
    controller: Option<&mut StepController<'_>>,
    after_step: Option<&mut StepObserver<'_>>,
) -> MatchOutcome {
    let world = simulate_controlled_world(r, ticks, observer, controller, after_step);
    assess_match(&world, cand_is_allied)
}

fn simulate_controlled_world(
    mut r: BlastRange,
    ticks: u32,
    mut observer: Option<&mut MatchObserver<'_>>,
    mut controller: Option<&mut StepController<'_>>,
    mut after_step: Option<&mut StepObserver<'_>>,
) -> BlastRange {
    if observer.is_some() {
        r.enable_battle_ai_trace();
    }
    let mut last_decision_tick = None;

    for _ in 0..ticks {
        if let Some(control) = controller.as_deref_mut() {
            control(&mut r);
        }
        r.step();
        if let Some(observe) = after_step.as_deref_mut() {
            observe(&r);
        }
        if let Some(inspect) = observer.as_deref_mut() {
            if let Some(frame) = r
                .battle_ai_trace()
                .filter(|frame| Some(frame.tick) != last_decision_tick)
            {
                last_decision_tick = Some(frame.tick);
                inspect(&r, frame);
            }
        }
        if !both_sides_armed(&r) {
            break;
        }
    }
    r
}

fn assess_match(r: &BlastRange, cand_is_allied: bool) -> MatchOutcome {
    let mut own_alive = 0;
    let mut opp_alive = 0;
    let mut own_armed = 0;
    let mut opp_armed = 0;
    let mut own_dmg_sum = 0.0;
    let mut opp_dmg_sum = 0.0;
    let mut own_n = 0;
    let mut opp_n = 0;

    for (id, u) in r.units.iter().enumerate() {
        let is_own = r.allied(id) == cand_is_allied;
        let (lost, total) = sim_core::battle_ai_ml::unit_hull_loss(u);
        let dmg = lost as f64 / total as f64;
        if is_own {
            own_n += 1;
            if u.status.alive {
                own_alive += 1;
                if u.status.weapon {
                    own_armed += 1;
                }
            }
            own_dmg_sum += dmg;
        } else {
            opp_n += 1;
            if u.status.alive {
                opp_alive += 1;
                if u.status.weapon {
                    opp_armed += 1;
                }
            }
            opp_dmg_sum += dmg;
        }
    }

    let own_dmg_pct = own_dmg_sum / (own_n.max(1) as f64);
    let opp_dmg_pct = opp_dmg_sum / (opp_n.max(1) as f64);
    let win = if own_armed > 0 && opp_armed == 0 {
        1
    } else if opp_armed > 0 && own_armed == 0 {
        -1
    } else if own_alive > opp_alive {
        1
    } else if opp_alive > own_alive {
        -1
    } else {
        0
    };

    let score_parts = [
        (own_alive - opp_alive) as f64 * 120.0,
        (own_armed - opp_armed) as f64 * 50.0,
        (opp_dmg_pct - own_dmg_pct) * 140.0,
        (win as f64) * 100.0,
    ];
    let score = score_parts.into_iter().sum();

    MatchOutcome {
        score,
        own_alive,
        opp_alive,
        own_armed,
        opp_armed,
        own_dmg_pct,
        opp_dmg_pct,
        win,
        score_parts,
        failed: false,
    }
}

struct AttemptWatch {
    directory: std::path::PathBuf,
    interval: usize,
    completed: usize,
}

impl AttemptWatch {
    fn from_env() -> Option<Self> {
        let directory = std::env::var_os("RTS_ML_ATTEMPT_DIR")?.into();
        let interval = std::env::var("RTS_ML_ATTEMPT_EVERY").ok()?.parse().ok()?;
        (interval > 0).then(|| Self::resume(directory, interval))
    }

    fn resume(directory: std::path::PathBuf, interval: usize) -> Self {
        if let Ok(entries) = std::fs::read_dir(&directory) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.contains(".rtsr.partial"))
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let completed = Self::recorded(&directory)
            .into_iter()
            .map(|(ordinal, _)| ordinal)
            .max()
            .unwrap_or(0);
        Self {
            directory,
            interval,
            completed,
        }
    }

    fn recorded(directory: &std::path::Path) -> Vec<(usize, std::path::PathBuf)> {
        std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let ordinal = path
                    .file_name()?
                    .to_str()?
                    .strip_prefix("attempt-")?
                    .strip_suffix(".rtsr")?
                    .parse()
                    .ok()?;
                Some((ordinal, path))
            })
            .collect()
    }

    fn prune(&self) {
        const LIMIT: usize = 400;
        if self.interval != 1 || self.completed <= LIMIT {
            return;
        }
        let mut files = Self::recorded(&self.directory);
        files.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        let excess = files.len().saturating_sub(LIMIT);
        for (_, path) in files
            .into_iter()
            .filter(|(ordinal, _)| *ordinal != 1)
            .take(excess)
        {
            let _ = std::fs::remove_file(path);
        }
    }

    fn recording(&self, ordinal: usize) -> Option<std::path::PathBuf> {
        (ordinal == 1 || ordinal % self.interval == 0)
            .then(|| self.directory.join(format!("attempt-{ordinal:08}.rtsr")))
    }
}

enum TrainReport<'a> {
    Planned(usize),
    Match { arena: &'a str, opponent: usize, allied: bool, result: &'a MatchOutcome, sample: Option<usize> },
    Live {
        arena: &'a str, opponent: usize, allied: bool, ordinal: usize, tick: u32,
        end_hash: Option<u64>, progress: MatchOutcome,
    },
}

enum TrainUpdate {
    Finished(MatchOutcome, Option<usize>),
    Tick(u32, Option<u64>, MatchOutcome),
}

type MatchReporter<'a> = dyn FnMut(TrainReport<'_>) + 'a;

fn eval_candidate_train(
    arenas: &[SkirmishArena],
    cand: Arc<Tuning>,
    opponents: &[Arc<Tuning>],
    mut watch: Option<&mut AttemptWatch>,
    live: bool,
    trace: Option<&mut MatchReporter<'_>>,
) -> (f64, f64) {
    let train_arenas = arenas.iter().filter(|a| a.split == Split::Train);
    let mut jobs = Vec::new();
    for (ai, arena) in train_arenas.enumerate() {
        for (oi, opp) in opponents.iter().enumerate() {
            // Symmetric side-swap against primary opponent (Rules); alternating side against HOF pool for speed!
            if oi == 0 {
                jobs.push((arena, opp, oi, true));
                jobs.push((arena, opp, oi, false));
            } else {
                let side = (ai + oi) % 2 == 0;
                jobs.push((arena, opp, oi, side));
            }
        }
    }
    let base_completed = watch.as_ref().map_or(0, |watch| watch.completed);
    let live_index = watch.as_ref().filter(|_| live).and_then(|watch| {
        (0..jobs.len()).find(|index| watch.recording(base_completed + index + 1).is_some())
    });
    let evaluate = |index, channel: Option<&std::sync::mpsc::Sender<(usize, TrainUpdate)>>| {
        let (arena, opp, _, side) = jobs[index];
        let ordinal = base_completed + index + 1;
        let recording = watch.as_ref().and_then(|watch| watch.recording(ordinal));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(path) = &recording {
                let mut progress = |tick, hash, status| {
                    if let Some(channel) = channel {
                        let _ = channel.send((index, TrainUpdate::Tick(tick, hash, status)));
                    }
                };
                let progress = (live_index == Some(index) && channel.is_some())
                    .then_some(&mut progress as MatchProgress<'_>);
                benchmark_match(arena, &cand, opp, side, false, Some(path), progress).0
            } else {
                eval_match(arena, cand.clone(), Arc::clone(opp), side)
            }
        }))
        .unwrap_or(MatchOutcome {
            score: -600.0,
            own_alive: 0,
            opp_alive: 3,
            own_armed: 0,
            opp_armed: 0,
            own_dmg_pct: 1.0,
            opp_dmg_pct: 0.0,
            win: -1,
            score_parts: [0.0; 4],
            failed: true,
        });
        let saved = !result.failed && recording.as_ref().is_some_and(|path| path.is_file());
        (result, saved.then_some(ordinal))
    };
    let results: Vec<_> = if let Some(trace) = trace {
        // The pipe is owned by the caller. Workers report completions while it
        // publishes the ordered prefix, keeping score and replay order stable.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let next = AtomicUsize::new(0);
        rayon::in_place_scope(|scope| {
            let (finished, completions) = std::sync::mpsc::channel();
            let count = jobs.len();
            trace(TrainReport::Planned(count));
            let next = &next;
            for _ in 0..count.min(rayon::current_num_threads()) {
                let finished = finished.clone();
                scope.spawn(move |_| loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    let (result, sample) = evaluate(index, Some(&finished));
                    let _ = finished.send((index, TrainUpdate::Finished(result, sample)));
                });
            }
            drop(finished);
            let mut ready = BTreeMap::new();
            let mut results = Vec::with_capacity(count);
            for (index, update) in completions {
                match update {
                    TrainUpdate::Tick(tick, end_hash, progress) => {
                        let (arena, _, opponent, allied) = jobs[index];
                        trace(TrainReport::Live {
                            arena: &arena.name, opponent, allied, ordinal: base_completed + index + 1,
                            tick, end_hash, progress,
                        });
                        continue;
                    }
                    TrainUpdate::Finished(result, sample) => ready.insert(index, (result, sample)),
                };
                while let Some((result, sample)) = ready.remove(&results.len()) {
                    let (arena, _, opponent, side) = jobs[results.len()];
                    trace(TrainReport::Match { arena: &arena.name, opponent, allied: side, result: &result, sample });
                    results.push((result, sample));
                }
            }
            results
        })
    } else {
        (0..jobs.len()).into_par_iter().map(|index| evaluate(index, None)).collect()
    };
    if let Some(watch) = &mut watch {
        watch.completed += jobs.len();
        watch.prune();
    }
    let n = results.len().max(1) as f64;
    let mean_score = results.iter().map(|(result, _)| result.score).sum::<f64>() / n;
    let win_rate = results
        .iter()
        .map(|(result, _)| match result.win {
            1 => 1.0,
            0 => 0.5,
            _ => 0.0,
        })
        .sum::<f64>()
        / n;
    (mean_score, win_rate)
}

fn run_benchmark(arenas: &[SkirmishArena], ml_path: &str, csv_path: &str, opening_gate: bool) {
    let ml_src = fs::read_to_string(ml_path).expect("read ml ron");
    let ml = Arc::new(Tuning::from_ron(&ml_src).expect("parse ml ron"));
    let rules = Arc::new(Tuning::disabled_zero());

    let mut csv = String::from(BATTLE_RESULT_HEADER);
    println!(
        "{:<30} | {:<7} | {:<7} | alive ml:ru | dmg%  ml : ru  | res  | score",
        "arena", "split", "side"
    );

    let mut train_scores = Vec::new();
    let mut hold_scores = Vec::new();
    let mut total_wins = 0;
    let mut total_draws = 0;
    let mut total_losses = 0;

    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, "Allied", true), (arena, "Enemy", false)])
        .collect();
    let replay_dir = std::env::var_os("RTS_ML_REPLAY_DIR").map(std::path::PathBuf::from);
    let replay_arena = replay_dir.as_ref().and_then(|directory| {
        arenas.iter().find(|arena| arena.split == Split::Holdout).map(|arena| (directory, arena))
    });
    let all_replays = std::env::var_os("RTS_ML_REPLAY_ALL_DIR").map(std::path::PathBuf::from);
    let results: Vec<_> = jobs
        .par_iter()
        .map(|(arena, side, allied)| {
            let path = if let Some(directory) = all_replays.as_ref().filter(|_| arena.split == Split::Holdout) {
                assert!(arena.name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
                        "invalid held-out arena name for replay");
                Some(directory.join(format!("{}-{side}.rtsr", arena.name)))
            } else {
                replay_arena.filter(|(_, selected)| std::ptr::eq(*selected, *arena))
                    .map(|(directory, _)| directory.join(format!("{side}.rtsr")))
            };
            benchmark_match(arena, &ml, &rules, *allied, opening_gate, path.as_deref(), None)
        })
        .collect();

    if opening_gate {
        let standard = results.iter().filter(|(_, rules)| *rules).count();
        println!("OPENING_POLICY rules={standard} learned={}", results.len() - standard);
    }
    for ((arena, side_name, _), (out, _)) in jobs.into_iter().zip(results) {
        assert!(!out.failed, "Battle benchmark rollout failed for {}/{side_name}", arena.name);
        let sp = match arena.split {
            Split::Train => "TRAIN",
            Split::Holdout => "HOLDOUT",
        };
        match out.win {
            1 => total_wins += 1,
            0 => total_draws += 1,
            _ => total_losses += 1,
        }
        if arena.split == Split::Train {
            train_scores.push(out.score);
        } else {
            hold_scores.push(out.score);
        }
        let res_str = match out.win {
            1 => "WIN ",
            0 => "DRAW",
            _ => "LOSS",
        };
        println!(
            "{:<30} | {:<7} | {:<7} |    {:>2} : {:<2}  | {:>5.1}% : {:>5.1}% | {} | {:>+7.1}",
            arena.name,
            sp,
            side_name,
            out.own_alive,
            out.opp_alive,
            out.own_dmg_pct * 100.0,
            out.opp_dmg_pct * 100.0,
            res_str,
            out.score
        );
        append_match_result(&mut csv, &arena.name, sp, side_name, &out);
    }

    let mean = |scores: &[f64]| {
        if scores.is_empty() {
            "n/a".to_owned()
        } else {
            format!("{:+.1}", scores.iter().sum::<f64>() / scores.len() as f64)
        }
    };
    let mean_tr = mean(&train_scores);
    let mean_ho = mean(&hold_scores);
    println!(
        "\nSUMMARY ML vs Rules: W/D/L = {total_wins}/{total_draws}/{total_losses} | train_mean={mean_tr} | holdout_mean={mean_ho}"
    );
    if let Some(p) = std::path::Path::new(csv_path).parent() {
        let _ = fs::create_dir_all(p);
    }
    fs::write(csv_path, csv).expect("write benchmark csv");
}

fn append_match_result(csv: &mut String, arena: &str, split: &str, side: &str, out: &MatchOutcome) {
    writeln!(
        csv,
        "{arena},{split},{side},{},{},{:.4},{:.4},{},{:.2},{},{},{:.3},{:.3},{:.3},{:.3}",
        out.own_alive, out.opp_alive, out.own_dmg_pct, out.opp_dmg_pct, out.win, out.score,
        out.own_armed, out.opp_armed, out.score_parts[0], out.score_parts[1],
        out.score_parts[2], out.score_parts[3],
    )
    .unwrap();
}

fn parse_vec(s: &str) -> Vec<i32> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| x.trim().parse::<i32>().expect("int param"))
        .collect()
}

fn procedural_budget(args: &[String], start: usize) -> (u64, usize) {
    let seed = args.get(start).expect("arena seed").parse().expect("u64 seed");
    let variants = args
        .get(start + 1)
        .expect("variants per layout family")
        .parse()
        .expect("integer variants");
    assert!((1..=8).contains(&variants), "variants must be between 1 and 8");
    (seed, variants)
}

fn target_trial_arenas(args: &[String], start: usize) -> (Vec<SkirmishArena>, usize) {
    let mode = args.get(start).map(String::as_str);
    if mode == Some("--lab") {
        let name = args.get(start + 1).expect("laboratory scenario id");
        return (laboratory_arenas(Some(name)), start + 2);
    }
    if mode == Some("--siege-extra") {
        let (seed, variants) = procedural_budget(args, start + 1);
        return (siege_variants(seed, variants), start + 3);
    }
    let (seed, variants) = procedural_budget(args, start);
    (procedural_arenas(seed, variants, Split::Train, Deployment::Close), start + 2)
}

fn inspect_match(args: &[String]) {
    let ml_path = args.get(2).expect("ml ron path");
    let output_path = args.get(3).expect("trace tsv path");
    let arena_name = args.get(4).expect("arena name");
    let allied = match args.get(5).map(String::as_str) {
        Some("Allied") => true,
        Some("Enemy") => false,
        _ => panic!("side must be Allied or Enemy"),
    };
    let arenas = if args.len() > 6 {
        let (seed, variants) = procedural_budget(args, 6);
        let deployment = if arena_name.starts_with("approach_") {
            Deployment::Approach
        } else {
            Deployment::Close
        };
        let mixed = args.get(8).is_some_and(|arg| arg == "--mixed-armies");
        procedural_arenas_with_rosters(seed, variants, Split::Holdout, deployment, None, mixed)
    } else if arena_name.starts_with("ai-") {
        laboratory_arenas(Some(arena_name))
    } else {
        build_arenas()
    };
    let arena = arenas
        .iter()
        .find(|arena| &arena.name == arena_name)
        .expect("arena in declared set");
    let ml = Tuning::from_ron(&fs::read_to_string(ml_path).expect("read ml ron"))
        .expect("parse ml ron");
    let mut trace = String::from(
        "tick\tcontroller\tactor\tkind\treason\ttarget\taccepted_order\tdistance_ratio\tblock_excess\tflank_score\tactor_shield\ttarget_shield\texposed_alternatives\tkite_score\tcan_fire_again_at\n",
    );
    let mut observer = |range: &BlastRange, frame: &DecisionFrame| {
        for (is_allied, side) in [(true, &frame.allied), (false, &frame.enemy)] {
            let controller = if is_allied == allied { "ML" } else { "Rules" };
            for actor in &side.actors {
                let chosen = actor
                    .ranked_target
                    .and_then(|id| actor.candidates.iter().find(|score| score.target == id));
                let model = chosen.and_then(|score| score.model);
                let exposed_alternatives = actor.candidates.iter().filter(|score| {
                    Some(score.target) != actor.ranked_target
                        && score.in_reach
                        && score.model.is_some_and(|candidate| {
                            candidate.inputs[12] > 0
                                && candidate.inputs[22] <= 0
                                && (candidate.los.los_clear
                                    || (range.units[actor.actor].kind.artillery()
                                        && candidate.los.arc_clear))
                        })
                }).count();
                writeln!(
                    trace,
                    "{}\t{controller}\t{}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{}\t{:?}\t{:?}",
                    frame.tick,
                    actor.actor,
                    range.units[actor.actor].kind,
                    actor.reason,
                    actor.ranked_target,
                    actor.accepted_order(),
                    model.map(|m| m.inputs[0]),
                    model.map(|m| m.los.block_excess),
                    model.map(|m| m.outputs[2]),
                    model.map(|m| m.inputs[20]),
                    model.map(|m| m.inputs[22]),
                    exposed_alternatives,
                    model.map(|m| m.outputs[1]),
                    range.battle_reload_until(actor.actor),
                )
                .unwrap();
            }
        }
    };
    let result = simulate_match(
        arena,
        Arc::new(ml),
        Arc::new(Tuning::disabled_zero()),
        allied,
        Some(&mut observer),
    );
    fs::write(output_path, trace).expect("write match trace");
    println!("{} win={} score={:+.3}", arena.name, result.win, result.score);
}

#[derive(Default)]
struct FireCadence {
    gates: [u32; FireGate::COUNT],
    first_shot: Option<u32>,
    shots: u32,
    target_switches: u32,
    cancelled_charges: u32,
    target: Option<usize>,
    charging: bool,
    first_target: Option<usize>,
    first_damage: Option<u32>,
    weapon_lost: Option<u32>,
    destroyed: Option<u32>,
}

fn probe_fire_cadence(args: &[String]) {
    let path = args.get(2).expect("model ron path");
    let output = args.get(3).expect("fire cadence report path");
    let full_report = args.get(7).filter(|arg| !arg.starts_with("--"));
    let flags = args.get(7 + usize::from(full_report.is_some())..).unwrap_or_default();
    let family = flags.windows(2)
        .find(|pair| pair[0] == "--family")
        .map(|pair| pair[1].as_str());
    let mixed = flags.iter().any(|arg| arg == "--mixed-armies");
    let life = flags.iter().any(|arg| arg == "--fire-life");
    let cadence_ticks = flags
        .windows(2)
        .find(|pair| pair[0] == "--fire-ticks")
        .map_or(140, |pair| {
            pair[1].parse::<u32>().expect("positive fire trace duration")
        });
    assert!(cadence_ticks > 0, "positive fire trace duration");
    let opponent_label = if flags.iter().any(|arg| arg == "--opponent-model") {
        "opponent"
    } else {
        "rules"
    };
    let (seed, variants) = procedural_budget(args, 4);
    let deployment = match args.get(6).map(String::as_str) {
        Some("close") => Deployment::Close,
        Some("approach") => Deployment::Approach,
        _ => panic!("fire cadence deployment must be close or approach"),
    };
    let model = Arc::new(Tuning::from_ron(&fs::read_to_string(path).expect("read model"))
        .expect("parse model"));
    let opponent = formation::opponent_model(flags);
    let arenas = procedural_arenas_with_rosters(
        seed, variants, Split::Holdout, deployment, family, mixed,
    );
    let jobs: Vec<_> = arenas.iter().flat_map(|arena| [(arena, true), (arena, false)]).collect();
    let rows: Vec<_> = jobs.par_iter().map(|(arena, allied)| {
        let mut range = restore_match(arena, Arc::clone(&model), Arc::clone(&opponent), *allied);
        let roster: Vec<_> = range.units.iter().enumerate()
            .filter(|(_, unit)| unit.status.alive && unit.status.weapon)
            .map(|(id, unit)| (id, unit.kind, range.allied(id) == *allied, unit.removed.len()))
            .collect();
        let mut cadence: Vec<_> = roster.iter().map(|_| FireCadence::default()).collect();
        range.battle.trace_fire(true);
        let mut control = |range: &mut BlastRange| {
            if range.tick == cadence_ticks {
                range.battle.trace_fire(false);
            }
        };
        let mut read_step = |range: &BlastRange| {
            if range.tick > cadence_ticks {
                return;
            }
            let tick = range.tick.saturating_sub(1);
            for ((id, _, _, initial_damage), summary) in roster.iter().zip(&mut cadence) {
                let id = *id;
                let actor = &range.battle.actors[id];
                if actor.fired > summary.shots {
                    if summary.first_shot.is_none() {
                        summary.first_shot = Some(tick);
                        summary.first_target = actor.target;
                    }
                } else if summary.charging && range.battle_charge(id).is_none() {
                    summary.cancelled_charges += 1;
                }
                if summary.target.is_some() && actor.target.is_some() && summary.target != actor.target {
                    summary.target_switches += 1;
                }
                summary.shots = actor.fired;
                summary.target = actor.target;
                summary.charging = range.battle_charge(id).is_some();
                if let Some(gate) = range.battle.fire_gate(id) {
                    summary.gates[gate as usize] += 1;
                }
                if life {
                    let unit = &range.units[id];
                    if unit.removed.len() > *initial_damage {
                        summary.first_damage.get_or_insert(tick);
                    }
                    if !unit.status.alive || !unit.status.weapon {
                        summary.weapon_lost.get_or_insert(tick);
                    }
                    if !unit.status.alive {
                        summary.destroyed.get_or_insert(tick);
                    }
                }
            }
        };
        let ticks = if full_report.is_some() {
            arena.ticks
        } else {
            arena.ticks.min(cadence_ticks)
        };
        let result = simulate_controlled_match(range, ticks, *allied, None, Some(&mut control), Some(&mut read_step));
        let mut text = String::new();
        let side = if *allied { "Allied" } else { "Enemy" };
        for ((id, kind, candidate, _), summary) in roster.into_iter().zip(cadence) {
            let first = summary.first_shot.map(|tick| tick.to_string()).unwrap_or_default();
            let role = if candidate { "candidate" } else { opponent_label };
            write!(text, "{},{side},{role},{id},{kind:?},{first},{},{},{},{}",
                arena.name, summary.shots, summary.target_switches, summary.cancelled_charges, result.win).unwrap();
            for count in summary.gates {
                write!(text, ",{count}").unwrap();
            }
            if life {
                write!(text, ",{}", summary.first_target.map(|id| id.to_string()).unwrap_or_default()).unwrap();
                for event in [summary.first_damage, summary.weapon_lost, summary.destroyed] {
                    write!(text, ",{}", event.map(|tick| tick.to_string()).unwrap_or_default()).unwrap();
                }
            }
            text.push('\n');
        }
        let mut match_row = String::new();
        if full_report.is_some() {
            append_match_result(&mut match_row, &arena.name, "HOLDOUT", side, &result);
        }
        (text, match_row)
    }).collect();
    let mut report = String::from("arena,side,controller,actor,kind,first_shot,shots,target_switches,cancelled_charges,win");
    for column in FireGate::NAMES {
        write!(report, ",{column}").unwrap();
    }
    if life {
        report.push_str(",first_target,first_damage,first_weapon_loss,first_destroyed");
    }
    report.push('\n');
    let mut full = String::from(BATTLE_RESULT_HEADER);
    for (row, match_row) in rows {
        report.push_str(&row);
        full.push_str(&match_row);
    }
    fs::write(output, report).expect("write fire cadence CSV");
    if let Some(path) = full_report {
        fs::write(path, full).expect("write fire cadence match report");
    }
    println!("Recorded the first 140 ticks of {} mirrored matches", jobs.len());
}

fn write_target_pairs(output: &mut String, frame: &DecisionFrame, arena: &str, allied: bool) {
    let side = if allied { &frame.allied } else { &frame.enemy };
    let side_name = if allied { "Allied" } else { "Enemy" };
    for actor in &side.actors {
        let Some(AiOrder::Attack(selected)) = actor.accepted_order() else {
            continue;
        };
        let Some(chosen) = actor.candidates.iter().find(|score| score.target == selected) else {
            continue;
        };
        let Some(model) = chosen.model else {
            continue;
        };
        for alternative in actor.candidates.iter().filter(|score| {
            score.target != selected && score.in_reach == chosen.in_reach
        }) {
            let Some(other) = alternative.model else {
                continue;
            };
            if other.los.los_clear != model.los.los_clear || other.los.arc_clear != model.los.arc_clear {
                continue;
            }
            writeln!(
                output,
                "{arena}\t{side_name}\t{}\t{}\t{selected}\t{}\t{:?}\t{:?}",
                frame.tick, actor.actor, alternative.target, model.inputs, other.inputs,
            )
            .unwrap();
        }
    }
}

fn export_target_pairs(args: &[String]) {
    let ml_path = args.get(2).expect("teacher ron path");
    let output_path = args.get(3).expect("target pairs tsv path");
    let (seed, variants) = procedural_budget(args, 4);
    let mut arenas = build_arenas();
    arenas.retain(|arena| arena.split == Split::Train);
    arenas.extend(procedural_arenas(seed, variants, Split::Train, Deployment::Close));
    let teacher = Arc::new(
        Tuning::from_ron(&fs::read_to_string(ml_path).expect("read teacher ron"))
            .expect("parse teacher ron"),
    );
    assert!(teacher.is_active(), "target pairs require an ML teacher");
    let rules = Arc::new(Tuning::disabled_zero());
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let matches: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            let mut rows = String::new();
            let mut observer = |_: &BlastRange, frame: &DecisionFrame| {
                write_target_pairs(&mut rows, frame, &arena.name, *allied);
            };
            let result = simulate_match(arena, teacher.clone(), rules.clone(), *allied, Some(&mut observer));
            (result.win, rows)
        })
        .collect();
    let mut output = format!("{TARGET_PAIR_HEADER}\n");
    let mut wins = 0;
    let mut pairs = 0;
    for (win, rows) in matches {
        if win > 0 {
            wins += 1;
            pairs += rows.lines().count();
            output.push_str(&rows);
        }
    }
    assert!(pairs > 0, "teacher produced no winning target pairs");
    fs::write(output_path, output).expect("write training target pairs");
    println!("Exported {pairs} target pairs from {wins}/{} winning matches", jobs.len());
}

fn opening_score(
    arena: &SkirmishArena,
    policy: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    decision_tick: u32,
    plan: Vec<Decision>,
    ticks: u32,
) -> Option<MatchOutcome> {
    let mut range = restore_match(arena, Arc::clone(policy), Arc::clone(rules), false);
    let required_orders: Vec<_> = plan
        .iter()
        .filter(|decision| {
            matches!(decision.order, AiOrder::Attack(_))
                || (policy.is_active() && matches!(decision.order, AiOrder::Move(_)))
        })
        .copied()
        .collect();
    range
        .submit_enemy_ai_plan(decision_tick, plan)
        .expect("submit counterfactual opening");
    let mut accepted = false;
    let mut observe = |_: &BlastRange, frame: &DecisionFrame| {
        if frame.tick == decision_tick {
            accepted = required_orders.iter().all(|decision| {
                frame.enemy.actors.iter().any(|actor| {
                    actor.actor == decision.actor
                        && actor.external.is_some_and(|attempt| {
                            attempt.order == decision.order && attempt.outcome.accepted()
                        })
                })
            });
        }
    };
    let outcome = simulate_restored_match(range, ticks, false, Some(&mut observe));
    accepted.then_some(outcome)
}

fn state_at_decision(
    arena: &SkirmishArena,
    policy: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    decision_tick: u32,
) -> Option<BlastRange> {
    if decision_tick >= arena.ticks {
        return None;
    }
    let mut range = restore_match(arena, Arc::clone(policy), Arc::clone(rules), false);
    for _ in range.tick..decision_tick {
        range.step();
    }
    range
        .enemy_ai_observation()
        .filter(|obs| obs.observed_tick == decision_tick && obs.decision_tick == decision_tick)
        .map(|_| range)
}

fn arena_tail(arena: &SkirmishArena, range: &BlastRange, tick: u32) -> SkirmishArena {
    SkirmishArena {
        name: arena.name.clone(),
        split: arena.split,
        snapshot: range.snapshot(),
        ticks: arena.ticks - tick,
    }
}

fn complete_enemy_plan(observation: &Observation, decisions: &[Decision]) -> Vec<Decision> {
    observation
        .units
        .iter()
        .filter(|unit| !unit.allied && unit.alive)
        .map(|unit| {
            decisions
                .iter()
                .find(|decision| decision.actor == unit.id)
                .copied()
                .unwrap_or(Decision { actor: unit.id, order: AiOrder::Hold })
        })
        .collect()
}

fn opening_pairs(
    arena: &SkirmishArena,
    policy: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    full_match: bool,
    decision_tick: u32,
) -> (String, usize) {
    let mut output = String::new();
    let Some(range) = state_at_decision(arena, policy, rules, decision_tick) else {
        return (output, 0);
    };
    let observation = range.enemy_ai_observation().expect("scheduled tactical observation");
    let plan = if policy.is_active() {
        let ranked = decide_tactical_ml(
            &range, range.enemy_ai_tuning(), range.enemy_ai_radii(), &observation, false, policy,
        );
        complete_enemy_plan(&observation, &ranked)
    } else {
        Rules {
            tuning: range.enemy_ai_tuning(),
            radii: range.enemy_ai_radii(),
            controlled_allied: false,
        }
        .whole_plan(&observation)
    };
    let later_state = (decision_tick > 0).then(|| arena_tail(arena, &range, decision_tick));
    let arena = later_state.as_ref().unwrap_or(arena);
    let ticks = if full_match { arena.ticks } else { arena.ticks.min(160) };
    let Some(baseline) =
        opening_score(arena, policy, rules, observation.decision_tick, plan.clone(), ticks)
    else {
        return (output, 0);
    };
    let mut compared = 0;
    let own_base = observation
        .units
        .iter()
        .find(|unit| !unit.allied && unit.alive && unit.kind == RangeUnitKind::Commander)
        .map(|unit| unit.position);
    let radii = range.enemy_ai_radii();
    let ground = |unit: &UnitObservation| {
        let y = range.units[unit.id].motion.pos[1].to_int_trunc();
        ground_top_near(&range.world, unit.position[0], unit.position[1], y)
    };
    for (index, decision) in plan.iter().enumerate() {
        let AiOrder::Attack(target_id) = decision.order else {
            continue;
        };
        let actor = &observation.units[decision.actor];
        let target = &observation.units[target_id];
        if !target.armed || !actor.in_weapon_reach(target) {
            continue;
        }
        let actor_y = ground(actor);
        let los_to = |unit: &UnitObservation| {
            terrain_los_features(
                &range.world, actor.position, actor_y, unit.position, ground(unit),
            )
        };
        let local = |allied| {
            observation
                .units
                .iter()
                .filter(|unit| {
                    unit.allied == allied
                        && unit.alive
                        && (unit.allied || unit.armed)
                        && dist_euclid(actor.position, unit.position) <= 900
                })
                .count()
        };
        let (local_allies, local_enemies) = (local(false), local(true));
        let features = |unit: &UnitObservation, los| {
            let focus = plan
                .iter()
                .enumerate()
                .filter(|(other_index, other_order)| {
                    if *other_index == index {
                        return false;
                    }
                    let other = &observation.units[other_order.actor];
                    let position = other.position;
                    let distance = (i64::from(actor.position[0]) - i64::from(position[0])).abs()
                        + (i64::from(actor.position[1]) - i64::from(position[1])).abs();
                    let target = if *other_index < index {
                        matches!(other_order.order, AiOrder::Attack(id) if id == unit.id)
                    } else {
                        other.ordered_target == Some(unit.id)
                    };
                    range.enemy_ai_tuning().focus_fire
                        && target
                        && distance <= i64::from(radii.support)
                })
                .count();
            build_target_features(
                &range, actor, unit, los, focus, local_allies, local_enemies, own_base, radii.defend,
            )
        };
        let target_los = los_to(target);
        for alternative in observation.units.iter().filter(|unit| {
            unit.allied
                && unit.alive
                && unit.armed
                && unit.id != target_id
                && actor.in_weapon_reach(unit)
        }) {
            let alternative_los = los_to(alternative);
            if (alternative_los.los_clear, alternative_los.arc_clear)
                != (target_los.los_clear, target_los.arc_clear)
            {
                continue;
            }
            let mut varied = plan.clone();
            varied[index].order = AiOrder::Attack(alternative.id);
            let Some(outcome) =
                opening_score(arena, policy, rules, observation.decision_tick, varied, ticks)
            else {
                continue;
            };
            compared += 1;
            let gain = if full_match {
                if outcome.win == baseline.win {
                    continue;
                }
                f64::from(outcome.win - baseline.win)
            } else {
                let delta = outcome.score - baseline.score;
                if delta.abs() < 25.0 {
                    continue;
                }
                delta
            };
            let mut preferred = (target_id, features(target, target_los));
            let mut rejected = (alternative.id, features(alternative, alternative_los));
            if gain > 0.0 {
                std::mem::swap(&mut preferred, &mut rejected);
            }
            writeln!(
                output,
                "{}\tEnemy\t{}\t{}\t{}\t{}\t{:?}\t{:?}",
                arena.name, observation.decision_tick, actor.id,
                preferred.0, rejected.0, preferred.1, rejected.1,
            )
            .unwrap();
        }
    }
    (output, compared)
}

fn export_target_counterfactuals(args: &[String]) {
    let output_path = args.get(2).expect("counterfactual TSV path");
    let (arenas, options_start) = target_trial_arenas(args, 3);
    assert!(!arenas.is_empty(), "no matching counterfactual scenarios");
    let mut full_match = false;
    let mut decision_tick = 0;
    let mut on_policy_path = None;
    let mut flags = args[options_start..].iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--full-match" => full_match = true,
            "--at-tick" => {
                decision_tick = flags.next().expect("decision tick").parse().expect("integer tick")
            }
            "--on-policy" => on_policy_path = Some(flags.next().expect("on-policy model path")),
            _ => panic!("unknown counterfactual option {flag}"),
        }
    }
    let rules = Arc::new(Tuning::disabled_zero());
    let policy = on_policy_path.map_or_else(
        || Arc::clone(&rules),
        |path| {
            let tuning = Tuning::from_ron(&fs::read_to_string(path).expect("read on-policy model"))
                .expect("parse on-policy model");
            assert!(tuning.is_active(), "active ML required for on-policy trials");
            Arc::new(tuning)
        },
    );
    let pairs: Vec<_> = arenas
        .par_iter()
        .map(|arena| opening_pairs(arena, &policy, &rules, full_match, decision_tick))
        .collect();
    let mut output = format!("{TARGET_PAIR_HEADER}\n");
    let mut kept = 0;
    let mut compared = 0;
    for (rows, count) in pairs {
        kept += rows.lines().count();
        compared += count;
        output.push_str(&rows);
    }
    assert!(kept > 0, "no accepted opening counterfactual met the preference threshold");
    fs::write(output_path, output).expect("write opening target pairs");
    println!("Exported {kept}/{compared} opening comparisons on {} maps", arenas.len());
}

fn replay_opening_ranks(args: &[String]) {
    let model_path = args.get(2).expect("model ron path");
    let pairs_path = args.get(3).expect("opening pair TSV path");
    let output_path = args.get(4).expect("rank TSV path");
    let (arenas, options_start) = target_trial_arenas(args, 5);
    let on_policy = args.get(options_start).is_some_and(|flag| flag == "--on-policy");
    assert!(
        args.len() == options_start || (args.len() == options_start + 1 && on_policy),
        "expected optional --on-policy"
    );
    assert!(!arenas.is_empty(), "no matching rank replay scenarios");
    let text = fs::read_to_string(pairs_path).expect("read opening pairs");
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(TARGET_PAIR_HEADER), "opening pair TSV header");
    let labels: Vec<(&str, u32, usize, usize, usize)> = lines
        .enumerate()
        .map(|(index, line)| {
            let fields: Vec<_> = line.split('\t').collect();
            let [arena, "Enemy", tick, actor, chosen, alternative, _, _] = fields.as_slice() else {
                panic!("invalid opening pair on line {}", index + 2);
            };
            (
                *arena,
                tick.parse().expect("pair decision tick"),
                actor.parse().expect("pair actor id"),
                chosen.parse().expect("chosen target id"),
                alternative.parse().expect("alternative target id"),
            )
        })
        .collect();
    let states: BTreeSet<_> = labels.iter().map(|&(arena, tick, ..)| (arena, tick)).collect();
    let arenas: BTreeMap<_, _> = arenas.iter().map(|arena| (arena.name.as_str(), arena)).collect();
    let model = Arc::new(
        Tuning::from_ron(&fs::read_to_string(model_path).expect("read model ron"))
            .expect("parse model ron"),
    );
    assert!(model.is_active(), "active ML required for opening rank traces");
    let rules = Arc::new(Tuning::disabled_zero());
    let history = if on_policy { &model } else { &rules };
    let traces: BTreeMap<_, _> = states
        .into_par_iter()
        .map(|(arena, tick)| {
            let mut range = state_at_decision(arenas[arena], history, &rules, tick)
                .expect("recorded decision tick in the seeded arena");
            let switch_margin = i64::from(range.enemy_ai_tuning().switch_margin);
            range.set_battle_ai_ml_overrides(Some(Arc::clone(&rules)), Some(Arc::clone(&model)));
            range.enable_battle_ai_trace();
            range.step();
            let frame = range.battle_ai_trace().expect("decision frame");
            assert_eq!(frame.tick, tick);
            ((arena, tick), (switch_margin, frame.enemy.actors.clone()))
        })
        .collect();
    let mut output = format!("{TARGET_PAIR_HEADER}\tchosen_base_cost\talternative_base_cost\n");
    let mut kept = 0;
    for (arena, tick, actor, chosen, alternative) in labels {
        let (switch_margin, actors) = &traces[&(arena, tick)];
        let Some(decision) = actors.iter().find(|decision| decision.actor == actor) else {
            continue;
        };
        let candidate = |id| {
            decision
                .candidates
                .iter()
                .find(|target| target.target == id)
                .and_then(|target| target.model.map(|trace| (target, trace)))
        };
        let (Some((first, first_trace)), Some((second, second_trace))) =
            (candidate(chosen), candidate(alternative))
        else {
            continue;
        };
        if first.priority_group != second.priority_group
            || first.in_reach != second.in_reach
            || first_trace.los.los_clear != second_trace.los.los_clear
            || first_trace.los.arc_clear != second_trace.los.arc_clear
        {
            continue;
        }
        let base_cost = |target, cost, model_delta| {
            let retained_credit = if decision.previous == Some(target) {
                *switch_margin
            } else {
                0
            };
            cost - model_delta - retained_credit
        };
        writeln!(
            output,
            "{arena}\tEnemy\t{tick}\t{actor}\t{chosen}\t{alternative}\t{:?}\t{:?}\t{}\t{}",
            first_trace.inputs,
            second_trace.inputs,
            base_cost(first.target, first.cost, first_trace.cost_delta),
            base_cost(second.target, second.cost, second_trace.cost_delta),
        )
        .unwrap();
        kept += 1;
    }
    assert!(kept > 0, "no labeled openings reached the same engine ranking group");
    fs::write(output_path, output).expect("write ranked opening pairs");
    println!("Exported {kept} opening pairs with engine costs");
}

fn squad_target_trials(arena: &SkirmishArena, rules: &Arc<Tuning>, tick: u32) -> String {
    let mut output = String::new();
    let Some(range) = state_at_decision(arena, rules, rules, tick) else {
        return output;
    };
    let observation = range.enemy_ai_observation().expect("scheduled tactical observation");
    let plan = Rules {
        tuning: range.enemy_ai_tuning(),
        radii: range.enemy_ai_radii(),
        controlled_allied: false,
    }
    .whole_plan(&observation);
    let later_state = (tick > 0).then(|| arena_tail(arena, &range, tick));
    let arena = later_state.as_ref().unwrap_or(arena);
    let Some(baseline) = opening_score(arena, rules, rules, tick, plan.clone(), arena.ticks) else {
        return output;
    };
    let ground = |unit: &UnitObservation| {
        let y = range.units[unit.id].motion.pos[1].to_int_trunc();
        ground_top_near(&range.world, unit.position[0], unit.position[1], y)
    };
    for target in observation.units.iter().filter(|unit| unit.allied && unit.alive && unit.armed) {
        let mut varied = plan.clone();
        let target_y = ground(target);
        let mut changed = 0;
        let mut current_focus = 0;
        let mut ready_before = 0;
        let mut distance_before = 0;
        let mut distance_after = 0;
        let mut attackers_in_danger = 0;
        let mut attacker_health = 0;
        let mut target_features = [0; TGT_IN];
        for decision in &mut varied {
            let AiOrder::Attack(current) = decision.order else {
                continue;
            };
            let actor = &observation.units[decision.actor];
            if target.id == current {
                current_focus += 1;
                continue;
            }
            if !actor.in_weapon_reach(target) {
                continue;
            }
            let los = terrain_los_features(
                &range.world, actor.position, ground(actor), target.position, target_y,
            );
            if los.los_clear || (actor.kind.artillery() && los.arc_clear) {
                let old = &observation.units[current];
                let old_los = terrain_los_features(
                    &range.world, actor.position, ground(actor), old.position, ground(old),
                );
                let old_range = i64::from(actor.attack_ranges[old.kind.index()].max(1));
                let new_range = i64::from(actor.attack_ranges[target.kind.index()].max(1));
                ready_before += u8::from(actor.in_weapon_reach(old)
                    && (old_los.los_clear || (actor.kind.artillery() && old_los.arc_clear)));
                distance_before += (dist_euclid(actor.position, old.position) * 64 / old_range).min(127);
                distance_after += (dist_euclid(actor.position, target.position) * 64 / new_range).min(127);
                attackers_in_danger += u8::from(target.in_weapon_reach(actor));
                target_features = build_target_features(
                    &range, actor, target, los, 0, 0, 0, None, 0,
                );
                attacker_health += i64::from(target_features[16]);
                decision.order = AiOrder::Attack(target.id);
                changed += 1;
            }
        }
        if changed < 2 {
            continue;
        }
        let Some(trial) = opening_score(arena, rules, rules, tick, varied, arena.ticks) else {
            continue;
        };
        writeln!(
            output,
            "{},{tick},{},{changed},{},{},{:.3},{:.3},{current_focus},{ready_before},{distance_before},{distance_after},{attackers_in_danger},{attacker_health},{},{},{}",
            arena.name, target.id, baseline.win, trial.win, baseline.score, trial.score,
            target_features[10], target_features[14], target_features[22],
        )
        .unwrap();
    }
    output
}

fn probe_squad_targets(args: &[String]) {
    let output_path = args.get(2).expect("squad trial CSV path");
    let (seed, variants) = procedural_budget(args, 3);
    let tick = args.get(5).expect("decision tick").parse().expect("integer tick");
    let arenas = procedural_arenas(seed, variants, Split::Train, Deployment::Close);
    let rules = Arc::new(Tuning::disabled_zero());
    let trials: Vec<_> = arenas
        .par_iter()
        .map(|arena| squad_target_trials(arena, &rules, tick))
        .collect();
    let mut output = String::from(
        "arena,tick,target,changed,baseline_win,trial_win,baseline_score,trial_score,current_focus,ready_before,distance_before,distance_after,attackers_in_danger,attacker_health,target_damage,target_value,target_shield\n",
    );
    let measured: usize = trials.iter().map(|trial| trial.lines().count()).sum();
    assert!(measured > 0, "no coordinated target assignments were accepted");
    for result in trials {
        output.push_str(&result);
    }
    fs::write(output_path, output).expect("write squad target trials");
    println!("Measured {measured} coordinated plans on {} maps", arenas.len());
}

struct ManeuverTrial {
    tick: u32,
    actor: usize,
    target: usize,
    channel: usize,
    shield_exit: bool,
    network_output: i8,
    destination: [i32; 2],
    features: [i8; TGT_IN],
    decisions: Vec<Decision>,
}

fn maneuver_trials(arena: &SkirmishArena, model: &Arc<Tuning>, rules: &Arc<Tuning>) -> String {
    let mut trials = Vec::new();
    let mut seen = [false; 4];
    let mut inspect = |range: &BlastRange, frame: &DecisionFrame| {
        for actor in &frame.enemy.actors {
            let channel = match actor.reason {
                Reason::Kite => 1,
                Reason::Flank => 2,
                Reason::Cover => 3,
                _ => continue,
            };
            let (Some(AiOrder::Move(destination)), Some(target)) =
                (actor.accepted_order(), actor.ranked_target)
            else {
                continue;
            };
            let Some(candidate) = actor
                .candidates
                .iter()
                .find(|candidate| candidate.target == target)
                .and_then(|candidate| candidate.model)
            else {
                continue;
            };
            let unit = &range.units[actor.actor];
            let shield_exit = matches!(
                model.version,
                ARTILLERY_SHIELD_EXIT_VERSION | ARTILLERY_STANDOFF_EXIT_VERSION | SALVO_HYBRID_VERSION
            )
                && channel == 2
                && unit.kind.artillery()
                && candidate.inputs[1] > 0
                && candidate.inputs[22] <= 0
                && range.shields.iter().any(|shield| {
                    if !shield.standing() {
                        return false;
                    }
                    let center = [shield.at[0], shield.at[2]];
                    let origin = [unit.motion.pos[0].to_int_trunc(), unit.motion.pos[2].to_int_trunc()];
                    dist_euclid(origin, center) <= i64::from(shield.radius)
                        && dist_euclid(destination, center) > i64::from(shield.radius + 12)
                });
            let slot = if shield_exit { 3 } else { channel - 1 };
            if seen[slot] {
                continue;
            }
            seen[slot] = true;
            let decisions = frame
                .enemy
                .actors
                .iter()
                .filter_map(|actor| actor.accepted_order().map(|order| Decision { actor: actor.actor, order }))
                .collect();
            trials.push(ManeuverTrial {
                tick: frame.tick, actor: actor.actor, target, channel, destination,
                shield_exit, network_output: candidate.outputs[channel],
                features: candidate.inputs, decisions,
            });
        }
    };
    simulate_match(arena, Arc::clone(model), Arc::clone(rules), false, Some(&mut inspect));

    let mut output = String::new();
    for trial in trials {
        let Some(range) = state_at_decision(arena, model, rules, trial.tick) else {
            continue;
        };
        let observation = range.enemy_ai_observation().expect("maneuver observation");
        if !observation.units[trial.target].alive {
            continue;
        }
        let plan = complete_enemy_plan(&observation, &trial.decisions);
        let standoff = trial.shield_exit.then(|| {
            artillery_standoff_waypoint(
                &range, &observation, &observation.units[trial.actor], &observation.units[trial.target],
            )
        }).flatten().filter(|&point| point != trial.destination);
        let mut attack_plan = plan.clone();
        let Some(actor) = attack_plan.iter_mut().find(|decision| decision.actor == trial.actor) else {
            continue;
        };
        actor.order = AiOrder::Attack(trial.target);
        let arena = arena_tail(arena, &range, trial.tick);
        let Some(moved) = opening_score(&arena, model, rules, trial.tick, plan.clone(), arena.ticks) else {
            continue;
        };
        let Some(attacked) = opening_score(&arena, model, rules, trial.tick, attack_plan, arena.ticks)
        else {
            continue;
        };
        let standoff_trial = standoff.and_then(|point| {
            let mut varied = plan;
            let actor = varied.iter_mut().find(|decision| decision.actor == trial.actor)?;
            actor.order = AiOrder::Move(point);
            let outcome = opening_score(&arena, model, rules, trial.tick, varied, arena.ticks)?;
            Some(format!("{},{},{},{:.3}", point[0], point[1], outcome.win, outcome.score))
        });
        writeln!(
            output,
            "{},{},{},{},{},{},{},{},{},{:.3},{:.3},\"{:?}\",{},{},{}",
            arena.name, trial.tick, trial.actor, trial.target, trial.channel,
            trial.destination[0], trial.destination[1], moved.win, attacked.win,
            moved.score, attacked.score, trial.features,
            u8::from(trial.shield_exit), trial.network_output,
            standoff_trial.as_deref().unwrap_or(",,,"),
        )
        .unwrap();
    }
    output
}

fn export_maneuver_trials(args: &[String]) {
    let model_path = args.get(2).expect("model ron path");
    let output_path = args.get(3).expect("maneuver trial CSV path");
    let (seed, variants) = procedural_budget(args, 4);
    let deployment = match args.get(6).map(String::as_str) {
        Some("close") => Deployment::Close,
        Some("approach") => Deployment::Approach,
        _ => panic!("maneuver deployment must be close or approach"),
    };
    let model = Arc::new(
        Tuning::from_ron(&fs::read_to_string(model_path).expect("read model ron"))
            .expect("parse model ron"),
    );
    assert!(model.is_active(), "active ML required for maneuver trials");
    let rules = Arc::new(Tuning::disabled_zero());
    let family = args.get(7).map(String::as_str);
    let arenas = procedural_arenas_for(seed, variants, Split::Train, deployment, family);
    assert!(!arenas.is_empty(), "unknown maneuver family");
    let rows: Vec<_> = arenas
        .par_iter()
        .map(|arena| maneuver_trials(arena, &model, &rules))
        .collect();
    let count: usize = rows.iter().map(|row| row.lines().count()).sum();
    assert!(count > 0, "no maneuver trials were accepted");
    let mut output = String::from(
        "arena,tick,actor,target,channel,move_x,move_z,move_win,attack_win,move_score,attack_score,features,shield_exit,network_output,standoff_x,standoff_z,standoff_win,standoff_score\n",
    );
    for row in rows {
        output.push_str(&row);
    }
    fs::write(output_path, output).expect("write maneuver trial CSV");
    println!("Exported {count} accepted movement comparisons on {} maps", arenas.len());
}

struct ContactWaypoint {
    actor: usize,
    target: usize,
    kind: RangeUnitKind,
    step: i32,
    point: [i32; 2],
    reload: u32,
    clear: bool,
    incoming: usize,
    incoming_after: usize,
    auto_switch: bool,
    friendly_gap: i64,
    distance: i64,
    after_distance: i64,
}

const CONTACT_FEATURE_SCALE: i64 = 12_000;
const CONTACT_SCORE_THRESHOLD: i64 = CONTACT_FEATURE_SCALE * 2_000;
const CONTACT_LINEAR_FEATURES: usize = 15;
const CONTACT_INTERACTION_FEATURES: usize =
    CONTACT_LINEAR_FEATURES * (CONTACT_LINEAR_FEATURES + 1) / 2;

impl ContactWaypoint {
    fn features(&self, tick: u32) -> [i64; CONTACT_LINEAR_FEATURES] {
        let kind = [
            RangeUnitKind::Artillery, RangeUnitKind::Commander, RangeUnitKind::Spider,
            RangeUnitKind::Strider, RangeUnitKind::Tank,
        ].map(|kind| i64::from(self.kind == kind) * CONTACT_FEATURE_SCALE);
        [
            CONTACT_FEATURE_SCALE, i64::from(tick.min(80)) * 150, i64::from(self.reload.min(80)) * 150,
            i64::from(self.clear) * CONTACT_FEATURE_SCALE, self.incoming.min(4) as i64 * 3_000,
            self.incoming_after.min(4) as i64 * 3_000, i64::from(self.auto_switch) * CONTACT_FEATURE_SCALE,
            self.friendly_gap.min(400) * 30, self.distance.min(1000) * 12,
            (self.after_distance - self.distance).clamp(-96, 96) * 125,
            kind[0], kind[1], kind[2], kind[3], kind[4],
        ]
    }

    fn score(&self, tick: u32, coefficients: &[i32]) -> i64 {
        let inputs = self.features(tick);
        let linear = inputs.iter().zip(coefficients)
            .map(|(&input, &weight)| input * i64::from(weight))
            .sum::<i64>();
        let interactions = inputs.iter().enumerate().skip(1)
            .flat_map(|(index, &left)| {
                inputs[index..].iter().map(move |&right| left * right / CONTACT_FEATURE_SCALE)
            });
        linear + interactions.zip(&coefficients[CONTACT_LINEAR_FEATURES..])
            .map(|(input, &weight)| input * i64::from(weight)).sum::<i64>()
    }

    fn write_trial(
        &self,
        output: &mut String,
        arena: &str,
        tick: u32,
        baseline: MatchOutcome,
        trial: MatchOutcome,
        side: Option<&str>,
    ) {
        let Self {
            actor, target, kind, step, point, reload, clear, incoming, incoming_after,
            auto_switch, friendly_gap, distance, after_distance,
        } = self;
        write!(output, "{arena},{tick},{actor},{target},{kind:?},{step},{},{},{},{},{:.3},{:.3},{reload},{},{incoming},{incoming_after},{},{friendly_gap},{distance},{after_distance}",
            point[0], point[1], baseline.win, trial.win, baseline.score, trial.score,
            u8::from(*clear), u8::from(*auto_switch)).unwrap();
        if let Some(side) = side {
            write!(output, ",{side}").unwrap();
        }
        output.push('\n');
    }
}

fn contact_waypoints(
    range: &BlastRange,
    observation: &Observation,
    plan: &[Decision],
) -> Vec<ContactWaypoint> {
    contact_waypoints_on_axis(range, observation, plan, false)
}

fn contact_waypoints_on_axis(
    range: &BlastRange,
    observation: &Observation,
    plan: &[Decision],
    along_range: bool,
) -> Vec<ContactWaypoint> {
    let pattern = if along_range { WaypointPattern::Along } else { WaypointPattern::Across };
    contact_waypoints_with_pattern(range, observation, plan, pattern)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaypointPattern {
    Across,
    Along,
    Retreat,
    CoverWithdrawal,
    Disengage,
    Evade,
}

fn approaching_fire_line(
    range: &BlastRange,
    foe: &UnitObservation,
    target: &UnitObservation,
    target_height: i32,
    target_advances: bool,
) -> bool {
    let reach = i64::from(foe.attack_ranges[target.kind.index()]);
    let speed = |unit: &UnitObservation| {
        if unit.can_reposition {
            i64::from(range.units[unit.id].motion.speed.max(0))
        } else {
            0
        }
    };
    let advance = (speed(foe) + i64::from(target_advances) * speed(target))
        * i64::from(range.enemy_ai_tuning().decision_ticks)
        / i64::from(sim_core::TICKS_PER_SECOND);
    if reach <= 0 || dist_euclid(foe.position, target.position) > reach + advance {
        return false;
    }
    let height = range.units[foe.id].motion.pos[1].to_int_trunc();
    let los = terrain_los_features(&range.world, foe.position, height, target.position, target_height);
    los.los_clear || (foe.kind.artillery() && los.arc_clear)
}

fn contact_waypoints_with_pattern(
    range: &BlastRange,
    observation: &Observation,
    plan: &[Decision],
    pattern: WaypointPattern,
) -> Vec<ContactWaypoint> {
    let tick = observation.decision_tick;
    let disengage = matches!(pattern, WaypointPattern::Disengage | WaypointPattern::Evade);
    let retreat = disengage || matches!(
        pattern,
        WaypointPattern::Retreat | WaypointPattern::CoverWithdrawal
    );
    let ground = |unit: &UnitObservation| {
        range.units[unit.id].motion.pos[1].to_int_trunc()
    };
    let mut waypoints = Vec::new();
    for decision in plan {
        let AiOrder::Attack(target_id) = decision.order else {
            continue;
        };
        let actor = &observation.units[decision.actor];
        let target = &observation.units[target_id];
        if !actor.can_reposition || !target.armed
            || (pattern == WaypointPattern::Across && !actor.in_weapon_reach(target))
        {
            continue;
        }
        let reload = range.battle_reload_until(actor.id).unwrap_or(tick).saturating_sub(tick);
        if pattern == WaypointPattern::Retreat && reload < range.enemy_ai_tuning().decision_ticks {
            continue;
        }
        let dx = i64::from(target.position[0]) - i64::from(actor.position[0]);
        let dz = i64::from(target.position[1]) - i64::from(actor.position[1]);
        let distance = (dx * dx + dz * dz).isqrt().max(1);
        let exposure = |at: &UnitObservation, height, target_advances| {
            observation.units.iter().filter(|unit| {
                if unit.allied == at.allied || !unit.alive || !unit.armed {
                    return false;
                }
                if disengage {
                    return approaching_fire_line(range, unit, at, height, target_advances);
                }
                if !unit.in_weapon_reach(at) {
                    return false;
                }
                let los = terrain_los_features(&range.world, unit.position, ground(unit), at.position, height);
                los.los_clear || (unit.kind.artillery() && los.arc_clear)
            }).count()
        };
        let incoming = exposure(actor, ground(actor), true);
        if retreat && incoming == 0 {
            continue;
        }
        let old_los = terrain_los_features(&range.world, actor.position, ground(actor), target.position, ground(target));
        let clear = old_los.los_clear || (actor.kind.artillery() && old_los.arc_clear);
        let probes: &[(i64, i64, i32)] = match pattern {
            WaypointPattern::Across => &[(-dz, dx, 96), (-dz, dx, -96)],
            WaypointPattern::Along => &[(dx, dz, 96), (dx, dz, -96)],
            WaypointPattern::Retreat | WaypointPattern::CoverWithdrawal => &[
                (dx, dz, -96),
                (dx, dz, -144),
                ((dx - dz) * 181 / 256, (dz + dx) * 181 / 256, -96),
                ((dx + dz) * 181 / 256, (dz - dx) * 181 / 256, -96),
            ],
            WaypointPattern::Disengage | WaypointPattern::Evade => &[
                (dx, dz, -112),
                (dx, dz, -176),
                ((dx - dz) * 181 / 256, (dz + dx) * 181 / 256, -160),
                ((dx + dz) * 181 / 256, (dz - dx) * 181 / 256, -160),
                (-dz, dx, -128),
                (-dz, dx, 128),
            ],
        };
        let shields = if disengage {
            range.shields.as_slice()
        } else {
            &[]
        };
        let probes = probes.iter().map(|&(axis_x, axis_z, step)| {
            let point = [
                (i64::from(actor.position[0]) + axis_x * i64::from(step) / distance) as i32,
                (i64::from(actor.position[1]) + axis_z * i64::from(step) / distance) as i32,
            ];
            (point, step)
        });
        let shield_probes = shields.iter().filter(|shield| shield.standing()).filter_map(|shield| {
            let center = [shield.at[0], shield.at[2]];
            let offset = std::array::from_fn::<_, 2, _>(|axis| actor.position[axis] - center[axis]);
            let gap = dist_euclid(actor.position, center).max(1);
            let radius = i64::from(shield.radius / 2);
            let point = std::array::from_fn(|axis| {
                center[axis] + (i64::from(offset[axis]) * radius / gap) as i32
            });
            let travel = dist_euclid(actor.position, point);
            (48..=260).contains(&travel).then_some((point, -(travel as i32)))
        });
        for (point, step) in probes.chain(shield_probes) {
            let interior = (48..observation.size[0] as i32 - 48).contains(&point[0])
                && (48..observation.size[2] as i32 - 48).contains(&point[1]);
            if !interior || observation.units.iter().any(|unit| {
                unit.alive && unit.id != actor.id && dist_euclid(unit.position, point) < 70
            }) {
                continue;
            }
            let height = ground_top_near(&range.world, point[0], point[1], ground(actor));
            let prospective = UnitObservation { position: point, ..*actor };
            if (height - ground(actor)).abs() > 12 || (!retreat && !prospective.in_weapon_reach(target)) {
                continue;
            }
            if disengage
                && (1..=2).any(|third| {
                    let at = std::array::from_fn::<_, 2, _>(|axis| {
                        actor.position[axis] + (point[axis] - actor.position[axis]) * third / 3
                    });
                    (ground_top_near(&range.world, at[0], at[1], ground(actor)) - ground(actor)).abs()
                        > 12
                })
            {
                continue;
            }
            if !retreat {
                let new_los = terrain_los_features(&range.world, point, height, target.position, ground(target));
                if !(new_los.los_clear || (actor.kind.artillery() && new_los.arc_clear)) {
                    continue;
                }
            }
            let incoming_after = exposure(&prospective, height, false);
            let enters_shield = disengage
                && incoming_after <= incoming
                && formation::under_shield(range, &prospective);
            let delays_contact = pattern == WaypointPattern::Evade
                && incoming_after == incoming
                && dist_euclid(point, target.position) >= dist_euclid(actor.position, target.position) + 64;
            if retreat && incoming_after >= incoming && !enters_shield && !delays_contact {
                continue;
            }
            let auto_target = observation.units.iter()
                .filter(|unit| unit.allied != actor.allied && unit.alive)
                .min_by_key(|unit| (dist_euclid(point, unit.position), unit.id))
                .map(|unit| unit.id);
            let friendly_gap = observation.units.iter()
                .filter(|unit| unit.allied == actor.allied && unit.alive && unit.id != actor.id)
                .map(|unit| dist_euclid(point, unit.position))
                .min().unwrap_or(1024);
            waypoints.push(ContactWaypoint {
                actor: actor.id, target: target.id, kind: actor.kind, step, point, reload, clear, incoming,
                incoming_after, auto_switch: auto_target != Some(target_id),
                friendly_gap, distance, after_distance: dist_euclid(point, target.position),
            });
        }
    }
    waypoints
}

fn contact_waypoint_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    tick: u32,
) -> String {
    let Some(range) = state_at_decision(arena, model, rules, tick) else {
        return String::new();
    };
    let observation = range.enemy_ai_observation().expect("contact decision observation");
    let orders = decide_tactical_ml(
        &range, range.enemy_ai_tuning(), range.enemy_ai_radii(), &observation, false, model,
    );
    let plan = complete_enemy_plan(&observation, &orders);
    let remainder = arena_tail(arena, &range, tick);
    let Some(baseline) = opening_score(&remainder, model, rules, tick, plan.clone(), remainder.ticks) else {
        return String::new();
    };
    let mut output = String::new();
    for move_option in contact_waypoints(&range, &observation, &plan) {
        let mut varied = plan.clone();
        let order = varied.iter_mut().find(|decision| decision.actor == move_option.actor)
            .expect("contact actor");
        order.order = AiOrder::Move(move_option.point);
        if let Some(trial) = opening_score(&remainder, model, rules, tick, varied, remainder.ticks) {
            move_option.write_trial(&mut output, &arena.name, tick, baseline, trial, None);
        }
    }
    output
}

fn probe_contact_waypoints(args: &[String]) {
    let path = args.get(2).expect("model ron path");
    let output = args.get(3).expect("contact waypoint CSV");
    let (seed, variants) = procedural_budget(args, 4);
    let tick = args.get(6).expect("decision tick").parse().expect("integer tick");
    let deployment = contact_deployment(args.get(7));
    let model = Arc::new(Tuning::from_ron(&fs::read_to_string(path).expect("read model"))
        .expect("parse model"));
    assert!(model.is_active(), "active ML required for contact trials");
    let rules = Arc::new(Tuning::disabled_zero());
    let mixed = args.iter().skip(8).any(|arg| arg == "--mixed-armies");
    let mirrored = args.iter().skip(8).any(|arg| arg == "--mirrored");
    let along_range = args.iter().skip(8).any(|arg| arg == "--range-axis");
    assert!(!along_range || mirrored, "range-axis probes require both mirrored sides");
    let arenas = procedural_arenas_with_rosters(seed, variants, Split::Train, deployment, None, mixed);
    let rows: Vec<_> = arenas.par_iter()
        .map(|arena| {
            if mirrored {
                let mut output = replay_contact_trials(arena, &model, &rules, tick, true, along_range);
                output.push_str(&replay_contact_trials(arena, &model, &rules, tick, false, along_range));
                output
            } else {
                contact_waypoint_trials(arena, &model, &rules, tick)
            }
        })
        .collect();
    let count: usize = rows.iter().map(|row| row.lines().count()).sum();
    let mut csv = String::from(
        "arena,tick,actor,target,kind,step,dest_x,dest_z,attack_win,move_win,attack_score,move_score,reload,clear_before,exposed_before,exposed_after,auto_switch,friendly_gap,distance_before,distance_after",
    );
    if mirrored {
        csv.push_str(",side");
    }
    csv.push('\n');
    for row in rows {
        csv.push_str(&row);
    }
    fs::write(output, csv).expect("write contact waypoints CSV");
    let axis = if along_range { "longitudinal" } else { "lateral" };
    println!("Compared {count} {axis} positions on {} arenas", arenas.len());
}

fn contact_deployment(argument: Option<&String>) -> Deployment {
    match argument.map(String::as_str) {
        None | Some("close") => Deployment::Close,
        Some("approach") => Deployment::Approach,
        _ => panic!("contact deployment must be close or approach"),
    }
}

const CONTACT_LIMITS: Limits = Limits { retained: 1, producers: 1, per_tick: 1 };

fn replay_contact_waypoint(
    before: &[u8],
    frame: AiFrame,
    allied: bool,
    option: &ContactWaypoint,
) -> Option<BlastRange> {
    let runtime = replay_attack_order(
        before, frame, allied, option.actor, option.target, AiOrder::Move(option.point),
    )?;
    let world = runtime.world();
    (world.battle.actors[option.actor].order == Order::Move
        && world.units[option.actor].motion.destination == Some(option.point))
        .then(|| contact_world(runtime))
}

fn replay_attack_order(
    before: &[u8],
    mut frame: AiFrame,
    allied: bool,
    actor: usize,
    target: usize,
    replacement: AiOrder,
) -> Option<CommandRuntime> {
    if !frame.substitute_attack(allied, actor, target, replacement) {
        return None;
    }
    Some(replay_recorded_step(before, frame))
}

fn replay_recorded_step(before: &[u8], frame: AiFrame) -> CommandRuntime {
    let mut range = BlastRange::restore(config(), before).expect("restore contact step");
    range.set_physics_workers(1);
    let mut runtime = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("replay contact step");
    runtime.step_replay_ai(Some(frame)).expect("replay contact AI");
    runtime
}

fn finish_contact_match(snapshot: &[u8], end: u32, allied: bool) -> MatchOutcome {
    let mut range = BlastRange::restore(config(), snapshot).expect("continue contact match");
    range.set_physics_workers(1);
    finish_contact_world(range, end, allied)
}

fn contact_world(runtime: CommandRuntime) -> BlastRange {
    runtime.try_into_world().unwrap_or_else(|_| panic!("contact trial retained commands"))
}

fn finish_contact_world(range: BlastRange, end: u32, allied: bool) -> MatchOutcome {
    assess_match(&finish_contact_range(range, end, None), allied)
}

fn finish_contact_range(range: BlastRange, end: u32, after_step: Option<&mut StepObserver<'_>>) -> BlastRange {
    let remaining = if both_sides_armed(&range) { end - range.tick } else { 0 };
    simulate_controlled_world(range, remaining, None, None, after_step)
}

fn target_alternatives<'a>(
    decision: &'a ActorTrace,
    armed: impl Fn(usize) -> bool + 'a,
) -> impl Iterator<Item = (TargetScore, TargetScore)> + 'a {
    let chosen = decision.accepted_order().and_then(|order| {
        let AiOrder::Attack(target) = order else { return None };
        decision.candidates.iter().find(|candidate| {
            candidate.target == target && candidate.in_reach && armed(target)
        }).copied()
    });
    decision.candidates.iter().filter_map(move |&alternative| {
        let chosen = chosen?;
        let chosen_model = chosen.model?;
        let alternative_model = alternative.model?;
        (alternative.target != chosen.target
            && alternative.in_reach
            && armed(alternative.target)
            && chosen.priority_group == alternative.priority_group
            && chosen_model.los.los_clear == alternative_model.los.los_clear
            && chosen_model.los.arc_clear == alternative_model.los.arc_clear)
            .then_some((chosen, alternative))
    })
}

fn target_replay_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    tick: u32,
    allied: bool,
) -> (String, usize) {
    let mut output = String::new();
    let mut range = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let end = range.tick.saturating_add(arena.ticks);
    assert!(tick >= range.tick && tick < end);
    while range.tick < tick && both_sides_armed(&range) {
        range.step();
    }
    if !both_sides_armed(&range) {
        return (output, 0);
    }
    let margin = i64::from(range.enemy_ai_tuning().switch_margin);
    let before = range.snapshot();
    range.enable_battle_ai_trace();
    let mut baseline = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("record target step");
    let frame = baseline.step_record_ai().expect("record target AI").expect("target deadline");
    let world = baseline.world();
    let trace = world.battle_ai_trace().expect("target decision trace");
    assert_eq!(trace.tick, tick);
    let side = if allied { "Allied" } else { "Enemy" };
    let traces = if allied { &trace.allied } else { &trace.enemy };
    let mut baseline_win = None;
    let mut compared = 0;
    for decision in &traces.actors {
        for (chosen, alternative) in target_alternatives(decision, |target| world.units[target].status.weapon) {
            let Some(runtime) = replay_attack_order(
                &before, frame.clone(), allied, decision.actor, chosen.target,
                AiOrder::Attack(alternative.target),
            ) else {
                continue;
            };
            let trial = runtime.world();
            if trial.battle.actors[decision.actor].order != Order::Attack(alternative.target) {
                continue;
            }
            let expected = *baseline_win.get_or_insert_with(|| finish_contact_match(&world.snapshot(), end, allied).win);
            let actual = finish_contact_match(&trial.snapshot(), end, allied).win;
            compared += 1;
            let (winner, loser) = match actual.cmp(&expected) {
                std::cmp::Ordering::Greater => (&alternative, &chosen),
                std::cmp::Ordering::Less => (&chosen, &alternative),
                std::cmp::Ordering::Equal => continue,
            };
            let rank = |candidate: &TargetScore| {
                let score = candidate.model.expect("target model trace");
                let retained = i64::from(decision.previous == Some(candidate.target)) * margin;
                (score.inputs, candidate.cost - score.cost_delta - retained)
            };
            let (winner_inputs, winner_cost) = rank(winner);
            let (loser_inputs, loser_cost) = rank(loser);
            writeln!(
                output, "{}\t{side}\t{tick}\t{}\t{}\t{}\t{winner_inputs:?}\t{loser_inputs:?}\t{winner_cost}\t{loser_cost}",
                arena.name, decision.actor, winner.target, loser.target,
            ).unwrap();
        }
    }
    (output, compared)
}

fn probe_target_replay(args: &[String]) {
    let path = args.get(2).expect("model ron path");
    let output = args.get(3).expect("target replay TSV");
    let (seed, variants) = procedural_budget(args, 4);
    let tick = args.get(6).expect("decision tick").parse().expect("integer tick");
    let deployment = contact_deployment(args.get(7));
    let model = Arc::new(Tuning::from_ron(&fs::read_to_string(path).expect("read model"))
        .expect("parse model"));
    assert!(model.is_active(), "active ML required for target replay trials");
    let rules = Arc::new(Tuning::disabled_zero());
    let mixed = args.iter().skip(8).any(|arg| arg == "--mixed-armies");
    let arenas = procedural_arenas_with_rosters(seed, variants, Split::Train, deployment, None, mixed);
    let jobs: Vec<_> = arenas.iter().flat_map(|arena| [(arena, true), (arena, false)]).collect();
    let rows: Vec<_> = jobs.par_iter()
        .map(|(arena, allied)| target_replay_trials(arena, &model, &rules, tick, *allied))
        .collect();
    let mut text = format!("{TARGET_PAIR_HEADER}\tchosen_base_cost\talternative_base_cost\n");
    let mut kept = 0;
    let mut compared = 0;
    for (row, count) in rows {
        kept += row.lines().count();
        compared += count;
        text.push_str(&row);
    }
    fs::write(output, text).expect("write ranked replay pairs");
    println!("Exported {kept}/{compared} live target comparisons on {} maps", arenas.len());
}

fn replay_contact_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    tick: u32,
    allied: bool,
    along_range: bool,
) -> String {
    let mut output = String::new();
    let mut range = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let end = range.tick.saturating_add(arena.ticks);
    assert!(tick >= range.tick && tick < end);
    while range.tick < tick && both_sides_armed(&range) {
        range.step();
    }
    if !both_sides_armed(&range) {
        return output;
    }
    let observation = range.enemy_ai_observation().expect("contact trial observation");
    assert_eq!(observation.decision_tick, tick, "contact trials require an AI deadline");
    let plan = decide_tactical_ml(
        &range, range.enemy_ai_tuning(), range.enemy_ai_radii(), &observation, allied, model,
    );
    let options = contact_waypoints_on_axis(&range, &observation, &plan, along_range);
    if options.is_empty() {
        return output;
    }
    let before = range.snapshot();
    let mut baseline = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("record contact step");
    let frame = baseline.step_record_ai().expect("record contact AI").expect("contact deadline");
    let baseline = finish_contact_world(contact_world(baseline), end, allied);
    let side = if allied { "Allied" } else { "Enemy" };
    for option in options {
        let Some(after) = replay_contact_waypoint(&before, frame.clone(), allied, &option) else {
            continue;
        };
        let trial = finish_contact_world(after, end, allied);
        option.write_trial(&mut output, &arena.name, tick, baseline, trial, Some(side));
    }
    output
}

fn contact_policy_match(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    coefficients: &[i32],
    allied: bool,
    decision_tick: u32,
    along_range: bool,
) -> (MatchOutcome, bool) {
    let range = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    contact_policy_world(range, model, coefficients, allied, decision_tick, along_range, arena.ticks)
}

fn contact_policy_world(
    mut range: BlastRange,
    model: &Tuning,
    coefficients: &[i32],
    allied: bool,
    decision_tick: u32,
    along_range: bool,
    ticks: u32,
) -> (MatchOutcome, bool) {
    let end = range.tick.saturating_add(ticks);
    assert!(decision_tick >= range.tick && decision_tick < end);
    while range.tick < decision_tick && both_sides_armed(&range) {
        range.step();
    }
    if !both_sides_armed(&range) {
        return (simulate_restored_match(range, 0, allied, None), false);
    }

    let observation = range.enemy_ai_observation().expect("contact policy observation");
    assert_eq!(observation.decision_tick, decision_tick, "contact policy requires an AI deadline");
    let plan = decide_tactical_ml(
        &range, range.enemy_ai_tuning(), range.enemy_ai_radii(), &observation, allied, model,
    );
    let ranked = contact_waypoints_on_axis(&range, &observation, &plan, along_range)
        .into_iter()
        .filter_map(|option| {
            let score = option.score(decision_tick, coefficients);
            (score >= CONTACT_SCORE_THRESHOLD).then_some((score, option))
        })
        .max_by_key(|(score, option)| (*score, std::cmp::Reverse(option.actor), option.step));
    let Some((_, option)) = ranked else {
        return (simulate_restored_match(range, end - decision_tick, allied, None), false);
    };

    let before = range.snapshot();
    let mut baseline = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("record contact step");
    let frame = baseline.step_record_ai().expect("record contact AI").expect("contact deadline");
    let candidate = replay_contact_waypoint(&before, frame, allied, &option);
    let applied = candidate.is_some();
    let after = candidate.unwrap_or_else(|| contact_world(baseline));
    (finish_contact_world(after, end, allied), applied)
}

fn benchmark_contact_policy(args: &[String]) {
    let model_path = args.get(2).expect("base ML model");
    let weights = args.get(3).expect("contact coefficients path");
    let output = args.get(4).expect("contact policy match report");
    let (seed, variants) = procedural_budget(args, 5);
    let tick = args.get(7).expect("contact decision tick").parse().expect("integer tick");
    let deployment = contact_deployment(args.get(8));
    let model = Arc::new(Tuning::from_ron(&fs::read_to_string(model_path).expect("read base model"))
        .expect("parse base model"));
    let coefficients = parse_vec(fs::read_to_string(weights).expect("read contact weights").trim());
    assert!(matches!(coefficients.len(), CONTACT_LINEAR_FEATURES | CONTACT_INTERACTION_FEATURES),
        "contact coefficient count");
    assert!(coefficients.iter().all(|coefficient| (-1_000_000..=1_000_000).contains(coefficient)));
    let rules = Arc::new(Tuning::disabled_zero());
    let mixed = args.iter().skip(9).any(|arg| arg == "--mixed-armies");
    let along_range = args.iter().skip(9).any(|arg| arg == "--range-axis");
    let arenas = procedural_arenas_with_rosters(seed, variants, Split::Holdout, deployment, None, mixed);
    let jobs: Vec<_> = arenas.iter().flat_map(|arena| [(arena, true), (arena, false)]).collect();
    let results: Vec<_> = jobs.par_iter()
        .map(|(arena, allied)| contact_policy_match(
            arena, &model, &rules, &coefficients, *allied, tick, along_range,
        ))
        .collect();
    let mut report = String::from(BATTLE_RESULT_HEADER);
    let mut applied = [0; 2];
    for ((arena, allied), (result, promoted)) in jobs.iter().zip(results) {
        let side = if *allied { "Allied" } else { "Enemy" };
        applied[usize::from(!*allied)] += usize::from(promoted);
        append_match_result(&mut report, &arena.name, "HOLDOUT", side, &result);
    }
    fs::write(output, report).expect("write contact policy matches");
    println!("CONTACT_MOVES {} {} {}", applied[0], applied[1], jobs.len());
}

const META_INPUTS: usize = 14;
const META_OPENING_INPUTS: usize = 22;

#[derive(Clone)]
struct MetaPolicy {
    weights: Vec<[i32; META_OPENING_INPUTS + 1]>,
    feature_count: usize,
}

impl MetaPolicy {
    fn read(path: &str, action_count: usize) -> Self {
        let coefficients = parse_vec(fs::read_to_string(path).expect("read self-play policy").trim());
        let feature_count = [META_INPUTS, META_OPENING_INPUTS]
            .into_iter()
            .find(|&count| coefficients.len() == action_count * (count + 1))
            .expect("self-play coefficient count for the selected packs");
        assert!(coefficients.iter().all(|weight| (-1_000_000..=1_000_000).contains(weight)));
        Self {
            feature_count,
            weights: coefficients
                .chunks_exact(feature_count + 1)
                .map(|row| {
                    let mut padded = [0; META_OPENING_INPUTS + 1];
                    padded[..feature_count].copy_from_slice(&row[..feature_count]);
                    padded[META_OPENING_INPUTS] = row[feature_count];
                    padded
                })
                .collect(),
        }
    }

    fn choose(&self, features: &[i8], rng: &mut Rng, exploration: i32) -> usize {
        self.select(features, rng, exploration).0
    }

    fn select(&self, features: &[i8], rng: &mut Rng, exploration: i32) -> (usize, bool) {
        if exploration > 0 && rng.range(0, 999) < exploration {
            return (rng.range(0, self.weights.len() as i32 - 1) as usize, true);
        }
        let action = self.weights
            .iter()
            .enumerate()
            .min_by_key(|(index, row)| {
                let score = i64::from(row[META_OPENING_INPUTS]) * 127
                    + row.iter().zip(features).map(|(&w, &x)| i64::from(w) * i64::from(x)).sum::<i64>();
                (-score, *index)
            })
            .expect("at least one self-play action")
            .0;
        (action, false)
    }
}

fn meta_policy_features(
    range: &BlastRange,
    observation: &Observation,
    allied: bool,
    ticks: u32,
    extended: bool,
) -> [i8; META_OPENING_INPUTS] {
    let mut features = [0; META_OPENING_INPUTS];
    features[..META_INPUTS].copy_from_slice(&meta_features(range, observation, allied, ticks));
    if !extended {
        return features;
    }

    let (own, enemy): (Vec<_>, Vec<_>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    let count = |n: usize| (n * 32).min(127) as i8;
    let kind = |army: &[&UnitObservation], kind| {
        count(army.iter().filter(|unit| unit.kind == kind).count())
    };
    let height = |unit: &UnitObservation| range.units[unit.id].motion.pos[1].to_int_trunc();
    let lanes = |army: &[&UnitObservation], foes: &[&UnitObservation]| {
        let mut clear = 0;
        let mut blocked = 0;
        for unit in army {
            let Some(target) = foes
                .iter()
                .min_by_key(|target| dist_euclid(unit.position, target.position))
            else {
                continue;
            };
            let los = terrain_los_features(
                &range.world,
                unit.position,
                height(unit),
                target.position,
                height(target),
            );
            let visible = los.los_clear || (unit.kind.artillery() && los.arc_clear);
            clear += usize::from(visible && unit.in_weapon_reach(target));
            blocked += usize::from(!visible);
        }
        (count(clear), count(blocked))
    };
    let (own_clear, own_blocked) = lanes(&own, &enemy);
    let (enemy_clear, enemy_blocked) = lanes(&enemy, &own);
    features[META_INPUTS..].copy_from_slice(&[
        kind(&own, RangeUnitKind::Spider),
        kind(&enemy, RangeUnitKind::Spider),
        kind(&own, RangeUnitKind::Strider),
        kind(&enemy, RangeUnitKind::Strider),
        own_clear,
        enemy_clear,
        own_blocked,
        enemy_blocked,
    ]);
    features
}

fn meta_features(range: &BlastRange, observation: &Observation, allied: bool, ticks: u32) -> [i8; META_INPUTS] {
    let (own, enemy): (Vec<&UnitObservation>, Vec<&UnitObservation>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive)
        .partition(|unit| unit.allied == allied);
    let count = |n: usize| (n * 32).min(127) as i8;
    let armed = |army: &[&UnitObservation]| army.iter().filter(|unit| unit.armed).count();
    let domes = |army: &[&UnitObservation]| {
        army.iter().filter(|unit| {
            range.shields.iter().any(|shield| {
                shield.standing()
                    && dist_euclid(unit.position, [shield.at[0], shield.at[2]]) <= i64::from(shield.radius)
            })
        }).count()
    };
    let damage = |army: &[&UnitObservation]| {
        let total: usize = army.iter().map(|unit| {
            let unit = &range.units[unit.id];
            let solid = sim_core::battle_ai_ml::unit_solid_voxels(unit);
            unit.removed.len() * 127 / (solid + unit.removed.len()).max(1)
        }).sum();
        (total / army.len().max(1)) as i8
    };
    let contacts = |attackers: &[&UnitObservation], defenders: &[&UnitObservation]| {
        attackers.iter().filter(|actor| {
            actor.armed && defenders.iter().any(|enemy| enemy.armed && actor.in_weapon_reach(enemy))
        }).count()
    };
    let distance = own
        .iter()
        .filter(|unit| unit.armed)
        .flat_map(|unit| {
            enemy.iter().filter(|other| other.armed)
                .map(|other| dist_euclid(unit.position, other.position))
        })
        .min()
        .unwrap_or(2048);
    let artillery = |army: &[&UnitObservation]| {
        if army.iter().any(|unit| unit.armed && unit.kind.artillery()) { 127 } else { 0 }
    };
    [
        count(own.len()), count(enemy.len()), count(armed(&own)), count(armed(&enemy)),
        damage(&own), damage(&enemy), count(domes(&own)), count(domes(&enemy)),
        count(contacts(&own, &enemy)), count(contacts(&enemy, &own)),
        (distance * 127 / 2048).min(127) as i8,
        artillery(&own), artillery(&enemy),
        (u64::from(observation.decision_tick) * 127 / u64::from(ticks.max(1))).min(127) as i8,
    ]
}

struct MetaLeague {
    packs: Vec<Arc<Tuning>>,
    learner: MetaPolicy,
    opponent: Option<MetaPolicy>,
    exploration: i32,
    opponent_exploration: i32,
    seed: u64,
    save_trace: bool,
    rules_opening_ticks: u32,
    opening_only: bool,
    order_actions: bool,
    combined_orders: bool,
    paired_flanks: bool,
    reactive_flanks: bool,
    role_variants: bool,
    formation_options: bool,
    order_ticks: u32,
}

struct MetaSample {
    tick: u32,
    action: usize,
    features: [i8; META_OPENING_INPUTS],
    accepted: [MetaOrderCounts; 2],
}

#[derive(Clone, Copy, Default)]
struct MetaOrderCounts {
    moves: usize,
    attacks: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct MetaOpeningOrders {
    packs: [usize; 2],
    proposals: Vec<Decision>,
    continuation: Option<[Option<formation::OpeningOrderPolicy>; 2]>,
}

impl MetaLeague {
    fn action_count(&self) -> usize {
        self.packs.len() + self.order_count()
    }

    fn order_count(&self) -> usize {
        meta_order_count(self.order_actions, self.combined_orders, self.paired_flanks, self.reactive_flanks,
                         self.role_variants, self.formation_options)
    }

    fn formation_start(&self) -> usize {
        self.order_count() - usize::from(self.formation_options) * formation::META_FORMATION_ORDERS
    }

    fn fight(
        &self,
        arena: &SkirmishArena,
        allied: bool,
        index: usize,
        forced_action: Option<usize>,
    ) -> (MatchOutcome, Vec<MetaSample>) {
        self.fight_recorded(arena, allied, index, forced_action, None)
    }

    fn fight_recorded(
        &self,
        arena: &SkirmishArena,
        allied: bool,
        index: usize,
        forced_action: Option<usize>,
        replay: Option<(&Path, Option<MatchProgress<'_>>)>,
    ) -> (MatchOutcome, Vec<MetaSample>) {
        let rules = &self.packs[0];
        let mut range = restore_match(arena, Arc::clone(rules), Arc::clone(rules), allied);
        let mut rng = Rng::new(self.seed, index as u64);
        if self.order_actions {
            return self.fight_with_opening_orders(range, arena.ticks, allied, &mut rng, forced_action);
        }
        let mut samples = Vec::new();
        let capture_opening = replay.is_some();
        let mut recorded_choice = None;
        let mut next_observation = range.tick;
        let mut committed = false;
        let opening_contact = if self.rules_opening_ticks > 0 {
            let observation = range.enemy_ai_observation().expect("opening observation");
            [
                opening_weapon_contact(&observation, allied),
                opening_weapon_contact(&observation, !allied),
            ]
        } else {
            [false; 2]
        };
        let rules_until = range.tick.saturating_add(self.rules_opening_ticks);
        let mut update = |range: &mut BlastRange| {
            if committed || range.tick < next_observation {
                return;
            }
            let Some(observation) = range.enemy_ai_observation() else {
                return;
            };
            if observation.observed_tick != observation.decision_tick {
                next_observation = observation.decision_tick;
                return;
            }
            next_observation = observation.decision_tick.saturating_add(range.enemy_ai_tuning().decision_ticks);
            let features = meta_policy_features(
                range,
                &observation,
                allied,
                arena.ticks,
                self.learner.feature_count > META_INPUTS,
            );
            let opening = observation.decision_tick < rules_until;
            let (action, reason) = if let Some(action) = forced_action {
                (action, "control")
            } else if opening && opening_contact[0] {
                (0, "control")
            } else {
                let (action, explored) = self.learner.select(&features, &mut rng, self.exploration);
                (action, if explored { "exploration" } else { "model" })
            };
            let opponent_action = self.opponent.as_ref().map_or(0, |opponent| {
                if opening && opening_contact[1] {
                    return 0;
                }
                let features = meta_policy_features(
                    range,
                    &observation,
                    !allied,
                    arena.ticks,
                    opponent.feature_count > META_INPUTS,
                );
                opponent.choose(&features, &mut rng, self.opponent_exploration)
            });
            if capture_opening {
                recorded_choice = Some((action, reason, opponent_action));
            }
            let (allies, enemies) = if allied { (action, opponent_action) } else { (opponent_action, action) };
            range.set_battle_ai_ml_overrides(
                Some(Arc::clone(&self.packs[allies])), Some(Arc::clone(&self.packs[enemies])),
            );
            if self.save_trace {
                samples.push(MetaSample {
                    tick: observation.decision_tick, action, features, accepted: Default::default(),
                });
            }
            committed = self.opening_only;
        };
        let outcome = if let Some((path, send)) = replay {
            // Commit the starting action before the snapshot. The chosen policy remains
            // fixed for this fight, so the ordinary tape reproduces every autonomous tick.
            update(&mut range);
            assert!(committed, "watched opening must choose its policy before the first tick");
            let (action, reason, opponent) = recorded_choice.expect("recorded opening choice");
            let side = if allied { "Allied" } else { "Enemy" };
            println!("META_OPENING\t{}\t{side}\t{action}\t{reason}\t{opponent}", arena.name);
            let live_path = path.with_extension("live.rtsr");
            let (world, tape) = record_match(range, arena.ticks, send.map(|send| (live_path.as_path(), send)));
            save_replay_tape(path, &tape).expect("save recorded self-play battle");
            assess_match(&world, allied)
        } else {
            simulate_controlled_match(range, arena.ticks, allied, None, Some(&mut update), None)
        };
        (outcome, samples)
    }

    fn fight_with_opening_orders(
        &self,
        mut range: BlastRange,
        ticks: u32,
        allied: bool,
        rng: &mut Rng,
        forced_action: Option<usize>,
    ) -> (MatchOutcome, Vec<MetaSample>) {
        let (orders, mut sample) = self.prepare_opening_orders(&mut range, ticks, allied, rng, forced_action);
        let world = finish_meta_opening_orders(range, ticks, self.order_ticks, orders, &mut sample, None);
        let outcome = assess_match(&world, allied);
        let samples = if self.save_trace { vec![sample] } else { Vec::new() };
        (outcome, samples)
    }

    fn prepare_opening_orders(
        &self,
        range: &mut BlastRange,
        ticks: u32,
        allied: bool,
        rng: &mut Rng,
        forced_action: Option<usize>,
    ) -> (MetaOpeningOrders, MetaSample) {
        let observation = range.enemy_ai_observation().expect("meta opening observation");
        let tick = observation.decision_tick;
        assert_eq!(tick, range.tick, "meta opening deadline");
        let features = meta_policy_features(
            range, &observation, allied, ticks, self.learner.feature_count > META_INPUTS,
        );
        let action = forced_action.unwrap_or_else(|| {
            self.learner.choose(&features, rng, self.exploration)
        });
        let opponent_action = self.opponent.as_ref().map_or(0, |policy| {
            let features = meta_policy_features(
                range, &observation, !allied, ticks, policy.feature_count > META_INPUTS,
            );
            policy.choose(&features, rng, self.opponent_exploration)
        });
        let pack_index = |action| if action < self.packs.len() { action } else { 1 };
        let (allies, enemies) = if allied { (action, opponent_action) } else { (opponent_action, action) };
        let packs = [pack_index(allies), pack_index(enemies)];
        range.set_battle_ai_ml_overrides(
            Some(Arc::clone(&self.packs[packs[0]])),
            Some(Arc::clone(&self.packs[packs[1]])),
        );

        let mut policies = [(true, allies), (false, enemies)].map(|(side, action)| {
            action.checked_sub(self.packs.len()).and_then(|order| {
                formation::OpeningOrderPolicy::new(range, &observation, side, ticks, order, self.paired_flanks, self.formation_start())
            })
        });
        let mut proposals = [true, false].into_iter().zip(&mut policies)
            .filter_map(|(side, policy)| policy.as_mut().map(|plan| plan.first_orders(range, &observation, side)))
            .flatten()
            .collect::<Vec<_>>();
        proposals.sort_unstable_by_key(|decision| decision.actor);
        let continuation = (ticks.min(self.order_ticks) > range.enemy_ai_tuning().decision_ticks
            && policies.iter().any(Option::is_some)).then_some(policies);
        (
            MetaOpeningOrders { packs, proposals, continuation },
            MetaSample { tick, action, features, accepted: Default::default() },
        )
    }
}

fn meta_order_count(order_actions: bool, combined_orders: bool, paired_flanks: bool, reactive_flanks: bool,
                    role_variants: bool, formation_options: bool) -> usize {
    usize::from(order_actions) * formation::META_ORDER_ACTIONS.len()
        + usize::from(combined_orders) * formation::META_COMBINED_ROUTES.len()
        + usize::from(paired_flanks) * formation::META_PAIRED_ORDERS
        + usize::from(reactive_flanks) * formation::META_REACTIVE_ORDERS
        + usize::from(role_variants) * formation::META_ROLE_ORDERS
        + usize::from(formation_options) * formation::META_FORMATION_ORDERS
}

fn finish_meta_opening_orders(
    mut range: BlastRange,
    ticks: u32,
    order_ticks: u32,
    orders: MetaOpeningOrders,
    sample: &mut MetaSample,
    mut observe: Option<&mut StepObserver<'_>>,
) -> BlastRange {
    let end = sample.tick.saturating_add(ticks);
    if !orders.proposals.is_empty() {
        range = apply_meta_orders(range, orders.proposals, sample);
    } else if orders.continuation.is_some() && both_sides_armed(&range) {
        range.step();
    }
    if let Some(after_step) = observe.as_deref_mut() {
        after_step(&range);
    }
    if let Some(mut policies) = orders.continuation {
        let cutoff = end.min(sample.tick.saturating_add(order_ticks));
        let interval = range.enemy_ai_tuning().decision_ticks;
        let mut deadline = sample.tick.saturating_add(interval);
        while deadline < cutoff {
            while range.tick < deadline && both_sides_armed(&range) {
                range.step();
                if let Some(after_step) = observe.as_deref_mut() {
                    after_step(&range);
                }
            }
            if !both_sides_armed(&range) {
                break;
            }
            let Some(observation) = range.enemy_ai_observation() else { break; };
            assert_eq!(observation.decision_tick, deadline, "continued opening deadline");
            let mut proposals: Vec<_> = [true, false].into_iter().zip(&mut policies)
                .filter_map(|(side, policy)| policy.as_mut().map(|plan| plan.continue_orders(&range, &observation, side)))
                .flatten()
                .collect();
            proposals.sort_unstable_by_key(|decision| decision.actor);
            if proposals.is_empty() {
                range.step();
            } else {
                range = apply_meta_orders(range, proposals, sample);
            }
            if let Some(after_step) = observe.as_deref_mut() {
                after_step(&range);
            }
            deadline = deadline.saturating_add(interval);
        }
    }
    finish_contact_range(range, end, observe)
}

fn apply_meta_orders(
    range: BlastRange,
    proposals: Vec<Decision>,
    sample: &mut MetaSample,
) -> BlastRange {
    let mut runtime = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("paired opening runtime");
    let accepted = runtime.step_with_joint_tactical_orders(proposals).expect("paired opening orders");
    for order in accepted {
        let counts = &mut sample.accepted[usize::from(!runtime.world().allied(order.actor))];
        counts.moves += usize::from(matches!(order.order, AiOrder::Move(_)));
        counts.attacks += usize::from(matches!(order.order, AiOrder::Attack(_)));
    }
    contact_world(runtime)
}

fn write_meta_order_features(league: &MetaLeague, jobs: &[(&SkirmishArena, bool)], path: &str, include_context: bool) {
    let rows: Vec<_> = jobs.par_iter().map(|&(arena, allied)| {
        let stock = &league.packs[1];
        let world = restore_match(arena, Arc::clone(stock), Arc::clone(stock), allied);
        let observation = world.enemy_ai_observation().expect("meta opening observation");
        let side = if allied { "Allied" } else { "Enemy" };
        let context = include_context.then(|| meta_policy_features(
            &world, &observation, allied, arena.ticks, league.learner.feature_count > META_INPUTS,
        ));
        let mut rows = String::new();
        let packs = std::iter::repeat_n(([1, 0, 0, 0, 0, 0, 0, 0], [0; 10]), league.packs.len());
        let count = league.order_count();
        let orders = formation::OpeningOrderPolicy::all(&world, &observation, allied, arena.ticks, count,
                                                       league.paired_flanks, league.formation_start())
            .map(|policy| policy.map_or(([0; 8], [0; 10]), |mut plan| {
                let proposed = plan.first_orders(&world, &observation, allied);
                let roles = if league.role_variants || league.formation_options {
                    formation::opening_role_features(&world, &observation, &proposed)
                } else {
                    [0; 10]
                };
                (plan.describe(&proposed), roles)
            }));
        for (action, (candidates, roles)) in packs.chain(orders).enumerate() {
            write!(rows, "{}\t{side}\t{}\t{action}\t{candidates:?}", arena.name, observation.decision_tick).unwrap();
            if let Some(features) = context {
                write!(rows, "\t{:?}", &features[..league.learner.feature_count]).unwrap();
            }
            if league.role_variants || league.formation_options {
                write!(rows, "\t{roles:?}").unwrap();
            }
            rows.push('\n');
        }
        rows
    }).collect();
    let mut report = String::from("arena\tside\ttick\taction\tcandidate_features");
    if include_context {
        report.push_str("\tfeatures");
    }
    if league.role_variants || league.formation_options {
        report.push_str("\trole_features");
    }
    report.push('\n');
    for row in rows {
        report.push_str(&row);
    }
    fs::write(path, report).expect("write opening candidates");
    println!("META_ORDER_FEATURES {} {}", jobs.len(), league.action_count());
}

#[derive(Clone)]
struct MetaOpeningCheckpoint {
    elapsed: u32,
    outcomes: [MatchOutcome; 2],
    actors: Option<[Vec<actor_telemetry::ActorFrame>; 2]>,
}

fn collect_meta_opening_checkpoints(
    trace: &mut Vec<MetaOpeningCheckpoint>,
    requested: &[u32],
    world: &BlastRange,
    command_tick: u32,
    terminal: bool,
    actor_trace: bool,
) {
    let elapsed = world.tick - command_tick;
    let count = requested[trace.len()..].iter().take_while(|&&tick| terminal || tick <= elapsed).count();
    if count > 0 {
        trace.extend(std::iter::repeat_n(MetaOpeningCheckpoint {
            elapsed, outcomes: [assess_match(world, true), assess_match(world, false)],
            actors: actor_trace.then(|| [true, false].map(|allied| actor_telemetry::frame(world, allied))),
        }, count));
    }
}

struct MetaOpeningTrial {
    orders: MetaOpeningOrders,
    outcomes: [MatchOutcome; 2],
    accepted: [MetaOrderCounts; 2],
    reported: [bool; 2],
    trace: Vec<MetaOpeningCheckpoint>,
    saved: Option<opening_checkpoints::SavedTrial>,
    state_hash: Option<u64>,
}

fn meta_opening_action_plan(
    path: &str,
    jobs: &[(&SkirmishArena, bool)],
    action_count: usize,
    partial: bool,
) -> Vec<Vec<usize>> {
    let names: BTreeMap<_, _> = jobs.iter().enumerate()
        .map(|(index, (arena, allied))| ((arena.name.as_str(), *allied), index))
        .collect();
    let text = fs::read_to_string(path).expect("read opening action plan");
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("arena\tside\taction"), "opening action plan header");
    let mut plan = vec![BTreeSet::new(); jobs.len()];
    for line in lines {
        let mut fields = line.split('\t');
        let arena = fields.next().expect("opening plan arena");
        let allied = match fields.next() {
            Some("Allied") => true,
            Some("Enemy") => false,
            _ => panic!("opening plan side must be Allied or Enemy"),
        };
        let action: usize = fields.next().expect("opening plan action").parse().expect("unsigned opening action");
        assert!(action < action_count && fields.next().is_none(), "invalid opening plan action {line}");
        let index = names.get(&(arena, allied)).expect("opening plan arena must match a generated arena");
        assert!(plan[*index].insert(action), "duplicate opening plan row {line}");
    }
    assert!(partial || plan.iter().all(|actions| !actions.is_empty()), "opening plan must cover every arena side");
    plan.into_iter().map(|actions| actions.into_iter().collect()).collect()
}

fn write_meta_action_table(
    league: &MetaLeague,
    jobs: &[(&SkirmishArena, bool)],
    path: &str,
    checkpoints: &[u32],
    plan: Option<&[Vec<usize>]>,
    preview: bool,
    store: Option<&opening_checkpoints::Store>,
    hash_end: bool,
    actor_trace: bool,
) {
    let actions = league.action_count();
    let all_actions: Vec<_> = (0..actions).collect();
    let row_text = |arena: &SkirmishArena, allied, outcome: MatchOutcome, sample: &MetaSample, reused,
                    trace: &[MetaOpeningCheckpoint], state_hash: Option<u64>, proposals: &[Decision]| {
        let side = if allied { "Allied" } else { "Enemy" };
        let features = &sample.features[..league.learner.feature_count];
        let mut row = format!(
            "{}\t{side}\t{}\t{}\t{}\t{:.6}\t{features:?}",
            arena.name, sample.tick, sample.action, outcome.win, outcome.score
        );
        if league.order_actions {
            let counts = sample.accepted[usize::from(!allied)];
            write!(row, "\t{}\t{}\t{}", counts.moves, counts.attacks, u8::from(reused)).unwrap();
        }
        if let Some(hash) = state_hash {
            write!(row, "\t{hash:016x}").unwrap();
        }
        if !checkpoints.is_empty() {
            row.push_str("\t[");
            for (i, sample) in trace.iter().enumerate() {
                if i > 0 {
                    row.push(',');
                }
                let o = sample.outcomes[usize::from(!allied)];
                write!(row, "[{},{},{},{},{},{},{:.6},{:.6},{:.6}]", sample.elapsed, o.win,
                       o.own_alive, o.opp_alive, o.own_armed, o.opp_armed, o.own_dmg_pct, o.opp_dmg_pct, o.score)
                    .unwrap();
            }
            row.push(']');
        }
        if actor_trace {
            let moves: Vec<_> = proposals.iter().filter_map(|decision| match decision.order {
                AiOrder::Move([x, z]) => Some([decision.actor as i64, i64::from(x), i64::from(z)]),
                _ => None,
            }).collect();
            let attacks: Vec<_> = proposals.iter().filter_map(|decision| match decision.order {
                AiOrder::Attack(target) => Some([decision.actor, target]),
                _ => None,
            }).collect();
            let side = usize::from(!allied);
            let frames: Vec<_> = trace.iter().map(|sample| {
                let frames = sample.actors.as_ref().expect("opening actor checkpoint");
                [&frames[side], &frames[1 - side]]
            }).collect();
            write!(row, "\t[{moves:?},{attacks:?}]\t{frames:?}").unwrap();
        }
        row.push('\n');
        row
    };
    let results: Vec<_> = if league.order_actions {
        jobs.par_chunks(2).enumerate().map(|(pair, sides)| {
            let rules = &league.packs[0];
            let mut cache: Vec<MetaOpeningTrial> = Vec::new();
            let mut rows = String::new();
            let mut aliases = String::new();
            let mut resumed_ticks = 0u64;
            let [(arena, true), (other, false)] = sides else {
                panic!("opening action tables require paired sides");
            };
            assert!(std::ptr::eq(*arena, *other), "opening trial sides must share an arena");
            let ticks = if preview {
                arena.ticks.min(*checkpoints.last().expect("preview checkpoint"))
            } else {
                arena.ticks
            };
            for (side, allied) in [true, false].into_iter().enumerate() {
                let selected = plan.map_or(all_actions.as_slice(), |p| p[pair * 2 + side].as_slice());
                for &action in selected {
                    let mut world = restore_match(arena, Arc::clone(rules), Arc::clone(rules), allied);
                    let mut rng = Rng::new(league.seed, (pair * 2 + side) as u64);
                    let (orders, mut sample) = league.prepare_opening_orders(
                        &mut world, arena.ticks, allied, &mut rng, Some(action),
                    );
                    let (index, reused) = if let Some(index) = cache.iter().position(|trial| trial.orders == orders) {
                        let reused = std::mem::replace(&mut cache[index].reported[side], true);
                        (index, reused)
                    } else {
                        let mut trace = Vec::with_capacity(checkpoints.len());
                        let command_tick = sample.tick;
                        let mut observe = |world: &BlastRange| {
                            collect_meta_opening_checkpoints(&mut trace, checkpoints, world, command_tick, false, actor_trace);
                        };
                        let after_step: Option<&mut StepObserver<'_>> = if checkpoints.is_empty() {
                            None
                        } else {
                            Some(&mut observe)
                        };
                        let complete_end = sample.tick.saturating_add(arena.ticks);
                        let world = if let Some((saved, accepted)) = store.and_then(|s| s.restore(&arena.name, allied, action)) {
                            drop(world);
                            assert!(saved.tick >= sample.tick.saturating_add(league.order_ticks) && saved.tick < complete_end,
                                    "opening checkpoint must be after all explicit orders and before the end");
                            resumed_ticks += u64::from(saved.tick - sample.tick);
                            sample.accepted = accepted;
                            finish_contact_range(saved, complete_end, None)
                        } else {
                            if actor_trace {
                                world.battle.trace_fire(true);
                            }
                            finish_meta_opening_orders(world, ticks, league.order_ticks, orders.clone(), &mut sample, after_step)
                        };
                        collect_meta_opening_checkpoints(&mut trace, checkpoints, &world, command_tick, true, actor_trace);
                        let outcomes = [assess_match(&world, true), assess_match(&world, false)];
                        let saved = if preview && world.tick < complete_end && both_sides_armed(&world) {
                            store.and_then(|s| s.save(pair, cache.len(), &world, sample.accepted))
                        } else {
                            None
                        };
                        let index = cache.len();
                        cache.push(MetaOpeningTrial { orders, outcomes, accepted: sample.accepted,
                                                      reported: [allied, !allied], trace, saved,
                                                      state_hash: hash_end.then(|| world.state_hash()) });
                        (index, false)
                    };
                    let trial = &cache[index];
                    sample.accepted = trial.accepted;
                    rows.push_str(&row_text(arena, allied, trial.outcomes[side], &sample, reused, &trial.trace, trial.state_hash,
                                            &trial.orders.proposals));
                    if let Some(saved) = trial.saved {
                        aliases.push_str(&saved.alias(&arena.name, allied, action));
                    }
                }
            }
            (rows, aliases, resumed_ticks)
        }).collect()
    } else {
        (0..jobs.len() * actions).into_par_iter().map(|row| {
            let index = row / actions;
            let action = row % actions;
            let (arena, allied) = jobs[index];
            let (outcome, samples) = league.fight(arena, allied, index, Some(action));
            let [sample] = samples.as_slice() else {
                panic!("each meta action must be selected once");
            };
            assert_eq!(sample.action, action);
            (row_text(arena, allied, outcome, sample, false, &[], None, &[]), String::new(), 0)
        }).collect()
    };
    let mut report = String::from("arena\tside\ttick\taction\twin\tscore\tfeatures");
    if league.order_actions {
        report.push_str("\tmoves\tattacks\treused");
    }
    if hash_end {
        report.push_str("\tend_hash");
    }
    if !checkpoints.is_empty() {
        report.push_str("\tphase_trace");
    }
    if actor_trace {
        report.push_str("\topening_orders\tactor_frames");
    }
    report.push('\n');
    let mut aliases = String::new();
    let mut resumed_ticks = 0u64;
    for (row, entries, ticks) in results {
        report.push_str(&row);
        aliases.push_str(&entries);
        resumed_ticks += ticks;
    }
    fs::write(path, report).expect("write self-play action table");
    if let Some(store) = store {
        store.finish(&aliases);
        eprintln!("META_CHECKPOINT_WORK {resumed_ticks}");
    }
    println!("META_ACTIONS {} {}", jobs.len(), actions);
}

fn rollout_meta(args: &[String]) {
    let learner_path = args.get(2).expect("learner policy");
    let opponent_path = args.get(3).expect("opponent policy or rules");
    let trace_path = args.get(4).expect("trajectory path or -");
    let report_path = args.get(5).expect("match report CSV path");
    let (seed, variants) = procedural_budget(args, 6);
    let exploration = args.get(8).expect("exploration per thousand").parse().expect("integer exploration");
    assert!((0..=1000).contains(&exploration));
    let mut packs = vec![Arc::new(Tuning::disabled_zero())];
    let mut mixed_armies = false;
    let mut rules_opening_ticks = 0;
    let mut baseline_path = None;
    let mut opening_only = false;
    let mut action_table = false;
    let mut order_actions = false;
    let mut combined_orders = false;
    let mut paired_flanks = false;
    let mut reactive_flanks = false;
    let mut role_variants = false;
    let mut formation_options = false;
    let mut order_ticks = None;
    let mut order_features = false;
    let mut include_context = false;
    let mut action_plan = None;
    let mut partial_plan = false;
    let mut preview = false;
    let mut checkpoints: Vec<u32> = Vec::new();
    let mut family = None;
    let mut checkpoint_mode = None;
    let mut hash_end = false;
    let mut actor_trace = false;
    let mut contact_trials = false;
    let mut watch_first = None;
    let mut record_all = None;
    for path in &args[9..] {
        if let Some(tape) = path.strip_prefix("--watch-first=") {
            assert!(watch_first.replace(Path::new(tape)).is_none(), "one watched battle per rollout");
            continue;
        }
        if let Some(directory) = path.strip_prefix("--record-all=") {
            assert!(record_all.replace(Path::new(directory)).is_none(), "one recording directory per rollout");
            continue;
        }
        if path == "--meta-contact-trials" {
            contact_trials = true;
            continue;
        }
        if path == "--mixed-armies" {
            mixed_armies = true;
            continue;
        }
        if path == "--meta-opening-only" {
            opening_only = true;
            continue;
        }
        if path == "--meta-action-table" {
            action_table = true;
            opening_only = true;
            continue;
        }
        if path == "--meta-order-actions" {
            order_actions = true;
            opening_only = true;
            continue;
        }
        if path == "--meta-combined-orders" {
            combined_orders = true;
            continue;
        }
        if path == "--meta-paired-flanks" {
            paired_flanks = true;
            continue;
        }
        if path == "--meta-reactive-flanks" {
            reactive_flanks = true;
            continue;
        }
        if path == "--meta-role-variants" {
            role_variants = true;
            continue;
        }
        if path == "--meta-formation-options" {
            formation_options = true;
            continue;
        }
        if let Some(ticks) = path.strip_prefix("--meta-order-ticks=") {
            order_ticks = Some(ticks.parse::<u32>().expect("unsigned order tick count"));
            continue;
        }
        if let Some(offsets) = path.strip_prefix("--meta-order-checkpoints=") {
            assert!(checkpoints.is_empty(), "opening checkpoints may be specified once");
            checkpoints = offsets.split(',').map(|tick| tick.parse().expect("unsigned opening checkpoint")).collect();
            assert!(checkpoints[0] > 0 && checkpoints.windows(2).all(|pair| pair[0] < pair[1]),
                    "opening checkpoints must be positive and increasing");
            continue;
        }
        if path == "--meta-order-features" {
            order_features = true;
            continue;
        }
        if path == "--meta-order-context" {
            include_context = true;
            continue;
        }
        if path == "--meta-order-preview" {
            preview = true;
            continue;
        }
        if let Some(path) = path.strip_prefix("--meta-order-save=") {
            assert!(checkpoint_mode.replace(opening_checkpoints::Mode::Save(path)).is_none(), "one opening checkpoint mode");
            continue;
        }
        if let Some(path) = path.strip_prefix("--meta-order-resume=") {
            assert!(checkpoint_mode.replace(opening_checkpoints::Mode::Resume(path)).is_none(), "one opening checkpoint mode");
            continue;
        }
        if path == "--meta-order-end-hash" {
            hash_end = true;
            continue;
        }
        if path == "--meta-order-actor-trace" {
            actor_trace = true;
            continue;
        }
        if let Some(path) = path.strip_prefix("--meta-order-plan=") {
            assert!(action_plan.replace(path).is_none(), "opening action plan may be specified once");
            continue;
        }
        if path == "--meta-order-plan-partial" {
            partial_plan = true;
            continue;
        }
        if let Some(name) = path.strip_prefix("--meta-family=") {
            family = Some(name);
            continue;
        }
        if let Some(ticks) = path.strip_prefix("--rules-opening-ticks=") {
            rules_opening_ticks = ticks.parse().expect("unsigned opening tick count");
            continue;
        }
        if let Some(path) = path.strip_prefix("--baseline-out=") {
            baseline_path = Some(path);
            continue;
        }
        let pack = Tuning::from_ron(&fs::read_to_string(path).expect("read action pack"))
            .expect("parse action pack");
        assert!(pack.is_active(), "action pack must be an active ML model");
        packs.push(Arc::new(pack));
    }
    assert!(packs.len() >= 2, "self-play needs Rules and at least one ML action");
    assert!(watch_first.is_none() || record_all.is_none(), "choose live or archived recording");
    assert!((watch_first.is_none() && record_all.is_none()) || (opening_only && !order_actions && !action_table),
            "recorded self-play requires a fixed policy chosen at the opening");
    assert!(!combined_orders || order_actions, "combined orders require --meta-order-actions");
    assert!(!paired_flanks || combined_orders, "paired flanks require --meta-combined-orders");
    assert!(!reactive_flanks || combined_orders, "reactive flanks require --meta-combined-orders");
    assert!(!role_variants || reactive_flanks, "role variants require --meta-reactive-flanks");
    assert!(!formation_options || order_actions, "formation options require --meta-order-actions");
    assert!(order_ticks.is_none() || order_actions, "order ticks require --meta-order-actions");
    let order_ticks = order_ticks.unwrap_or(1);
    assert!(order_ticks > 0, "order ticks must be positive");
    assert!(!order_features || (order_actions && !action_table && trace_path != "-"),
        "order features require --meta-order-actions and a dedicated TSV output path");
    assert!(!opening_only || rules_opening_ticks == 0, "a committed opening cannot use a timed Rules opening");
    assert!(!action_table || trace_path != "-", "the action table needs a TSV output path");
    assert!(checkpoints.is_empty() || (action_table && order_actions),
            "opening checkpoints require --meta-action-table and --meta-order-actions");
    assert!(!include_context || order_features, "opening context requires --meta-order-features");
    assert!(action_plan.is_none() || (action_table && order_actions), "opening plan requires an order action table");
    assert!(!partial_plan || action_plan.is_some(), "partial opening plans require --meta-order-plan");
    assert!(!preview || !checkpoints.is_empty(), "opening preview requires checkpoints");
    assert!(!actor_trace || preview, "opening actor traces require an opening preview");
    assert!(!contact_trials || (action_table && action_plan.is_some() && checkpoints.is_empty()
            && checkpoint_mode.is_none() && !hash_end),
            "contact trials require an opening action plan and their own trace");
    assert!(!(hash_end || checkpoint_mode.is_some()) || (action_table && order_actions),
            "opening state hashes and saved checkpoints require an order action table");
    match checkpoint_mode.as_ref() {
        Some(opening_checkpoints::Mode::Save(_)) => assert!(preview && checkpoints.last().copied().unwrap_or_default() >= order_ticks,
                "save an opening preview only after all explicit orders end"),
        Some(opening_checkpoints::Mode::Resume(_)) => assert!(checkpoints.is_empty() && !preview,
                "resume requires a terminal action table without phase checkpoints"),
        None => {}
    }
    let actions = packs.len() + meta_order_count(order_actions, combined_orders, paired_flanks, reactive_flanks,
                                                 role_variants, formation_options);
    let learner = MetaPolicy::read(learner_path, actions);
    let opponent = (opponent_path != "rules").then(|| MetaPolicy::read(opponent_path, actions));
    let opponent_exploration = if baseline_path.is_some() || action_table { 0 } else { exploration / 2 };
    let league = MetaLeague {
        packs, learner, opponent, exploration, opponent_exploration, seed,
        save_trace: trace_path != "-", rules_opening_ticks, opening_only, order_actions, combined_orders, paired_flanks,
        reactive_flanks, role_variants, formation_options, order_ticks,
    };
    let split = if league.opponent.is_some() { Split::Train } else { Split::Holdout };
    assert!(baseline_path.is_none() || league.opponent.is_some(), "baseline requires a frozen opponent policy");
    let mut arenas =
        procedural_arenas_with_rosters(seed, variants, split, Deployment::Close, family, mixed_armies);
    arenas.extend(procedural_arenas_with_rosters(
        seed, variants, split, Deployment::Approach, family, mixed_armies,
    ));
    assert!(!arenas.is_empty(), "unknown meta family");
    let jobs: Vec<_> = arenas.iter().flat_map(|arena| [(arena, true), (arena, false)]).collect();
    if order_features {
        write_meta_order_features(&league, &jobs, trace_path, include_context);
        return;
    }
    if action_table {
        let plan = action_plan.map(|path| meta_opening_action_plan(path, &jobs, actions, partial_plan));
        if contact_trials {
            joint_actions::write_meta_contact_trials(&league, &jobs, trace_path, &plan.expect("opening plan"));
            println!("META_CONTACT_TRIALS {} {actions}", jobs.len());
            return;
        }
        let store = checkpoint_mode.map(|mode| opening_checkpoints::Store::open(mode, args));
        write_meta_action_table(&league, &jobs, trace_path, &checkpoints, plan.as_deref(), preview, store.as_ref(), hash_end, actor_trace);
        return;
    }
    if watch_first.is_some() {
        println!("META_PLAN\t{}", jobs.len());
    }
    if let Some(directory) = record_all {
        fs::create_dir_all(directory).expect("create self-play recording directory");
    }
    let report_progress = std::env::var_os("RTS_ML_BATTLE_PROGRESS").is_some();
    let results: Vec<_> = jobs
        .par_iter()
        .enumerate()
        .map(|(index, (arena, allied))| {
            let side = if *allied { "Allied" } else { "Enemy" };
            let result = if let Some(path) = watch_first.filter(|_| index == 0) {
                let mut send = |tick, end_hash: Option<u64>, progress: MatchOutcome| {
                    let hash = end_hash.map_or_else(|| "-".to_owned(), |value| value.to_string());
                    if report_progress {
                        println!("META_LIVE\t{}\t{side}\t{tick}\t{hash}\t{}", arena.name, progress.battle_progress());
                    } else {
                        println!("META_LIVE\t{}\t{side}\t{tick}\t{hash}", arena.name);
                    }
                };
                league.fight_recorded(arena, *allied, index, None, Some((path, Some(&mut send))))
            } else if let Some(directory) = record_all {
                let path = directory.join(format!("{}-{side}.rtsr", arena.name));
                let result = league.fight_recorded(arena, *allied, index, None, Some((&path, None)));
                assert!(!result.0.failed, "self-play check failed for {} / {side}", arena.name);
                result
            } else {
                league.fight(arena, *allied, index, None)
            };
            if watch_first.is_some() {
                let outcome = result.0;
                assert!(!outcome.failed, "self-play match failed for {}/{side}", arena.name);
                println!("META_MATCH\t{index}\t{}\t{side}\t{}\t{:.3}", arena.name, outcome.win, outcome.score);
            }
            result
        })
        .collect();
    let mut report = String::from(BATTLE_RESULT_HEADER);
    let mut trace = String::from("arena\tside\ttick\taction\treward\tfeatures\n");
    for ((arena, allied), (outcome, actions)) in jobs.iter().zip(results) {
        let side = if *allied { "Allied" } else { "Enemy" };
        let split_name = if split == Split::Train { "TRAIN" } else { "HOLDOUT" };
        append_match_result(&mut report, &arena.name, split_name, side, &outcome);
        for sample in actions {
            let features = &sample.features[..league.learner.feature_count];
            writeln!(
                trace,
                "{}\t{side}\t{}\t{}\t{}\t{features:?}",
                arena.name, sample.tick, sample.action, outcome.win
            ).unwrap();
        }
    }
    fs::write(report_path, report).expect("write self-play matches");
    if league.save_trace {
        fs::write(trace_path, trace).expect("write self-play trajectory");
    }
    if let Some(path) = baseline_path {
        let opponent = league.opponent.as_ref().expect("frozen baseline policy");
        let baseline = MetaLeague {
            packs: league.packs.clone(),
            learner: opponent.clone(),
            opponent: Some(opponent.clone()),
            seed,
            exploration: 0,
            opponent_exploration: 0,
            save_trace: false,
            rules_opening_ticks,
            opening_only,
            order_actions,
            combined_orders,
            paired_flanks,
            reactive_flanks,
            role_variants,
            formation_options,
            order_ticks,
        };
        let outcomes: Vec<_> = arenas
            .par_iter()
            .enumerate()
            .map(|(index, arena)| baseline.fight(arena, true, index, None).0)
            .collect();
        let mut csv = String::from("arena,side,win,score\n");
        // Both sides use one deterministic policy, so the opposite view is the inverse result.
        for (arena, outcome) in arenas.iter().zip(outcomes) {
            writeln!(csv, "{},Allied,{},{:.2}\n{},Enemy,{},{:.2}",
                arena.name, outcome.win, outcome.score, arena.name, -outcome.win, -outcome.score).unwrap();
        }
        fs::write(path, csv).expect("write self-play baseline outcomes");
    }
    println!("Completed {} mirrored matches", jobs.len());
}

fn main() {
    let report_progress = std::env::var_os("RTS_ML_BATTLE_PROGRESS").is_some();
    let workers = std::env::var("RTS_ML_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 64);
    // Terrain simulation on some layouts needs more stack than the default Rayon worker.
    let stack_bytes = std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .max(8 * 1024 * 1024);
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .stack_size(stack_bytes)
        .build_global()
        .expect("initialize skirmish training workers");

    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str);
    if matches!(mode, Some("--serve-battle-opening" | "--serve-battle-tactics")) {
        let result = if mode == Some("--serve-battle-tactics") {
            args.get(2).and_then(|ticks| ticks.parse::<u32>().ok()).filter(|&ticks| ticks > 0)
                .ok_or_else(|| io::Error::other("provide a positive decision interval"))
                .and_then(|ticks| opening_env::serve(&args[3..], Some(ticks)))
        } else {
            opening_env::serve(&args[2..], None)
        };
        result.unwrap_or_else(|error| {
            eprintln!("Battle worker: {error}");
            std::process::exit(1);
        });
        return;
    }
    if mode == Some("--inspect-match") {
        inspect_match(&args);
        return;
    }
    if mode == Some("--probe-fire-cadence") {
        probe_fire_cadence(&args);
        return;
    }
    if mode == Some("--export-target-pairs") {
        export_target_pairs(&args);
        return;
    }
    if mode == Some("--export-target-counterfactuals") {
        export_target_counterfactuals(&args);
        return;
    }
    if mode == Some("--replay-opening-ranks") {
        replay_opening_ranks(&args);
        return;
    }
    if mode == Some("--probe-squad-targets") {
        probe_squad_targets(&args);
        return;
    }
    if mode == Some("--export-maneuver-trials") {
        export_maneuver_trials(&args);
        return;
    }
    if mode == Some("--probe-contact-waypoints") {
        probe_contact_waypoints(&args);
        return;
    }
    if mode == Some("--probe-target-replay") {
        probe_target_replay(&args);
        return;
    }
    if mode == Some("--probe-joint-actions") {
        joint_actions::probe(&args);
        return;
    }
    if mode == Some("--probe-adaptive-contact") {
        joint_actions::probe_adaptive(&args);
        return;
    }
    if mode == Some("--benchmark-joint-actions") {
        joint_actions::benchmark(&args);
        return;
    }
    if mode == Some("--probe-formation") {
        formation::probe(&args);
        return;
    }
    if mode == Some("--benchmark-formation") {
        formation::benchmark(&args);
        return;
    }
    if mode == Some("--probe-plan-search") {
        formation::probe_search(&args);
        return;
    }
    if mode == Some("--probe-replan") {
        formation::probe_replan(&args);
        return;
    }
    if mode == Some("--benchmark-plan-search") {
        formation::benchmark_search(&args);
        return;
    }
    if mode == Some("--benchmark-contact-policy") {
        benchmark_contact_policy(&args);
        return;
    }
    if mode == Some("--rollout-meta") {
        rollout_meta(&args);
        return;
    }
    if matches!(
        mode,
        Some("--benchmark-laboratory" | "--benchmark-siege-extra" | "--benchmark-arc-extra")
    ) {
        let model = args.get(2).expect("ml ron path");
        let report = args.get(3).expect("csv path");
        let arenas = match mode {
            Some("--benchmark-siege-extra") => {
                let (seed, variants) = procedural_budget(&args, 4);
                siege_variants(seed, variants)
            }
            Some("--benchmark-arc-extra") => {
                let (seed, variants) = procedural_budget(&args, 4);
                arc_variants(seed, variants)
            }
            _ => laboratory_arenas(None),
        };
        assert!(!arenas.is_empty(), "no authored AI comparison scenarios");
        run_benchmark(&arenas, model, report, false);
        return;
    }
    if matches!(
        mode,
        Some("--benchmark" | "--benchmark-extra" | "--benchmark-mixed" | "--benchmark-approach" | "--benchmark-joint" | "--benchmark-family")
    ) {
        let ml_path = args.get(2).expect("ml ron path");
        let csv_path = args.get(3).expect("csv path");
        let mut arenas = if matches!(mode, Some("--benchmark" | "--benchmark-mixed" | "--benchmark-joint")) {
            build_arenas()
        } else {
            Vec::new()
        };
        if mode != Some("--benchmark") {
            let (seed, variants) = procedural_budget(&args, 4);
            let family = (mode == Some("--benchmark-family"))
                .then(|| args.get(6).expect("benchmark family").as_str());
            let deployment = match mode {
                Some("--benchmark-approach") => Deployment::Approach,
                Some("--benchmark-family") => match args.get(7).map(String::as_str) {
                    Some("close") => Deployment::Close,
                    Some("approach") => Deployment::Approach,
                    _ => panic!("family benchmark deployment must be close or approach"),
                },
                _ => Deployment::Close,
            };
            arenas.extend(procedural_arenas_for(seed, variants, Split::Holdout, deployment, family));
            assert!(!arenas.is_empty(), "unknown procedural family");
        }
        if mode == Some("--benchmark-joint") {
            let (seed, variants) = procedural_budget(&args, 6);
            arenas.extend(procedural_arenas(seed, variants, Split::Holdout, Deployment::Approach));
        }
        run_benchmark(&arenas, ml_path, csv_path, args.last().is_some_and(|flag| flag == "--opening-gate"));
        return;
    }

    let weights_only = mode == Some("--serve-weights");
    let mut arenas = if weights_only || mode == Some("--serve-family") {
        Vec::new()
    } else {
        build_arenas()
    };
    if matches!(mode, Some("--serve-diverse" | "--serve-approach" | "--serve-both" | "--serve-family")) {
        let (seed, variants) = procedural_budget(&args, 2);
        let family = (mode == Some("--serve-family"))
            .then(|| args.get(4).expect("procedural family").as_str());
        let deployment = match mode {
            Some("--serve-family") => args.get(5).expect("family deployment").as_str(),
            Some("--serve-approach") => "approach",
            Some("--serve-both") => "both",
            _ => "close",
        };
        let deployments: &[Deployment] = match deployment {
            "close" => &[Deployment::Close],
            "approach" => &[Deployment::Approach],
            "both" => &[Deployment::Close, Deployment::Approach],
            _ => panic!("unknown deployment {deployment}"),
        };
        for &deployment in deployments {
            arenas.extend(procedural_arenas_for(seed, variants, Split::Train, deployment, family));
        }
        assert!(!arenas.is_empty(), "unknown procedural family");
    }
    let version = std::env::var("RTS_ML_BATTLE_POLICY_VERSION")
        .map_or(1, |value| value.parse::<u32>().expect("policy version"));
    assert!(
        matches!(
            version,
            1 | FIRE_PRIORITY_VERSION | LEARNED_FLANK_VERSION | DISTRIBUTED_FOCUS_VERSION
                | APPROACH_FLANK_VERSION | GATED_APPROACH_VERSION | FIRE_PRIORITY_APPROACH_VERSION
                | PRE_CONTACT_APPROACH_VERSION
                | SNAPSHOT_FOCUS_APPROACH_VERSION
                | CONTACT_ORDER_APPROACH_VERSION
                | RULES_MOVEMENT_VERSION
                | ARTILLERY_SHIELD_EXIT_VERSION
                | ARTILLERY_STANDOFF_EXIT_VERSION
                | FIRE_THEN_MOVE_VERSION
                | SIEGE_FIRE_THEN_MOVE_VERSION
                | AIM_WAIT_VERSION
                | STRONG_AIM_WAIT_VERSION
                | SALVO_HYBRID_VERSION
        ),
        "unsupported policy version"
    );

    // Persistent `--serve` mode for PyTorch QAT + League Self-Play `sep-CMA-ES`
    let mut opponents: Vec<Arc<Tuning>> = vec![Arc::new(Tuning::disabled_zero())];
    let mut attempt_watch = AttemptWatch::from_env();
    let watch_arenas = std::cell::OnceCell::new();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    writeln!(
        out,
        "READY arenas={} param_dim={} match_trace={} watch_replay=1 watch_attempts=1 live_battle=1 batch_report=1",
        arenas.len(),
        PARAM_DIM,
        u8::from(!weights_only),
    )
    .unwrap();
    out.flush().unwrap();

    for line in stdin.lock().lines() {
        let line = line.expect("read line");
        let line = line.trim();
        if line.is_empty() || line == "QUIT" {
            break;
        }
        if let Some(rest) = line.strip_prefix("WATCH ") {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let view = if weights_only {
                    watch_arenas.get_or_init(|| {
                        procedural_arenas_for(20_261_123, 1, Split::Train, Deployment::Close, Some("ridge"))
                    })
                } else {
                    &arenas
                };
                record_training_duel(view, &opponents, rest, version)
            }));
            match result {
                Ok(Ok((arena, outcome))) => writeln!(out, "WATCHED\t{arena}\t{}\t{:.3}", outcome.win, outcome.score).unwrap(),
                Ok(Err(error)) => writeln!(out, "ERROR {error}").unwrap(),
                Err(_) => writeln!(out, "ERROR training replay simulation failed").unwrap(),
            }
            out.flush().unwrap();
        } else if let Some(rest) = line.strip_prefix("ADD_HOF ") {
            let vals = parse_vec(rest);
            opponents.push(Arc::new(tuning_from_vec(&vals, version)));
            // Keep opponent pool bounded: [Rules, most recent 2 HOF checkpoints]
            if opponents.len() > 3 {
                opponents.remove(1);
            }
            writeln!(out, "OK pool={}", opponents.len()).unwrap();
            out.flush().unwrap();
        } else if let Some((rest, trace, live, report_batch)) = line.strip_prefix("EVAL_BATCH_REPORT ").map(|rest| (rest, true, true, true))
            .or_else(|| line.strip_prefix("EVAL_BATCH_LIVE ").map(|rest| (rest, true, true, false)))
            .or_else(|| line.strip_prefix("EVAL_BATCH_TRACE ").map(|rest| (rest, true, false, false)))
            .or_else(|| line.strip_prefix("EVAL_BATCH ").map(|rest| (rest, false, false, false))) {
            if weights_only {
                writeln!(out, "ERROR weight worker has no arenas").unwrap();
                out.flush().unwrap();
                continue;
            }
            let cands: Vec<Arc<Tuning>> = rest
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|s| Arc::new(tuning_from_vec(&parse_vec(s), version)))
                .collect();
            let scores: Vec<(f64, f64)> = cands
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let watch = attempt_watch.as_mut().filter(|_| trace);
                    let mut report = |report: TrainReport<'_>| {
                        let (arena, opponent, allied, result, sample) = match report {
                            TrainReport::Planned(per_candidate) => {
                                if report_batch && i == 0 {
                                    writeln!(out, "MATCH_PLAN\t{}", per_candidate * cands.len()).unwrap();
                                    out.flush().unwrap();
                                }
                                return;
                            }
                            TrainReport::Match { arena, opponent, allied, result, sample } =>
                                (arena, opponent, allied, result, sample),
                            TrainReport::Live { arena, opponent, allied, ordinal, tick, end_hash, progress } => {
                                let side = if allied { "Allied" } else { "Enemy" };
                                let hash = end_hash.map_or_else(|| "-".into(), |hash| hash.to_string());
                                write!(out, "LIVE_BATTLE\t{ordinal}\t{arena}\t{side}\t{tick}\t{hash}").unwrap();
                                if report_batch {
                                    write!(out, "\t{i}\t{opponent}").unwrap();
                                }
                                if report_progress {
                                    write!(out, "\t{}", progress.battle_progress()).unwrap();
                                }
                                writeln!(out).unwrap();
                                out.flush().unwrap();
                                return;
                            }
                        };
                        let [alive, armed, damage, outcome] = result.score_parts;
                        writeln!(out, "MATCH\t{i}\t{opponent}\t{arena}\t{}\t{}\t{:.3}\t{}\t{}\t{}\t{}\t{:.6}\t{:.6}\t{alive:.3}\t{armed:.3}\t{damage:.3}\t{outcome:.3}\t{}",
                            if allied { "Allied" } else { "Enemy" }, result.win, result.score,
                            result.own_alive, result.opp_alive, result.own_armed, result.opp_armed,
                            result.own_dmg_pct, result.opp_dmg_pct, u8::from(result.failed)).unwrap();
                        if let Some(ordinal) = sample {
                            writeln!(out, "WATCH_SAMPLE\t{ordinal}\t{i}\t{opponent}\t{arena}\t{}\t{}\t{:.3}",
                                if allied { "Allied" } else { "Enemy" }, result.win, result.score).unwrap();
                        }
                        out.flush().unwrap();
                    };
                    let reporter = if trace { Some(&mut report as &mut MatchReporter<'_>) } else { None };
                    eval_candidate_train(&arenas, c.clone(), &opponents, watch, live, reporter)
                })
                .collect();
            write!(out, "SCORES ").unwrap();
            for (i, (sc, wr)) in scores.iter().enumerate() {
                if i > 0 {
                    write!(out, ";").unwrap();
                }
                write!(out, "{sc:.3}:{wr:.4}").unwrap();
            }
            writeln!(out).unwrap();
            out.flush().unwrap();
        } else if let Some(path) = line.strip_prefix("LOAD ") {
            let result = fs::read_to_string(path)
                .map_err(|error| error.to_string())
                .and_then(|contents| Tuning::from_ron(&contents))
                .and_then(|tuning| {
                    if tuning.effective_mode() == BattleAiMode::Hybrid && tuning.version == version {
                        Ok(tuning_vector(&tuning))
                    } else {
                        Err(format!("expected an enabled Hybrid checkpoint of version {version}"))
                    }
                });
            match result {
                Ok(values) => {
                    let values: Vec<_> = values.into_iter().map(|v| v.to_string()).collect();
                    writeln!(out, "LOADED {}", values.join(",")).unwrap();
                }
                Err(error) => writeln!(out, "ERROR {error}").unwrap(),
            }
            out.flush().unwrap();
        } else if let Some(rest) = line.strip_prefix("SAVE ") {
            let (path, payload) = rest.rsplit_once(' ').expect("save path and vector");
            let vals = parse_vec(payload);
            let tuning = tuning_from_vec(&vals, version);
            let ron = tuning.to_ron_string().expect("serialize battle-ai-ml ron");
            if let Some(p) = std::path::Path::new(path).parent() {
                let _ = fs::create_dir_all(p);
            }
            fs::write(path, ron).expect("write battle-ai-ml ron");
            writeln!(out, "SAVED {path}").unwrap();
            out.flush().unwrap();
        }
    }
}
