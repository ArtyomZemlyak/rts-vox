//! Counterfactual dataset collector and unseen holdout verifier for the live pure-integer
//! `SE(2) x C2` `DamageRouteHead` (`modding::walking_ml` / `sim_core::walking_ml`).

use fx::Fx;
use modding::range::RangeUnitKind;
use modding::walking_ml::Tuning;
use rayon::prelude::*;
use sim_core::blast::{
    battle::{commands::Command, Order},
    motion,
    walking_arenas::{
        evaluate_unit_arrival, materialize_arena_for_snapshot, remove_fixture_leg,
        remove_fixture_leg_without_debris, setup_seeded_surface_case_unissued, walker_slug,
        EngineSurface,
    },
    BlastRange,
};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct CaseSpec {
    surface: EngineSurface,
    walker: RangeUnitKind,
    leg: usize,
    offset: i32,
    without_debris: bool,
    reflected: bool,
    course_seed: u64,
}

#[derive(Clone, Copy)]
struct BranchOutcome {
    action: usize,
    arrived: bool,
    elapsed: u32,
    remaining_units: i32,
}

const SPIDER_FIT: &[(usize, i32, bool)] = &[
    (5, -68, false),
    (5, -36, false),
    (5, 36, false),
    (5, 68, false),
    (2, -58, false),
    (2, 58, false),
    (7, -58, false),
    (7, 58, false),
    (5, -58, true),
    (5, 58, true),
];

const SPIDER_BOULDERS_FIT: &[(usize, i32, bool)] = &[
    (6, -58, false),
    (7, 58, false),
    (6, 36, false),
    (7, -36, false),
    (6, -36, false),
    (7, 36, false),
    (6, 58, false),
    (7, -58, false),
    (6, -58, true),
    (7, 58, true),
];

const SPIDER_CHECK: &[(usize, i32, bool)] = &[
    (5, -58, false),
    (5, -28, false),
    (5, 28, false),
    (5, 58, false),
    (2, -45, false),
    (2, 45, false),
    (7, -45, false),
    (5, 48, true),
];

const SPIDER_BOULDERS_CHECK: &[(usize, i32, bool)] = &[
    (6, -64, false),
    (7, 64, false),
    (6, 32, false),
    (7, -32, false),
    (6, -24, false),
    (7, 24, false),
    (5, -48, false),
    (6, 48, true),
];

const STRIDER_FIT: &[(usize, i32, bool)] = &[
    (1, -48, false),
    (2, 48, false),
    (2, -48, true),
];

const STRIDER_CHECK: &[(usize, i32, bool)] = &[
    (1, -52, false),
    (2, 52, false),
];

fn reflected_leg(sim: &BlastRange, leg: usize) -> Option<usize> {
    let rigs = sim.units.first()?.motion.rigs();
    let hip = rigs.get(leg)?.hip;
    rigs.iter().position(|rig| {
        rig.hip.x == hip.x && rig.hip.y == hip.y && rig.hip.z == Fx::ZERO.sub(hip.z)
    })
}

fn build_case_plan(seed: u64, is_check: bool, max_recipes_per_surface: usize) -> Vec<CaseSpec> {
    let mut specs = Vec::new();
    let mut index = 0u64;
    for surface in EngineSurface::SEEDED_SURFACES {
        let spider_recipes = if is_check {
            if surface == EngineSurface::RockyBoulders {
                SPIDER_BOULDERS_CHECK
            } else {
                SPIDER_CHECK
            }
        } else if surface == EngineSurface::RockyBoulders {
            SPIDER_BOULDERS_FIT
        } else {
            SPIDER_FIT
        };
        for &(leg, offset, without_debris) in spider_recipes.iter().take(max_recipes_per_surface) {
            let course_seed = seed.wrapping_add(index * 2 + u64::from(is_check));
            index += 1;
            for reflected in [false, true] {
                specs.push(CaseSpec {
                    surface,
                    walker: RangeUnitKind::Spider,
                    leg,
                    offset: if reflected { -offset } else { offset },
                    without_debris,
                    reflected,
                    course_seed,
                });
            }
        }
        let strider_recipes = if is_check { STRIDER_CHECK } else { STRIDER_FIT };
        let strider_take = (max_recipes_per_surface / 3).max(1).min(strider_recipes.len());
        for &(leg, offset, without_debris) in strider_recipes.iter().take(strider_take) {
            let course_seed = seed.wrapping_add(10_000 + index * 2 + u64::from(is_check));
            index += 1;
            for reflected in [false, true] {
                specs.push(CaseSpec {
                    surface,
                    walker: RangeUnitKind::Strider,
                    leg,
                    offset: if reflected { -offset } else { offset },
                    without_debris,
                    reflected,
                    course_seed,
                });
            }
        }
    }
    specs
}

