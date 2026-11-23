//! Deterministic all-terrain walking smoothness & order-latency baseline benchmark.
use super::battle::{commands, Order};
use super::*;
use modding::range::RangeUnitDef;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BenchmarkTerrain {
    Forest,
    Hills,
    ForestHills,
    CratersDynamic,
}

/// Border offset so `Walker04` (`shape.half = [200, 200]`, `bounds_hi_y = 397`)
/// never clips `[0..nx, 0..ny, 0..nz]` at `[112, 136]` or `[528, 312]`, while
/// keeping the exact 416-unit corridor and `(nx, nz) = (896, 896)` identical across all 4 walkers.
const PAD: i32 = 128;

impl BenchmarkTerrain {
    pub(super) const ALL: [Self; 4] = [
        Self::Forest,
        Self::Hills,
        Self::ForestHills,
        Self::CratersDynamic,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Forest => "Forest",
            Self::Hills => "Hills",
            Self::ForestHills => "ForestHills",
            Self::CratersDynamic => "CratersDyn",
        }
    }

    pub(super) fn endpoints(self) -> ([i32; 2], [i32; 2]) {
        let (s, g) = match self {
            Self::Forest => ([112, 160], [528, 280]),
            Self::Hills | Self::ForestHills => ([112, 136], [528, 312]),
            Self::CratersDynamic => ([112, 256], [528, 256]),
        };
        ([s[0] + PAD, s[1] + PAD], [g[0] + PAD, g[1] + PAD])
    }
}

pub(super) const WALKERS: [RangeUnitKind; 4] = [
    RangeUnitKind::Strider,
    RangeUnitKind::Spider,
    RangeUnitKind::Walker04,
    RangeUnitKind::Commander,
];

fn walker_name(kind: RangeUnitKind) -> &'static str {
    match kind {
        RangeUnitKind::Strider => "Strider",
        RangeUnitKind::Spider => "Spider",
        RangeUnitKind::Walker04 => "Walker04",
        RangeUnitKind::Commander => "Commander",
        _ => "Other",
    }
}

struct SculptedArena {
    hills: bool,
    trees: bool,
    tree_z_min: i32,
    tree_z_max: i32,
    avoid: Vec<[i32; 2]>,
}

impl SculptedArena {
    fn hill_top(&self, wx: i32, wz: i32) -> i32 {
        let (x, z) = (wx - PAD, wz - PAD);
        if !self.hills || !(176..=464).contains(&x) {
            return FLOOR;
        }
        let env = ((x - 176) / 4).min((464 - x) / 4).clamp(0, 12);
        // Oblique ridge 1 (+26.6 deg normal): ~14 deg slope with 2-voxel terraced ledges.
        let d1 = (2 * (x - 248) + (z - 196)).abs();
        let s1 = (12 - d1 / 9).max(0);
        let r1 = if s1 >= 11 { 12 } else { (s1 / 2) * 2 };
        // Oblique ridge 2 (-26.6 deg normal): ~14 deg slope with 2..3-voxel terraced ledges.
        let d2 = (2 * (x - 392) - (z - 252)).abs();
        let s2 = (12 - d2 / 9).max(0);
        let r2 = match s2 {
            11..=12 => 12,
            8..=10 => 9,
            6..=7 => 6,
            4..=5 => 4,
            2..=3 => 2,
            _ => 0,
        };
        FLOOR + r1.max(r2).min(env)
    }

