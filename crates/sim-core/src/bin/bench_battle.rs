//! Bounded battle load, including real damage, concurrent waves and bookkeeping.
use sim_core::blast::battle::{Order, Phase, Weapon};
use sim_core::blast::BlastRange;
use std::io::Write;
use std::time::Instant;

#[path = "bench_battle/drain.rs"]
mod drain;
#[path = "bench_battle/rubble.rs"]
mod rubble;
#[path = "bench_battle/workers.rs"]
mod workers;

#[derive(Default)]
struct TickProfile {
    tick: u32,
    total_us: u128,
    motion_us: u128,
    route_us: u128,
    traffic_us: u128,
    coarse_only_us: u128,
    routes_ground_us: u128,
    commit_us: u128,
    feet_us: u128,
    contact_us: u128,
    felling_us: u128,
    debris_us: u128,
    battle_ai_us: u128,
    battle_orders_us: u128,
    battle_pose_us: u128,
    battle_los_us: u128,
    battle_laser_us: u128,
    battle_beam_us: u128,
    battle_halo_us: u128,
    rubble_us: u128,
    kinetic_resume_us: u128,
    pending_kinetic: usize,
    heat_flush_us: u128,
    battle_wave_step_us: u128,
    battle_wave_steps: u128,
    battle_capture_us: u128,
    battle_flight_us: u128,
    battle_damage_us: u128,
    flight_us: u128,
    capture_us: u128,
    wave_us: u128,
    unit_fire_us: u128,
    heat_exchange_us: u128,
    accounting_us: u128,
    observed_phases_us: u128,
    collapse_us: u128,
    /// admit, edits, labels, promote, resolve, detach, crumble, plate, rest.
    collapse_parts: [u128; 9],
    battle_frontier_us: u128,
    battle_read_us: u128,
    collapse_work: sim_core::blast::CollapseWork,
    searching: usize,
    moving: usize,
    blocked: usize,
    fragments: usize,
    flying: usize,
    chunks: usize,
    felling: usize,
    felling_work: [u64; 5],
    felling_head_observed_age_ticks: u32,
    collapse_backlog_observed_age_ticks: u32,
    ordinary_room_scans: u64,
    ordinary_room_items: u64,
    /// Live waves after the tick, and waves its ceilings held (ADR-681).
    waves: usize,
    waves_held: usize,
    settled_queries: usize,
    settled_query_words: [usize; 2],
    rubble_print_us: u128,
    rubble_print_work: nav::vehicle::RubblePrintWork,
}

/// Bench-local clocks. No timestamps or queue scans enter the simulation.
#[derive(Default)]
struct QueueAge<T> {
    identity: Option<T>,
    since: u32,
}
impl<T: PartialEq> QueueAge<T> {
    fn observe(&mut self, tick: u32, identity: Option<T>) -> u32 {
        if identity != self.identity {
            self.since = tick;
            self.identity = identity;
        }
        if self.identity.is_some() {
            tick - self.since + 1
        } else {
            0
        }
    }
}

impl TickProfile {
    fn record_phase(&mut self, name: &str, us: u128) {
        // The observer closes consecutive intervals, not nested inclusive scopes.
        self.observed_phases_us += us;
        match name {
            "battle_wave_step" => {
                self.battle_wave_step_us += us;
                self.battle_wave_steps += 1;
            }
            "battle_capture" => self.battle_capture_us += us,
            "battle_flight" => self.battle_flight_us += us,
            "battle_damage" => self.battle_damage_us += us,
            "battle_frontier" => self.battle_frontier_us += us,
            "battle_read" => self.battle_read_us += us,
            "flight" => self.flight_us += us,
            "capture" => self.capture_us += us,
            "wave" | "battle_waves" => self.wave_us += us,
            "unit_fire" => self.unit_fire_us += us,
            "heat_exchange" => self.heat_exchange_us += us,
            "accounting" => self.accounting_us += us,
            "motion" => self.motion_us += us,
            "debris" => self.debris_us += us,
            "battle_ai" => self.battle_ai_us += us,
            "orders_pose" => {
                self.battle_pose_us += us;
                self.battle_orders_us += us;
            }
            "orders_los" => {
                self.battle_los_us += us;
                self.battle_orders_us += us;
            }
            "orders_laser" => {
                self.battle_laser_us += us;
                self.battle_orders_us += us;
            }
            "orders_laser_setup" | "orders_laser_query" | "orders_laser_beam" => {
                self.battle_beam_us += us;
                self.battle_laser_us += us;
                self.battle_orders_us += us;
            }
            "orders_laser_halo" => {
                self.battle_halo_us += us;
                self.battle_laser_us += us;
                self.battle_orders_us += us;
            }
            name if name.starts_with("orders_") || name == "battle_orders" => {
                self.battle_orders_us += us
            }
            "rubble" => self.rubble_us += us,
            "kinetic_resume" => self.kinetic_resume_us += us,
            "heat_flush" => self.heat_flush_us += us,
            name if name == "collapse" || name.starts_with("collapse_") => {
                self.collapse_us += us;
                let part = [
                    "collapse_admit",
                    "collapse_edits",
                    "collapse_labels",
                    "collapse_promote",
                    "collapse_resolve",
                    "collapse_detach",
                    "collapse_crumble",
                    "collapse_plate",
                ]
                .iter()
                .position(|n| *n == name)
                .unwrap_or(8);
                self.collapse_parts[part] += us;
            }
            _ => {}
        }
    }
}

