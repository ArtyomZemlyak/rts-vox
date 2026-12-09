//! Pure Rust simulator oracle & persistent batch rollout worker for the
//! PyTorch QAT + `pycma` (`sep-CMA-ES`) locomotion training pipeline (`scripts/train_walking_ml.py`).
//!
//! Modes:
//! - `--dump-oracle <path.tsv>` : Generates exact fixed-point (`Q32.32` / `i8`) simulator
//!   feature-and-oracle supervision datasets across morphologies, terrains, limb-loss, and shoves
//!   for PyTorch Quantization-Aware Training (`STE` + `AdamW`).
//! - `--serve` : Persistent stdin/stdout batch evaluation server used by `pycma` (`CMA-ES`) for
//!   closed-loop multi-tick rollout optimization on the real deterministic `Motion::step` engine.
//! - `--benchmark <ron_path> <report_csv>` : Full A/B comparison (`disabled_zero` vs `<ron_path>`)
//!   across all 18 training scenarios + 6 strict unseen holdout scenarios (including an unseen
//!   6-legged Hexapod morphology `rigs.len() == 6`).

use fx::{angle, Fx};
use modding::range::RangeUnitKind;
use modding::walking_ml::{
    Tuning, FOOT_HID, FOOT_IN, FOOT_OUT, LEG_EMB, LEG_HID, LEG_IN, LIMP_HULL_HID, LIMP_HULL_IN,
    LIMP_HULL_OUT, LIMP_LEG_HID, LIMP_LEG_IN, LIMP_LEG_OUT, MOTOR_HID, MOTOR_IN, MOTOR_OUT,
};
use nav::vehicle::{Changed, Rubble};
use phys::V3;
use rayon::prelude::*;
use sim_core::walking_ml::{
    build_leg_features, encode_reason, fx_ratio_i8, hull_tilt_and_rate_local, summarize_body,
};
use sim_core::{
    blast::{
        battle::{commands::Command, Order},
        motion::Motion,
        BlastRange,
    },
    gait::Gait,
    mobility::Mobility,
    range_replay::Tape,
};
use std::fs::{self, File};
use std::io::{self, BufRead, BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use voxel::{Generator, UnitBody, World};

#[path = "walking_lab/attempts.rs"]
mod attempt_recording;
use attempt_recording::{Attempts, LiveAttempt};
use sim_core::blast::walking_arenas::{
    evaluate_unit_arrival, materialize_arena_for_snapshot, remove_fixture_leg,
    setup_surface_case_unissued, EngineSurface,
};
#[path = "walking_lab/scored_courses.rs"]
mod scored_courses;
use scored_courses::ScoredCourses;
#[path = "walking_lab/rl_episode.rs"]
mod rl_episode;
#[path = "walking_lab/damage_routes.rs"]
mod damage_routes;

fn write_atomic_ron(path: &Path, ron_text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
    write_atomic(path, &staging, ron_text.as_bytes(), true)
}

fn write_atomic(path: &Path, staging: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let mut file = if replace {
        fs::File::create(staging)?
    } else {
        // Claim the ordinal through rename, including when another worker shares the directory.
        fs::File::create_new(staging)?
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| {
        if !replace && path.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "attempt already exists",
            ));
        }
        for retry in 0..=5 {
            match fs::rename(staging, path) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && retry < 5 => {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                result => return result,
            }
        }
        unreachable!()
    });
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}

fn verify_tape(tape: &Tape) -> io::Result<Vec<u8>> {
    let bytes = tape.encode();
    verify_tape_bytes(&bytes)?;
    Ok(bytes)
}

fn verify_tape_bytes(bytes: &[u8]) -> io::Result<()> {
    let tape = Tape::decode(bytes).ok_or_else(|| io::Error::other("invalid attempt tape"))?;
    let mut replay = BlastRange::restore(tape.config, &tape.snapshot)
        .ok_or_else(|| io::Error::other("cannot restore attempt snapshot"))?;
    for record in &tape.records {
        while replay.tick < record.assigned_tick {
            replay.step();
        }
        if replay.execute_command(record.command) != record.outcome {
            return Err(io::Error::other(format!(
                "command outcome mismatch at {}",
                replay.tick
            )));
        }
    }
    while replay.tick < tape.end {
        replay.step();
    }
    let actual = replay.state_hash();
    if actual != tape.end_hash {
        return Err(io::Error::other(format!(
            "attempt end hash mismatch: {actual:016x} != {:016x}",
            tape.end_hash
        )));
    }
    Ok(())
}

const FLOOR: i32 = 16;

#[derive(Clone, Copy)]
enum TerrainKind {
    TerracedHills { seed: i32 },
    CraterField { seed: i32 },
    LedgeSlalom { seed: i32 },
    GentleUneven { seed: i32 },
}

struct CourseGen {
    kind: TerrainKind,
    clear_pts: Vec<[i32; 2]>,
}

impl CourseGen {
    fn is_near_spawn_or_goal(&self, x: i32, z: i32) -> bool {
        self.clear_pts.iter().any(|p| {
            let dx = x - p[0];
            let dz = z - p[1];
            dx * dx + dz * dz < 36 * 36
        })
    }

    fn height(&self, x: i32, z: i32) -> i32 {
        if self.is_near_spawn_or_goal(x, z) {
            return FLOOR;
        }
        match self.kind {
            TerrainKind::TerracedHills { seed } => {
                let s = seed * 17;
                let d1 = (2 * (x - (330 + s % 19)) + (z - 360)).abs();
                let h1 = ((10 - d1 / 9).max(0) / 2) * 2;
                let d2 = (2 * (x - (430 - s % 23)) - (z - 400)).abs();
                let h2 = ((11 - d2 / 10).max(0) / 2) * 2;
                let ripple = if ((x + s) / 11 + (z - s) / 13) % 5 == 0 {
                    1
                } else {
                    0
                };
                FLOOR + h1.max(h2) + ripple
            }
            TerrainKind::CraterField { seed } => {
                let centers = [
                    [310 + (seed * 7) % 15, 376 + (seed * 5) % 13, 18, 5],
                    [366 - (seed * 11) % 15, 392 - (seed * 3) % 13, 20, 6],
                    [422 + (seed * 13) % 15, 372 + (seed * 9) % 13, 19, 5],
                    [392, 428 + (seed * 7) % 11, 17, 4],
                ];
                let mut h = FLOOR;
                for c in centers {
                    let dx = x - c[0];
                    let dz = z - c[1];
                    let r2 = dx * dx + dz * dz;
                    let rad = c[2];
                    let depth = c[3];
                    if r2 < rad * rad {
                        let drop = depth - (r2 * depth) / (rad * rad).max(1);
                        h = h.min(FLOOR - drop);
                    } else if r2 < (rad + 5) * (rad + 5) {
                        h = h.max(FLOOR + 2);
                    }
                }
                h.max(6)
            }
            TerrainKind::LedgeSlalom { seed } => {
                let shift = (seed * 11) % 16;
                let mut h = FLOOR;
                if (316..344).contains(&x) && z < 394 + shift {
                    h = FLOOR + 4;
                }
                if (384..414).contains(&x) && z > 370 - shift {
                    h = FLOOR + 4;
                }
                if ((x + z + seed * 3) / 10) % 7 == 0 {
                    h += 1;
                }
                h
            }
            TerrainKind::GentleUneven { seed } => {
                let wave = (((x + seed * 13) / 14 + (z - seed * 7) / 16) % 4).abs();
                let bump = if wave == 0 {
                    2
                } else if wave == 2 {
                    1
                } else {
                    0
                };
                FLOOR + bump
            }
        }
    }
}

impl Generator for CourseGen {
    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        Some(self.height(x as i32, z as i32) as u32)
    }

    fn batches_columns(&self) -> bool {
        true
    }

    fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
        if max[1] <= 5 {
            Some(1)
        } else if min[1] >= 36 {
            Some(0)
        } else {
            None
        }
    }

    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        u16::from((y as i32) < self.height(x as i32, z as i32))
    }

    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        out.fill(0);
        let h = self.height(x as i32, z as i32);
        for (dy, slot) in out.iter_mut().enumerate() {
            if y0 as i32 + dy as i32 >= h {
                break;
            }
            *slot = 1;
        }
    }
}

