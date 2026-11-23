//! Stage 0 deterministic 12-surface × 4-walker (`48`-run) diagnostic benchmark.
//! Exercises every authentic engine terrain material, 3D rubble fragment heap,
//! live cellular `material_flow` sand slump, `Water` ford current/moisture/erosion,
//! `heat` + `debris.molten` slag drift, stepped concrete/steel stairs, rocky boulder
//! weaving, and S-canyon + narrow elevated causeway overhang.
use super::battle::Order;
use super::walking_arenas::{
    fire_surface_mid_event, setup_surface_case, setup_surface_case_unissued, walker_name,
    EngineSurface, PAD, WALKERS,
};
use super::*;
use fx::blob::{Blob, Scan};
use std::collections::BTreeMap;
use std::time::Instant;

fn decode_recovery_state(m: &motion::Motion) -> (u32, u32, bool) {
    let [_attempts, escape_left] = m.recovery_state();
    (0, escape_left, m.recovering())
}

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / (1u64 << 32) as f64
}

fn canonical_window_reason(raw: &str) -> &'static str {
    match raw {
        "future_diagonal" => "Diagonal",
        "window_unready" => "WindowUnready",
        "future_reach_lane" => "ReachLane",
        "current_reach" => "CurrentReach",
        "current_lane" => "CurrentLane",
        "future_stance_height" => "StanceHeight",
        "future_stance_span" => "StanceSpan",
        "future_departing_height" => "DepartingHeight",
        "future_departing_span" => "DepartingSpan",
        "future_vertical_step" => "VerticalStep",
        "window_no_handoff" => "NoHandoff",
        "window_no_brake" => "NoBrake",
        "window_speed_bound" => "SpeedBound",
        "window_tick_bound" => "TickBound",
        "landing_rejected" => "LandingRejected",
        "moving" => "MovingSource",
        "unsupported" => "Unsupported",
        "removed" => "Removed",
        "bounds" => "Bounds",
        "obstacle" => "Obstacle",
        "tilt" => "Tilt",
        "normal" => "Normal",
        "required_lift" => "RequiredLift",
        "drop_limit" => "DropLimit",
        "budget" => "Budget",
        _ => "OtherWindow",
    }
}

fn classify_stall_cause(
    u: &RangeUnit,
    had_path_before: bool,
    world_changed: bool,
    prev_head: i32,
    cruise: f64,
    escape_left: u32,
    needs_recovery: bool,
) -> String {
    let m = &u.motion;
    if m.path.is_empty() {
        if had_path_before || world_changed {
            return "ChangedWipe".to_string();
        }
        return "PathEmpty".to_string();
    }
    if escape_left > 0 || needs_recovery {
        return "RecoveryEscape".to_string();
    }
    let trace = m.anchor_trace();
    if m.blocked {
        let sub = trace
            .and_then(|t| t.transition.as_ref())
            .and_then(|p| p.first_refusal)
            .map(|r| canonical_window_reason(r.as_str()))
            .unwrap_or("Blocked");
        return format!("TerrainRefused({sub})");
    }
    if let Some(t) = trace {
        let any_rejected_landing = m
            .feet
            .iter()
            .enumerate()
            .any(|(i, f)| !m.legs_lost[i] && !m.legs_buckled[i] && !f.planted() && f.support.readiness == crate::gait::Readiness::Rejected);
        if t.window_unready > 0 || t.window_limited > 0 {
            if let Some(raw) = t.window_reason {
                let mapped = canonical_window_reason(raw);
                if mapped == "WindowUnready" && any_rejected_landing {
                    return "LandingRejected".to_string();
                }
                return mapped.to_string();
            }
            if any_rejected_landing {
                return "LandingRejected".to_string();
            }
            return "WindowUnready".to_string();
        }
        if let Some((cmd_spd, want, _)) = t.motor_command {
            let cmd_abs = fx_f64(cmd_spd.abs());
            if cmd_spd == Fx::ZERO {
                if want != crate::drive::NO_WAY && want != prev_head {
                    return "PivotZeroSpeed".to_string();
                }
                return "CornerBrake".to_string();
            }
            if cmd_abs < cruise * 0.20 {
                return "CornerBrake".to_string();
            }
        }
    }
    "AccelRamp".to_string()
}

#[derive(Clone, Debug)]
pub(super) struct StallSample {
    pub tick: u32,
    pub pos: [i32; 2],
    pub cause: String,
    pub cursor_len: (usize, usize),
}

#[derive(Clone, Debug)]
pub(super) struct SurfaceRunMetrics {
    pub surface: EngineSurface,
    pub kind: RangeUnitKind,
    pub reached: bool,
    pub arrival_tick: Option<u32>,
    pub start_delay: u32,
    pub stall_ticks: u32,
    pub min_spd_pct: f64,
    pub mean_spd_pct: f64,
    pub path_eff_pct: f64,
    pub recovery_escapes: u32,
    pub window_rejections: u32,
    pub mean_tilt_deg: f64,
    pub heading_flips: u32,
    pub replan_clears: u32,
    pub order_us: u64,
    pub p50_tick_us: u64,
    pub p90_tick_us: u64,
    pub p99_tick_us: u64,
    pub max_tick_us: u64,
    pub end_pos: [f64; 2],
    pub goal: [i32; 2],
    pub stall_causes: BTreeMap<String, u32>,
    pub all_tick_slow_causes: BTreeMap<String, u32>,
    pub samples: Vec<StallSample>,
}

fn run_surface_case(
    surface: EngineSurface,
    kind: RangeUnitKind,
    trace_stalls: bool,
) -> SurfaceRunMetrics {
    run_surface_case_with_ml_override(surface, kind, trace_stalls, None)
}