fn prepare_fixture(
    spec: CaseSpec,
) -> Option<(Vec<u8>, modding::explosion::ExplosionConfig, [i32; 2], [i8; 24], bool)> {
    let (mut sim, mut goal) = setup_seeded_surface_case_unissued(
        spec.surface,
        spec.walker,
        spec.course_seed,
        spec.reflected,
    )?;
    goal[1] = goal[1].checked_add(spec.offset)?;
    if !(12..sim.world.nz as i32 - 12).contains(&goal[1]) {
        return None;
    }
    let physical_leg = if spec.reflected {
        reflected_leg(&sim, spec.leg)?
    } else {
        spec.leg
    };
    let ok = if spec.without_debris {
        remove_fixture_leg_without_debris(&mut sim, 0, physical_leg)
    } else {
        remove_fixture_leg(&mut sim, 0, physical_leg)
    };
    if !ok {
        return None;
    }
    materialize_arena_for_snapshot(&mut sim, spec.surface);

    let u = &sim.units[0];
    let ctx = u
        .motion
        .damage_route_context(&sim.world, goal, &u.body, &sim.rubble)?;
    let snapshot = sim.snapshot();
    let config = sim.config;
    Some((
        snapshot,
        config,
        goal,
        ctx.features,
        ctx.back_short_waypoint.is_some(),
    ))
}

fn forced_action_tuning(base: &Tuning, action: usize) -> Arc<Tuning> {
    let mut t = base.clone();
    t.damage_route_margin = 0;
    t.damage_route_w1 = [0; 16 * 24];
    t.damage_route_b1 = [0; 16];
    t.damage_route_w2 = [0; 4 * 16];
    t.damage_route_b2 = match action {
        0 => [100, -100, -100, 0],
        1 => [-100, 100, -100, 0],
        2 => [-100, -100, 100, 0],
        _ => [100, -100, -100, 0],
    };
    Arc::new(t)
}

fn run_rollout(
    snapshot: &[u8],
    config: modding::explosion::ExplosionConfig,
    goal: [i32; 2],
    max_ticks: u32,
    policy: Arc<Tuning>,
) -> (bool, u32, i32) {
    let mut sim = BlastRange::restore(config, snapshot).expect("restore fixture");
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    sim.set_walking_ml_override(Some(policy));
    let started = sim.tick;
    sim.execute_command(Command::Order {
        actor: 0,
        order: Order::Move,
        destination: Some(goal),
    });
    let mut arrived = false;
    for _ in 0..max_ticks {
        sim.step();
        let u = &sim.units[0];
        if !u.status.alive {
            break;
        }
        if evaluate_unit_arrival(&u.motion, goal).arrived() {
            arrived = true;
            break;
        }
    }
    let u = &sim.units[0];
    let dx = Fx::from_int(goal[0] - u.motion.pos[0].to_int_trunc());
    let dz = Fx::from_int(goal[1] - u.motion.pos[2].to_int_trunc());
    let rem = dx
        .mul(dx)
        .add(dz.mul(dz))
        .sqrt()
        .add(Fx::from_ratio(1, 2))
        .to_int_trunc();
    (arrived, sim.tick - started, rem)
}

fn fmt_pct(num: usize, den: usize) -> String {
    let bp = (num as u128 * 10_000 + (den.max(1) as u128 / 2)) / den.max(1) as u128;
    format!("{}.{:02}", bp / 100, bp % 100)
}