/// Unseen 6-legged Hexapod morphology (`rigs.len() == 6`) with alternating insectoid tripods.
fn build_hexapod_body() -> UnitBody {
    let mut body = voxel::unit::spider();
    assert_eq!(body.legs.len(), 8);
    // Spider legs are interleaved by row `(hx in [22, 34, 54, 66], hz in [24, 56])`:
    //   0=(22,24) RL, 1=(22,56) RR, 2=(34,24) MidL, 3=(34,56) MidR, 6=(66,24) FL, 7=(66,56) FR.
    // Spider gait offsets are `[0, 50, 25, 75]`:
    //   Tripod A (0%):  RL (sup=2, +75 -> 0%), MidR (sup=1, +50 -> 0%), FL (sup=0, +0 -> 0%)
    //   Tripod B (50%): RR (sup=3, +75 -> 50%), MidL (sup=0, +50 -> 50%), FR (sup=1, +0 -> 50%)
    let mut hex_legs = Vec::with_capacity(6);
    for (keep_idx, center_mid, support, phase_shift_pct) in [
        (0usize, false, 2u8, 75u8),
        (1usize, false, 3u8, 75u8),
        (2usize, true, 0u8, 50u8),
        (3usize, true, 1u8, 50u8),
        (6usize, false, 0u8, 0u8),
        (7usize, false, 1u8, 0u8),
    ] {
        let mut leg = body.legs[keep_idx];
        if center_mid {
            let dx = 44i16 - leg.hip.0;
            leg.hip.0 += dx;
            leg.knee.0 += dx;
            leg.ankle.0 += dx;
        }
        leg.support = support;
        leg.phase_shift_pct = phase_shift_pct;
        hex_legs.push(leg);
    }
    body.legs = hex_legs;
    body
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SuiteSplit {
    TrainIntact,
    TrainDamaged,
    HoldoutUnseen,
}

struct Scenario {
    name: &'static str,
    split: SuiteSplit,
    kind: RangeUnitKind,
    body: Arc<UnitBody>,
    world: World,
    spawn: [i32; 3],
    waypoints: Vec<(u32, [i32; 2])>,
    ticks: u32,
    lost_legs: Vec<usize>,
    buckled_legs: Vec<usize>,
    shoves: Vec<(u32, [i32; 3], u64)>,
    initial_motion: Option<Motion>,
}

#[derive(Clone, Default)]
struct RolloutStats {
    score: f64,
    net_progress: f64,
    reached_final: bool,
    arrival_tick: u32,
    stall_ticks: u32,
    window_rejections: u32,
    mean_tilt_rad: f64,
    max_tilt_rad: f64,
    stance_slip_sum: f64,
    ik_residual_sum: f64,
    unreachable_ticks: u32,
    belly_scrapes: u32,
}

fn fx_to_f64(v: Fx) -> f64 {
    v.raw() as f64 / ((1u64 << 32) as f64)
}

impl Scenario {
    fn prepare(&mut self) {
        let rubble = Rubble::new();
        let changed = Changed::default();
        let mut m = Motion::new(self.spawn, self.kind, &self.body);
        m.enabled = true;
        m.set_walking_ml_override(Some(Arc::new(Tuning::disabled_zero())));
        for t in 0..10 {
            m.step(
                &self.world,
                &self.body,
                true,
                true,
                Mobility::intact(true),
                &[],
                t,
                98,
                &rubble,
                &changed,
            );
        }
        for &li in &self.lost_legs {
            if li < m.legs_lost.len() {
                m.legs_lost[li] = true;
            }
        }
        for &li in &self.buckled_legs {
            if li < m.legs_buckled.len() {
                m.legs_buckled[li] = true;
            }
        }
        for &(wt, goal) in &self.waypoints {
            if wt == 0 {
                let _ = m.move_to(&self.world, goal, &self.body, &[], &rubble);
            }
        }
        m.set_walking_ml_override(None);
        self.initial_motion = Some(m);
    }

    fn evaluate(&self, tuning: Arc<Tuning>) -> RolloutStats {
        let rubble = Rubble::new();
        let changed = Changed::default();
        let mut m = self.initial_motion.as_ref().unwrap().clone();
        m.set_walking_ml_override(Some(tuning));

        let total_legs = m.rigs().len().max(1);
        let healthy_legs = m
            .legs_lost
            .iter()
            .zip(&m.legs_buckled)
            .filter(|(a, b)| !**a && !**b)
            .count();
        let traction = Fx::from_ratio(healthy_legs.max(1) as i32, total_legs as i32);
        let mobility = Mobility::intact(true).with_traction(traction);

        let final_goal = self.waypoints.last().unwrap().1;
        let start_pos = [fx_to_f64(m.pos[0]), fx_to_f64(m.pos[2])];
        let mut current_goal = self.waypoints[0].1;
        let mut prev_pos = start_pos;
        let mut prev_world_ankle: Vec<Option<V3>> = vec![None; m.feet.len()];
        let mut prev_planted: Vec<bool> = vec![false; m.feet.len()];

        let cruise_step = (m.speed.max(1) as f64 / (sim_core::TICKS_PER_SECOND as f64))
            * (healthy_legs.max(1) as f64 / total_legs as f64);

        let mut stats = RolloutStats {
            arrival_tick: self.ticks,
            ..RolloutStats::default()
        };
        let mut tilt_sum = 0.0;
        let mut active_ticks = 0u32;
        let mut waypoint_progress_sum = 0.0;

        for tick in 0..self.ticks {
            for &(wt, goal) in &self.waypoints {
                if wt > 0 && wt == tick {
                    current_goal = goal;
                    let _ = m.move_to(&self.world, goal, &self.body, &[], &rubble);
                }
            }
            for &(st, rel_burst, ns) in &self.shoves {
                if st == tick {
                    let burst = [
                        m.pos[0].to_int_trunc() + rel_burst[0],
                        m.pos[1].to_int_trunc() + rel_burst[1],
                        m.pos[2].to_int_trunc() + rel_burst[2],
                    ];
                    m.impulse(&self.body, burst, ns);
                }
            }

            let before_goal_dist = {
                let dx = current_goal[0] as f64 - fx_to_f64(m.pos[0]);
                let dz = current_goal[1] as f64 - fx_to_f64(m.pos[2]);
                (dx * dx + dz * dz).sqrt()
            };

            m.step(
                &self.world,
                &self.body,
                true,
                true,
                mobility,
                &[],
                tick + 10,
                98,
                &rubble,
                &changed,
            );

            let pos = [fx_to_f64(m.pos[0]), fx_to_f64(m.pos[2])];
            let after_goal_dist = {
                let dx = current_goal[0] as f64 - pos[0];
                let dz = current_goal[1] as f64 - pos[1];
                (dx * dx + dz * dz).sqrt()
            };
            waypoint_progress_sum += before_goal_dist - after_goal_dist;

            let step_len = ((pos[0] - prev_pos[0]).powi(2) + (pos[1] - prev_pos[1]).powi(2)).sqrt();
            prev_pos = pos;

            let is_last_segment = current_goal == final_goal;
            if is_last_segment
                && (after_goal_dist <= (m.arrival.max(6) as f64) || m.destination.is_none())
            {
                stats.reached_final = true;
                stats.arrival_tick = tick + 1;
                break;
            }

            active_ticks += 1;
            if tick >= 6 && step_len < cruise_step * 0.06 && after_goal_dist > 10.0 {
                stats.stall_ticks += 1;
            }
            stats.window_rejections += m.last_window_rejections;

            let up_y = fx_to_f64(m.hull.up.y).clamp(-1.0, 1.0);
            let tilt = up_y.acos();
            tilt_sum += tilt;
            stats.max_tilt_rad = stats.max_tilt_rad.max(tilt);

            let floor_here = self
                .world
                .soil_height(
                    pos[0].round().clamp(1.0, 760.0) as u32,
                    pos[1].round().clamp(1.0, 760.0) as u32,
                )
                .unwrap_or(FLOOR as u32) as f64;
            if fx_to_f64(m.hull.y) < floor_here + 0.35 {
                stats.belly_scrapes += 1;
            }

            let root = m.frame(&self.body);
            for (i, (foot, rig)) in m.feet.iter().zip(m.rigs()).enumerate() {
                if m.legs_lost[i] || m.legs_buckled[i] {
                    continue;
                }
                let Some(contact) = foot.contact else {
                    continue;
                };
                let d = contact.pos.sub(root.base);
                let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                if (foot.planted() || foot.departing()) && !rig.contact_reachable(local) {
                    stats.unreachable_ticks += 1;
                }
                let solved = rig.solve_contact(local).ankle;
                let res_sq = fx_to_f64(local.sub(solved).len_sq());
                if foot.planted() {
                    stats.ik_residual_sum += res_sq.sqrt();
                }
                let world_ankle = root
                    .base
                    .add(root.x.scale(solved.x))
                    .add(root.y.scale(solved.y))
                    .add(root.z.scale(solved.z));
                if prev_planted[i] && foot.planted() {
                    if let Some(prev_a) = prev_world_ankle[i] {
                        let slip = fx_to_f64(world_ankle.sub(prev_a).len_sq()).sqrt();
                        if slip > 0.08 {
                            stats.stance_slip_sum += slip;
                        }
                    }
                }
                prev_world_ankle[i] = Some(world_ankle);
                prev_planted[i] = foot.planted();
            }
        }

        stats.mean_tilt_rad = if active_ticks > 0 {
            tilt_sum / (active_ticks as f64)
        } else {
            0.0
        };
        stats.net_progress = waypoint_progress_sum;

        let arrival_bonus = if stats.reached_final {
            45.0 + 0.35 * ((self.ticks.saturating_sub(stats.arrival_tick)) as f64)
        } else {
            0.0
        };
        let tilt_excess = (stats.mean_tilt_rad - 0.05).max(0.0) * 75.0
            + (stats.max_tilt_rad - 0.20).max(0.0) * 35.0;

        stats.score = 1.25 * stats.net_progress + arrival_bonus
            - 0.65 * (stats.stall_ticks as f64)
            - 0.14 * (stats.window_rejections as f64)
            - tilt_excess
            - 1.80 * stats.stance_slip_sum
            - 0.90 * stats.ik_residual_sum
            - 1.40 * (stats.unreachable_ticks as f64)
            - 4.00 * (stats.belly_scrapes as f64);

        stats
    }
}

fn make_world(kind: TerrainKind, clear_pts: Vec<[i32; 2]>) -> World {
    World::new(
        768,
        448,
        768,
        4096,
        Box::new(CourseGen { kind, clear_pts }),
    )
}

fn build_all_scenarios() -> Vec<Scenario> {
    let commander = Arc::new(voxel::unit::commander());
    let walker04 = Arc::new(voxel::unit::walker04());
    let strider = Arc::new(voxel::unit::strider());
    let spider = Arc::new(voxel::unit::spider());
    let hexapod = Arc::new(build_hexapod_body());

    let mut s = Vec::new();

    // Intact Rough Terrain, Crater Rims, Ledges & Hard Turns (8)
    s.push(Scenario {
        name: "intact_strider_hills_turn",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 1 },
            vec![[260, 360], [450, 410], [390, 480]],
        ),
        spawn: [260, FLOOR, 360],
        waypoints: vec![(0, [450, 410]), (95, [390, 480])],
        ticks: 185,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_spider_craters_rims",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Spider,
        body: spider.clone(),
        world: make_world(
            TerrainKind::CraterField { seed: 2 },
            vec![[256, 380], [468, 388]],
        ),
        spawn: [256, FLOOR, 380],
        waypoints: vec![(0, [468, 388])],
        ticks: 190,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_walker04_hills_turn",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Walker04,
        body: walker04.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 3 },
            vec![[256, 368], [452, 396], [396, 476]],
        ),
        spawn: [256, FLOOR, 368],
        waypoints: vec![(0, [452, 396]), (105, [396, 476])],
        ticks: 195,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_commander_craters_turn",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Commander,
        body: commander.clone(),
        world: make_world(
            TerrainKind::CraterField { seed: 4 },
            vec![[276, 380], [430, 392], [396, 452]],
        ),
        spawn: [276, FLOOR, 380],
        waypoints: vec![(0, [430, 392]), (115, [396, 452])],
        ticks: 205,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_strider_ledge_slalom",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::LedgeSlalom { seed: 5 },
            vec![[264, 384], [464, 384]],
        ),
        spawn: [264, FLOOR, 384],
        waypoints: vec![(0, [464, 384])],
        ticks: 175,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_spider_hills_zigzag",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Spider,
        body: spider.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 6 },
            vec![[264, 360], [440, 420], [360, 476]],
        ),
        spawn: [264, FLOOR, 360],
        waypoints: vec![(0, [440, 420]), (100, [360, 476])],
        ticks: 190,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_walker04_craters",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Walker04,
        body: walker04.clone(),
        world: make_world(
            TerrainKind::CraterField { seed: 7 },
            vec![[256, 384], [468, 384]],
        ),
        spawn: [256, FLOOR, 384],
        waypoints: vec![(0, [468, 384])],
        ticks: 185,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "intact_commander_ledge_slalom",
        split: SuiteSplit::TrainIntact,
        kind: RangeUnitKind::Commander,
        body: commander.clone(),
        world: make_world(
            TerrainKind::LedgeSlalom { seed: 8 },
            vec![[280, 384], [436, 384]],
        ),
        spawn: [280, FLOOR, 384],
        waypoints: vec![(0, [436, 384])],
        ticks: 195,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });

    // Combat Limb-Loss & Blast Shove Recovery (10)
    s.push(Scenario {
        name: "limp_strider_3leg_missing_fl",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 11 },
            vec![[270, 384], [450, 384]],
        ),
        spawn: [270, FLOOR, 384],
        waypoints: vec![(0, [450, 384])],
        ticks: 175,
        lost_legs: vec![0],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_strider_3leg_missing_rr_turn",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 12 },
            vec![[270, 372], [420, 396], [450, 448]],
        ),
        spawn: [270, FLOOR, 372],
        waypoints: vec![(0, [420, 396]), (90, [450, 448])],
        ticks: 180,
        lost_legs: vec![3],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_strider_3leg_buckled_fr",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 13 },
            vec![[270, 380], [440, 390]],
        ),
        spawn: [270, FLOOR, 380],
        waypoints: vec![(0, [440, 390])],
        ticks: 175,
        lost_legs: vec![],
        buckled_legs: vec![2],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_strider_2leg_diagonal",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 14 },
            vec![[280, 384], [430, 384]],
        ),
        spawn: [280, FLOOR, 384],
        waypoints: vec![(0, [430, 384])],
        ticks: 170,
        lost_legs: vec![0, 3],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_spider_6leg_missing_fl_quadrant",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Spider,
        body: spider.clone(),
        world: make_world(
            TerrainKind::CraterField { seed: 15 },
            vec![[264, 384], [456, 384]],
        ),
        spawn: [264, FLOOR, 384],
        waypoints: vec![(0, [456, 384])],
        ticks: 185,
        lost_legs: vec![0, 2],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_spider_5leg_asymmetric_turn",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Spider,
        body: spider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 16 },
            vec![[264, 372], [420, 396], [448, 452]],
        ),
        spawn: [264, FLOOR, 372],
        waypoints: vec![(0, [420, 396]), (95, [448, 452])],
        ticks: 185,
        lost_legs: vec![0, 1, 4],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "limp_spider_4leg_heavy_damage",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Spider,
        body: spider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 17 },
            vec![[270, 384], [444, 384]],
        ),
        spawn: [270, FLOOR, 384],
        waypoints: vec![(0, [444, 384])],
        ticks: 180,
        lost_legs: vec![0, 2, 3],
        buckled_legs: vec![6],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "shove_strider_blast_crosswind",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Strider,
        body: strider.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 18 },
            vec![[270, 384], [454, 384]],
        ),
        spawn: [270, FLOOR, 384],
        waypoints: vec![(0, [454, 384])],
        ticks: 170,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![
            (25, [0, 4, -14], 420_000),
            (75, [0, 4, 14], 420_000),
            (125, [-8, 4, -12], 360_000),
        ],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "shove_walker04_blast_hills",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Walker04,
        body: walker04.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 19 },
            vec![[260, 384], [456, 384]],
        ),
        spawn: [260, FLOOR, 384],
        waypoints: vec![(0, [456, 384])],
        ticks: 180,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![(35, [0, 12, -28], 3_800_000), (95, [0, 12, 28], 3_800_000)],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "shove_commander_blast_turn",
        split: SuiteSplit::TrainDamaged,
        kind: RangeUnitKind::Commander,
        body: commander,
        world: make_world(
            TerrainKind::GentleUneven { seed: 20 },
            vec![[280, 384], [428, 404]],
        ),
        spawn: [280, FLOOR, 384],
        waypoints: vec![(0, [428, 404])],
        ticks: 180,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![(30, [0, 6, -16], 900_000), (90, [0, 6, 16], 900_000)],
        initial_motion: None,
    });

    // Strict Holdout Suite: Unseen 6-Leg Hexapod + Unseen Limb-Loss & Seeds (6)
    s.push(Scenario {
        name: "holdout_hexapod6_intact_hills",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Spider,
        body: hexapod.clone(),
        world: make_world(
            TerrainKind::TerracedHills { seed: 41 },
            vec![[264, 376], [456, 396]],
        ),
        spawn: [264, FLOOR, 376],
        waypoints: vec![(0, [456, 396])],
        ticks: 185,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "holdout_hexapod6_5leg_missing_fl",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Spider,
        body: hexapod.clone(),
        world: make_world(
            TerrainKind::GentleUneven { seed: 42 },
            vec![[268, 384], [452, 384]],
        ),
        spawn: [268, FLOOR, 384],
        waypoints: vec![(0, [452, 384])],
        ticks: 185,
        lost_legs: vec![0],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "holdout_hexapod6_4leg_missing_left_pair",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Spider,
        body: hexapod,
        world: make_world(
            TerrainKind::CraterField { seed: 43 },
            vec![[268, 384], [448, 384]],
        ),
        spawn: [268, FLOOR, 384],
        waypoints: vec![(0, [448, 384])],
        ticks: 185,
        lost_legs: vec![2, 4],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "holdout_strider_3leg_missing_rl_craters",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Strider,
        body: strider,
        world: make_world(
            TerrainKind::CraterField { seed: 44 },
            vec![[268, 384], [448, 384]],
        ),
        spawn: [268, FLOOR, 384],
        waypoints: vec![(0, [448, 384])],
        ticks: 185,
        lost_legs: vec![1],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "holdout_spider_6leg_missing_rr_quadrant_hills",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Spider,
        body: spider,
        world: make_world(
            TerrainKind::TerracedHills { seed: 45 },
            vec![[268, 376], [452, 396]],
        ),
        spawn: [268, FLOOR, 376],
        waypoints: vec![(0, [452, 396])],
        ticks: 185,
        lost_legs: vec![5, 7],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });
    s.push(Scenario {
        name: "holdout_walker04_ledge_slalom_unseen",
        split: SuiteSplit::HoldoutUnseen,
        kind: RangeUnitKind::Walker04,
        body: walker04,
        world: make_world(
            TerrainKind::LedgeSlalom { seed: 46 },
            vec![[256, 384], [468, 384]],
        ),
        spawn: [256, FLOOR, 384],
        waypoints: vec![(0, [468, 384])],
        ticks: 190,
        lost_legs: vec![],
        buckled_legs: vec![],
        shoves: vec![],
        initial_motion: None,
    });

    s.par_iter_mut().for_each(Scenario::prepare);
    s
}

