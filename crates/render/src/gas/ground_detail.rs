//! Render-only bounded world-space ground stamp ring buffer (tread ruts, hover
//! vortex scorch, blast carbon ejecta) and water shoreline height map.
//! Reads authoritative `BlastRange` state without mutating simulation or RNG.

use bevy::math::{Vec2, Vec3};
use modding::{explosion::Delivery, range::RangeUnitKind};
use sim_core::blast::{water::Water, BlastRange, RangeUnit};
use std::sync::{atomic::AtomicU64, Arc};

pub const MAX_STAMPS: usize = 2048;
pub const MAX_CELL_REFS: usize = 12;
pub const MAX_STAMP_REFS: usize = 65536;

// Both indices cover the full layout limit of 16384 dm. A page at the
// finest resolution spans 128 dm for either kind of detail. The directory
// maps world pages to dense, one-based slots. Zero always means absent.
// Coarsen only under real allocation pressure, never due to separation.
const WORLD_SIDE: u32 = 1 << 14;
const DIR_SIDE: usize = 128;
const DIR_WORDS: usize = DIR_SIDE * DIR_SIDE;
const STAMP_LOG: u32 = 3; // 8x8 cells per page, initially 16 dm per cell
const STAMP_PAGES: usize = 1024;
const WATER_LOG: u32 = 6; // 64x64 cells per page, initially 2 dm per cell
const WATER_PAGES: usize = 64;
const WATER_STRIDE: usize = 1 << (2 * WATER_LOG);

#[derive(Clone, Default)]
struct PageTable {
    slots: Vec<u32>,
    used: usize,
}

impl PageTable {
    fn reset(&mut self) {
        self.slots.resize(DIR_WORDS, 0);
        self.slots.fill(0);
        self.used = 0;
    }

    /// Bounds are inclusive in world dm. Clip before converting to pages
    /// so the halo of a corner lake cannot wrap to the opposite border.
    fn reserve(&mut self, lo: [u32; 2], hi: [u32; 2], log_dm: u32, limit: usize) -> bool {
        let [x0, z0] = lo.map(|v| v >> log_dm);
        let [x1, z1] = hi.map(|v| v.min(WORLD_SIDE - 1) >> log_dm);
        for z in z0..=z1 {
            for x in x0..=x1 {
                let slot = &mut self.slots[x as usize + DIR_SIDE * z as usize];
                if *slot == 0 {
                    if self.used == limit { return false; }
                    self.used += 1;
                    *slot = self.used as u32;
                }
            }
        }
        true
    }

    #[inline]
    fn address(&self, x: u32, z: u32, log: u32) -> Option<usize> {
        let [px, pz] = [x, z].map(|v| (v >> log) as usize);
        if px >= DIR_SIDE || pz >= DIR_SIDE { return None; }
        let page = self.slots[px + DIR_SIDE * pz].checked_sub(1)?;
        let mask = (1 << log) - 1;
        Some(((page << (2 * log)) + ((z & mask) << log) + (x & mask)) as usize)
    }
}

fn shore_radius(shift: u32) -> u32 {
    if shift == 1 { 2 } else { 1 }
}

fn stamp_bounds(s: &GroundStamp) -> ([u32; 2], [u32; 2]) {
    let reach = match s.kind {
        StampKind::Tread => (s.extent + 0.8).hypot(s.secondary * 1.38),
        StampKind::Hover | StampKind::Blast => s.extent + 0.5,
    };
    let p = [s.pos.x, s.pos.z];
    // Saturating float-to-unsigned casts also handle negative halo bounds.
    (p.map(|v| (v - reach) as u32), p.map(|v| ((v + reach) as u32).min(WORLD_SIDE - 1)))
}

fn stamp_quota(counts: &[u8]) -> usize {
    let mut histogram = [0usize; MAX_CELL_REFS + 1];
    for &n in counts { histogram[n as usize] += 1; }
    let mut left = MAX_STAMP_REFS;
    let mut occupied = counts.len();
    for (limit, &n) in histogram.iter().enumerate() {
        occupied -= n;
        if occupied > left { return limit; }
        left -= occupied;
    }
    MAX_CELL_REFS
}

#[test]
fn uniform_pressure_keeps_the_southernmost_tile() {
    assert_eq!(stamp_quota(&vec![12; GRID_WORDS]), 1);
    assert_eq!(stamp_quota(&vec![12; GRID_WORDS / 4]), 4);
    assert_eq!(stamp_quota(&[12, 0, 3]), 12);
}

pub const HEADER_WORDS: usize = 5;
pub const GRID_WORDS: usize = STAMP_PAGES << (2 * STAMP_LOG);
pub const REFS_WORDS: usize = MAX_STAMP_REFS;
pub const STAMPS_WORDS: usize = MAX_STAMPS * 8;
pub const WATER_WORDS: usize = WATER_PAGES * WATER_STRIDE / 2;

pub const STAMP_DIR_BASE: usize = HEADER_WORDS;
pub const GRID_BASE: usize = STAMP_DIR_BASE + DIR_WORDS;
pub const REFS_BASE: usize = GRID_BASE + GRID_WORDS;
pub const STAMPS_BASE: usize = REFS_BASE + REFS_WORDS;
pub const WATER_BASE: usize = STAMPS_BASE + STAMPS_WORDS;
pub const WATER_DATA_BASE: usize = WATER_BASE + DIR_WORDS;
pub const TOTAL_WORDS: usize = WATER_DATA_BASE + WATER_WORDS;

