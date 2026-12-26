//! Headless CPU-cost microbenchmark for modular multi-lane railways (Phase 3.5).
//! Compares per-tick latency of a rail-free baseline against an active 4-lane
//! mainline carrying 4 rolling trains (12 cars + mounted turrets + crossings),
//! while verifying `Ledger::balanced()` every tick.

use fx::Fx;
use modding::{
    explosion::ExplosionConfig,
    rail::RangeRailLine,
    range::{RangeLayout, RangeUnitDef, RangeUnitKind},
};
use sim_core::blast::{battle::commands::Command, BlastRange};
use std::time::Instant;

fn make_arena(
    extra_units: Vec<RangeUnitDef>,
    rails: Vec<RangeRailLine>,
    start: bool,
) -> BlastRange {
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.size = [1024, 128, 1024];
    layout.ground_level = 16;
    layout.clear_min = [16, 16];
    layout.clear_max = [1008, 1008];
    layout.blocks.clear();
    layout.shields.clear();
    layout.course = None;
    layout.battle = true;
    layout.endless_battle = true;
    layout.rails = rails;
    layout.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: true,
            at: [100, 16, 100],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [900, 16, 100],
            weapon: None,
        },
    ];
    layout.units.extend(extra_units);
    let mut econ = modding::range_economy::RangeEconomy::stock();
    if let Some(b) = econ.balance.as_mut() {
        b.ai = None;
    }
    layout.economy = Some(econ);
    let mut r = BlastRange::with_layout(cfg, layout).unwrap();
    if start {
        r.start_battle().unwrap();
    }
    r
}

fn measure_ticks(r: &mut BlastRange, warmup: u32, samples: u32) -> (f64, f64) {
    for _ in 0..warmup {
        r.step();
    }
    let mut times_us = Vec::with_capacity(samples as usize);
    for _ in 0..samples {
        let t0 = Instant::now();
        r.step();
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        times_us.push(us);
        assert!(r.matter.economy.ledger.balanced());
    }
    times_us.sort_by(|a, b| a.total_cmp(b));
    let mean = times_us.iter().sum::<f64>() / times_us.len() as f64;
    let p95 = times_us[(times_us.len() * 95 / 100).min(times_us.len() - 1)];
    (mean, p95)
}