fn decode_genome(vals: &[i32]) -> Tuning {
    let mut cur = 0usize;
    let mut next_i32 = |lo: i32, hi: i32| -> i32 {
        let v = vals[cur];
        cur += 1;
        v.clamp(lo, hi)
    };

    let motor_weight_milli = next_i32(0, 2000);
    let foothold_weight_milli = next_i32(0, 2000);
    let limp_sway_max_pct = next_i32(0, 75);
    let limp_speed_min_pct = next_i32(40, 100);
    let limp_stance_bias_max_pct = next_i32(0, 45);
    let limp_lift_max_pct = next_i32(100, 180);
    let limp_deadline_bias_max_milli = next_i32(0, 4000);

    fn take_w<const N: usize>(vals: &[i32], cur: &mut usize) -> [i8; N] {
        let mut out = [0i8; N];
        for slot in &mut out {
            *slot = vals[*cur].clamp(-127, 127) as i8;
            *cur += 1;
        }
        out
    }
    fn take_b<const N: usize>(vals: &[i32], cur: &mut usize) -> [i16; N] {
        let mut out = [0i16; N];
        for slot in &mut out {
            *slot = vals[*cur].clamp(-16_384, 16_384) as i16;
            *cur += 1;
        }
        out
    }

    let leg_w1 = take_w::<{ LEG_HID * LEG_IN }>(vals, &mut cur);
    let leg_b1 = take_b::<LEG_HID>(vals, &mut cur);
    let leg_w2 = take_w::<{ LEG_EMB * LEG_HID }>(vals, &mut cur);
    let leg_b2 = take_b::<LEG_EMB>(vals, &mut cur);

    let motor_w1 = take_w::<{ MOTOR_HID * MOTOR_IN }>(vals, &mut cur);
    let motor_b1 = take_b::<MOTOR_HID>(vals, &mut cur);
    let motor_w2 = take_w::<{ MOTOR_OUT * MOTOR_HID }>(vals, &mut cur);
    let motor_b2 = take_b::<MOTOR_OUT>(vals, &mut cur);

    let foot_w1 = take_w::<{ FOOT_HID * FOOT_IN }>(vals, &mut cur);
    let foot_b1 = take_b::<FOOT_HID>(vals, &mut cur);
    let foot_w2 = take_w::<{ FOOT_OUT * FOOT_HID }>(vals, &mut cur);
    let foot_b2 = take_b::<FOOT_OUT>(vals, &mut cur);

    let limp_hull_w1 = take_w::<{ LIMP_HULL_HID * LIMP_HULL_IN }>(vals, &mut cur);
    let limp_hull_b1 = take_b::<LIMP_HULL_HID>(vals, &mut cur);
    let limp_hull_w2 = take_w::<{ LIMP_HULL_OUT * LIMP_HULL_HID }>(vals, &mut cur);
    let limp_hull_b2 = take_b::<LIMP_HULL_OUT>(vals, &mut cur);

    let limp_leg_w1 = take_w::<{ LIMP_LEG_HID * LIMP_LEG_IN }>(vals, &mut cur);
    let limp_leg_b1 = take_b::<LIMP_LEG_HID>(vals, &mut cur);
    let limp_leg_w2 = take_w::<{ LIMP_LEG_OUT * LIMP_LEG_HID }>(vals, &mut cur);
    let limp_leg_b2 = take_b::<LIMP_LEG_OUT>(vals, &mut cur);

    assert_eq!(cur, vals.len(), "genome length mismatch");

    let t = Tuning {
        enabled: true,
        mode: modding::walking_ml::LocomotionMode::Hybrid,
        motor_weight_milli,
        foothold_weight_milli,
        limp_sway_max_pct,
        limp_speed_min_pct,
        limp_stance_bias_max_pct,
        limp_lift_max_pct,
        limp_deadline_bias_max_milli,
        leg_w1,
        leg_b1,
        leg_w2,
        leg_b2,
        motor_w1,
        motor_b1,
        motor_w2,
        motor_b2,
        foot_w1,
        foot_b1,
        foot_w2,
        foot_b2,
        limp_hull_w1,
        limp_hull_b1,
        limp_hull_w2,
        limp_hull_b2,
        limp_leg_w1,
        limp_leg_b1,
        limp_leg_w2,
        limp_leg_b2,
        ..sim_core::blast::motion::stock_walking_ml().clone()
    };
    t.validate().expect("decoded Tuning must pass validate()");
    t
}

fn encode_genome(t: &Tuning) -> Vec<i32> {
    let mut out = Vec::with_capacity(2185);
    out.extend_from_slice(&[
        t.motor_weight_milli,
        t.foothold_weight_milli,
        t.limp_sway_max_pct,
        t.limp_speed_min_pct,
        t.limp_stance_bias_max_pct,
        t.limp_lift_max_pct,
        t.limp_deadline_bias_max_milli,
    ]);
    fn push_wb(out: &mut Vec<i32>, w: &[i8], b: &[i16]) {
        out.extend(w.iter().map(|&v| i32::from(v)));
        out.extend(b.iter().map(|&v| i32::from(v)));
    }
    push_wb(&mut out, &t.leg_w1, &t.leg_b1);
    push_wb(&mut out, &t.leg_w2, &t.leg_b2);
    push_wb(&mut out, &t.motor_w1, &t.motor_b1);
    push_wb(&mut out, &t.motor_w2, &t.motor_b2);
    push_wb(&mut out, &t.foot_w1, &t.foot_b1);
    push_wb(&mut out, &t.foot_w2, &t.foot_b2);
    push_wb(&mut out, &t.limp_hull_w1, &t.limp_hull_b1);
    push_wb(&mut out, &t.limp_hull_w2, &t.limp_hull_b2);
    push_wb(&mut out, &t.limp_leg_w1, &t.limp_leg_b1);
    push_wb(&mut out, &t.limp_leg_w2, &t.limp_leg_b2);
    assert_eq!(out.len(), 2185);
    out
}

