//! Render-only bounded world-space ground stamp ring buffer (tread ruts, hover
//! vortex scorch, blast carbon ejecta) and water shoreline height map.
//! Reads authoritative `BlastRange` state without mutating simulation or RNG.

use bevy::math::{Vec2, Vec3};
use modding::{explosion::Delivery, range::RangeUnitKind};
use sim_core::blast::{water::Water, BlastRange, RangeUnit};
use std::sync::{atomic::AtomicU64, Arc};

pub const MAX_STAMPS: usize = 2048;
pub const STAMP_GRID_SIDE: usize = 128;
pub const STAMP_CELL_UNITS: f32 = 16.0;
pub const INV_STAMP_CELL_UNITS: f32 = 1.0 / STAMP_CELL_UNITS;
pub const MAX_CELL_REFS: usize = 12;
pub const MAX_STAMP_REFS: usize = 65536;

pub const WATER_GRID_SIDE: usize = 256;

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
    assert_eq!(stamp_quota(&vec![12; GRID_WORDS]), 4);
    assert_eq!(stamp_quota(&[12, 0, 3]), 12);
}

pub const HEADER_WORDS: usize = 4;
pub const GRID_WORDS: usize = STAMP_GRID_SIDE * STAMP_GRID_SIDE; // 16384
pub const REFS_WORDS: usize = MAX_STAMP_REFS;
pub const STAMPS_WORDS: usize = MAX_STAMPS * 8; // 16384
pub const WATER_WORDS: usize = (WATER_GRID_SIDE * WATER_GRID_SIDE) / 2; // 32768

pub const GRID_BASE: usize = HEADER_WORDS;
pub const REFS_BASE: usize = GRID_BASE + GRID_WORDS;
pub const STAMPS_BASE: usize = REFS_BASE + REFS_WORDS;
pub const WATER_BASE: usize = STAMPS_BASE + STAMPS_WORDS;
pub const TOTAL_WORDS: usize = WATER_BASE + WATER_WORDS;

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
}