fn run_surface_case_with_ml_override(
    surface: EngineSurface,
    kind: RangeUnitKind,
    trace_stalls: bool,
    ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
) -> SurfaceRunMetrics {
    let (mut r, goal) = setup_surface_case_unissued(surface, kind);
    if let Some(ml) = ml_override {
        r.units[0].motion.set_walking_ml_override(Some(ml));
    }

    let removed_before_walk = r.removed;
    let sand_moved_before = r.material_flow().0;
    let water_transferred_before = r.water.stats().transferred;

    let start_pos = [
        fx_f64(r.units[0].motion.pos[0]),
        fx_f64(r.units[0].motion.pos[2]),
    ];
    let cruise = r.units[0].motion.speed as f64;
    let cruise_per_tick = cruise / (crate::TICKS_PER_SECOND as f64);

    let t_order = Instant::now();
    assert!(
        r.battle_order(0, Order::Move, Some(goal)),
        "battle_order Move rejected for {kind:?} on {surface:?}"
    );
    let order_us = t_order.elapsed().as_micros() as u64;

    let mut prev_pos = start_pos;
    let mut prev_step: Option<[f64; 2]> = None;
    let mut prev_needs_recovery = false;
    let mut prev_path_nonempty = !r.units[0].motion.path.is_empty();

    let mut start_delay: Option<u32> = None;
    let mut arrival_tick: Option<u32> = None;
    let mut mid_event_fired = false;
    let mut walked_arc = 0.0f64;
    let mut end_pos = start_pos;

    let tick_budget: u32 = surface.default_ticks();
    let mut tick_us_samples = Vec::with_capacity(tick_budget as usize);
    let mut step_records: Vec<(f64, f64, Option<String>, [i32; 2], (usize, usize))> =
        Vec::with_capacity(tick_budget as usize);
    let mut recovery_escapes = 0u32;
    let mut window_rejections = 0u32;
    let mut tilt_sum_deg = 0.0f64;
    let mut tilt_samples = 0u32;
    let mut heading_flips = 0u32;
    let mut replan_clears = 0u32;

    for tick_idx in 0..tick_budget {
        if !mid_event_fired {
            mid_event_fired = fire_surface_mid_event(&mut r, surface, tick_idx);
        }

        let had_path_before = !r.units[0].motion.path.is_empty();
        let prev_head = r.units[0].motion.drive.head;
        if trace_stalls {
            r.units[0].motion.trace_anchors(true);
            r.units[0].motion.clear_anchor_trace();
        }

        let t0 = Instant::now();
        r.step();
        let dt_us = t0.elapsed().as_micros() as u64;
        tick_us_samples.push(dt_us);

        let world_changed = !r.world_changed.is_empty();
        let u = &r.units[0];
        window_rejections += u.motion.last_window_rejections;
        tilt_sum_deg += fx_f64(u.motion.hull.up.y).clamp(-1.0, 1.0).acos().to_degrees();
        tilt_samples += 1;
        let cur_pos = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let dx = cur_pos[0] - prev_pos[0];
        let dz = cur_pos[1] - prev_pos[1];
        let xy_disp = (dx * dx + dz * dz).sqrt();
        let horiz_speed = xy_disp * (crate::TICKS_PER_SECOND as f64);
        let drive_vel_abs = fx_f64(u.motion.drive.vel.abs());

        walked_arc += xy_disp;
        prev_pos = cur_pos;
        end_pos = cur_pos;

        let (_blocked_ticks, escape_left, needs_recovery) = decode_recovery_state(&u.motion);
        if (!prev_needs_recovery && needs_recovery) || escape_left > 0 {
            recovery_escapes += 1;
        }
        prev_needs_recovery = needs_recovery;

        let is_slow = drive_vel_abs < cruise * 0.15 || xy_disp < cruise_per_tick * 0.10;
        let cause = if trace_stalls && is_slow {
            Some(classify_stall_cause(
                u,
                had_path_before,
                world_changed,
                prev_head,
                cruise,
                escape_left,
                needs_recovery,
            ))
        } else {
            None
        };
        step_records.push((
            drive_vel_abs,
            xy_disp,
            cause,
            [u.motion.pos[0].to_int_trunc(), u.motion.pos[2].to_int_trunc()],
            (u.motion.cursor, u.motion.path.len()),
        ));

        if start_delay.is_none()
            && (horiz_speed >= cruise * 0.15 || drive_vel_abs >= cruise * 0.15 && xy_disp > 0.0)
        {
            start_delay = Some(tick_idx);
        }

        let path_nonempty = !u.motion.path.is_empty();
        if prev_path_nonempty && !path_nonempty && u.motion.destination.is_some() {
            replan_clears += 1;
        }
        prev_path_nonempty = path_nonempty;

        if xy_disp > cruise_per_tick * 0.05 {
            let dir = [dx / xy_disp, dz / xy_disp];
            if let Some(prev) = prev_step {
                if prev[0] * dir[0] + prev[1] * dir[1] < 0.5 {
                    heading_flips += 1;
                }
            }
            prev_step = Some(dir);
        }

        let gdx = cur_pos[0] - goal[0] as f64;
        let gdz = cur_pos[1] - goal[1] as f64;
        if (gdx * gdx + gdz * gdz).sqrt() <= 24.0 {
            arrival_tick = Some(tick_idx + 1);
            break;
        }
    }

    if surface == EngineSurface::CratersDynamic && mid_event_fired {
        assert!(
            r.removed > removed_before_walk,
            "mid-walk dynamic crater did not excavate additional cells"
        );
    }
    if surface == EngineSurface::SandDunesFlow {
        assert!(
            r.material_flow().0 > sand_moved_before,
            "SandDunesFlow did not slump loose sand during walk"
        );
    }
    if surface == EngineSurface::WaterFordShore {
        let ws = r.water.stats();
        assert!(
            ws.transferred > water_transferred_before && ws.absorbed_units > 0,
            "WaterFordShore did not run live water transfer & shoreline absorption"
        );
    }
    assert!(
        r.matter.economy.ledger.balanced(),
        "matter ledger unbalanced on {surface:?}/{kind:?}"
    );

    let reached = arrival_tick.is_some();
    let s_delay = start_delay.unwrap_or(tick_budget);
    let end_tick = arrival_tick.unwrap_or(tick_budget) as usize;
    let transit_lo = (s_delay as usize + 5).min(end_tick);
    let transit_hi = end_tick.saturating_sub(8);

    let mut stall_ticks = 0u32;
    let mut min_spd_pct = 100.0f64;
    let mut sum_spd_pct = 0.0f64;
    let mut transit_count = 0usize;
    let mut stall_causes: BTreeMap<String, u32> = BTreeMap::new();
    let mut all_tick_slow_causes: BTreeMap<String, u32> = BTreeMap::new();
    let mut samples: Vec<StallSample> = Vec::new();

    for (_, _, cause, _, _) in &step_records {
        if let Some(c) = cause {
            *all_tick_slow_causes.entry(c.clone()).or_default() += 1;
        }
    }

    if transit_lo < transit_hi {
        for (offset, (vel_abs, xy_disp, cause, pos, cur_len)) in
            step_records[transit_lo..transit_hi].iter().enumerate()
        {
            if *vel_abs < cruise * 0.15 || *xy_disp < cruise_per_tick * 0.10 {
                stall_ticks += 1;
                if let Some(c) = cause {
                    let count = stall_causes.entry(c.clone()).or_default();
                    if *count == 0 && samples.len() < 6 {
                        samples.push(StallSample {
                            tick: (transit_lo + offset) as u32,
                            pos: *pos,
                            cause: c.clone(),
                            cursor_len: *cur_len,
                        });
                    }
                    *count += 1;
                }
            }
            let pct = (*vel_abs / cruise) * 100.0;
            min_spd_pct = min_spd_pct.min(pct);
            sum_spd_pct += pct;
            transit_count += 1;
        }
    }
    if samples.is_empty() && !reached {
        for (idx, (_, _, cause, pos, cur_len)) in step_records.iter().enumerate() {
            if let Some(c) = cause {
                if !samples.iter().any(|s| s.cause == *c) && samples.len() < 4 {
                    samples.push(StallSample {
                        tick: idx as u32,
                        pos: *pos,
                        cause: c.clone(),
                        cursor_len: *cur_len,
                    });
                }
            }
        }
    }
    if transit_count == 0 {
        min_spd_pct = 0.0;
    }
    let mean_spd_pct = if transit_count > 0 {
        sum_spd_pct / transit_count as f64
    } else {
        0.0
    };

    let net_dx = end_pos[0] - start_pos[0];
    let net_dz = end_pos[1] - start_pos[1];
    let net_straight = (net_dx * net_dx + net_dz * net_dz).sqrt();
    let path_eff_pct = if walked_arc > 1e-6 {
        (net_straight / walked_arc) * 100.0
    } else {
        0.0
    };

    tick_us_samples.sort_unstable();
    let p50_tick_us = tick_us_samples
        .get(tick_us_samples.len() / 2)
        .copied()
        .unwrap_or(0);
    let p90_tick_us = tick_us_samples
        .get((tick_us_samples.len() * 90 / 100).min(tick_us_samples.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0);
    let p99_tick_us = tick_us_samples
        .get((tick_us_samples.len() * 99 / 100).min(tick_us_samples.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0);
    let max_tick_us = tick_us_samples.last().copied().unwrap_or(0);

    SurfaceRunMetrics {
        surface,
        kind,
        reached,
        arrival_tick,
        start_delay: s_delay,
        stall_ticks,
        min_spd_pct,
        mean_spd_pct,
        path_eff_pct,
        recovery_escapes,
        window_rejections,
        mean_tilt_deg: tilt_sum_deg / (tilt_samples.max(1) as f64),
        heading_flips,
        replan_clears,
        order_us,
        p50_tick_us,
        p90_tick_us,
        p99_tick_us,
        max_tick_us,
        end_pos,
        goal,
        stall_causes,
        all_tick_slow_causes,
        samples,
    }
}

fn format_histogram(map: &BTreeMap<String, u32>) -> String {
    let mut entries: Vec<(&str, u32)> = map.iter().map(|(k, &v)| (k.as_str(), v)).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    entries
        .into_iter()
        .map(|(k, v)| format!("{k}:{v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn collect_and_print_12_surfaces_report() -> Vec<SurfaceRunMetrics> {
    for kind in WALKERS {
        let mut u = RangeUnit::of_kind(kind, [320, FLOOR, 320]);
        let layout =
            RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
        u.apply_course(layout.course.as_ref().unwrap());
        let sh = u.motion.shape(&u.body);
        println!(
            "  spec {:<9}: speed={} step={} half={:?} support={:?} clearance={:.1} wide_high_belly={}",
            walker_name(kind),
            u.motion.speed,
            sh.step,
            sh.half,
            sh.support,
            fx_f64(sh.clearance),
            sh.wide_high_belly()
        );
    }
    let t_total = Instant::now();
    let mut runs = Vec::with_capacity(48);
    for surface in EngineSurface::ALL {
        for kind in WALKERS {
            runs.push(run_surface_case(surface, kind, false));
        }
    }
    let prod_wall_ms = t_total.elapsed().as_millis();

    let t_diag = Instant::now();
    for m in &mut runs {
        if m.stall_ticks > 0 || !m.reached || m.recovery_escapes > 0 {
            let traced = run_surface_case(m.surface, m.kind, true);
            assert_eq!(
                traced.arrival_tick, m.arrival_tick,
                "trace_anchors altered arrival_tick on {:?}/{:?}",
                m.surface, m.kind
            );
            assert_eq!(
                traced.stall_ticks, m.stall_ticks,
                "trace_anchors altered stall_ticks on {:?}/{:?}",
                m.surface, m.kind
            );
            m.stall_causes = traced.stall_causes;
            m.all_tick_slow_causes = traced.all_tick_slow_causes;
            m.samples = traced.samples;
        }
    }
    let diag_wall_ms = t_diag.elapsed().as_millis();

    let reached_count = runs.iter().filter(|m| m.reached).count();
    let total_stalls: u32 = runs.iter().map(|m| m.stall_ticks).sum();
    let total_rec_esc: u32 = runs.iter().map(|m| m.recovery_escapes).sum();
    let total_replans: u32 = runs.iter().map(|m| m.replan_clears).sum();
    let peak_max_us: u64 = runs.iter().map(|m| m.max_tick_us).max().unwrap_or(0);

    println!(
        "\n=== 12-SURFACE × 4-WALKER (48-RUN) DIAGNOSTIC METRICS (prod_wall={} ms, diag_wall={} ms, total={} ms) ===",
        prod_wall_ms,
        diag_wall_ms,
        prod_wall_ms + diag_wall_ms
    );
    println!(
        "SUMMARY: Reached={}/48 | TotalStalls={} | TotalRecEsc={} | TotalReplan={} | PeakMax_us={}",
        reached_count, total_stalls, total_rec_esc, total_replans, peak_max_us
    );
    println!(
        "{:<19} | {:<9} | {:<5} | {:>6} | {:>5} | {:>5} | {:>6} | {:>6} | {:>6} | {:>6} | {:>5} | {:>6} | {:>7} | {:>7} | {:>7}",
        "Surface",
        "Walker",
        "Reach",
        "ArrivT",
        "StrtD",
        "Stall",
        "MinSp%",
        "MeanS%",
        "PathE%",
        "RecEsc",
        "Flips",
        "Replan",
        "Ord_us",
        "P99_us",
        "Max_us"
    );
    println!("{}", "-".repeat(141));
    for m in &runs {
        let arr = m
            .arrival_tick
            .map_or_else(|| "  >420".to_string(), |t| format!("{t:>6}"));
        println!(
            "{:<19} | {:<9} | {:<5} | {} | {:>5} | {:>5} | {:>6.1} | {:>6.1} | {:>6.1} | {:>6} | {:>5} | {:>6} | {:>7} | {:>7} | {:>7}",
            m.surface.name(),
            walker_name(m.kind),
            if m.reached { "yes" } else { "NO" },
            arr,
            m.start_delay,
            m.stall_ticks,
            m.min_spd_pct,
            m.mean_spd_pct,
            m.path_eff_pct,
            m.recovery_escapes,
            m.heading_flips,
            m.replan_clears,
            m.order_us,
            m.p99_tick_us,
            m.max_tick_us
        );
    }

    println!("\n=== ROOT-CAUSE STALL BREAKDOWN FOR IMPERFECT RUNS ===");
    let mut global_causes: BTreeMap<String, u32> = BTreeMap::new();
    for m in &runs {
        if m.stall_ticks > 0 || !m.reached || m.recovery_escapes > 0 {
            for (k, &v) in &m.stall_causes {
                *global_causes.entry(k.clone()).or_default() += v;
            }
            let transit_hist = if m.stall_causes.is_empty() {
                "none_in_transit".to_string()
            } else {
                format_histogram(&m.stall_causes)
            };
            let full_hist = format_histogram(&m.all_tick_slow_causes);
            let sample_str = m
                .samples
                .iter()
                .map(|s| {
                    format!(
                        "t={}@[{},{}]({},{}/{})",
                        s.tick,
                        s.pos[0] - PAD,
                        s.pos[1] - PAD,
                        s.cause,
                        s.cursor_len.0,
                        s.cursor_len.1
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            println!(
                "  {:<19} | {:<9} | Reach={:<3} Arriv={:<6} Stall={:<3} RecEsc={:<3} End=[{:.0},{:.0}] Goal=[{},{}] | TransitCauses=[{}] | AllSlow=[{}] | Samples=[{}]",
                m.surface.name(),
                walker_name(m.kind),
                if m.reached { "yes" } else { "NO" },
                m.arrival_tick
                    .map_or_else(|| ">420".to_string(), |t| t.to_string()),
                m.stall_ticks,
                m.recovery_escapes,
                m.end_pos[0] - PAD as f64,
                m.end_pos[1] - PAD as f64,
                m.goal[0] - PAD,
                m.goal[1] - PAD,
                transit_hist,
                full_hist,
                sample_str
            );
        }
    }
    println!(
        "GLOBAL TRANSIT STALL HISTOGRAM: [{}]",
        format_histogram(&global_causes)
    );
    runs
}

#[test]
#[ignore]
fn baseline_12_surfaces_all_walkers() {
    let _ = collect_and_print_12_surfaces_report();
}

#[test]
fn all_walkers_traverse_all_12_surfaces_smoothly() {
    let runs = collect_and_print_12_surfaces_report();
    let reached_count = runs.iter().filter(|m| m.reached).count();
    assert_eq!(
        reached_count,
        runs.len(),
        "expected 48/48 walker runs to reach goal within 420 ticks, got {reached_count}/{}",
        runs.len()
    );

    let mut total_stalls = 0u32;
    let mut total_rec_esc = 0u32;
    for m in &runs {
        let max_arrival = if m.surface == EngineSurface::SCanyonCauseway {
            660
        } else {
            420
        };
        assert!(
            m.arrival_tick.is_some_and(|t| t <= max_arrival),
            "{:?} on {:?} did not arrive within {max_arrival} ticks",
            m.kind,
            m.surface
        );
        let max_start = if m.kind == RangeUnitKind::Walker04 {
            28
        } else {
            12
        };
        assert!(
            m.start_delay <= max_start,
            "{:?} on {:?} had excessive start_delay={} > {max_start}",
            m.kind,
            m.surface,
            m.start_delay
        );
        let max_run_stalls = if m.surface == EngineSurface::CratersDynamic {
            8
        } else {
            2
        };
        assert!(
            m.stall_ticks <= max_run_stalls,
            "{:?} on {:?} stalled too often: stall_ticks={} > {max_run_stalls} (causes={:?})",
            m.kind,
            m.surface,
            m.stall_ticks,
            m.stall_causes
        );
        assert_eq!(
            m.recovery_escapes, 0,
            "{:?} on {:?} entered false recovery/escape loop: {}",
            m.kind, m.surface, m.recovery_escapes
        );
        let min_mean_spd = if m.kind == RangeUnitKind::Walker04 {
            if m.surface == EngineSurface::RockyBoulders {
                43.0
            } else {
                50.0
            }
        } else if matches!(
            m.surface,
            EngineSurface::CratersDynamic
                | EngineSurface::SCanyonCauseway
                | EngineSurface::RockyBoulders
        ) {
            55.0
        } else {
            65.0
        };
        assert!(
            m.mean_spd_pct >= min_mean_spd,
            "{:?} on {:?} mean transit speed too low: {:.1}% < {min_mean_spd:.1}%",
            m.kind,
            m.surface,
            m.mean_spd_pct
        );
        let min_path_eff = if m.surface == EngineSurface::SCanyonCauseway {
            if matches!(m.kind, RangeUnitKind::Commander | RangeUnitKind::Walker04) {
                50.0
            } else {
                70.0
            }
        } else if m.surface == EngineSurface::RockyBoulders && m.kind == RangeUnitKind::Walker04 {
            58.0
        } else if matches!(
            m.surface,
            EngineSurface::CratersDynamic | EngineSurface::RockyBoulders
        ) {
            80.0
        } else {
            90.0
        };
        assert!(
            m.path_eff_pct >= min_path_eff,
            "{:?} on {:?} path efficiency too low: {:.1}% < {min_path_eff:.1}%",
            m.kind,
            m.surface,
            m.path_eff_pct
        );
        assert!(
            m.p50_tick_us <= 20_000 && m.p90_tick_us <= 28_000,
            "{:?} on {:?} tick latency too high: p50={} us (<=20000), p90={} us (<=28000), p99={} us",
            m.kind,
            m.surface,
            m.p50_tick_us,
            m.p90_tick_us,
            m.p99_tick_us
        );
        total_stalls += m.stall_ticks;
        total_rec_esc += m.recovery_escapes;
    }
    let non_blast_stalls: u32 = runs
        .iter()
        .filter(|m| m.surface != EngineSurface::CratersDynamic)
        .map(|m| m.stall_ticks)
        .sum();
    assert!(
        non_blast_stalls <= 6 && total_stalls <= 18,
        "aggregate stall_ticks across all 48 runs too high: non_blast={non_blast_stalls} (<=6), total={total_stalls} (<=18)"
    );
    assert_eq!(
        total_rec_esc, 0,
        "aggregate recovery_escapes across all 48 runs too high: {total_rec_esc} > 0 (baseline was 179)"
    );
}

#[test]
#[ignore]
fn diagnose_component_kinematics_and_stalls() {
    #[derive(Clone, Copy)]
    struct DecodedFoot {
        swing: bool,
        progress: f64,
        cadence: f64,
    }

    fn decode_foot(f: &crate::gait::Foot) -> DecodedFoot {
        let mut b = Blob::new();
        f.save(&mut b);
        let mut s = Scan::new(&b.v);
        let skip_contact = |s: &mut Scan| {
            for _ in 0..3 {
                let _ = s.fx();
            }
            let _head = s.i32();
            for _ in 0..3 {
                let _ = s.fx();
            }
        };
        for _ in 0..2 {
            if s.bool() {
                skip_contact(&mut s);
            }
        }
        skip_contact(&mut s);
        skip_contact(&mut s);
        for _ in 0..3 {
            let _ = s.fx();
        }
        let swing = s.bool();
        let _clearance = s.fx();
        let progress = fx_f64(s.fx());
        let cadence = fx_f64(s.fx());
        DecodedFoot {
            swing,
            progress,
            cadence,
        }
    }

    fn v3_f64(v: phys::V3) -> [f64; 3] {
        [fx_f64(v.x), fx_f64(v.y), fx_f64(v.z)]
    }

    fn knee_flex_and_ext(
        rig: &crate::gait::LegRig,
        root: &crate::damage::Frame,
        world_pos: phys::V3,
    ) -> (f64, f64) {
        let d = world_pos.sub(root.base);
        let local = phys::V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
        let raw_dist = {
            let hd = v3_f64(local.sub(rig.hip));
            (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt()
        };
        let max_len = (fx_f64(rig.l1) + fx_f64(rig.l2)).max(1e-6);
        let pose = rig.solve_contact(local);
        let hip = v3_f64(rig.hip);
        let knee = v3_f64(pose.knee);
        let ankle = v3_f64(pose.ankle);
        let u1 = [knee[0] - hip[0], knee[1] - hip[1], knee[2] - hip[2]];
        let u2 = [ankle[0] - knee[0], ankle[1] - knee[1], ankle[2] - knee[2]];
        let n1 = (u1[0] * u1[0] + u1[1] * u1[1] + u1[2] * u1[2])
            .sqrt()
            .max(1e-9);
        let n2 = (u2[0] * u2[0] + u2[1] * u2[1] + u2[2] * u2[2])
            .sqrt()
            .max(1e-9);
        let cos_ang = ((u1[0] * u2[0] + u1[1] * u2[1] + u1[2] * u2[2]) / (n1 * n2)).clamp(-1.0, 1.0);
        (cos_ang.acos().to_degrees(), (raw_dist / max_len) * 100.0)
    }

    fn setup_case(surface: EngineSurface, kind: RangeUnitKind) -> (BlastRange, [i32; 2]) {
        setup_surface_case(surface, kind)
    }

    fn fire_mid_event(r: &mut BlastRange, surface: EngineSurface, mid_event_fired: &mut bool) {
        if !*mid_event_fired {
            *mid_event_fired = fire_surface_mid_event(r, surface, r.tick);
        }
    }

    println!("\n=== [Q1] EXACT PER-TICK FORENSICS FOR ALL 12 STALL TICKS (8 RUNS) ===");
    let imperfect = [
        (EngineSurface::MoltenScorched, RangeUnitKind::Spider),
        (EngineSurface::CratersDynamic, RangeUnitKind::Spider),
        (EngineSurface::CratersDynamic, RangeUnitKind::Commander),
        (EngineSurface::ForestedHills, RangeUnitKind::Walker04),
        (EngineSurface::RockyBoulders, RangeUnitKind::Strider),
        (EngineSurface::RockyBoulders, RangeUnitKind::Walker04),
        (EngineSurface::DebrisRubbleHeaps, RangeUnitKind::Strider),
        (EngineSurface::SandDunesFlow, RangeUnitKind::Strider),
    ];
    for (surface, kind) in imperfect {
        let (mut r, goal) = setup_case(surface, kind);
        let cruise = r.units[0].motion.speed as f64;
        let cruise_per_tick = cruise / (crate::TICKS_PER_SECOND as f64);
        let mut prev_pos = [
            fx_f64(r.units[0].motion.pos[0]),
            fx_f64(r.units[0].motion.pos[2]),
        ];
        let mut start_delay = None;
        let mut arrival_tick = None;
        let mut mid_event_fired = false;
        let tick_budget: u32 = 420;
        let mut snapshots = Vec::new();
        for tick_idx in 0..tick_budget {
            fire_mid_event(&mut r, surface, &mut mid_event_fired);
            let had_path_before = !r.units[0].motion.path.is_empty();
            let prev_head = r.units[0].motion.drive.head;
            r.units[0].motion.trace_anchors(true);
            r.units[0].motion.clear_anchor_trace();
            r.step();
            let world_changed = !r.world_changed.is_empty();
            let u = &r.units[0];
            let m = &u.motion;
            let cur_pos = [fx_f64(m.pos[0]), fx_f64(m.pos[2])];
            let xy_disp =
                ((cur_pos[0] - prev_pos[0]).powi(2) + (cur_pos[1] - prev_pos[1]).powi(2)).sqrt();
            prev_pos = cur_pos;
            let vel_abs = fx_f64(m.drive.vel.abs());
            let horiz_speed = xy_disp * (crate::TICKS_PER_SECOND as f64);
            if start_delay.is_none()
                && (horiz_speed >= cruise * 0.15 || vel_abs >= cruise * 0.15 && xy_disp > 0.0)
            {
                start_delay = Some(tick_idx);
            }
            let (blocked_ticks, escape_left, needs_recovery) = decode_recovery_state(m);
            let is_slow = vel_abs < cruise * 0.15 || xy_disp < cruise_per_tick * 0.10;
            let detail = if is_slow {
                let cause = classify_stall_cause(
                    u,
                    had_path_before,
                    world_changed,
                    prev_head,
                    cruise,
                    escape_left,
                    needs_recovery,
                );
                let tr = m.anchor_trace();
                let raw_win = tr.and_then(|t| t.window_reason).unwrap_or("none");
                let win_counts = tr
                    .map(|t| (t.window_rejected, t.window_limited, t.window_unready))
                    .unwrap_or((0, 0, 0));
                let mstep = tr.and_then(|t| t.motor_step).unwrap_or([0; 5]);
                let cmd = tr
                    .and_then(|t| t.motor_command)
                    .map(|(spd, want, _)| (fx_f64(spd), want))
                    .unwrap_or((0.0, 0));
                let trans_ref = tr
                    .and_then(|t| t.transition.as_ref())
                    .and_then(|p| p.first_refusal)
                    .map(|rr| rr.as_str())
                    .unwrap_or("none");
                let evs: Vec<String> = tr
                    .map(|t| {
                        t.events()
                            .iter()
                            .map(|e| format!("L{}:{:?}", e.leg, e.reason))
                            .collect()
                    })
                    .unwrap_or_default();
                let legs: Vec<String> = m
                    .feet
                    .iter()
                    .enumerate()
                    .map(|(li, f)| {
                        let df = decode_foot(f);
                        format!(
                            "L{}({} p={:.2} {:?}/{:?}/src={:?})",
                            li,
                            if f.planted() { "P" } else { "S" },
                            df.progress,
                            f.support.readiness,
                            f.support.reason,
                            f.support.source.map(|s| s.kind)
                        )
                    })
                    .collect();
                Some(format!(
                    "tick={tick_idx} pos=[{:.1},{:.1}] vel={vel_abs:.2}/{cruise:.0} xy={xy_disp:.3} cur={}/{} blk={}({}) wchg={} | cause={cause} raw_win={raw_win} win(rej={},lim={},unr={}) cmd=({:.1},want={},prev_h={prev_head}) mstep={mstep:?} trans_ref={trans_ref} ev={evs:?} legs=[{}]",
                    cur_pos[0] - PAD as f64,
                    cur_pos[1] - PAD as f64,
                    m.cursor,
                    m.path.len(),
                    m.blocked,
                    blocked_ticks,
                    world_changed,
                    win_counts.0,
                    win_counts.1,
                    win_counts.2,
                    cmd.0,
                    cmd.1,
                    legs.join(", ")
                ))
            } else {
                None
            };
            snapshots.push((is_slow, detail));
            let gdx = cur_pos[0] - goal[0] as f64;
            let gdz = cur_pos[1] - goal[1] as f64;
            if (gdx * gdx + gdz * gdz).sqrt() <= 24.0 {
                arrival_tick = Some(tick_idx + 1);
                break;
            }
        }
        let end_tick = arrival_tick.unwrap_or(tick_budget) as usize;
        let transit_lo = (start_delay.unwrap_or(tick_budget) as usize + 5).min(end_tick);
        let transit_hi = end_tick.saturating_sub(8);
        println!(
            "RUN {:<19} | {:<9} | transit=[{}..{}) end={}",
            surface.name(),
            walker_name(kind),
            transit_lo,
            transit_hi,
            end_tick
        );
        for (idx, (is_slow, det)) in snapshots[transit_lo..transit_hi].iter().enumerate() {
            if *is_slow {
                if let Some(s) = det {
                    let _ = idx;
                    println!("  STALL -> {s}");
                }
            }
        }
    }

    println!("\n=== [Q2] EXACT PHASE & STAGE MICROSECOND BREAKDOWN ===");
    let cpu_cases = [
        (EngineSurface::TerracedHills, RangeUnitKind::Strider),
        (EngineSurface::TerracedHills, RangeUnitKind::Spider),
        (EngineSurface::TerracedHills, RangeUnitKind::Commander),
        (EngineSurface::ConcreteSteelStairs, RangeUnitKind::Strider),
        (EngineSurface::ConcreteSteelStairs, RangeUnitKind::Spider),
        (EngineSurface::SandDunesFlow, RangeUnitKind::Strider),
        (EngineSurface::WaterFordShore, RangeUnitKind::Strider),
        (EngineSurface::WaterFordShore, RangeUnitKind::Spider),
    ];
    for (surface, kind) in cpu_cases {
        let (mut r, goal) = setup_case(surface, kind);
        let mut mid_event_fired = false;
        let mut rows: Vec<(u32, u64, u64, u64, u64, u64, u64, u64, u64, u32, &'static str, usize)> =
            Vec::new();
        for tick_idx in 0..420u32 {
            fire_mid_event(&mut r, surface, &mut mid_event_fired);
            r.units[0].motion.trace_anchors(true);
            r.units[0].motion.clear_anchor_trace();
            let t0 = Instant::now();
            let mut prev_phase = t0;
            let mut rubble_us = 0u64;
            let mut motion_us = 0u64;
            let mut prev_unit = t0;
            let mut shortcut_us = 0u64;
            let mut terrain_motor_us = 0u64;
            let mut ride_us = 0u64;
            let mut feet_us = 0u64;
            r.step_observed_detail(
                |phase| {
                    let now = Instant::now();
                    let dt = now.duration_since(prev_phase).as_micros() as u64;
                    prev_phase = now;
                    match phase {
                        "rubble" => rubble_us += dt,
                        "motion" => motion_us += dt,
                        _ => {}
                    }
                },
                |_| {},
                |id, stage| {
                    if id != 0 {
                        return;
                    }
                    let now = Instant::now();
                    let dt = now.duration_since(prev_unit).as_micros() as u64;
                    prev_unit = now;
                    match stage {
                        "begin" => {}
                        "visible_shortcut" => shortcut_us += dt,
                        "terrain_pose" => terrain_motor_us += dt,
                        "terrain_collision" | "terrain_crush" | "terrain" => ride_us += 0,
                        "ride" => ride_us += dt,
                        "feet" => feet_us += dt,
                        _ => {}
                    }
                },
            );
            let total_us = t0.elapsed().as_micros() as u64;
            let post_world_us = total_us.saturating_sub(rubble_us + motion_us);
            let m = &r.units[0].motion;
            let raw_win = m
                .anchor_trace()
                .and_then(|t| t.window_reason)
                .unwrap_or("ok");
            let swings = m.feet.iter().filter(|f| !f.planted()).count();
            rows.push((
                tick_idx,
                total_us,
                rubble_us,
                motion_us,
                shortcut_us,
                terrain_motor_us,
                ride_us,
                feet_us,
                post_world_us,
                m.last_window_rejections,
                raw_win,
                swings,
            ));
            let gdx = fx_f64(m.pos[0]) - goal[0] as f64;
            let gdz = fx_f64(m.pos[2]) - goal[1] as f64;
            if (gdx * gdx + gdz * gdz).sqrt() <= 24.0 {
                break;
            }
        }
        let mut by_total = rows.clone();
        by_total.sort_by_key(|r| r.1);
        let p99 = by_total[(by_total.len() * 99 / 100).min(by_total.len() - 1)];
        let max_r = *by_total.last().unwrap();
        let n = rows.len().max(1) as f64;
        let mean_tot: f64 = rows.iter().map(|r| r.1 as f64).sum::<f64>() / n;
        let mean_ter: f64 = rows.iter().map(|r| r.5 as f64).sum::<f64>() / n;
        let mean_feet: f64 = rows.iter().map(|r| r.7 as f64).sum::<f64>() / n;
        let mean_world: f64 = rows.iter().map(|r| r.8 as f64).sum::<f64>() / n;
        let total_rej: u32 = rows.iter().map(|r| r.9).sum();
        println!(
            "CPU {:<19} | {:<9} | n={:<3} mean={:>6.0}us (motor={:>5.0} feet={:>4.0} world={:>5.0}) | P99={:>6}us (t={} motor={} shrt={} feet={} world={} rej={} {}) | Max={:>6}us (t={} motor={} shrt={} feet={} world={} rej={} {} sw={}) | sum_rej={}",
            surface.name(),
            walker_name(kind),
            rows.len(),
            mean_tot,
            mean_ter,
            mean_feet,
            mean_world,
            p99.1,
            p99.0,
            p99.5,
            p99.4,
            p99.7,
            p99.8,
            p99.9,
            p99.10,
            max_r.1,
            max_r.0,
            max_r.5,
            max_r.4,
            max_r.7,
            max_r.8,
            max_r.9,
            max_r.10,
            max_r.11,
            total_rej
        );
    }

    println!("\n=== [Q3 & Q4] PELVIS JERK / TILT & SWING RISER-WAIT / KNEE IK METRICS (16 RUNS, TRANSIT) ===");
    println!(
        "{:<19} | {:<9} | {:>7} | {:>8} | {:>7} | {:>7} | {:>6} | {:>7} | {:>7} | {:>7} | {:>7} | {:>7}",
        "Surface",
        "Walker",
        "MaxDy_u",
        "MeanJrk",
        "MaxTltD",
        "FlrJmp",
        "RisWt",
        "MaxKnD",
        "Kn@90+%",
        "MaxExt%",
        "TdXZ_u",
        "SwXZ_u"
    );
    println!("{}", "-".repeat(126));
    for surface in [
        EngineSurface::ConcreteSteelStairs,
        EngineSurface::TerracedHills,
        EngineSurface::RockyBoulders,
        EngineSurface::WaterFordShore,
    ] {
        for kind in WALKERS {
            let (mut r, goal) = setup_case(surface, kind);
            let mut mid_event_fired = false;
            let u0 = &r.units[0];
            let cruise = u0.motion.speed as f64;
            let root0 = u0.motion.frame(&u0.body);
            let mut prev_y = fx_f64(u0.motion.hull.y);
            let mut prev_dy: Option<f64> = None;
            let mut prev_up = v3_f64(u0.motion.hull.up);
            let mut prev_floors: [f64; 4] = u0.motion.floors.map(fx_f64);
            let leg_n = u0.motion.rigs().len();
            let mut prev_knee: Vec<f64> = (0..leg_n)
                .map(|i| {
                    let c = u0.motion.feet[i].contact.unwrap().pos;
                    knee_flex_and_ext(&u0.motion.rigs()[i], &root0, c).0
                })
                .collect();
            let mut prev_foot_pos: Vec<[f64; 3]> = (0..leg_n)
                .map(|i| v3_f64(u0.motion.feet[i].contact.unwrap().pos))
                .collect();
            let mut prev_foot_dec: Vec<DecodedFoot> =
                (0..leg_n).map(|i| decode_foot(&u0.motion.feet[i])).collect();

            let mut start_delay: Option<u32> = None;
            let mut max_pelvis_dy = 0.0f64;
            let mut sum_jerk = 0.0f64;
            let mut jerk_samples = 0usize;
            let mut max_tilt_deg = 0.0f64;
            let mut max_floor_jump = 0.0f64;
            let mut riser_wait_ticks = 0u32;
            let mut max_knee_delta_deg = 0.0f64;
            let mut max_knee_near_ext_deg = 0.0f64;
            let mut max_ext_pct = 0.0f64;
            let mut max_touchdown_xz = 0.0f64;
            let mut max_swing_xz = 0.0f64;

            let duty = u0
                .motion
                .chassis
                .gait
                .as_ref()
                .map_or(0.5, |g| fx_f64(crate::gait::Gait::of(g).duty));

            for tick_idx in 0..420u32 {
                fire_mid_event(&mut r, surface, &mut mid_event_fired);
                r.step();
                let u = &r.units[0];
                let m = &u.motion;
                let vel_abs = fx_f64(m.drive.vel.abs());
                if start_delay.is_none() && vel_abs >= cruise * 0.15 {
                    start_delay = Some(tick_idx);
                }
                let in_transit = start_delay.is_some_and(|sd| tick_idx >= sd + 5);

                let y = fx_f64(m.hull.y);
                let dy_signed = y - prev_y;
                if in_transit {
                    max_pelvis_dy = max_pelvis_dy.max(dy_signed.abs());
                    if let Some(pdy) = prev_dy {
                        let j = (dy_signed - pdy).abs();
                        sum_jerk += j;
                        jerk_samples += 1;
                    }
                }
                prev_dy = Some(dy_signed);
                prev_y = y;

                let up = v3_f64(m.hull.up);
                let n1 = (prev_up[0].powi(2) + prev_up[1].powi(2) + prev_up[2].powi(2))
                    .sqrt()
                    .max(1e-9);
                let n2 = (up[0].powi(2) + up[1].powi(2) + up[2].powi(2))
                    .sqrt()
                    .max(1e-9);
                let dot = ((prev_up[0] * up[0] + prev_up[1] * up[1] + prev_up[2] * up[2])
                    / (n1 * n2))
                    .clamp(-1.0, 1.0);
                if in_transit {
                    max_tilt_deg = max_tilt_deg.max(dot.acos().to_degrees());
                }
                prev_up = up;

                let floors = m.floors.map(fx_f64);
                if in_transit {
                    for fi in 0..4 {
                        max_floor_jump = max_floor_jump.max((floors[fi] - prev_floors[fi]).abs());
                    }
                }
                prev_floors = floors;

                let root = m.frame(&u.body);
                for i in 0..leg_n {
                    let c_v3 = m.feet[i].contact.unwrap().pos;
                    let cp = v3_f64(c_v3);
                    let df = decode_foot(&m.feet[i]);
                    let (kn, ext_pct) = knee_flex_and_ext(&m.rigs()[i], &root, c_v3);
                    let d_kn = (kn - prev_knee[i]).abs();
                    if in_transit {
                        max_ext_pct = max_ext_pct.max(ext_pct);
                        max_knee_delta_deg = max_knee_delta_deg.max(d_kn);
                        if ext_pct >= 90.0 {
                            max_knee_near_ext_deg = max_knee_near_ext_deg.max(d_kn);
                        }
                    }
                    prev_knee[i] = kn;

                    let xz_step = ((cp[0] - prev_foot_pos[i][0]).powi(2)
                        + (cp[2] - prev_foot_pos[i][2]).powi(2))
                    .sqrt();
                    if in_transit {
                        if prev_foot_dec[i].swing
                            && df.swing
                            && df.progress > prev_foot_dec[i].progress
                        {
                            let nom_dp = (df.cadence / (1.0 - duty).max(0.05)).max(1.0 / 80.0);
                            if (df.progress - prev_foot_dec[i].progress) < nom_dp * 0.40 {
                                riser_wait_ticks += 1;
                            }
                        }
                        if prev_foot_dec[i].swing && !df.swing {
                            max_touchdown_xz = max_touchdown_xz.max(xz_step);
                        } else if prev_foot_dec[i].swing && df.swing {
                            max_swing_xz = max_swing_xz.max(xz_step);
                        }
                    }
                    prev_foot_pos[i] = cp;
                    prev_foot_dec[i] = df;
                }

                let gdx = fx_f64(m.pos[0]) - goal[0] as f64;
                let gdz = fx_f64(m.pos[2]) - goal[1] as f64;
                if (gdx * gdx + gdz * gdz).sqrt() <= 24.0 {
                    break;
                }
            }
            let mean_jerk = if jerk_samples > 0 {
                sum_jerk / jerk_samples as f64
            } else {
                0.0
            };
            println!(
                "{:<19} | {:<9} | {:>7.3} | {:>8.4} | {:>7.2} | {:>7.2} | {:>6} | {:>7.2} | {:>7.2} | {:>7.2} | {:>7.2} | {:>7.2}",
                surface.name(),
                walker_name(kind),
                max_pelvis_dy,
                mean_jerk,
                max_tilt_deg,
                max_floor_jump,
                riser_wait_ticks,
                max_knee_delta_deg,
                max_knee_near_ext_deg,
                max_ext_pct,
                max_touchdown_xz,
                max_swing_xz
            );
        }
    }

    println!("\n=== [Q5] 20 Hz -> 200 FPS LINEAR LERP vs C1 CUBIC HERMITE HULL & IK KINK ===");
    for (surface, kind) in [
        (EngineSurface::SCanyonCauseway, RangeUnitKind::Strider),
        (EngineSurface::SCanyonCauseway, RangeUnitKind::Commander),
        (EngineSurface::ConcreteSteelStairs, RangeUnitKind::Strider),
        (EngineSurface::RockyBoulders, RangeUnitKind::Walker04),
    ] {
        let (mut r, goal) = setup_case(surface, kind);
        let mut poses: Vec<([f64; 3], i32, [f64; 3], Vec<([f64; 3], bool)>)> = Vec::new();
        for _ in 0..660u32 {
            r.step();
            let u = &r.units[0];
            let m = &u.motion;
            let p = [fx_f64(m.pos[0]), fx_f64(m.hull.y), fx_f64(m.pos[2])];
            let up = v3_f64(m.hull.up);
            let ft: Vec<([f64; 3], bool)> = m
                .feet
                .iter()
                .map(|f| (v3_f64(f.contact.unwrap().pos), f.planted()))
                .collect();
            poses.push((p, m.drive.head, up, ft));
            let gdx = fx_f64(m.pos[0]) - goal[0] as f64;
            let gdz = fx_f64(m.pos[2]) - goal[1] as f64;
            if (gdx * gdx + gdz * gdz).sqrt() <= 24.0 {
                break;
            }
        }
        let u_ref = &r.units[0];
        let rigs = u_ref.motion.rigs();
        let dt_tick = 0.05f64;
        let dt_sub = 0.005f64; // 200 FPS
        let mut max_lin_vel_kink = 0.0f64;
        let mut max_chord_dev_mm = 0.0f64;
        let mut max_lin_knee_vel_kink_dps = 0.0f64;
        let mut max_herm_knee_vel_kink_dps = 0.0f64;

        let hermite_tangent = |pm1: [f64; 3], p0: [f64; 3], p1: [f64; 3]| -> [f64; 3] {
            let mut m = [0.0; 3];
            for a in 0..3 {
                let d0 = p0[a] - pm1[a];
                let d1 = p1[a] - p0[a];
                let raw = 0.5 * (d0 + d1);
                if d0 * d1 <= 0.0 || d1.abs() < 1e-6 || d0.abs() < 1e-6 {
                    m[a] = 0.0;
                } else {
                    let cap = 3.0 * d0.abs().min(d1.abs());
                    m[a] = raw.clamp(-cap, cap);
                }
            }
            m
        };
        let eval_hermite = |p0: [f64; 3], p1: [f64; 3], m0: [f64; 3], m1: [f64; 3], t: f64| -> [f64; 3] {
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            std::array::from_fn(|a| h00 * p0[a] + h10 * m0[a] + h01 * p1[a] + h11 * m1[a])
        };

        for k in 1..(poses.len().saturating_sub(2)) {
            let p_m1 = poses[k - 1].0;
            let p_0 = poses[k].0;
            let p_1 = poses[k + 1].0;
            let p_2 = poses[k + 2].0;
            let v_in: [f64; 3] = std::array::from_fn(|a| (p_0[a] - p_m1[a]) / dt_tick);
            let v_out: [f64; 3] = std::array::from_fn(|a| (p_1[a] - p_0[a]) / dt_tick);
            let kink = ((v_out[0] - v_in[0]).powi(2)
                + (v_out[1] - v_in[1]).powi(2)
                + (v_out[2] - v_in[2]).powi(2))
            .sqrt();
            max_lin_vel_kink = max_lin_vel_kink.max(kink);

            let m0 = hermite_tangent(p_m1, p_0, p_1);
            let m1 = hermite_tangent(p_0, p_1, p_2);
            let mid_lin: [f64; 3] = std::array::from_fn(|a| 0.5 * (p_0[a] + p_1[a]));
            let mid_herm = eval_hermite(p_0, p_1, m0, m1, 0.5);
            let dev_u = ((mid_herm[0] - mid_lin[0]).powi(2)
                + (mid_herm[1] - mid_lin[1]).powi(2)
                + (mid_herm[2] - mid_lin[2]).powi(2))
            .sqrt();
            max_chord_dev_mm = max_chord_dev_mm.max(dev_u * 100.0);

            // Evaluate 200 FPS sub-tick knee angular velocity kink across tick boundary k
            // for any leg planted in both intervals [k-1, k] and [k, k+1]:
            let m_prev0 = if k >= 2 {
                hermite_tangent(poses[k - 2].0, p_m1, p_0)
            } else {
                std::array::from_fn(|a| p_0[a] - p_m1[a])
            };
            let head_rad = (poses[k].1 as f64) * std::f64::consts::TAU / (fx::angle::FULL as f64);
            let (ch, sh) = (head_rad.cos(), head_rad.sin());
            let solve_kn_at = |hull_p: [f64; 3], foot_w: [f64; 3], li: usize| -> f64 {
                let rig = &rigs[li];
                // Hull-local approximation around boundary k (clearance offset matches pos.y = hull.y - clearance)
                let clearance = fx_f64(crate::ride::ride_of(&u_ref.motion.chassis).clearance);
                let base = [hull_p[0], hull_p[1] - clearance, hull_p[2]];
                let d = [foot_w[0] - base[0], foot_w[1] - base[1], foot_w[2] - base[2]];
                let lx = d[0] * ch + d[2] * sh;
                let ly = d[1];
                let lz = -d[0] * sh + d[2] * ch;
                let hip = v3_f64(rig.hip);
                let hd = [lx - hip[0], ly - hip[1], lz - hip[2]];
                let len = (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt();
                let l1 = fx_f64(rig.l1);
                let l2 = fx_f64(rig.l2);
                let dist = len.clamp((l1 - l2).abs().max(0.001), (l1 + l2) * 0.999);
                let cos_ext = ((dist * dist - l1 * l1 - l2 * l2) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
                cos_ext.acos().to_degrees()
            };

            for li in 0..rigs.len() {
                if poses[k - 1].3[li].1 && poses[k].3[li].1 && poses[k + 1].3[li].1 {
                    let fw = poses[k].3[li].0;
                    let p_lin_before = std::array::from_fn(|a| p_m1[a] + 0.9 * (p_0[a] - p_m1[a]));
                    let p_lin_after = std::array::from_fn(|a| p_0[a] + 0.1 * (p_1[a] - p_0[a]));
                    let kn0 = solve_kn_at(p_0, fw, li);
                    let w_lin_in = (kn0 - solve_kn_at(p_lin_before, fw, li)) / dt_sub;
                    let w_lin_out = (solve_kn_at(p_lin_after, fw, li) - kn0) / dt_sub;
                    max_lin_knee_vel_kink_dps =
                        max_lin_knee_vel_kink_dps.max((w_lin_out - w_lin_in).abs());

                    let p_h_before = eval_hermite(p_m1, p_0, m_prev0, m0, 0.9);
                    let p_h_after = eval_hermite(p_0, p_1, m0, m1, 0.1);
                    let w_h_in = (kn0 - solve_kn_at(p_h_before, fw, li)) / dt_sub;
                    let w_h_out = (solve_kn_at(p_h_after, fw, li) - kn0) / dt_sub;
                    max_herm_knee_vel_kink_dps =
                        max_herm_knee_vel_kink_dps.max((w_h_out - w_h_in).abs());
                }
            }
        }
        println!(
            "HERMITE {:<19} | {:<9} | MaxLinHullVelKink={:>6.2} u/s (Hermite=0.00) | MaxMidTickChordErr={:>5.1} mm | Max200FPS_KneeVelKink: Lerp={:>7.1} deg/s vs Hermite={:>6.1} deg/s",
            surface.name(),
            walker_name(kind),
            max_lin_vel_kink,
            max_chord_dev_mm,
            max_lin_knee_vel_kink_dps,
            max_herm_knee_vel_kink_dps
        );
    }

    println!("\n=== ROUND 707 (#106) BASELINE REFERENCE FOR STAGE 2 BEFORE/AFTER COMPARISON ===");
    println!("  707 Stalls (8 runs): Total=12 [Molten/Spider:4, Craters/Spider:2, Craters/Commander:1, ForestHills/Walker04:1, Rocky/Strider:1, Rocky/Walker04:1, Debris/Strider:1, SandDunes/Strider:1]");
    println!("  707 Motor CPU: TerracedHills/Strider P99=17617us (motor=17326us) Max=20922us | ConcreteSteelStairs/Strider P99=10819us (motor=10729us) Max=15997us");
    println!("  707 Pelvis & IK Peaks: max_pelvis_dy=4.764u | max_hull_tilt_step=12.08 deg | Rocky/Walker04 riser_wait_ticks=23 | Strider Kn@90+%=77.36 deg");
}

#[test]
fn trained_ml_outperforms_plain_algorithm_across_12_surfaces() {
    use modding::walking_ml::LocomotionMode;
    use std::sync::Arc;

    let stock = motion::stock_walking_ml();
    let plain_cfg = Arc::new(stock.with_mode(LocomotionMode::Classical));
    let hybrid_cfg = Arc::new(stock.with_mode(LocomotionMode::Hybrid));
    let full_ml_cfg = Arc::new(stock.with_mode(LocomotionMode::Ml));

    let mut plain_runs = Vec::with_capacity(48);
    let mut hybrid_runs = Vec::with_capacity(48);
    let mut full_ml_runs = Vec::with_capacity(48);
    for surface in EngineSurface::STOCK_12 {
        for kind in WALKERS {
            plain_runs.push(run_surface_case_with_ml_override(
                surface,
                kind,
                false,
                Some(plain_cfg.clone()),
            ));
            hybrid_runs.push(run_surface_case_with_ml_override(
                surface,
                kind,
                false,
                Some(hybrid_cfg.clone()),
            ));
            full_ml_runs.push(run_surface_case_with_ml_override(
                surface,
                kind,
                false,
                Some(full_ml_cfg.clone()),
            ));
        }
    }

    for (tag, runs) in [
        ("Classical", &plain_runs),
        ("Hybrid", &hybrid_runs),
        ("Ml", &full_ml_runs),
    ] {
        let reached = runs.iter().filter(|m| m.reached).count();
        let stalls: u32 = runs.iter().map(|m| m.stall_ticks).sum();
        let rej: u32 = runs.iter().map(|m| m.window_rejections).sum();
        let rec: u32 = runs.iter().map(|m| m.recovery_escapes).sum();
        let tilt: f64 = runs.iter().map(|m| m.mean_tilt_deg).sum::<f64>() / (runs.len() as f64);
        println!(
            "MODE {:<10} | Reached {reached}/48 | Stalls {stalls:>3} | WinRej {rej:>4} | RecEsc {rec} | MeanTilt {tilt:.2} deg",
            tag
        );
        assert_eq!(reached, 48, "{tag} mode must reach 48/48 goals across all 12 surfaces");
    }

    let plain_rej: u32 = plain_runs.iter().map(|m| m.window_rejections).sum();
    let hybrid_rej: u32 = hybrid_runs.iter().map(|m| m.window_rejections).sum();
    let hybrid_stalls: u32 = hybrid_runs.iter().map(|m| m.stall_ticks).sum();
    let plain_stalls: u32 = plain_runs.iter().map(|m| m.stall_ticks).sum();
    assert!(
        hybrid_stalls <= plain_stalls && hybrid_rej < plain_rej,
        "Hybrid mode must match/improve stalls ({plain_stalls}->{hybrid_stalls}) and strictly cut window rejections ({plain_rej}->{hybrid_rej})"
    );
}