pub fn water_end(header: u32) -> usize {
    WATER_DATA_BASE + (header as usize & 255).min(WATER_PAGES) * (WATER_STRIDE / 2)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampKind {
    /// Oriented compressed track rut with transverse tread lug relief.
    Tread = 1,
    /// Soft radial hover-cushion dust / thermal disturbance ring (no tread lugs).
    Hover = 2,
    /// Persistent scorched blast ring and dark carbonized ejecta blanket.
    Blast = 3,
}

#[derive(Clone, Copy, Debug)]
pub struct GroundStamp {
    pub pos: Vec3,
    pub extent: f32,
    pub dir: Vec2,
    pub secondary: f32,
    pub kind: StampKind,
    pub strength: f32,
    pub serial: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChassisClass {
    None,
    Tracked,
    Hover,
}

#[derive(Clone, Copy, Debug, Default)]
struct UnitCursor {
    seeded: bool,
    kind: Option<RangeUnitKind>,
    left_last: Vec2,
    right_last: Vec2,
    hover_last: Vec2,
    tracks: TrackLoad,
}

#[derive(Clone, Default)]
struct StampScratch {
    pages: PageTable,
    pending: Vec<GroundStamp>,
    cell_lists: Vec<[u16; MAX_CELL_REFS]>,
    cell_counts: Vec<u8>,
}

#[derive(Clone)]
pub struct GroundDetail {
    pub words: Arc<Vec<u32>>,
    words_back: Arc<Vec<u32>>,
    back_stamps_rev: u64,
    back_water_rev: u64,
    pub revision: u64,
    pub stamps_revision: u64,
    pub water_gpu_revision: u64,
    pub active_grid: usize,
    pub active_refs: u32,
    pub active_stamps: u32,
    pub uploaded: Arc<AtomicU64>,
    ring: Vec<GroundStamp>,
    write_cursor: usize,
    total_emitted: u64,
    stamps_dirty: bool,
    scratch: StampScratch,
    water_pages: PageTable,
    water_quantum: u32,
    water_shift: u32,
    water_raw: Vec<u16>,
    water_dilated: Vec<u16>,
    water_active: bool,
    water_revision: u64,
    water_dirty: bool,
    generation: Option<u64>,
    last_tick: Option<u32>,
    last_standalone_impact: (Option<[i32; 3]>, u32),
    units: Vec<UnitCursor>,
    gun_cursor: UnitCursor,
}

impl Default for GroundDetail {
    fn default() -> Self {
        Self {
            words: Arc::new(vec![0u32; TOTAL_WORDS]),
            words_back: Arc::new(vec![0u32; TOTAL_WORDS]),
            back_stamps_rev: 1,
            back_water_rev: 1,
            revision: 1,
            stamps_revision: 1,
            water_gpu_revision: 1,
            active_grid: 0,
            active_refs: 0,
            active_stamps: 0,
            uploaded: Arc::new(AtomicU64::new(0)),
            ring: Vec::with_capacity(MAX_STAMPS),
            write_cursor: 0,
            total_emitted: 0,
            stamps_dirty: false,
            scratch: StampScratch::default(),
            water_pages: PageTable::default(),
            water_quantum: 0,
            water_shift: 1,
            water_raw: Vec::new(),
            water_dilated: Vec::new(),
            water_active: false,
            water_revision: u64::MAX,
            water_dirty: false,
            generation: None,
            last_tick: None,
            last_standalone_impact: (None, 0),
            units: Vec::new(),
            gun_cursor: UnitCursor::default(),
        }
    }
}

/// Estimate contact from this hull, including a changed track or missing armour.
/// The bulk density is the one used by motion. The broad footprint is an
/// optical approximation: no per-link ground forces are written to the sim.
#[derive(Clone, Copy, Debug, Default)]
struct TrackLoad {
    key: (u64, u16, [u8; 3]),
    gauge: f32,
    half_width: f32,
    volume_m3: f32,
}

impl TrackLoad {
    fn sample(&mut self, body: &voxel::unit::UnitBody, scale: f32) {
        let v = &body.vol;
        let key = (body.edit_rev(), body.mm, [v.nx, v.ny, v.nz]);
        if self.key != key {
            self.key = key;
            (self.gauge, self.half_width) = track_footprint_of(body, scale);
            self.volume_m3 = body.volume_mm3() as f32 * 1.0e-9;
        }
    }

    fn response(&self, density: i32, length: f32, speed: f32) -> f32 {
        // Both treads bear on roughly the middle two thirds of the hull.
        let metres = voxel::unit::WORLD_MM as f32 * 0.001;
        let area = (4.0 * self.half_width * 0.66 * length * metres * metres).max(0.01);
        let kpa = 0.00981 * self.volume_m3 * density.max(1) as f32 / area;
        // A soft knee keeps compact machines from printing solid black.
        // Dwell time is a function of speed, never of the render frame rate.
        let speed_ms = speed.abs() * metres;
        let pressure = 0.56 + 0.75 * kpa / (kpa + 78.0);
        let dwell = 1.09 - 0.28 * speed_ms / (speed_ms + 6.5);
        (pressure * dwell).clamp(0.49, 1.21)
    }
}

fn track_footprint_of(body: &voxel::unit::UnitBody, scale: f32) -> (f32, f32) {
    let nz = usize::from(body.vol.nz);
    let mut support = (nz.div_ceil(2)..nz)
        .filter(|&z| body.vol.col(0, z).iter().any(|&bits| bits != 0));
    if let Some(first) = support.next() {
        let end = support.next_back().unwrap_or(first) + 1;
        return (
            (first + end - nz) as f32 * scale * 0.5,
            ((end - first) as f32 * scale * 0.5).clamp(1.6, 7.5),
        );
    }
    let width = (nz as f32 * scale).max(6.0);
    ((width * 0.365).clamp(3.0, 26.0), (width * 0.082).clamp(1.6, 7.5))
}

pub fn classify_chassis(unit: &RangeUnit) -> ChassisClass {
    if !unit.body.legs.is_empty() {
        return ChassisClass::None;
    }
    match unit.kind {
        RangeUnitKind::AegisVortexT1 | RangeUnitKind::EidolonTank | RangeUnitKind::Iris => {
            ChassisClass::Hover
        }
        RangeUnitKind::Tank
        | RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::Crawler
        | RangeUnitKind::LightningTank
        | RangeUnitKind::EclipseT1
        | RangeUnitKind::BehemothT3
        | RangeUnitKind::NimbusT4
        | RangeUnitKind::Meridian
        | RangeUnitKind::Fumarole => ChassisClass::Tracked,
        _ => ChassisClass::None,
    }
}

fn surface_track_receptivity(mat: u16) -> f32 {
    // probe_ground_surface returns a physical range-materials.ron ID.
    // The four-bit rendering codes for damaged metal and ore do not apply.
    match mat {
        1 | 7 | 10 => 1.0, // loose soil, grass and dry sand
        8 => 0.86,         // compacted dirt road
        5 => 0.35,         // timber
        2 | 12 => 0.24,    // concrete and vitrified sand
        6 | 17..=19 => 0.22, // bedrock and freshly exposed ore
        3 => 0.08,         // steel
        _ => 0.0,
    }
}

fn probe_ground_surface(
    world: &voxel::World,
    wx: f32,
    wy: f32,
    wz: f32,
    max_drop: i32,
    max_climb: i32,
) -> Option<(f32, u16)> {
    let ix = wx.floor() as i32;
    let iz = wz.floor() as i32;
    if ix < 0 || iz < 0 || ix >= world.nx as i32 || iz >= world.nz as i32 {
        return None;
    }
    let base_y = wy.floor() as i32;
    let top_y = (base_y + max_climb).min(world.ny as i32 - 2);
    let bot_y = (base_y - max_drop).max(0);
    for y in (bot_y..=top_y).rev() {
        let m = sim_core::blast::material(world, [ix, y, iz]);
        if m != 0 && m != 4 && m != 15 {
            let above = sim_core::blast::material(world, [ix, y + 1, iz]);
            if above == 0 || above == 4 || above == 15 {
                return Some(((y + 1) as f32, m));
            }
        }
    }
    None
}

impl GroundDetail {
    /// Lightweight clone for `ExtractResource` that shares the immutable `Arc<Vec<u32>>`
    /// with zero allocation or copying on render frames.
    pub fn extract_snapshot(&self) -> Self {
        Self {
            words: self.words.clone(),
            words_back: Arc::new(Vec::new()),
            back_stamps_rev: 0,
            back_water_rev: 0,
            revision: self.revision,
            stamps_revision: self.stamps_revision,
            water_gpu_revision: self.water_gpu_revision,
            active_grid: self.active_grid,
            active_refs: self.active_refs,
            active_stamps: self.active_stamps,
            uploaded: self.uploaded.clone(),
            ring: Vec::new(),
            write_cursor: 0,
            total_emitted: 0,
            stamps_dirty: false,
            scratch: StampScratch::default(),
            water_pages: PageTable::default(),
            water_quantum: self.water_quantum,
            water_shift: self.water_shift,
            water_raw: Vec::new(),
            water_dilated: Vec::new(),
            water_active: self.water_active,
            water_revision: self.water_revision,
            water_dirty: false,
            generation: self.generation,
            last_tick: self.last_tick,
            last_standalone_impact: self.last_standalone_impact,
            units: Vec::new(),
            gun_cursor: UnitCursor::default(),
        }
    }

    pub fn clear(&mut self) {
        self.ring.clear();
        self.write_cursor = 0;
        self.total_emitted = 0;
        self.stamps_dirty = true;
        self.water_raw.clear();
        self.water_dilated.clear();
        self.water_pages.reset();
        self.water_active = false;
        self.water_revision = u64::MAX;
        self.water_dirty = true;
        self.last_tick = None;
        self.last_standalone_impact = (None, 0);
        self.units.clear();
        self.gun_cursor = UnitCursor::default();
    }

    pub fn stamp_count(&self) -> usize {
        self.ring.len()
    }

    pub fn stamps(&self) -> &[GroundStamp] {
        &self.ring
    }

    pub fn water_active(&self) -> bool {
        self.water_active
    }

    pub fn push_stamp(&mut self, mut stamp: GroundStamp) {
        stamp.strength = stamp.strength.clamp(0.02, 0.96);
        let len_sq = stamp.dir.length_squared();
        stamp.dir = if len_sq > 1e-8 {
            stamp.dir / len_sq.sqrt()
        } else {
            Vec2::X
        };
        self.total_emitted = self.total_emitted.wrapping_add(1);
        stamp.serial = self.total_emitted;
        if self.ring.len() < MAX_STAMPS {
            self.ring.push(stamp);
            self.write_cursor = self.ring.len() % MAX_STAMPS;
        } else {
            self.ring[self.write_cursor] = stamp;
            self.write_cursor = (self.write_cursor + 1) % MAX_STAMPS;
        }
        self.stamps_dirty = true;
    }

    /// Reference CPU evaluator matching `sample_ground_stamps` height and normal
    /// gating in `gas_draw.wgsl` (verified directly by unit tests).
    pub fn evaluate_darkening_at(&self, pos: Vec3, normal: Vec3) -> f32 {
        let n_gate = smoothstep(0.68, 0.82, normal.y);
        if n_gate <= 0.0 || self.ring.is_empty() {
            return 0.0;
        }
        let mut darkening = 0.0f32;
        for stamp in &self.ring {
            let eff_strength = self.effective_strength(stamp);
            if eff_strength <= 0.001 {
                continue;
            }
            let dy = (pos.y - stamp.pos.y).abs();
            match stamp.kind {
                StampKind::Tread => {
                    let h_gate = 1.0 - smoothstep(0.25, 0.85, dy);
                    if h_gate <= 0.0 {
                        continue;
                    }
                    let d = Vec2::new(pos.x - stamp.pos.x, pos.z - stamp.pos.z);
                    let along = d.dot(stamp.dir).abs();
                    let perp = Vec2::new(-stamp.dir.y, stamp.dir.x);
                    let across = d.dot(perp).abs();
                    if along > stamp.extent + 0.8 || across > stamp.secondary * 1.35 {
                        continue;
                    }
                    let w_long = 1.0 - smoothstep(stamp.extent * 0.72, stamp.extent + 0.6, along);
                    let w_lat = 1.0 - smoothstep(stamp.secondary * 0.70, stamp.secondary * 1.08, across);
                    darkening = darkening.max(eff_strength * h_gate * n_gate * w_long * w_lat * 0.34);
                }
                StampKind::Hover => {
                    let h_gate = 1.0 - smoothstep(0.25, 0.85, dy);
                    if h_gate <= 0.0 {
                        continue;
                    }
                    let r = Vec2::new(pos.x - stamp.pos.x, pos.z - stamp.pos.z).length();
                    if r > stamp.extent {
                        continue;
                    }
                    let ring = smoothstep(0.0, stamp.secondary.max(0.5), r)
                        * (1.0 - smoothstep(stamp.extent * 0.55, stamp.extent, r));
                    darkening = darkening.max(eff_strength * h_gate * n_gate * (0.10 + 0.14 * ring));
                }
                StampKind::Blast => {
                    let h_gate = 1.0 - smoothstep(2.2, 4.8, dy);
                    if h_gate <= 0.0 {
                        continue;
                    }
                    let r = Vec2::new(pos.x - stamp.pos.x, pos.z - stamp.pos.z).length();
                    if r > stamp.extent {
                        continue;
                    }
                    let rim = smoothstep(stamp.secondary * 0.45, stamp.secondary * 1.05, r)
                        * (1.0 - smoothstep(stamp.secondary * 1.15, stamp.extent, r));
                    darkening = darkening.max(eff_strength * h_gate * n_gate * rim * 0.52);
                }
            }
        }
        darkening.clamp(0.0, 0.75)
    }

    fn effective_strength(&self, stamp: &GroundStamp) -> f32 {
        effective_strength_of(self.total_emitted, stamp)
    }

    /// Observe authoritative `BlastRange` state once per simulation tick.
    /// Freezes cleanly when paused (`sim.tick` unchanged).
    pub fn observe_sim(&mut self, sim: &BlastRange, generation: u64) {
        if self.generation != Some(generation) {
            self.clear();
            self.generation = Some(generation);
        }
        self.update_water_shoreline(&sim.water);

        if self.last_tick == Some(sim.tick) {
            self.flush_words_if_dirty();
            return;
        }
        let first_observation = self.last_tick.is_none();
        self.last_tick = Some(sim.tick);

        if self.units.len() < sim.units.len() {
            self.units.resize(sim.units.len(), UnitCursor::default());
        } else if self.units.len() > sim.units.len() {
            self.units.truncate(sim.units.len());
        }

        let mut pending = std::mem::take(&mut self.scratch.pending);
        for (id, unit) in sim.units.iter().enumerate() {
            Self::observe_unit(&sim.world, unit, &mut self.units[id], &mut pending);
        }
        if !sim.battle_mode() {
            Self::observe_unit(&sim.world, &sim.gun, &mut self.gun_cursor, &mut pending);
        }

        // Planted charges have no weapon actor. Use the same one-step
        // signal as the plume; unlike a saved global hit it cannot repeat
        // on the next step. This also covers a capture that starts at t+1.
        if let Some((event, config)) = super::impact::charge_this_tick(sim) {
            if let Some(stamp) = Self::charge_stamp(&sim.world, &event, config.gas_source_radius) {
                pending.push(stamp);
            }
        }
        if !first_observation {
            if sim.battle_mode() {
                for impact in &sim.battle.impacts {
                    if let Some(stamp) = Self::blast_stamp_for_battle(&sim.world, impact) {
                        pending.push(stamp);
                    }
                }
            } else if (sim.impact, sim.impact_tick) != self.last_standalone_impact {
                if let Some(at) = sim.impact {
                    if sim.config.delivery != Delivery::Kinetic {
                        let radius = (sim.config.gas_source_radius as f32).clamp(10.0, 48.0);
                        if let Some(stamp) =
                            Self::make_blast_stamp(&sim.world, at, radius * 0.36, radius * 1.18, 0.85, 0.0)
                        {
                            pending.push(stamp);
                        }
                    }
                }
            }
        }
        self.last_standalone_impact = (sim.impact, sim.impact_tick);

        for stamp in pending.drain(..) {
            self.push_stamp(stamp);
        }
        self.scratch.pending = pending;
        self.flush_words_if_dirty();
    }

    fn observe_unit(
        world: &voxel::World,
        unit: &RangeUnit,
        cursor: &mut UnitCursor,
        out: &mut Vec<GroundStamp>,
    ) {
        if cursor.kind != Some(unit.kind) || !unit.status.alive {
            *cursor = UnitCursor {
                kind: Some(unit.kind),
                ..UnitCursor::default()
            };
            if !unit.status.alive {
                return;
            }
        }
        let chassis = classify_chassis(unit);
        if chassis == ChassisClass::None {
            return;
        }
        let scale = unit.body.mm as f32 / voxel::unit::WORLD_MM as f32;
        let world_len = (unit.body.vol.nx as f32 * scale).max(6.0);
        let world_wid = (unit.body.vol.nz as f32 * scale).max(6.0);
        let pos = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
        let yaw = crate::yaw_of(unit.motion.drive.head);
        let forward = Vec2::new(yaw.cos(), -yaw.sin());
        let right = Vec2::new(yaw.sin(), yaw.cos());

        match chassis {
            ChassisClass::Tracked => {
                if !unit.motion.hull.grounded() {
                    cursor.seeded = false;
                    return;
                }
                cursor.tracks.sample(&unit.body, scale);
                let half_gauge = cursor.tracks.gauge;
                let rut_half_w = cursor.tracks.half_width;
                let pressure = cursor.tracks.response(
                    unit.motion.chassis.density,
                    world_len,
                    unit.motion.drive.vel.to_f64_lossy() as f32,
                );
                let step_dist = (rut_half_w * 0.92).clamp(1.8, 3.4);
                let center_xz = Vec2::new(pos.x, pos.z);
                let left_xz = center_xz - right * half_gauge;
                let right_xz = center_xz + right * half_gauge;

                if !cursor.seeded {
                    cursor.seeded = true;
                    cursor.left_last = left_xz;
                    cursor.right_last = right_xz;
                    let pad_half_len = (world_len * 0.33).clamp(4.0, 22.0);
                    for side_xz in [left_xz, right_xz] {
                        if let Some((gy, mat)) =
                            probe_ground_surface(world, side_xz.x, pos.y, side_xz.y, 7, 3)
                        {
                            let rec = surface_track_receptivity(mat);
                            if rec > 0.0 {
                                out.push(GroundStamp {
                                    pos: Vec3::new(side_xz.x, gy, side_xz.y),
                                    extent: pad_half_len,
                                    dir: forward,
                                    secondary: rut_half_w,
                                    kind: StampKind::Tread,
                                    strength: 0.56 * rec * pressure,
                                    serial: 0,
                                });
                            }
                        }
                    }
                    return;
                }

                // Teleport guard: re-seed without stretching a giant segment across the map.
                if (left_xz - cursor.left_last).length_squared() > 64.0 * 64.0
                    || (right_xz - cursor.right_last).length_squared() > 64.0 * 64.0
                {
                    cursor.left_last = left_xz;
                    cursor.right_last = right_xz;
                    return;
                }

                for (cur_xz, last_xz) in [
                    (left_xz, &mut cursor.left_last),
                    (right_xz, &mut cursor.right_last),
                ] {
                    let delta = cur_xz - *last_xz;
                    let dist = delta.length();
                    if dist >= step_dist {
                        let mid = (*last_xz + cur_xz) * 0.5;
                        let seg_dir = delta / dist;
                        *last_xz = cur_xz;
                        if let Some((gy, mat)) =
                            probe_ground_surface(world, mid.x, pos.y, mid.y, 7, 3)
                        {
                            let rec = surface_track_receptivity(mat);
                            if rec > 0.0 {
                                out.push(GroundStamp {
                                    pos: Vec3::new(mid.x, gy, mid.y),
                                    extent: (dist * 0.66).max(rut_half_w * 0.75),
                                    dir: seg_dir,
                                    secondary: rut_half_w,
                                    kind: StampKind::Tread,
                                    strength: 0.78 * rec * pressure,
                                    serial: 0,
                                });
                            }
                        }
                    }
                }
            }
            ChassisClass::Hover => {
                let outer_r = (world_wid * 0.48).clamp(5.0, 18.0);
                let inner_r = outer_r * 0.34;
                let center_xz = Vec2::new(pos.x, pos.z);
                if !cursor.seeded {
                    cursor.seeded = true;
                    cursor.hover_last = center_xz;
                    if let Some((gy, mat)) =
                        probe_ground_surface(world, center_xz.x, pos.y, center_xz.y, 16, 2)
                    {
                        let rec = surface_track_receptivity(mat);
                        if rec > 0.0 {
                            out.push(GroundStamp {
                                pos: Vec3::new(center_xz.x, gy, center_xz.y),
                                extent: outer_r,
                                dir: forward,
                                secondary: inner_r,
                                kind: StampKind::Hover,
                                strength: 0.44 * rec,
                                serial: 0,
                            });
                        }
                    }
                    return;
                }
                let delta = center_xz - cursor.hover_last;
                let dist = delta.length();
                if dist > 64.0 {
                    cursor.hover_last = center_xz;
                    return;
                }
                if dist >= (outer_r * 0.45).clamp(2.6, 6.0) {
                    cursor.hover_last = center_xz;
                    if let Some((gy, mat)) =
                        probe_ground_surface(world, center_xz.x, pos.y, center_xz.y, 16, 2)
                    {
                        let rec = surface_track_receptivity(mat);
                        if rec > 0.0 {
                            out.push(GroundStamp {
                                pos: Vec3::new(center_xz.x, gy, center_xz.y),
                                extent: outer_r,
                                dir: delta / dist,
                                secondary: inner_r,
                                kind: StampKind::Hover,
                                strength: 0.52 * rec,
                                serial: 0,
                            });
                        }
                    }
                }
            }
            ChassisClass::None => {}
        }
    }

    fn charge_stamp(
        world: &voxel::World,
        impact: &sim_core::blast::battle::Impact,
        source_radius: i32,
    ) -> Option<GroundStamp> {
        use sim_core::blast::battle::Weapon;
        if impact.weapon != Weapon::Blast {
            return Self::blast_stamp_for_battle(world, impact);
        }
        // Gas radius follows the cube root of the actual charge power.
        // Leave the soot only on dry surfaces within reach of the event.
        let scale = (source_radius as f32 / 32.0).clamp(0.55, 2.0);
        Self::make_blast_stamp(world, impact.at, 7.5 * scale, 26.0 * scale, 0.86, 0.0)
    }

    fn blast_stamp_for_battle(
        world: &voxel::World,
        impact: &sim_core::blast::battle::Impact,
    ) -> Option<GroundStamp> {
        use sim_core::blast::battle::Weapon;
        let (inner_r, outer_r, strength, weapon_tag) = match impact.weapon {
            Weapon::Siege => (11.5, 38.0, 0.92, 0.0),
            Weapon::Nuclear => (24.0, 68.0, 0.95, 0.0),
            Weapon::Blast => (7.5, 26.0, 0.86, 0.0),
            Weapon::Annihilation => (8.5, 28.0, 0.78, 2.0),
            Weapon::Energy => (4.5, 16.5, 0.52, 1.0),
            Weapon::Kinetic | Weapon::Canister => (2.2, 9.5, 0.46, 0.0),
            _ => return None,
        };
        Self::make_blast_stamp(world, impact.at, inner_r, outer_r, strength, weapon_tag)
    }

    fn make_blast_stamp(
        world: &voxel::World,
        at: [i32; 3],
        inner_r: f32,
        outer_r: f32,
        strength: f32,
        weapon_tag: f32,
    ) -> Option<GroundStamp> {
        let cx = at[0] as f32 + 0.5;
        let cy = at[1] as f32;
        let cz = at[2] as f32 + 0.5;
        // Sample surviving ground rim around the crater radius so already-excavated
        // crater centers do not pull the stamp down to the pit floor.
        let probe_r = (inner_r * 1.35 + 2.5).min(outer_r * 0.82);
        let mut best_y: Option<f32> = None;
        for (ox, oz) in [
            (probe_r, 0.0),
            (-probe_r, 0.0),
            (0.0, probe_r),
            (0.0, -probe_r),
            (0.0, 0.0),
        ] {
            if let Some((gy, _)) = probe_ground_surface(world, cx + ox, cy + 4.0, cz + oz, 18, 6) {
                if (gy - cy).abs() <= 14.0 {
                    best_y = Some(best_y.map_or(gy, |prev| prev.max(gy)));
                }
            }
        }
        let rim_y = best_y?;
        // Unit vectors survive push_stamp normalization without losing the weapon tag.
        Some(GroundStamp {
            pos: Vec3::new(cx, rim_y, cz),
            extent: outer_r,
            dir: if weapon_tag > 0.5 { Vec2::Y } else { Vec2::X },
            secondary: inner_r,
            kind: StampKind::Blast,
            strength,
            serial: 0,
        })
    }

    /// Track the top of each active water column, including the halo used by
    /// the wet bank. A second basin across the map costs only its own pages.
    pub fn update_water_shoreline(&mut self, water: &Water) {
        let rev = water.revision();
        if self.water_revision == rev { return; }
        self.water_revision = rev;
        self.water_dirty = true;
        self.water_shift = 1;
        let side = sim_core::blast::water::MESH_SIDE;
        let mut max_top;
        loop {
            self.water_pages.reset();
            max_top = 0;
            let pad = (shore_radius(self.water_shift) + 1) << self.water_shift;
            if water.chunks().all(|(chunk, _)| {
                max_top = max_top.max((chunk[1] + 1) * side);
                let lo = [chunk[0], chunk[2]].map(|v| (v * side).saturating_sub(pad));
                let hi = [chunk[0], chunk[2]].map(|v| (v + 1) * side - 1 + pad);
                self.water_pages.reserve(lo, hi, self.water_shift + WATER_LOG, WATER_PAGES)
            }) { break; }
            self.water_shift += 1;
            // 8 x 8 pages at shift 5 cover the entire largest legal map.
            debug_assert!(self.water_shift <= 5);
        }
        let len = self.water_pages.used * WATER_STRIDE;
        self.water_raw.resize(len, 0);
        self.water_raw.fill(0);
        self.water_dilated.resize(len, 0);
        self.water_dilated.fill(0);
        self.water_active = false;
        if len == 0 { return; }
        let cap_f32 = water.tuning.units_per_voxel.max(1) as f32;
        // Preserve the usual Q4 precision and avoid clipping above 4096 dm.
        self.water_quantum = max_top.ilog2().saturating_sub(11);
        let scale = 16.0 / (1 << self.water_quantum) as f32;
        for (chunk, _) in water.chunks() {
            let Some((lo, hi, cells)) = water.chunk_cells(chunk) else {
                continue;
            };
            let origin = chunk.map(|v| v * side);
            for lz in lo[2]..=hi[2] {
                let gz = (origin[2] + u32::from(lz)) >> self.water_shift;
                for lx in lo[0]..=hi[0] {
                    let gx = (origin[0] + u32::from(lx)) >> self.water_shift;
                    let col_base = (usize::from(lx) << 6) | (usize::from(lz) << 3);
                    for ly in (lo[1]..=hi[1]).rev() {
                        let amt = cells[col_base | usize::from(ly)];
                        if amt == 0 { continue; }
                        let Some(i) = self.water_pages.address(gx, gz, WATER_LOG) else { break; };
                        let y = (origin[1] + u32::from(ly)) as f32;
                        let h = (amt as f32 / cap_f32).clamp(0.05, 1.0);
                        let top = ((y + h) * scale).round().clamp(1.0, 65535.0) as u16;
                        self.water_raw[i] = self.water_raw[i].max(top);
                        self.water_active = true;
                        break;
                    }
                }
            }
        }
        if self.water_active {
            self.extend_banks();
        }
    }

    /// Splat a 40 cm fringe at either fine scale. Interior rows are contiguous
    /// in memory. Use the directory only when crossing a page boundary.
    fn extend_banks(&mut self) {
        const SIDE: u32 = 1 << WATER_LOG;
        let radius = shore_radius(self.water_shift);
        let edge = (WORLD_SIDE >> self.water_shift) - 1;
        for (id, &slot) in self.water_pages.slots.iter().enumerate() {
            if slot == 0 { continue; }
            let start = (slot as usize - 1) * WATER_STRIDE;
            let x0 = (id % DIR_SIDE) as u32 * SIDE;
            let z0 = (id / DIR_SIDE) as u32 * SIDE;
            let raw = &self.water_raw[start..start + WATER_STRIDE];
            for (i, &h) in raw.iter().enumerate() {
                if h == 0 { continue; }
                let x = x0 + i as u32 % SIDE;
                let z = z0 + i as u32 / SIDE;
                let lo = x.saturating_sub(radius);
                let hi = (x + radius).min(edge);
                for row in z.saturating_sub(radius)..=(z + radius).min(edge) {
                    let mut a = lo;
                    while a <= hi {
                        let b = hi.min(a | (SIDE - 1));
                        if let Some(first) = self.water_pages.address(a, row, WATER_LOG) {
                            for target in &mut self.water_dilated[first..=first + (b - a) as usize] {
                                *target = (*target).max(h);
                            }
                        }
                        a = b + 1;
                    }
                }
            }
        }
    }

    pub fn flush_words_if_dirty(&mut self) {
        if !self.stamps_dirty && !self.water_dirty {
            return;
        }
        let total_emitted = self.total_emitted;
        if Arc::strong_count(&self.words) > 1
            && Arc::strong_count(&self.words_back) == 1
            && self.words_back.len() == TOTAL_WORDS
        {
            let front_s = self.stamps_revision;
            let front_w = self.water_gpu_revision;
            let need_sync_stamps = !self.stamps_dirty && self.back_stamps_rev != front_s;
            let need_sync_water = !self.water_dirty && self.back_water_rev != front_w;
            let prev = &*self.words;
            let back = Arc::make_mut(&mut self.words_back);
            back[..HEADER_WORDS].copy_from_slice(&prev[..HEADER_WORDS]);
            if need_sync_stamps {
                let grid_end = GRID_BASE + self.active_grid;
                back[STAMP_DIR_BASE..grid_end].copy_from_slice(&prev[STAMP_DIR_BASE..grid_end]);
                let refs_end = REFS_BASE + self.active_refs as usize;
                back[REFS_BASE..refs_end].copy_from_slice(&prev[REFS_BASE..refs_end]);
                let stamps_end = STAMPS_BASE + (self.active_stamps as usize) * 8;
                back[STAMPS_BASE..stamps_end].copy_from_slice(&prev[STAMPS_BASE..stamps_end]);
            }
            if need_sync_water {
                let end = water_end(prev[1]);
                back[WATER_BASE..end].copy_from_slice(&prev[WATER_BASE..end]);
            }
            std::mem::swap(&mut self.words, &mut self.words_back);
            self.back_stamps_rev = front_s;
            self.back_water_rev = front_w;
        }
        let buf = Arc::make_mut(&mut self.words);
        if buf.len() != TOTAL_WORDS {
            buf.resize(TOTAL_WORDS, 0);
        }

        if self.stamps_dirty {
            self.stamps_dirty = false;
            let count = self.ring.len();
            for (idx, stamp) in self.ring.iter().enumerate() {
                let eff = effective_strength_of(total_emitted, stamp);
                let encoded_kind = (stamp.kind as u32 as f32) + eff;
                let base = STAMPS_BASE + idx * 8;
                buf[base] = stamp.pos.x.to_bits();
                buf[base + 1] = stamp.pos.y.to_bits();
                buf[base + 2] = stamp.pos.z.to_bits();
                buf[base + 3] = stamp.extent.to_bits();
                buf[base + 4] = stamp.dir.x.to_bits();
                buf[base + 5] = stamp.dir.y.to_bits();
                buf[base + 6] = stamp.secondary.to_bits();
                buf[base + 7] = encoded_kind.to_bits();
            }

            let StampScratch { pages, cell_lists, cell_counts, .. } = &mut self.scratch;
            let mut shift = 4;
            loop {
                pages.reset();
                if self.ring.iter().all(|s| {
                    let (lo, hi) = stamp_bounds(s);
                    effective_strength_of(total_emitted, s) <= 0.001
                        || pages.reserve(lo, hi, shift + STAMP_LOG, STAMP_PAGES)
                }) { break; }
                shift += 1;
                // At the coarsest scale 32 x 32 pages suffice for any layout.
                debug_assert!(shift <= 6);
            }
            buf[4] = shift;
            buf[STAMP_DIR_BASE..GRID_BASE].copy_from_slice(&pages.slots);
            self.active_grid = pages.used << (2 * STAMP_LOG);
            cell_lists.resize(self.active_grid, [0; MAX_CELL_REFS]);
            cell_counts.resize(self.active_grid, 0);
            cell_counts.fill(0);

            // Walk newest first on both sides of the wrap.
            for idx in (0..self.write_cursor).rev().chain((self.write_cursor..count).rev()) {
                let s = &self.ring[idx];
                if effective_strength_of(total_emitted, s) <= 0.001 { continue; }
                let ([x0, z0], [x1, z1]) = stamp_bounds(s);
                for z in (z0 >> shift)..=(z1 >> shift) {
                    for x in (x0 >> shift)..=(x1 >> shift) {
                        let cell = pages.address(x, z, STAMP_LOG).expect("reserved stamp page");
                        let c = usize::from(cell_counts[cell]);
                        if c < MAX_CELL_REFS {
                            cell_lists[cell][c] = idx as u16;
                            cell_counts[cell] = (c + 1) as u8;
                        }
                    }
                }
            }

            // Even under full-map pressure every occupied cell retains its newest stamp.
            let quota = stamp_quota(cell_counts);
            let mut ref_cursor = 0usize;
            for cell in 0..self.active_grid {
                let c = usize::from(cell_counts[cell]);
                if c == 0 {
                    buf[GRID_BASE + cell] = 0;
                    continue;
                }
                let take = c.min(quota);
                buf[GRID_BASE + cell] = ((ref_cursor as u32) << 8) | (take as u32);
                for item in &cell_lists[cell][..take] {
                    buf[REFS_BASE + ref_cursor] = u32::from(*item);
                    ref_cursor += 1;
                }
            }
            buf[0] = count as u32;
            self.active_refs = ref_cursor as u32;
            self.active_stamps = count as u32;
            self.stamps_revision = self.stamps_revision.wrapping_add(1);
        }

        if self.water_dirty {
            self.water_dirty = false;
            buf[1] = 0;
            buf[3] = 0;
            buf[WATER_BASE..WATER_DATA_BASE].copy_from_slice(&self.water_pages.slots);
            if self.water_active {
                buf[1] = self.water_pages.used as u32 | (self.water_quantum << 8);
                buf[3] = (1.0 / (1u32 << self.water_shift) as f32).to_bits();
                for (i, pair) in self.water_dilated.chunks_exact(2).enumerate() {
                    buf[WATER_DATA_BASE + i] = u32::from(pair[0]) | (u32::from(pair[1]) << 16);
                }
            }
            self.water_gpu_revision = self.water_gpu_revision.wrapping_add(1);
        }

        self.revision = self.revision.wrapping_add(1);
        buf[2] = self.revision as u32;
    }
}

#[inline]
fn effective_strength_of(total_emitted: u64, stamp: &GroundStamp) -> f32 {
    let age_slots = total_emitted.saturating_sub(stamp.serial);
    if age_slots >= MAX_STAMPS as u64 {
        return 0.0;
    }
    let fade_start = (MAX_STAMPS - 256) as u64;
    let ring_fade = if age_slots <= fade_start {
        1.0
    } else {
        1.0 - (age_slots - fade_start) as f32 / 256.0
    };
    (stamp.strength * ring_fade).clamp(0.0, 0.96)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_ring_buffer_is_strictly_bounded_and_fades_oldest_entries() {
        let mut detail = GroundDetail::default();
        for i in 0..(MAX_STAMPS + 500) {
            detail.push_stamp(GroundStamp {
                pos: Vec3::new((i % 64) as f32 * 4.0, 16.0, (i / 64) as f32 * 4.0),
                extent: 2.5,
                dir: Vec2::X,
                secondary: 2.0,
                kind: StampKind::Tread,
                strength: 0.8,
                serial: 0,
            });
        }
        detail.flush_words_if_dirty();
        assert_eq!(detail.stamp_count(), MAX_STAMPS);
        assert_eq!(detail.words.len(), TOTAL_WORDS);
        assert_eq!(detail.words[0], MAX_STAMPS as u32);
        let newest = detail
            .stamps()
            .iter()
            .max_by_key(|s| s.serial)
            .expect("newest");
        let oldest = detail
            .stamps()
            .iter()
            .min_by_key(|s| s.serial)
            .expect("oldest");
        assert!(detail.effective_strength(newest) > 0.75);
        assert!(detail.effective_strength(oldest) < 0.05);
    }

    #[test]
    fn stamp_height_and_normal_gates_prevent_wall_bridge_and_crater_floor_bleed() {
        let mut detail = GroundDetail::default();
        detail.push_stamp(GroundStamp {
            pos: Vec3::new(100.0, 16.0, 200.0),
            extent: 4.0,
            dir: Vec2::X,
            secondary: 2.5,
            kind: StampKind::Tread,
            strength: 0.85,
            serial: 0,
        });
        detail.flush_words_if_dirty();

        // On flat ground at y = 16.0 -> clearly visible darkening.
        let on_ground = detail.evaluate_darkening_at(Vec3::new(100.0, 16.0, 200.0), Vec3::Y);
        assert!(on_ground > 0.20, "expected track darkening, got {on_ground}");

        // On a vertical wall (normal.y = 0.0) at the exact same position -> zero bleed.
        let on_wall = detail.evaluate_darkening_at(Vec3::new(100.0, 16.0, 200.0), Vec3::X);
        assert_eq!(on_wall, 0.0);

        // On an overhead bridge at y = 28.0 -> zero bleed.
        let on_bridge = detail.evaluate_darkening_at(Vec3::new(100.0, 28.0, 200.0), Vec3::Y);
        assert_eq!(on_bridge, 0.0);

        // After a crater excavates the ground down to y = 11.0 -> automatically invalidated!
        let excavated = detail.evaluate_darkening_at(Vec3::new(100.0, 15.0, 200.0), Vec3::Y);
        assert_eq!(excavated, 0.0);
    }

    #[test]
    fn hover_and_tracked_units_freeze_cleanly_on_pause_and_emit_by_distance() {
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../data/explosion.ron"
        ))
        .expect("explosion config");
        let mut sim = BlastRange::new(cfg);
        sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::EclipseT1, [170, 16, 336]),
            RangeUnit::of_kind(RangeUnitKind::AegisVortexT1, [210, 18, 336]),
        ];
        // BlastRange::new defaults to standalone range mode (`battle_mode() == false`),
        // which also observes `sim.gun` (`Artillery`, tracked -> 2 track pads).
        let mut detail = GroundDetail::default();
        detail.observe_sim(&sim, 1);
        let storage = |d: &GroundDetail| (d.scratch.cell_lists.as_ptr(), d.scratch.cell_counts.as_ptr());
        let allocated = storage(&detail);
        assert_eq!(detail.extract_snapshot().scratch.cell_lists.capacity(), 0);
        let initial_count = detail.stamp_count();
        let initial_rev = detail.revision;
        let paused_words = detail.words.clone();
        // Tracked unit (2 pads) + sim.gun (2 pads) + hover unit (1 hover ring) = 5 stamps.
        assert_eq!(initial_count, 5);
        assert!(detail.stamps().iter().any(|s| s.kind == StampKind::Hover));
        assert_eq!(
            detail.stamps().iter().filter(|s| s.kind == StampKind::Tread).count(),
            4
        );

        // Paused frames (identical sim.tick) must emit zero stamps and not bump revision.
        for _ in 0..10 {
            detail.observe_sim(&sim, 1);
        }
        assert_eq!(detail.stamp_count(), initial_count);
        assert_eq!(detail.revision, initial_rev);
        assert!(Arc::ptr_eq(&paused_words, &detail.words));

        // Advance tick and move both units forward by 6 world units -> new stamps emitted!
        sim.tick += 1;
        let head0 = sim.units[0].motion.drive.head;
        sim.units[0].motion.pos[0] = fx::Fx::from_int(176);
        sim.units[0].update_pose(head0);
        let head1 = sim.units[1].motion.drive.head;
        sim.units[1].motion.pos[0] = fx::Fx::from_int(216);
        sim.units[1].update_pose(head1);
        detail.observe_sim(&sim, 1);
        assert!(detail.stamp_count() > initial_count);
        assert!(detail.revision > initial_rev);
        assert_eq!(storage(&detail), allocated);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn track_pressure_uses_physical_sand_and_ore_ids_before_packing() {
        let rec = surface_track_receptivity;
        assert_eq!(rec(10), rec(1));
        assert!(rec(10) > rec(8) && rec(8) > rec(12) && rec(12) > rec(3));
        for ore in 17..=19 {
            assert_eq!(rec(ore), rec(6));
            assert!(rec(ore) > 0.0 && rec(ore) < rec(8));
        }
        for absent in [0, 4, 9, 11, 13, 14, 15, 16] {
            assert_eq!(rec(absent), 0.0);
        }
    }

    #[test]
    fn tread_response_follows_pressure_and_speed_in_physical_units() {
        let shoe = TrackLoad { volume_m3: 25.0, half_width: 4.0, ..Default::default() };
        let wide = TrackLoad { half_width: 7.0, ..shoe };
        let middle = shoe.response(2400, 62., 32.);
        assert!(middle > wide.response(2400, 62., 32.));
        assert!(middle > shoe.response(1200, 62., 32.));
        assert!(middle > shoe.response(2400, 62., 125.));
        assert!(middle < shoe.response(2400, 62., 0.));
        assert_eq!(middle, shoe.response(2400, 62., -32.));
        assert!(shoe.response(i32::MAX, 1., 0.) * 0.78 < 0.96);
    }

    #[test]
    fn tread_load_is_invalidated_by_hull_damage_and_grid_replacement() {
        use voxel::unit::{Part, UnitBody};
        let mut b = UnitBody::new(8, 8, 8, 2);
        b.mm = 100;
        b.set(0, 0, 5, Part::Armour);
        b.set(0, 0, 7, Part::Armour);
        let mut load = TrackLoad::default();
        load.sample(&b, 1.);
        let first = load.volume_m3;
        let gauge = load.gauge;
        assert!(first > 0.);
        assert!(b.remove(0, 0, 7));
        load.sample(&b, 1.);
        assert!(load.volume_m3 < first && load.gauge < gauge);
        let missing = load.volume_m3;
        b.mm = 200;
        load.sample(&b, 2.);
        assert_eq!(load.volume_m3, 8.0 * missing);
    }

    #[test]
    fn ground_detail_tracks_use_whole_support_cells() {
        for (kind, expected) in [
            (RangeUnitKind::BehemothT3, (23.0, 7.0)),
            (RangeUnitKind::NimbusT4, (22.0, 7.0)),
            (RangeUnitKind::EclipseT1, (14.0, 4.0)),
        ] {
            let unit = RangeUnit::of_kind(kind, [170, 16, 336]);
            let scale = unit.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            assert_eq!(track_footprint_of(&unit.body, scale), expected, "{kind:?}");
        }
    }

    // Decode the uploaded bytes independently of the CPU allocation helpers.
    fn water_at(w: &[u32], x: usize, z: usize) -> f32 {
        if w[3] == 0 { return 0.0; }
        let [x, z] = [x, z].map(|v| (v as f32 * f32::from_bits(w[3])) as usize);
        let slot = w[WATER_BASE + x / 64 + (z / 64) * 128] as usize;
        if slot == 0 { return 0.0; }
        let i = (slot - 1) * 4096 + x % 64 + (z % 64) * 64;
        let h = w[WATER_DATA_BASE + i / 2] >> ((i % 2) * 16);
        (h & 65535) as f32 * (1 << (w[1] >> 8)) as f32 / 16.0
    }

    fn refs_at(w: &[u32], x: usize, z: usize) -> &[u32] {
        let [x, z] = [x, z].map(|v| v >> w[4]);
        let slot = w[STAMP_DIR_BASE + x / 8 + (z / 8) * 128] as usize;
        if slot == 0 { return &[]; }
        let i = (slot - 1) * 64 + x % 8 + (z % 8) * 8;
        let word = w[GRID_BASE + i] as usize;
        let begin = REFS_BASE + (word >> 8);
        &w[begin..begin + (word & 255)]
    }

    fn track(x: f32, z: f32) -> GroundStamp {
        GroundStamp {
            pos: Vec3::new(x, 16.0, z), extent: 3.0, dir: Vec2::X, secondary: 2.0,
            kind: StampKind::Tread, strength: 0.75, serial: 0,
        }
    }

    #[test]
    fn distant_tracks_do_not_compete_for_the_same_quota() {
        let mut detail = GroundDetail::default();
        detail.push_stamp(track(2148.0, 100.0));
        for _ in 0..16 { detail.push_stamp(track(100.0, 100.0)); }
        detail.flush_words_if_dirty();
        assert_eq!(detail.words[4], 4);
        assert_eq!(refs_at(&detail.words, 2148, 100), [0]);
        assert_eq!(refs_at(&detail.words, 100, 100), [16,15,14,13,12,11,10,9,8,7,6,5]);
        assert_eq!(refs_at(&detail.words, 4196, 100), &[] as &[u32]);
    }

    #[test]
    fn shoreline_keeps_distant_basins_seams_and_map_corners_distinct() {
        let mut detail = GroundDetail::default();
        let mut water = Water::new();
        let points = [[0, 20, 0], [127, 40, 127], [9400, 85, 8800], [16383, 61, 16383]];
        for p in points { assert!(water.edit_volume(p, true)); }
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        let w = &detail.words;
        assert!(detail.water_active());
        assert_eq!(w[3], 0.5f32.to_bits());
        for [x, y, z] in points {
            assert_eq!(water_at(w, x as usize, z as usize), (y + 1) as f32);
        }
        assert_eq!(water_at(w, 130, 130), 41.0);
        assert_eq!(water_at(w, 132, 130), 0.0);
        assert_eq!(water_at(w, 9404, 8800), 86.0);
        assert_eq!(water_at(w, 9406, 8800), 0.0);
        assert_eq!(water_at(w, 0, 16383), 0.0);
        assert_eq!(water_at(w, 16383, 0), 0.0);
        for p in points { assert!(water.edit_volume(p, false)); }
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        assert!(!detail.water_active());
        assert_eq!(detail.words[1], 0);
        assert_eq!(detail.words[3], 0);
        assert_eq!(water_at(&detail.words, 9400, 8800), 0.0);
    }

    #[test]
    fn sparse_pressure_coarsens_both_indices_and_keeps_remote_heights() {
        let mut detail = GroundDetail::default();
        let mut water = Water::new();
        for z in 0..9 {
            for x in 0..9 { assert!(water.edit_volume([64 + x * 2000, 5318, 64 + z * 2000], true)); }
        }
        detail.update_water_shoreline(&water);
        detail.push_stamp(GroundStamp {
            kind: StampKind::Blast, extent: 12000.0, ..track(8192.0, 8192.0)
        });
        detail.flush_words_if_dirty();
        let w = &detail.words;
        assert_eq!(w[4], 6);
        assert_eq!(w[3], (1.0 / 32.0f32).to_bits());
        assert_eq!(detail.active_refs as usize, MAX_STAMP_REFS);
        for [x, z] in [[0, 0], [16383, 16383], [0, 16383], [16383, 0]] {
            assert_eq!(refs_at(w, x, z), [0]);
        }
        assert!(water_end(w[1]) <= TOTAL_WORDS);
        assert_eq!(water_at(w, 16064, 16064), 5319.0);
        assert_eq!(water_at(w, 7000, 7000), 0.0);
        assert_eq!(water_at(w, 64, 64), 5319.0);
    }

    #[test]
    fn independent_updates_preserve_the_other_page_table_in_render_snapshots() {
        let mut detail = GroundDetail::default();
        let mut water = Water::new();
        detail.push_stamp(track(124.0, 127.0));
        detail.flush_words_if_dirty();
        let first = detail.extract_snapshot();
        assert!(water.edit_volume([8460, 20, 4000], true));
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        let second = detail.extract_snapshot();
        assert_eq!(refs_at(&second.words, 128, 128), [0]);
        drop(first);
        detail.push_stamp(track(15121.0, 70.0));
        detail.flush_words_if_dirty();
        assert_eq!(water_at(&detail.words, 8460, 4000), 21.0);
        assert_eq!(refs_at(&detail.words, 15121, 70), [1]);
        assert!(refs_at(&second.words, 15121, 70).is_empty());
        detail.clear();
        detail.flush_words_if_dirty();
        assert!(refs_at(&detail.words, 128, 128).is_empty());
        assert_eq!(water_at(&detail.words, 8460, 4000), 0.0);
    }

    #[test]
    fn ground_detail_observation_never_mutates_authoritative_sim_state_hash() {
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../data/explosion.ron"
        ))
        .expect("explosion config");
        let mut sim = BlastRange::new(cfg);
        sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::EclipseT1, [170, 16, 336]),
            RangeUnit::of_kind(RangeUnitKind::AegisVortexT1, [210, 18, 336]),
        ];
        let hash_before = sim.state_hash();
        let mut detail = GroundDetail::default();
        detail.observe_sim(&sim, 0);
        assert_eq!(sim.state_hash(), hash_before);
        for _ in 0..8 {
            sim.step();
            let h = sim.state_hash();
            detail.observe_sim(&sim, 0);
            assert_eq!(sim.state_hash(), h);
        }
    }

    #[test]
    fn double_buffer_avoids_reallocation_while_render_snapshot_is_held() {
        let mut detail = GroundDetail::default();
        let ptr_a = detail.words.as_ptr();
        let ptr_b = detail.words_back.as_ptr();
        assert_ne!(ptr_a, ptr_b);
        let mut held = detail.extract_snapshot();
        for i in 0..8 {
            detail.push_stamp(GroundStamp {
                pos: Vec3::new(32.0 + i as f32 * 6.0, 16.0, 48.0),
                extent: 3.0,
                dir: Vec2::X,
                secondary: 2.0,
                kind: StampKind::Tread,
                strength: 0.75,
                serial: 0,
            });
            detail.flush_words_if_dirty();
            let cur_ptr = detail.words.as_ptr();
            assert!(
                cur_ptr == ptr_a || cur_ptr == ptr_b,
                "tick {i} allocated a new backing buffer instead of ping-ponging"
            );
            held = detail.extract_snapshot();
        }
        assert_eq!(held.active_stamps, 8);
    }

    #[test]
    fn classify_chassis_distinguishes_hover_and_tracked_vehicles() {
        for hover_kind in [RangeUnitKind::EidolonTank, RangeUnitKind::AegisVortexT1] {
            let unit = RangeUnit::of_kind(hover_kind, [170, 16, 336]);
            assert_eq!(
                classify_chassis(&unit),
                ChassisClass::Hover,
                "{hover_kind:?} must classify as ChassisClass::Hover"
            );
        }
        // Iris is matched in the Hover arm when legless; walking rigs with legs return None.
        let mut iris = RangeUnit::of_kind(RangeUnitKind::Iris, [170, 16, 336]);
        if !iris.body.legs.is_empty() {
            assert_eq!(classify_chassis(&iris), ChassisClass::None);
            iris.body.legs.clear();
        }
        assert_eq!(
            classify_chassis(&iris),
            ChassisClass::Hover,
            "legless Iris must classify as ChassisClass::Hover"
        );
        for tracked_kind in [RangeUnitKind::Tank, RangeUnitKind::BehemothT3] {
            let unit = RangeUnit::of_kind(tracked_kind, [170, 16, 336]);
            assert_eq!(
                classify_chassis(&unit),
                ChassisClass::Tracked,
                "{tracked_kind:?} must classify as ChassisClass::Tracked"
            );
        }
    }
}