fn score_counterfactual_horizon(
    m_start: &Motion,
    sc: &Scenario,
    start_tick: u32,
    horizon: u32,
    mobility: Mobility,
    mut current_goal: [i32; 2],
    cruise_step: f64,
    tuning: Arc<Tuning>,
) -> f64 {
    let rubble = Rubble::new();
    let changed = Changed::default();
    let mut m = m_start.clone();
    m.set_walking_ml_override(Some(tuning));

    let final_goal = sc.waypoints.last().unwrap().1;
    let mut prev_pos = [fx_to_f64(m.pos[0]), fx_to_f64(m.pos[2])];
    let mut prev_world_ankle: Vec<Option<V3>> = vec![None; m.feet.len()];
    let mut prev_planted: Vec<bool> = vec![false; m.feet.len()];

    let end_tick = (start_tick + horizon).min(sc.ticks);
    let mut prog_sum = 0.0;
    let mut stalls = 0u32;
    let mut rej = 0u32;
    let mut tilt_pen = 0.0;
    let mut max_tilt = 0.0f64;
    let mut slip_sum = 0.0;
    let mut ik_res_sum = 0.0;
    let mut unreach = 0u32;
    let mut scrapes = 0u32;
    let mut arrival_bonus = 0.0;

    for tick in start_tick..end_tick {
        for &(wt, goal) in &sc.waypoints {
            if wt > 0 && wt == tick {
                current_goal = goal;
                let _ = m.move_to(&sc.world, goal, &sc.body, &[], &rubble);
            }
        }
        for &(st, rel_burst, ns) in &sc.shoves {
            if st == tick {
                let burst = [
                    m.pos[0].to_int_trunc() + rel_burst[0],
                    m.pos[1].to_int_trunc() + rel_burst[1],
                    m.pos[2].to_int_trunc() + rel_burst[2],
                ];
                m.impulse(&sc.body, burst, ns);
            }
        }
        let before_dist = {
            let dx = current_goal[0] as f64 - fx_to_f64(m.pos[0]);
            let dz = current_goal[1] as f64 - fx_to_f64(m.pos[2]);
            (dx * dx + dz * dz).sqrt()
        };
        m.step(
            &sc.world,
            &sc.body,
            true,
            true,
            mobility,
            &[],
            tick + 10,
            98,
            &rubble,
            &changed,
        );
        let pos = [fx_to_f64(m.pos[0]), fx_to_f64(m.pos[2])];
        let after_dist = {
            let dx = current_goal[0] as f64 - pos[0];
            let dz = current_goal[1] as f64 - pos[1];
            (dx * dx + dz * dz).sqrt()
        };
        prog_sum += before_dist - after_dist;
        let step_len = ((pos[0] - prev_pos[0]).powi(2) + (pos[1] - prev_pos[1]).powi(2)).sqrt();
        prev_pos = pos;

        if current_goal == final_goal
            && (after_dist <= (m.arrival.max(6) as f64) || m.destination.is_none())
        {
            arrival_bonus = 6.0 + 0.35 * ((end_tick - tick) as f64);
            break;
        }
        if tick >= 6 && step_len < cruise_step * 0.06 && after_dist > 10.0 {
            stalls += 1;
        }
        rej += m.last_window_rejections;

        let tilt = fx_to_f64(m.hull.up.y).clamp(-1.0, 1.0).acos();
        tilt_pen += (tilt - 0.05).max(0.0) * 0.55;
        max_tilt = max_tilt.max(tilt);

        let floor_here = sc
            .world
            .soil_height(
                pos[0].round().clamp(1.0, 760.0) as u32,
                pos[1].round().clamp(1.0, 760.0) as u32,
            )
            .unwrap_or(FLOOR as u32) as f64;
        if fx_to_f64(m.hull.y) < floor_here + 0.35 {
            scrapes += 1;
        }

        let root = m.frame(&sc.body);
        for (i, (foot, rig)) in m.feet.iter().zip(m.rigs()).enumerate() {
            if m.legs_lost[i] || m.legs_buckled[i] {
                continue;
            }
            let Some(contact) = foot.contact else {
                continue;
            };
            let d = contact.pos.sub(root.base);
            let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
            if (foot.planted() || foot.departing()) && !rig.contact_reachable(local) {
                unreach += 1;
            }
            let solved = rig.solve_contact(local).ankle;
            let res_sq = fx_to_f64(local.sub(solved).len_sq());
            if foot.planted() {
                ik_res_sum += res_sq.sqrt();
            }
            let world_ankle = root
                .base
                .add(root.x.scale(solved.x))
                .add(root.y.scale(solved.y))
                .add(root.z.scale(solved.z));
            if prev_planted[i] && foot.planted() {
                if let Some(prev_a) = prev_world_ankle[i] {
                    let slip = fx_to_f64(world_ankle.sub(prev_a).len_sq()).sqrt();
                    if slip > 0.08 {
                        slip_sum += slip;
                    }
                }
            }
            prev_world_ankle[i] = Some(world_ankle);
            prev_planted[i] = foot.planted();
        }
    }

    1.25 * prog_sum + arrival_bonus
        - 0.65 * (stalls as f64)
        - 0.14 * (rej as f64)
        - (tilt_pen + (max_tilt - 0.20).max(0.0) * 8.0)
        - 1.80 * slip_sum
        - 0.90 * ik_res_sum
        - 1.40 * (unreach as f64)
        - 4.00 * (scrapes as f64)
}

fn make_motor_probe(u: [i8; 6], odd_feat: Option<(usize, i8)>) -> Tuning {
    let mut t = Tuning::disabled_zero().with_mode(modding::walking_ml::LocomotionMode::Hybrid);
    t.motor_weight_milli = 540;
    t.octo_motor_weight_milli = 160;
    for j in [0usize, 1, 3, 4, 5] {
        t.motor_b2[j] = i16::from(u[j]);
    }
    if u[2] != 0 {
        if let Some((idx_star, val)) = odd_feat {
            let v_abs = i32::from(val).abs();
            if v_abs >= 2 {
                // Quadratic SCReLU polarization: `(64 + s)^2 >> 7 - (64 - s)^2 >> 7 == 2 * s`.
                let w1_mag = ((24 * 64) / v_abs).clamp(1, 127) as i8;
                let w1_signed = if val >= 0 { w1_mag } else { -w1_mag };
                t.motor_w1[idx_star] = w1_signed;
                t.motor_b1[0] = 64;
                let s = ((i32::from(w1_signed) * i32::from(val)) >> 6).max(1);
                t.motor_w2[2 * MOTOR_HID] = ((i32::from(u[2]) * 64) / s).clamp(-127, 127) as i8;
            }
        }
    }
    t
}

fn make_limp_probe(
    k_ff: f64,
    k_p: f64,
    k_d: f64,
    spd_bias: i8,
    lift_bias: i8,
    ankle_gain: f64,
    dd_bias: i8,
) -> Tuning {
    let mut t = Tuning::disabled_zero().with_mode(modding::walking_ml::LocomotionMode::Hybrid);
    t.limp_sway_max_pct = 58;
    t.limp_speed_min_pct = 64;
    t.limp_stance_bias_max_pct = 14;
    t.limp_lift_max_pct = 128;
    t.limp_deadline_bias_max_milli = 850;

    let q_i8 = |g: f64| -> i8 { (g * 24.0).round().clamp(-120.0, 120.0) as i8 };

    // Pitch closed-loop channel (`x[10]=quad_com_x`, `x[12]=up_hx`, `x[14]=du_hx`) via hidden units 0 & 1:
    let wx_ff = q_i8(-k_ff);
    let wx_p = q_i8(k_p);
    let wx_d = q_i8(k_d);
    t.limp_hull_b1[0] = 64;
    t.limp_hull_w1[10] = wx_ff;
    t.limp_hull_w1[12] = wx_p;
    t.limp_hull_w1[14] = wx_d;
    t.limp_hull_b1[1] = 64;
    t.limp_hull_w1[LIMP_HULL_IN + 10] = -wx_ff;
    t.limp_hull_w1[LIMP_HULL_IN + 12] = -wx_p;
    t.limp_hull_w1[LIMP_HULL_IN + 14] = -wx_d;
    t.limp_hull_w2[LIMP_HULL_HID] = 85;
    t.limp_hull_w2[LIMP_HULL_HID + 1] = -85;

    // Roll closed-loop channel (`x[11]=quad_com_z`, `x[13]=up_hz`, `x[15]=du_hz`) via antisymmetrized unit 2:
    t.limp_hull_b1[2] = 64;
    t.limp_hull_w1[2 * LIMP_HULL_IN + 11] = wx_ff;
    t.limp_hull_w1[2 * LIMP_HULL_IN + 13] = wx_p;
    t.limp_hull_w1[2 * LIMP_HULL_IN + 15] = wx_d;
    t.limp_hull_w2[2 * LIMP_HULL_HID + 2] = 85;

    t.limp_hull_b2[0] = i16::from(spd_bias);
    t.limp_hull_b2[3] = i16::from(lift_bias);

    // Per-leg stance shift toward missing quadrant (`x[10]=quad_com_x`, `x[11]=side_signed_quad_com_z`):
    let wa = q_i8(-ankle_gain);
    let wa_in = q_i8(-ankle_gain); // if opposite side missing (`x[11] < 0`), `-wa_in * x[11] > 0` shifts inward!
    t.limp_leg_b1[0] = 64;
    t.limp_leg_w1[10] = wa;
    t.limp_leg_b1[1] = 64;
    t.limp_leg_w1[LIMP_LEG_IN + 10] = -wa;
    t.limp_leg_w2[LIMP_LEG_HID] = 85;
    t.limp_leg_w2[LIMP_LEG_HID + 1] = -85;

    t.limp_leg_b1[2] = 64;
    t.limp_leg_w1[2 * LIMP_LEG_IN + 11] = wa_in;
    t.limp_leg_b1[3] = 64;
    t.limp_leg_w1[3 * LIMP_LEG_IN + 11] = -wa_in;
    t.limp_leg_w2[2 * LIMP_LEG_HID + 2] = 85;
    t.limp_leg_w2[2 * LIMP_LEG_HID + 3] = -85;

    t.limp_leg_b2[0] = i16::from(dd_bias);
    t
}