#[derive(Clone, Default)]
struct StampScratch {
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
    pub active_refs: u32,
    pub active_stamps: u32,
    pub uploaded: Arc<AtomicU64>,
    ring: Vec<GroundStamp>,
    write_cursor: usize,
    total_emitted: u64,
    stamps_dirty: bool,
    scratch: StampScratch,
    water_origin: [u32; 2],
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
            active_refs: 0,
            active_stamps: 0,
            uploaded: Arc::new(AtomicU64::new(0)),
            ring: Vec::with_capacity(MAX_STAMPS),
            write_cursor: 0,
            total_emitted: 0,
            stamps_dirty: false,
            scratch: StampScratch::default(),
            water_origin: [0; 2],
            water_shift: 1,
            water_raw: vec![0u16; WATER_GRID_SIDE * WATER_GRID_SIDE],
            water_dilated: vec![0u16; WATER_GRID_SIDE * WATER_GRID_SIDE],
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

#[inline]
pub fn grid_cell_coord(v: f32) -> usize {
    (((v * INV_STAMP_CELL_UNITS).floor() as i32 as u32) & ((STAMP_GRID_SIDE as u32) - 1)) as usize
}

// Bounds are half-open in world voxels. Align before testing the span so
// rounding the origin down cannot wrap the final column onto the first.
fn water_window(lo: [u32; 2], hi: [u32; 2]) -> (u32, [u32; 2]) {
    let mut shift = 1;
    loop {
        let origin = lo.map(|x| x.saturating_sub(16) >> shift);
        if (0..2).all(|i| origin[i] <= u16::MAX as u32
            && ((hi[i] + 15) >> shift) - origin[i] < WATER_GRID_SIDE as u32)
        {
            return (shift, origin);
        }
        shift += 1;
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
    match mat {
        1 | 7 => 1.0,       // soil, turf/grass
        8 => 0.86,          // compacted dirt road
        5 => 0.35,          // timber planking (faint dust/scuff)
        2 | 12 => 0.24,     // concrete pad (subtle rubber/dust track scuff)
        6 => 0.22,          // rock (subtle dust scuff)
        3 | 9 | 10 => 0.08, // structural/damaged steel (very faint dust scuff)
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
            active_refs: self.active_refs,
            active_stamps: self.active_stamps,
            uploaded: self.uploaded.clone(),
            ring: Vec::new(),
            write_cursor: 0,
            total_emitted: 0,
            stamps_dirty: false,
            scratch: StampScratch::default(),
            water_origin: self.water_origin,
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
        self.water_raw.fill(0);
        self.water_dilated.fill(0);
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
                let (half_gauge, rut_half_w) = track_footprint_of(&unit.body, scale);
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
                                    strength: 0.56 * rec,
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
                                    strength: 0.78 * rec,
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

    /// Build an adaptive `256x256` water surface height table
    /// whenever `water.revision()` advances, dilated by 1-2 cells so adjacent
    /// terrain shoreline cells know the exact local waterline height.
    pub fn update_water_shoreline(&mut self, water: &Water) {
        let rev = water.revision();
        if self.water_revision == rev {
            return;
        }
        self.water_revision = rev;
        self.water_dirty = true;
        let side = sim_core::blast::water::MESH_SIDE;
        let mut min_xz = [u32::MAX; 2];
        let mut max_xz = [0; 2];
        for (chunk, _) in water.chunks() {
            for (i, axis) in [0, 2].into_iter().enumerate() {
                min_xz[i] = min_xz[i].min(chunk[axis] * side);
                max_xz[i] = max_xz[i].max((chunk[axis] + 1) * side);
            }
        }
        if max_xz[0] == 0 {
            if self.water_active {
                self.water_raw.fill(0);
                self.water_dilated.fill(0);
                self.water_active = false;
            }
            return;
        }
        self.water_raw.fill(0);
        let cap_f32 = water.tuning.units_per_voxel.max(1) as f32;
        (self.water_shift, self.water_origin) = water_window(min_xz, max_xz);
        let mut any = false;
        for (chunk, _) in water.chunks() {
            let Some((lo, hi, cells)) = water.chunk_cells(chunk) else {
                continue;
            };
            let origin = chunk.map(|v| v * side);
            for lz in lo[2]..=hi[2] {
                let z_u = origin[2] + u32::from(lz);
                let gz = ((z_u >> self.water_shift) - self.water_origin[1]) as usize;
                for lx in lo[0]..=hi[0] {
                    let x_u = origin[0] + u32::from(lx);
                    let gx = ((x_u >> self.water_shift) - self.water_origin[0]) as usize;
                    let col_base = (usize::from(lx) << 6) | (usize::from(lz) << 3);
                    for ly in (lo[1]..=hi[1]).rev() {
                        let amt = cells[col_base | usize::from(ly)];
                        if amt == 0 {
                            continue;
                        }
                        let y_u = origin[1] + u32::from(ly);
                        let h = (amt as f32 / cap_f32).clamp(0.05, 1.0);
                        let top_fp = ((y_u as f32 + h) * 16.0).round().clamp(1.0, 65535.0) as u16;
                        let slot = &mut self.water_raw[gx + gz * WATER_GRID_SIDE];
                        if top_fp > *slot {
                            *slot = top_fp;
                        }
                        any = true;
                        break;
                    }
                }
            }
        }
        self.water_active = any;
        if !any {
            self.water_dilated.fill(0);
            return;
        }
        // A separable max filter extends the shore by 40 cm at either fine scale.
        // Reuse the raw map for the final vertical pass.
        let radius = if self.water_shift == 1 { 2 } else { 1 };
        let n = WATER_GRID_SIDE;
        for (src, dst) in self.water_raw.chunks_exact(n).zip(self.water_dilated.chunks_exact_mut(n)) {
            for (x, height) in dst.iter_mut().enumerate() {
                *height = *src[x.saturating_sub(radius)..=(x + radius).min(n - 1)].iter().max().unwrap();
            }
        }
        for (z, row) in self.water_raw.chunks_exact_mut(n).enumerate() {
            row.fill(0);
            for k in z.saturating_sub(radius)..=(z + radius).min(n - 1) {
                for (height, &h) in row.iter_mut().zip(&self.water_dilated[k*n..(k+1)*n]) {
                    *height = (*height).max(h);
                }
            }
        }
        std::mem::swap(&mut self.water_raw, &mut self.water_dilated);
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
            if need_sync_stamps || need_sync_water {
                let prev = &*self.words;
                let back = Arc::make_mut(&mut self.words_back);
                if need_sync_stamps {
                    back[0] = prev[0];
                    back[GRID_BASE..REFS_BASE].copy_from_slice(&prev[GRID_BASE..REFS_BASE]);
                    let refs_end = REFS_BASE + (self.active_refs as usize).min(REFS_WORDS);
                    back[REFS_BASE..refs_end].copy_from_slice(&prev[REFS_BASE..refs_end]);
                    let stamps_end =
                        STAMPS_BASE + ((self.active_stamps as usize) * 8).min(STAMPS_WORDS);
                    back[STAMPS_BASE..stamps_end].copy_from_slice(&prev[STAMPS_BASE..stamps_end]);
                }
                if need_sync_water {
                    back[1] = prev[1];
                    back[3] = prev[3];
                    let water_end = WATER_BASE + WATER_WORDS;
                    back[WATER_BASE..water_end].copy_from_slice(&prev[WATER_BASE..water_end]);
                }
            } else {
                let prev = &*self.words;
                let back = Arc::make_mut(&mut self.words_back);
                if !self.stamps_dirty {
                    back[0] = prev[0];
                }
                if !self.water_dirty {
                    back[1] = prev[1];
                    back[3] = prev[3];
                }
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
            buf[GRID_BASE..REFS_BASE].fill(0);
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

            let StampScratch { cell_lists, cell_counts, .. } = &mut self.scratch;
            cell_lists.resize(GRID_WORDS, [0; MAX_CELL_REFS]);
            cell_counts.resize(GRID_WORDS, 0);
            cell_counts.fill(0);

            // The ring is already chronological. Reverse both sides of the wrap
            // to give new stamps priority without allocating or sorting indices.
            for idx in (0..self.write_cursor).rev().chain((self.write_cursor..count).rev()) {
                let s = &self.ring[idx];
                if effective_strength_of(total_emitted, s) <= 0.001 {
                    continue;
                }
                let reach = match s.kind {
                    StampKind::Tread => (s.extent + 0.8).hypot(s.secondary * 1.38),
                    StampKind::Hover | StampKind::Blast => s.extent + 0.5,
                };
                let min_cx = ((s.pos.x - reach) * INV_STAMP_CELL_UNITS).floor() as i32;
                let max_cx = ((s.pos.x + reach) * INV_STAMP_CELL_UNITS).floor() as i32;
                let min_cz = ((s.pos.z - reach) * INV_STAMP_CELL_UNITS).floor() as i32;
                let max_cz = ((s.pos.z + reach) * INV_STAMP_CELL_UNITS).floor() as i32;
                // Clamp span to grid side so huge stamps never wrap around twice.
                let span_x = (max_cx - min_cx).min(STAMP_GRID_SIDE as i32 - 1);
                let span_z = (max_cz - min_cz).min(STAMP_GRID_SIDE as i32 - 1);
                for dz in 0..=span_z {
                    let gz = ((min_cz + dz) as u32 & (STAMP_GRID_SIDE as u32 - 1)) as usize;
                    for dx in 0..=span_x {
                        let gx = ((min_cx + dx) as u32 & (STAMP_GRID_SIDE as u32 - 1)) as usize;
                        let cell = gx + gz * STAMP_GRID_SIDE;
                        let c = usize::from(cell_counts[cell]);
                        if c < MAX_CELL_REFS {
                            cell_lists[cell][c] = idx as u16;
                            cell_counts[cell] = (c + 1) as u8;
                        }
                    }
                }
            }

            // Water-fill the budget. Every occupied tile keeps at least
            // four newest entries before any tile gets a fifth.
            let quota = stamp_quota(&cell_counts);
            let mut ref_cursor = 0usize;
            for cell in 0..GRID_WORDS {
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
            buf[1] = self.water_origin[0] | (self.water_origin[1] << 16);
            buf[3] = if self.water_active {
                (1.0 / (1u32 << self.water_shift) as f32).to_bits()
            } else { 0 };
            if self.water_active {
                for i in 0..WATER_WORDS {
                    let lo = u32::from(self.water_dilated[i * 2]);
                    let hi = u32::from(self.water_dilated[i * 2 + 1]);
                    buf[WATER_BASE + i] = lo | (hi << 16);
                }
            } else {
                buf[WATER_BASE..WATER_BASE + WATER_WORDS].fill(0);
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

    #[test]
    fn water_window_follows_remote_basin_and_resets_when_dry() {
        let mut detail = GroundDetail::default();
        let mut water = Water::new();
        let p = [9400, 20, 8800];
        assert!(water.edit_volume(p, true));
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        assert_eq!(detail.words[1], 4692 | (4392 << 16));
        assert_eq!(detail.words[3], 0.5f32.to_bits());
        assert_eq!(detail.water_dilated[8 + 8 * WATER_GRID_SIDE], 21 * 16);
        assert!(water.edit_volume(p, false));
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        assert_eq!(detail.words[3], 0);
        assert_eq!(water_window([9000, 9000], [9512, 9512]).0, 2);
        assert_eq!(water_window([0, 0], [10000, 10000]).0, 6);
    }

    #[test]
    fn water_shoreline_table_activates_only_when_water_exists_and_dilates_to_bank() {
        let mut detail = GroundDetail::default();
        let mut water = Water::new();
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        assert!(!detail.water_active());
        assert_eq!(detail.words[1], 0);

        assert!(water.edit_volume([40, 20, 40], true));
        detail.update_water_shoreline(&water);
        detail.flush_words_if_dirty();
        assert!(detail.water_active());
        assert_eq!(detail.words[3], 0.5f32.to_bits());
        assert_eq!(detail.words[1], 12 | (12 << 16));
        // x=44 is two cells from the wet column, x=46 is dry.
        let adj_idx = 10 + 8 * WATER_GRID_SIDE;
        assert_eq!(detail.water_dilated[adj_idx + 1], 0);
        let word = detail.words[WATER_BASE + adj_idx / 2];
        let unpacked = if adj_idx % 2 == 0 {
            (word & 0xffff) as u16
        } else {
            (word >> 16) as u16
        };
        assert_eq!(unpacked, 21 * 16);
        assert!(water.edit_volume([0, 20, 0], true));
        detail.update_water_shoreline(&water);
        assert_eq!(detail.water_dilated[WATER_GRID_SIDE - 1], 0);
        assert_eq!(detail.water_dilated[WATER_GRID_SIDE * (WATER_GRID_SIDE - 1)], 0);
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
                "tick {i} allocated a new 512 KiB buffer instead of ping-ponging"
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