    /// Staggered 28-voxel tree grid; returns `(trunk_base, top_y, in_trunk)` if `(wx, wz)` is inside a tree's 6x6 crown box.
    fn tree_at(&self, wx: i32, wz: i32) -> Option<(i32, i32, bool)> {
        let (x, z) = (wx - PAD, wz - PAD);
        if !self.trees || !(160..=480).contains(&x) || !(self.tree_z_min..=self.tree_z_max).contains(&z) {
            return None;
        }
        let row = (z - self.tree_z_min) / 28;
        let tz = self.tree_z_min + 12 + row * 28;
        if (z - tz) < -2 || (z - tz) >= 4 {
            return None;
        }
        let shift = if row % 2 == 1 { 14 } else { 0 };
        let col = (x - (168 + shift)).div_euclid(28);
        let tx = 168 + shift + col * 28;
        if tx < 168 || tx > 468 || (x - tx) < -2 || (x - tx) >= 4 {
            return None;
        }
        let (wtx, wtz) = (tx + PAD, tz + PAD);
        for &p in &self.avoid {
            let dx = wtx - p[0];
            let dz = wtz - p[1];
            if dx * dx + dz * dz < 44 * 44 {
                return None;
            }
        }
        let h00 = self.hill_top(wtx, wtz);
        let h10 = self.hill_top(wtx + 1, wtz);
        let h01 = self.hill_top(wtx, wtz + 1);
        let h11 = self.hill_top(wtx + 1, wtz + 1);
        let base = h00.min(h10).min(h01).min(h11);
        let top = h00.max(h10).max(h01).max(h11);
        let in_trunk = (0..2).contains(&(x - tx)) && (0..2).contains(&(z - tz));
        Some((base, top, in_trunk))
    }
}

impl Generator for SculptedArena {
    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        Some(self.hill_top(x as i32, z as i32) as u32)
    }

    fn batches_columns(&self) -> bool {
        true
    }

    fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
        if max[1] <= (FLOOR - 1) as u32 {
            Some(1)
        } else if min[1] >= 48 {
            Some(0)
        } else {
            None
        }
    }

    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        let (xi, yi, zi) = (x as i32, y as i32, z as i32);
        let ground = self.hill_top(xi, zi);
        if yi < ground {
            if yi < FLOOR || yi + 2 >= ground {
                return 1;
            }
            return 2;
        }
        if let Some((base, top, in_trunk)) = self.tree_at(xi, zi) {
            if in_trunk && yi >= base && yi < top + 12 {
                return 5;
            }
            if yi >= top + 10 && yi < top + 14 {
                return 4;
            }
        }
        0
    }

    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        if out.is_empty() {
            return;
        }
        out.fill(0);
        let (xi, zi) = (x as i32, z as i32);
        let ground = self.hill_top(xi, zi);
        for dy in 0..out.len() {
            let yi = y0 as i32 + dy as i32;
            if yi >= ground {
                break;
            }
            out[dy] = if yi < FLOOR || yi + 2 >= ground { 1 } else { 2 };
        }
        if let Some((base, top, in_trunk)) = self.tree_at(xi, zi) {
            if in_trunk {
                let lo = (base - y0 as i32).max(0) as usize;
                let hi = (top + 12 - y0 as i32).clamp(0, out.len() as i32) as usize;
                if lo < hi {
                    out[lo..hi].fill(5);
                }
            }
            let clo = (top + 10 - y0 as i32).max(0) as usize;
            let chi = (top + 14 - y0 as i32).clamp(0, out.len() as i32) as usize;
            for slot in out.iter_mut().take(chi).skip(clo) {
                if *slot == 0 {
                    *slot = 4;
                }
            }
        }
    }
}

fn compact_layout(
    size: [u32; 3],
    units: Vec<RangeUnitDef>,
    battle: bool,
    gun_kind: RangeUnitKind,
    gun_at: [i32; 3],
) -> RangeLayout {
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
    l.battle = battle;
    l.gun_point = battle;
    l.gun_kind = gun_kind;
    l.gun = gun_at;
    l.size = size;
    l.clear_min = [0, 0];
    l.clear_max = [size[0] as i32, size[2] as i32];
    l.target = [size[0] as i32 / 2, FLOOR, size[2] as i32 / 2];
    l.blocks.clear();
    l.shields.clear();
    if let Some(c) = l.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.ramps.clear();
        c.patrols.clear();
    }
    l.units = units;
    l
}

fn crater_config() -> ExplosionConfig {
    let mut c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    c.energy = 2600;
    c
}