fn scenario_id(name: &str) -> Option<usize> {
    let id = match name {
        "breakthrough" => 0,
        "spider" => 1,
        "pincer" => 2,
        "turrets" => 3,
        "canister" => 4,
        "siege" => 5,
        _ => name.parse().ok()?,
    };
    (id < modding::range_skirmish::STOCK.len()).then_some(id)
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let drain_ticks = args
        .windows(2)
        .find(|w| w[0] == "--drain-ticks")
        .map(|w| w[1].parse::<u32>().expect("drain ticks"));
    let drain_csv = args
        .windows(2)
        .find(|w| w[0] == "--drain-csv")
        .map(|w| w[1].as_str());
    assert!(drain_ticks != Some(0), "drain ticks must be positive");
    assert!(
        drain_csv.is_none() || drain_ticks.is_some(),
        "--drain-csv requires --drain-ticks"
    );
    if let Some(mode) = args.windows(2).find(|w| w[0] == "--collapse-stress") {
        collapse_stress(&mode[1]);
        return;
    }
    println!("rayon_global_workers={}", rayon::current_num_threads());
    let assault = args.iter().any(|a| a == "--assault");
    let siege = args
        .windows(2)
        .find(|w| w[0] == "--siege")
        .map(|w| w[1].as_str());
    let replay = args.iter().any(|a| a == "--replay");
    let playable_world = args.iter().any(|a| a == "--playable-world");
    let world_battle = playable_world || assault || siege.is_some() || args.iter().any(|a| a == "--world");
    let scenario = args
        .windows(2)
        .find(|w| w[0] == "--scenario")
        .map(|w| w[1].as_str());
    assert!(
        !world_battle || scenario.is_none(),
        "--scenario and --world/assault/siege are exclusive"
    );
    let progress = args.iter().any(|a| a == "--progress");
    let trace = args.iter().any(|a| a == "--trace");
    let damage_trace = args.iter().any(|a| a == "--damage-trace");
    let terrain_trace = args.iter().any(|a| a == "--terrain-trace");
    let fire_trace = args.iter().any(|a| a == "--fire-trace");
    let wave_trace = args.iter().any(|a| a == "--wave-trace");
    let profile_workers = args.iter().any(|a| a == "--profile-workers");
    let rubble_profile = args
        .iter()
        .any(|a| a == "--profile-rubble")
        .then(rubble::Profile::default);
    if rubble_profile.is_some() {
        println!("rubble_parent_spans=true diagnostic_only=true inclusive_overlapping=true");
    }
    let tick_csv = args
        .windows(2)
        .find(|w| w[0] == "--tick-csv")
        .map(|w| w[1].as_str());
    let command_csv = args
        .windows(2)
        .find(|w| w[0] == "--command-csv")
        .map(|w| w[1].as_str());
    let command_limit = args
        .windows(2)
        .find(|w| w[0] == "--command-limit")
        .map_or(100_000, |w| {
            w[1].parse::<usize>().expect("command record limit")
        });
    assert!(
        command_csv.is_none()
            || !args
                .iter()
                .any(|a| matches!(a.as_str(), "--group-order-bench" | "--restore-file")),
        "--command-csv requires the ordinary fixed-tick loop"
    );
    let workers = args
        .windows(2)
        .find(|w| w[0] == "--workers")
        .map(|w| w[1].parse::<usize>().expect("workers"));
    let order_trace_tick = args
        .windows(2)
        .find(|w| w[0] == "--order-trace-tick")
        .map(|w| w[1].parse::<usize>().expect("order trace tick"));
    let focus = args
        .windows(2)
        .find(|w| w[0] == "--focus-unit")
        .map(|w| w[1].parse::<usize>().expect("focus unit"));
    let focus_from = args
        .windows(2)
        .find(|w| w[0] == "--focus-from")
        .map_or(0, |w| w[1].parse::<u32>().expect("focus from"));
    let focus_every = args
        .windows(2)
        .find(|w| w[0] == "--focus-every")
        .map_or(30, |w| w[1].parse::<u32>().expect("focus every"));
    assert!(focus_every > 0);
    let expect_phase =
        args.windows(2)
            .find(|w| w[0] == "--expect-phase")
            .map(|w| match w[1].as_str() {
                "victory" => Phase::Victory,
                "defeat" => Phase::Defeat,
                "draw" => Phase::Draw,
                _ => panic!("--expect-phase: victory, defeat or draw"),
            });
    let ai_vs_ai = args.iter().any(|a| a == "--ai-vs-ai");
    let balance = args
        .windows(2)
        .find(|w| w[0] == "--balance")
        .map_or("even", |w| w[1].as_str());
    assert!(!playable_world || (!assault && siege.is_none() && balance == "even"),
        "--playable-world uses the complete stock native battle");
    assert!(
        !ai_vs_ai || world_battle || scenario.is_some(),
        "--ai-vs-ai requires --world, --assault, --siege or --scenario"
    );
    let until_end = assault
        || siege.is_some()
        || expect_phase.is_some()
        || args.iter().any(|a| a == "--until-end");
    assert!(
        !assault || siege.is_none(),
        "--assault and --siege are exclusive"
    );
    let mut layout =
        modding::range::RangeLayout::from_ron(include_str!("../../../../data/range-km.ron"))
            .unwrap();
    if playable_world {
        // read_layout in the native entry point provides the editor's subsoil.
        let editor=modding::range::RangeEditor::from_ron(include_str!(
            "../../../../data/range-editor.ron")).unwrap();
        let level=layout.ground_level.max(sim_core::blast::FLOOR+editor.subsoil_units);
        layout=layout.with_ground_level(level).unwrap();
    }
    let mut mission_deployment = None;
    let t =
        modding::range_battle::Tuning::from_ron(include_str!("../../../../data/range-battle.ron"))
            .unwrap();
    layout.battle = true;
    if let Some(c) = &mut layout.course {
        c.patrols.clear();
    }
    // `--units N`: N/4 groups of the stock four; each pair of groups takes
    // a column, the stock one, one further out and one further in;
    // `--eight` is `--units 8`.
    if world_battle {
        assert!(
            !args.iter().any(|a| a == "--units" || a == "--eight"),
            "--world uses its authored roster"
        );
        let mut preset = modding::range_skirmish::WorldBattle::from_ron(include_str!(
            "../../../../data/battle-world.ron"
        ))
        .unwrap();
        if playable_world {
            // Match Workshop::battle_world, including height, build yard and
            // live economy. The older authored62-unit --world remains available.
            let dy=layout.ground_level-sim_core::blast::FLOOR;
            for u in &mut preset.units {u.at[1]+=dy;}
            for b in &mut preset.blocks {b.min[1]+=dy;b.max[1]+=dy;}
            layout.blocks.retain(|b|!preset.blocks.contains(b));
            layout.idle_enemies=false;
            layout.unit_yaws.clear();
        }
        layout.units = preset.units;
        layout.blocks.extend(preset.blocks);
        if playable_world {
            let yard=modding::range::RangeLayout::from_ron(include_str!(
                "../../../../data/battle-build-yard.ron")).unwrap()
                .with_ground_level(layout.ground_level).unwrap();
            layout.size[1]=layout.size[1].max(yard.size[1]);
            layout.units.extend(yard.units);layout.blocks.extend(yard.blocks);
            let mut economy=modding::range_economy::RangeEconomy::stock();
            if let Some(bank)=&mut economy.bank {
                bank.base_store=bank.base_store.max(yard.ready.as_ref().map_or(0,|r|r.store));
            }
            layout.economy=Some(economy);layout.ready=yard.ready;
            println!("playable_world=true initial_units={} ground_level={} live_economy=true",layout.units.len(),layout.ground_level);
        }
        let omitted: &[usize] = match balance {
            "even" => &[],
            // Keep the full authored battle and remove only a few mobile
            // reinforcements, so balance runs still exercise the large map.
            "blue-light" => &[1, 4, 5, 15, 19, 21],
            "red-light" => &[7, 10, 11, 37, 41, 45],
            "blue-front-light" => &[4, 5, 21],
            "red-front-light" => &[10, 11, 45],
            _ => {
                panic!("--balance: even, blue-light, red-light, blue-front-light, red-front-light")
            }
        };
        if !omitted.is_empty() {
            layout.units = layout
                .units
                .into_iter()
                .enumerate()
                .filter_map(|(id, unit)| (!omitted.contains(&id)).then_some(unit))
                .collect();
        }
        if assault {
            assert_eq!(balance, "even", "--assault uses its fixed roster");
            // Isolate a real cross-map route and base kill from the large
            // firefight. Keep authored positions and the unchanged terrain.
            layout.units = [0, 4, 6].map(|id| layout.units[id].clone()).into();
        } else if let Some(side) = siege {
            assert_eq!(balance, "even", "--siege uses its fixed roster");
            let ids = match side {
                "blue" => [0, 2, 6],
                "red" => [0, 6, 8],
                _ => panic!("--siege: blue or red"),
            };
            layout.units = ids.map(|id| layout.units[id].clone()).into();
        }
    } else if let Some(name) = scenario {
        assert_eq!(balance, "even", "--balance requires --world");
        assert!(
            !args.iter().any(|a| a == "--units" || a == "--eight"),
            "--scenario uses its authored roster"
        );
        let id = scenario_id(name).expect("--scenario: stock encounter ID or legacy name");
        let preset = modding::range_skirmish::stock(id).unwrap();
        if let Some(modding::range_skirmish::MissionStep {
            goal: modding::range_skirmish::MissionGoal::Reach { actors, point, .. },
            ..
        }) = preset.mission.as_ref().and_then(|m| m.steps.first())
        {
            mission_deployment = Some((actors.clone(), *point));
        }
        println!("authored_scenario_id={id} automation=deployment_then_ordinary_battle_not_mission_objectives");
        layout = preset.apply_to(layout).expect("authored scenario layout");
    } else {
        assert_eq!(balance, "even", "--balance requires --world");
        layout.gun = t.zone.spawn;
        layout.target = t.zone.target;
        layout.zones.push(t.zone);
        layout.units = t.units;
        let units = args
            .windows(2)
            .find(|w| w[0] == "--units")
            .map(|w| w[1].parse::<usize>().expect("units"))
            .unwrap_or(if args.iter().any(|a| a == "--eight") {
                8
            } else {
                4
            });
        assert!(
            units % 4 == 0 && (4..=24.min(modding::range::MAX_RANGE_UNITS)).contains(&units),
            "units: 4, 8 .. the layout's limit, at most 24"
        );
        let stock = layout.units.clone();
        layout.units = (0..units / 4)
            .flat_map(|k| {
                let (dx, dz) = ([0, 70, -70][k / 2], 90 * (k as i32 % 2));
                stock.iter().cloned().map(move |mut u| {
                    u.at[0] += if u.allied { -dx } else { dx };
                    u.at[2] += dz;
                    u
                })
            })
            .collect();
    }
    let mut config = modding::explosion::ExplosionConfig::from_ron(include_str!(
        "../../../../data/explosion.ron"
    ))
    .unwrap();
    if playable_world {
        // The native default is scaled_config(false,false,1000).
        config=config.at_power(1000);
        config.gas_pressure_milli=config.gas_pressure_milli.min(10000);
        config.gas_source_radius=config.gas_radius_at_power(1000);
    }
    let mut sim = BlastRange::with_layout(config, layout).unwrap_or_else(|e| panic!("layout: {e}"));
    let verify_frontier = args.iter().any(|a| a == "--verify-collapse-frontier");
    sim.verify_collapse_frontier_reuse(verify_frontier);
    let full_rubble_print = args.iter().any(|a| a == "--full-rubble-print");
    sim.use_full_rubble_print(full_rubble_print);
    println!("full_rubble_print={full_rubble_print} diagnostic_only=true");
    println!("settled_query_layout=xz_zero_word_with_3d_fallback");
    println!("felling_front_layout=relative_inline_8_with_full_pair_overflow");
    println!("settled_membership=vertical_word_iteration");
    println!("rubble_support_storage=reused_empty_buffers");
    println!("rubble_support_membership=rebuilt_source_bitset");
    println!("rubble_column_merge=ordered_parallel_rows");
    if verify_frontier {
        println!("verify_collapse_frontier=true diagnostic_only=true");
    }
    if ai_vs_ai || siege.is_some() {
        assert!(sim.set_ai_vs_ai(true));
    }
    sim.start_battle().unwrap();
    if let Some((actors, point)) = mission_deployment {
        let slots = sim.battle_formation_destinations(&actors, point);
        assert!(
            sim.battle_group_move(&slots, point) > 0,
            "mission deployment rejected"
        );
    }
    sim.battle.trace_fire(fire_trace);
    if fire_trace {
        println!(
            "fire_gate_names={:?}",
            sim_core::blast::battle::FireGate::NAMES
        );
    }
    if let Some(workers) = workers {
        assert!(sim.set_navigation_workers(workers), "workers: 1..=8");
    }
    if let Some(w) = args.windows(2).find(|w| w[0] == "--physics-workers") {
        assert!(
            sim.set_physics_workers(w[1].parse().expect("physics workers")),
            "physics workers: 1..=8"
        );
    }
    // Whole-map search allowance per tick and per search (ADR-680), for
    // calibration runs: `--coarse-work 1048576,262144`.
    if let Some(w) = args.windows(2).find(|w| w[0] == "--coarse-work") {
        let [total, each] = [0, 1].map(|k| {
            w[1].split(',')
                .nth(k)
                .expect("total,each")
                .parse::<u64>()
                .expect("work")
        });
        sim.navigation.global_work_per_tick = total;
        sim.navigation.global_work_per_search = each.min(total);
    }
    println!(
        "coarse_work_per_tick={} coarse_work_per_search={}",
        sim.navigation.global_work_per_tick, sim.navigation.global_work_per_search
    );
    let [physics, navigation] = sim.worker_counts();
    println!("physics_workers={physics} navigation_workers={navigation}");
    if let Some(path) = args
        .windows(2)
        .find(|w| w[0] == "--restore-file")
        .map(|w| &w[1])
    {
        let bytes = std::fs::read(path).expect("read snapshot");
        let restored = restore_snapshot(sim.config, &bytes);
        println!(
            "restored tick={} hash={:016x}",
            restored.tick,
            restored.state_hash()
        );
        return;
    }
    if args.iter().any(|a| a == "--group-order-bench") {
        assert!(world_battle, "--group-order-bench requires --world");
        let ids: Vec<_> = sim
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| sim.allied(*i) && !u.kind.emplacement())
            .map(|(i, _)| i)
            .take(
                args.windows(2)
                    .find(|w| w[0] == "--group-size")
                    .map_or(usize::MAX, |w| w[1].parse().expect("group size")),
            )
            .collect();
        let columns = (1..=ids.len()).find(|n| n * n >= ids.len()).unwrap() as i32;
        let rows = (ids.len() as i32 + columns - 1) / columns;
        let destinations: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(slot, &id)| {
                let (col, row) = (slot as i32 % columns, slot as i32 / columns);
                (
                    id,
                    [
                        5000 + (2 * col - columns + 1) * 45,
                        5000 + (2 * row - rows + 1) * 45,
                    ],
                )
            })
            .collect();
        let no_group = args.iter().any(|a| a == "--no-group");
        let now = Instant::now();
        let accepted = if no_group {
            0
        } else {
            sim.battle_group_move(&destinations, [5000, 5000])
        };
        println!(
            "group_move_us={} mobile={} accepted={accepted}",
            now.elapsed().as_micros(),
            ids.len()
        );
        // Order-to-motion latency (WBPERF-016, analysis 240 B1): the first
        // tick after the order on which each hull's position changed.
        let latency_ticks = args
            .windows(2)
            .find(|w| w[0] == "--latency-ticks")
            .map_or(300, |w| w[1].parse::<u32>().expect("latency ticks"));
        let trace_latency = args.iter().any(|a| a == "--latency-trace");
        let start: Vec<_> = ids.iter().map(|&id| sim.units[id].motion.pos).collect();
        let start_head: Vec<_> = ids
            .iter()
            .map(|&id| sim.units[id].motion.drive.head)
            .collect();
        let mut first_motion: Vec<Option<u32>> = vec![None; ids.len()];
        // First visible reaction: the hull turns or moves.
        let mut first_reaction: Vec<Option<u32>> = vec![None; ids.len()];
        let mut ticks = Vec::with_capacity(ids.len() + 1);
        let mut phases = std::collections::BTreeMap::<&str, Vec<u128>>::new();
        for elapsed in 1..=latency_ticks.max(ids.len() as u32 + 1) {
            if elapsed as usize > ids.len() + 1 {
                sim.step();
            } else {
                let now = Instant::now();
                let mut last = now;
                sim.step_observed(|phase| {
                    let at = Instant::now();
                    phases
                        .entry(phase)
                        .or_default()
                        .push(at.duration_since(last).as_micros());
                    last = at;
                });
                ticks.push(now.elapsed().as_micros());
            }
            if let Some(watch) = args
                .windows(2)
                .find(|w| w[0] == "--latency-watch")
                .map(|w| w[1].parse::<usize>().expect("unit id"))
            {
                if elapsed % 20 == 1 {
                    let m = &sim.units[watch].motion;
                    println!(
                        "watch tick={elapsed} id={watch} started={} searching={} frontier={} path={} cursor={} blocked={} recovering={} vel={:?} head={} dest={:?} last_plan={:?} pos={:?}",
                        m.started_search(), m.searching(), m.frontier_nodes(), m.path.len(), m.cursor, m.blocked, m.recovering(),
                        m.drive.vel, m.drive.head, m.destination, m.last_plan, m.pos
                    );
                }
            }
            if trace_latency {
                let m = &sim.units[ids[0]].motion;
                println!(
                    "latency_trace tick={elapsed} searching={} recovering={} started={} frontier={} head={} vel={:?} yaw={} pos={:?}",
                    m.searching(),
                    m.recovering(),
                    m.started_search(),
                    m.frontier_nodes(),
                    m.drive.head,
                    m.drive.vel,
                    m.drive.yaw_rate,
                    m.pos
                );
            }
            for (k, &id) in ids.iter().enumerate() {
                let m = &sim.units[id].motion;
                if first_reaction[k].is_none()
                    && (m.pos != start[k] || m.drive.head != start_head[k])
                {
                    first_reaction[k] = Some(elapsed);
                }
                if first_motion[k].is_none()
                    && [0, 2]
                        .into_iter()
                        .any(|a| sim.units[id].motion.pos[a] != start[k][a])
                {
                    first_motion[k] = Some(elapsed);
                }
            }
            if elapsed as usize > ids.len() && first_motion.iter().all(Option::is_some) {
                break;
            }
        }
        for (k, &id) in ids.iter().enumerate() {
            if first_motion[k].is_none() {
                let u = &sim.units[id];
                let m = &u.motion;
                println!(
                    "never_moved id={id} kind={:?} alive={} route={} frontier={} searching={} recovering={} recovery={:?} dest={:?} path={} cursor={} blocked={} head={} pos={:?}",
                    u.kind,
                    u.status.alive,
                    m.route.len(),
                    m.frontier_nodes(),
                    m.searching(),
                    m.recovering(),
                    m.recovery_state(),
                    m.destination,
                    m.path.len(),
                    m.cursor,
                    m.blocked,
                    m.drive.head,
                    m.pos
                );
            }
        }
        // Would the whole-map planner route these hulls from where they
        // stand? A refusal sends them to the budgeted fine search.
        for (k, &id) in ids.iter().enumerate() {
            if first_motion[k].is_none() {
                let u = &sim.units[id];
                let m = &u.motion;
                let dest = m.destination.unwrap_or([5000, 5000]);
                for (what, c) in [
                    ("slot", dest),
                    ("stand", [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()]),
                ] {
                    let mut rows = Vec::new();
                    for dz in -6i32..=6 {
                        let row: Vec<String> = (-6i32..=6)
                            .map(|dx| {
                                let t = sim.world.floor_tile(
                                    (c[0] / 8 + dx) as u32,
                                    (c[1] / 8 + dz) as u32,
                                    sim.navigation.fell.materials,
                                );
                                let lo = [(c[0] / 8 + dx) * 8, (c[1] / 8 + dz) * 8];
                                let d = sim.rubble.upper_in(lo, [lo[0] + 7, lo[1] + 7]);
                                t.map_or("--".into(), |[b, t]| format!("{b}-{t}/{d}"))
                            })
                            .collect();
                        rows.push(row.join(" "));
                    }
                    println!(
                        "tiles id={id} {what} at={c:?} step={} half={:?}\n  {}",
                        m.probe_shape(&u.body).step,
                        m.probe_shape(&u.body).half,
                        rows.join("\n  ")
                    );
                }
                let here = [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()];
                for (label, to) in [
                    ("slot", dest),
                    ("near_start", [here[0] + 400, here[1]]),
                    ("near_start_z", [here[0], here[1] + 400]),
                ] {
                    let nodes = 1 << 20;
                    {
                        let plan = nav::vehicle::coarse::plan_explained(
                            &sim.world,
                            &sim.rubble,
                            m.probe_shape(&u.body),
                            [m.pos[0], m.pos[2]],
                            to,
                            nav::vehicle::coarse::Config {
                                cell: sim.navigation.global_cell_units,
                                nodes,
                                yielding: sim.navigation.fell.materials,
                                local_grade: u.kind == modding::range::RangeUnitKind::Spider,
                                restarts: 0,
                            },
                        );
                        println!(
                            "coarse_probe id={id} {label} to={to:?} nodes_cap={nodes} result={:?}",
                            plan.map(|p| p.nodes)
                        );
                    }
                }
            }
        }
        let mut reacted: Vec<u32> = first_reaction.iter().flatten().copied().collect();
        reacted.sort_unstable();
        println!(
            "order_to_reaction_ticks group={} reacted={} p50={:?} max={:?}",
            ids.len(),
            reacted.len(),
            reacted.get(reacted.len() / 2),
            reacted.last()
        );
        let mut moved: Vec<u32> = first_motion.iter().flatten().copied().collect();
        moved.sort_unstable();
        let pick = |q: usize| moved.get((moved.len() * q / 100).min(moved.len().saturating_sub(1)));
        println!(
            "order_to_motion_ticks group={} moved={} never={} p50={:?} p99={:?} max={:?}",
            ids.len(),
            moved.len(),
            ids.len() - moved.len(),
            pick(50),
            pick(99),
            moved.last()
        );
        ticks.sort_unstable();
        println!(
            "group_first_ticks_us_median={} p95={} max={}",
            ticks[ticks.len() / 2],
            ticks[ticks.len() * 95 / 100],
            ticks[ticks.len() - 1]
        );
        let mut phase_p95: Vec<_> = phases
            .into_iter()
            .map(|(name, mut samples)| {
                samples.sort_unstable();
                (name, samples[samples.len() * 95 / 100])
            })
            .collect();
        phase_p95.sort_unstable_by_key(|&(_, us)| std::cmp::Reverse(us));
        println!("group_first_ticks_phase_p95_us={phase_p95:?}");
        return;
    }
    if command_csv.is_some() {
        sim.start_battle_command_capture(command_limit)
            .expect("command capture");
    }
    if assault {
        assert!(sim.set_battle_weapon(1, Some(Weapon::Annihilation)));
        assert!(sim.battle_order(1, Order::Attack(2), None));
    }
    let mut samples = Vec::new();
    let mut tick_profiles = Vec::new();
    let mut peak_rounds = 0;
    let mut fire_counts = vec![[0u32; sim_core::blast::battle::FireGate::COUNT]; sim.units.len()];
    let mut assault_shots = 0;
    let mut assault_weapon = true;
    let mut phases = std::collections::BTreeMap::<&str, Vec<u128>>::new();
    let mut impact_bins = std::collections::BTreeMap::<(u8, i32, i32), u32>::new();
    let ticks = args
        .windows(2)
        .find(|w| w[0] == "--ticks")
        .map_or(900, |w| w[1].parse::<usize>().expect("ticks"));
    assert!(ticks > 0);
    // Publication is measured separately from the physical tick, including
    // repeated no-tick frames. It never becomes authoritative state.
    let read_model_exports = args
        .windows(2)
        .find(|w| w[0] == "--read-model-exports")
        .map_or(0, |w| w[1].parse::<usize>().expect("read model exports"));
    assert!(read_model_exports <= 16);
    let mut read_model =
        (read_model_exports > 0).then(|| sim_core::blast::read_model::View::new(&sim, 1));
    let mut export_ns = Vec::with_capacity(ticks * read_model_exports);
    let inspect = args.iter().any(|a| a == "--read-model-inspection");
    assert!(!inspect || read_model_exports > 0);
    let mut inspection = inspect.then(|| sim_core::blast::read_model::Inspection::new(&sim, 1));
    let mut inspection_ns = Vec::with_capacity(if inspect {
        ticks * read_model_exports
    } else {
        0
    });
    let parameters_enabled = args.iter().any(|a| a == "--read-model-parameters");
    assert!(!parameters_enabled || read_model_exports > 0);
    let mut parameters =
        parameters_enabled.then(|| sim_core::blast::read_model::Parameters::new(&sim, 1, 0..=9));
    let mut parameters_ns = Vec::with_capacity(if parameters_enabled {
        ticks * read_model_exports
    } else {
        0
    });
    let snapshot_tick = args
        .windows(2)
        .find(|w| w[0] == "--snapshot-tick")
        .map_or(300, |w| w[1].parse::<u32>().expect("snapshot tick"));
    assert!(
        !replay || snapshot_tick > 0,
        "snapshot tick must be positive"
    );
    assert!(
        !replay || ticks >= snapshot_tick as usize + 300,
        "replay requires 300 ticks after the snapshot"
    );
    let mut restored = None;
    let mut unit_time_windows = vec![vec![0u128; sim.units.len()]; ticks.div_ceil(300)];
    // Accumulate sub-microsecond stages before converting for presentation.
    // Truncating each unit's contact interval would hide their combined cost.
    let mut unit_phase_windows = vec![vec![[0u128; 6]; sim.units.len()]; ticks.div_ceil(300)];
    let mut terrain_phase_windows = vec![vec![[0u128; 4]; sim.units.len()]; ticks.div_ceil(300)];
    let mut debris_phase_windows = vec![[0u128; 16]; ticks.div_ceil(300)];
    let mut settled_phase_windows = vec![[0u128; 6]; ticks.div_ceil(300)];
    let mut heat_phase_windows = vec![[0u128; 8]; ticks.div_ceil(300)];
    let mut local_hunt_windows = vec![[0usize; 2]; ticks.div_ceil(300)];
    let mut ground_windows = vec![(0u128, [0usize; 2]); ticks.div_ceil(300)];
    let mut unit_start = vec![Instant::now(); sim.units.len()];
    let mut unit_last = unit_start.clone();
    let worker_profile = profile_workers.then(|| workers::Profile::new(sim.units.len()));
    let mut worker_windows: Vec<workers::Window> = if profile_workers {
        (0..ticks.div_ceil(300))
            .map(|_| workers::Window::default())
            .collect()
    } else {
        Vec::new()
    };
    let mut admission_previous = sim.matter.admission;
    let mut wake_previous = sim.matter.debris.wakeups;
    let mut kinetic_previous = sim.kinetic_progress();
    let mut direct_previous = sim.machine_gun_continuation_progress();
    let mut damage_previous = [0u64; 2];
    let mut shots_previous = [0u64; 2];
    let mut impact_window = [0usize; Weapon::COUNT];
    let mut terrain_dug = std::collections::BTreeMap::new();
    let mut terrain_filled = std::collections::BTreeMap::new();
    let mut terrain_soil_holes = std::collections::BTreeSet::new();
    let mut laser_contacts = 0usize;
    // Actual ray contact events, captured before endpoint geometry is edited.
    let mut laser_contact_kinds = [0usize; 4];
    let mut physical_laser_rays = 0usize;
    let mut felling_head_age = QueueAge::default();
    let mut collapse_backlog_age = QueueAge::default();
    let mut felling_previous = sim.matter.admission.felling;
    let mut ordinary_room_previous = [
        sim.matter.admission.ordinary_room_scans,
        sim.matter.admission.ordinary_room_items,
    ];
    let search_probe_tick = args
        .windows(2)
        .find(|w| w[0] == "--search-probe-tick")
        .map(|w| w[1].parse::<usize>().expect("probe tick"));
    // Order to first motion in the running battle (ADR-680): a hull that
    // stands with a new destination waits until its horizontal position
    // changes. Suspension settling is not a response to a movement order.
    // Not part of the tick: observed after it, never fed back.
    let mut order_wait: Vec<Option<u32>> = vec![None; sim.units.len()];
    // Each answered order with its wait, for the latency distribution.
    let order_trace = args.iter().any(|a| a == "--order-latency-trace");
    let motion_trace: Vec<usize> = args
        .windows(2)
        .filter(|w| w[0] == "--motion-trace-unit")
        .map(|w| w[1].parse().expect("motion trace unit"))
        .collect();
    let mut order_prev: Vec<_> = sim
        .units
        .iter()
        .map(|u| (u.motion.pos, u.motion.destination))
        .collect();
    let mut order_latency: Vec<u32> = Vec::new();
    // Whole-map search work per tick and searches in flight (ADR-680).
    let mut coarse_previous = sim.coarse_work;
    let mut coarse_ticks: Vec<(u64, usize, u128)> = Vec::new();
    for tick_index in 0..ticks {
        // Why does each hull that is searching not have a whole-map route?
        // The answer the coarse planner gives from where it stands now.
        if search_probe_tick == Some(tick_index) {
            for (id, u) in sim.units.iter().enumerate() {
                let m = &u.motion;
                if !m.searching() {
                    continue;
                }
                let Some(to) = m.destination else { continue };
                let result = nav::vehicle::coarse::plan_explained(
                    &sim.world,
                    &sim.rubble,
                    m.probe_shape(&u.body),
                    [m.pos[0], m.pos[2]],
                    to,
                    nav::vehicle::coarse::Config {
                        cell: sim.navigation.global_cell_units,
                        nodes: sim.navigation.global_nodes,
                        yielding: sim.navigation.fell.materials,
                        local_grade: u.kind == modding::range::RangeUnitKind::Spider,
                        restarts: 0,
                    },
                );
                let here = [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()];
                let d = (here[0] - to[0]).abs().max((here[1] - to[1]).abs());
                println!(
                    "search_probe tick={tick_index} id={id} kind={:?} dist={d} blocked={} recovering={} frontier={} coarse={:?}",
                    u.kind,
                    m.blocked,
                    m.recovering(),
                    m.frontier_nodes(),
                    result.map(|r| (r.partial, r.path.len()))
                );
            }
        }
        let start = Instant::now();
        let mut last = start;
        let mut detail_last = start;
        let mut motion_detail = [0u128; 4];
        let mut traffic_us = 0u128;
        let mut coarse_only_us = 0u128;
        let mut routes_ground_us = 0u128;
        let mut coarse_us = 0u128;
        let mut ground_us = 0;
        let mut feet_us = 0;
        let mut debris_detail = [0u128; 16];
        let mut settled_detail = [0u128; 6];
        let mut settled_last = None;
        let mut rubble_print_last = None;
        let mut rubble_print_us = 0;
        let mut heat_detail = [0u128; 8];
        let mut profile = TickProfile::default();
        // The playable yard can produce new actors between motion phases.
        let units=sim.units.len();
        unit_start.resize(units,start);unit_last.resize(units,start);
        unit_time_windows[tick_index/300].resize(units,0);
        unit_phase_windows[tick_index/300].resize(units,[0;6]);
        terrain_phase_windows[tick_index/300].resize(units,[0;4]);
        let unit_window = &mut unit_time_windows[tick_index / 300];
        let unit_phases = &mut unit_phase_windows[tick_index / 300];
        let terrain_phases = &mut terrain_phase_windows[tick_index / 300];
        let local_hunts = &mut local_hunt_windows[tick_index / 300];
        let ground_counts = &mut ground_windows[tick_index / 300].1;
        let completed = |phase: &'static str| {
            if damage_trace {
                if phase == "orders_laser_beam" { physical_laser_rays += 1; }
                if let Some(kind) = match phase {
                    "orders_laser_contact_unit" => Some(0),
                    "orders_laser_contact_world" => Some(1),
                    "orders_laser_contact_shield" => Some(2),
                    "orders_laser_contact_miss" => Some(3),
                    _ => None,
                } {
                    laser_contact_kinds[kind] += 1;
                }
            }
            let now = Instant::now();
            let elapsed = now.duration_since(last).as_micros();
            last = now;
            phases.entry(phase).or_default().push(elapsed);
            if order_trace_tick == Some(tick_index + 1) && phase.starts_with("orders_") {
                println!(
                    "order_trace tick={} phase={phase} us={elapsed}",
                    tick_index + 1
                );
            }
            if tick_csv.is_some() {
                profile.record_phase(phase, elapsed);
            }
        };
        let detail = |name: &'static str| {
            // These nested admission boundaries belong to the native trigger
            // trace. Do not disturb the existing motion/debris detail clock.
            if name.starts_with("collapse_admit_") {
                return;
            }
            if tick_csv.is_some() {
                let now = Instant::now();
                if name == "rubble_print_begin" {
                    rubble_print_last = Some(now);
                    return;
                }
                if name == "rubble_print_end" {
                    rubble_print_us = now
                        .duration_since(rubble_print_last.expect("publication begin"))
                        .as_micros();
                    return;
                }
                let settled_phase = match name {
                    "settled_clear" => Some(0),
                    "settled_boxes" => Some(1),
                    "settled_ranges" => Some(2),
                    "settled_queries" => Some(3),
                    "settled_candidates" => Some(4),
                    "settled_cells" => Some(5),
                    _ => None,
                };
                if let Some(phase) = settled_phase {
                    settled_detail[phase] = now
                        .duration_since(settled_last.unwrap_or(detail_last))
                        .as_micros();
                    settled_last = Some(now);
                    return;
                }
                let elapsed = now.duration_since(detail_last).as_micros();
                detail_last = now;
                match name {
                    "motion_begin" => {}
                    "motion_traffic" => {
                        motion_detail[0] = elapsed;
                        traffic_us = elapsed;
                    }
                    // The coarse continuation (ADR-680) counts as route work.
                    "motion_coarse" => {
                        motion_detail[0] += elapsed;
                        coarse_only_us = elapsed;
                        coarse_us = motion_detail[0];
                    }
                    "motion_routes" => {
                        motion_detail[0] += elapsed;
                        routes_ground_us += elapsed;
                    }
                    "motion_routes_ground" => {
                        motion_detail[0] += elapsed;
                        routes_ground_us += elapsed;
                        ground_us = elapsed;
                    }
                    "motion_ground" => ground_us = elapsed,
                    "motion_commit" => motion_detail[1] = elapsed,
                    "motion_feet" => feet_us = elapsed,
                    "motion_contacts" => motion_detail[2] = elapsed,
                    "motion_felling" => motion_detail[3] = elapsed,
                    "debris_begin" => {}
                    "debris_body_motion" | "debris_body_transfers" | "debris_bodies" => {
                        debris_detail[0] += elapsed
                    }
                    "debris_sections" => debris_detail[1] = elapsed,
                    "debris_hulls" => debris_detail[2] = elapsed,
                    "debris_confirm" => debris_detail[3] = elapsed,
                    "debris_settled" => debris_detail[4] = elapsed,
                    "debris_wake" => debris_detail[5] = elapsed,
                    "debris_translate" => debris_detail[6] = elapsed,
                    "debris_merge_keys" => debris_detail[7] = elapsed,
                    "debris_merge_groups" => debris_detail[8] = elapsed,
                    "debris_advance" => debris_detail[9] = elapsed,
                    "debris_compact" => debris_detail[10] = elapsed,
                    "debris_wreck_prune" => debris_detail[11] = elapsed,
                    "debris_wreck_append" => debris_detail[12] = elapsed,
                    "debris_retire" => debris_detail[13] = elapsed,
                    "debris_corpses" => debris_detail[14] = elapsed,
                    "debris_finish" => debris_detail[15] = elapsed,
                    "heat_begin" => {}
                    "heat_world" => heat_detail[0] = elapsed,
                    "heat_melt" => heat_detail[1] = elapsed,
                    "heat_units" => {
                        heat_detail[2] = elapsed + heat_detail[4..].iter().sum::<u128>()
                    }
                    "heat_edits" => heat_detail[3] = elapsed,
                    "unit_heat_conduction" => heat_detail[4] = elapsed,
                    "unit_heat_commit" => heat_detail[5] = elapsed,
                    "unit_heat_melt" => heat_detail[6] = elapsed,
                    "unit_heat_damage" => heat_detail[7] = elapsed,
                    _ => unreachable!(),
                }
            }
        };
        let unit_detail = |id: usize, stage: &'static str| {
            if tick_csv.is_some() {
                if stage == "ground_accepted" || stage == "ground_rejected" {
                    ground_counts[usize::from(stage == "ground_rejected")] += 1;
                    return;
                }
                if stage == "local_hunt_accepted" || stage == "local_hunt_rejected" {
                    local_hunts[usize::from(stage == "local_hunt_rejected")] += 1;
                    return;
                }
                let now = Instant::now();
                if stage == "begin" {
                    unit_start[id] = now;
                    unit_last[id] = now;
                } else {
                    let elapsed = now.duration_since(unit_last[id]).as_nanos();
                    unit_last[id] = now;
                    let phase = match stage {
                        "hunt" => 0,
                        "plan" | "plan_coarse" | "plan_fine" | "plan_target" | "plan_prepare"
                        | "plan_reverse" | "plan_hull_detour"
                        | "plan_direct" => 1,
                        "terrain_pose" | "terrain_collision" | "terrain_crush" | "terrain" => 2,
                        "ride" => 3,
                        "feet" => 4,
                        "unit_done" => 5,
                        // Observer labels are extensible. An unknown interval
                        // remains measured as other instead of crashing a run.
                        _ => 5,
                    };
                    unit_phases[id][phase] += elapsed;
                    let terrain = match stage {
                        "terrain_pose" => Some(0),
                        "terrain_collision" => Some(1),
                        "terrain_crush" => Some(2),
                        "terrain" => Some(3),
                        _ => None,
                    };
                    if let Some(part) = terrain {
                        terrain_phases[id][part] += elapsed;
                    }
                    if stage == "unit_done" {
                        unit_window[id] += now.duration_since(unit_start[id]).as_micros();
                    }
                }
            }
        };
        let navigation_detail = |id: usize, event: &'static str| {
            if let Some(profile) = &worker_profile {
                profile.observe(id, event);
            }
        };
        if let Some(profile) = &rubble_profile {
            sim.step_observed_all_tasks(
                completed,
                detail,
                unit_detail,
                navigation_detail,
                |stage, event| profile.observe(stage, event),
            );
        } else {
            // Preserve the original no-op physics observer in ordinary
            // timings: no Option test or clock at every physics task event.
            sim.step_observed_tasks(completed, detail, unit_detail, navigation_detail);
        }
        // Measure the authoritative tick, excluding optional replay and log I/O.
        let elapsed = start.elapsed().as_micros();
        if let Some(profile) = &rubble_profile {
            let end = tick_index + 1;
            if end.is_multiple_of(300) || end == ticks {
                profile.finish_window(end, (end - 1) % 300 + 1);
            }
        }
        if terrain_trace {
            for &(edit, before) in sim.world.completed() {
                if edit.mat == 0 && before != 0 {
                    *terrain_dug.entry(before).or_insert(0usize) += 1;
                    if matches!(before, 1 | 7 | 8) {
                        terrain_soil_holes.insert([edit.x, edit.y, edit.z]);
                    }
                } else if edit.mat != 0 && before != edit.mat {
                    *terrain_filled.entry(edit.mat).or_insert(0usize) += 1;
                }
            }
            if sim.tick.is_multiple_of(150) {
                let remaining = terrain_soil_holes
                    .iter()
                    .filter(|p| sim.world.material(p[0], p[1], p[2]) == 0)
                    .count();
                println!("terrain_window tick={} dug={:?} filled={:?} unique_soil_dug={} soil_air={} ground_admission={:?} claims={} reserved={} dusted={}",
                    sim.tick, terrain_dug, terrain_filled, terrain_soil_holes.len(), remaining,
                    sim.matter.admission.ground, sim.matter.debris.claims(),
                    sim.matter.debris.reserved(), sim.matter.debris.dusted);
                terrain_dug.clear();
                terrain_filled.clear();
            }
        }
        if let Some(view) = &mut read_model {
            for _ in 0..read_model_exports {
                let began = Instant::now();
                view.update(&sim, 1);
                std::hint::black_box(&view);
                export_ns.push(began.elapsed().as_nanos());
                if let Some(parameters) = &mut parameters {
                    let began = Instant::now();
                    parameters.update(&sim, 1, 0..=9);
                    std::hint::black_box(&parameters);
                    parameters_ns.push(began.elapsed().as_nanos());
                }
                if let Some(details) = &mut inspection {
                    let began = Instant::now();
                    details.update(&sim, 1);
                    std::hint::black_box(&details);
                    inspection_ns.push(began.elapsed().as_nanos());
                }
            }
        }
        if let Some(profile) = &worker_profile {
            profile.collect(&mut worker_windows[tick_index / 300]);
        }
        samples.push(elapsed);
        coarse_ticks.push((
            sim.coarse_work - coarse_previous,
            sim.units
                .iter()
                .filter(|u| u.motion.coarse_waited().is_some())
                .count(),
            coarse_us,
        ));
        coarse_previous = sim.coarse_work;
        for (id, u) in sim.units.iter().enumerate() {
            if motion_trace.contains(&id) {
                let m = &u.motion;
                println!("motion_trace tick={} id={id} kind={:?} coarse={:?} work={:?} frontier={} searching={} blocked={} recovering={} head={} vel={:?} path={} cursor={} partial={} destination={:?} pos={:?}",
                    sim.tick, u.kind, m.coarse_waited(), m.coarse_work(), m.frontier_nodes(),
                    m.searching(), m.blocked, m.recovering(), m.drive.head, m.drive.vel,
                    m.path.len(), m.cursor, m.partial_path, m.destination, m.pos);
            }
            let (pos, dest) = (u.motion.pos, u.motion.destination);
            let (old_pos, old_dest) = order_prev[id];
            let moved = [0, 2].into_iter().any(|a| pos[a] != old_pos[a]);
            if let Some(t0) = order_wait[id] {
                if moved {
                    order_latency.push(sim.tick - t0);
                    if order_trace {
                        println!(
                            "order_motion id={id} kind={:?} since={t0} ticks={}",
                            u.kind,
                            sim.tick - t0
                        );
                    }
                    order_wait[id] = None;
                } else if dest.is_none() || !u.status.alive {
                    order_wait[id] = None;
                }
            } else if !moved && dest.is_some() && dest != old_dest && u.status.alive {
                order_wait[id] = Some(sim.tick);
            }
            order_prev[id] = (pos, dest);
        }
        if tick_csv.is_some() {
            ground_windows[tick_index / 300].0 += ground_us;
            for (sum, value) in settled_phase_windows[tick_index / 300]
                .iter_mut()
                .zip(settled_detail)
            {
                *sum += value;
            }
            for (sum, value) in heat_phase_windows[tick_index / 300]
                .iter_mut()
                .zip(heat_detail)
            {
                *sum += value;
            }
            for (sum, value) in debris_phase_windows[tick_index / 300]
                .iter_mut()
                .zip(debris_detail)
            {
                *sum += value;
            }
            profile.tick = sim.tick;
            profile.settled_queries = sim.matter.debris.settled_queries;
            profile.settled_query_words = sim.matter.debris.settled_query_words;
            profile.rubble_print_us = rubble_print_us;
            profile.rubble_print_work = sim.rubble_print_work;
            profile.collapse_work = sim.collapse_work;
            profile.total_us = elapsed;
            profile.feet_us = feet_us;
            profile.traffic_us = traffic_us;
            profile.coarse_only_us = coarse_only_us;
            profile.routes_ground_us = routes_ground_us;
            [
                profile.route_us,
                profile.commit_us,
                profile.contact_us,
                profile.felling_us,
            ] = motion_detail;
            for unit in std::iter::once(&sim.gun).chain(sim.units.iter()) {
                profile.searching += usize::from(unit.motion.searching());
                profile.moving += usize::from(unit.motion.destination.is_some());
                profile.blocked += usize::from(unit.motion.blocked);
            }
            profile.pending_kinetic = sim.pending_kinetic_impacts();
            profile.fragments = sim.matter.debris.fragments.len();
            profile.felling = sim.matter.felling_pending();
            let felling_work = sim.matter.admission.felling;
            profile.felling_work = std::array::from_fn(|i| felling_work[i] - felling_previous[i]);
            felling_previous = felling_work;
            let ordinary_room = [
                sim.matter.admission.ordinary_room_scans,
                sim.matter.admission.ordinary_room_items,
            ];
            profile.ordinary_room_scans = ordinary_room[0] - ordinary_room_previous[0];
            profile.ordinary_room_items = ordinary_room[1] - ordinary_room_previous[1];
            ordinary_room_previous = ordinary_room;
            profile.waves = sim.battle.wave_counts().iter().sum();
            profile.waves_held = sim.battle.wave_held.iter().sum();
            profile.felling_head_observed_age_ticks =
                felling_head_age.observe(sim.tick, sim.matter.felling_head());
            profile.collapse_backlog_observed_age_ticks = collapse_backlog_age
                .observe(sim.tick, (sim.collapse_work.queued != 0).then_some(()));
            if sim.collapse_work.submitted != 0 {
                collapse_backlog_age.observe(sim.tick, None);
            }
            for fragment in &sim.matter.debris.fragments {
                profile.flying += usize::from(!fragment.resting);
                profile.chunks += usize::from(fragment.chunk.is_some());
            }
            tick_profiles.push(profile);
        }
        if replay && sim.tick == snapshot_tick {
            let bytes = sim.snapshot();
            println!(
                "snapshot tick={} bytes={} layout_bytes={}",
                sim.tick,
                bytes.len(),
                sim.layout.as_ref().unwrap().to_ron().unwrap().len()
            );
            if let Some(path) = args
                .windows(2)
                .find(|w| w[0] == "--snapshot-out")
                .map(|w| &w[1])
            {
                std::fs::write(path, &bytes).expect("write replay snapshot");
                println!("snapshot_file={path}");
            }
            let replica = restore_snapshot(sim.config, &bytes);
            assert_eq!(sim.state_hash(), replica.state_hash());
            restored = Some(replica);
        } else if let Some(replica) = &mut restored {
            if sim.tick <= snapshot_tick + 300 {
                replica.step();
                if sim.tick == snapshot_tick + 300 {
                    assert_eq!(sim.state_hash(), replica.state_hash(), "replay final tick");
                    if world_battle && !assault {
                        assert_eq!(
                            [sim.units[0].at[0], sim.units[0].at[2]],
                            [1530, 630],
                            "allied command base was pushed off its foundation"
                        );
                    }
                    println!("replay tick={} hash={:016x}", sim.tick, sim.state_hash());
                }
            }
        }
        peak_rounds = peak_rounds.max(sim.battle.rounds.len());
        if wave_trace && sim.tick.is_multiple_of(150) {
            for (slot, progress) in sim.battle.wave_progress().enumerate() {
                println!(
                    "wave_progress tick={} slot={} {:?}",
                    sim.tick, slot, progress
                );
            }
        }
        if fire_trace {
            for (id, counts) in fire_counts.iter_mut().enumerate() {
                if let Some(gate) = sim.battle.fire_gate(id) {
                    counts[gate as usize] += 1;
                }
            }
            if sim.tick.is_multiple_of(150) {
                for (id, counts) in fire_counts.iter_mut().enumerate() {
                    if sim.units[id].kind.canister() {
                        println!(
                            "fire_window tick={} unit={} gates={:?}",
                            sim.tick, id, counts
                        );
                    }
                    counts.fill(0);
                }
            }
        }
        if trace {
            for impact in &sim.battle.impacts {
                *impact_bins
                    .entry((impact.weapon as u8, impact.at[0] / 200, impact.at[2] / 200))
                    .or_default() += 1;
            }
        }
        if assault {
            let fired = sim.battle.actors[1].fired;
            if fired != assault_shots
                || !sim.battle.impacts.is_empty()
                || (assault_weapon && !sim.units[1].status.weapon)
            {
                println!(
                    "assault tick={} tank={:?} target={:?} fired={} impacts={:?} weapon={} damage={} base={:?}",
                    sim.tick,
                    sim.units[1].at,
                    sim.battle.actors[1].target,
                    fired,
                    sim.battle.impacts.iter().map(|i| i.at).collect::<Vec<_>>(),
                    sim.units[1].status.weapon,
                    sim.units[1].revision,
                    sim.battle_base_integrity()
                );
            }
            assault_shots = fired;
            assault_weapon = sim.units[1].status.weapon;
        }
        if world_battle && (progress || assault) && sim.tick.is_multiple_of(3000) {
            println!(
                "progress tick={} phase={:?} alive={:?} bases={:?}",
                sim.tick,
                sim.battle.phase,
                sim.battle_counts(),
                sim.battle_base_integrity()
            );
        }
        if damage_trace {
            for impact in &sim.battle.impacts {
                impact_window[impact.weapon as usize] += 1;
            }
            laser_contacts += sim.battle.lasers.iter().filter(|trace| trace.hit).count();
            if sim.tick.is_multiple_of(150) {
                let mut damage = [0u64; 2];
                let mut shots = [0u64; 2];
                let mut armed = [0usize; 2];
                for (id, u) in sim.units.iter().enumerate() {
                    let side = usize::from(!sim.allied(id));
                    damage[side] += u.revision;
                    shots[side] += u64::from(sim.battle.actors[id].fired);
                    armed[side] += usize::from(u.status.alive && u.status.weapon);
                }
                println!("damage_window tick={} phase={:?} revisions_delta={:?} fired_delta={:?} impact_weapons={:?} laser_contacts={laser_contacts} alive={:?} armed={armed:?} waves={:?} fragments={} chunks={} flying={} claims={} fragment_room={}",
                    sim.tick, sim.battle.phase,
                    [0, 1].map(|side| damage[side] - damage_previous[side]),
                    [0, 1].map(|side| shots[side] - shots_previous[side]),
                    impact_window, sim.battle_counts(), sim.battle.wave_counts(),
                    sim.matter.debris.fragments.len(),
                    sim.matter.debris.fragments.iter().filter(|f| f.chunk.is_some()).count(),
                    sim.matter.debris.fragments.iter().filter(|f| !f.resting).count(),
                    sim.matter.debris.claims(),
                    sim.matter.debris.fragment_room(&sim.matter.tuning));
                // Authored30Hz samples are all simulated; the20Hz renderer
                // retains only the final trace per siege emitter/tick.
                // Validate one terminal classification per physical ray,
                // rather than equating it with coalesced presentation traces.
                assert_eq!(laser_contact_kinds.iter().sum::<usize>(), physical_laser_rays,
                    "physical laser rays must each have one contact/miss classification");
                assert!(laser_contacts <= laser_contact_kinds[..3].iter().sum::<usize>(),
                    "a visible siege contact has no physical ray");
                println!(
                    "damage_laser tick={} physical_rays={} visible_siege_contacts={} unit_world_shield_miss={:?}",
                    sim.tick, physical_laser_rays, laser_contacts, laser_contact_kinds
                );
                physical_laser_rays = 0;
                laser_contact_kinds.fill(0);
                println!(
                    "damage_unit_heat tick={} hot={} melted={} rejected_heat={}",
                    sim.tick,
                    sim.thermals.hot(),
                    sim.thermals.melted,
                    sim.thermals.rejected_heat
                );
                let molten: Vec<_> = sim.matter.debris.fragments.iter()
                    .filter(|f| sim.matter.debris.molten_heat(f.id).is_some()).collect();
                println!("damage_liquid tick={} drops={} held={} mass_g={} vapor_sink={}", sim.tick,
                    molten.len(), molten.iter().map(|f| sim.matter.economy.ledger.held(f.held)).sum::<u64>(),
                    molten.iter().map(|f| f.mass_g).sum::<u64>(),
                    sim.matter.economy.ledger.sunk(sim_core::matter::Sink::Pulverised));
                let admission = sim.matter.admission;
                let pool = sim.matter.debris.fragment_pools(&sim.matter.tuning);
                println!("damage_storage tick={} working={} parked={} flying={} working_cap={} parked_cap={} record_bytes={} section_bytes={}",
                    sim.tick, pool.working, pool.parked, pool.flying,
                    sim.matter.tuning.max_fragments, sim.matter.tuning.max_resting_fragments,
                    std::mem::size_of::<sim_core::burst::Fragment>(),
                    std::mem::size_of::<sim_core::burst::chunk::Chunk>());
                println!("damage_admission tick={} body_applied_unaffordable_deferred={:?} melt_applied_deferred={:?} room_scans={} room_items={}",
                    sim.tick,
                    [0, 1, 2].map(|i| admission.body[i] - admission_previous.body[i]),
                    [0, 1].map(|i| admission.melt[i] - admission_previous.melt[i]),
                    admission.room_scans - admission_previous.room_scans,
                    admission.room_items - admission_previous.room_items);
                println!(
                    "damage_ground tick={} applied_unaffordable_room_claimcap_duplicate_frame={:?}",
                    sim.tick,
                    [0, 1, 2, 3, 4, 5].map(|i| admission.ground[i] - admission_previous.ground[i])
                );
                println!(
                    "damage_wave_geometry tick={} builds_units_world_resumes_avoided={:?}",
                    sim.tick,
                    [0, 1, 2, 3]
                        .map(|i| admission.wave_geometry[i] - admission_previous.wave_geometry[i])
                );
                println!(
                    "damage_wave_ground_only tick={} calls_visits={:?}",
                    sim.tick,
                    [0, 1]
                        .map(|i| admission.wave_ground_only[i]
                            - admission_previous.wave_ground_only[i])
                );
                println!(
                    "damage_terrain_melt tick={} attempts_applied_scans_items={:?}",
                    sim.tick,
                    [0, 1, 2, 3]
                        .map(|i| admission.terrain_melt[i] - admission_previous.terrain_melt[i])
                );
                admission_previous = admission;
                println!(
                    "damage_wake tick={} resumed={}",
                    sim.tick,
                    sim.matter.debris.wakeups - wake_previous
                );
                wake_previous = sim.matter.debris.wakeups;
                let kinetic = sim.kinetic_progress();
                println!(
                    "damage_kinetic tick={} pending={} completed_resumed_blocked={:?}",
                    sim.tick,
                    sim.pending_kinetic_impacts(),
                    [0, 1, 2].map(|i| kinetic[i] - kinetic_previous[i])
                );
                kinetic_previous = kinetic;
                let direct = sim.machine_gun_continuation_progress();
                println!(
                    "damage_machine_gun tick={} pending={} completed_retries_blocked={:?}",
                    sim.tick,
                    sim.pending_machine_gun_contacts(),
                    [0, 1, 2].map(|i| direct[i] - direct_previous[i])
                );
                direct_previous = direct;
                damage_previous = damage;
                shots_previous = shots;
                impact_window.fill(0);
                laser_contacts = 0;
            }
        }
        if trace && sim.tick.is_multiple_of(600) {
            println!(
                "trace tick={} phase={:?} bases={:?}",
                sim.tick,
                sim.battle.phase,
                sim.battle_base_integrity()
            );
            let mut hotspots: Vec<_> = std::mem::take(&mut impact_bins).into_iter().collect();
            hotspots.sort_by_key(|&(key, count)| (std::cmp::Reverse(count), key));
            println!(
                "  impact_hotspots={:?}",
                hotspots.into_iter().take(5).collect::<Vec<_>>()
            );
            for (id, u) in sim.units.iter().enumerate() {
                if u.kind.emplacement() || !u.status.alive {
                    continue;
                }
                let a = &sim.battle.actors[id];
                println!("  side={} unit={id} at=({}, {}) order={:?} target={:?} dest={:?} vel={} path={}/{} searching={} blocked={} recovery={:?} motor={} traction={} fired={} damage={}",
                    if sim.allied(id) { "blue" } else { "red" }, u.at[0], u.at[2], a.order, a.target,
                    u.motion.destination, u.motion.drive.vel.to_int_trunc(), u.motion.cursor,
                    u.motion.path.len(), u.motion.searching(), u.motion.blocked, u.motion.recovery_state(),
                    u.mobility.engine.to_f64_lossy(), u.mobility.traction.to_f64_lossy(), a.fired, u.revision);
            }
        }
        if let Some(id) = focus.filter(|&id| id < sim.units.len()) {
            if sim.tick >= focus_from && sim.tick.is_multiple_of(focus_every) {
                let u = &sim.units[id];
                let a = &sim.battle.actors[id];
                println!("focus tick={} unit={} at={:?} alive={} weapon_ok={} order={:?} target={:?} ammo={:?} range={:?} fired={} damage={} motor={} traction={} dest={:?} path={}/{} searching={} blocked={} recovery={:?} frontier={} coarse={:?} last_plan={:?}",
                    sim.tick, id, u.at, u.status.alive, u.status.weapon, a.order, a.target,
                    sim.battle_weapon(id), sim.battle_attack_range(id), a.fired,
                    u.revision, u.mobility.engine.to_f64_lossy(), u.mobility.traction.to_f64_lossy(),
                    u.motion.destination, u.motion.cursor, u.motion.path.len(), u.motion.searching(),
                    u.motion.blocked, u.motion.recovery_state(), u.motion.frontier_nodes(),
                    u.motion.coarse_waited(), u.motion.last_plan);
                if fire_trace {
                    println!(
                        "fire_focus tick={} unit={} gate={:?}",
                        sim.tick,
                        id,
                        sim.battle.fire_gate(id)
                    );
                }
            }
        }
        if until_end && sim.battle.phase != sim_core::blast::battle::Phase::Fighting {
            break;
        }
    }
    if !assault && siege.is_none() {
        for side in [true, false] {
            assert!(
                sim.battle
                    .actors
                    .iter()
                    .enumerate()
                    .any(|(id, actor)| sim.allied(id) == side && actor.fired > 0),
                "a side never fired"
            );
            assert!(
                sim.units
                    .iter()
                    .enumerate()
                    .any(|(id, unit)| sim.allied(id) == side && unit.revision > 0),
                "a side never took spatial damage"
            );
        }
    }
    if let Some(side) = siege {
        let (expected, attacker, target) = if side == "blue" {
            (Phase::Victory, 1, 2)
        } else {
            (Phase::Defeat, 2, 0)
        };
        assert_eq!(sim.battle.phase, expected, "{side} siege did not finish");
        assert!(sim.battle.actors[attacker].fired > 0, "siege never fired");
        assert!(!sim.units[target].status.alive, "target base survived");
    }
    if let Some(expected) = expect_phase {
        assert_eq!(
            sim.battle.phase, expected,
            "battle did not reach expected phase"
        );
    }
    assert!(sim.matter.economy.ledger.balanced());
    if let Some(view) = &read_model {
        assert_eq!(view.tick, sim.tick);
        assert_eq!(view.counts, sim.battle_counts());
        assert_eq!(view.base_integrity, sim.battle_base_integrity());
        for (window, samples) in export_ns.chunks(600 * read_model_exports).enumerate() {
            let mut sorted = samples.to_vec();
            sorted.sort_unstable();
            println!("read_model window={} exports={} mean_ns={} p99_ns={} max_ns={} payload_bytes={} retained_roster_bytes={}",
                window, samples.len(), samples.iter().sum::<u128>() / samples.len() as u128,
                sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)], sorted.last().unwrap(),
                view.payload_bytes(), view.units.capacity() * std::mem::size_of::<sim_core::blast::read_model::Unit>());
        }
    }
    if let Some(view) = &parameters {
        assert_eq!(view.tick, sim.tick);
        for (window, samples) in parameters_ns.chunks(600 * read_model_exports).enumerate() {
            let mut sorted = samples.to_vec();
            sorted.sort_unstable();
            println!("read_model_parameters window={} exports={} mean_ns={} p99_ns={} max_ns={} payload_bytes={} retained_material_bytes={}",
                window, samples.len(), samples.iter().sum::<u128>() / samples.len() as u128,
                sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)], sorted.last().unwrap(),
                view.payload_bytes(), view.materials.capacity() * std::mem::size_of::<modding::MatDef>());
        }
    }
    if let Some(view) = &inspection {
        assert_eq!(view.fragments, sim.matter.debris.fragments.len());
        assert_eq!(
            view.resting_fragments,
            sim.matter
                .debris
                .fragments
                .iter()
                .filter(|f| f.resting)
                .count()
        );
        assert_eq!(view.bodies, sim.bodies.list.len());
        for (window, samples) in inspection_ns.chunks(600 * read_model_exports).enumerate() {
            let mut sorted = samples.to_vec();
            sorted.sort_unstable();
            println!("read_model_inspection window={} exports={} mean_ns={} p99_ns={} max_ns={} payload_bytes={}",
                window, samples.len(), samples.iter().sum::<u128>() / samples.len() as u128,
                sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)], sorted.last().unwrap(), view.payload_bytes());
        }
    }
    // ADR-681 explicitly sinks ground when it does not wait for piece room.
    // Ledger balance remains mandatory above; the legacy zero-sink contract
    // belongs to the mode that retains ground for fragments.
    let annihilated = sim
        .matter
        .economy
        .sunk(sim_core::matter::Sink::Annihilation);
    println!(
        "ground_waits_for_pool={} annihilation_qty={annihilated}",
        sim.battle.tuning.ground_waits_for_pool
    );
    if !world_battle && sim.battle.tuning.ground_waits_for_pool {
        assert_eq!(annihilated, 0);
    }
    if let Some(path) = command_csv {
        let trace = sim
            .finish_battle_command_capture()
            .expect("active command capture");
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).expect("command CSV"));
        writeln!(
            out,
            "requested_tick,assigned_tick,phase,producer,sequence,command,outcome"
        )
        .unwrap();
        for record in &trace.records {
            writeln!(
                out,
                "{},{},{:?},{:?},{},\"{:?}\",{:?}",
                record.requested_tick,
                record.assigned_tick,
                record.phase,
                record.producer,
                record.sequence,
                record.command,
                record.outcome
            )
            .unwrap();
        }
        out.flush().unwrap();
        println!(
            "command_capture start_tick={} end_tick={} records={} omitted={} complete={}",
            trace.start_tick,
            trace.end_tick,
            trace.records.len(),
            trace.omitted,
            trace.complete()
        );
    }
    println!(
        "coarse_work total={} max_tick={} ticks_with_work={} max_in_flight={} ticks_in_flight={} pass_us_total={} pass_us_max={}",
        sim.coarse_work,
        coarse_ticks.iter().map(|c| c.0).max().unwrap_or(0),
        coarse_ticks.iter().filter(|c| c.0 > 0).count(),
        coarse_ticks.iter().map(|c| c.1).max().unwrap_or(0),
        coarse_ticks.iter().filter(|c| c.1 > 0).count(),
        coarse_ticks.iter().map(|c| c.2).sum::<u128>(),
        coarse_ticks.iter().map(|c| c.2).max().unwrap_or(0)
    );
    {
        order_latency.sort_unstable();
        let pick = |q: usize| {
            order_latency
                .get((order_latency.len() * q / 100).min(order_latency.len().saturating_sub(1)))
                .copied()
        };
        let waiting: Vec<u32> = order_wait
            .iter()
            .flatten()
            .map(|t0| sim.tick - t0)
            .collect();
        for (id, t0) in order_wait.iter().enumerate() {
            let Some(t0) = t0 else { continue };
            let u = &sim.units[id];
            let m = &u.motion;
            println!(
                "order_waiting id={id} kind={:?} since={t0} searching={} coarse_waited={:?} coarse_work={:?} frontier={} path={} cursor={} blocked={} recovering={} dest={:?} pos={:?}",
                u.kind, m.searching(), m.coarse_waited(), m.coarse_work(), m.frontier_nodes(), m.path.len(), m.cursor, m.blocked, m.recovering(), m.destination,
                [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()]
            );
        }
        println!(
            "battle_order_to_motion_ticks events={} p50={:?} p95={:?} max={:?} mean_milli={} still_waiting={} oldest_wait={:?}",
            order_latency.len(),
            pick(50),
            pick(95),
            order_latency.last(),
            order_latency.iter().map(|&t| u64::from(t)).sum::<u64>() * 1000
                / (order_latency.len().max(1) as u64),
            waiting.len(),
            waiting.iter().max()
        );
    }
    if let Some(path) = tick_csv {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).expect("tick CSV path"));
        writeln!(out, "tick,total_us,motion_us,route_us,commit_us,contact_us,felling_us,debris_us,battle_ai_us,battle_orders_us,battle_pose_us,battle_los_us,battle_laser_us,battle_beam_us,battle_halo_us,rubble_us,heat_flush_us,searching,moving,blocked,fragments,flying,chunks,felling,feet_us,collapse_us,collapse_queued,collapse_submitted,collapse_blocked_by,collapse_blocked_ticks,collapse_candidates,collapse_buffer_peak,kinetic_resume_us,pending_kinetic,battle_wave_step_us,battle_wave_steps,battle_capture_us,battle_flight_us,battle_damage_us,flight_us,capture_us,wave_us,unit_fire_us,heat_exchange_us,accounting_us,observed_phases_us,unobserved_us,felling_arrivals,felling_visits,felling_retired,felling_released,felling_capacity_deferrals,felling_head_observed_age_ticks,collapse_backlog_observed_age_ticks,ordinary_room_scans,ordinary_room_items,waves,waves_held,battle_frontier_us,battle_read_us,collapse_admit_us,collapse_edits_us,collapse_labels_us,collapse_promote_us,collapse_resolve_us,collapse_detach_us,collapse_crumble_us,collapse_plate_us,collapse_rest_us,collapse_frontier_walks,collapse_frontier_reuses,settled_queries,rubble_print_us,rubble_print_changed_columns,rubble_print_dirty_pages,rubble_print_hashed_columns,rubble_print_full_builds,settled_zero_word_entries,settled_other_word_entries").unwrap();
        for p in &tick_profiles {
            writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                p.tick,
                p.total_us,
                p.motion_us,
                p.route_us,
                p.commit_us,
                p.contact_us,
                p.felling_us,
                p.debris_us,
                p.battle_ai_us,
                p.battle_orders_us,
                p.battle_pose_us,
                p.battle_los_us,
                p.battle_laser_us,
                p.battle_beam_us,
                p.battle_halo_us,
                p.rubble_us,
                p.heat_flush_us,
                p.searching,
                p.moving,
                p.blocked,
                p.fragments,
                p.flying,
                p.chunks,
                p.felling,
                p.feet_us,
                p.collapse_us,
                p.collapse_work.queued,
                p.collapse_work.submitted,
                p.collapse_work.blocked_by,
                p.collapse_work.blocked_ticks,
                p.collapse_work.gather_candidates,
                p.collapse_work.gather_buffer_peak,
                p.kinetic_resume_us,
                p.pending_kinetic,
                p.battle_wave_step_us,
                p.battle_wave_steps,
                p.battle_capture_us,
                p.battle_flight_us,
                p.battle_damage_us,
                p.flight_us,
                p.capture_us,
                p.wave_us,
                p.unit_fire_us,
                p.heat_exchange_us,
                p.accounting_us,
                p.observed_phases_us,
                p.total_us.saturating_sub(p.observed_phases_us),
                p.felling_work[0],
                p.felling_work[1],
                p.felling_work[2],
                p.felling_work[3],
                p.felling_work[4],
                p.felling_head_observed_age_ticks,
                p.collapse_backlog_observed_age_ticks,
                p.ordinary_room_scans,
                p.ordinary_room_items,
                p.waves,
                p.waves_held,
                p.battle_frontier_us,
                p.battle_read_us,
                p.collapse_parts[0],
                p.collapse_parts[1],
                p.collapse_parts[2],
                p.collapse_parts[3],
                p.collapse_parts[4],
                p.collapse_parts[5],
                p.collapse_parts[6],
                p.collapse_parts[7],
                p.collapse_parts[8],
                p.collapse_work.frontier_walks,
                p.collapse_work.frontier_reuses,
                p.settled_queries,
                p.rubble_print_us,
                p.rubble_print_work.changed_columns,
                p.rubble_print_work.dirty_pages,
                p.rubble_print_work.hashed_columns,
                p.rubble_print_work.full_builds,
                p.settled_query_words[0],
                p.settled_query_words[1],
            )
            .unwrap();
        }
        out.flush().unwrap();
        println!(
            "kinetic_queue_peak={}",
            tick_profiles
                .iter()
                .map(|p| p.pending_kinetic)
                .max()
                .unwrap_or(0)
        );
        for (index, window) in tick_profiles.chunks(300).enumerate() {
            let len = window.len() as u128;
            let mut parts = [0u128; 9];
            for p in window {
                for (sum, v) in parts.iter_mut().zip(p.collapse_parts) {
                    *sum += v;
                }
            }
            println!(
                "collapse_parts_window={}..{} admit_edits_labels_promote_resolve_detach_crumble_plate_rest_us={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                parts.map(|v| v / len)
            );
            println!("collapse_window={}..{} mean_us={} queued_max={} submitted_max={} blocked_ticks_max={} candidates_max={} buffer_peak_max={}",
                window[0].tick, window[window.len()-1].tick,
                window.iter().map(|p| p.collapse_us).sum::<u128>() / len,
                window.iter().map(|p| p.collapse_work.queued).max().unwrap(),
                window.iter().map(|p| p.collapse_work.submitted).max().unwrap(),
                window.iter().map(|p| p.collapse_work.blocked_ticks).max().unwrap(),
                window.iter().map(|p| p.collapse_work.gather_candidates).max().unwrap(),
                window.iter().map(|p| p.collapse_work.gather_buffer_peak).max().unwrap());
            let mut times: Vec<_> = window.iter().map(|p| p.total_us).collect();
            times.sort_unstable();
            println!("tick_window={}..{} mean_us={} p99_us={} motion_us={} route_us={} traffic_us={} coarse_only_us={} routes_ground_us={} commit_us={} contact_us={} felling_us={} debris_us={} battle_ai_us={} battle_orders_us={} battle_pose_us={} battle_los_us={} battle_laser_us={} battle_beam_us={} battle_halo_us={} searches_max={} flying_max={} fragments_max={} felling_max={}",
                window[0].tick, window[window.len()-1].tick,
                window.iter().map(|p| p.total_us).sum::<u128>() / len,
                times[times.len() * 99 / 100],
                window.iter().map(|p| p.motion_us).sum::<u128>() / len,
                window.iter().map(|p| p.route_us).sum::<u128>() / len,
                window.iter().map(|p| p.traffic_us).sum::<u128>() / len,
                window.iter().map(|p| p.coarse_only_us).sum::<u128>() / len,
                window.iter().map(|p| p.routes_ground_us).sum::<u128>() / len,
                window.iter().map(|p| p.commit_us).sum::<u128>() / len,
                window.iter().map(|p| p.contact_us).sum::<u128>() / len,
                window.iter().map(|p| p.felling_us).sum::<u128>() / len,
                window.iter().map(|p| p.debris_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_ai_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_orders_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_pose_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_los_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_laser_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_beam_us).sum::<u128>() / len,
                window.iter().map(|p| p.battle_halo_us).sum::<u128>() / len,
                window.iter().map(|p| p.searching).max().unwrap(),
                window.iter().map(|p| p.flying).max().unwrap(),
                window.iter().map(|p| p.fragments).max().unwrap(),
                window.iter().map(|p| p.felling).max().unwrap());
            let mut units: Vec<_> = unit_time_windows[index]
                .iter()
                .copied()
                .enumerate()
                .collect();
            println!(
                "local_hunts_window={}..{} accepted={} rejected={}",
                window[0].tick,
                window[window.len() - 1].tick,
                local_hunt_windows[index][0],
                local_hunt_windows[index][1],
            );
            units.sort_unstable_by_key(|&(id, us)| (std::cmp::Reverse(us), id));
            println!(
                "motion_units_window={}..{} top_us_per_tick={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                units
                    .into_iter()
                    .take(8)
                    .map(|(id, us)| (id, us / len))
                    .collect::<Vec<_>>()
            );
            let mut ranked: Vec<_> = unit_time_windows[index]
                .iter()
                .copied()
                .enumerate()
                .collect();
            ranked.sort_unstable_by_key(|&(id, us)| (std::cmp::Reverse(us), id));
            println!(
                "motion_unit_phases_window={}..{} hunt_plan_terrain_ride_feet_other_us={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                ranked
                    .iter()
                    .copied()
                    .take(3)
                    .map(|(id, _)| (
                        id,
                        unit_phase_windows[index][id].map(|ns| ns / (len * 1000))
                    ))
                    .collect::<Vec<_>>()
            );
            println!(
                "motion_terrain_window={}..{} pose_collision_crush_rest_us={:?} top={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                [0, 1, 2, 3].map(|part| terrain_phase_windows[index]
                    .iter()
                    .map(|u| u[part])
                    .sum::<u128>()
                    / (len * 1000)),
                ranked
                    .into_iter()
                    .take(3)
                    .map(|(id, _)| (
                        id,
                        terrain_phase_windows[index][id].map(|ns| ns / (len * 1000))
                    ))
                    .collect::<Vec<_>>()
            );
            println!(
                "debris_phases_window={}..{} bodies_sections_hulls_confirm_settled_wake_translate_keys_groups_merge_compact_prune_append_retire_corpses_finish_us={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                debris_phase_windows[index].map(|us| us / len)
            );
            println!(
                "heat_phases_window={}..{} world_melt_units_edits_unit_conduction_commit_melt_damage_us={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                heat_phase_windows[index].map(|us| us / len)
            );
            println!(
                "settled_phases_window={}..{} clear_boxes_ranges_queries_candidates_cells_us={:?}",
                window[0].tick,
                window[window.len() - 1].tick,
                settled_phase_windows[index].map(|us| us / len)
            );
            println!(
                "motion_ground_window={}..{} mean_us={} accepted={} rejected={}",
                window[0].tick,
                window[window.len() - 1].tick,
                ground_windows[index].0 / len,
                ground_windows[index].1[0],
                ground_windows[index].1[1]
            );
            println!(
                "motion_feet_window={}..{} mean_us={}",
                window[0].tick,
                window[window.len() - 1].tick,
                window.iter().map(|p| p.feet_us).sum::<u128>() / len,
            );
        }
        println!("tick_csv={path}");
        let (mut single, mut full, mut identity) = (0, 0, 0);
        for fragment in &sim.matter.debris.fragments {
            single += usize::from(fragment.shape.count_ones() == 1);
            let cells = u32::from(fragment.side.clamp(1, 4)).pow(3);
            let mask = if cells == 64 {
                u64::MAX
            } else {
                (1u64 << cells) - 1
            };
            full += usize::from(fragment.shape == mask);
            identity += usize::from(fragment.basis == sim_core::burst::IDENTITY);
        }
        println!("fragment_shapes single={single} full={full} identity={identity}");
    }
    if profile_workers {
        println!("navigation_task_profile=wall_time_not_cpu opt_in=true");
        for (index, window) in worker_windows.iter().enumerate() {
            window.report(index * 300 + 1, ((index + 1) * 300).min(ticks));
        }
    }
    samples.sort_unstable();
    let count = samples.len();
    println!("ticks={} units={} phase={:?} alive={:?} bases={:?} shots={:?} damage={:?} peak_rounds={} p50_us={} p95_us={} p99_us={} max_us={} hash={:016x}",sim.tick,sim.units.len(),sim.battle.phase,sim.battle_counts(),sim.battle_base_integrity(),sim.battle.actors.iter().map(|a|a.fired).collect::<Vec<_>>(),sim.units.iter().map(|u|u.revision).collect::<Vec<_>>(),peak_rounds,samples[count/2],samples[count*95/100],samples[count*99/100],samples[count-1],sim.state_hash());
    if args.iter().any(|arg| arg == "--felling-profile") {
        println!(
            "felling_profile={:?}",
            sim.matter.felling_profile(&sim.world, &sim.navigation.fell)
        );
    }
    for (id, u) in sim.units.iter().enumerate() {
        println!(
            "unit={id} alive={} engine={} weapon={} core_pct={} at={:?} order={:?} target={:?} destination={:?} path={} cursor={} next={:?} vel={} searching={} blocked={} floors={:?} last_plan={:?}",
            u.status.alive,
            u.status.engine,
            u.status.weapon,
            u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc(),
            u.at,
            sim.battle.actors[id].order,
            sim.battle.actors[id].target,
            u.motion.destination,
            u.motion.path.len(),
            u.motion.cursor,
            u.motion.path.get(u.motion.cursor),
            u.motion.drive.vel.to_int_trunc(),
            u.motion.searching(),
            u.motion.blocked,
            u.motion.floors.map(fx::Fx::to_int_trunc),
            u.motion.last_plan
        );
    }
    for (name, mut values) in phases {
        values.sort_unstable();
        println!(
            "phase={name} unit=callback_interval calls={} mean_us_per_tick={} mean_us={} p95_us={} p99_us={} max_us={}",
            values.len(),
            values.iter().sum::<u128>() / samples.len() as u128,
            values.iter().sum::<u128>() / values.len() as u128,
            values[values.len() * 95 / 100],
            values[values.len() * 99 / 100],
            values[values.len() - 1]
        );
    }
    if assault {
        assert_eq!(
            sim.battle.phase,
            Phase::Victory,
            "cross-map assault did not finish"
        );
    }
    if let Some(ticks) = drain_ticks {
        drain::run(&mut sim, ticks, drain_csv);
    }
}

