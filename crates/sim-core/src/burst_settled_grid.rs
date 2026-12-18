//! Persistent stable-slab `SettledGrid`, `support_verified` + `suspect` wake
//! tracking, `active_flying` sparse motion set, and incremental `PileIndex`.
//!
//! Strictly derived (never saved or hashed): preserves 100% bit-identical
//! behavior with dense per-tick `Settled::for_phase_into`, `Settled::around_bounds_into`,
//! full-scan `debris_wake` / `debris_translate`, and `fragment_join_memo`.

use super::*;

pub(super) const NO_SLOT: u32 = u32::MAX;
pub(super) const PACKED_NOT_PARKABLE: u32 = u32::MAX;
pub(super) const PACKED_SLOT_MASK: u32 = 0x03ff_ffff;

const FLAG_ALIVE: u8 = 1 << 0;
const FLAG_PUBLISHED: u8 = 1 << 1;
const FLAG_VERIFIED: u8 = 1 << 2;
const FLAG_PARKABLE: u8 = 1 << 4;
const FLAG_HAS_SHAPE: u8 = 1 << 5;
const MAX_SUSPECT_BUCKETS: u32 = 512;

#[inline]
pub(super) fn pack_parkable_slot(f: &Fragment, slot: u32) -> u32 {
    if slot != NO_SLOT && f.parkable() && slot <= PACKED_SLOT_MASK {
        let mat_tag = u32::from(f.material.min(62));
        (mat_tag << 26) | slot
    } else {
        PACKED_NOT_PARKABLE
    }
}