fn detonate_at(r: &mut BlastRange, at: [i32; 3]) {
    if r.battle_mode() {
        assert!(
            r.scenario_charge(at, 1000),
            "scenario_charge rejected at {at:?} (tick={})",
            r.tick
        );
    } else {
        r.begin_charge_impact(at, at);
    }
}

fn decode_recovery_state(m: &motion::Motion) -> (u32, u32, bool) {
    let [_attempts, escape_left] = m.recovery_state();
    (0, escape_left, m.recovering())
}

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / (1u64 << 32) as f64
}

#[derive(Clone, Debug)]
pub(super) struct RunMetrics {
    pub terrain: BenchmarkTerrain,
    pub kind: RangeUnitKind,
    pub reached: bool,
    pub arrival_tick: Option<u32>,
    pub start_delay: u32,
    pub stall_ticks: u32,
    pub min_spd_pct: f64,
    pub mean_spd_pct: f64,
    pub path_eff_pct: f64,
    pub recovery_escapes: u32,
    pub heading_flips: u32,
    pub replan_clears: u32,
    pub order_us: u64,
    pub p99_tick_us: u64,
    pub max_tick_us: u64,
}

#[derive(Clone, Debug)]
pub(super) struct SoloOrderLatency {
    pub kind: RangeUnitKind,
    pub accepted: bool,
    pub order_us: u64,
}