/// Extract exact `i8` features & counterfactual 12..14-tick `Motion::step` lookahead oracle labels
/// across all training morphologies (intact, damaged across ALL quadrants/corners, and shoved).
fn dump_oracle(scenarios: &[Scenario], out_path: &str) {
    let mut out = BufWriter::new(File::create(out_path).expect("create oracle tsv"));
    let zero_ml = Arc::new(Tuning::disabled_zero());

    let limp_probes: Vec<Arc<Tuning>> = [
        (0.0, 0.0, 0.0, 40i8, 0i8, 0.0, 0i8),
        (1.65, 1.55, 0.60, 40, 16, 0.45, 0),
        (2.05, 1.85, 0.70, 40, 24, 0.60, 0),
        (2.35, 2.10, 0.80, 40, 30, 0.70, 8),
        (2.05, 1.85, 0.70, -20, 26, 0.55, -12),
        (2.25, 2.00, 0.75, -48, 34, 0.65, -22),
        (0.80, 2.10, 0.85, 40, 14, 0.30, 0),
        (1.50, 1.90, 0.72, 40, 32, 0.40, 0),
        (1.90, 1.40, 0.50, 40, 10, 0.45, 0),
    ]
    .into_iter()
    .map(|(kf, kp, kd, sb, lb, ag, dd)| Arc::new(make_limp_probe(kf, kp, kd, sb, lb, ag, dd)))
    .collect();

    // 1. Collect training scenario jobs + symmetric limb-loss permutations (ZERO holdout scenarios!)
    let mut jobs: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new();
    for (idx, sc) in scenarios.iter().enumerate() {
        if sc.split == SuiteSplit::HoldoutUnseen {
            continue;
        }
        jobs.push((idx, sc.lost_legs.clone(), sc.buckled_legs.clone()));
        if sc.name == "limp_strider_3leg_missing_fl" {
            for c in [1usize, 2usize, 3usize] {
                jobs.push((idx, vec![c], vec![]));
            }
        }
        if sc.name == "limp_spider_6leg_missing_fl_quadrant" {
            for (a, b) in [(1usize, 3usize), (4usize, 6usize), (5usize, 7usize)] {
                jobs.push((idx, vec![a, b], vec![]));
            }
            // Also include 7-leg Spider (`quad_com == [0, 0]`) so `LimpHullHead` learns zero spurious sway!
            jobs.push((idx, vec![0], vec![]));
            jobs.push((idx, vec![1], vec![]));
        }
        if sc.name == "shove_walker04_blast_hills" {
            jobs.push((idx, vec![], vec![0]));
            jobs.push((idx, vec![], vec![1]));
        }
    }

    let per_job: Vec<(Vec<String>, usize, usize)> = jobs
        .par_iter()
        .map(|(sc_idx, lost, buckled)| {
            let sc = &scenarios[*sc_idx];
            let rubble = Rubble::new();
            let changed = Changed::default();
            let mut m = sc.initial_motion.as_ref().unwrap().clone();
            m.set_walking_ml_override(Some(zero_ml.clone()));
            m.legs_lost.fill(false);
            m.legs_buckled.fill(false);
            for &li in lost {
                if li < m.legs_lost.len() {
                    m.legs_lost[li] = true;
                }
            }
            for &li in buckled {
                if li < m.legs_buckled.len() {
                    m.legs_buckled[li] = true;
                }
            }
            let total = m.rigs().len().max(1);
            let healthy = m
                .legs_lost
                .iter()
                .zip(&m.legs_buckled)
                .filter(|(a, b)| !**a && !**b)
                .count();
            let traction = Fx::from_ratio(healthy.max(1) as i32, total as i32);
            let mobility = Mobility::intact(true).with_traction(traction);
            let cruise_step = (m.speed.max(1) as f64 / (sim_core::TICKS_PER_SECOND as f64))
                * (healthy.max(1) as f64 / total as f64);
            let gait_off = m
                .chassis
                .gait
                .as_ref()
                .map_or([0; 4], |g| Gait::of(g).offset);

            let mut current_goal = sc.waypoints[0].1;
            let mut rows = Vec::new();
            let mut m_cnt = 0usize;
            let mut l_cnt = 0usize;

            for tick in 0..sc.ticks {
                let m_before = m.clone();
                let goal_before = current_goal;

                for &(wt, goal) in &sc.waypoints {
                    if wt > 0 && wt == tick {
                        current_goal = goal;
                        let _ = m.move_to(&sc.world, goal, &sc.body, &[], &rubble);
                    }
                }
                for &(st, rel_burst, ns) in &sc.shoves {
                    if st == tick {
                        let burst = [
                            m.pos[0].to_int_trunc() + rel_burst[0],
                            m.pos[1].to_int_trunc() + rel_burst[1],
                            m.pos[2].to_int_trunc() + rel_burst[2],
                        ];
                        m.impulse(&sc.body, burst, ns);
                    }
                }

                m.step(
                    &sc.world,
                    &sc.body,
                    true,
                    true,
                    mobility,
                    &[],
                    tick + 10,
                    98,
                    &rubble,
                    &changed,
                );

                // Extract exact pre-step features at `m_before`!
                let root = m_before.frame(&sc.body);
                let summary = summarize_body(
                    &zero_ml,
                    m_before.rigs(),
                    &m_before.feet,
                    &m_before.legs_lost,
                    &m_before.legs_buckled,
                    &root,
                    m_before.phase,
                    &gait_off,
                );

                let mut leg_feats_vec: Vec<[i8; LEG_IN]> = Vec::with_capacity(total);
                let mut leg_healthy: Vec<u8> = Vec::with_capacity(total);
                let mut leg_ready: Vec<u8> = Vec::with_capacity(total);
                let mut leg_side: Vec<i8> = Vec::with_capacity(total);
                let mut healthy_cnt = 0i32;

                for (i, (rig, foot)) in m_before.rigs().iter().zip(m_before.feet.iter()).enumerate()
                {
                    let is_lost = m_before.legs_lost[i];
                    let is_buckled = m_before.legs_buckled[i];
                    let (feat, _, _, _) = build_leg_features(
                        rig,
                        foot,
                        is_lost,
                        is_buckled,
                        &root,
                        m_before.phase,
                        &gait_off,
                        summary.body_span,
                    );
                    leg_feats_vec.push(feat);
                    let ok = !is_lost && !is_buckled;
                    if ok {
                        healthy_cnt += 1;
                    }
                    leg_healthy.push(u8::from(ok));
                    leg_ready.push(u8::from(ok && foot.ready()));
                    leg_side.push(if rig.hip.z >= Fx::ZERO { 1 } else { -1 });
                }

                let any_damaged = healthy_cnt < total as i32;

                // Counterfactual 14-tick LIMP oracle!
                if (any_damaged || m_before.shove != V3::ZERO || m.shove != V3::ZERO)
                    && healthy_cnt >= 2
                    && tick % 4 == 0
                {
                    let mut best_p = 0usize;
                    let base_s = score_counterfactual_horizon(
                        &m_before,
                        sc,
                        tick,
                        14,
                        mobility,
                        goal_before,
                        cruise_step,
                        limp_probes[0].clone(),
                    );
                    let mut best_s = base_s;
                    for (p_idx, probe) in limp_probes.iter().enumerate().skip(1) {
                        let s = score_counterfactual_horizon(
                            &m_before,
                            sc,
                            tick,
                            14,
                            mobility,
                            goal_before,
                            cruise_step,
                            probe.clone(),
                        );
                        if s > best_s + 0.02 {
                            best_s = s;
                            best_p = p_idx;
                        }
                    }

                    let (up_l, du_l) = hull_tilt_and_rate_local(
                        m_before.hull.up,
                        m_before.hull.w,
                        m_before.drive.head,
                    );
                    let quad_up_du: [i8; 6] = [
                        summary.quad_com[0],
                        summary.quad_com[1],
                        up_l[0],
                        up_l[1],
                        du_l[0],
                        du_l[1],
                    ];

                    let win_t = &limp_probes[best_p];
                    let mut hull_x = [0i8; LIMP_HULL_IN];
                    hull_x[0..8].copy_from_slice(&summary.z_all);
                    hull_x[8..10].copy_from_slice(&summary.z_sup[0..2]);
                    hull_x[10..12].copy_from_slice(&summary.quad_com);
                    hull_x[12..14].copy_from_slice(&up_l);
                    hull_x[14..16].copy_from_slice(&du_l);
                    hull_x[16..24].copy_from_slice(&summary.balance);
                    let mut hull_xm = hull_x;
                    for idx in [11usize, 13, 15, 19, 21] {
                        hull_xm[idx] = hull_xm[idx].saturating_neg();
                    }
                    let ha = win_t.eval_limp_hull(&hull_x);
                    let hb = win_t.eval_limp_hull(&hull_xm);
                    let hull_tgt = [
                        (i32::from(ha[0]) + i32::from(hb[0])) / 2,
                        (i32::from(ha[1]) + i32::from(hb[1])) / 2,
                        (i32::from(ha[2]) - i32::from(hb[2])) / 2,
                        (i32::from(ha[3]) + i32::from(hb[3])) / 2,
                    ];
                    let adv_w = 1.0 + 3.5 * (best_s - base_s).clamp(0.0, 3.0);

                    let mut line = format!("LIMP\t{total}\t");
                    for lf in &leg_feats_vec {
                        let seg: Vec<String> = lf.iter().map(ToString::to_string).collect();
                        line.push_str(&seg.join(","));
                        line.push(';');
                    }
                    line.push('\t');
                    line.push_str(
                        &leg_healthy
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &leg_ready
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &leg_side
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &quad_up_du
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &summary
                            .balance
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push_str(&format!(
                        "\t{},{},{},{}\t",
                        hull_tgt[0], hull_tgt[1], hull_tgt[2], hull_tgt[3]
                    ));
                    for i in 0..total {
                        let mut lx = [0i8; LIMP_LEG_IN];
                        lx[10..12].copy_from_slice(&summary.quad_com);
                        lx[16..24].copy_from_slice(&summary.balance);
                        if leg_side[i] < 0 {
                            lx[11] = lx[11].saturating_neg();
                            lx[19] = lx[19].saturating_neg();
                            lx[21] = lx[21].saturating_neg();
                        }
                        let lo = win_t.eval_limp_leg(&lx);
                        line.push_str(&format!("{},{},{};", lo[0], lo[1], lo[2]));
                    }
                    line.push_str(&format!("\t{adv_w:.3}"));
                    rows.push(line);
                    l_cnt += 1;
                }

                // Counterfactual 12-tick MOTOR oracle whenever a window rejection happens (or periodic nominal anchor)!
                if !any_damaged
                    && m_before.shove == V3::ZERO
                    && (m.last_window_rejections > 0 || tick % 10 == 2)
                {
                    let spd_den = Fx::from_int(m_before.speed.max(1));
                    let dx_goal = Fx::from_int(goal_before[0]).sub(m_before.pos[0]);
                    let dz_goal = Fx::from_int(goal_before[1]).sub(m_before.pos[2]);
                    let want_head = angle::atan2(dz_goal.raw(), dx_goal.raw());
                    let yaw_diff = angle::diff(want_head, m_before.drive.head);
                    let (up_l, _) =
                        hull_tilt_and_rate_local(m_before.hull.up, V3::ZERO, m_before.drive.head);
                    let reason_c = encode_reason(m.last_window_reason);

                    let tail: [i8; 8] = [
                        fx_ratio_i8(m_before.drive.vel, spd_den),
                        fx_ratio_i8(spd_den, spd_den),
                        ((i64::from(yaw_diff) * 127 / i64::from((angle::FULL / 4).max(1)))
                            .clamp(-127, 127)) as i8,
                        ((i64::from(m_before.drive.yaw_rate) * 127 / 4096).clamp(-127, 127))
                            as i8,
                        up_l[0],
                        up_l[1],
                        summary.stance_tilt_z,
                        reason_c,
                    ];

                    let (win_u, adv_w) = if m.last_window_rejections == 0 {
                        ([116i8, 116, 0, -96, 0, 16], 1.0f64)
                    } else {
                        // Pick strongest odd feature in `[11, 18, 19, 21, 22]` so `u[2]` veer probes fire cleanly!
                        let odd_candidates = [
                            (11usize, summary.balance[3]),
                            (18usize, tail[2]),
                            (19usize, tail[3]),
                            (21usize, tail[5]),
                            (22usize, tail[6]),
                        ];
                        let odd_feat = odd_candidates
                            .into_iter()
                            .max_by_key(|(_, v)| i32::from(*v).abs());

                        const MOTOR_PROBES: [[i8; 6]; 13] = [
                            [120, 120, 0, -110, 0, 24],     // 0: stock nominal order (full search)
                            [120, 0, 0, -64, 64, 24],       // 1: damp yaw to 1/2 while keeping full speed
                            [120, -120, 0, -64, 96, 24],    // 2: strong yaw damp -> promotes (1/1, 1/2) & (3/4, 1/2)
                            [64, 0, 0, -64, 32, 24],        // 3: 3/4 speed + 1/2 yaw envelope
                            [96, 32, 112, 120, 0, 24],      // 4: strong +14 deg uphill veer #1
                            [96, 32, -112, 120, 0, 24],     // 5: strong -14 deg uphill veer #1
                            [96, 32, 112, 120, 0, -96],     // 6: +14 deg veer + fast_unready bailout
                            [96, 32, -112, 120, 0, -96],    // 7: -14 deg veer + fast_unready bailout
                            [112, 0, 0, -64, 48, -96],      // 8: yaw damp + fast_unready bailout
                            [112, -120, 0, -96, -32, -96],  // 9: fast_unready bailout + momentum_hold
                            [32, 120, 0, -64, -32, 24],     // 10: moderate speed floor + full yaw
                            [120, 96, 0, -96, 0, -24],      // 11: multipod/octopod window trim without biped bailout
                            [96, 0, 0, -64, 48, -24],       // 12: multipod smooth turn + window trim
                        ];

                        let base_s = score_counterfactual_horizon(
                            &m_before,
                            sc,
                            tick,
                            12,
                            mobility,
                            goal_before,
                            cruise_step,
                            Arc::new(make_motor_probe(MOTOR_PROBES[0], odd_feat)),
                        );
                        let mut best_s = base_s;
                        let mut best_u = MOTOR_PROBES[0];
                        for &u in MOTOR_PROBES.iter().skip(1) {
                            let s = score_counterfactual_horizon(
                                &m_before,
                                sc,
                                tick,
                                12,
                                mobility,
                                goal_before,
                                cruise_step,
                                Arc::new(make_motor_probe(u, odd_feat)),
                            );
                            if s > best_s + 0.02 {
                                best_s = s;
                                best_u = u;
                            }
                        }
                        let w = 1.0 + 3.5 * (best_s - base_s).clamp(0.0, 3.5);
                        (best_u, w)
                    };

                    let mut line = format!("MOTOR\t{total}\t");
                    for lf in &leg_feats_vec {
                        let seg: Vec<String> = lf.iter().map(ToString::to_string).collect();
                        line.push_str(&seg.join(","));
                        line.push(';');
                    }
                    line.push('\t');
                    line.push_str(
                        &leg_ready
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &summary
                            .balance
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push('\t');
                    line.push_str(
                        &tail
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    line.push_str(&format!(
                        "\t{},{},{},{},{},{}\t{adv_w:.3}",
                        win_u[0], win_u[1], win_u[2], win_u[3], win_u[4], win_u[5]
                    ));
                    rows.push(line);
                    m_cnt += 1;
                }
            }
            (rows, m_cnt, l_cnt)
        })
        .collect();

    let mut motor_count = 0usize;
    let mut limp_count = 0usize;
    for (rows, mc, lc) in per_job {
        motor_count += mc;
        limp_count += lc;
        for r in rows {
            writeln!(out, "{r}").unwrap();
        }
    }

    let mut foot_count = 0usize;

    // 2. Generate SE(2) x C2 invariant, progress-free foothold candidate ranking samples
    for i in 0..1400usize {
        let s = (i as i32) * 37 + 11;
        let dx_fwd = ((s * 13) % 201 - 100) as i8;
        let dz_lat_in = ((s * 29) % 201 - 100) as i8;
        let ank_x = ((s * 7) % 161 - 80) as i8;
        let inward_r = ((s * 19) % 161 - 80) as i8;
        let reach_u = ((s * 41) % 231 - 115) as i8;
        let mx = ((s * 23) % 221 - 95) as i8;
        let mz = ((s * 31) % 221 - 95) as i8;
        let sign_fwd = if i % 2 == 0 { 127i8 } else { -127i8 };
        let up_fwd = ((s * 17) % 121 - 60) as i8;
        let up_side = ((s * 43) % 121 - 60) as i8;
        let hip_x = if (i / 2) % 2 == 0 { 64i8 } else { -64i8 };
        let hip_z_abs = (32 + (s * 11).abs() % 64) as i8;
        let uphill = ((s * 53) % 161 - 80) as i8;
        let inward_w = (i32::from(inward_r) * 3 / 2).clamp(-127, 127) as i8;
        let fold_margin = ((i32::from(reach_u) + 127) / 2 - 20).clamp(-90, 120) as i8;
        let is_ret = if i % 5 == 0 { 127i8 } else { -127i8 };

        let x: [i8; FOOT_IN] = [
            dx_fwd, dz_lat_in, ank_x, inward_r, reach_u, mx, mz, sign_fwd, up_fwd, up_side, hip_x,
            hip_z_abs, uphill, inward_w, fold_margin, is_ret,
        ];
        // Lower cost (`negative` raw adjustment) for footholds with generous lane margin `(mx, mz)`,
        // sweet-spot reach (`reach_u` near `0..35`), safe knee-fold clearance (`fold_margin > 10`),
        // uphill rim purchase (`uphill > 0`), and forward stride continuity (`dx_fwd * sign_fwd > 0`).
        let reach_pen = ((f64::from(reach_u) - 38.0) / 80.0).max(0.0) * 95.0;
        let fold_pen = ((12.0 - f64::from(fold_margin)) / 65.0).max(0.0) * 55.0;
        let margin_bonus = (f64::from(mx.min(mz)) / 127.0) * 52.0;
        let fwd_bonus = (f64::from(dx_fwd) * f64::from(sign_fwd) / (127.0 * 127.0)) * 28.0;
        let uphill_bonus = (f64::from(uphill) / 127.0) * 24.0;
        let target_norm = (reach_pen + fold_pen - margin_bonus - fwd_bonus - uphill_bonus)
            .round()
            .clamp(-140.0, 140.0) as i32;

        write!(out, "FOOT\t").unwrap();
        for (k, v) in x.iter().enumerate() {
            if k > 0 {
                write!(out, ",").unwrap();
            }
            write!(out, "{v}").unwrap();
        }
        writeln!(out, "\t{target_norm}").unwrap();
        foot_count += 1;
    }

    out.flush().unwrap();
    eprintln!(
        "Dumped oracle dataset to {out_path}: motor={motor_count} limp={limp_count} foot={foot_count}"
    );
}

fn eval_split_mean(scenarios: &[&Scenario], tuning: Arc<Tuning>) -> f64 {
    let sum: f64 = scenarios
        .par_iter()
        .map(|sc| sc.evaluate(tuning.clone()).score)
        .sum();
    sum / (scenarios.len().max(1) as f64)
}

const WATCH_SCENARIO: &str = "intact_strider_hill_course";

struct WatchCourse {
    snapshot: Vec<u8>,
    config: modding::explosion::ExplosionConfig,
}

impl WatchCourse {
    const ORDERS: [(u32, [i32; 2]); 2] = [(0, [450, 410]), (95, [390, 480])];
    const TICKS: u32 = 185;

    fn new() -> Self {
        use modding::range::{RangeLayout, RangeMound, RangeUnitDef};

        // The scoring fixture uses a custom World generator and standalone Motion.
        // Run the same candidate on a portable intact hill-and-turn course.
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../data/range-motion-yard.ron"))
                .expect("motion-yard layout");
        layout.size = [768, 192, 768];
        layout.clear_max = [768, 768];
        layout.gun = [704, FLOOR, 704];
        layout.target = [672, FLOOR, 96];
        layout.units = vec![RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [260, FLOOR, 360],
            allied: true,
            weapon: None,
        }];
        layout.mounds = vec![RangeMound {
            min: [298, FLOOR, 324],
            max: [428, FLOOR + 8, 448],
        }];
        let course = layout.course.as_mut().expect("motion-yard course");
        course.max = [728, 728];
        course.patrols.clear();

        let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../data/explosion.ron"
        ))
        .expect("explosion config");
        let mut range =
            BlastRange::with_layout(config, layout).expect("build walking watch course");
        range
            .start_free_control()
            .expect("start walking watch course");
        for _ in 0..10 {
            range.step();
        }
        Self {
            snapshot: range.snapshot(),
            config,
        }
    }

    fn record(&self, tuning: Arc<Tuning>) -> io::Result<(Tape, f64)> {
        let mut range =
            BlastRange::restore(self.config, &self.snapshot).expect("restore watch course");
        range.set_walking_ml_override(Some(tuning));
        let snapshot = range.snapshot();
        let start = range.tick;
        range
            .start_command_capture(Self::ORDERS.len())
            .expect("capture walking orders");
        let mut progress = 0.0;
        let mut goal = Self::ORDERS[0].1;
        let distance = |range: &BlastRange, [x, z]: [i32; 2]| {
            let pos = range.units[0].motion.pos;
            (f64::from(x) - fx_to_f64(pos[0])).hypot(f64::from(z) - fx_to_f64(pos[2]))
        };
        for tick in 0..Self::TICKS {
            if let Some(&(_, waypoint)) = Self::ORDERS.iter().find(|(t, _)| *t == tick) {
                goal = waypoint;
                let outcome = range.execute_command(Command::Order {
                    actor: 0,
                    order: Order::Move,
                    destination: Some(goal),
                });
                if !outcome.accepted() {
                    return Err(io::Error::other("walking watch course rejected a move"));
                }
            }
            let before = distance(&range, goal);
            range.step();
            progress += before - distance(&range, goal);
        }
        let trace = range.finish_command_capture().expect("walking orders");
        Ok((
            Tape {
                snapshot,
                config: self.config,
                start,
                end: range.tick,
                records: trace.records,
                tactics: None, end_hash: range.state_hash(),
            },
            progress,
        ))
    }
}