/// Common zero-cost read surface implemented by both dense `Settled` (used by
/// unit/oracle tests) and `SettledPhaseView` (persistent `SettledGrid` view).
pub(super) trait SettledRead: Sync {
    fn fragment_bounds(&self, index: u32, f: &Fragment) -> ([Fx; 3], [Fx; 3]);
    fn supports(&self, p: [Fx; 3], low: [Fx; 3], high: [Fx; 3], skip: u32) -> bool;
    fn hit(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool;
    fn hit_refined(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool;
}

impl SettledRead for Settled {
    #[inline]
    fn fragment_bounds(&self, index: u32, f: &Fragment) -> ([Fx; 3], [Fx; 3]) {
        Settled::fragment_bounds(self, index, f)
    }
    #[inline]
    fn supports(&self, p: [Fx; 3], low: [Fx; 3], high: [Fx; 3], skip: u32) -> bool {
        Settled::supports(self, p, low, high, skip)
    }
    #[inline]
    fn hit(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool {
        Settled::hit(self, lo, hi, skip, from_above)
    }
    #[inline]
    fn hit_refined(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool {
        Settled::hit_refined(self, lo, hi, skip, from_above)
    }
}

const XZ_BIAS: i32 = 64;
const XZ_LIMIT: i32 = 2624; // Covers cx, cz in [-64, 2560) -> [-256, 10240) world units!
const TILE_SIDE: usize = 328; // 2624 / 8 = 328 tiles per axis (`8x8` SETTLED_CELL columns per u64)
const MAX_RECYCLED_VECS: usize = 65_536;
const HELD_BITSET_LIMIT: u32 = 16_777_216;

#[inline]
fn xz_tile_coords(cx: i32, cz: i32) -> Option<(usize, usize)> {
    let ux = cx.wrapping_add(XZ_BIAS) as u32;
    let uz = cz.wrapping_add(XZ_BIAS) as u32;
    if ux < XZ_LIMIT as u32 && uz < XZ_LIMIT as u32 {
        Some((ux as usize, uz as usize))
    } else {
        None
    }
}

#[inline]
fn xz_col_occupied(xz_tiles: &[u64], oob_cols: usize, cx: i32, cz: i32) -> bool {
    if let Some((ux, uz)) = xz_tile_coords(cx, cz) {
        let idx = (uz >> 3) * TILE_SIDE + (ux >> 3);
        let bit = ((uz & 7) << 3) | (ux & 7);
        xz_tiles.get(idx).is_some_and(|&w| w & (1u64 << bit) != 0)
    } else {
        oob_cols > 0
    }
}

#[inline]
fn tile_box_mask(tx: usize, tz: usize, ux0: usize, ux1: usize, uz0: usize, uz1: usize) -> u64 {
    let lx_min = if tx == (ux0 >> 3) { ux0 & 7 } else { 0 };
    let lx_max = if tx == (ux1 >> 3) { ux1 & 7 } else { 7 };
    let x_byte = (((1u16 << (lx_max - lx_min + 1)) - 1) as u64) << lx_min;
    let x_mask = x_byte.wrapping_mul(0x0101_0101_0101_0101);
    let lz_min = if tz == (uz0 >> 3) { uz0 & 7 } else { 0 };
    let lz_max = if tz == (uz1 >> 3) { uz1 & 7 } else { 7 };
    let z_bits = (lz_max - lz_min + 1) * 8;
    let z_mask = if z_bits == 64 {
        u64::MAX
    } else {
        ((1u64 << z_bits) - 1) << (lz_min * 8)
    };
    x_mask & z_mask
}

#[derive(Clone, Copy)]
pub(super) struct ColEntry {
    pub cy_lo: i16,
    pub cy_hi: i16,
    pub slot: u32,
}

#[derive(Clone, Copy)]
pub(super) struct SettledEntry {
    pub lo: [Fx; 3],
    pub hi: [Fx; 3],
    pub position: V3,
    pub id: u64,
    pub gen: u64,
    pub suspect_gen: u64,
    pub reach: Fx,
    pub pile_key: Option<RestingPile>,
    pub c0: [i32; 3],
    pub c1: [i32; 3],
    pub centre_cell: [i32; 2],
    pub frag_idx: u32,
    pub shape_idx: u32,
    pub material: Mat,
    pub flags: u8,
}

/// Period-bucketed `(slot, gen)` suspect index supporting arbitrary `rest_check_ticks`
/// (`0, 1, 2, 3, 7, 8, 16, 127, 128, u32::MAX`), including `u64` wraparound (`id + tick >= 2^64`)
/// and zero-allocation flat fallback when `period > MAX_SUSPECT_BUCKETS`.
#[derive(Default)]
pub(super) struct SuspectBuckets {
    /// `0` means unbucketed (`overflow` holds all entries); `1..=MAX_SUSPECT_BUCKETS` means bucketed by `id % period`.
    bucket_period: u32,
    buckets: Vec<Vec<(u32, u64)>>,
    overflow: Vec<(u32, u64)>,
    total_pushed: usize,
}

impl SuspectBuckets {
    pub(super) fn clear(&mut self) {
        for b in &mut self.buckets {
            b.clear();
        }
        self.overflow.clear();
        self.total_pushed = 0;
    }

    #[inline]
    pub(super) fn push(&mut self, slot: u32, gen: u64, id: u64) {
        let p = self.bucket_period;
        if p > 0 {
            let b = if p.is_power_of_two() {
                (id & u64::from(p - 1)) as usize
            } else {
                (id % u64::from(p)) as usize
            };
            self.buckets[b].push((slot, gen));
        } else {
            self.overflow.push((slot, gen));
        }
        self.total_pushed += 1;
    }

    fn rebuild_current(&mut self, entries: &mut [SettledEntry]) {
        self.clear();
        let target = self.bucket_period;
        if target > 0 && self.buckets.len() < target as usize {
            self.buckets.resize_with(target as usize, Vec::new);
        }
        for (slot, e) in entries.iter_mut().enumerate() {
            if e.is_alive() && !e.is_verified() {
                e.suspect_gen = e.gen;
                self.push(slot as u32, e.gen, e.id);
            } else {
                e.suspect_gen = 0;
            }
        }
    }

    pub(super) fn maybe_compact(&mut self, entries: &mut [SettledEntry]) {
        let cap = entries.len().saturating_mul(2).saturating_add(1024);
        if self.total_pushed > cap {
            self.rebuild_current(entries);
        }
    }

    fn ensure_period(&mut self, period: u32, entries: &mut [SettledEntry]) {
        let target = if period <= MAX_SUSPECT_BUCKETS {
            period
        } else {
            0
        };
        if self.bucket_period == target {
            // Even when `target == 0` at initial startup, keep flat `overflow` until `target > 0`.
            self.maybe_compact(entries);
            return;
        }
        self.bucket_period = target;
        self.rebuild_current(entries);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_due(
        &mut self,
        period: u32,
        tick: u64,
        t: &Blast,
        damage_waiting: bool,
        can_wake_parked: bool,
        parked_end: usize,
        fragments: &[Fragment],
        entries: &mut [SettledEntry],
        candidates: &mut Vec<u32>,
    ) -> usize {
        self.ensure_period(period, entries);
        let mut due_count = 0usize;
        let total_pushed = &mut self.total_pushed;
        let mut scan_vec = |vec: &mut Vec<(u32, u64)>| {
            let before = vec.len();
            let mut write = 0usize;
            for read in 0..before {
                let (slot, saved_gen) = vec[read];
                let e = &mut entries[slot as usize];
                if !e.is_alive() || e.gen != saved_gen {
                    continue;
                }
                if e.is_verified() {
                    e.suspect_gen = 0;
                    continue;
                }
                vec[write] = (slot, saved_gen);
                write += 1;
                if support_due(e.id, tick, t, damage_waiting) {
                    let idx = e.frag_idx as usize;
                    let parked_asleep =
                        !can_wake_parked && idx < parked_end && fragments[idx].parkable();
                    if !parked_asleep {
                        due_count += 1;
                        candidates.push(e.frag_idx);
                    }
                }
            }
            vec.truncate(write);
            *total_pushed = total_pushed.saturating_sub(before - write);
        };

        if self.bucket_period == 0 {
            scan_vec(&mut self.overflow);
            return due_count;
        }

        let p64 = u64::from(self.bucket_period);
        let tr = if p64.is_power_of_two() {
            tick & (p64 - 1)
        } else {
            tick % p64
        };
        let mut sel = [0usize; 4];
        let mut sel_len = 0usize;
        let mut add_bucket = |b: u64| {
            let bi = b as usize;
            if !sel[..sel_len].contains(&bi) {
                sel[sel_len] = bi;
                sel_len += 1;
            }
        };
        add_bucket((p64 - tr) % p64);
        if damage_waiting && tick > 0 && p64 > 1 {
            add_bucket((p64 + 1 - tr) % p64);
        }
        if tick > 0 && !p64.is_power_of_two() {
            let r64 = ((u64::MAX % p64) + 1) % p64;
            add_bucket((r64 + p64 - tr) % p64);
            if damage_waiting && p64 > 1 {
                add_bucket((r64 + 1 + p64 - tr) % p64);
            }
        }
        for &bi in &sel[..sel_len] {
            scan_vec(&mut self.buckets[bi]);
        }
        due_count
    }
}

impl SettledEntry {
    #[inline]
    pub fn is_alive(&self) -> bool {
        self.flags & FLAG_ALIVE != 0
    }
    #[inline]
    pub fn is_published(&self) -> bool {
        self.flags & (FLAG_ALIVE | FLAG_PUBLISHED) == (FLAG_ALIVE | FLAG_PUBLISHED)
    }
    #[inline]
    pub fn is_verified(&self) -> bool {
        self.flags & FLAG_VERIFIED != 0
    }
    #[inline]
    pub fn is_parkable(&self) -> bool {
        self.flags & FLAG_PARKABLE != 0
    }
    #[inline]
    pub fn has_shape(&self) -> bool {
        self.flags & FLAG_HAS_SHAPE != 0
    }
}

/// Compact 8-byte hot metadata per fragment (`3.55 MB` at `444k` fragments instead of `42.7 MB`).
#[derive(Clone, Copy)]
pub(super) struct FragSyncMeta {
    pub settled_slot: u32, // NO_SLOT iff !f.resting
    pub held: u32,
}
const _: () = assert!(std::mem::size_of::<FragSyncMeta>() == 8);

impl FragSyncMeta {
    #[inline]
    fn from_fragment(f: &Fragment, settled_slot: u32) -> Self {
        Self {
            settled_slot,
            held: f.held,
        }
    }
}

/// Cold out-of-band mutation detector populated ONLY when `fragments.len() <= 4096`.
#[derive(Clone, Copy)]
struct SmallPoolSnapshot {
    id: u64,
    position: V3,
    velocity: V3,
    basis: [V3; 3],
    shape: u64,
    count: u32,
    mm: u16,
    side: u8,
    material: Mat,
    paint: Option<[u8; 3]>,
    resting: bool,
    has_chunk: bool,
}

impl SmallPoolSnapshot {
    #[inline]
    fn from_fragment(f: &Fragment) -> Self {
        Self {
            id: f.id,
            position: f.position,
            velocity: f.velocity,
            basis: f.basis,
            shape: f.shape,
            count: f.count,
            mm: f.mm,
            side: f.side,
            material: f.material,
            paint: f.paint,
            resting: f.resting,
            has_chunk: f.chunk.is_some(),
        }
    }

    #[inline]
    fn matches_fragment(&self, f: &Fragment) -> bool {
        self.id == f.id
            && self.resting == f.resting
            && self.position == f.position
            && self.velocity == f.velocity
            && self.basis == f.basis
            && self.shape == f.shape
            && self.count == f.count
            && self.mm == f.mm
            && self.side == f.side
            && self.material == f.material
            && self.paint == f.paint
            && self.has_chunk == f.chunk.is_some()
    }
}

#[derive(Clone)]
pub(super) struct MovingPieceInfo {
    pub frag_idx: u32,
    pub old_lo: [Fx; 3],
    pub old_hi: [Fx; 3],
    pub reach_c0: [i32; 3],
    pub reach_c1: [i32; 3],
    pub check_phase_want: bool,
    pub shape: Option<SettledShape>,
}

#[derive(Default)]
struct PendingPostStep {
    has_ops: bool,
    woke_slots: Vec<u32>,
    landed_slots: Vec<u32>,
    merged_head_slots: Vec<u32>,
    merged_donor_slots: Vec<u32>,
}

impl PendingPostStep {
    fn clear(&mut self) {
        self.has_ops = false;
        self.woke_slots.clear();
        self.landed_slots.clear();
        self.merged_head_slots.clear();
        self.merged_donor_slots.clear();
    }
}

#[derive(Clone, Default)]
struct CachedHullCarry {
    valid: bool,
    cold_epoch: u64,
    footprint_epoch: u64,
    pos: [Fx; 3],
    head: i32,
    half: [Fx; 2],
    height: Fx,
    kind_tag: u8,
    skoba_form: u8,
    revision: u64,
    turret_y: u8,
    root_dims: [u8; 3],
    root_cols: Vec<u64>,
    seg_dims: Vec<[u8; 3]>,
    seg_cols: Vec<Vec<u64>>,
    pose: Option<crate::damage::Frame>,
    turret_delta: i32,
    turret_pitch: i32,
    seg_frames: Vec<crate::damage::Frame>,
    seg_gone: Vec<bool>,
    slots: Vec<u32>,
}

impl CachedHullCarry {
    #[inline]
    fn matches(
        &self,
        h: &Hull<'_>,
        key: &HullCarryKey<'_>,
        cold_epoch: u64,
        footprint_epoch: u64,
    ) -> bool {
        self.valid
            && self.cold_epoch == cold_epoch
            && self.footprint_epoch == footprint_epoch
            && self.pos == h.pos
            && self.head == h.head
            && self.half == h.half
            && self.height == h.height
            && self.kind_tag == key.kind_tag
            && self.skoba_form == key.skoba_form
            && self.revision == key.revision
            && self.turret_y == key.turret_y
            && self.root_dims == key.root_dims
            && self.pose == Some(key.pose)
            && self.turret_delta == key.turret_delta
            && self.turret_pitch == key.turret_pitch
            && self.seg_frames.as_slice() == key.seg_frames
            && self.seg_gone.as_slice() == key.seg_gone
            && self.root_cols.as_slice() == key.root_cols
            && self.seg_dims.len() == key.segments.len()
            && self.seg_cols.len() == key.segments.len()
            && self
                .seg_dims
                .iter()
                .zip(&self.seg_cols)
                .zip(key.segments)
                .all(|((&dims, cols), seg)| {
                    dims == [seg.body.vol.nx, seg.body.vol.ny, seg.body.vol.nz]
                        && cols.as_slice() == seg.body.vol.cols.as_slice()
                })
    }

    fn store(
        &mut self,
        h: &Hull<'_>,
        key: &HullCarryKey<'_>,
        cold_epoch: u64,
        footprint_epoch: u64,
        slots: &[u32],
    ) {
        self.valid = true;
        self.cold_epoch = cold_epoch;
        self.footprint_epoch = footprint_epoch;
        self.pos = h.pos;
        self.head = h.head;
        self.half = h.half;
        self.height = h.height;
        self.kind_tag = key.kind_tag;
        self.skoba_form = key.skoba_form;
        self.revision = key.revision;
        self.turret_y = key.turret_y;
        self.root_dims = key.root_dims;
        if self.root_cols.as_slice() != key.root_cols {
            self.root_cols.clear();
            self.root_cols.extend_from_slice(key.root_cols);
        }
        if self.seg_dims.len() != key.segments.len() {
            self.seg_dims.resize(key.segments.len(), [0; 3]);
            self.seg_cols.resize_with(key.segments.len(), Vec::new);
        }
        for ((dims_dst, cols_dst), seg) in self
            .seg_dims
            .iter_mut()
            .zip(&mut self.seg_cols)
            .zip(key.segments)
        {
            *dims_dst = [seg.body.vol.nx, seg.body.vol.ny, seg.body.vol.nz];
            if cols_dst.as_slice() != seg.body.vol.cols.as_slice() {
                cols_dst.clear();
                cols_dst.extend_from_slice(&seg.body.vol.cols);
            }
        }
        self.pose = Some(key.pose);
        self.turret_delta = key.turret_delta;
        self.turret_pitch = key.turret_pitch;
        self.seg_frames.clear();
        self.seg_frames.extend_from_slice(key.seg_frames);
        self.seg_gone.clear();
        self.seg_gone.extend_from_slice(key.seg_gone);
        self.slots.clear();
        self.slots.extend_from_slice(slots);
    }
}

#[derive(Default)]
pub(crate) struct HullCarryCache {
    index_ptr: usize,
    cold_epoch: u64,
    by_unit: Vec<CachedHullCarry>,
    gun: CachedHullCarry,
}

impl HullCarryCache {
    pub(crate) fn clear(&mut self) {
        self.index_ptr = 0;
        self.cold_epoch = 0;
        for entry in &mut self.by_unit {
            entry.valid = false;
            entry.slots.clear();
        }
        self.gun.valid = false;
        self.gun.slots.clear();
    }

    #[inline]
    fn prepare(&mut self, index_ptr: usize, cold_epoch: u64) {
        if self.index_ptr != index_ptr || self.cold_epoch != cold_epoch {
            for entry in &mut self.by_unit {
                entry.valid = false;
            }
            self.gun.valid = false;
            self.index_ptr = index_ptr;
            self.cold_epoch = cold_epoch;
        }
    }

    #[inline]
    fn get(&self, unit_slot: u32) -> Option<&CachedHullCarry> {
        if unit_slot == u32::MAX {
            Some(&self.gun)
        } else {
            self.by_unit.get(unit_slot as usize)
        }
    }

    #[inline]
    fn get_mut(&mut self, unit_slot: u32) -> &mut CachedHullCarry {
        if unit_slot == u32::MAX {
            &mut self.gun
        } else {
            let idx = unit_slot as usize;
            if self.by_unit.len() <= idx {
                self.by_unit.resize_with(idx + 1, CachedHullCarry::default);
            }
            &mut self.by_unit[idx]
        }
    }
}

#[derive(Default)]
pub(crate) struct SettledIndexState {
    pub(super) initialized: bool,
    next_entry_gen: u64,
    pub(super) cold_epoch: u64,
    pub(super) has_unique_ids: bool,
    max_seen_id: u64,
    pub(super) has_unique_held: bool,
    live_held_bits: Vec<u64>,
    oob_held: FxLookup<u32, ()>,
    pub(super) slot_event_base: u64,
    pub(super) slot_events: Vec<u32>,
    pub(super) entries: Vec<SettledEntry>,
    free_entries: Vec<u32>,
    pub(super) shapes: Vec<SettledShape>,
    free_shapes: Vec<u32>,
    pub(super) cells: FxLookup<[i32; 3], Vec<u32>>,
    pub(super) centre_cells: FxLookup<[i32; 2], Vec<u32>>,
    next_centre_epoch: u64,
    centre_tile_epochs: Vec<u64>,
    oob_centre_epoch: u64,
    xz_tiles: Vec<u64>,
    col_spans: FxLookup<[i32; 2], Vec<ColEntry>>,
    oob_cols: usize,
    free_u32_vecs: Vec<Vec<u32>>,
    free_col_vecs: Vec<Vec<ColEntry>>,
    pub(super) max_piece_reach: Fx,
    pub(super) suspect: SuspectBuckets,
    pub(super) frag_meta: Vec<FragSyncMeta>,
    small_snapshots: Vec<SmallPoolSnapshot>,
    pub(super) frag_parkable_packed: Vec<u32>,
    pub(super) parkable_total: usize,
    chunk_parkable: Vec<u16>,
    pub(super) chunk_slots: Vec<u32>,
    pub(crate) carry_cache: HullCarryCache,
    last_clamped_columns: Option<[u32; 2]>,
    unclamped_slots: Vec<u32>,
    pub(super) active_flying: Vec<u32>,
    pub(super) resting_nonzero_vel: Vec<u32>,
    pub(super) pile_members: FxLookup<RestingPile, Vec<u32>>,
    pub(super) dirty_piles: BTreeSet<RestingPile>,
    pub(super) pile_cell: u32,
    pub(super) all_piles_dirty: bool,
    // Reusable per-phase state for `debris` + `step_molten_interacting`:
    pub(super) phase_carried_words: Vec<u64>,
    phase_moving_infos: Vec<MovingPieceInfo>,
    frag_moving_slot: Vec<u32>,
    pub(super) flying_want: SettledQueries,
    pub(super) phase_tick: u64,
    pub(super) phase_rest_period: u32,
    pub(super) phase_damage_waiting: bool,
    pub(super) phase_check_want: bool,
    pub(super) debris_phase_open: bool,
    prev_debris_carried_boxes: Vec<([Fx; 3], [Fx; 3])>,
    prev_standalone_hull_boxes: Vec<([Fx; 3], [Fx; 3])>,
    standalone_world_sig: Option<(u64, u64)>,
    pending: PendingPostStep,
}

#[inline]
fn centre_cell_of(pos: V3) -> [i32; 2] {
    [
        pos.x.to_int_trunc().div_euclid(SETTLED_CELL),
        pos.z.to_int_trunc().div_euclid(SETTLED_CELL),
    ]
}

#[inline]
pub(super) fn needs_settled_shape(f: &Fragment) -> bool {
    if let Some(chunk) = &f.chunk {
        return chunk.contacts.is_some();
    }
    if f.shape.count_ones() <= 1 {
        return false;
    }
    let cells = box_cells(f.side);
    let full = if cells == 64 {
        u64::MAX
    } else {
        (1u64 << cells) - 1
    };
    !(f.basis == IDENTITY && f.shape == full)
}

#[inline]
fn compute_world_box_and_reach(f: &Fragment) -> ([Fx; 3], [Fx; 3], Fx) {
    let (low, high) = f.bounds();
    let p = arr(f.position);
    let lo = [0, 1, 2].map(|a| p[a].add(low[a]));
    let hi = [0, 1, 2].map(|a| p[a].add(high[a]));
    let reach = low[0].abs().max(high[0]).max(low[2].abs()).max(high[2]);
    (lo, hi, reach)
}

#[inline]
fn pile_key_of(f: &Fragment, grid: &PileGrid) -> Option<RestingPile> {
    fragment_join::Geometry::of(f).map(|_| (grid.at(f.position), f.material, f.paint, f.mm))
}

#[inline]
pub(super) fn hull_dirty_world_box(h: &Hull<'_>) -> ([Fx; 3], [Fx; 3]) {
    let (min_xz, max_xz) = h.footprint_box();
    (
        [
            min_xz[0].sub(Fx::ONE),
            h.pos[1].sub(Fx::ONE),
            min_xz[1].sub(Fx::ONE),
        ],
        [
            max_xz[0].add(Fx::ONE),
            h.pos[1].add(h.height).add(Fx::from_int(2)),
            max_xz[1].add(Fx::ONE),
        ],
    )
}

fn for_each_slot_in_box(
    xz_tiles: &[u64],
    col_spans: &FxLookup<[i32; 2], Vec<ColEntry>>,
    oob_cols: usize,
    c0: [i32; 3],
    c1: [i32; 3],
    mut visit: impl FnMut(u32),
) {
    if (0..3).any(|a| c0[a] > c1[a]) || col_spans.is_empty() {
        return;
    }
    let q_y0 = c0[1].clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    let q_y1 = c1[1].clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    if !xz_tiles.is_empty() {
        let ix0 = c0[0].max(-XZ_BIAS);
        let ix1 = c1[0].min(XZ_LIMIT - XZ_BIAS - 1);
        let iz0 = c0[2].max(-XZ_BIAS);
        let iz1 = c1[2].min(XZ_LIMIT - XZ_BIAS - 1);
        if ix0 <= ix1 && iz0 <= iz1 {
            let ux0 = (ix0 + XZ_BIAS) as usize;
            let ux1 = (ix1 + XZ_BIAS) as usize;
            let uz0 = (iz0 + XZ_BIAS) as usize;
            let uz1 = (iz1 + XZ_BIAS) as usize;
            let tx0 = ux0 >> 3;
            let tx1 = ux1 >> 3;
            let tz0 = uz0 >> 3;
            let tz1 = uz1 >> 3;
            for tz in tz0..=tz1 {
                let row_off = tz * TILE_SIDE;
                for tx in tx0..=tx1 {
                    let mut word = xz_tiles[row_off + tx];
                    if word == 0 {
                        continue;
                    }
                    word &= tile_box_mask(tx, tz, ux0, ux1, uz0, uz1);
                    while word != 0 {
                        let bit = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let cx = ((tx << 3) | (bit & 7)) as i32 - XZ_BIAS;
                        let cz = ((tz << 3) | (bit >> 3)) as i32 - XZ_BIAS;
                        if let Some(list) = col_spans.get(&[cx, cz]) {
                            for ce in list {
                                if i32::from(ce.cy_lo) <= q_y1 && q_y0 <= i32::from(ce.cy_hi) {
                                    visit(ce.slot);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if oob_cols > 0
        && (c0[0] < -XZ_BIAS
            || c1[0] >= XZ_LIMIT - XZ_BIAS
            || c0[2] < -XZ_BIAS
            || c1[2] >= XZ_LIMIT - XZ_BIAS)
    {
        for cz in c0[2]..=c1[2] {
            for cx in c0[0]..=c1[0] {
                if xz_tile_coords(cx, cz).is_some() {
                    continue;
                }
                if let Some(list) = col_spans.get(&[cx, cz]) {
                    for ce in list {
                        if i32::from(ce.cy_lo) <= q_y1 && q_y0 <= i32::from(ce.cy_hi) {
                            visit(ce.slot);
                        }
                    }
                }
            }
        }
    }
}

impl SettledIndexState {
    #[inline]
    fn register_live_held(&mut self, held: u32) {
        if !self.has_unique_held {
            return;
        }
        if held < HELD_BITSET_LIMIT {
            let word = (held / 64) as usize;
            let bit = 1u64 << (held % 64);
            if word >= self.live_held_bits.len() {
                self.live_held_bits.resize(word + 1, 0);
            }
            if self.live_held_bits[word] & bit != 0 {
                self.has_unique_held = false;
                self.live_held_bits.clear();
                self.oob_held.clear();
            } else {
                self.live_held_bits[word] |= bit;
            }
        } else if self.oob_held.insert(held, ()).is_some() {
            self.has_unique_held = false;
            self.live_held_bits.clear();
            self.oob_held.clear();
        }
    }

    #[inline]
    fn unregister_live_held(&mut self, held: u32) {
        if !self.has_unique_held {
            return;
        }
        if held < HELD_BITSET_LIMIT {
            if let Some(w) = self.live_held_bits.get_mut((held / 64) as usize) {
                *w &= !(1u64 << (held % 64));
            }
        } else {
            self.oob_held.remove(&held);
        }
    }

    pub fn invalidate_all_support_verified(&mut self) {
        for slot in 0..self.entries.len() {
            let e = &mut self.entries[slot];
            if e.is_alive() {
                e.flags &= !FLAG_VERIFIED;
                if e.suspect_gen != e.gen {
                    e.suspect_gen = e.gen;
                    self.suspect.push(slot as u32, e.gen, e.id);
                }
            }
        }
    }

    #[inline]
    pub(super) fn mark_slot_verified(&mut self, slot: u32) {
        if let Some(e) = self.entries.get_mut(slot as usize) {
            if e.is_alive() {
                e.flags |= FLAG_VERIFIED;
            }
        }
    }

    /// Dirty all resting pieces in `SettledGrid` overlapping `[lo..hi]` so they
    /// re-run `supported()` on their next `support_due` turn.
    pub fn dirty_world_box(&mut self, lo: [Fx; 3], hi: [Fx; 3]) {
        if !self.initialized || self.col_spans.is_empty() {
            return;
        }
        let (c0, c1) = settled_cells(lo, hi);
        let Self {
            xz_tiles,
            col_spans,
            oob_cols,
            entries,
            suspect,
            ..
        } = self;
        for_each_slot_in_box(xz_tiles, col_spans, *oob_cols, c0, c1, |slot| {
            let e = &mut entries[slot as usize];
            if e.is_alive() && (0..3).all(|a| lo[a] <= e.hi[a] && e.lo[a] <= hi[a]) {
                e.flags &= !FLAG_VERIFIED;
                if e.suspect_gen != e.gen {
                    e.suspect_gen = e.gen;
                    suspect.push(slot, e.gen, e.id);
                }
            }
        });
    }

    #[inline]
    pub fn dirty_above_piece_box(&mut self, lo: [Fx; 3], hi: [Fx; 3]) {
        let eps = Fx::from_ratio(1, 16);
        self.dirty_world_box(
            [lo[0].sub(eps), lo[1].sub(eps), lo[2].sub(eps)],
            [
                hi[0].add(eps),
                hi[1].add(Fx::from_ratio(9, 16)),
                hi[2].add(eps),
            ],
        );
    }

    /// Dirty resting pieces that could have been supported by removed world cells (`e.mat == AIR`).
    /// Solid voxel deposits (`e.mat != AIR`) cannot turn `world.any_solid_box` from `true` to `false`.
    pub fn notify_world_edits(&mut self, edits: &[voxel::Edit]) {
        if !self.initialized || edits.is_empty() || self.col_spans.is_empty() {
            return;
        }
        if edits.len() <= 64 {
            for e in edits {
                if e.mat != AIR {
                    continue;
                }
                let lo = [
                    Fx::from_int(e.x as i32).sub(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.y as i32).sub(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.z as i32).sub(Fx::from_ratio(1, 2)),
                ];
                let hi = [
                    Fx::from_int(e.x as i32 + 1).add(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.y as i32 + 2),
                    Fx::from_int(e.z as i32 + 1).add(Fx::from_ratio(1, 2)),
                ];
                self.dirty_world_box(lo, hi);
            }
        } else {
            let Self {
                xz_tiles,
                col_spans,
                oob_cols,
                entries,
                suspect,
                ..
            } = self;
            for e in edits {
                if e.mat != AIR {
                    continue;
                }
                let lo = [
                    Fx::from_int(e.x as i32).sub(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.y as i32).sub(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.z as i32).sub(Fx::from_ratio(1, 2)),
                ];
                let hi = [
                    Fx::from_int(e.x as i32 + 1).add(Fx::from_ratio(1, 2)),
                    Fx::from_int(e.y as i32 + 2),
                    Fx::from_int(e.z as i32 + 1).add(Fx::from_ratio(1, 2)),
                ];
                let (c0, c1) = settled_cells(lo, hi);
                for_each_slot_in_box(xz_tiles, col_spans, *oob_cols, c0, c1, |slot| {
                    let entry = &mut entries[slot as usize];
                    if entry.is_alive()
                        && (entry.flags & FLAG_VERIFIED != 0 || entry.suspect_gen != entry.gen)
                        && (0..3).all(|a| lo[a] <= entry.hi[a] && entry.lo[a] <= hi[a])
                    {
                        entry.flags &= !FLAG_VERIFIED;
                        if entry.suspect_gen != entry.gen {
                            entry.suspect_gen = entry.gen;
                            suspect.push(slot, entry.gen, entry.id);
                        }
                    }
                });
            }
        }
    }

    fn alloc_shape(&mut self, shape: SettledShape) -> u32 {
        if let Some(idx) = self.free_shapes.pop() {
            self.shapes[idx as usize] = shape;
            idx
        } else {
            let idx = self.shapes.len() as u32;
            self.shapes.push(shape);
            idx
        }
    }

    fn free_shape(&mut self, shape_idx: u32) {
        if shape_idx != u32::MAX {
            self.shapes[shape_idx as usize].section = None;
            self.free_shapes.push(shape_idx);
        }
    }

    #[inline]
    fn take_u32_vec(&mut self) -> Vec<u32> {
        self.free_u32_vecs
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(4))
    }

    #[inline]
    fn recycle_u32_vec(&mut self, mut v: Vec<u32>) {
        v.clear();
        if self.free_u32_vecs.len() < MAX_RECYCLED_VECS {
            self.free_u32_vecs.push(v);
        }
    }

    #[inline]
    fn take_col_vec(&mut self) -> Vec<ColEntry> {
        self.free_col_vecs
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(4))
    }

    #[inline]
    fn recycle_col_vec(&mut self, mut v: Vec<ColEntry>) {
        v.clear();
        if self.free_col_vecs.len() < MAX_RECYCLED_VECS {
            self.free_col_vecs.push(v);
        }
    }

    fn insert_into_cells(&mut self, slot: u32) {
        if self.xz_tiles.is_empty() {
            self.xz_tiles.resize(TILE_SIDE * TILE_SIDE, 0);
        }
        let e = &self.entries[slot as usize];
        let (c0, c1, cc) = (e.c0, e.c1, e.centre_cell);
        let cy_lo = c0[1].clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let cy_hi = c1[1].clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let col_entry = ColEntry { cy_lo, cy_hi, slot };

        for z in c0[2]..=c1[2] {
            for x in c0[0]..=c1[0] {
                for y in c0[1]..=c1[1] {
                    if let Some(list) = self.cells.get_mut(&[x, y, z]) {
                        list.push(slot);
                    } else {
                        let mut v = self.take_u32_vec();
                        v.push(slot);
                        self.cells.insert([x, y, z], v);
                    }
                }
                if let Some(list) = self.col_spans.get_mut(&[x, z]) {
                    list.push(col_entry);
                } else {
                    let mut v = self.take_col_vec();
                    v.push(col_entry);
                    self.col_spans.insert([x, z], v);
                    if let Some((ux, uz)) = xz_tile_coords(x, z) {
                        let tx = ux >> 3;
                        let tz = uz >> 3;
                        let bit = ((uz & 7) << 3) | (ux & 7);
                        self.xz_tiles[tz * TILE_SIDE + tx] |= 1u64 << bit;
                    } else {
                        self.oob_cols += 1;
                    }
                }
            }
        }
        if let Some(list) = self.centre_cells.get_mut(&cc) {
            list.push(slot);
        } else {
            let mut v = self.take_u32_vec();
            v.push(slot);
            self.centre_cells.insert(cc, v);
        }
        self.bump_centre_cell_epoch(cc);
    }

    #[inline]
    fn bump_centre_cell_epoch(&mut self, cc: [i32; 2]) {
        self.next_centre_epoch += 1;
        let epoch = self.next_centre_epoch;
        if let Some((ux, uz)) = xz_tile_coords(cc[0], cc[1]) {
            if self.centre_tile_epochs.is_empty() {
                self.centre_tile_epochs.resize(TILE_SIDE * TILE_SIDE, 0);
            }
            self.centre_tile_epochs[(uz >> 3) * TILE_SIDE + (ux >> 3)] = epoch;
        } else {
            self.oob_centre_epoch = epoch;
        }
    }

    #[inline]
    fn max_centre_tile_epoch(&self, c0: [i32; 2], c1: [i32; 2]) -> u64 {
        let Some((ux0, uz0)) = xz_tile_coords(c0[0], c0[1]) else {
            return self.next_centre_epoch;
        };
        let Some((ux1, uz1)) = xz_tile_coords(c1[0], c1[1]) else {
            return self.next_centre_epoch;
        };
        if self.centre_tile_epochs.is_empty() {
            return 0;
        }
        let tx0 = ux0 >> 3;
        let tx1 = ux1 >> 3;
        let tz0 = uz0 >> 3;
        let tz1 = uz1 >> 3;
        let mut max_ep = 0u64;
        for tz in tz0..=tz1 {
            let row = tz * TILE_SIDE;
            for tx in tx0..=tx1 {
                max_ep = max_ep.max(self.centre_tile_epochs[row + tx]);
            }
        }
        max_ep
    }

    fn remove_from_cells(&mut self, slot: u32) {
        let e = &self.entries[slot as usize];
        let (c0, c1, cc) = (e.c0, e.c1, e.centre_cell);
        for z in c0[2]..=c1[2] {
            for x in c0[0]..=c1[0] {
                for y in c0[1]..=c1[1] {
                    let mut empty = false;
                    if let Some(list) = self.cells.get_mut(&[x, y, z]) {
                        if let Some(pos) = list.iter().position(|&s| s == slot) {
                            list.swap_remove(pos);
                        }
                        empty = list.is_empty();
                    }
                    if empty {
                        if let Some(v) = self.cells.remove(&[x, y, z]) {
                            self.recycle_u32_vec(v);
                        }
                    }
                }
                let mut col_empty = false;
                if let Some(list) = self.col_spans.get_mut(&[x, z]) {
                    if let Some(pos) = list.iter().position(|ce| ce.slot == slot) {
                        list.swap_remove(pos);
                    }
                    col_empty = list.is_empty();
                }
                if col_empty {
                    if let Some(v) = self.col_spans.remove(&[x, z]) {
                        self.recycle_col_vec(v);
                    }
                    if let Some((ux, uz)) = xz_tile_coords(x, z) {
                        let tx = ux >> 3;
                        let tz = uz >> 3;
                        let bit = ((uz & 7) << 3) | (ux & 7);
                        self.xz_tiles[tz * TILE_SIDE + tx] &= !(1u64 << bit);
                    } else {
                        self.oob_cols = self.oob_cols.saturating_sub(1);
                    }
                }
            }
        }
        let mut cc_empty = false;
        if let Some(list) = self.centre_cells.get_mut(&cc) {
            if let Some(pos) = list.iter().position(|&s| s == slot) {
                list.swap_remove(pos);
            }
            cc_empty = list.is_empty();
        }
        if cc_empty {
            if let Some(v) = self.centre_cells.remove(&cc) {
                self.recycle_u32_vec(v);
            }
        }
        self.bump_centre_cell_epoch(cc);
    }

    #[inline]
    fn alloc_gen(&mut self) -> u64 {
        self.next_entry_gen = self.next_entry_gen.wrapping_add(1).max(1);
        self.next_entry_gen
    }

    #[inline]
    fn push_slot_event(&mut self, slot: u32) {
        self.slot_events.push(slot);
        if self.slot_events.len() > 131_072 {
            self.slot_events.drain(..65_536);
            self.slot_event_base += 65_536;
        }
    }

    #[inline]
    pub(super) fn current_event_seq(&self) -> u64 {
        self.slot_event_base + self.slot_events.len() as u64
    }

    #[inline]
    fn push_frag_parkable(&mut self, f: &Fragment, slot: u32) {
        let idx = self.frag_parkable_packed.len();
        let val = pack_parkable_slot(f, slot);
        self.frag_parkable_packed.push(val);
        let chunk = idx / 256;
        if chunk >= self.chunk_parkable.len() {
            self.chunk_parkable.resize(chunk + 1, 0);
        }
        if val != PACKED_NOT_PARKABLE {
            self.parkable_total += 1;
            self.chunk_parkable[chunk] += 1;
        }
    }

    #[inline]
    fn set_frag_parkable(&mut self, idx: usize, f: &Fragment, slot: u32) {
        let old_ok = self.frag_parkable_packed[idx] != PACKED_NOT_PARKABLE;
        let new_val = pack_parkable_slot(f, slot);
        let new_ok = new_val != PACKED_NOT_PARKABLE;
        self.frag_parkable_packed[idx] = new_val;
        let chunk = idx / 256;
        match (old_ok, new_ok) {
            (true, false) => {
                self.parkable_total -= 1;
                self.chunk_parkable[chunk] -= 1;
            }
            (false, true) => {
                self.parkable_total += 1;
                self.chunk_parkable[chunk] += 1;
            }
            _ => {}
        }
    }

    fn recompute_chunk_parkable_from(&mut self, first_idx: usize) {
        let first_chunk = first_idx / 256;
        if first_chunk == 0 {
            self.parkable_total = 0;
            self.chunk_parkable.clear();
            self.chunk_parkable
                .resize(self.frag_parkable_packed.len().div_ceil(256), 0);
            for (idx, &val) in self.frag_parkable_packed.iter().enumerate() {
                if val != PACKED_NOT_PARKABLE {
                    self.parkable_total += 1;
                    self.chunk_parkable[idx / 256] += 1;
                }
            }
            return;
        }
        let new_chunks = self.frag_parkable_packed.len().div_ceil(256);
        let removed_sum: usize = self
            .chunk_parkable
            .get(first_chunk..)
            .map_or(0, |s| s.iter().map(|&c| usize::from(c)).sum());
        self.parkable_total = self.parkable_total.saturating_sub(removed_sum);
        self.chunk_parkable.resize(new_chunks, 0);
        if first_chunk < new_chunks {
            self.chunk_parkable[first_chunk..].fill(0);
            let start = first_chunk * 256;
            for (offset, &val) in self.frag_parkable_packed[start..].iter().enumerate() {
                if val != PACKED_NOT_PARKABLE {
                    self.parkable_total += 1;
                    self.chunk_parkable[(start + offset) / 256] += 1;
                }
            }
        }
    }

    pub(super) fn alloc_entry(
        &mut self,
        frag_idx: u32,
        f: &Fragment,
        pile_key: Option<RestingPile>,
        publish_now: bool,
    ) -> u32 {
        let (lo, hi, reach) = compute_world_box_and_reach(f);
        if reach > self.max_piece_reach {
            self.max_piece_reach = reach;
        }
        let (c0, c1) = settled_cells(lo, hi);
        let centre_cell = centre_cell_of(f.position);
        let shape_idx = if needs_settled_shape(f) {
            self.alloc_shape(SettledShape::new(f))
        } else {
            u32::MAX
        };
        let mut flags = FLAG_ALIVE;
        if publish_now {
            flags |= FLAG_PUBLISHED;
        }
        if f.parkable() {
            flags |= FLAG_PARKABLE;
        }
        if f.chunk.is_none() && f.shape != 0 {
            flags |= FLAG_HAS_SHAPE;
        }
        let gen = self.alloc_gen();
        let entry = SettledEntry {
            lo,
            hi,
            position: f.position,
            id: f.id,
            gen,
            suspect_gen: gen,
            reach,
            pile_key,
            c0,
            c1,
            centre_cell,
            frag_idx,
            shape_idx,
            material: f.material,
            flags,
        };
        let slot = if let Some(s) = self.free_entries.pop() {
            self.entries[s as usize] = entry;
            s
        } else {
            let s = self.entries.len() as u32;
            self.entries.push(entry);
            s
        };
        self.suspect.push(slot, gen, f.id);
        self.push_slot_event(slot);
        self.unclamped_slots.push(slot);
        if publish_now {
            self.insert_into_cells(slot);
        }
        if f.velocity != V3::ZERO {
            self.resting_nonzero_vel.push(slot);
        }
        slot
    }

    pub(super) fn free_entry(&mut self, slot: u32, dirty_above: bool) {
        let (was_published, old_lo, old_hi, shape_idx) = {
            let e = &self.entries[slot as usize];
            if !e.is_alive() {
                return;
            }
            (e.is_published(), e.lo, e.hi, e.shape_idx)
        };
        if was_published {
            self.remove_from_cells(slot);
        }
        self.free_shape(shape_idx);
        self.entries[slot as usize].flags = 0;
        self.entries[slot as usize].gen = 0;
        self.entries[slot as usize].suspect_gen = 0;
        self.entries[slot as usize].pile_key = None;
        self.free_entries.push(slot);
        self.push_slot_event(slot);
        if let Some(pos) = self.resting_nonzero_vel.iter().position(|&s| s == slot) {
            self.resting_nonzero_vel.swap_remove(pos);
        }
        if dirty_above && was_published {
            self.dirty_above_piece_box(old_lo, old_hi);
        }
    }

    pub(super) fn update_entry_in_place(
        &mut self,
        slot: u32,
        frag_idx: u32,
        f: &Fragment,
        pile_key: Option<RestingPile>,
    ) {
        let (was_published, old_lo, old_hi, old_shape_idx) = {
            let e = &self.entries[slot as usize];
            (e.is_published(), e.lo, e.hi, e.shape_idx)
        };
        if was_published {
            self.remove_from_cells(slot);
        }
        self.free_shape(old_shape_idx);
        let (lo, hi, reach) = compute_world_box_and_reach(f);
        if reach > self.max_piece_reach {
            self.max_piece_reach = reach;
        }
        let (c0, c1) = settled_cells(lo, hi);
        let centre_cell = centre_cell_of(f.position);
        let shape_idx = if needs_settled_shape(f) {
            self.alloc_shape(SettledShape::new(f))
        } else {
            u32::MAX
        };
        let gen = self.alloc_gen();
        {
            let e = &mut self.entries[slot as usize];
            e.lo = lo;
            e.hi = hi;
            e.position = f.position;
            e.id = f.id;
            e.gen = gen;
            e.reach = reach;
            e.pile_key = pile_key;
            e.c0 = c0;
            e.c1 = c1;
            e.centre_cell = centre_cell;
            e.frag_idx = frag_idx;
            e.shape_idx = shape_idx;
            e.material = f.material;
            e.flags &= !(FLAG_VERIFIED | FLAG_PARKABLE | FLAG_HAS_SHAPE);
            if f.parkable() {
                e.flags |= FLAG_PARKABLE;
            }
            if f.chunk.is_none() && f.shape != 0 {
                e.flags |= FLAG_HAS_SHAPE;
            }
            e.suspect_gen = gen;
            self.suspect.push(slot, gen, f.id);
        }
        self.push_slot_event(slot);
        self.unclamped_slots.push(slot);
        if was_published {
            self.insert_into_cells(slot);
            self.dirty_above_piece_box(old_lo, old_hi);
            self.dirty_above_piece_box(lo, hi);
        }
        let has_vel = f.velocity != V3::ZERO;
        let in_vel = self.resting_nonzero_vel.contains(&slot);
        if has_vel && !in_vel {
            self.resting_nonzero_vel.push(slot);
        } else if !has_vel && in_vel {
            if let Some(pos) = self.resting_nonzero_vel.iter().position(|&s| s == slot) {
                self.resting_nonzero_vel.swap_remove(pos);
            }
        }
    }

    pub(super) fn pile_insert(&mut self, key: RestingPile, slot: u32) {
        if let Some(list) = self.pile_members.get_mut(&key) {
            list.push(slot);
        } else {
            let mut v = self.take_u32_vec();
            v.push(slot);
            self.pile_members.insert(key, v);
        }
        self.dirty_piles.insert(key);
    }

    pub(super) fn pile_remove(&mut self, key: RestingPile, slot: u32) {
        let mut empty = false;
        if let Some(list) = self.pile_members.get_mut(&key) {
            if let Some(pos) = list.iter().position(|&s| s == slot) {
                list.swap_remove(pos);
            }
            empty = list.is_empty();
        }
        if empty {
            if let Some(v) = self.pile_members.remove(&key) {
                self.recycle_u32_vec(v);
            }
        } else {
            self.dirty_piles.insert(key);
        }
    }

    pub fn is_ready_for_rubble(&self, fragments: &[Fragment]) -> bool {
        if !self.initialized
            || self.pending.has_ops
            || self.frag_meta.len() != fragments.len()
            || self.frag_parkable_packed.len() != fragments.len()
            || self.entries.len() > PACKED_SLOT_MASK as usize
        {
            return false;
        }
        if fragments.len() <= 4096 {
            if self.small_snapshots.len() != fragments.len() {
                return false;
            }
            for (s, f) in self.small_snapshots.iter().zip(fragments.iter()) {
                if !s.matches_fragment(f) {
                    return false;
                }
            }
        }
        true
    }

    #[inline]
    pub(super) fn get_phase_moving(&self, frag_idx: u32) -> Option<&MovingPieceInfo> {
        let slot = *self.frag_moving_slot.get(frag_idx as usize)?;
        (slot != u32::MAX).then(|| &self.phase_moving_infos[slot as usize])
    }

    fn clear_phase_moving(&mut self) {
        for info in self.phase_moving_infos.drain(..) {
            if let Some(s) = self.frag_moving_slot.get_mut(info.frag_idx as usize) {
                *s = u32::MAX;
            }
        }
    }

    /// Flush any deferred `SettledGrid` updates held frozen across `step_molten_interacting`.
    pub fn flush_post_step(&mut self, fragments: &[Fragment]) {
        self.debris_phase_open = false;
        self.clear_phase_moving();
        if !self.pending.has_ops {
            return;
        }
        let woke = std::mem::take(&mut self.pending.woke_slots);
        let donors = std::mem::take(&mut self.pending.merged_donor_slots);
        let mut heads = std::mem::take(&mut self.pending.merged_head_slots);
        let landed = std::mem::take(&mut self.pending.landed_slots);
        self.pending.has_ops = false;

        heads.sort_unstable();
        heads.dedup();

        for &slot in &woke {
            self.free_entry(slot, true);
        }
        for &slot in &donors {
            self.free_entry(slot, true);
        }
        for &slot in &heads {
            if self.entries.get(slot as usize).is_some_and(SettledEntry::is_alive) {
                let (frag_idx, pk) = {
                    let e = &self.entries[slot as usize];
                    (e.frag_idx, e.pile_key)
                };
                if let Some(f) = fragments.get(frag_idx as usize) {
                    self.update_entry_in_place(slot, frag_idx, f, pk);
                }
            }
        }
        for &slot in &landed {
            let publish = self
                .entries
                .get(slot as usize)
                .is_some_and(|e| e.is_alive() && !e.is_published());
            if publish {
                self.entries[slot as usize].flags |= FLAG_PUBLISHED;
                self.insert_into_cells(slot);
                self.push_slot_event(slot);
                let e = &self.entries[slot as usize];
                let (lo, hi) = (e.lo, e.hi);
                self.dirty_above_piece_box(lo, hi);
            }
        }

        self.pending.woke_slots = woke;
        self.pending.woke_slots.clear();
        self.pending.merged_donor_slots = donors;
        self.pending.merged_donor_slots.clear();
        self.pending.merged_head_slots = heads;
        self.pending.merged_head_slots.clear();
        self.pending.landed_slots = landed;
        self.pending.landed_slots.clear();
    }

    /// Cold rebuild from `fragments` (used on first tick after restore/load or
    /// when a unit test mutates `b.fragments` out-of-band).
    pub fn rebuild_cold(&mut self, fragments: &[Fragment], pile_cell: u32) {
        self.initialized = true;
        self.cold_epoch += 1;
        self.slot_event_base = 0;
        self.slot_events.clear();
        self.entries.clear();
        self.free_entries.clear();
        self.shapes.clear();
        self.free_shapes.clear();
        self.cells.clear();
        self.centre_cells.clear();
        self.next_centre_epoch = 0;
        if !self.centre_tile_epochs.is_empty() {
            self.centre_tile_epochs.fill(0);
        }
        self.oob_centre_epoch = 0;
        self.col_spans.clear();
        if !self.xz_tiles.is_empty() {
            self.xz_tiles.fill(0);
        }
        self.oob_cols = 0;
        self.max_piece_reach = Fx::ZERO;
        self.suspect.clear();
        self.frag_meta.clear();
        self.small_snapshots.clear();
        self.frag_parkable_packed.clear();
        self.parkable_total = 0;
        self.chunk_parkable.clear();
        self.chunk_slots.clear();
        self.carry_cache.clear();
        self.last_clamped_columns = None;
        self.unclamped_slots.clear();
        self.active_flying.clear();
        self.resting_nonzero_vel.clear();
        self.phase_moving_infos.clear();
        self.frag_moving_slot.fill(u32::MAX);
        self.pile_members.clear();
        self.dirty_piles.clear();
        self.pile_cell = pile_cell;
        self.all_piles_dirty = false;
        self.pending.clear();

        let sorted_ids = fragments.windows(2).all(|w| w[0].id < w[1].id);
        self.max_seen_id = fragments.iter().map(|f| f.id).max().unwrap_or(0);
        self.has_unique_ids = if sorted_ids {
            true
        } else {
            let mut seen: FxLookup<u64, ()> = FxLookup::with_capacity(fragments.len());
            fragments.iter().all(|f| seen.insert(f.id, ()).is_none())
        };

        self.live_held_bits.fill(0);
        self.oob_held.clear();
        self.has_unique_held = true;
        for f in fragments {
            self.register_live_held(f.held);
            if !self.has_unique_held {
                break;
            }
        }

        let keep_small = fragments.len() <= 4096;
        let grid = PileGrid::new(pile_cell);
        self.frag_meta.reserve(fragments.len());
        if keep_small {
            self.small_snapshots.reserve(fragments.len());
        }
        self.frag_parkable_packed.reserve(fragments.len());
        self.chunk_parkable.resize(fragments.len().div_ceil(256), 0);
        for (i, f) in fragments.iter().enumerate() {
            if keep_small {
                self.small_snapshots.push(SmallPoolSnapshot::from_fragment(f));
            }
            if f.chunk.is_some() {
                self.chunk_slots.push(i as u32);
            }
            if f.resting {
                let key = pile_key_of(f, &grid);
                let slot = self.alloc_entry(i as u32, f, key, true);
                if let Some(k) = key {
                    self.pile_insert(k, slot);
                }
                self.frag_meta.push(FragSyncMeta::from_fragment(f, slot));
                self.push_frag_parkable(f, slot);
            } else {
                self.active_flying.push(i as u32);
                self.frag_meta
                    .push(FragSyncMeta::from_fragment(f, NO_SLOT));
                self.push_frag_parkable(f, NO_SLOT);
            }
        }
    }

    fn rebuild_piles_only(&mut self, fragments: &[Fragment], pile_cell: u32) {
        self.pile_members.clear();
        self.dirty_piles.clear();
        self.pile_cell = pile_cell;
        self.all_piles_dirty = false;
        let grid = PileGrid::new(pile_cell);
        for (i, f) in fragments.iter().enumerate() {
            let slot = self.frag_meta[i].settled_slot;
            if slot != NO_SLOT && f.resting {
                let key = pile_key_of(f, &grid);
                self.entries[slot as usize].pile_key = key;
                if let Some(k) = key {
                    self.pile_insert(k, slot);
                }
            }
        }
    }

    pub fn mark_all_piles_dirty(&mut self) {
        for e in &self.entries {
            if e.is_alive() {
                if let Some(k) = e.pile_key {
                    self.dirty_piles.insert(k);
                }
            }
        }
    }

    /// Synchronize `SettledIndexState` with `fragments`:
    /// - Flushes any deferred post-step ops.
    /// - Detects out-of-band test mutations when `fragments.len() <= 4096`.
    /// - Ingests newly appended `fragments[synced_len..]` in `O(new_births)`.
    pub fn ensure_synced(&mut self, fragments: &[Fragment], pile_cell: u32) {
        self.flush_post_step(fragments);
        let eff_cell = if pile_cell == 0 {
            if self.pile_cell == 0 {
                4
            } else {
                self.pile_cell
            }
        } else {
            pile_cell
        };
        if !self.initialized || fragments.len() < self.frag_meta.len() {
            self.rebuild_cold(fragments, eff_cell);
            return;
        }
        if pile_cell != 0 && self.pile_cell != pile_cell {
            self.pile_cell = pile_cell;
            self.all_piles_dirty = true;
        }

        let synced_len = self.frag_meta.len();
        let has_retained_small =
            synced_len > 0 && self.small_snapshots.len() == synced_len;
        if fragments.len() <= 4096 || has_retained_small {
            if self.small_snapshots.len() != synced_len {
                self.small_snapshots.clear();
                self.small_snapshots.reserve(synced_len);
                for f in &fragments[..synced_len] {
                    self.small_snapshots.push(SmallPoolSnapshot::from_fragment(f));
                }
            }
            let mut structural_mismatch = false;
            let mut inplace_diffs = Vec::new();
            for i in 0..synced_len {
                let s = &self.small_snapshots[i];
                let f = &fragments[i];
                if s.id != f.id || self.frag_meta[i].held != f.held {
                    structural_mismatch = true;
                    break;
                }
                if !s.matches_fragment(f) {
                    inplace_diffs.push(i);
                }
            }
            if structural_mismatch {
                self.rebuild_cold(fragments, eff_cell);
                return;
            }
            if !inplace_diffs.is_empty() {
                let grid = PileGrid::new(self.pile_cell);
                let mut flying_dirty = false;
                for i in inplace_diffs {
                    let f = &fragments[i];
                    let old_meta = self.frag_meta[i];
                    let old_resting = old_meta.settled_slot != NO_SLOT;
                    if old_resting {
                        if let Some(old_k) = self.entries[old_meta.settled_slot as usize].pile_key {
                            self.pile_remove(old_k, old_meta.settled_slot);
                        }
                    }
                    match (old_resting, f.resting) {
                        (true, true) => {
                            let slot = old_meta.settled_slot;
                            let new_k = pile_key_of(f, &grid);
                            self.update_entry_in_place(slot, i as u32, f, new_k);
                            if let Some(k) = new_k {
                                self.pile_insert(k, slot);
                            }
                            self.frag_meta[i] = FragSyncMeta::from_fragment(f, slot);
                            self.set_frag_parkable(i, f, slot);
                        }
                        (true, false) => {
                            self.free_entry(old_meta.settled_slot, true);
                            flying_dirty = true;
                            self.frag_meta[i] = FragSyncMeta::from_fragment(f, NO_SLOT);
                            self.set_frag_parkable(i, f, NO_SLOT);
                        }
                        (false, true) => {
                            let new_k = pile_key_of(f, &grid);
                            let slot = self.alloc_entry(i as u32, f, new_k, true);
                            if let Some(k) = new_k {
                                self.pile_insert(k, slot);
                            }
                            flying_dirty = true;
                            self.frag_meta[i] = FragSyncMeta::from_fragment(f, slot);
                            self.set_frag_parkable(i, f, slot);
                        }
                        (false, false) => {
                            self.frag_meta[i] = FragSyncMeta::from_fragment(f, NO_SLOT);
                            self.set_frag_parkable(i, f, NO_SLOT);
                        }
                    }
                    if fragments.len() <= 4096 {
                        self.small_snapshots[i] = SmallPoolSnapshot::from_fragment(f);
                    }
                }
                if flying_dirty {
                    self.active_flying.clear();
                    for (i, m) in self.frag_meta.iter().enumerate() {
                        if m.settled_slot == NO_SLOT {
                            self.active_flying.push(i as u32);
                        }
                    }
                }
                self.chunk_slots.clear();
                for (i, f) in fragments[..synced_len].iter().enumerate() {
                    if f.chunk.is_some() {
                        self.chunk_slots.push(i as u32);
                    }
                }
            }
            if fragments.len() > 4096 {
                self.small_snapshots = Vec::new();
            }
        } else {
            if !self.small_snapshots.is_empty() {
                self.small_snapshots = Vec::new();
            }
            if synced_len > 0
                && (self.frag_meta[0].held != fragments[0].held
                    || self.frag_meta[synced_len - 1].held != fragments[synced_len - 1].held)
            {
                self.rebuild_cold(fragments, eff_cell);
                return;
            }
        }

        if synced_len < fragments.len() {
            let keep_small = fragments.len() <= 4096;
            let grid = PileGrid::new(self.pile_cell);
            self.frag_meta.reserve(fragments.len() - synced_len);
            if keep_small {
                self.small_snapshots.reserve(fragments.len() - synced_len);
            }
            self.frag_parkable_packed
                .reserve(fragments.len() - synced_len);
            let mut check_unique_slow = false;
            for (i, f) in fragments.iter().enumerate().skip(synced_len) {
                if keep_small {
                    self.small_snapshots.push(SmallPoolSnapshot::from_fragment(f));
                }
                if f.chunk.is_some() {
                    self.chunk_slots.push(i as u32);
                }
                if self.has_unique_ids {
                    if f.id > self.max_seen_id {
                        self.max_seen_id = f.id;
                    } else {
                        check_unique_slow = true;
                    }
                }
                self.register_live_held(f.held);
                if f.resting {
                    let key = pile_key_of(f, &grid);
                    let slot = self.alloc_entry(i as u32, f, key, true);
                    if let Some(k) = key {
                        self.pile_insert(k, slot);
                    }
                    self.frag_meta.push(FragSyncMeta::from_fragment(f, slot));
                    self.push_frag_parkable(f, slot);
                } else {
                    self.active_flying.push(i as u32);
                    self.frag_meta
                        .push(FragSyncMeta::from_fragment(f, NO_SLOT));
                    self.push_frag_parkable(f, NO_SLOT);
                }
            }
            if check_unique_slow && self.has_unique_ids {
                let mut seen: FxLookup<u64, ()> = FxLookup::with_capacity(fragments.len());
                self.has_unique_ids = fragments.iter().all(|f| seen.insert(f.id, ()).is_none());
            }
        }

        if self.all_piles_dirty {
            self.rebuild_piles_only(fragments, self.pile_cell);
        }
    }

    /// Observe standalone world/hulls when `step_fragments*` is called outside `BlastRange`.
    pub fn observe_standalone_env(&mut self, world: &voxel::World, hulls: &[Hull<'_>]) {
        let edits = world.edits();
        let sig = (world.mutation_epoch(), world.flush_epoch());
        match self.standalone_world_sig {
            None => {
                if sig.0 > 1 && edits.is_empty() {
                    self.invalidate_all_support_verified();
                } else {
                    self.notify_world_edits(edits);
                }
                self.standalone_world_sig = Some(sig);
            }
            Some((prev_mut, prev_fl)) => {
                if sig.0 != prev_mut {
                    if sig.1 == prev_fl.wrapping_add(1) && !edits.is_empty() {
                        self.notify_world_edits(edits);
                    } else {
                        self.invalidate_all_support_verified();
                        if !edits.is_empty() {
                            self.notify_world_edits(edits);
                        }
                    }
                }
                self.standalone_world_sig = Some(sig);
            }
        }

        let prev_boxes = std::mem::take(&mut self.prev_standalone_hull_boxes);
        for &(lo, hi) in &prev_boxes {
            self.dirty_world_box(lo, hi);
        }
        let mut next_boxes = prev_boxes;
        next_boxes.clear();
        for h in hulls {
            let (lo, hi) = hull_dirty_world_box(h);
            self.dirty_world_box(lo, hi);
            next_boxes.push((lo, hi));
        }
        self.prev_standalone_hull_boxes = next_boxes;
    }

    /// Return `Ok((synced_len, prefix_checked))` when `fragments[..synced_len]` is live,
    /// outside an open debris-translation window, and matches `fragments`, or
    /// `Err(prefix_checked)` with the number of prefix items inspected before failing.
    #[inline]
    pub(super) fn synced_prefix_if_valid(&self, fragments: &[Fragment]) -> Result<(usize, usize), usize> {
        let synced_len = self.frag_meta.len();
        if !self.initialized
            || self.debris_phase_open
            || self.pending.has_ops
            || synced_len != self.frag_parkable_packed.len()
            || synced_len > fragments.len()
        {
            return Err(0);
        }
        if synced_len <= 4096 {
            if synced_len == 0 {
                return Ok((0, 0));
            }
            if self.small_snapshots.len() != synced_len {
                return Err(0);
            }
            for (checked, (s, f)) in self
                .small_snapshots
                .iter()
                .zip(&fragments[..synced_len])
                .enumerate()
            {
                if !s.matches_fragment(f) {
                    return Err(checked + 1);
                }
            }
            return Ok((synced_len, synced_len));
        }
        if self.frag_meta[0].held != fragments[0].held {
            return Err(1);
        }
        if self.frag_meta[synced_len - 1].held != fragments[synced_len - 1].held {
            return Err(2);
        }
        Ok((synced_len, 2))
    }

    /// Exact read-only `O(tail)` pool count computation (`Ok((pools, items_scanned))`
    /// or `Err(prefix_checked_before_fallback)`).
    #[inline]
    pub(super) fn pool_counts_fast(
        &self,
        fragments: &[Fragment],
        max_resting: usize,
    ) -> Result<(FragmentPools, usize), usize> {
        if self.entries.len() > PACKED_SLOT_MASK as usize {
            return Err(0);
        }
        let (synced_len, prefix_checked) = self.synced_prefix_if_valid(fragments)?;
        let mut tail_flying = 0usize;
        let mut tail_parkable = 0usize;
        for f in &fragments[synced_len..] {
            tail_flying += usize::from(!f.resting);
            tail_parkable += usize::from(f.parkable());
        }
        let flying = self.active_flying.len() + tail_flying;
        let parked = (self.parkable_total + tail_parkable).min(max_resting);
        let working = fragments.len() - parked;
        Ok((
            FragmentPools {
                working,
                parked,
                flying,
            },
            prefix_checked + (fragments.len() - synced_len),
        ))
    }

    #[inline]
    pub(super) fn total_parkable_fast(&self, fragments: &[Fragment]) -> Result<usize, ()> {
        if self.entries.len() > PACKED_SLOT_MASK as usize {
            return Err(());
        }
        let (synced_len, _) = self.synced_prefix_if_valid(fragments).map_err(|_| ())?;
        let tail_parkable = fragments[synced_len..]
            .iter()
            .filter(|f| f.parkable())
            .count();
        Ok(self.parkable_total + tail_parkable)
    }

    #[inline]
    fn collect_hull_carried_slots(&self, h: &Hull<'_>) -> ([i32; 2], [i32; 2], Vec<u32>) {
        let (min_xz, max_xz) = h.footprint_box();
        let c0 = [
            min_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
            min_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
        ];
        let c1 = [
            max_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
            max_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
        ];
        let mut slots = Vec::new();
        for cz in c0[1]..=c1[1] {
            for cx in c0[0]..=c1[0] {
                let Some(list) = self.centre_cells.get(&[cx, cz]) else {
                    continue;
                };
                for &slot in list {
                    let e = &self.entries[slot as usize];
                    if e.is_published()
                        && e.position.x >= min_xz[0]
                        && e.position.x <= max_xz[0]
                        && e.position.z >= min_xz[1]
                        && e.position.z <= max_xz[1]
                        && h.carries(e.lo[1], e.position)
                    {
                        slots.push(slot);
                    }
                }
            }
        }
        (c0, c1, slots)
    }

    /// Uncached reference builder for `carried_words` and debug oracle checks.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn build_carried_mask(
        &self,
        hulls: &[Hull<'_>],
        words: &mut Vec<u64>,
        carried_slots_out: Option<&mut Vec<u32>>,
    ) {
        words.clear();
        if let Some(out) = carried_slots_out {
            out.clear();
            if hulls.is_empty() || self.centre_cells.is_empty() {
                return;
            }
            words.resize(self.entries.len().div_ceil(64), 0);
            for h in hulls {
                let (min_xz, max_xz) = h.footprint_box();
                let c0 = [
                    min_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                    min_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
                ];
                let c1 = [
                    max_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                    max_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
                ];
                for cz in c0[1]..=c1[1] {
                    for cx in c0[0]..=c1[0] {
                        let Some(list) = self.centre_cells.get(&[cx, cz]) else {
                            continue;
                        };
                        for &slot in list {
                            let w = &mut words[slot as usize / 64];
                            let bit = 1u64 << (slot % 64);
                            if *w & bit != 0 {
                                continue;
                            }
                            let e = &self.entries[slot as usize];
                            if e.is_published()
                                && e.position.x >= min_xz[0]
                                && e.position.x <= max_xz[0]
                                && e.position.z >= min_xz[1]
                                && e.position.z <= max_xz[1]
                                && h.carries(e.lo[1], e.position)
                            {
                                *w |= bit;
                                out.push(slot);
                            }
                        }
                    }
                }
            }
            return;
        }
        if hulls.is_empty() || self.centre_cells.is_empty() {
            return;
        }
        words.resize(self.entries.len().div_ceil(64), 0);
        for h in hulls {
            let (min_xz, max_xz) = h.footprint_box();
            let c0 = [
                min_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                min_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
            ];
            let c1 = [
                max_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                max_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
            ];
            for cz in c0[1]..=c1[1] {
                for cx in c0[0]..=c1[0] {
                    let Some(list) = self.centre_cells.get(&[cx, cz]) else {
                        continue;
                    };
                    for &slot in list {
                        let w = &mut words[slot as usize / 64];
                        let bit = 1u64 << (slot % 64);
                        if *w & bit != 0 {
                            continue;
                        }
                        let e = &self.entries[slot as usize];
                        if e.is_published()
                            && e.position.x >= min_xz[0]
                            && e.position.x <= max_xz[0]
                            && e.position.z >= min_xz[1]
                            && e.position.z <= max_xz[1]
                            && h.carries(e.lo[1], e.position)
                        {
                            *w |= bit;
                        }
                    }
                }
            }
        }
    }

    /// Cached + Rayon-parallel builder for `carried_words`, preserving 100% bit-exact
    /// `words` and canonical `carried_slots_out` order across `debris` and `rubble`.
    pub(crate) fn build_carried_mask_cached(
        &self,
        hulls: &[Hull<'_>],
        words: &mut Vec<u64>,
        mut carried_slots_out: Option<&mut Vec<u32>>,
        cache: &mut HullCarryCache,
    ) {
        words.clear();
        if let Some(out) = carried_slots_out.as_deref_mut() {
            out.clear();
        }
        if hulls.is_empty() || self.centre_cells.is_empty() {
            return;
        }
        cache.prepare(std::ptr::from_ref(self) as usize, self.cold_epoch);
        words.resize(self.entries.len().div_ceil(64), 0);

        let mut keys: Vec<Option<(HullCarryKey<'_>, u64)>> = Vec::with_capacity(hulls.len());
        let mut misses: Vec<usize> = Vec::new();
        let mut seen_units: Vec<u64> = Vec::new();
        let mut seen_gun = false;

        for (hi, h) in hulls.iter().enumerate() {
            let key_opt = h.solid.and_then(|Solid(v)| v.carry_cache_key()).filter(|k| {
                if k.unit_slot == u32::MAX {
                    let first = !seen_gun;
                    seen_gun = true;
                    first
                } else {
                    let word_idx = (k.unit_slot as usize) / 64;
                    let bit = 1u64 << (k.unit_slot % 64);
                    if seen_units.len() <= word_idx {
                        seen_units.resize(word_idx + 1, 0);
                    }
                    let first = seen_units[word_idx] & bit == 0;
                    seen_units[word_idx] |= bit;
                    first
                }
            });
            if let Some(key) = key_opt {
                let (min_xz, max_xz) = h.footprint_box();
                let c0 = [
                    min_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                    min_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
                ];
                let c1 = [
                    max_xz[0].to_int_trunc().div_euclid(SETTLED_CELL),
                    max_xz[1].to_int_trunc().div_euclid(SETTLED_CELL),
                ];
                let fp_epoch = self.max_centre_tile_epoch(c0, c1);
                let hit = cache
                    .get(key.unit_slot)
                    .is_some_and(|c| c.matches(h, &key, self.cold_epoch, fp_epoch));
                keys.push(Some((key, fp_epoch)));
                if !hit {
                    misses.push(hi);
                }
            } else {
                keys.push(None);
                misses.push(hi);
            }
        }

        let mut transient_slots: Vec<Option<Vec<u32>>> = vec![None; hulls.len()];
        if !misses.is_empty() {
            let computed: Vec<(usize, Vec<u32>)> =
                if misses.len() >= 2 && rayon::current_num_threads() > 1 {
                    misses
                        .par_iter()
                        .map(|&hi| (hi, self.collect_hull_carried_slots(&hulls[hi]).2))
                        .collect()
                } else {
                    misses
                        .iter()
                        .map(|&hi| (hi, self.collect_hull_carried_slots(&hulls[hi]).2))
                        .collect()
                };
            for (hi, slots) in computed {
                if let Some((key, fp_epoch)) = &keys[hi] {
                    cache
                        .get_mut(key.unit_slot)
                        .store(&hulls[hi], key, self.cold_epoch, *fp_epoch, &slots);
                } else {
                    transient_slots[hi] = Some(slots);
                }
            }
        }

        for hi in 0..hulls.len() {
            let hull_slots: &[u32] = if let Some((key, _)) = &keys[hi] {
                &cache.get(key.unit_slot).expect("populated").slots
            } else {
                transient_slots[hi].as_deref().expect("transient")
            };
            for &slot in hull_slots {
                let w = &mut words[slot as usize / 64];
                let bit = 1u64 << (slot % 64);
                if *w & bit == 0 {
                    *w |= bit;
                    if let Some(out) = carried_slots_out.as_deref_mut() {
                        out.push(slot);
                    }
                }
            }
        }

        #[cfg(debug_assertions)]
        {
            let mut ref_words = Vec::new();
            if let Some(out) = carried_slots_out.as_deref() {
                let mut ref_out = Vec::new();
                self.build_carried_mask(hulls, &mut ref_words, Some(&mut ref_out));
                assert_eq!(*words, ref_words, "cached carried_words diverged");
                assert_eq!(*out, ref_out, "cached carried_slots_out diverged");
            } else {
                self.build_carried_mask(hulls, &mut ref_words, None);
                assert_eq!(*words, ref_words, "cached carried_words diverged");
            }
        }
    }

    /// Apply `keep_fragments_on_map` while keeping `SettledGrid` + `PileIndex` exact!
    /// On steady ticks (`last_clamped_columns == Some(columns)`), runs in `O(flying + newly_born)`
    /// without scanning the `56 MB` resting fragment array.
    pub fn keep_fragments_on_map_synced(
        &mut self,
        fragments: &mut [Fragment],
        columns: [u32; 2],
        max_resting: usize,
    ) -> (FragmentPools, usize) {
        let last_x = Fx::from_int(columns[0] as i32).sub(Fx(1));
        let last_z = Fx::from_int(columns[1] as i32).sub(Fx(1));

        let sync_small = !self.small_snapshots.is_empty();
        if self.last_clamped_columns == Some(columns)
            && self.frag_parkable_packed.len() == fragments.len()
            && self.entries.len() <= PACKED_SLOT_MASK as usize
        {
            for &idx32 in &self.active_flying {
                let i = idx32 as usize;
                let f = &mut fragments[i];
                if f.position.x < Fx::ZERO
                    || f.position.x > last_x
                    || f.position.z < Fx::ZERO
                    || f.position.z > last_z
                    || f.position.y < Fx::ZERO
                {
                    let old_pos = f.position;
                    f.keep_on_map(columns);
                    if f.position != old_pos && sync_small {
                        self.small_snapshots[i].position = f.position;
                    }
                }
            }
            if !self.unclamped_slots.is_empty() {
                let mut unclamped = std::mem::take(&mut self.unclamped_slots);
                let mut clamped_resting = Vec::new();
                for &slot in &unclamped {
                    if self
                        .entries
                        .get(slot as usize)
                        .is_some_and(SettledEntry::is_alive)
                    {
                        let i = self.entries[slot as usize].frag_idx as usize;
                        let f = &mut fragments[i];
                        if f.position.x < Fx::ZERO
                            || f.position.x > last_x
                            || f.position.z < Fx::ZERO
                            || f.position.z > last_z
                            || f.position.y < Fx::ZERO
                        {
                            let old_pos = f.position;
                            f.keep_on_map(columns);
                            if f.position != old_pos && f.resting {
                                clamped_resting.push(i);
                            } else if f.position != old_pos && sync_small {
                                self.small_snapshots[i].position = f.position;
                            }
                        }
                    }
                }
                unclamped.clear();
                self.unclamped_slots = unclamped;
                if !clamped_resting.is_empty() {
                    clamped_resting.sort_unstable();
                    clamped_resting.dedup();
                    let grid = PileGrid::new(self.pile_cell);
                    for i in clamped_resting {
                        let f = &fragments[i];
                        let slot = self.frag_meta[i].settled_slot;
                        if slot != NO_SLOT && f.resting {
                            if let Some(old_k) = self.entries[slot as usize].pile_key {
                                self.pile_remove(old_k, slot);
                            }
                            let new_k = pile_key_of(f, &grid);
                            self.update_entry_in_place(slot, i as u32, f, new_k);
                            if let Some(k) = new_k {
                                self.pile_insert(k, slot);
                            }
                        }
                        if sync_small {
                            self.small_snapshots[i].position = f.position;
                        }
                    }
                    self.unclamped_slots.clear();
                }
            }

            let flying = self.active_flying.len();
            let (parked, parked_end) = if self.parkable_total == 0 || max_resting == 0 {
                (0, 0)
            } else if self.parkable_total <= max_resting {
                let last_batch = self
                    .chunk_parkable
                    .iter()
                    .rposition(|&c| c > 0)
                    .expect("nonempty parkable");
                let base = last_batch * 256;
                let end = (base + 256).min(self.frag_parkable_packed.len());
                let offset = self.frag_parkable_packed[base..end]
                    .iter()
                    .rposition(|&v| v != PACKED_NOT_PARKABLE)
                    .expect("nonempty parkable block");
                (self.parkable_total, base + offset + 1)
            } else {
                let mut seen = 0usize;
                let mut target_end = 0usize;
                for (batch, &c_park) in self.chunk_parkable.iter().enumerate() {
                    let c = usize::from(c_park);
                    if c == 0 {
                        continue;
                    }
                    if seen + c < max_resting {
                        seen += c;
                        continue;
                    }
                    let needed = max_resting - seen;
                    let base = batch * 256;
                    let end = (base + 256).min(self.frag_parkable_packed.len());
                    let mut local = 0usize;
                    for (offset, &val) in self.frag_parkable_packed[base..end].iter().enumerate() {
                        if val != PACKED_NOT_PARKABLE {
                            local += 1;
                            if local == needed {
                                target_end = base + offset + 1;
                                break;
                            }
                        }
                    }
                    break;
                }
                (max_resting, target_end)
            };
            return (
                FragmentPools {
                    working: fragments.len() - parked,
                    parked,
                    flying,
                },
                parked_end,
            );
        }

        let mut clamped_indices = Vec::new();
        let (pool, parked_end) = if fragments.len() < 1024 {
            let (mut flying, mut parked, mut parked_end) = (0, 0, 0);
            for (i, f) in fragments.iter_mut().enumerate() {
                flying += usize::from(!f.resting);
                if parked < max_resting && f.parkable() {
                    parked += 1;
                    parked_end = i + 1;
                }
                let old_pos = f.position;
                f.keep_on_map(columns);
                if f.position != old_pos {
                    clamped_indices.push(i);
                }
            }
            (
                FragmentPools {
                    working: fragments.len() - parked,
                    parked,
                    flying,
                },
                parked_end,
            )
        } else {
            let stats: Vec<(usize, usize, u16, Vec<usize>)> = fragments
                .par_chunks_mut(256)
                .enumerate()
                .map(|(batch, chunk)| {
                    let (mut c_fly, mut c_park, mut last_park) = (0usize, 0usize, 0u16);
                    let mut c_clamped = Vec::new();
                    for (offset, f) in chunk.iter_mut().enumerate() {
                        c_fly += usize::from(!f.resting);
                        if f.parkable() {
                            c_park += 1;
                            last_park = offset as u16;
                        }
                        if f.position.x < Fx::ZERO
                            || f.position.x > last_x
                            || f.position.z < Fx::ZERO
                            || f.position.z > last_z
                            || f.position.y < Fx::ZERO
                        {
                            let old_pos = f.position;
                            f.keep_on_map(columns);
                            if f.position != old_pos {
                                c_clamped.push(batch * 256 + offset);
                            }
                        }
                    }
                    (c_fly, c_park, last_park, c_clamped)
                })
                .collect();
            let (mut flying, mut parked, mut parked_end) = (0usize, 0usize, 0usize);
            for (batch, (c_fly, c_park, last_park, c_clamped)) in stats.into_iter().enumerate() {
                flying += c_fly;
                if c_park > 0 && parked < max_resting {
                    if parked + c_park <= max_resting {
                        parked += c_park;
                        parked_end = batch * 256 + usize::from(last_park) + 1;
                    } else {
                        let needed = max_resting - parked;
                        let mut seen = 0usize;
                        let base = batch * 256;
                        let end = (base + 256).min(fragments.len());
                        for (offset, f) in fragments[base..end].iter().enumerate() {
                            if f.parkable() {
                                seen += 1;
                                if seen == needed {
                                    parked = max_resting;
                                    parked_end = base + offset + 1;
                                    break;
                                }
                            }
                        }
                    }
                }
                clamped_indices.extend(c_clamped);
            }
            (
                FragmentPools {
                    working: fragments.len() - parked,
                    parked,
                    flying,
                },
                parked_end,
            )
        };

        if !clamped_indices.is_empty() {
            let grid = PileGrid::new(self.pile_cell);
            for i in clamped_indices {
                let f = &fragments[i];
                let slot = self.frag_meta[i].settled_slot;
                if slot != NO_SLOT && f.resting {
                    if let Some(old_k) = self.entries[slot as usize].pile_key {
                        self.pile_remove(old_k, slot);
                    }
                    let new_k = pile_key_of(f, &grid);
                    self.update_entry_in_place(slot, i as u32, f, new_k);
                    if let Some(k) = new_k {
                        self.pile_insert(k, slot);
                    }
                }
                if sync_small {
                    self.small_snapshots[i].position = f.position;
                }
            }
        }
        self.last_clamped_columns = Some(columns);
        self.unclamped_slots.clear();
        (pool, parked_end)
    }

    /// Prepare frozen phase state for `step_fragments_kernel` + `step_molten_interacting`,
    /// returning sorted unique candidate fragment indices for `debris_wake`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_debris_phase(
        &mut self,
        fragments: &[Fragment],
        hulls: &[Hull<'_>],
        tick: u64,
        t: &Blast,
        damage_waiting: bool,
        can_wake_resting: bool,
        can_wake_parked: bool,
        parked_end: usize,
        task: &(impl Fn(usize, &'static str) + Sync),
    ) -> (Vec<u32>, usize) {
        // 1. Compute `carried` mask for `hulls`, and dirty both previous and current
        // carried piece boxes (+0.5 Y) so riders/neighbors above carried stones re-verify.
        {
            let _task = PhysicsTask::new(task, "physics_cells_begin", "physics_cells_end");
            let prev_carried = std::mem::take(&mut self.prev_debris_carried_boxes);
            for &(lo, hi) in &prev_carried {
                self.dirty_above_piece_box(lo, hi);
            }
            let mut carried_slots = Vec::new();
            let mut carried_words = std::mem::take(&mut self.phase_carried_words);
            let mut carry_cache = std::mem::take(&mut self.carry_cache);
            self.build_carried_mask_cached(
                hulls,
                &mut carried_words,
                Some(&mut carried_slots),
                &mut carry_cache,
            );
            self.carry_cache = carry_cache;
            self.phase_carried_words = carried_words;

            let mut next_carried = prev_carried;
            next_carried.clear();
            for &slot in &carried_slots {
                let (lo, hi) = {
                    let e = &self.entries[slot as usize];
                    (e.lo, e.hi)
                };
                self.dirty_above_piece_box(lo, hi);
                next_carried.push((lo, hi));
            }
            self.prev_debris_carried_boxes = next_carried;
        }

        // 2. Build `phase_moving` & `flying_want` for `active_flying` (+ rare `resting_nonzero_vel`).
        self.clear_phase_moving();
        if self.frag_moving_slot.len() < fragments.len() {
            self.frag_moving_slot.resize(fragments.len(), u32::MAX);
        }
        let mut want_ranges = {
            let parallel_boxes =
                self.active_flying.len() >= 1024 && rayon::current_num_threads() > 1;
            let build_one = |idx32: u32| -> (MovingPieceInfo, ([i32; 3], [i32; 3])) {
                let f = &fragments[idx32 as usize];
                let (old_lo, old_hi, _) = compute_world_box_and_reach(f);
                let (reach_c0, reach_c1) = SettledReach::Motion.cells(f, (old_lo, old_hi));
                let shape = needs_settled_shape(f).then(|| SettledShape::new(f));
                (
                    MovingPieceInfo {
                        frag_idx: idx32,
                        old_lo,
                        old_hi,
                        reach_c0,
                        reach_c1,
                        check_phase_want: false,
                        shape,
                    },
                    (reach_c0, reach_c1),
                )
            };
            let mut ranges =
                Vec::with_capacity(self.active_flying.len() + self.resting_nonzero_vel.len());
            if parallel_boxes {
                let groups: Vec<Vec<(MovingPieceInfo, ([i32; 3], [i32; 3]))>> = self
                    .active_flying
                    .par_chunks(128)
                    .map(|chunk| {
                        let _task =
                            PhysicsTask::new(task, "physics_boxes_begin", "physics_boxes_end");
                        chunk.iter().copied().map(build_one).collect()
                    })
                    .collect();
                self.phase_moving_infos.reserve(self.active_flying.len());
                for g in groups {
                    for (info, range) in g {
                        let m_slot = self.phase_moving_infos.len() as u32;
                        self.frag_moving_slot[info.frag_idx as usize] = m_slot;
                        self.phase_moving_infos.push(info);
                        ranges.push(range);
                    }
                }
            } else {
                let _task = PhysicsTask::new(task, "physics_boxes_begin", "physics_boxes_end");
                self.phase_moving_infos.reserve(self.active_flying.len());
                for &idx32 in &self.active_flying {
                    let (info, range) = build_one(idx32);
                    let m_slot = self.phase_moving_infos.len() as u32;
                    self.frag_moving_slot[idx32 as usize] = m_slot;
                    self.phase_moving_infos.push(info);
                    ranges.push(range);
                }
            }
            for &slot in &self.resting_nonzero_vel {
                let e = &self.entries[slot as usize];
                if e.is_published() && support_due(e.id, tick, t, damage_waiting) {
                    let f = &fragments[e.frag_idx as usize];
                    ranges.push(SettledReach::Motion.cells(f, (e.lo, e.hi)));
                }
            }
            ranges
        };
        let parallel_want = want_ranges.len() >= 1024 && rayon::current_num_threads() > 1;
        self.flying_want.clear_parallel(parallel_want);
        if !want_ranges.is_empty() {
            self.flying_want.build(&want_ranges, parallel_want, task);
        } else {
            let _task = PhysicsTask::new(task, "physics_queries_begin", "physics_queries_end");
        }
        want_ranges.clear();
        self.phase_tick = tick;
        self.phase_rest_period = t.rest_check_ticks.max(1);
        self.phase_damage_waiting = damage_waiting;
        self.phase_check_want = true;
        self.debris_phase_open = true;

        // 3. Collect wake candidates: when `can_wake_resting == false` (`init_room == 0`),
        // NO resting piece can wake or mark verified, so only `active_flying` can act!
        let _cand_task =
            PhysicsTask::new(task, "physics_candidates_begin", "physics_candidates_end");
        if !can_wake_resting {
            self.suspect.maybe_compact(&mut self.entries);
            let len = self.active_flying.len();
            return (self.active_flying.clone(), len);
        }

        let mut candidates = self.active_flying.clone();
        let period = t.rest_check_ticks.max(1);
        let due_suspect_count = self.suspect.collect_due(
            period,
            tick,
            t,
            damage_waiting,
            can_wake_parked,
            parked_end,
            fragments,
            &mut self.entries,
            &mut candidates,
        );

        if t.push_pct > 0 && !self.col_spans.is_empty() {
            let Self {
                xz_tiles,
                col_spans,
                oob_cols,
                entries,
                ..
            } = self;
            for h in hulls {
                if h.vel == [Fx::ZERO; 3] {
                    continue;
                }
                let (lo, hi) = hull_dirty_world_box(h);
                let (c0, c1) = settled_cells(lo, hi);
                for_each_slot_in_box(xz_tiles, col_spans, *oob_cols, c0, c1, |slot| {
                    let e = &entries[slot as usize];
                    if e.is_published() && (0..3).all(|a| lo[a] <= e.hi[a] && e.lo[a] <= hi[a]) {
                        let idx = e.frag_idx as usize;
                        let parked_asleep =
                            !can_wake_parked && idx < parked_end && fragments[idx].parkable();
                        if !parked_asleep {
                            candidates.push(e.frag_idx);
                        }
                    }
                });
            }
        }

        candidates.sort_unstable();
        candidates.dedup();
        let requests = self.active_flying.len() + due_suspect_count;
        (candidates, requests)
    }

    #[inline]
    pub(super) fn cell_in_phase_want(&self, [cx, cy, cz]: [i32; 3], t: &Blast) -> bool {
        if self.flying_want.word(cx, cz, cy.div_euclid(64)) & (1u64 << cy.rem_euclid(64)) != 0 {
            return true;
        }
        // `[e.c0 - 1, e.c1 + 1]` contains `[cx, cy, cz]` iff `[e.c0, e.c1]`
        // intersects `[cx - 1..=cx + 1, cy - 1..=cy + 1, cz - 1..=cz + 1]`.
        for z in (cz - 1)..=(cz + 1) {
            for x in (cx - 1)..=(cx + 1) {
                if !xz_col_occupied(&self.xz_tiles, self.oob_cols, x, z) {
                    continue;
                }
                for y in (cy - 1)..=(cy + 1) {
                    let Some(list) = self.cells.get(&[x, y, z]) else {
                        continue;
                    };
                    for &slot in list {
                        let e = &self.entries[slot as usize];
                        if e.is_published()
                            && support_due(e.id, self.phase_tick, t, self.phase_damage_waiting)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    #[inline]
    pub(super) fn entry_in_phase_want(&self, q_c0: [i32; 3], q_c1: [i32; 3], t: &Blast) -> bool {
        if self.flying_want.intersects(q_c0, q_c1) {
            return true;
        }
        // Exact geometric symmetry: `[e.c0 - 1, e.c1 + 1]` intersects `[q_c0, q_c1]`
        // iff `[e.c0, e.c1]` intersects `[q_c0 - 1, q_c1 + 1]`.
        let lo = q_c0.map(|v| v - 1);
        let hi = q_c1.map(|v| v + 1);
        for z in lo[2]..=hi[2] {
            for x in lo[0]..=hi[0] {
                if !xz_col_occupied(&self.xz_tiles, self.oob_cols, x, z) {
                    continue;
                }
                for y in lo[1]..=hi[1] {
                    let Some(list) = self.cells.get(&[x, y, z]) else {
                        continue;
                    };
                    for &slot in list {
                        let e = &self.entries[slot as usize];
                        if e.is_published()
                            && support_due(e.id, self.phase_tick, t, self.phase_damage_waiting)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Record a resting piece waking up during `debris_wake`.
    pub fn record_wake(&mut self, frag_idx: usize, f: &Fragment, was_due: bool, t: &Blast) {
        let slot = self.frag_meta[frag_idx].settled_slot;
        if slot != NO_SLOT {
            if let Some(old_k) = self.entries[slot as usize].pile_key.take() {
                self.pile_remove(old_k, slot);
            }
            let (old_lo, old_hi, c0, c1, is_carried) = {
                let e = &self.entries[slot as usize];
                let carried = self
                    .phase_carried_words
                    .get(slot as usize / 64)
                    .is_some_and(|&w| w & (1u64 << (slot % 64)) != 0);
                (e.lo, e.hi, e.c0, e.c1, carried)
            };
            // Preserve exact `Settled::for_phase_into` shape & want eligibility for pushed non-due pieces!
            let in_want = was_due || self.entry_in_phase_want(c0, c1, t);
            let has_shape = (was_due || (!is_carried && in_want)) && needs_settled_shape(f);
            let shape = has_shape.then(|| SettledShape::new(f));
            let (reach_c0, reach_c1) = if was_due {
                (c0.map(|v| v - 1), c1.map(|v| v + 1))
            } else {
                // Empty reach forces `check_phase_want` against actual `want` in `hit_impl`.
                ([1, 1, 1], [0, 0, 0])
            };
            if self.frag_moving_slot.len() <= frag_idx {
                self.frag_moving_slot.resize(frag_idx + 1, u32::MAX);
            }
            let m_slot = self.phase_moving_infos.len() as u32;
            self.frag_moving_slot[frag_idx] = m_slot;
            self.phase_moving_infos.push(MovingPieceInfo {
                frag_idx: frag_idx as u32,
                old_lo,
                old_hi,
                reach_c0,
                reach_c1,
                check_phase_want: !was_due,
                shape,
            });
            self.pending.has_ops = true;
            self.pending.woke_slots.push(slot);
            self.frag_meta[frag_idx].settled_slot = NO_SLOT;
        }
        if let Some(s) = self.small_snapshots.get_mut(frag_idx) {
            *s = SmallPoolSnapshot::from_fragment(f);
        }
        self.set_frag_parkable(frag_idx, f, NO_SLOT);
    }

    /// Update `active_flying` + newly landed pieces right after `debris_translate`.
    pub fn finish_translate(
        &mut self,
        fragments: &[Fragment],
        next_flying: Vec<u32>,
        landed_indices: &[u32],
    ) {
        self.clear_phase_moving();
        self.active_flying = next_flying;
        let sync_small = !self.small_snapshots.is_empty();
        if sync_small {
            for &idx32 in &self.active_flying {
                let i = idx32 as usize;
                self.small_snapshots[i] = SmallPoolSnapshot::from_fragment(&fragments[i]);
            }
        }
        if !landed_indices.is_empty() {
            let grid = PileGrid::new(self.pile_cell);
            self.pending.has_ops = true;
            for &idx32 in landed_indices {
                let i = idx32 as usize;
                let f = &fragments[i];
                let key = pile_key_of(f, &grid);
                let slot = self.alloc_entry(idx32, f, key, false);
                if let Some(k) = key {
                    self.pile_insert(k, slot);
                }
                self.pending.landed_slots.push(slot);
                self.frag_meta[i] = FragSyncMeta::from_fragment(f, slot);
                if sync_small {
                    self.small_snapshots[i] = SmallPoolSnapshot::from_fragment(f);
                }
                self.set_frag_parkable(i, f, slot);
            }
        }
    }

    /// Populate `join_shards` from `dirty_piles` ONLY, preserving exact ascending
    /// `frag_idx` order per `RestingPile` key (`head < donor`).
    pub(super) fn take_dirty_pile_shards(
        &mut self,
        fragments: &[Fragment],
        shards: &mut [Vec<(RestingPile, usize)>; 8],
        parallel: bool,
        memo: &mut fragment_join_memo::Memo,
    ) -> bool {
        for s in shards.iter_mut() {
            s.clear();
        }
        if !memo.valid {
            self.mark_all_piles_dirty();
            memo.valid = true;
        } else if self.dirty_piles.is_empty() {
            #[cfg(test)]
            {
                memo.hits = memo.hits.wrapping_add(1);
            }
            return false;
        }
        if self.dirty_piles.is_empty() {
            return false;
        }

        let dirty = std::mem::take(&mut self.dirty_piles);
        let mut indices_buf: Vec<usize> = Vec::new();
        for key in dirty {
            let Some(slots) = self.pile_members.get(&key) else {
                continue;
            };
            if slots.len() < 2 {
                // Single-piece pile cannot produce any `(head, donor)` pair!
                continue;
            }
            indices_buf.clear();
            for &slot in slots {
                let e = &self.entries[slot as usize];
                if e.is_alive() {
                    let idx = e.frag_idx as usize;
                    if fragment_join::Geometry::of(&fragments[idx]).is_some() {
                        indices_buf.push(idx);
                    }
                }
            }
            if indices_buf.len() < 2 {
                continue;
            }
            indices_buf.sort_unstable();
            let hash = (key.0[0] as u32).wrapping_mul(0x9e3779b9).rotate_left(13)
                ^ (key.0[1] as u32).wrapping_mul(0xc2b2ae35)
                ^ (key.0[2] as u32).wrapping_mul(0x85ebca6b);
            let shard = if parallel { (hash >> 29) as usize } else { 0 };
            for &idx in &indices_buf {
                shards[shard].push((key, idx));
            }
        }
        shards.iter().any(|s| !s.is_empty())
    }

    /// Record a `(head, donor)` merge right after `shape.apply(to)`.
    pub fn record_merge(&mut self, head: usize, donor: usize, fragments: &[Fragment]) {
        let grid = PileGrid::new(self.pile_cell);

        // 1. Remove `donor`:
        let donor_slot = self.frag_meta[donor].settled_slot;
        if donor_slot != NO_SLOT {
            if let Some(dk) = self.entries[donor_slot as usize].pile_key.take() {
                self.pile_remove(dk, donor_slot);
            }
            if self.entries[donor_slot as usize].is_published() {
                self.pending.has_ops = true;
                self.pending.merged_donor_slots.push(donor_slot);
            } else {
                self.free_entry(donor_slot, false);
            }
            self.frag_meta[donor].settled_slot = NO_SLOT;
        }
        self.set_frag_parkable(donor, &fragments[donor], NO_SLOT);

        // 2. Update `head`:
        let f_head = &fragments[head];
        let head_slot = self.frag_meta[head].settled_slot;
        let new_hk = pile_key_of(f_head, &grid);
        let mut old_hk = None;
        if head_slot != NO_SLOT {
            old_hk = std::mem::replace(&mut self.entries[head_slot as usize].pile_key, new_hk);
            if let Some(ohk) = old_hk {
                self.pile_remove(ohk, head_slot);
            }
            if let Some(nhk) = new_hk {
                self.pile_insert(nhk, head_slot);
            }
            if self.entries[head_slot as usize].is_published() {
                self.pending.has_ops = true;
                self.pending.merged_head_slots.push(head_slot);
            } else {
                self.update_entry_in_place(head_slot, head as u32, f_head, new_hk);
            }
        }
        if let Some(ohk) = old_hk {
            if self.pile_members.contains_key(&ohk) {
                self.dirty_piles.insert(ohk);
            }
        }
        if let Some(nhk) = new_hk {
            self.dirty_piles.insert(nhk);
        }
        self.frag_meta[head] = FragSyncMeta::from_fragment(f_head, head_slot);
        if let Some(s) = self.small_snapshots.get_mut(head) {
            *s = SmallPoolSnapshot::from_fragment(f_head);
        }
        self.set_frag_parkable(head, f_head, head_slot);
    }

    /// Compact `frag_meta`, `active_flying`, and `SettledEntry.frag_idx` when
    /// fragments are removed by `held` set (`debris_compact` or `retire_reclaimed`).
    /// Returns `Some(first_removed_idx)` if any fragment matched `removed_held`,
    /// leaving `0..first_removed_idx` untouched in `O(len - first_removed_idx)`.
    pub fn compact_by_held(
        &mut self,
        fragments: &[Fragment],
        removed_held: &BTreeSet<u32>,
        retire_resting_entries: bool,
        hint_first_idx: Option<usize>,
    ) -> Option<usize> {
        if removed_held.is_empty() || fragments.is_empty() {
            return None;
        }
        debug_assert_eq!(fragments.len(), self.frag_meta.len());
        let min_h = *removed_held.first().expect("nonempty");
        let max_h = *removed_held.last().expect("nonempty");
        let mut lookup: Option<FxLookup<u32, ()>> = None;
        if removed_held.len() >= 8 {
            let mut m = FxLookup::with_capacity(removed_held.len());
            for &h in removed_held {
                m.insert(h, ());
            }
            lookup = Some(m);
        }
        let is_removed = |held: u32| -> bool {
            if held < min_h || held > max_h {
                return false;
            }
            if let Some(m) = &lookup {
                m.contains_key(&held)
            } else {
                removed_held.contains(&held)
            }
        };

        let first_removed = if self.has_unique_held {
            if let Some(hint) = hint_first_idx {
                if hint < self.frag_meta.len() && is_removed(self.frag_meta[hint].held) {
                    Some(hint)
                } else {
                    (0..self.frag_meta.len()).find(|&i| is_removed(self.frag_meta[i].held))
                }
            } else {
                (0..self.frag_meta.len()).find(|&i| is_removed(self.frag_meta[i].held))
            }
        } else {
            (0..self.frag_meta.len()).find(|&i| is_removed(self.frag_meta[i].held))
        }?;

        let sync_small = !self.small_snapshots.is_empty();
        self.active_flying
            .retain(|&idx| (idx as usize) < first_removed);
        self.chunk_slots
            .retain(|&idx| (idx as usize) < first_removed);

        let mut write = first_removed;
        for read in first_removed..fragments.len() {
            let meta = self.frag_meta[read];
            if is_removed(meta.held) {
                self.unregister_live_held(meta.held);
                if retire_resting_entries && meta.settled_slot != NO_SLOT {
                    if let Some(k) = self.entries[meta.settled_slot as usize].pile_key.take() {
                        self.pile_remove(k, meta.settled_slot);
                    }
                    self.free_entry(meta.settled_slot, true);
                }
                continue;
            }
            let packed = self.frag_parkable_packed[read];
            if fragments[read].chunk.is_some() {
                self.chunk_slots.push(write as u32);
            }
            if meta.settled_slot != NO_SLOT {
                self.entries[meta.settled_slot as usize].frag_idx = write as u32;
            } else if !fragments[read].resting {
                self.active_flying.push(write as u32);
            }
            if write != read {
                self.frag_meta[write] = meta;
                self.frag_parkable_packed[write] = packed;
                if sync_small {
                    self.small_snapshots[write] = self.small_snapshots[read];
                }
            }
            write += 1;
        }
        self.frag_meta.truncate(write);
        self.frag_parkable_packed.truncate(write);
        if sync_small {
            self.small_snapshots.truncate(write);
        }
        self.recompute_chunk_parkable_from(first_removed);
        Some(first_removed)
    }

    /// Compact `frag_meta`, `active_flying`, and `SettledGrid` using a boolean
    /// `keep(index, &Fragment)` predicate (`sweep` and `drain_settled_world_melt`).
    pub fn retain_fragments_with(
        &mut self,
        fragments: &mut Vec<Fragment>,
        mut keep: impl FnMut(usize, &Fragment) -> bool,
    ) {
        self.ensure_synced(fragments, self.pile_cell);
        let sync_small = !self.small_snapshots.is_empty();
        let mut read = 0usize;
        let mut write = 0usize;
        let mut first_removed: Option<usize> = None;
        let mut new_flying = Vec::with_capacity(self.active_flying.len());
        let mut new_chunks = Vec::with_capacity(self.chunk_slots.len());
        fragments.retain(|f| {
            let idx = read;
            read += 1;
            if keep(idx, f) {
                let meta = self.frag_meta[idx];
                let packed = self.frag_parkable_packed[idx];
                if f.chunk.is_some() {
                    new_chunks.push(write as u32);
                }
                if meta.settled_slot != NO_SLOT {
                    self.entries[meta.settled_slot as usize].frag_idx = write as u32;
                } else if !f.resting {
                    new_flying.push(write as u32);
                }
                if write != idx {
                    self.frag_meta[write] = meta;
                    self.frag_parkable_packed[write] = packed;
                    if sync_small {
                        self.small_snapshots[write] = self.small_snapshots[idx];
                    }
                }
                write += 1;
                true
            } else {
                first_removed.get_or_insert(idx);
                let meta = self.frag_meta[idx];
                self.unregister_live_held(meta.held);
                if meta.settled_slot != NO_SLOT {
                    if let Some(k) = self.entries[meta.settled_slot as usize].pile_key.take() {
                        self.pile_remove(k, meta.settled_slot);
                    }
                    self.free_entry(meta.settled_slot, true);
                }
                false
            }
        });
        self.frag_meta.truncate(write);
        self.frag_parkable_packed.truncate(write);
        if sync_small {
            self.small_snapshots.truncate(write);
        }
        if let Some(first) = first_removed {
            self.recompute_chunk_parkable_from(first);
        }
        self.active_flying = new_flying;
        self.chunk_slots = new_chunks;
    }

    /// Suffix-only removal of sorted, unique `(slot, id)` pairs (`MoltenVaporBatch`
    /// and `drain_settled_world_melt`), leaving `0..first_removed` untouched and
    /// updating `molten_slots` + `chunk_slots` in place in `O(len - first_removed)`.
    pub(crate) fn remove_sorted_fragment_slots(
        &mut self,
        fragments: &mut Vec<Fragment>,
        molten_slots: &mut FxLookup<u64, usize>,
        sorted_slots: &[(usize, u64)],
    ) {
        if sorted_slots.is_empty() || fragments.is_empty() {
            return;
        }
        self.ensure_synced(fragments, self.pile_cell);
        debug_assert!(sorted_slots.windows(2).all(|w| w[0].0 < w[1].0));
        let first_removed = sorted_slots[0].0;
        if first_removed >= fragments.len() {
            return;
        }
        let sync_small = !self.small_snapshots.is_empty();
        let has_molten = !molten_slots.is_empty();
        self.active_flying
            .retain(|&idx| (idx as usize) < first_removed);
        self.chunk_slots
            .retain(|&idx| (idx as usize) < first_removed);

        let mut cursor = 0usize;
        let mut write = first_removed;
        for read in first_removed..fragments.len() {
            while cursor < sorted_slots.len() && sorted_slots[cursor].0 < read {
                cursor += 1;
            }
            if cursor < sorted_slots.len()
                && sorted_slots[cursor].0 == read
                && fragments[read].id == sorted_slots[cursor].1
            {
                cursor += 1;
                let meta = self.frag_meta[read];
                self.unregister_live_held(meta.held);
                if meta.settled_slot != NO_SLOT {
                    if let Some(k) = self.entries[meta.settled_slot as usize].pile_key.take() {
                        self.pile_remove(k, meta.settled_slot);
                    }
                    self.free_entry(meta.settled_slot, true);
                }
                continue;
            }
            let meta = self.frag_meta[read];
            let packed = self.frag_parkable_packed[read];
            if fragments[read].chunk.is_some() {
                self.chunk_slots.push(write as u32);
            }
            if meta.settled_slot != NO_SLOT {
                self.entries[meta.settled_slot as usize].frag_idx = write as u32;
            } else if !fragments[read].resting {
                self.active_flying.push(write as u32);
            }
            if has_molten {
                if let Some(s) = molten_slots.get_mut(&fragments[read].id) {
                    *s = write;
                }
            }
            if write != read {
                fragments.swap(write, read);
                self.frag_meta[write] = meta;
                self.frag_parkable_packed[write] = packed;
                if sync_small {
                    self.small_snapshots[write] = self.small_snapshots[read];
                }
            }
            write += 1;
        }
        fragments.truncate(write);
        self.frag_meta.truncate(write);
        self.frag_parkable_packed.truncate(write);
        if sync_small {
            self.small_snapshots.truncate(write);
        }
        self.recompute_chunk_parkable_from(first_removed);
    }

    /// Sync one flying/molten fragment mutated in place (`step_molten_interacting`).
    #[inline]
    pub fn sync_flying_fragment(&mut self, index: usize, f: &Fragment) {
        if let Some(m) = self.frag_meta.get(index).copied() {
            debug_assert!(!f.resting && m.settled_slot == NO_SLOT);
            if m.held != f.held {
                self.frag_meta[index].held = f.held;
                self.unregister_live_held(m.held);
                self.register_live_held(f.held);
            }
        }
        if let Some(s) = self.small_snapshots.get_mut(index) {
            *s = SmallPoolSnapshot::from_fragment(f);
        }
    }

    /// True if any published settled fragment other than `skip_frag_idx` intersects
    /// world voxel `p` (`[p .. p + 1]`). Caller must have called `ensure_synced`.
    #[inline]
    pub(crate) fn cell_has_other_settled(&self, p: [u32; 3], skip_frag_idx: u32) -> bool {
        self.cell_has_other_settled_masked(p, skip_frag_idx, &[])
    }

    #[inline]
    pub(crate) fn settled_slot_of(&self, frag_idx: usize) -> Option<u32> {
        let slot = self.frag_meta.get(frag_idx)?.settled_slot;
        (slot != NO_SLOT).then_some(slot)
    }

    pub(crate) fn phase_moving_box(&self, mover_idx: u32) -> Option<([Fx; 3], [Fx; 3])> {
        let info = self.get_phase_moving(mover_idx)?;
        info.shape.as_ref()?.section.as_ref()?;
        Some((info.old_lo, info.old_hi))
    }

    pub(super) fn section_sweep_meets_slot(
        &self,
        mover_idx: u32,
        slot: u32,
        sweep: &section_contact::SweepMotion,
        allow_axis_escape: bool,
    ) -> bool {
        let Some(tree) = self
            .get_phase_moving(mover_idx)
            .and_then(|info| info.shape.as_ref())
            .and_then(|s| s.section.as_ref())
        else {
            return false;
        };
        let e = &self.entries[slot as usize];
        let obstacle = (e.shape_idx != u32::MAX)
            .then(|| self.shapes.get(e.shape_idx as usize))
            .flatten();
        section_contact::sweep_meets_chip(
            tree,
            sweep.sweep_bounds,
            sweep.sub_delta,
            sweep.sweep_vel,
            allow_axis_escape,
            obstacle,
            (e.lo, e.hi),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn collect_section_push_candidates(
        &self,
        fragments: &[Fragment],
        mover_idx: u32,
        mover_mass_g: u64,
        sweep_lo: [Fx; 3],
        sweep_hi: [Fx; 3],
        parked_end: usize,
        is_molten: impl Fn(u64) -> bool,
        out: &mut Vec<(u64, u32, u32)>,
    ) {
        out.clear();
        if self.cells.is_empty() {
            return;
        }
        let (c0, c1) = settled_cells(sweep_lo, sweep_hi);
        let span = (i64::from(c1[0]) - i64::from(c0[0]) + 1)
            .saturating_mul(i64::from(c1[1]) - i64::from(c0[1]) + 1)
            .saturating_mul(i64::from(c1[2]) - i64::from(c0[2]) + 1);
        if span <= 0 || span > section_contact::SECTION_PUSH_MAX_CELLS {
            return;
        }
        let max_cands = section_contact::SECTION_PUSH_MAX_CANDIDATES;
        let mut max_kept: Option<(u64, u32)> = None;
        for z in c0[2]..=c1[2] {
            for x in c0[0]..=c1[0] {
                if !xz_col_occupied(&self.xz_tiles, self.oob_cols, x, z) {
                    continue;
                }
                for y in c0[1]..=c1[1] {
                    let Some(list) = self.cells.get(&[x, y, z]) else {
                        continue;
                    };
                    for &slot in list {
                        let e = &self.entries[slot as usize];
                        if !e.is_published() || e.frag_idx == mover_idx {
                            continue;
                        }
                        let carried = self
                            .phase_carried_words
                            .get(slot as usize / 64)
                            .is_some_and(|&w| w & (1u64 << (slot % 64)) != 0);
                        if carried
                            || !(0..3).all(|a| sweep_lo[a] < e.hi[a] && e.lo[a] < sweep_hi[a])
                        {
                            continue;
                        }
                        let fi = e.frag_idx as usize;
                        if self.frag_meta.get(fi).map_or(true, |m| m.settled_slot != slot) {
                            continue;
                        }
                        let chip = &fragments[fi];
                        if !chip.resting
                            || chip.chunk.is_some()
                            || (fi < parked_end && chip.parkable())
                            || chip.mass_g == 0
                            || chip.mass_g.saturating_mul(section_contact::SECTION_PUSH_MASS_RATIO)
                                > mover_mass_g
                            || is_molten(chip.id)
                        {
                            continue;
                        }
                        section_contact::insert_bounded_candidate(
                            out,
                            max_cands,
                            &mut max_kept,
                            (chip.id, e.frag_idx, slot),
                        );
                    }
                }
            }
        }
        if out.len() < max_cands {
            out.sort_unstable_by_key(|&(id, idx, _)| (id, idx));
        }
    }

    /// Visit every published settled slot (other than `skip_frag_idx`) whose shape
    /// intersects world voxel `p` (`[p .. p + 1]`). Caller must have called `ensure_synced`.
    pub(crate) fn for_each_settled_hitting_cell(
        &self,
        p: [u32; 3],
        skip_frag_idx: u32,
        mut visit: impl FnMut(u32) -> bool,
    ) {
        if self.cells.is_empty() {
            return;
        }
        let lo = [
            Fx::from_int(p[0] as i32),
            Fx::from_int(p[1] as i32),
            Fx::from_int(p[2] as i32),
        ];
        let hi = [
            lo[0].add(Fx::ONE),
            lo[1].add(Fx::ONE),
            lo[2].add(Fx::ONE),
        ];
        let (c0, c1) = settled_cells(lo, hi);
        for z in c0[2]..=c1[2] {
            for x in c0[0]..=c1[0] {
                if !xz_col_occupied(&self.xz_tiles, self.oob_cols, x, z) {
                    continue;
                }
                for y in c0[1]..=c1[1] {
                    let Some(list) = self.cells.get(&[x, y, z]) else {
                        continue;
                    };
                    for &slot in list {
                        let e = &self.entries[slot as usize];
                        if !e.is_published() || e.frag_idx == skip_frag_idx {
                            continue;
                        }
                        if !(0..3).all(|a| lo[a] < e.hi[a] && e.lo[a] < hi[a]) {
                            continue;
                        }
                        let intersects = (e.shape_idx != u32::MAX)
                            .then(|| self.shapes.get(e.shape_idx as usize))
                            .flatten()
                            .map_or(true, |q| q.meets(lo, hi));
                        if intersects && !visit(slot) {
                            return;
                        }
                    }
                }
            }
        }
    }

    #[inline]
    pub(crate) fn cell_has_other_settled_masked(
        &self,
        p: [u32; 3],
        skip_frag_idx: u32,
        excluded_slot_words: &[u64],
    ) -> bool {
        let lo = [
            Fx::from_int(p[0] as i32),
            Fx::from_int(p[1] as i32),
            Fx::from_int(p[2] as i32),
        ];
        let hi = [
            lo[0].add(Fx::ONE),
            lo[1].add(Fx::ONE),
            lo[2].add(Fx::ONE),
        ];
        let view = SettledPhaseView {
            state: self,
            carried_words: excluded_slot_words,
            bounds_override: None,
            tuning: None,
        };
        view.hit(lo, hi, skip_frag_idx, None)
    }
}

/// Immutable read-only phase view over `SettledIndexState`, shared safely across
/// Rayon workers in `rubble`, `debris_wake`, `debris_translate`, and `step_molten`.
pub(super) struct SettledPhaseView<'a> {
    pub state: &'a SettledIndexState,
    pub carried_words: &'a [u64],
    pub bounds_override: Option<&'a [Option<([Fx; 3], [Fx; 3])>]>,
    pub tuning: Option<&'a Blast>,
}

impl<'a> SettledPhaseView<'a> {
    #[inline]
    pub(super) fn supports_world_box_with_witness(
        &self,
        lo: [Fx; 3],
        hi: [Fx; 3],
        skip: u32,
    ) -> Option<u32> {
        let bottom = lo[1];
        let mut qlo = lo;
        qlo[1] = bottom.sub(Fx::from_ratio(1, 2));
        self.hit_impl_slot(qlo, hi, skip, Some(bottom), true)
    }

    #[inline]
    pub(super) fn is_carried(&self, slot: u32) -> bool {
        self.carried_words
            .get(slot as usize / 64)
            .is_some_and(|&w| w & (1u64 << (slot % 64)) != 0)
    }

    fn hit_impl_slot(
        &self,
        lo: [Fx; 3],
        hi: [Fx; 3],
        skip: u32,
        from_above: Option<Fx>,
        refine_moving: bool,
    ) -> Option<u32> {
        if self.state.cells.is_empty() {
            return None;
        }

        let mut moving_shape: Option<&SettledShape> = None;
        let mut shifts: Option<([Fx; 3], [Fx; 3])> = None;
        let mut mover_info: Option<&MovingPieceInfo> = None;

        if skip != u32::MAX {
            if let Some(info) = self
                .tuning
                .and_then(|_| self.state.get_phase_moving(skip))
            {
                mover_info = Some(info);
                if refine_moving {
                    if let Some(s) = &info.shape {
                        moving_shape = Some(s);
                        shifts = Some((
                            [0, 1, 2].map(|a| lo[a].sub(info.old_lo[a])),
                            [0, 1, 2].map(|a| hi[a].sub(info.old_hi[a])),
                        ));
                    }
                }
            } else if refine_moving {
                if let Some(meta) = self.state.frag_meta.get(skip as usize) {
                    if meta.settled_slot != NO_SLOT {
                        let e = &self.state.entries[meta.settled_slot as usize];
                        if e.is_alive() && e.shape_idx != u32::MAX {
                            moving_shape = self.state.shapes.get(e.shape_idx as usize);
                            if moving_shape.is_some() {
                                shifts = Some((
                                    [0, 1, 2].map(|a| lo[a].sub(e.lo[a])),
                                    [0, 1, 2].map(|a| hi[a].sub(e.hi[a])),
                                ));
                            }
                        }
                    }
                }
            }
        }

        let (c0, c1) = settled_cells(lo, hi);
        // Fast check: is the query box itself already completely inside the mover's
        // guaranteed `SettledReach::Motion` (true for 99.999% of calls)?
        let need_want_filter = if let (Some(t), true) = (self.tuning, self.state.phase_check_want) {
            let _ = t;
            match mover_info {
                Some(info) => {
                    info.check_phase_want
                        || (0..3).any(|a| c0[a] < info.reach_c0[a] || c1[a] > info.reach_c1[a])
                }
                None => skip == u32::MAX, // e.g. `step_molten` downhill creep
            }
        } else {
            false
        };

        let multi_cell = c0 != c1;
        let mut seen = [u32::MAX; 32];
        let mut seen_len = 0usize;
        let mut seen_cursor = 0usize;
        let mut moving_buf = [([Fx::ZERO; 3], [Fx::ZERO; 3]); 64];
        let mut moving_cached: Option<(usize, [Fx; 3], [Fx; 3])> = None;

        for z in c0[2]..=c1[2] {
            for x in c0[0]..=c1[0] {
                if !xz_col_occupied(&self.state.xz_tiles, self.state.oob_cols, x, z) {
                    continue;
                }
                for y in c0[1]..=c1[1] {
                    let Some(list) = self.state.cells.get(&[x, y, z]) else {
                        continue;
                    };
                    if need_want_filter {
                        let cell_inside_mover = mover_info.is_some_and(|info| {
                            !info.check_phase_want
                                && x >= info.reach_c0[0]
                                && x <= info.reach_c1[0]
                                && y >= info.reach_c0[1]
                                && y <= info.reach_c1[1]
                                && z >= info.reach_c0[2]
                                && z <= info.reach_c1[2]
                        });
                        if !cell_inside_mover {
                            if let Some(t) = self.tuning {
                                if !self.state.cell_in_phase_want([x, y, z], t) {
                                    continue;
                                }
                            }
                        }
                    }
                    for &slot in list {
                        let e = &self.state.entries[slot as usize];
                        if !e.is_published() || e.frag_idx == skip || self.is_carried(slot) {
                            continue;
                        }
                        if multi_cell && seen[..seen_len].contains(&slot) {
                            continue;
                        }
                        let (qlo, qhi) = (e.lo, e.hi);
                        if !(0..3).all(|a| lo[a] < qhi[a] && qlo[a] < hi[a])
                        {
                            if multi_cell {
                                seen[seen_cursor] = slot;
                                seen_cursor = (seen_cursor + 1) & 31;
                                seen_len = (seen_len + 1).min(32);
                            }
                            continue;
                        }
                        let shape = (e.shape_idx != u32::MAX)
                            .then(|| self.state.shapes.get(e.shape_idx as usize))
                            .flatten();
                        let intersects = if shape.is_some_and(|q| q.section.is_some())
                            || moving_shape.is_some_and(|m| m.section.is_some())
                        {
                            section_contact::pair(
                                moving_shape, shifts, shape, (lo, hi), (qlo, qhi), from_above,
                            )
                        } else if from_above.is_some_and(|bottom| qhi[1] > bottom) {
                            false
                        } else {
                            match (shape, moving_shape, shifts) {
                                (Some(q), Some(m), Some((sl, sh))) => {
                                    let (count, m_lo, m_hi) = *moving_cached
                                        .get_or_insert_with(|| m.shifted_cells(sl, sh, &mut moving_buf));
                                    q.meets_shifted(lo, hi, &moving_buf[..count], m_lo, m_hi)
                                }
                                (Some(q), _, _) => q.meets(lo, hi),
                                (None, Some(m), Some((sl, sh))) => m.meets(
                                    [0, 1, 2].map(|a| qlo[a].sub(sh[a])),
                                    [0, 1, 2].map(|a| qhi[a].sub(sl[a])),
                                ),
                                _ => true,
                            }
                        };
                        if intersects {
                            return Some(slot);
                        }
                        if multi_cell {
                            seen[seen_cursor] = slot;
                            seen_cursor = (seen_cursor + 1) & 31;
                            seen_len = (seen_len + 1).min(32);
                        }
                    }
                }
            }
        }
        None
    }
}

impl SettledRead for SettledPhaseView<'_> {
    #[inline]
    fn fragment_bounds(&self, index: u32, f: &Fragment) -> ([Fx; 3], [Fx; 3]) {
        if let Some(bounds) = self.bounds_override {
            if let Some(Some(b)) = bounds.get(index as usize) {
                return *b;
            }
        }
        if self.tuning.is_some() {
            if let Some(info) = self.state.get_phase_moving(index) {
                let p = arr(f.position);
                return (
                    [0, 1, 2].map(|a| info.old_lo[a].sub(p[a])),
                    [0, 1, 2].map(|a| info.old_hi[a].sub(p[a])),
                );
            }
        }
        if let Some(meta) = self.state.frag_meta.get(index as usize) {
            if meta.settled_slot != NO_SLOT {
                let e = &self.state.entries[meta.settled_slot as usize];
                if e.is_alive() {
                    let p = arr(f.position);
                    return (
                        [0, 1, 2].map(|a| e.lo[a].sub(p[a])),
                        [0, 1, 2].map(|a| e.hi[a].sub(p[a])),
                    );
                }
            }
        }
        f.bounds()
    }

    #[inline]
    fn supports(&self, p: [Fx; 3], low: [Fx; 3], high: [Fx; 3], skip: u32) -> bool {
        let mut lo = [0, 1, 2].map(|a| p[a].add(low[a]));
        let hi = [0, 1, 2].map(|a| p[a].add(high[a]));
        let bottom = lo[1];
        lo[1] = bottom.sub(Fx::from_ratio(1, 2));
        self.hit_impl_slot(lo, hi, skip, Some(bottom), true).is_some()
    }

    #[inline]
    fn hit(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool {
        self.hit_impl_slot(lo, hi, skip, from_above, false).is_some()
    }

    #[inline]
    fn hit_refined(&self, lo: [Fx; 3], hi: [Fx; 3], skip: u32, from_above: Option<Fx>) -> bool {
        self.hit_impl_slot(lo, hi, skip, from_above, true).is_some()
    }
}
