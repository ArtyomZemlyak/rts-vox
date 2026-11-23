//! Accelerated headless self-play rollout worker & benchmark for Tactical `INT8` Battle AI
//! (`TargetHead: 24 -> 20 -> 4`, `SCReLU`, `WGSL dot4I8Packed`-compatible).
//!
//! Modes:
//! - `--serve` : Stdin/stdout league self-play batch server for `scripts/train_battle_ai_ml.py`
//!   (supports playing against `Rules` AND a Hall-of-Fame pool of past ML checkpoints!).
//! - `--benchmark <ml_ron> <report_csv>` : Symmetric `ML vs Rules` evaluation (both Allied and
//!   Enemy sides) across all 4 training arenas + 2 strict unseen holdout arenas.

use modding::battle_ai_ml::{BattleAiMode, RawLayer, Tuning, TGT_HID, TGT_IN, TGT_OUT};
use modding::explosion::ExplosionConfig;
use modding::range::{
    RangeBlock, RangeLayout, RangeMound, RangeShieldDef, RangeUnitDef, RangeUnitKind,
};
use rayon::prelude::*;
use sim_core::blast::BlastRange;
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::sync::Arc;

const FLOOR: i32 = 16;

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

struct SkirmishArena {
    name: &'static str,
    split: Split,
    snapshot: Vec<u8>,
    ticks: u32,
}

fn build_arenas() -> Vec<SkirmishArena> {
    let cfg = config();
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
        .map(|(name, split, layout, ticks)| {
            let mut r = BlastRange::with_layout(cfg.clone(), layout)
                .unwrap_or_else(|e| panic!("arena {name} build failed: {e}"));
            r.set_physics_workers(1);
            assert!(r.set_ai_vs_ai(true), "arena {name} set_ai_vs_ai failed");
            r.start_battle()
                .unwrap_or_else(|e| panic!("arena {name} start_battle failed: {e}"));
            let snapshot = r.snapshot();
            SkirmishArena {
                name,
                split,
                snapshot,
                ticks,
            }
        })
        .collect()
}

fn tuning_from_vec(vals: &[i32]) -> Tuning {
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
        version: 1,
        target_weight_milli: vals[off].clamp(150, 360),
        los_block_penalty: vals[off + 1].clamp(380, 780),
        focus_bonus: vals[off + 2].clamp(550, 1150),
        wounded_finish_bonus: vals[off + 3].clamp(350, 900),
        kite_threshold: vals[off + 4].clamp(36, 84),
        flank_threshold: vals[off + 5].clamp(56, 92),
        cover_threshold: vals[off + 6].clamp(22, 42),
        kite_step: vals[off + 7].clamp(120, 220),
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

#[derive(Clone, Copy, Debug)]
struct MatchOutcome {
    score: f64,
    own_alive: i32,
    opp_alive: i32,
    own_dmg_pct: f64,
    opp_dmg_pct: f64,
    win: i32, // +1 win, 0 draw, -1 loss
}

fn eval_match(
    arena: &SkirmishArena,
    cand: Arc<Tuning>,
    opp: Arc<Tuning>,
    cand_is_allied: bool,
) -> MatchOutcome {
    let mut r = BlastRange::restore(config(), &arena.snapshot).expect("restore skirmish snapshot");
    r.set_physics_workers(1);
    if cand_is_allied {
        r.set_battle_ai_ml_overrides(Some(cand), Some(opp));
    } else {
        r.set_battle_ai_ml_overrides(Some(opp), Some(cand));
    }

    for _ in 0..arena.ticks {
        r.step();
        // Early-exit once either side has no living armed combat units left!
        let mut a_armed = 0;
        let mut e_armed = 0;
        for (id, u) in r.units.iter().enumerate() {
            if u.status.alive && u.status.weapon {
                if r.allied(id) {
                    a_armed += 1;
                } else {
                    e_armed += 1;
                }
            }
        }
        if a_armed == 0 || e_armed == 0 {
            break;
        }
    }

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
        let orig = sim_core::battle_ai_ml::unit_solid_voxels(u)
            .saturating_add(u.removed.len())
            .max(1);
        let dmg = if !u.status.alive {
            1.0
        } else {
            (u.removed.len() as f64 / orig as f64).min(1.0)
        };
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

    let score = (own_alive - opp_alive) as f64 * 120.0
        + (own_armed - opp_armed) as f64 * 50.0
        + (opp_dmg_pct - own_dmg_pct) * 140.0
        + (win as f64) * 100.0;

    MatchOutcome {
        score,
        own_alive,
        opp_alive,
        own_dmg_pct,
        opp_dmg_pct,
        win,
    }
}

fn eval_candidate_train(
    arenas: &[SkirmishArena],
    cand: Arc<Tuning>,
    opponents: &[Arc<Tuning>],
) -> (f64, f64) {
    let train_arenas: Vec<&SkirmishArena> =
        arenas.iter().filter(|a| a.split == Split::Train).collect();
    let mut jobs = Vec::new();
    for (ai, arena) in train_arenas.iter().enumerate() {
        for (oi, opp) in opponents.iter().enumerate() {
            // Symmetric side-swap against primary opponent (Rules); alternating side against HOF pool for speed!
            if oi == 0 {
                jobs.push((arena, opp.clone(), true));
                jobs.push((arena, opp.clone(), false));
            } else {
                let side = (ai + oi) % 2 == 0;
                jobs.push((arena, opp.clone(), side));
            }
        }
    }
    let results: Vec<MatchOutcome> = jobs
        .par_iter()
        .map(|(arena, opp, side)| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                eval_match(arena, cand.clone(), opp.clone(), *side)
            }))
            .unwrap_or(MatchOutcome {
                score: -600.0,
                own_alive: 0,
                opp_alive: 3,
                own_dmg_pct: 1.0,
                opp_dmg_pct: 0.0,
                win: -1,
            })
        })
        .collect();
    let n = results.len().max(1) as f64;
    let mean_score = results.iter().map(|r| r.score).sum::<f64>() / n;
    let win_rate = results
        .iter()
        .map(|r| match r.win {
            1 => 1.0,
            0 => 0.5,
            _ => 0.0,
        })
        .sum::<f64>()
        / n;
    (mean_score, win_rate)
}