pub fn collect_counterfactuals(
    out_path: &Path,
    seed: u64,
    is_check: bool,
    recipes_per_surface: usize,
    base_ron: Option<&Path>,
) -> io::Result<()> {
    let base = match base_ron {
        Some(path) => Tuning::from_ron(&fs::read_to_string(path).map_err(io::Error::other)?)
            .map_err(io::Error::other)?,
        None => motion::stock_walking_ml().clone(),
    };
    let specs = build_case_plan(seed, is_check, recipes_per_surface);
    println!(
        "Collecting DamageRouteHead counterfactuals: {} cases (seed={}, check={})...",
        specs.len(),
        seed,
        is_check
    );
    let expected = specs.len();
    let rows: Vec<String> = specs
        .into_par_iter()
        .map(|spec| {
            let (snapshot, config, goal, features, allow_back) =
                prepare_fixture(spec).unwrap_or_else(|| {
                    panic!(
                        "counterfactual fixture preparation failed for surface={} walker={} leg={} offset={} seed={}",
                        spec.surface.slug(),
                        walker_slug(spec.walker),
                        spec.leg,
                        spec.offset,
                        spec.course_seed,
                    )
                });
            let max_ticks = spec.surface.default_ticks();
            let max_action = if allow_back { 3 } else { 2 };
            let mut branches = Vec::with_capacity(max_action);
            for action in 0..max_action {
                let policy = forced_action_tuning(&base, action);
                let (arrived, elapsed, remaining_units) =
                    run_rollout(&snapshot, config, goal, max_ticks, policy);
                branches.push(BranchOutcome {
                    action,
                    arrived,
                    elapsed,
                    remaining_units,
                });
            }
            let feat_str = features
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let br_str = branches
                .iter()
                .map(|b| {
                    format!(
                        "{{\"action\":{},\"arrived\":{},\"elapsed\":{},\"remaining\":{}}}",
                        b.action, b.arrived, b.elapsed, b.remaining_units
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "{{\"surface\":\"{}\",\"walker\":\"{}\",\"leg\":{},\"offset\":{},\"without_debris\":{},\"reflected\":{},\"seed\":{},\"features\":[{}],\"branches\":[{}]}}",
                spec.surface.slug(),
                walker_slug(spec.walker),
                spec.leg,
                spec.offset,
                spec.without_debris,
                spec.reflected,
                spec.course_seed,
                feat_str,
                br_str
            )
        })
        .collect();
    assert_eq!(rows.len(), expected, "counterfactual collection must emit every declared case");

    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut writer = BufWriter::new(File::create(out_path)?);
    for row in &rows {
        writeln!(writer, "{row}")?;
    }
    writer.flush()?;
    println!("Wrote {} counterfactual rows to {}", rows.len(), out_path.display());
    Ok(())
}

pub fn evaluate_holdout(ron_path: &Path, seed: u64, recipes_per_surface: usize) -> io::Result<()> {
    let candidate = Arc::new(
        Tuning::from_ron(&fs::read_to_string(ron_path).map_err(io::Error::other)?)
            .map_err(io::Error::other)?,
    );
    let mut hybrid_no_route = (*candidate).clone();
    hybrid_no_route.damage_route_margin = 0;
    hybrid_no_route.damage_route_w1 = [0; 16 * 24];
    hybrid_no_route.damage_route_b1 = [0; 16];
    hybrid_no_route.damage_route_w2 = [0; 4 * 16];
    hybrid_no_route.damage_route_b2 = [0; 4];
    let hybrid_no_route = Arc::new(hybrid_no_route);
    let classical = Arc::new(Tuning::disabled_zero());

    let specs = build_case_plan(seed, true, recipes_per_surface);
    println!(
        "Evaluating unseen holdout ({} courses, seed={}) on {}...",
        specs.len(),
        seed,
        ron_path.display()
    );
    let expected = specs.len();
    let results: Vec<(String, String, bool, bool, bool)> = specs
        .into_par_iter()
        .map(|spec| {
            let (snapshot, config, goal, _, _) = prepare_fixture(spec).unwrap_or_else(|| {
                panic!(
                    "holdout fixture preparation failed for surface={} walker={} leg={} offset={} seed={}",
                    spec.surface.slug(),
                    walker_slug(spec.walker),
                    spec.leg,
                    spec.offset,
                    spec.course_seed,
                )
            });
            let max_ticks = spec.surface.default_ticks();
            let (c_arr, _, _) =
                run_rollout(&snapshot, config, goal, max_ticks, Arc::clone(&classical));
            let (h_arr, _, _) =
                run_rollout(&snapshot, config, goal, max_ticks, Arc::clone(&hybrid_no_route));
            let (m_arr, _, _) =
                run_rollout(&snapshot, config, goal, max_ticks, Arc::clone(&candidate));
            (
                spec.surface.slug().to_owned(),
                walker_slug(spec.walker).to_owned(),
                c_arr,
                h_arr,
                m_arr,
            )
        })
        .collect();

    let total = results.len();
    assert_eq!(total, expected, "holdout must evaluate every declared course");
    let c_tot = results.iter().filter(|r| r.2).count();
    let h_tot = results.iter().filter(|r| r.3).count();
    let m_tot = results.iter().filter(|r| r.4).count();
    println!(
        "OVERALL ({total} unseen courses): Classical={c_tot}/{total} ({}%), Hybrid_v5_base={h_tot}/{total} ({}%), Hybrid_v5+DamageRoute={m_tot}/{total} ({}%)",
        fmt_pct(c_tot, total),
        fmt_pct(h_tot, total),
        fmt_pct(m_tot, total),
    );
    let mut by_fam: BTreeMap<String, (usize, usize, usize, usize, usize)> = BTreeMap::new();
    for (fam, _, c, h, m) in &results {
        let e = by_fam.entry(fam.clone()).or_default();
        e.0 += 1;
        e.1 += usize::from(*c);
        e.2 += usize::from(*h);
        e.3 += usize::from(*m);
        if *h && !*m {
            e.4 += 1;
        }
    }
    for (fam, (n, c, h, m, reg_vs_base)) in &by_fam {
        println!(
            "  {fam:14}: Classical={c:2}/{n:2} | Base_Hybrid={h:2}/{n:2} | +DamageRoute={m:2}/{n:2} (delta_vs_base={:+}, reg_vs_base={reg_vs_base})",
            *m as isize - *h as isize
        );
    }
    let mut by_walker: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
    for (_, w, c, h, m) in &results {
        let e = by_walker.entry(w.clone()).or_default();
        e.0 += 1;
        e.1 += usize::from(*c);
        e.2 += usize::from(*h);
        e.3 += usize::from(*m);
    }
    for (w, (n, c, h, m)) in &by_walker {
        println!(
            "  Walker {w:8}: Classical={c:2}/{n:2} | Base_Hybrid={h:2}/{n:2} | +DamageRoute={m:2}/{n:2} (delta_vs_base={:+})",
            *m as isize - *h as isize
        );
    }
    Ok(())
}