fn main() {
    let mut base_2u = make_arena(Vec::new(), Vec::new(), true);
    let (base2_mean, base2_p95) = measure_ticks(&mut base_2u, 20, 120);

    // Apples-to-apples rail-free baseline with 16 extra live units (18 total, matching 12 cars + 4 mounted turrets!).
    let parked_16: Vec<RangeUnitDef> = (0..16)
        .map(|i| RangeUnitDef {
            kind: RangeUnitKind::Tank,
            allied: true,
            at: [180 + (i % 4) * 140, 16, 220 + (i / 4) * 120],
            weapon: None,
        })
        .collect();
    let mut base_18u = make_arena(parked_16, Vec::new(), true);
    let (base18_mean, base18_p95) = measure_ticks(&mut base_18u, 20, 120);

    // Mounted TurretT1 emplacements that will bolt onto each train's RailDeck.
    let turrets: Vec<RangeUnitDef> = (0..4)
        .map(|i| RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            allied: true,
            at: [200 + i * 60, 16, 260],
            weapon: None,
        })
        .collect();
    let mut rail = make_arena(
        turrets,
        vec![
            RangeRailLine {
                waypoints: vec![[120, 16, 400], [520, 16, 400]],
                lanes: 4,
                allied: true,
                prebuilt: true,
            },
            RangeRailLine {
                waypoints: vec![[520, 16, 400], [900, 16, 400]],
                lanes: 4,
                allied: true,
                prebuilt: true,
            },
        ],
        true,
    );
    rail.execute_command(Command::AddRailCrossing { edge: 0, s: 220 });

    // Spawn 4 simultaneous trains sharing the 4-lane mainline (12 cars + 4 mounted turrets = 18 units total!).
    for i in 0..4u32 {
        let tid = rail
            .spawn_rail_train_at(
                true,
                1,
                0,
                Fx::from_int(80 + (i as i32) * 20),
                1,
                &[
                    (RangeUnitKind::RailLoco, 1, 2),
                    (RangeUnitKind::RailWagon, 1, 2),
                    (RangeUnitKind::RailDeck, 1, 2),
                ],
            )
            .expect("spawn bench train");
        let deck_uid = rail.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .cars[2]
            .unit_id;
        let turret_uid = 2 + i as usize;
        assert_eq!(
            rail.execute_command(Command::MountOnRailDeck {
                deck: deck_uid,
                building: turret_uid,
                offset: [0, 16, 0],
                yaw: 0,
            }),
            sim_core::blast::battle::commands::Outcome::Applied
        );
        rail.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 1,
            target_s: 340,
        });
    }

    let (rail_mean, rail_p95) = measure_ticks(&mut rail, 10, 120);
    let pure_rail_delta = rail_mean - base18_mean;
    println!(
        "rail-bench (120 ticks, 4-lane mainline, 4 trains / 12 cars + 4 mounted turrets + crossing):\n  rail-free  2u: mean={:.1}us (p95 {:.1}us)\n  rail-free 18u: mean={:.1}us (p95 {:.1}us)\n  rail      18u: mean={:.1}us (p95 {:.1}us)\n  pure rail delta (18u vs 18u): {:+.1}us ({:+.3} ms/tick)",
        base2_mean,
        base2_p95,
        base18_mean,
        base18_p95,
        rail_mean,
        rail_p95,
        pure_rail_delta,
        pure_rail_delta / 1000.0
    );

    // Realistic heavy logistics scale (`P1-17`): four 4-lane rail corridors + 1-lane borer spur,
    // 16 active trains (32 rolling-stock cars + 4 crossings + active RailBorer boring rock) + 80 allied ground units
    // parked cleanly in the south staging yard (off-track so trains roll without ramming parked allies).
    let mut heavy_units: Vec<RangeUnitDef> = Vec::new();
    for i in 0..80i32 {
        heavy_units.push(RangeUnitDef {
            kind: RangeUnitKind::Tank,
            allied: true,
            at: [120 + (i % 20) * 68, 16, 920 + (i / 20) * 72],
            weapon: None,
        });
    }
    let build_heavy_layout = |with_rails: bool| {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [1536, 128, 1280];
        layout.ground_level = 16;
        layout.clear_min = [16, 16];
        layout.clear_max = [1520, 1264];
        layout.blocks = vec![modding::range::RangeBlock {
            min: [764, 16, 720],
            max: [1100, 80, 840],
            material: 17,
        }];
        layout.shields.clear();
        layout.course = None;
        layout.battle = true;
        layout.endless_battle = true;
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [100, 16, 100],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: false,
                at: [1400, 16, 100],
                weapon: None,
            },
        ];
        layout.units.extend(heavy_units.clone());
        let mut econ = modding::range_economy::RangeEconomy::stock();
        if let Some(b) = econ.balance.as_mut() {
            b.ai = None;
        }
        layout.economy = Some(econ);
        if with_rails {
            // Four 4-lane corridors (edges 0..4) + 1-lane borer spur (edge 4) into the ore mountain.
            layout.rails = vec![
                RangeRailLine {
                    waypoints: vec![[120, 16, 240], [1120, 16, 240]],
                    lanes: 4,
                    allied: true,
                    prebuilt: true,
                },
                RangeRailLine {
                    waypoints: vec![[120, 16, 380], [1120, 16, 380]],
                    lanes: 4,
                    allied: true,
                    prebuilt: true,
                },
                RangeRailLine {
                    waypoints: vec![[120, 16, 520], [1120, 16, 520]],
                    lanes: 4,
                    allied: true,
                    prebuilt: true,
                },
                RangeRailLine {
                    waypoints: vec![[120, 16, 660], [1120, 16, 660]],
                    lanes: 4,
                    allied: true,
                    prebuilt: true,
                },
                RangeRailLine {
                    waypoints: vec![[120, 16, 780], [760, 16, 780]],
                    lanes: 1,
                    allied: true,
                    prebuilt: true,
                },
            ];
        } else {
            layout.rails.clear();
        }
        layout
    };
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut heavy_base = BlastRange::with_layout(cfg.clone(), build_heavy_layout(false)).unwrap();
    heavy_base.start_battle().unwrap();
    let (heavy_base_mean, heavy_base_p95) = measure_ticks(&mut heavy_base, 10, 60);

    let mut heavy = BlastRange::with_layout(cfg, build_heavy_layout(true)).unwrap();
    heavy.start_battle().unwrap();
    for idx in 0..4u16 {
        heavy.execute_command(Command::AddRailCrossing {
            edge: idx,
            s: 440,
        });
    }
    // 15 moving consists on the 4-lane corridors + 1 active RailBorer boring rock = 16 trains!
    for edge in 0..4u16 {
        let count = if edge < 3 { 4 } else { 3 };
        for lane in 0..count {
            let tid = heavy
                .spawn_rail_train_at(
                    true,
                    1,
                    edge,
                    Fx::from_int(140 + i32::from(lane) * 20),
                    1,
                    &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
                )
                .expect("spawn heavy bench train");
            heavy.execute_command(Command::DispatchTrain {
                train: tid,
                target_edge: edge,
                target_s: 920,
            });
        }
    }
    let borer_tid = heavy
        .spawn_rail_train_at(
            true,
            1,
            4,
            Fx::from_int(600),
            1,
            &[(RangeUnitKind::RailBorer, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .expect("spawn bench borer");
    heavy.execute_command(Command::ToggleRailBore {
        train: borer_tid,
        enabled: true,
    });
    let (heavy_mean, heavy_p95) = measure_ticks(&mut heavy, 10, 60);
    let heavy_delta = heavy_mean - heavy_base_mean;
    println!(
        "rail-bench heavy scale (60 ticks, 16 trains / 32 cars + active RailBorer + 4 crossings + 82 ground units):\n  rail-free 82u: mean={:.1}us ({:.3} ms/tick), p95={:.1}us ({:.3} ms/tick)\n  rail+82u (114u): mean={:.1}us ({:.3} ms/tick), p95={:.1}us ({:.3} ms/tick)\n  16-train+borer delta: {:+.1}us ({:+.3} ms/tick)",
        heavy_base_mean,
        heavy_base_mean / 1000.0,
        heavy_base_p95,
        heavy_base_p95 / 1000.0,
        heavy_mean,
        heavy_mean / 1000.0,
        heavy_p95,
        heavy_p95 / 1000.0,
        heavy_delta,
        heavy_delta / 1000.0
    );
}