struct SurfaceWatch {
    snapshot: Vec<u8>,
    config: modding::explosion::ExplosionConfig,
    goal: [i32; 2],
    ticks: u32,
}

struct CourseRun {
    tape: Option<Tape>,
    progress: f64,
    score: f64,
    arrived: bool,
    elapsed: u32,
    stalls: u32,
}

impl SurfaceWatch {
    fn new(surface: EngineSurface) -> Self {
        Self::with_walker(surface, RangeUnitKind::Strider, None)
    }

    fn with_walker(surface: EngineSurface, kind: RangeUnitKind, lost_leg: Option<usize>) -> Self {
        let (mut range, goal) = setup_surface_case_unissued(surface, kind);
        if let Some(leg) = lost_leg {
            assert!(remove_fixture_leg(&mut range, 0, leg), "fixture lost leg {leg}");
        }
        materialize_arena_for_snapshot(&mut range, surface);
        Self { snapshot: range.snapshot(), config: range.config, goal, ticks: surface.default_ticks() }
    }

    fn record(&self, tuning: Arc<Tuning>, live: Option<LiveAttempt>) -> io::Result<(Tape, f64)> {
        let run = self.run(tuning, true, live, false)?;
        Ok((run.tape.expect("recorded walking course"), run.progress))
    }