fn restore_snapshot(config: modding::explosion::ExplosionConfig, bytes: &[u8]) -> BlastRange {
    let mut last = ("header", 0, None);
    BlastRange::restore_observed(config, bytes, |section, offset, unit| {
        last = (section, offset, unit);
    })
    .unwrap_or_else(|| {
        panic!(
            "world battle snapshot refused: section={} offset={} unit={:?}",
            last.0, last.1, last.2
        )
    })
}

/// Isolated complete-batch qualification: setup, serialization and log I/O are
/// outside the measured collapse calls. No weapon or timing semantics change.
fn collapse_stress(mode: &str) {
    if mode == "held" {
        collapse_held_stress();
        return;
    }
    use voxel::{bodies::Bodies, collapse::CollapseLayer, world::Edit, Generator, World};
    struct Terrain(bool);
    impl Generator for Terrain {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if if self.0 {
                (32..288).contains(&x) && (32..48).contains(&y) && (32..288).contains(&z)
            } else {
                y < 48
            } {
                2
            } else {
                0
            }
        }
    }
    assert!(matches!(mode, "backlog" | "oversized"));
    let mut samples = Vec::new();
    for repeat in 0..3 {
        let mut world = World::new(
            320,
            96,
            320,
            4_000_000,
            Box::new(Terrain(mode == "oversized")),
        );
        // Fixture setup must really apply the entire requested edit batch;
        // the ordinary materialization cap otherwise leaves most digs pending.
        world.max_materialize_per_tick = 4_000_000;
        let mut queued = std::collections::BTreeMap::new();
        if mode == "oversized" {
            world.queue_dig(32, 32, 32);
        } else {
            'cells: for x in 32..288 {
                for y in 8..43 {
                    for z in 32..288 {
                        world.queue_dig(x, y, z);
                        if queued.len() == 2_286_933 {
                            queued.insert([x, y, z], Edit::dig(x, y, z));
                            break 'cells;
                        }
                        queued.insert([x, y, z], Edit::dig(x, y, z));
                    }
                }
            }
        }
        world.flush();
        queued.clear();
        for e in world.edits() {
            queued.insert([e.x, e.y, e.z], *e);
        }
        assert_eq!(world.queued(), 0, "fixture setup left source digs pending");
        let expected = if mode == "backlog" { 2_286_934 } else { 1 };
        assert_eq!(
            queued.len(),
            expected,
            "fixture must exercise the requested batch"
        );
        println!(
            "collapse_fixture mode={mode} queued={} edit_bytes={}",
            queued.len(),
            std::mem::size_of::<Edit>()
        );
        let mut collapse = CollapseLayer::new(&world);
        let mut bodies = Bodies::new(16, fx::Fx::from_int(100));
        collapse.set_max_body_cells(4096);
        let mut ticks = Vec::new();
        let mut peak = 0;
        let mut candidates = 0;
        for _ in 0..128 {
            let start = Instant::now();
            let st = collapse.apply_iter_observed(
                &mut world,
                queued.values().copied(),
                &mut bodies,
                |_| {},
            );
            ticks.push(start.elapsed().as_micros());
            peak = peak.max(st.gather_buffer_peak);
            candidates = candidates.max(st.gather_candidates);
            queued.clear();
            if !collapse.pending() {
                break;
            }
        }
        assert!(!collapse.pending(), "qualification did not drain");
        assert!(
            bodies.list.is_empty(),
            "both fixtures must retain their terrain"
        );
        let mut snapshot = fx::blob::Blob::new();
        world.save(&mut snapshot);
        world.save_transfers(&mut snapshot);
        collapse.save(&mut snapshot);
        bodies.save(&mut snapshot);
        let hash = snapshot.v.iter().fold(0xcbf29ce484222325u64, |h, v| {
            (h ^ u64::from(*v)).wrapping_mul(0x100000001b3)
        });
        println!("collapse_stress mode={mode} repeat={repeat} sum_us={} max_us={} calls={} candidates={candidates} buffer_peak={peak} hash={hash:016x}",
            ticks.iter().sum::<u128>(), ticks.iter().max().unwrap(), ticks.len());
        samples.extend(ticks);
    }
    samples.sort_unstable();
    println!(
        "collapse_stress_summary mode={mode} calls={} p50_us={} p95_us={} max_us={}",
        samples.len(),
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples.last().unwrap()
    );
}