#[derive(Clone, Debug)]
pub(super) struct SquadOrderLatency {
    pub mode: &'static str,
    pub order_batch_us: u64,
    pub order_tick_us: u64,
    pub max_tick_us: u64,
    pub max_start_delay_ticks: u32,
    pub per_unit_start_delay: Vec<(&'static str, u32)>,
}

#[derive(Clone, Debug)]
pub(super) struct AllTerrainReport {
    pub runs: Vec<RunMetrics>,
    pub solo_latency: Vec<SoloOrderLatency>,
    pub squad_direct: SquadOrderLatency,
    pub squad_formation: SquadOrderLatency,
    pub total_wall_ms: u128,
}

fn run_single(terrain: BenchmarkTerrain, kind: RangeUnitKind) -> RunMetrics {
    let (spawn, goal) = terrain.endpoints();
    let arena = SculptedArena {
        hills: matches!(terrain, BenchmarkTerrain::Hills | BenchmarkTerrain::ForestHills),
        trees: matches!(terrain, BenchmarkTerrain::Forest | BenchmarkTerrain::ForestHills),
        tree_z_min: if terrain == BenchmarkTerrain::Forest { 130 } else { 120 },
        tree_z_max: if terrain == BenchmarkTerrain::Forest { 310 } else { 336 },
        avoid: vec![spawn, goal],
    };
    let config = crater_config();
    let units = vec![RangeUnitDef {
        kind,
        at: [spawn[0], FLOOR, spawn[1]],
        allied: true,
        weapon: None,
    }];
    let ny = if kind == RangeUnitKind::Walker04 { 448 } else { 192 };
    let layout = compact_layout(
        [896, ny, 896],
        units,
        true,
        RangeUnitKind::Tank,
        [832, FLOOR, 832],
    );
    let world = World::new(
        layout.size[0],
        layout.size[1],
        layout.size[2],
        config.edits_per_tick,
        Box::new(arena),
    );
    let mut r = BlastRange::build_in_world(config, Some(layout), true, true, world);
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    r.start_free_control().unwrap();

    if matches!(terrain, BenchmarkTerrain::Forest | BenchmarkTerrain::ForestHills) {
        // Verify sculpted wood trunk (mat = 5) and foliage crown (mat = 4) are live in r.world.
        let (tx, tz) = if terrain == BenchmarkTerrain::Forest {
            ((196 + PAD) as u32, (142 + PAD) as u32)
        } else {
            ((196 + PAD) as u32, (132 + PAD) as u32)
        };
        let ground = r.world.soil_height(tx, tz).unwrap_or(FLOOR as u32);
        assert_eq!(r.world.material(tx, ground + 2, tz), 5, "missing tree trunk");
        assert_eq!(r.world.material(tx, ground + 12, tz), 4, "missing leaf crown");
    }

    // Initial 8-tick settle.
    for _ in 0..8 {
        r.step();
    }

    if terrain == BenchmarkTerrain::CratersDynamic {
        for p in [
            [230 + PAD, FLOOR, 246 + PAD],
            [310 + PAD, FLOOR, 268 + PAD],
            [390 + PAD, FLOOR, 248 + PAD],
        ] {
            detonate_at(&mut r, p);
            while !r.shot_ready() {
                r.step();
            }
        }
        for _ in 0..12 {
            r.step();
        }
        assert!(r.removed > 0, "pre-blasted craters did not excavate terrain");
    }

    let removed_before_walk = r.removed;
    let start_pos = [
        fx_f64(r.units[0].motion.pos[0]),
        fx_f64(r.units[0].motion.pos[2]),
    ];
    let cruise = r.units[0].motion.speed as f64;
    let cruise_per_tick = cruise / (crate::TICKS_PER_SECOND as f64);

    let t_order = Instant::now();
    assert!(
        r.battle_order(0, Order::Move, Some(goal)),
        "battle_order Move rejected for {kind:?} on {terrain:?}"
    );
    let order_us = t_order.elapsed().as_micros() as u64;

    let mut prev_pos = start_pos;
    let mut prev_step: Option<[f64; 2]> = None;
    let mut prev_needs_recovery = false;
    let mut prev_path_nonempty = !r.units[0].motion.path.is_empty();

    let mut start_delay: Option<u32> = None;
    let mut arrival_tick: Option<u32> = None;
    let mut mid_blasted = false;
    let mut walked_arc = 0.0f64;
    let mut end_pos = start_pos;

    let mut tick_us_samples = Vec::with_capacity(420);
    let mut step_records: Vec<(f64, f64)> = Vec::with_capacity(420);
    let mut recovery_escapes = 0u32;
    let mut heading_flips = 0u32;
    let mut replan_clears = 0u32;

    for tick_idx in 0..420u32 {
        if terrain == BenchmarkTerrain::CratersDynamic
            && !mid_blasted
            && r.units[0].motion.pos[0] >= Fx::from_int(250 + PAD)
        {
            detonate_at(&mut r, [355 + PAD, FLOOR, 256 + PAD]);
            mid_blasted = true;
        }

        let t0 = Instant::now();
        r.step();
        let dt_us = t0.elapsed().as_micros() as u64;
        tick_us_samples.push(dt_us);

        let u = &r.units[0];
        let cur_pos = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
        let dx = cur_pos[0] - prev_pos[0];
        let dz = cur_pos[1] - prev_pos[1];
        let xy_disp = (dx * dx + dz * dz).sqrt();
        let horiz_speed = xy_disp * (crate::TICKS_PER_SECOND as f64);
        let drive_vel_abs = fx_f64(u.motion.drive.vel.abs());

        walked_arc += xy_disp;
        prev_pos = cur_pos;
        end_pos = cur_pos;
        step_records.push((drive_vel_abs, xy_disp));

        if start_delay.is_none()
            && (horiz_speed >= cruise * 0.15 || drive_vel_abs >= cruise * 0.15 && xy_disp > 0.0)
        {
            start_delay = Some(tick_idx);
        }

        let (_blocked_ticks, escape_left, needs_recovery) = decode_recovery_state(&u.motion);
        if (!prev_needs_recovery && needs_recovery) || escape_left > 0 {
            recovery_escapes += 1;
        }
        prev_needs_recovery = needs_recovery;

        let path_nonempty = !u.motion.path.is_empty();
        if prev_path_nonempty && !path_nonempty && u.motion.destination.is_some() {
            replan_clears += 1;
        }
        prev_path_nonempty = path_nonempty;

        if xy_disp > cruise_per_tick * 0.05 {
            let dir = [dx / xy_disp, dz / xy_disp];
            if let Some(prev) = prev_step {
                // Count sharp >60 deg direction reversals/jags during active locomotion.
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

    if terrain == BenchmarkTerrain::CratersDynamic && mid_blasted {
        assert!(
            r.removed > removed_before_walk,
            "mid-walk dynamic crater did not excavate additional cells"
        );
    }
    assert!(r.matter.economy.ledger.balanced(), "matter ledger unbalanced");

    let reached = arrival_tick.is_some();
    let s_delay = start_delay.unwrap_or(420);
    let end_tick = arrival_tick.unwrap_or(420) as usize;
    let transit_lo = (s_delay as usize + 5).min(end_tick);
    let transit_hi = end_tick.saturating_sub(8);

    let mut stall_ticks = 0u32;
    let mut min_spd_pct = 100.0f64;
    let mut sum_spd_pct = 0.0f64;
    let mut transit_count = 0usize;

    if transit_lo < transit_hi {
        for &(vel_abs, xy_disp) in &step_records[transit_lo..transit_hi] {
            if vel_abs < cruise * 0.15 || xy_disp < cruise_per_tick * 0.10 {
                stall_ticks += 1;
            }
            let pct = (vel_abs / cruise) * 100.0;
            min_spd_pct = min_spd_pct.min(pct);
            sum_spd_pct += pct;
            transit_count += 1;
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
    let p99_tick_us = tick_us_samples
        .get((tick_us_samples.len() * 99 / 100).min(tick_us_samples.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0);
    let max_tick_us = tick_us_samples.last().copied().unwrap_or(0);

    RunMetrics {
        terrain,
        kind,
        reached,
        arrival_tick,
        start_delay: s_delay,
        stall_ticks,
        min_spd_pct,
        mean_spd_pct,
        path_eff_pct,
        recovery_escapes,
        heading_flips,
        replan_clears,
        order_us,
        p99_tick_us,
        max_tick_us,
    }
}

fn measure_solo_order_latency() -> Vec<SoloOrderLatency> {
    let mut out = Vec::with_capacity(WALKERS.len());
    for kind in WALKERS {
        let spawn = [112 + PAD, 136 + PAD];
        let goal = [528 + PAD, 280 + PAD];
        let arena = SculptedArena {
            hills: true,
            trees: true,
            tree_z_min: 120,
            tree_z_max: 336,
            avoid: vec![spawn, goal],
        };
        let config = crater_config();
        let ny = if kind == RangeUnitKind::Walker04 { 448 } else { 192 };
        let layout = compact_layout(
            [896, ny, 896],
            Vec::new(),
            false,
            kind,
            [spawn[0], FLOOR, spawn[1]],
        );
        let world = World::new(
            layout.size[0],
            layout.size[1],
            layout.size[2],
            config.edits_per_tick,
            Box::new(arena),
        );
        let mut r = BlastRange::build_in_world(config, Some(layout), true, true, world);
        assert!(r.set_navigation_workers(1));
        assert!(r.set_physics_workers(1));
        r.control();
        for _ in 0..8 {
            r.step();
        }
        for p in [
            [236 + PAD, 22, 196 + PAD],
            [312 + PAD, 22, 228 + PAD],
            [392 + PAD, 24, 252 + PAD],
        ] {
            detonate_at(&mut r, p);
            while !r.shot_ready() {
                r.step();
            }
        }
        for _ in 0..12 {
            r.step();
        }

        let t0 = Instant::now();
        let accepted = r.order_move(goal);
        let order_us = t0.elapsed().as_micros() as u64;
        out.push(SoloOrderLatency {
            kind,
            accepted,
            order_us,
        });
    }
    out
}

fn measure_squad_order_latency(use_formation_cmd: bool) -> SquadOrderLatency {
    // Non-overlapping lanes with >= 220-voxel margins for Walker04 (half=[200,200]) and Spider (half=[88,80]).
    let squad_specs: [(RangeUnitKind, [i32; 2], [i32; 2]); 8] = [
        (RangeUnitKind::Walker04, [112 + PAD, 112 + PAD], [528 + PAD, 112 + PAD]),
        (RangeUnitKind::Walker04, [112 + PAD, 560 + PAD], [528 + PAD, 560 + PAD]),
        (RangeUnitKind::Spider, [112 + PAD, 944 + PAD], [528 + PAD, 944 + PAD]),
        (RangeUnitKind::Spider, [112 + PAD, 1136 + PAD], [528 + PAD, 1136 + PAD]),
        (RangeUnitKind::Commander, [80 + PAD, 1312 + PAD], [500 + PAD, 1312 + PAD]),
        (RangeUnitKind::Commander, [80 + PAD, 1472 + PAD], [500 + PAD, 1472 + PAD]),
        (RangeUnitKind::Strider, [200 + PAD, 1312 + PAD], [568 + PAD, 1312 + PAD]),
        (RangeUnitKind::Strider, [200 + PAD, 1472 + PAD], [568 + PAD, 1472 + PAD]),
    ];
    let mut avoid = Vec::with_capacity(squad_specs.len() * 2);
    for &(_, at, goal) in &squad_specs {
        avoid.push(at);
        avoid.push(goal);
    }
    let arena = SculptedArena {
        hills: true,
        trees: true,
        tree_z_min: 80,
        tree_z_max: 1500,
        avoid,
    };
    let config = crater_config();
    let units = squad_specs
        .iter()
        .map(|&(kind, at, _)| RangeUnitDef {
            kind,
            at: [at[0], FLOOR, at[1]],
            allied: true,
            weapon: None,
        })
        .collect();
    let layout = compact_layout(
        [896, 448, 1792],
        units,
        true,
        RangeUnitKind::Tank,
        [832, FLOOR, 1728],
    );
    let world = World::new(
        layout.size[0],
        layout.size[1],
        layout.size[2],
        config.edits_per_tick,
        Box::new(arena),
    );
    let mut r = BlastRange::build_in_world(config, Some(layout), true, true, world);
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    r.start_free_control().unwrap();
    for _ in 0..8 {
        r.step();
    }
    for p in [
        [244 + PAD, 22, 196 + PAD],
        [320 + PAD, 20, 912 + PAD],
        [392 + PAD, 24, 1288 + PAD],
    ] {
        detonate_at(&mut r, p);
        while !r.shot_ready() {
            r.step();
        }
    }
    for _ in 0..12 {
        r.step();
    }

    let t_batch = Instant::now();
    if use_formation_cmd {
        for (id, &(_, _, goal)) in squad_specs.iter().enumerate() {
            let outcome = r.execute_command(commands::Command::FormationMove {
                actor: id,
                destination: goal,
                fallback: [528 + PAD, 912 + PAD],
            });
            assert!(outcome.accepted(), "FormationMove rejected for slot {id}");
        }
    } else {
        for (id, &(_, _, goal)) in squad_specs.iter().enumerate() {
            assert!(
                r.battle_order(id, Order::Move, Some(goal)),
                "Squad battle_order Move rejected for slot {id}"
            );
        }
    }
    let order_batch_us = t_batch.elapsed().as_micros() as u64;

    let mut prev_pos: Vec<[f64; 2]> = r
        .units
        .iter()
        .map(|u| [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])])
        .collect();
    let cruises: Vec<f64> = r.units.iter().map(|u| u.motion.speed as f64).collect();
    let mut start_delays: Vec<Option<u32>> = vec![None; squad_specs.len()];
    let mut order_tick_us = 0u64;
    let mut max_tick_us = 0u64;

    for tick_idx in 0..90u32 {
        let t0 = Instant::now();
        r.step();
        let us = t0.elapsed().as_micros() as u64;
        if tick_idx == 0 {
            order_tick_us = us;
        }
        max_tick_us = max_tick_us.max(us);

        for (id, u) in r.units.iter().enumerate() {
            let cur = [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])];
            let dx = cur[0] - prev_pos[id][0];
            let dz = cur[1] - prev_pos[id][1];
            let disp = (dx * dx + dz * dz).sqrt();
            let horiz_spd = disp * (crate::TICKS_PER_SECOND as f64);
            let vel_abs = fx_f64(u.motion.drive.vel.abs());
            prev_pos[id] = cur;
            if start_delays[id].is_none()
                && (horiz_spd >= cruises[id] * 0.15 || vel_abs >= cruises[id] * 0.15 && disp > 0.0)
            {
                start_delays[id] = Some(tick_idx);
            }
        }
        if start_delays.iter().all(Option::is_some) && tick_idx >= 8 {
            break;
        }
    }

    let per_unit_start_delay: Vec<(&'static str, u32)> = squad_specs
        .iter()
        .enumerate()
        .map(|(i, &(kind, _, _))| (walker_name(kind), start_delays[i].unwrap_or(90)))
        .collect();
    let max_start_delay_ticks = per_unit_start_delay
        .iter()
        .map(|&(_, d)| d)
        .max()
        .unwrap_or(0);

    SquadOrderLatency {
        mode: if use_formation_cmd {
            "Squad8_FormationMove"
        } else {
            "Squad8_OrderMove"
        },
        order_batch_us,
        order_tick_us,
        max_tick_us,
        max_start_delay_ticks,
        per_unit_start_delay,
    }
}

pub(super) fn collect_all_terrain_metrics() -> AllTerrainReport {
    let t_total = Instant::now();
    let mut runs = Vec::with_capacity(16);
    for terrain in BenchmarkTerrain::ALL {
        for kind in WALKERS {
            runs.push(run_single(terrain, kind));
        }
    }
    let solo_latency = measure_solo_order_latency();
    let squad_direct = measure_squad_order_latency(false);
    let squad_formation = measure_squad_order_latency(true);
    AllTerrainReport {
        runs,
        solo_latency,
        squad_direct,
        squad_formation,
        total_wall_ms: t_total.elapsed().as_millis(),
    }
}

fn print_all_terrain_report(report: &AllTerrainReport) {
    println!(
        "\n=== ALL-TERRAIN WALKING SMOOTHNESS METRICS (total_wall = {} ms) ===",
        report.total_wall_ms
    );
    println!(
        "{:<11} | {:<9} | {:<5} | {:>6} | {:>5} | {:>5} | {:>6} | {:>6} | {:>6} | {:>7} | {:>5} | {:>6} | {:>7} | {:>7} | {:>7}",
        "Terrain",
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
    println!("{}", "-".repeat(134));
    for m in &report.runs {
        let arr = m
            .arrival_tick
            .map_or_else(|| "  >420".to_string(), |t| format!("{t:>6}"));
        println!(
            "{:<11} | {:<9} | {:<5} | {} | {:>5} | {:>5} | {:>6.1} | {:>6.1} | {:>6.1} | {:>7} | {:>5} | {:>6} | {:>7} | {:>7} | {:>7}",
            m.terrain.name(),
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
    println!("\n=== SOLO ORDER_MOVE SYNCHRONOUS LATENCY (ForestHills + Craters) ===");
    for s in &report.solo_latency {
        println!(
            "  {:<10}: accepted={}  order_move_us = {} us",
            walker_name(s.kind),
            s.accepted,
            s.order_us
        );
    }
    println!("\n=== 8-WALKER SQUAD ORDER LATENCY (ForestHills + Craters) ===");
    for sq in [&report.squad_direct, &report.squad_formation] {
        let delays: Vec<String> = sq
            .per_unit_start_delay
            .iter()
            .map(|(n, d)| format!("{n}:{d}"))
            .collect();
        println!(
            "  {:<22}: batch_call={} us | order_tick={} us | max_tick={} us | max_start_delay={} ticks | [{}]",
            sq.mode,
            sq.order_batch_us,
            sq.order_tick_us,
            sq.max_tick_us,
            sq.max_start_delay_ticks,
            delays.join(", ")
        );
    }
}

#[test]
#[ignore]
fn baseline_all_terrain_walking_metrics() {
    for kind in WALKERS {
        let u = RangeUnit::of_kind(kind, [320, FLOOR, 320]);
        let sh = u.motion.shape(&u.body);
        println!(
            "  spec {:<9}: speed={} step={} shape.half={:?} shape.height={} bounds_hi_y={}",
            walker_name(kind),
            u.motion.speed,
            u.motion.step,
            sh.half,
            sh.height,
            u.bounds().1[1]
        );
    }
    let report = collect_all_terrain_metrics();
    print_all_terrain_report(&report);
}

#[test]
fn all_walkers_traverse_forest_hills_and_craters_smoothly() {
    let report = collect_all_terrain_metrics();
    print_all_terrain_report(&report);

    let reached_count = report.runs.iter().filter(|m| m.reached).count();
    assert_eq!(
        reached_count,
        report.runs.len(),
        "expected 16/16 walker runs to reach goal within 420 ticks, got {reached_count}/{}",
        report.runs.len()
    );

    let mut total_stalls = 0u32;
    for m in &report.runs {
        assert!(
            m.arrival_tick.is_some_and(|t| t <= 420),
            "{:?} on {:?} did not arrive within 420 ticks",
            m.kind,
            m.terrain
        );
        // Walker04's installed titan acceleration (0.5208 units/s/tick) reaches
        // 15% of cruise (11.25/75.0) at tick 21 under 100% throttle from tick 0
        // (plus up to 4 ticks when routing around pre-blasted craters).
        let max_start = if m.kind == RangeUnitKind::Walker04 { 26 } else { 12 };
        assert!(
            m.start_delay <= max_start,
            "{:?} on {:?} had excessive start_delay={} > {max_start}",
            m.kind,
            m.terrain,
            m.start_delay
        );
        let (max_stalls, min_mean_spd, min_path_eff, max_rec_esc) =
            if m.terrain == BenchmarkTerrain::CratersDynamic {
                (8, 55.0, 85.0, 0)
            } else {
                (3, 60.0, 98.0, 0)
            };
        assert!(
            m.stall_ticks <= max_stalls,
            "{:?} on {:?} stalled too often: stall_ticks={} > {max_stalls}",
            m.kind,
            m.terrain,
            m.stall_ticks
        );
        assert!(
            m.mean_spd_pct >= min_mean_spd,
            "{:?} on {:?} mean transit speed too low: {:.1}% < {min_mean_spd:.1}%",
            m.kind,
            m.terrain,
            m.mean_spd_pct
        );
        assert!(
            m.path_eff_pct >= min_path_eff,
            "{:?} on {:?} path efficiency too low: {:.1}% < {min_path_eff:.1}%",
            m.kind,
            m.terrain,
            m.path_eff_pct
        );
        assert!(
            m.recovery_escapes <= max_rec_esc,
            "{:?} on {:?} entered excessive recovery/escape cycles: {} > {max_rec_esc}",
            m.kind,
            m.terrain,
            m.recovery_escapes
        );
        total_stalls += m.stall_ticks;
    }
    let non_blast_stalls: u32 = report
        .runs
        .iter()
        .filter(|m| m.terrain != BenchmarkTerrain::CratersDynamic)
        .map(|m| m.stall_ticks)
        .sum();
    assert!(
        non_blast_stalls <= 2 && total_stalls <= 14,
        "aggregate stall_ticks across all 16 runs too high: non_blast={non_blast_stalls} (<=2), total={total_stalls} (<=14; Round 706 was 49, baseline was 1866)"
    );

    for s in &report.solo_latency {
        assert!(s.accepted, "solo order_move rejected for {:?}", s.kind);
    }
    assert!(
        report.squad_direct.max_start_delay_ticks <= 22,
        "8-walker direct order move start delay too high: {:?}",
        report.squad_direct
    );
    assert!(
        report.squad_formation.max_start_delay_ticks <= 28,
        "8-walker FormationMove start delay too high (baseline was 75): {:?}",
        report.squad_formation
    );
}