    fn run(&self, tuning: Arc<Tuning>, capture: bool, live: Option<LiveAttempt>, scored: bool) -> io::Result<CourseRun> {
        let mut range = BlastRange::restore(self.config, &self.snapshot)
            .ok_or_else(|| io::Error::other("cannot restore walking course"))?;
        range.set_walking_ml_override(Some(tuning));
        if !range.battle_order(0, Order::Move, Some(self.goal)) {
            return Err(io::Error::other("walking course rejected the destination"));
        }
        let start = range.tick;
        // The destination is part of the snapshot. All subsequent ticks, including
        // route changes and foot placement, come from the simulated controller.
        let mut tape = capture.then(|| Tape {
            snapshot: range.snapshot(), config: self.config, start, end: start,
            records: Vec::new(), tactics: None, end_hash: range.state_hash(),
        });
        if tape.as_ref().is_some_and(|tape| tape.snapshot.len() > sim_core::range_replay::MAX_SNAPSHOT) {
            return Err(io::Error::other("walking course exceeds the replay snapshot limit"));
        }
        let live = live.zip(tape.as_ref()).and_then(|((path, ticks), tape)| {
            let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
            match write_atomic(&path, &staging, &tape.encode(), true) {
                Ok(()) => {
                    let _ = ticks.send((start, None));
                    Some(ticks)
                }
                Err(error) => {
                    eprintln!("walking live snapshot: {error}");
                    None
                }
            }
        });

        let distance = |range: &BlastRange| {
            let pos = range.units[0].motion.pos;
            (f64::from(self.goal[0]) - fx_to_f64(pos[0]))
                .hypot(f64::from(self.goal[1]) - fx_to_f64(pos[2]))
        };
        let initial_distance = distance(&range);
        let mut arrived = false;
        let mut elapsed = 0;
        let mut stalls = 0;
        for tick in 1..=self.ticks {
            let before = range.units[0].motion.pos;
            range.step();
            elapsed = tick;
            if scored {
                let motion = &range.units[0].motion;
                arrived = evaluate_unit_arrival(motion, self.goal).arrived();
                if arrived {
                    break;
                }
                let slow = motion.pos[0].sub(before[0]).abs()
                    .max(motion.pos[2].sub(before[2]).abs()) < Fx::from_ratio(1, 25);
                stalls += u32::from(tick > 10 && slow);
            }
            if tick % 24 == 0 && tick < self.ticks {
                if let Some(live) = &live {
                    let _ = live.send((range.tick, None));
                }
            }
        }
        if let Some(tape) = &mut tape {
            tape.end = range.tick;
            tape.end_hash = range.state_hash();
            if let Some(live) = live {
                let _ = live.send((tape.end, Some(tape.end_hash)));
            }
        }
        let progress = initial_distance - distance(&range);
        let remaining_fraction = f64::from(self.ticks - elapsed) / f64::from(self.ticks);
        let score = if arrived { 200.0 + 50.0 * remaining_fraction } else {
            100.0 * (progress / initial_distance.max(1.0)).clamp(0.0, 1.0)
        } - 25.0 * f64::from(stalls) / f64::from(self.ticks);
        Ok(CourseRun { tape, progress, score, arrived, elapsed, stalls })
    }
}

const WATCH_SURFACES: [EngineSurface; 3] = [
    EngineSurface::RockyBoulders, EngineSurface::SCanyonCauseway, EngineSurface::CrossSideSlope,
];