fn run_benchmark(arenas: &[SkirmishArena], ml_path: &str, csv_path: &str) {
    let ml_src = fs::read_to_string(ml_path).expect("read ml ron");
    let ml = Arc::new(Tuning::from_ron(&ml_src).expect("parse ml ron"));
    let rules = Arc::new(Tuning::disabled_zero());

    let mut csv = String::from(
        "arena,split,side,ml_alive,rules_alive,ml_dmg_pct,rules_dmg_pct,win,score\n",
    );
    println!(
        "{:<30} | {:<7} | {:<7} | alive ml:ru | dmg%  ml : ru  | res  | score",
        "arena", "split", "side"
    );

    let mut train_scores = Vec::new();
    let mut hold_scores = Vec::new();
    let mut total_wins = 0;
    let mut total_draws = 0;
    let mut total_losses = 0;

    for arena in arenas {
        let sp = match arena.split {
            Split::Train => "TRAIN",
            Split::Holdout => "HOLDOUT",
        };
        for &(side_name, cand_allied) in &[("Allied", true), ("Enemy", false)] {
            let out = eval_match(arena, ml.clone(), rules.clone(), cand_allied);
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
            csv.push_str(&format!(
                "{},{},{},{},{},{:.4},{:.4},{},{:.2}\n",
                arena.name,
                sp,
                side_name,
                out.own_alive,
                out.opp_alive,
                out.own_dmg_pct,
                out.opp_dmg_pct,
                out.win,
                out.score
            ));
        }
    }

    let mean_tr = train_scores.iter().sum::<f64>() / train_scores.len().max(1) as f64;
    let mean_ho = hold_scores.iter().sum::<f64>() / hold_scores.len().max(1) as f64;
    println!(
        "\nSUMMARY ML vs Rules: W/D/L = {total_wins}/{total_draws}/{total_losses} | train_mean={mean_tr:+.1} | holdout_mean={mean_ho:+.1}"
    );
    if let Some(p) = std::path::Path::new(csv_path).parent() {
        let _ = fs::create_dir_all(p);
    }
    fs::write(csv_path, csv).expect("write benchmark csv");
}

fn parse_vec(s: &str) -> Vec<i32> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| x.trim().parse::<i32>().expect("int param"))
        .collect()
}

fn main() {
    rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build_global()
        .ok();

    let args: Vec<String> = std::env::args().collect();
    let arenas = build_arenas();

    if args.get(1).map(String::as_str) == Some("--benchmark") {
        let ml_path = args.get(2).expect("ml ron path");
        let csv_path = args.get(3).expect("csv path");
        run_benchmark(&arenas, ml_path, csv_path);
        return;
    }

    // Persistent `--serve` mode for PyTorch QAT + League Self-Play `sep-CMA-ES`
    let mut opponents: Vec<Arc<Tuning>> = vec![Arc::new(Tuning::disabled_zero())];
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    writeln!(
        out,
        "READY arenas={} param_dim={}",
        arenas.len(),
        PARAM_DIM
    )
    .unwrap();
    out.flush().unwrap();

    for line in stdin.lock().lines() {
        let line = line.expect("read line");
        let line = line.trim();
        if line.is_empty() || line == "QUIT" {
            break;
        }
        if let Some(rest) = line.strip_prefix("ADD_HOF ") {
            let vals = parse_vec(rest);
            opponents.push(Arc::new(tuning_from_vec(&vals)));
            // Keep opponent pool bounded: [Rules, most recent 2 HOF checkpoints]
            if opponents.len() > 3 {
                opponents.remove(1);
            }
            writeln!(out, "OK pool={}", opponents.len()).unwrap();
            out.flush().unwrap();
        } else if let Some(rest) = line.strip_prefix("EVAL_BATCH ") {
            let cands: Vec<Arc<Tuning>> = rest
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|s| Arc::new(tuning_from_vec(&parse_vec(s))))
                .collect();
            let scores: Vec<(f64, f64)> = cands
                .iter()
                .map(|c| eval_candidate_train(&arenas, c.clone(), &opponents))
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
        } else if let Some(rest) = line.strip_prefix("SAVE ") {
            let mut parts = rest.splitn(2, ' ');
            let path = parts.next().expect("save path");
            let vals = parse_vec(parts.next().expect("save vec"));
            let tuning = tuning_from_vec(&vals);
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