/// Repeated regional holds must not change the eventual connected bodies.
/// Setup and serialization are outside the measured passes.
fn collapse_held_stress() {
    use voxel::{bodies::Bodies, collapse::CollapseLayer, Generator, World};
    struct Slabs;
    impl Generator for Slabs {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            let slab_axis = |p| [16, 112, 208].iter().any(|&lo| (lo..lo + 80).contains(&p));
            if y < 8 || ((36..40).contains(&y) && slab_axis(x) && slab_axis(z)) {
                2
            } else {
                0
            }
        }
    }
    for repeat in 0..3 {
        let mut world = World::new(320, 96, 320, 4_000_000, Box::new(Slabs));
        world.max_materialize_per_tick = 4_000_000;
        for x in [16, 112, 208] {
            for z in [16, 112, 208] {
                world.queue_dig(x, 36, z);
            }
        }
        world.flush();
        let edits = world.edits().to_vec();
        assert_eq!(edits.len(), 9);
        let mut collapse = CollapseLayer::new(&world);
        collapse.set_max_body_cells(32_768);
        let mut bodies = Bodies::new(16, fx::Fx::from_int(100));
        collapse.apply_iter_held(&mut world, edits.into_iter(), &mut bodies, |_| {}, &|_| {
            true
        });
        for _ in 0..64 {
            collapse.apply_iter_held(&mut world, std::iter::empty(), &mut bodies, |_| {}, &|_| {
                true
            });
        }
        let mut samples = Vec::new();
        let mut peak = 0;
        for _ in 0..300 {
            let start = Instant::now();
            let st = collapse.apply_iter_held(
                &mut world,
                std::iter::empty(),
                &mut bodies,
                |_| {},
                &|_| true,
            );
            samples.push(start.elapsed().as_micros());
            assert_eq!(st.held, 9, "fixture must retain all connected slabs");
            assert_eq!(st.gather_candidates, 9 * (80 * 4 * 80 - 1));
            assert!(bodies.list.is_empty());
            peak = peak.max(st.gather_buffer_peak);
        }
        let released =
            collapse.apply_iter_held(&mut world, std::iter::empty(), &mut bodies, |_| {}, &|_| {
                false
            });
        assert_eq!(released.detached, 9);
        assert_eq!(released.cells, 9 * (80 * 4 * 80 - 1));
        assert_eq!(bodies.list.len(), 9);
        let mut snapshot = fx::blob::Blob::new();
        world.save(&mut snapshot);
        world.save_transfers(&mut snapshot);
        collapse.save(&mut snapshot);
        bodies.save(&mut snapshot);
        let hash = snapshot.v.iter().fold(0xcbf29ce484222325u64, |h, v| {
            (h ^ u64::from(*v)).wrapping_mul(0x100000001b3)
        });
        let sum: u128 = samples.iter().sum();
        samples.sort_unstable();
        println!("collapse_stress mode=held repeat={repeat} calls=300 mean_us={} p50_us={} p95_us={} p99_us={} max_us={} candidates={} buffer_peak={peak} released={} hash={hash:016x}",
            sum / 300, samples[150], samples[285], samples[297], samples[299], released.cells, released.detached);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scenario_names_and_ids_use_the_same_stock_catalog() {
        for (id, name) in [
            "breakthrough",
            "spider",
            "pincer",
            "turrets",
            "canister",
            "siege",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(scenario_id(name), Some(id));
        }
        for id in 0..modding::range_skirmish::STOCK.len() {
            assert_eq!(scenario_id(&id.to_string()), Some(id));
        }
        for invalid in ["-1", "unknown", "9999"] {
            assert_eq!(scenario_id(invalid), None);
        }
    }
    #[test]
    fn repeated_wave_callbacks_accumulate_without_double_counting_orders() {
        let mut profile = TickProfile::default();
        profile.record_phase("battle_wave_step", 12);
        profile.record_phase("battle_wave_step", 31);
        profile.record_phase("battle_capture", 9);
        profile.record_phase("orders_pose", 7);
        profile.record_phase("battle_orders", 2);
        profile.record_phase("heat_exchange", 11);
        profile.record_phase("motion", 5);
        profile.record_phase("motion", 8);
        assert_eq!(profile.battle_wave_step_us, 43);
        assert_eq!(profile.battle_wave_steps, 2);
        assert_eq!(profile.battle_capture_us, 9);
        assert_eq!(profile.battle_orders_us, 9);
        assert_eq!(profile.motion_us, 13);
        assert_eq!(profile.observed_phases_us, 85);
    }

    #[test]
    fn queue_age_resets_on_progress_or_empty_queue() {
        let mut age = QueueAge::default();
        assert_eq!(age.observe(10, Some((3, 4))), 1);
        assert_eq!(age.observe(17, Some((3, 4))), 8);
        assert_eq!(age.observe(18, Some((3, 5))), 1);
        assert_eq!(age.observe(19, None), 0);
        assert_eq!(age.observe(21, Some((3, 5))), 1);
    }

    #[test]
    fn pursuit_subphases_remain_in_the_total_order_time() {
        let mut profile = TickProfile::default();
        for name in [
            "orders_retarget_coarse",
            "orders_retarget_target",
            "orders_retarget_prepare",
            "orders_retarget_direct",
            "orders_retarget_fine",
            "orders_approach",
            "orders_firing_point",
            "orders_flank",
            "orders_retarget_setup",
            "orders_retarget",
            "battle_orders",
        ] {
            profile.record_phase(name, 17);
        }
        assert_eq!(profile.battle_orders_us, 11 * 17);
        profile.record_phase("orders_laser_halo", 23);
        assert_eq!(profile.battle_orders_us, 11 * 17 + 23);
        assert_eq!(profile.battle_laser_us, 23);
        assert_eq!(profile.battle_halo_us, 23);
    }
}