fn serve_loop(
    scenarios: &[Scenario],
    watch_every: Option<&str>,
    mut courses: Option<ScoredCourses>,
    course_metrics: bool,
) {
    let mut attempts = Attempts::open(watch_every).unwrap_or_else(|e| {
        eprintln!("walking attempt setup: {e}");
        None
    });
    let live = std::env::var("RTS_ML_WALK_LIVE").as_deref() == Ok("1");
    let watch = attempts.as_ref().filter(|_| !live && courses.is_none()).map(|_| WatchCourse::new());
    let watch_courses: [OnceLock<SurfaceWatch>; WATCH_SURFACES.len()] = Default::default();
    let mut surface_index = 0;
    let train_intact: Vec<&Scenario> = scenarios
        .iter()
        .filter(|s| s.split == SuiteSplit::TrainIntact)
        .collect();
    let train_damaged: Vec<&Scenario> = scenarios
        .iter()
        .filter(|s| s.split == SuiteSplit::TrainDamaged)
        .collect();
    let train_all: Vec<&Scenario> = scenarios
        .iter()
        .filter(|s| s.split != SuiteSplit::HoldoutUnseen)
        .collect();
    let holdout: Vec<&Scenario> = scenarios
        .iter()
        .filter(|s| s.split == SuiteSplit::HoldoutUnseen)
        .collect();

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "QUIT" {
            break;
        }
        if trimmed == "BASELINE" {
            let b = Arc::new(Tuning::disabled_zero());
            let baseline = |mode: &str, split: &[&Scenario]| {
                if let Some(courses) = &courses {
                    courses.score(mode, b.clone())
                } else {
                    eval_split_mean(split, b.clone())
                }
            };
            let s_all = baseline("ALL", &train_all);
            let s_int = baseline("INTACT", &train_intact);
            let s_dmg = baseline("DAMAGED", &train_damaged);
            let s_hld = baseline("HOLDOUT", &holdout);
            writeln!(stdout, "{s_all:.6} {s_int:.6} {s_dmg:.6} {s_hld:.6}").unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("EVAL_BATCH ") {
            // Format: `EVAL_BATCH <mode:ALL|INTACT|DAMAGED> <pop_count> <pop_count * 2185 ints>`
            let mut it = rest.split_whitespace();
            let mode = it.next().unwrap();
            let pop: usize = it.next().unwrap().parse().unwrap();
            let all_vals: Vec<i32> = it.map(|t| t.parse::<i32>().unwrap()).collect();
            let dim = all_vals.len() / pop;
            let tunings: Vec<Arc<Tuning>> = (0..pop)
                .map(|c| Arc::new(decode_genome(&all_vals[c * dim..(c + 1) * dim])))
                .collect();
            if let Some(courses) = &mut courses {
                let scores = courses.evaluate(mode, &tunings, attempts.as_mut(), live, course_metrics, &mut stdout);
                writeln!(stdout, "{}", scores.join(" ")).unwrap();
                stdout.flush().unwrap();
                continue;
            }
            let active_sc: &[&Scenario] = match mode {
                "INTACT" => &train_intact,
                "DAMAGED" => &train_damaged,
                "HOLDOUT" => &holdout,
                _ => &train_all,
            };
            let n_sc = active_sc.len();
            let evaluate = || {
                let flat = (0..(pop * n_sc))
                    .into_par_iter()
                    .map(|job| {
                        let c = job / n_sc;
                        let s = job % n_sc;
                        active_sc[s].evaluate(tunings[c].clone()).score
                    })
                    .collect::<Vec<_>>();
                (0..pop).map(|candidate| {
                    let mean = flat[candidate * n_sc..(candidate + 1) * n_sc].iter().sum::<f64>()
                        / n_sc as f64;
                    format!("{mean:.6}")
                }).collect()
            };
            let scores = match (&mut attempts, &watch) {
                (Some(attempts), _) if live => {
                    let surface = WATCH_SURFACES[surface_index];
                    let watch = &watch_courses[surface_index];
                    if attempts.has_sample(pop) {
                        surface_index = (surface_index + 1) % WATCH_SURFACES.len();
                    }
                    attempts.record_batch(pop, &mut stdout, surface.slug(), evaluate, true, |candidate, live| {
                        let watch = watch.get_or_init(|| SurfaceWatch::new(surface));
                        let (tape, score) = watch.record(tunings[candidate].clone(), live)?;
                        Ok((score, verify_tape(&tape)?))
                    })
                }
                (Some(attempts), Some(watch)) => {
                    attempts.record_batch(pop, &mut stdout, WATCH_SCENARIO, evaluate, false, |candidate, _| {
                        let (tape, score) = watch.record(tunings[candidate].clone())?;
                        Ok((score, verify_tape(&tape)?))
                    })
                }
                _ => evaluate(),
            };
            writeln!(stdout, "{}", scores.join(" ")).unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("LOAD_RON ") {
            let ron_text = fs::read_to_string(path.trim()).expect("read init RON");
            let tuning = Tuning::from_ron(&ron_text).expect("parse init RON");
            let vals = encode_genome(&tuning);
            let line_str: Vec<String> = vals.into_iter().map(|v| v.to_string()).collect();
            writeln!(stdout, "{}", line_str.join(" ")).unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("SAVE_RON ") {
            let (path, payload) = rest.split_once('\t').or_else(|| rest.split_once(' ')).expect("save path and genome");
            let vals: Vec<i32> = payload.split_whitespace().map(|t| t.parse::<i32>().unwrap()).collect();
            let tuning = decode_genome(&vals);
            let ron_text = tuning.to_ron_string();
            let rt = Tuning::from_ron(&ron_text).expect("RON roundtrip check");
            assert_eq!(tuning, rt);
            write_atomic_ron(Path::new(path), &ron_text).expect("write RON");
            writeln!(stdout, "OK {}", ron_text.len()).unwrap();
            stdout.flush().unwrap();
            continue;
        }
    }
}

fn run_benchmark(scenarios: &[Scenario], ron_path: &str, csv_path: &str) {
    let ron_text = fs::read_to_string(ron_path).expect("read trained RON");
    let trained = Arc::new(Tuning::from_ron(&ron_text).expect("parse trained RON"));
    let baseline = Arc::new(Tuning::disabled_zero());

    if let Some(parent) = std::path::Path::new(csv_path).parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut csv = BufWriter::new(File::create(csv_path).expect("create benchmark csv"));
    writeln!(
        csv,
        "scenario,split,base_score,ml_score,delta_score,base_prog,ml_prog,base_stalls,ml_stalls,base_rej,ml_rej,base_tilt_deg,ml_tilt_deg,base_unreach,ml_unreach,base_slip,ml_slip"
    )
    .unwrap();

    let mut sums = [(0.0f64, 0.0f64, 0usize); 3];
    println!("\n=== Benchmark: Baseline (disabled_zero) vs Trained INT8 ML ({ron_path}) ===");
    for sc in scenarios {
        let b = sc.evaluate(baseline.clone());
        let m = sc.evaluate(trained.clone());
        let (idx, split_str) = match sc.split {
            SuiteSplit::TrainIntact => (0, "train_intact"),
            SuiteSplit::TrainDamaged => (1, "train_damaged"),
            SuiteSplit::HoldoutUnseen => (2, "HOLDOUT_UNSEEN"),
        };
        sums[idx].0 += b.score;
        sums[idx].1 += m.score;
        sums[idx].2 += 1;
        writeln!(
            csv,
            "{},{},{:.3},{:.3},{:+.3},{:.2},{:.2},{},{},{},{},{:.2},{:.2},{},{},{:.3},{:.3}",
            sc.name,
            split_str,
            b.score,
            m.score,
            m.score - b.score,
            b.net_progress,
            m.net_progress,
            b.stall_ticks,
            m.stall_ticks,
            b.window_rejections,
            m.window_rejections,
            b.mean_tilt_rad.to_degrees(),
            m.mean_tilt_rad.to_degrees(),
            b.unreachable_ticks,
            m.unreachable_ticks,
            b.stance_slip_sum,
            m.stance_slip_sum,
        )
        .unwrap();
        println!(
            "  {:<46} [{}] {:7.2} -> {:7.2} ({:+6.2}) | prog {:6.1}->{:6.1} | rej {:3}->{:3} | tilt {:4.1}°->{:4.1}° | unreach {:2}->{:2}",
            sc.name,
            split_str,
            b.score,
            m.score,
            m.score - b.score,
            b.net_progress,
            m.net_progress,
            b.window_rejections,
            m.window_rejections,
            b.mean_tilt_rad.to_degrees(),
            m.mean_tilt_rad.to_degrees(),
            b.unreachable_ticks,
            m.unreachable_ticks,
        );
    }
    csv.flush().unwrap();

    let (bi, mi) = (sums[0].0 / sums[0].2 as f64, sums[0].1 / sums[0].2 as f64);
    let (bd, md) = (sums[1].0 / sums[1].2 as f64, sums[1].1 / sums[1].2 as f64);
    let (ba, ma) = (
        (sums[0].0 + sums[1].0) / (sums[0].2 + sums[1].2) as f64,
        (sums[0].1 + sums[1].1) / (sums[0].2 + sums[1].2) as f64,
    );
    let (bh, mh) = (sums[2].0 / sums[2].2 as f64, sums[2].1 / sums[2].2 as f64);

    println!("\n=== Aggregate Summary ===");
    println!("  Intact Rough/Turn (8) : {bi:7.2} -> {mi:7.2} ({:+.2})", mi - bi);
    println!("  Damaged & Shove  (10) : {bd:7.2} -> {md:7.2} ({:+.2})", md - bd);
    println!("  All Train        (18) : {ba:7.2} -> {ma:7.2} ({:+.2})", ma - ba);
    println!("  UNSEEN HOLDOUT    (6) : {bh:7.2} -> {mh:7.2} ({:+.2})  [includes zero-shot 6-leg Hexapod]", mh - bh);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--engine-courses-version") {
        println!("1");
        return;
    }
    let arg_val = |key: &str| -> Option<&str> {
        args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
    };
    // Bound worker threads to 4 so we never starve a neighboring agent!
    let threads: usize = arg_val("--threads")
        .and_then(|s| s.parse().ok())
        .unwrap_or(4)
        .clamp(1, 6);

    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .stack_size(16 * 1024 * 1024)
        .build_global()
        .expect("bounded rayon thread pool");

    let engine_courses = args.iter().any(|arg| arg == "--engine-courses");

    if let Some(oracle_path) = arg_val("--dump-oracle") {
        if let Some(parent) = std::path::Path::new(oracle_path).parent() {
            fs::create_dir_all(parent).unwrap();
        }
        dump_oracle(&build_all_scenarios(), oracle_path);
    } else if args.iter().any(|a| a == "--serve-rl") {
        rl_episode::serve().expect("walking RL environment");
    } else if args.iter().any(|a| a == "--serve") {
        let scenarios = if engine_courses { Vec::new() } else { build_all_scenarios() };
        serve_loop(
            &scenarios,
            arg_val("--watch-every"),
            engine_courses.then(ScoredCourses::new),
            args.iter().any(|arg| arg == "--engine-course-metrics"),
        );
    } else if let Some(out_path) = arg_val("--collect-damage-routes") {
        let seed: u64 = arg_val("--seed")
            .and_then(|s| s.parse().ok())
            .unwrap_or(48_572_938_127);
        let recipes: usize = arg_val("--recipes")
            .and_then(|s| s.parse().ok())
            .unwrap_or(10);
        let is_check = args.iter().any(|a| a == "--check-recipes");
        let base_ron = arg_val("--base-ron").map(Path::new);
        damage_routes::collect_counterfactuals(Path::new(out_path), seed, is_check, recipes, base_ron)
            .expect("collect damage routes");
    } else if let Some(ron_path) = arg_val("--eval-damage-routes") {
        let seed: u64 = arg_val("--seed")
            .and_then(|s| s.parse().ok())
            .unwrap_or(59_347_220_984);
        let recipes: usize = arg_val("--recipes")
            .and_then(|s| s.parse().ok())
            .unwrap_or(8);
        damage_routes::evaluate_holdout(Path::new(ron_path), seed, recipes)
            .expect("evaluate damage routes holdout");
    } else if let Some(ron_path) = arg_val("--benchmark") {
        let csv_path = arg_val("--csv").unwrap_or("out/walking-ml-20261121/benchmark-comparison.csv");
        if engine_courses {
            let replays = std::env::var_os("RTS_ML_WALK_CHECK_REPLAYS");
            ScoredCourses::new().benchmark(
                ron_path, csv_path, replays.as_deref().map(Path::new),
                arg_val("--selection-start").map(Path::new),
            )
                .expect("engine course benchmark");
        } else {
            run_benchmark(&build_all_scenarios(), ron_path, csv_path);
        }
    } else {
        eprintln!("Usage: train_walking_ml [--dump-oracle <file> | --serve | --benchmark <ron> --csv <csv>] [--threads N] [--watch-every N] [--engine-courses]");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn scored_damaged_course_replays_without_changing_candidate_fitness() {
        let directory = TempDir::new("scored-damaged");
        let mut attempts = Attempts::new(directory.0.clone(), 1).unwrap();
        let candidates = [Arc::new(Tuning::disabled_zero())];
        let mut courses = ScoredCourses::new();
        let mut out = Vec::new();
        let plain = courses.evaluate("DAMAGED", &candidates, None, false, true, &mut out);
        let plain_rows = std::str::from_utf8(&out).unwrap().to_owned();
        out.clear();
        let watched = courses.evaluate("DAMAGED", &candidates, Some(&mut attempts), true, true, &mut out);
        assert_eq!(watched, plain);
        let bytes = fs::read(directory.0.join("attempt-00000001.rtsr")).unwrap();
        verify_tape_bytes(&bytes).unwrap();
        let tape = Tape::decode(&bytes).unwrap();
        let resumed = BlastRange::restore(tape.config, &tape.snapshot).unwrap();
        assert!(resumed.units[0].motion.legs_lost[0]);
        let log = String::from_utf8(out).unwrap();
        assert!(log.contains("COURSE_TAPE\t3\n"));
        assert_eq!(log.lines().filter(|line| line.starts_with("COURSE\t")).collect::<Vec<_>>(),
            plain_rows.lines().collect::<Vec<_>>());
        assert!(log.contains(&format!("\t{}\t{}\n", tape.end, tape.end_hash)));
        assert!(log.contains("WATCH_SAMPLE\t1\t0\tХолмы"));
    }

    #[test]
    fn intact_walk_attempt_publishes_a_replayable_file() {
        let tuning = Arc::new(decode_genome(&vec![1; 2185]));
        let (tape, progress) = WatchCourse::new().record(tuning).unwrap();
        assert!(progress > 0.0, "walker must advance on the watch course");
        let bytes = verify_tape(&tape).expect("walking attempt replays to the recorded hash");
        let directory = TempDir::new("replay");
        let attempts = Attempts::new(directory.0.clone(), 10).unwrap();
        attempts.publish(1, &bytes).unwrap();
        let published = fs::read(directory.0.join("attempt-00000001.rtsr")).unwrap();
        verify_tape_bytes(&published).unwrap();
        let decoded = Tape::decode(&published).unwrap();
        assert_eq!(decoded.end_hash, tape.end_hash);
        assert_eq!(decoded.records.len(), WatchCourse::ORDERS.len());
        for (record, (tick, destination)) in decoded.records.iter().zip(WatchCourse::ORDERS) {
            assert_eq!(record.assigned_tick, decoded.start + tick);
            assert_eq!(
                record.command,
                Command::Order {
                    actor: 0,
                    order: Order::Move,
                    destination: Some(destination),
                }
            );
        }
    }

    #[test]
    fn sampling_ordinals_continue_across_batches() {
        let directory = TempDir::new("sampling");
        let mut attempts = Attempts::new(directory.0.clone(), 10).unwrap();
        assert!(attempts.has_sample(6));
        assert_eq!(attempts.batch(6).collect::<Vec<_>>(), [(0, 1)]);
        assert!(!attempts.has_sample(3));
        assert!(attempts.has_sample(4));
        assert_eq!(attempts.batch(6).collect::<Vec<_>>(), [(3, 10)]);
        assert_eq!(attempts.batch(8).collect::<Vec<_>>(), [(7, 20)]);
    }

    #[test]
    fn restarting_seeds_from_latest_file_and_retains_attempt_one() {
        let directory = TempDir::new("retention");
        for ordinal in 1..=301 {
            fs::write(directory.0.join(format!("attempt-{ordinal:08}.rtsr")), []).unwrap();
        }
        fs::write(directory.0.join("attempt-00000999.rtsr.partial"), []).unwrap();
        let mut attempts = Attempts::new(directory.0.clone(), 10).unwrap();
        assert_eq!(attempts.batch(9).collect::<Vec<_>>(), [(8, 310)]);
        assert_eq!(
            attempts.publish(301, b"overwrite").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(fs::read(directory.0.join("attempt-00000301.rtsr"))
            .unwrap()
            .is_empty());
        attempts.publish(310, b"new").unwrap();
        let files = Attempts::files(&directory.0).unwrap();
        assert_eq!(files.len(), 300);
        assert!(directory.0.join("attempt-00000001.rtsr").is_file());
        assert!(!directory.0.join("attempt-00000002.rtsr").exists());
        assert!(!directory.0.join("attempt-00000003.rtsr").exists());
    }

    struct TempDir(PathBuf);

    #[cfg(windows)]
    #[test]
    fn a_reader_holding_an_old_attempt_does_not_block_retention() {
        use std::os::windows::fs::OpenOptionsExt;

        let directory = TempDir::new("retention-reader");
        for ordinal in 1..=301 {
            fs::write(directory.0.join(format!("attempt-{ordinal:08}.rtsr")), []).unwrap();
        }
        let held = directory.0.join("attempt-00000002.rtsr");
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
            .unwrap();
        Attempts::new(directory.0.clone(), 10).unwrap();
        assert_eq!(Attempts::files(&directory.0).unwrap().len(), 300);
        assert!(!directory.0.join("attempt-00000003.rtsr").exists());
        drop(reader);
        assert!(held.exists());
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("rts-vox-walking-{label}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
