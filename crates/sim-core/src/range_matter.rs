//! Adapter from the range's occluded pressure envelope to shared, persistent
//! material fragments. Geometry is removed only after reserving energy + room.
use super::{material, RangeUnit};
use crate::{
    burst::{Bursts, Fragment},
    economy::{Economy, Wreck},
    matter::{Container, Kind, Ledger, Sink},
};
use fx::{
    blob::{Blob, Scan},
    Fx,
};
use modding::navigation::Felling;
use phys::V3;
use std::collections::BTreeSet;
use voxel::{store::AIR, World};

#[path = "range_fragment_stock.rs"]
mod fragment_stock;

#[derive(Clone, Copy, Debug)]
pub(crate) struct RebakeAllowance<'a> {
    pub resting_threshold: usize,
    pub batch_hysteresis: usize,
    pub cell_budget: usize,
    pub materials: &'a [u16],
}

pub enum ClaimResult {
    Applied,
    Unaffordable,
    Deferred,
    /// The world's frame (ADR-034): no edit reaches it, so no claim on it
    /// could ever be confirmed or released (ADR-420).
    Indestructible,
}

/// Whether an edit can reach this voxel: inside the world and off its frame
/// (ADR-034). The edit queue drops the rest silently, so a claim on them
/// would wait for a confirmation that never comes (ADR-420).
fn claimable(w: &World, p: [i32; 3]) -> bool {
    p.iter().all(|v| *v >= 0) && {
        let [x, y, z] = p.map(|v| v as u32);
        w.inside(x, y, z) && !w.on_frame(x, y, z)
    }
}

#[path = "range_fracture.rs"]
mod fracture;
#[path = "range_release.rs"]
pub(super) mod release;

#[path = "range_felling_front.rs"]
mod felling_front;

#[path = "range_ground_melt.rs"]
mod ground_melt;

#[cfg(test)]
#[path = "range_fragment_admission_tests.rs"]
mod fragment_admission_tests;

#[cfg(test)]
#[path = "range_nuclear_felling_tests.rs"]
mod nuclear_felling_tests;

#[cfg(test)]
#[path = "range_section_tests.rs"]
mod section_tests;

#[cfg(test)]
#[path = "range_ground_price_tests.rs"]
mod ground_price_tests;

#[cfg(test)]
#[path = "range_physical_economy_tests.rs"]
mod physical_economy_tests;

type FracturePrice = ([u32; 3], (u64, u64));
type BodyFracturePrice = ([u32; 5], (u64, u64));

// A signed 21-bit coordinate per axis fits the game's current and planned
// world sizes. Biasing each component preserves the old lexicographic order
// of `(position, seed)` while making a queued pair 16 instead of 24 bytes.
const FELL_BITS: u32 = 21;
const FELL_MASK: u64 = (1 << FELL_BITS) - 1;
const FELL_BIAS: i64 = 1 << (FELL_BITS - 1);
// Phase-local direct-mapped memo. Multiply before selecting the high bits:
// low-bit masks alias every X and adjacent Y of the packed frontier key.
const DEFERRED_WORD_BITS: u32 = 10;
const DEFERRED_WORDS: usize = 1 << DEFERRED_WORD_BITS;
#[inline]
fn deferred_word_bucket(word: u64) -> usize {
    (word.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (u64::BITS - DEFERRED_WORD_BITS)) as usize
}
fn fell_key(p: [i32; 3]) -> u64 {
    debug_assert!(p.iter().all(
        |&v| (i64::from(v) + FELL_BIAS) >= 0 && (i64::from(v) + FELL_BIAS) <= FELL_MASK as i64
    ));
    p.into_iter().fold(0, |key, v| {
        (key << FELL_BITS) | (i64::from(v) + FELL_BIAS) as u64
    })
}
fn fell_cell(key: u64) -> [i32; 3] {
    [42, 21, 0].map(|shift| (((key >> shift) & FELL_MASK) as i64 - FELL_BIAS) as i32)
}
#[inline]
fn word_epoch_tag(w: &World, w_key: u64) -> Option<u64> {
    if (w_key >> (63 - 6)) != 0 {
        return None;
    }
    let [x, y, z_lo] = fell_cell(w_key << 6);
    if x <= 0 || y <= 0 || (x as u32) + 1 >= w.nx || (y as u32) >= w.ny {
        return None;
    }
    let z_start = z_lo.max(0);
    let z_end = (z_lo + 63).min(w.nz as i32 - 1);
    if z_start > z_end {
        return None;
    }
    let cs = voxel::store::CS as u32;
    let mut sum = 0u64;
    for cz in (z_start as u32 / cs)..=(z_end as u32 / cs) {
        let ci = w.chunk_of(x as u32, y as u32, cz * cs)?;
        sum = sum.wrapping_add(w.chunk_epoch(ci));
    }
    (sum != 0).then_some(sum)
}

#[inline]
fn non_pulverizing_hull_reserve(
    tuning: &modding::tuning::Blast,
    hull_reserve: u32,
    ground_waits: bool,
) -> u32 {
    if ground_waits || tuning.max_flying <= hull_reserve || tuning.max_fragments <= hull_reserve {
        0
    } else {
        hull_reserve
    }
}

#[inline]
fn ordinary_fragment_room_fields(
    admission: &mut AdmissionProfile,
    debris: &Bursts,
    tuning: &modding::tuning::Blast,
    thermal_reserve: u32,
) -> u32 {
    let (pool, scanned) = debris.fragment_pools_counted(tuning);
    admission.ordinary_room_scans += 1;
    admission.ordinary_room_items += scanned as u64;
    let room = (tuning.max_flying as usize)
        .saturating_sub(pool.flying + debris.reserved_claims())
        .min((tuning.max_fragments as usize).saturating_sub(pool.working + debris.reserved_claims()))
        as u32;
    room.saturating_sub(thermal_reserve)
}

#[derive(Clone, Copy, Debug)]
struct RoutineBatchRoom {
    initial_raw: i64,
    initial_reserved: usize,
    min_reserve: i64,
    damage_hold: u32,
}

impl RoutineBatchRoom {
    #[inline]
    fn new_routine(
        admission: &mut AdmissionProfile,
        debris: &Bursts,
        tuning: &modding::tuning::Blast,
        thermal_reserve: u32,
        hull_reserve: u32,
        ground_waits: bool,
        damage_waiting: bool,
        damage_tick: u64,
    ) -> Self {
        let (pool, scanned) = debris.fragment_pools_counted(tuning);
        admission.ordinary_room_scans += 1;
        admission.ordinary_room_items += scanned as u64;
        let initial_reserved = debris.reserved_claims();
        let fly_raw = i64::from(tuning.max_flying) - (pool.flying + initial_reserved) as i64;
        let work_raw = i64::from(tuning.max_fragments) - (pool.working + initial_reserved) as i64;
        let initial_raw = fly_raw.min(work_raw);
        let h_res = non_pulverizing_hull_reserve(tuning, hull_reserve, ground_waits);
        let min_reserve = i64::from(thermal_reserve) + i64::from(h_res);
        let avail0 = (initial_raw - min_reserve).max(0) as u32;
        let damage_hold = if damage_waiting {
            let shared = crate::burst::routine_fragment_share(
                avail0.saturating_add(thermal_reserve),
                true,
                damage_tick,
            )
            .saturating_sub(thermal_reserve);
            avail0.saturating_sub(shared)
        } else {
            0
        };
        Self {
            initial_raw,
            initial_reserved,
            min_reserve,
            damage_hold,
        }
    }

    #[inline]
    fn new_melt(
        admission: &mut AdmissionProfile,
        debris: &Bursts,
        tuning: &modding::tuning::Blast,
        thermal: bool,
        body_heat_reserve: u32,
        thermal_reserve: u32,
        hull_reserve: u32,
    ) -> Self {
        let initial_reserved = debris.reserved_claims();
        let (pool, scanned) = debris.fragment_pools_counted(tuning);
        if !thermal {
            admission.ordinary_room_scans += 1;
            admission.ordinary_room_items += scanned as u64;
        }
        let fly_raw = i64::from(tuning.max_flying) - (pool.flying + initial_reserved) as i64;
        let work_raw = i64::from(tuning.max_fragments) - (pool.working + initial_reserved) as i64;
        let initial_raw = fly_raw.min(work_raw);
        let heat_res = if thermal {
            body_heat_reserve
        } else {
            thermal_reserve
        };
        Self {
            initial_raw,
            initial_reserved,
            min_reserve: i64::from(heat_res) + i64::from(hull_reserve),
            damage_hold: 0,
        }
    }

    #[inline]
    fn allowance(&self, debris: &Bursts) -> u32 {
        let net_delta = debris.reserved_claims() as i64 - self.initial_reserved as i64;
        let cur_raw = self.initial_raw - net_delta;
        let above = (cur_raw - self.min_reserve).max(0) as u32;
        above.saturating_sub(self.damage_hold)
    }
}

struct ClaimedGrid {
    chunk_touched: Vec<u64>,
    sub16_touched: Vec<u64>,
    cx: u32,
    cy: u32,
    nx: u32,
    ny: u32,
    nz: u32,
    b16_nx: usize,
    b16_ny: usize,
}

impl ClaimedGrid {
    fn new(w: &World, debris: &Bursts) -> Self {
        let cs = voxel::store::CS as u32;
        let cx = w.nx.div_ceil(cs);
        let cy = w.ny.div_ceil(cs);
        let cz = w.nz.div_ceil(cs);
        let chunk_bits = (cx as usize) * (cy as usize) * (cz as usize);
        let b16_nx = (w.nx as usize).div_ceil(16);
        let b16_ny = (w.ny as usize).div_ceil(16);
        let b16_nz = (w.nz as usize).div_ceil(16);
        let sub16_bits = b16_nx * b16_ny * b16_nz;
        let mut grid = Self {
            chunk_touched: vec![0u64; chunk_bits.div_ceil(64)],
            sub16_touched: vec![0u64; sub16_bits.div_ceil(64)],
            cx,
            cy,
            nx: w.nx,
            ny: w.ny,
            nz: w.nz,
            b16_nx,
            b16_ny,
        };
        for &p in debris.claimed_cells() {
            grid.mark(p);
        }
        grid
    }

    #[inline]
    fn mark(&mut self, p: [u32; 3]) {
        if self.nx == 0 || self.ny == 0 || self.nz == 0 {
            return;
        }
        let lo = [
            p[0].saturating_sub(4),
            p[1].saturating_sub(4),
            p[2].saturating_sub(4),
        ];
        let hi = [
            (p[0] + 4).min(self.nx - 1),
            (p[1] + 4).min(self.ny - 1),
            (p[2] + 4).min(self.nz - 1),
        ];
        if lo[0] > hi[0] || lo[1] > hi[1] || lo[2] > hi[2] {
            return;
        }
        let cs = voxel::store::CS as u32;
        for cz_i in (lo[2] / cs)..=(hi[2] / cs) {
            for cy_i in (lo[1] / cs)..=(hi[1] / cs) {
                for cx_i in (lo[0] / cs)..=(hi[0] / cs) {
                    let ci = ((cz_i * self.cy + cy_i) * self.cx + cx_i) as usize;
                    self.chunk_touched[ci >> 6] |= 1u64 << (ci & 63);
                }
            }
        }
        for bz in (lo[2] as usize >> 4)..=(hi[2] as usize >> 4) {
            for by in (lo[1] as usize >> 4)..=(hi[1] as usize >> 4) {
                for bx in (lo[0] as usize >> 4)..=(hi[0] as usize >> 4) {
                    let bi = (bz * self.b16_ny + by) * self.b16_nx + bx;
                    self.sub16_touched[bi >> 6] |= 1u64 << (bi & 63);
                }
            }
        }
    }

    #[inline]
    fn chunk_clear(&self, ci: usize) -> bool {
        (self.chunk_touched[ci >> 6] & (1u64 << (ci & 63))) == 0
    }

    #[inline]
    fn cell_pm4_possibly_touched(&self, q: [u32; 3]) -> bool {
        let bi = ((q[2] as usize >> 4) * self.b16_ny + (q[1] as usize >> 4)) * self.b16_nx
            + (q[0] as usize >> 4);
        (self.sub16_touched[bi >> 6] & (1u64 << (bi & 63))) != 0
    }

    #[inline]
    fn z_span_pm4_possibly_touched(&self, x: u32, y: u32, z0: u32, z1: u32) -> bool {
        let bx = x as usize >> 4;
        let by = y as usize >> 4;
        for bz in (z0 as usize >> 4)..=(z1 as usize >> 4) {
            let bi = (bz * self.b16_ny + by) * self.b16_nx + bx;
            if (self.sub16_touched[bi >> 6] & (1u64 << (bi & 63))) != 0 {
                return true;
            }
        }
        false
    }
}

pub struct Matter {
    /// Derived exact memo: strength, fracture coefficient and motion share.
    /// Validated on every access, excluded from snapshots and hashes.
    prices: [Option<FracturePrice>; 8],
    body_prices: [Option<BodyFracturePrice>; 16],
    batch: Option<fracture::Batch>,
    pub(super) releases: release::Releases,
    /// Immutable shared metal-fragment policy from sim.ron.
    body_fragment_mm: u32,
    studio_panel_mm: u32,
    /// Derived phase-local admission guard, rebuilt from the saved heat field.
    /// It is not additional capacity and never survives a simulation tick.
    thermal_reserve: u32,
    /// Pool slots a wave's ground cells leave to the hulls it strikes
    /// (ADR-681): the battle tuning's, set before each wave phase. Data,
    /// not state; never saved.
    pub(crate) hull_reserve: u32,
    /// A wave's ground cell with no slot waits for one instead of being
    /// pulverised (ADR-681): the battle tuning's choice, set like
    /// `hull_reserve`. Data, not state; never saved.
    pub(crate) ground_waits: bool,
    /// Bitmask of canopy foliage material IDs (`1 << mat`, `mat in 1..=16`)
    /// pulverised directly to `Sink::Pulverised` in active combat (ADR-919).
    /// Derived from `battle.tuning.canopy_pulverize_materials`; never saved.
    pub(crate) canopy_pulverize_mask: u32,
    body_heat_reserve: u32,
    damage_waiting: bool,
    damage_tick: u64,
    pub debris: Bursts,
    /// Diagnostic attempts since construction/load; excluded from snapshots
    /// and authoritative hashes. Never used to choose work or damage.
    pub admission: AdmissionProfile,
    /// Cells per side of the current weapon's debris pieces (ADR-284).
    pub(super) fragment_box: u8,
    pub economy: Economy,
    pub tuning: modding::tuning::Blast,
    phase_changes: [Option<modding::heat::Transformation>; 4],
    melt_flow: [Option<modding::heat::MeltFlow>; 3],
    melt_tuning: modding::heat::HeatTuning,
    pub remaining_mj: u64,
    pub supplied_mj: u64,
    pub spent_mj: u64,
    pub(super) bodies: Vec<u32>,
    /// Physical construction grades are captured in the layout's economy.
    /// These derived tables are reconstructed, never additional saved state.
    body_densities: [u32; modding::range::RangeUnitKind::COUNT],
    pub(super) body_quanta: Vec<Vec<u64>>,
    pub(super) body_masses: Vec<Vec<u64>>,
    /// Fixed pack used to create initial bodies and fuel, reconstructed on load.
    source_densities: Vec<(modding::Mat, u32)>,
    /// Snapshot57: fragment quantities are intrinsic, possibly mixed-density.
    pub(super) density_history: bool,
    section_work: u32,
    section_jobs: u32,
    section_cursor: usize,
    /// Yielding cells still to be released after a cut, each with the cut
    /// cell it hangs from. Ordered, bounded per tick, saved whole.
    felling: felling_front::Front,
    /// Persistent fair round-robin cursor across `felling` (`ADR-918`).
    pub(crate) felling_cursor: Option<(u64, u64)>,
    /// Optional published felling queue length on a client read-replica; never saved or hashed.
    pub(crate) published_felling_pending: Option<usize>,
    /// Transient per-tick visual log of confirmed pulverized tree cells (`Mat 4`/`Mat 5`)
    /// with authoritative pre-removal material; never saved or hashed.
    pub pulverized_visual: Vec<([u32; 3], u16)>,
    /// Last published `(epoch, tick)` applied to this client replica for deduplicating
    /// same-tick command-only `PublishedSimFrame` visual buffers; never saved or hashed.
    pub(super) last_published_visual_key: Option<(u64, u32)>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AdmissionProfile {
    /// Body fracture: applied, unaffordable, pool deferred.
    pub body: [u64; 3],
    /// Ground: applied, unaffordable, no room, claim cap, duplicate, frame/outside.
    pub ground: [u64; 6],
    /// Wave geometry: bound preparations, actor maps prepared, world resumes, early ground returns.
    /// Observations only; like the other counters, excluded from state/save.
    pub wave_geometry: [u64; 4],
    /// Cursor-proven ground-only wave calls and contact visits; diagnostic only.
    pub wave_ground_only: [u64; 2],
    /// Terrain melt: attempts, applied, capacity scans, fragment records visited.
    /// Diagnostic only; never persisted or used for admission.
    pub terrain_melt: [u64; 4],
    /// Body melt: applied, pool deferred.
    pub melt: [u64; 2],
    /// Wave ground cells dug with no piece: no slot or no claim room (ADR-681).
    pub pulverized: u64,
    /// Fragment scans through claim_room (not all capacity/physics queries).
    pub room_scans: u64,
    pub room_items: u64,
    /// All ordinary_fragment_room scans, including felling and terrain melt.
    /// Does not include direct Debris queries or wake's pool classification.
    pub ordinary_room_scans: u64,
    pub ordinary_room_items: u64,
    /// Felling records: unique arrivals, visits (including retries), retired,
    /// released cells, capacity deferrals. Diagnostic only, absent in save/hash.
    pub felling: [u64; 5],
}
#[derive(Debug, Default)]
pub struct FellingProfile {
    pub pending: usize,
    pub storage_words: usize,
    pub positions: usize,
    pub seeds: usize,
    pub yielding: usize,
    pub claimed: usize,
    pub outside: usize,
}

/// Root and articulated section extraction only append moving chunks. No
/// physics, claim confirmation or compaction runs inside this reservation.
/// Recount on the next phase, never retain capacity across ticks or saves.
#[derive(Default)]
struct SectionRoom {
    available: Option<u32>,
    #[cfg(test)]
    recount: bool,
}
impl SectionRoom {
    fn take(&mut self, matter: &mut Matter) -> bool {
        #[cfg(test)]
        if self.recount {
            self.available = None;
        }
        let available = self
            .available
            .get_or_insert_with(|| matter.scan_claim_room());
        if *available == 0 {
            return false;
        }
        *available -= 1;
        true
    }
}
/// Cells of a unit's body and its segments: segments are matter of the
/// same body (ADR-278).
fn body_cells(u: &RangeUnit) -> u64 {
    u.body.solid_count() as u64
        + u.body
            .segments
            .iter()
            .map(|s| u64::from(s.body.solid_count()))
            .sum::<u64>()
}

impl Matter {
    /// Immutable template volumes, shared between scenes. Pricing does not
    /// need a fresh integrity/connectivity evaluation of every possible unit.
    pub(super) fn kind_matter(&self, kind: modding::range::RangeUnitKind) -> u64 {
        static VOLUMES: [std::sync::OnceLock<Vec<(u16,u64)>>; modding::range::RangeUnitKind::COUNT] =
            [const { std::sync::OnceLock::new() }; modding::range::RangeUnitKind::COUNT];
        let volumes=VOLUMES[kind.index()].get_or_init(|| {
            let u=RangeUnit::of_kind(kind,[0;3]);
            std::iter::once(&u.body).chain(u.body.segments.iter().map(|s|&s.body))
                .map(|b|(b.mm,u64::from(b.solid_count()))).collect()
        });
        volumes.iter().map(|&(mm,count)|count*self.quantum(self.body_densities[kind.index()],mm)).sum()
    }
    /// Both decks and locomotive banks change volume with the choice of
    /// dimensions. Cache geometry, never a scenario-specific price.
    pub(super) fn rail_car_matter(
        &self,
        kind: modding::range::RangeUnitKind,
        lanes_w: u8,
        len_slots: u8,
    ) -> u64 {
        use modding::rail::MAX_RAIL_LANES;
        use std::sync::OnceLock;
        use modding::range::RangeUnitKind;
        let lanes = lanes_w.clamp(1, MAX_RAIL_LANES);
        let slots = len_slots.clamp(1, 4);
        let form = match kind {
            RangeUnitKind::RailDeck => usize::from(slots - 1),
            RangeUnitKind::RailLoco if lanes > 1 => 4,
            _ => return self.kind_matter(kind),
        };
        const FORMS: usize = MAX_RAIL_LANES as usize * 5;
        static VOLUMES: [OnceLock<Vec<(u16, u64)>>; FORMS] = [const { OnceLock::new() }; FORMS];
        let index = usize::from(lanes - 1) * 5 + form;
        let volumes = VOLUMES[index].get_or_init(|| {
            let b = if kind == RangeUnitKind::RailLoco {
                voxel::unit::rail_loco_bank(lanes)
            } else {
                voxel::unit::rail_deck(lanes, slots)
            };
            std::iter::once(&b).chain(b.segments.iter().map(|s| &s.body))
                .map(|body| (body.mm, u64::from(body.solid_count())))
                .collect()
        });
        let density = self.body_densities[kind.index()];
        volumes.iter().map(|&(mm, n)| n * self.quantum(density, mm)).sum()
    }

    #[cfg(test)]
    pub(super) fn legacy_melt_for_test(&mut self) {
        self.melt_flow = [None; 3];
    }
    /// Matter of an intact body of this unit's template: its cells times
    /// the fixed pack's density of body material — what a produced unit
    /// costs (ADR-675) and what a placed unit's body holds.
    pub(super) fn template_matter(&self, u: &RangeUnit) -> crate::matter::Amount {
        if u.kind == modding::range::RangeUnitKind::SkobaDrone && u.skoba_form != 0 {
            return self.kind_matter(u.kind);
        }
        let density = self.body_densities[u.kind.index()];
        std::iter::once(&u.body).chain(u.body.segments.iter().map(|s| &s.body))
            .map(|b| u64::from(b.solid_count()) * self.quantum(density, b.mm)).sum()
    }
    fn quantum(&self, density: u32, mm: u16) -> u64 {
        if density == 0 { return u64::from(self.source_density(3)); }
        (u64::from(density) * u64::from(mm).pow(3))
            .div_ceil(u64::from(voxel::unit::WORLD_MM).pow(3))
    }
    fn body_tables(&self, u: &RangeUnit) -> (Vec<u64>, Vec<u64>) {
        let density = self.body_densities[u.kind.index()];
        let quanta: Vec<_> = std::iter::once(&u.body).chain(u.body.segments.iter().map(|s| &s.body))
            .map(|b| self.quantum(density, b.mm)).collect();
        let masses = std::iter::once(&u.body).chain(u.body.segments.iter().map(|s| &s.body))
            .zip(&quanta).map(|(b, &amount)| {
                if density > 0 { amount * u64::from(self.tuning.density_kg_m3_per_density) }
                else { u64::from(self.source_density(3)) * u64::from(self.tuning.density_kg_m3_per_density)
                    * u64::from(b.mm).pow(3) / 1_000_000 }
            }).collect();
        (quanta, masses)
    }
    pub(super) fn body_quantum(&self, id: usize, part: usize) -> u64 { self.body_quanta[id][part] }
    pub(super) fn body_min_quantum(&self, id: usize) -> u64 { self.body_quanta[id].iter().copied().min().unwrap_or(1) }
    fn body_mass(&self, id: usize, part: usize) -> u64 { self.body_masses[id][part] }
    fn checked_remaining_body_matter(&self, id: usize, u: &RangeUnit) -> Option<u64> {
        if u.kind == modding::range::RangeUnitKind::SkobaDrone && u.skoba_form != 0 {
            if u.skoba_form > 2 || !u.body.segments.is_empty() {
                return None;
            }
            let missing = (u.original_shape.count() as u64)
                .checked_sub(u64::from(u.body.solid_count()))?;
            let lost = missing.checked_mul(self.body_quantum(id, 0))?;
            return self.kind_matter(u.kind).checked_sub(lost);
        }
        let root = u64::from(u.body.solid_count()).checked_mul(self.body_quantum(id, 0))?;
        u.body.segments.iter().enumerate().try_fold(root, |acc, (p, s)| {
            let seg = u64::from(s.body.solid_count()).checked_mul(self.body_quantum(id, p + 1))?;
            acc.checked_add(seg)
        })
    }
    fn remaining_body_matter(&self, id: usize, u: &RangeUnit) -> u64 {
        self.checked_remaining_body_matter(id, u).unwrap_or(0)
    }
    /// The body container of a unit appended to the roster (ADR-675).
    pub(super) fn push_body(&mut self, id: crate::matter::ContainerId, u: &RangeUnit) {
        let (quanta, masses) = self.body_tables(u);
        self.body_quanta.push(quanta); self.body_masses.push(masses);
        self.bodies.push(id);
    }
    pub(super) fn replace_body_tables(&mut self, id: usize, u: &RangeUnit) {
        let (q, m)=self.body_tables(u); self.body_quanta[id]=q; self.body_masses[id]=m;
    }
    pub(super) fn retain_factory_panels(&mut self, id: usize, kind: modding::range::RangeUnitKind) {
        let Some(tier) = super::economy::produce::kil_tier(kind) else { return };
        let mut slots = Vec::new();
        self.debris.for_each_chunk_fragment(|slot, f| {
            if f.chunk.as_ref().is_some_and(|c| {
                usize::from(c.template) == id && c.prior_kil() == 0
                    && c.segment.is_none() && c.body.is_none()
            }) {
                slots.push(slot);
            }
        });
        if !slots.is_empty() {
            for slot in slots {
                self.debris.fragments[slot].chunk.as_mut().unwrap().retain_kil(tier);
            }
            self.debris.bump_render_seq();
        }
    }
    /// Body container of each unit slot.
    pub(super) fn body_of(&self, id: usize) -> Option<crate::matter::ContainerId> {
        self.bodies.get(id).copied()
    }
    pub fn new(units: &[RangeUnit]) -> Self {
        Self::with_economy(units, None)
    }
    pub(super) fn with_economy(units: &[RangeUnit], data: Option<&modding::range_economy::RangeEconomy>) -> Self {
        let t =
            crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("stock tuning");
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .expect("range material IDs");
        let mut economy = Economy::new(modding::Kinds::new(), mats, 1, &t);
        let amount = economy.per_voxel(3);
        let bodies = units
            .iter()
            .map(|u| {
                let n = body_cells(u) * amount;
                economy.ledger.create(Kind::Body, n, n)
            })
            .collect();
        let source_densities = economy
            .mats
            .definitions()
            .map(|d| (d.id, d.density))
            .collect();
        let mut result = Self {
            prices: [None; 8],
            body_prices: [None; 16],
            source_densities,
            density_history: false,
            batch: None,
            releases: Default::default(),
            body_fragment_mm: t.body_fragment_mm,
            studio_panel_mm: t.studio_panel_mm,
            thermal_reserve: 0,
            hull_reserve: 0,
            ground_waits: false,
            canopy_pulverize_mask: 0,
            body_heat_reserve: 0,
            damage_waiting: false,
            damage_tick: 0,
            debris: Bursts::default(),
            admission: AdmissionProfile::default(),
            fragment_box: t.blast.fragment_box.clamp(1, 4) as u8,
            economy,
            tuning: t.blast,
            phase_changes: modding::heat::HeatTuning::from_ron(include_str!(
                "../../../data/heat.ron"
            ))
            .expect("heat tuning")
            .transforms,
            melt_flow: modding::heat::HeatTuning::from_ron(include_str!("../../../data/heat.ron"))
                .expect("heat tuning")
                .melt_flow,
            melt_tuning: modding::heat::HeatTuning::from_ron(include_str!("../../../data/heat.ron")).expect("heat tuning"),
            remaining_mj: 0,
            supplied_mj: 0,
            spent_mj: 0,
            bodies,
            body_densities: std::array::from_fn(|i| data.and_then(|d| d.kind(modding::range::RangeUnitKind::ALL[i]))
                .map_or(0, |k| k.body_density)),
            body_quanta: Vec::new(), body_masses: Vec::new(),
            section_work: t.impact.detach_work_per_tick,
            section_jobs: t.impact.detach_jobs_per_tick,
            section_cursor: 0,
            felling: felling_front::Front::default(),
            felling_cursor: None,
            published_felling_pending: None,
            pulverized_visual: Vec::new(),
            last_published_visual_key: None,
        };
        for u in units {
            let (quanta, masses) = result.body_tables(u);
            result.body_quanta.push(quanta); result.body_masses.push(masses);
        }
        // Initial containers are authored stock, not income. Construct them
        // at their intrinsic physical value before any transaction exists.
        if result.body_densities.iter().any(|&d| d > 0) {
            let mats = modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron")).expect("range materials");
            result.economy = Economy::new(modding::Kinds::new(), mats, 1, &t);
            result.bodies = units.iter().enumerate().map(|(id, u)| {
                let amount = result.remaining_body_matter(id, u);
                result.economy.ledger.create(Kind::Body, amount, amount)
            }).collect();
            result.density_history = true;
        }
        result
    }
    /// Density of initial stock, never a live registry price. The fixed world
    /// pack is reconstructed before restoring its existing bodies and fuel.
    pub(super) fn source_density(&self, material: modding::Mat) -> u32 {
        self.source_densities
            .binary_search_by_key(&material, |d| d.0)
            .map_or(0, |i| self.source_densities[i].1)
    }
    /// Read capacity once per atomic fracture batch. Body components and
    /// successful terrain claims consume the same conservative reservations.
    pub(crate) fn claim_room(&mut self) -> u32 {
        self.batch
            .as_ref()
            .and_then(|batch| batch.room)
            .unwrap_or_else(|| self.scan_claim_room())
    }
    /// Side-effect-free read of current claim capacity (for parallel wave hibernation gating).
    #[inline]
    pub(crate) fn peek_claim_room(&self) -> u32 {
        self.batch
            .as_ref()
            .and_then(|batch| batch.room)
            .unwrap_or_else(|| {
                self.debris
                    .fragment_room(&self.tuning)
                    .saturating_sub(self.thermal_reserve)
            })
    }
    #[inline]
    pub(crate) fn sync_ground_admission(&mut self, hull_reserve: u32, ground_waits: bool) {
        self.hull_reserve = hull_reserve;
        self.ground_waits = ground_waits;
    }
    #[inline]
    pub(crate) fn set_canopy_pulverize_materials(&mut self, mats: &[u16]) {
        let mut mask = 0u32;
        for &m in mats {
            if (1..32).contains(&m) {
                mask |= 1u32 << m;
            }
        }
        self.canopy_pulverize_mask = mask;
    }
    #[inline]
    pub(crate) fn canopy_pulverize(&self, mat: u16) -> bool {
        mat < 32 && (self.canopy_pulverize_mask & (1u32 << mat)) != 0
    }
    #[inline]
    fn merge_dust(f: &Felling, extra_dust: &[u16]) -> ([u16; 4], usize) {
        if extra_dust.is_empty() {
            let mut out = [0u16; 4];
            out[0] = f.dust_materials[0];
            return (out, 1);
        }
        let mut out = [0u16; 4];
        let mut len = 0usize;
        for &m in f.dust_materials.iter().chain(extra_dust) {
            if m != 0 && len < out.len() && !out[..len].contains(&m) {
                out[len] = m;
                len += 1;
            }
        }
        if len == 0 {
            (out, 1)
        } else {
            (out, len)
        }
    }
    #[inline]
    pub(crate) fn non_pulverizing_hull_reserve(&self) -> u32 {
        non_pulverizing_hull_reserve(&self.tuning, self.hull_reserve, self.ground_waits)
    }
    #[inline]
    pub(crate) fn thermal_reserve(&self) -> u32 {
        self.thermal_reserve
    }
    #[inline]
    pub(crate) fn ground_crumb_room(&self) -> u32 {
        self.debris
            .fragment_room(&self.tuning)
            .saturating_sub(self.non_pulverizing_hull_reserve())
    }
    /// Maximum `ground_crumb_room` achievable once currently flying fragments
    /// settle and open claims confirm under the current `self.tuning` capacities
    /// (without relying on future pool growth that may never trigger).
    pub(crate) fn max_admissible_ground_crumb_room<F: Fn([u32; 3]) -> bool>(
        &mut self,
        world: &World,
        autonomous_weathering: bool,
        rebake: Option<RebakeAllowance<'_>>,
        make_permanently_blocked: impl FnOnce() -> F,
    ) -> usize {
        let mut chunk_count = 0usize;
        self.debris.for_each_chunk_fragment(|_, _| chunk_count += 1);
        let max_resting = self.tuning.max_resting_fragments as usize;
        let settled_overflow = if autonomous_weathering {
            0
        } else {
            let total_parkable = self.debris.total_parkable();
            if total_parkable <= max_resting {
                0
            } else if let Some(rb) = rebake.filter(|rb| {
                rb.cell_budget > 0
                    && !rb.materials.is_empty()
                    && max_resting
                        >= rb
                            .resting_threshold
                            .saturating_add(rb.batch_hysteresis.max(1))
            }) {
                let permanently_blocked = make_permanently_blocked();
                self.debris
                    .non_rebakeable_parkable_count(
                        world,
                        &self.economy,
                        &self.tuning,
                        rb.cell_budget,
                        rb.materials,
                        permanently_blocked,
                    )
                    .saturating_sub(max_resting)
            } else {
                total_parkable - max_resting
            }
        };
        let permanent_working = chunk_count.saturating_add(settled_overflow);
        let fly_cap = self.tuning.max_flying as usize;
        let work_cap = (self.tuning.max_fragments as usize).saturating_sub(permanent_working);
        fly_cap
            .min(work_cap)
            .saturating_sub(self.non_pulverizing_hull_reserve() as usize)
    }
    pub(crate) fn set_restored_felling_cursor(
        &mut self,
        cursor: (u64, u64),
        dims: [u32; 3],
    ) -> Option<()> {
        if self.felling.len() == 0 || (cursor.0 | cursor.1) >> 63 != 0 {
            return None;
        }
        let p = fell_cell(cursor.0);
        let seed = fell_cell(cursor.1);
        if (0..3).any(|a| {
            p[a] < -1
                || p[a] > dims[a] as i32
                || seed[a] < 0
                || seed[a] >= dims[a] as i32
                || [p[a], seed[a]].into_iter().any(|v| {
                    let shifted = i64::from(v) + FELL_BIAS;
                    shifted < 0 || shifted > FELL_MASK as i64
                })
        }) || fell_key(p) != cursor.0
            || fell_key(seed) != cursor.1
        {
            return None;
        }
        self.felling_cursor = Some(cursor);
        Some(())
    }
    pub(super) fn reserve_heat(&mut self, body: usize, ground: usize) {
        let limit = if self.damage_waiting {
            crate::burst::routine_fragment_share(
                self.debris.fragment_room(&self.tuning),
                true,
                self.damage_tick,
            ) as usize
        } else {
            self.tuning.max_flying as usize
        };
        self.body_heat_reserve = body.min(limit) as u32;
        self.thermal_reserve = body.saturating_add(ground).min(limit) as u32;
    }
    /// Rebuilt from authoritative continuations; never saved as scheduler state.
    pub(super) fn reserve_damage(&mut self, waiting: bool, tick: u64) {
        self.damage_waiting = waiting;
        self.damage_tick = tick;
    }
    fn routine_batch_room(&mut self) -> RoutineBatchRoom {
        RoutineBatchRoom::new_routine(
            &mut self.admission,
            &self.debris,
            &self.tuning,
            self.thermal_reserve,
            self.hull_reserve,
            self.ground_waits,
            self.damage_waiting,
            self.damage_tick,
        )
    }
    fn routine_fragment_room(&mut self) -> u32 {
        self.routine_batch_room().allowance(&self.debris)
    }
    fn ordinary_fragment_room(&mut self) -> u32 {
        ordinary_fragment_room_fields(
            &mut self.admission,
            &self.debris,
            &self.tuning,
            self.thermal_reserve,
        )
    }
    fn scan_claim_room(&mut self) -> u32 {
        self.admission.room_scans += 1;
        self.admission.room_items += self.debris.fragments.len() as u64;
        self.ordinary_fragment_room()
    }
    fn consume_body_slot(&mut self) {
        if let Some(room) = self.batch.as_mut().and_then(|batch| batch.room.as_mut()) {
            assert!(*room > 0);
            *room -= 1;
        }
    }
    pub fn felling_pending(&self) -> usize {
        self.published_felling_pending
            .unwrap_or_else(|| self.felling.len())
    }
    /// Stable identity of the first pending record, without a full queue scan.
    /// Not a work selector: felling still uses its existing ordered queue.
    pub fn felling_head(&self) -> Option<(u64, u64)> {
        self.felling.first()
    }
    /// Read-only, potentially expensive diagnostic for a completed bench.
    /// It never influences the felling order or simulation state.
    pub fn felling_profile(&self, w: &World, f: &Felling) -> FellingProfile {
        let mut result = FellingProfile {
            pending: self.felling.len(),
            storage_words: self.felling.words(),
            ..FellingProfile::default()
        };
        let mut last = None;
        let mut seeds = std::collections::BTreeSet::new();
        for (p, seed) in self.felling.iter() {
            let (p, seed) = (fell_cell(p), fell_cell(seed));
            if last != Some(p) {
                result.positions += 1;
                last = Some(p);
            }
            seeds.insert(seed);
            if p[0] < 0
                || p[1] < 0
                || p[2] < 0
                || p[0] >= w.nx as i32
                || p[1] >= w.ny as i32
                || p[2] >= w.nz as i32
            {
                result.outside += 1;
                continue;
            }
            let q = p.map(|v| v as u32);
            result.yielding += usize::from(f.materials.contains(&w.material(q[0], q[1], q[2])));
            result.claimed += usize::from(self.debris.claimed(q));
        }
        result.seeds = seeds.len();
        result
    }
    /// What hangs from a cut falls: connected yielding matter no lower than
    /// the cut and within the radius. Below the cut a stump keeps standing.
    fn spread(&mut self, p: [i32; 3], seed: [i32; 3], radius: i32) {
        let seed_key = fell_key(seed);
        for a in 0..3 {
            for d in [-1, 1] {
                let mut q = p;
                q[a] += d;
                let far = (0..3).map(|k| (q[k] - seed[k]).pow(2)).sum::<i32>() > radius * radius;
                if !far && q[1] >= seed[1] {
                    self.admission.felling[0] +=
                        u64::from(self.felling.insert((fell_key(q), seed_key)));
                }
            }
        }
    }
    /// A paid, confirmed trunk cut releases its connected crown by the same
    /// bounded frontier as a vehicle cut. No second fracture charge or kick.
    /// Nearby cuts share one upper seed per radius-wide horizontal tile, so
    /// a wave does not queue an independent crown walk for every trunk voxel.
    pub(super) fn release_nuclear_crowns(
        &mut self,
        w: &World,
        f: &Felling,
        fields: &[([i32; 3], [i32; 3])],
    ) {
        if !f.materials.contains(&5) {
            return;
        }
        let tile = f.radius.max(1);
        let mut seeds = std::collections::BTreeMap::<[i32; 2], [i32; 3]>::new();
        for &(edit, previous) in w.completed() {
            if edit.mat != AIR
                || previous != 5
                || edit.by == crate::heat::FIRE
                || edit.by == crate::heat::VAPOR
                || edit.expected_material().is_some_and(|x| x != previous)
            {
                continue;
            }
            let p = [edit.x as i32, edit.y as i32, edit.z as i32];
            if !fields
                .iter()
                .any(|(lo, hi)| (0..3).all(|a| lo[a] <= p[a] && p[a] < hi[a]))
            {
                continue;
            }
            let key = [p[0].div_euclid(tile), p[2].div_euclid(tile)];
            seeds
                .entry(key)
                .and_modify(|seed| {
                    if p[1] > seed[1] || (p[1] == seed[1] && p < *seed) {
                        *seed = p;
                    }
                })
                .or_insert(p);
        }
        for seed in seeds.into_values() {
            // A later fill in the same drain can have repaired the cut.
            if material(w, seed) == AIR {
                self.spread(seed, seed, f.radius);
            }
        }
    }
    /// Cut every listed cell now: the hull stands in them. The fracture work
    /// is the vehicle's, supplied and spent in the same call; the kinetic
    /// share throws the pieces away from the hull. Rejected contact cells join
    /// the saved felling frontier: the hull may leave before room is available.
    pub fn fell(&mut self, w: &mut World, cells: &[[u32; 3]], at: [i32; 3], f: &Felling) -> usize {
        self.fell_in(w, cells, at, f, true)
    }
    /// One atomic claim-only phase. All hull cuts and the existing frontier
    /// share a lazy capacity scan; no confirmation, physics, heat reservation
    /// or tuning mutation can intervene while this method owns Matter/World.
    pub fn felling_phase<'a>(
        &mut self,
        w: &mut World,
        cuts: impl IntoIterator<Item = (&'a [[u32; 3]], [i32; 3])>,
        f: &Felling,
    ) {
        self.felling_phase_with_dust(w, cuts, f, &[]);
    }
    pub fn felling_phase_with_dust<'a>(
        &mut self,
        w: &mut World,
        cuts: impl IntoIterator<Item = (&'a [[u32; 3]], [i32; 3])>,
        f: &Felling,
        extra_dust: &[u16],
    ) {
        let mut room = None;
        for (cells, at) in cuts {
            self.fell_with_room(w, cells, at, f, extra_dust, true, &mut room);
        }
        self.step_felling_with_room(w, f, extra_dust, true, &mut room);
    }
    #[cfg(test)]
    pub(crate) fn set_reference_felling_for_test(&mut self) {
        self.felling = felling_front::Front::reference([]);
    }
    pub(crate) fn fell_in(
        &mut self,
        w: &mut World,
        cells: &[[u32; 3]],
        at: [i32; 3],
        f: &Felling,
        optimized: bool,
    ) -> usize {
        self.fell_with_room(w, cells, at, f, &[], optimized, &mut None)
    }
    fn fell_with_room(
        &mut self,
        w: &mut World,
        cells: &[[u32; 3]],
        at: [i32; 3],
        f: &Felling,
        extra_dust: &[u16],
        optimized: bool,
        room: &mut Option<RoutineBatchRoom>,
    ) -> usize {
        if cells.is_empty() {
            return 0;
        }
        let (dust_buf, dust_len) = Self::merge_dust(f, extra_dust);
        let dust_materials = &dust_buf[..dust_len];
        if optimized {
            self.felling
                .sync_profile([w.nx, w.ny, w.nz], &f.materials, dust_materials);
        }
        let has_yielding_dust = f.materials.iter().any(|m| dust_materials.contains(m));
        let use_seen_cache = optimized && !self.felling.has_reference();
        let mut seen_deferred = [(u64::MAX, 0u64); DEFERRED_WORDS];
        let mut cut = 0;
        let mut deferred = optimized
            && room.is_some_and(|r| r.allowance(&self.debris) == 0)
            && self.debris.claims() == 0;
        let mut mat_cursor = voxel::World::mat_cursor();
        for &p in cells {
            let key = fell_key(p.map(|v| v as i32));
            let (w_key, bit) = (key >> 6, 1u64 << (key & 63));
            let bucket = deferred_word_bucket(w_key);
            // After a physical refusal this call registers contacts. An existing
            // self-seed already owns that work: cache 64-Z contact words across
            // the hull's Z rows so parked/creeping hulls do not re-walk B-trees.
            // When yielding dust exists, only verified physical non-dust bits may
            // skip reading `m` so dust contacts still cut immediately.
            if optimized && deferred {
                if use_seen_cache {
                    if seen_deferred[bucket].0 != w_key {
                        let mask = if has_yielding_dust {
                            self.felling
                                .verified_contact_word(w_key, word_epoch_tag(w, w_key))
                        } else {
                            self.felling.contact_word(w_key)
                        };
                        seen_deferred[bucket] = (w_key, mask);
                    }
                    if seen_deferred[bucket].1 & bit != 0 {
                        continue;
                    }
                } else if !has_yielding_dust && self.felling.contains(&(key, key)) {
                    continue;
                }
            }
            let m = w.material_cached(&mut mat_cursor, p[0], p[1], p[2]);
            if m == AIR
                || !f.materials.contains(&m)
                || self.debris.claimed(p)
                || !claimable(w, p.map(|v| v as i32))
            {
                continue;
            }
            if dust_materials.contains(&m) {
                if w.has_pending_dig(p[0], p[1], p[2]) {
                    continue;
                }
                w.queue_edit(voxel::world::Edit::pulverize_if(p[0], p[1], p[2], m));
                let (cost, _) = self.cost_cached(m);
                if self.felling.remove(&(key, key)) {
                    self.admission.felling[2] += 1;
                    if use_seen_cache && seen_deferred[bucket].0 == w_key {
                        seen_deferred[bucket].1 &= !bit;
                    }
                }
                self.supplied_mj += cost;
                self.spent_mj += cost;
                cut += 1;
                // Canopy-pulverize contacts (`extra_dust`) trim the overlapped
                // foliage in place without flood-stripping untouched bystander
                // trunks or spawning per-leaf R=14 frontiers.
                if !extra_dust.contains(&m) {
                    self.spread(p.map(|v| v as i32), p.map(|v| v as i32), f.radius);
                }
                continue;
            }
            if deferred {
                let ver_epoch = optimized.then(|| word_epoch_tag(w, w_key)).flatten();
                let (fresh, mask) = self.felling.insert_contact(key, ver_epoch);
                if use_seen_cache {
                    let cached_mask = if has_yielding_dust {
                        self.felling.verified_contact_word(w_key, ver_epoch)
                    } else {
                        mask
                    };
                    seen_deferred[bucket] = (w_key, cached_mask);
                }
                self.admission.felling[0] += u64::from(fresh);
                continue;
            }
            let (cost, _) = self.cost_cached(m);
            let mut capacity = if optimized {
                room.get_or_insert_with(|| self.routine_batch_room())
                    .allowance(&self.debris)
            } else {
                // Preserve diagnostic `ordinary_room_scans` per-attempt accounting on the
                // unoptimized reference branch while enforcing identical initial-batch
                // `damage_hold` and signed bridge reserve protection (`RoutineBatchRoom`).
                match *room {
                    Some(batch) => {
                        let _ = self.routine_fragment_room();
                        batch.allowance(&self.debris)
                    }
                    None => {
                        let batch = self.routine_batch_room();
                        *room = Some(batch);
                        batch.allowance(&self.debris)
                    }
                }
            };
            let claimed = self.debris.claim_voxel_with_room(
                w,
                p,
                m,
                at,
                0,
                self.fragment_box,
                &self.tuning,
                &mut capacity,
            );
            if !claimed {
                deferred = true;
                let ver_epoch = optimized.then(|| word_epoch_tag(w, w_key)).flatten();
                let (fresh, mask) = self.felling.insert_contact(key, ver_epoch);
                if use_seen_cache {
                    let cached_mask = if has_yielding_dust {
                        self.felling.verified_contact_word(w_key, ver_epoch)
                    } else {
                        mask
                    };
                    seen_deferred[bucket] = (w_key, cached_mask);
                }
                self.admission.felling[0] += u64::from(fresh);
                continue;
            }
            if self.felling.remove(&(key, key)) {
                self.admission.felling[2] += 1;
                if use_seen_cache && seen_deferred[bucket].0 == w_key {
                    seen_deferred[bucket].1 &= !bit;
                }
            }
            self.supplied_mj += cost;
            self.spent_mj += cost;
            cut += 1;
            let seed = p.map(|v| v as i32);
            self.spread(seed, seed, f.radius);
        }
        if self.felling.len() == 0 {
            self.felling_cursor = None;
        }
        cut
    }
    /// Release the crown hanging from earlier cuts: connected yielding cells
    /// within the radius leave as unpowered debris or configured dust.
    /// Nothing is paid twice; full pools postpone physical pieces.
    pub fn step_felling(&mut self, w: &mut World, f: &Felling) {
        self.step_felling_in(w, f, true);
    }
    pub(crate) fn step_felling_in(&mut self, w: &mut World, f: &Felling, optimized: bool) {
        self.step_felling_with_room(w, f, &[], optimized, &mut None);
    }
    fn step_felling_with_room(
        &mut self,
        w: &mut World,
        f: &Felling,
        extra_dust: &[u16],
        optimized: bool,
        room: &mut Option<RoutineBatchRoom>,
    ) {
        let (dust_buf, dust_len) = Self::merge_dust(f, extra_dust);
        let dust_materials = &dust_buf[..dust_len];
        if optimized {
            self.felling
                .sync_profile([w.nx, w.ny, w.nz], &f.materials, dust_materials);
        }
        if self.felling.len() == 0 {
            self.felling_cursor = None;
            return;
        }
        if f.cells_per_tick == 0 {
            return;
        }
        let mut claimed_grid: Option<ClaimedGrid> =
            (optimized && self.debris.claims() > 0).then(|| ClaimedGrid::new(w, &self.debris));
        let mut left = f.cells_per_tick;
        let initial_cursor = self.felling_cursor;
        let mut wrapped = false;
        let mut upper_inclusive: Option<(u64, u64)> = None;
        let mut after = initial_cursor;
        let mut last_processed: Option<(u64, u64)> = None;
        let mut cursor = felling_front::Cursor::default();
        let mut mat_cursor = voxel::World::mat_cursor();
        while left > 0 {
            if optimized && room.is_none_or(|r| r.allowance(&self.debris) == 0) {
                if let Some((w_key, first_p, last_p, take_n, rem_after, verified, ver_epoch)) =
                    self.felling.peek_verified_contact_run_bounded(
                        after,
                        left,
                        upper_inclusive,
                        &mut cursor,
                    )
                {
                    if word_epoch_tag(w, w_key) != Some(ver_epoch) {
                        self.felling.clear_word_verified(w_key, &mut cursor);
                    } else {
                        let [x, y, z0] = fell_cell(first_p);
                        let [_, _, z1] = fell_cell(last_p);
                        if z0 > 0 && (z1 as u32) + 1 < w.nz {
                            let span_clear = if self.debris.claims() == 0 {
                                true
                            } else {
                                let grid = claimed_grid
                                    .get_or_insert_with(|| ClaimedGrid::new(w, &self.debris));
                                !grid.z_span_pm4_possibly_touched(
                                    x as u32, y as u32, z0 as u32, z1 as u32,
                                ) || !self.debris.claims_touch_box(
                                    [
                                        (x as u32).saturating_sub(4),
                                        (y as u32).saturating_sub(4),
                                        (z0 as u32).saturating_sub(4),
                                    ],
                                    [(x as u32) + 4, (y as u32) + 4, (z1 as u32) + 4],
                                )
                            };
                            if span_clear
                                && room
                                    .get_or_insert_with(|| self.routine_batch_room())
                                    .allowance(&self.debris)
                                    == 0
                            {
                                self.felling.advance_contact_word(
                                    w_key,
                                    rem_after,
                                    verified,
                                    ver_epoch,
                                    &mut cursor,
                                );
                                left -= take_n;
                                self.admission.felling[1] += u64::from(take_n);
                                self.admission.felling[4] += u64::from(take_n);
                                after = Some((last_p, last_p));
                                last_processed = Some((last_p, last_p));
                                continue;
                            }
                        }
                    }
                }
                if room.is_none_or(|r| r.allowance(&self.debris) == 0) {
                    let debris = &self.debris;
                    let admission = &mut self.admission;
                    let tuning = &self.tuning;
                    let thermal_reserve = self.thermal_reserve;
                    let hull_reserve = self.hull_reserve;
                    let ground_waits = self.ground_waits;
                    let damage_waiting = self.damage_waiting;
                    let damage_tick = self.damage_tick;
                    let grid_slot = &mut claimed_grid;
                    if let Some((last_pair, take_n)) =
                        self.felling.peek_verified_nearby_run_bounded(
                            after,
                            left,
                            upper_inclusive,
                            &mut cursor,
                            [w.nx, w.ny, w.nz],
                            |cell0, ep0| {
                                let q0 = cell0.map(|v| v as u32);
                                let Some(ci) = w.chunk_of(q0[0], q0[1], q0[2]) else {
                                    return (false, true, false);
                                };
                                if w.chunk_epoch(ci) != ep0 {
                                    return (false, true, false);
                                }
                                let (q0_clear, chunk_clear) = if debris.claims() == 0 {
                                    (true, true)
                                } else {
                                    let grid = grid_slot
                                        .get_or_insert_with(|| ClaimedGrid::new(w, debris));
                                    if grid.chunk_clear(ci) {
                                        (true, true)
                                    } else if !grid.cell_pm4_possibly_touched(q0) {
                                        (true, false)
                                    } else {
                                        let exact = !debris.claims_touch_box(
                                            q0.map(|v| v.saturating_sub(4)),
                                            q0.map(|v| v + 4),
                                        );
                                        (exact, false)
                                    }
                                };
                                if !q0_clear {
                                    return (false, false, false);
                                }
                                let cap = room
                                    .get_or_insert_with(|| {
                                        RoutineBatchRoom::new_routine(
                                            admission,
                                            debris,
                                            tuning,
                                            thermal_reserve,
                                            hull_reserve,
                                            ground_waits,
                                            damage_waiting,
                                            damage_tick,
                                        )
                                    })
                                    .allowance(debris);
                                if cap != 0 {
                                    return (false, false, false);
                                }
                                (true, false, chunk_clear)
                            },
                        )
                    {
                        left -= take_n;
                        self.admission.felling[1] += u64::from(take_n);
                        self.admission.felling[4] += u64::from(take_n);
                        after = Some(last_pair);
                        last_processed = Some(last_pair);
                        continue;
                    }
                }
            }
            let next_cand = self
                .felling
                .next_verified(after, &mut cursor)
                .filter(|&(raw, _)| upper_inclusive.is_none_or(|lim| raw <= lim));
            let Some((raw, ver_epoch)) = next_cand else {
                if !wrapped && initial_cursor.is_some() && self.felling.len() > 0 {
                    wrapped = true;
                    upper_inclusive = initial_cursor;
                    after = None;
                    cursor = felling_front::Cursor::default();
                    continue;
                }
                break;
            };
            last_processed = Some(raw);
            let (p, seed) = (fell_cell(raw.0), fell_cell(raw.1));
            left -= 1;
            self.admission.felling[1] += 1;
            if p[0] < 0
                || p[1] < 0
                || p[2] < 0
                || p[0] >= w.nx as i32
                || p[1] >= w.ny as i32
                || p[2] >= w.nz as i32
            {
                let next_after = if wrapped { Some(raw) } else { after.map(|_| raw) };
                self.felling.remove_popped(&raw, next_after, &mut cursor);
                self.admission.felling[2] += 1;
                after = next_after;
                continue;
            }
            let q = p.map(|v| v as u32);
            let is_claimed = if self.debris.claims() == 0 {
                false
            } else if optimized {
                let grid =
                    claimed_grid.get_or_insert_with(|| ClaimedGrid::new(w, &self.debris));
                grid.cell_pm4_possibly_touched(q) && self.debris.claimed(q)
            } else {
                self.debris.claimed(q)
            };
            if w.on_frame(q[0], q[1], q[2]) || is_claimed {
                let next_after = if wrapped { Some(raw) } else { after.map(|_| raw) };
                self.felling.remove_popped(&raw, next_after, &mut cursor);
                self.admission.felling[2] += 1;
                after = next_after;
                continue;
            }
            if ver_epoch != 0 && optimized {
                let expected_epoch = if raw.0 == raw.1 {
                    word_epoch_tag(w, raw.0 >> 6)
                } else {
                    w.chunk_of(q[0], q[1], q[2]).map(|ci| w.chunk_epoch(ci))
                };
                if expected_epoch != Some(ver_epoch) {
                    if raw.0 == raw.1 {
                        self.felling.clear_word_verified(raw.0 >> 6, &mut cursor);
                    } else {
                        self.felling.clear_nearby_verified(raw.0, &mut cursor);
                    }
                } else if w.solid(q[0], q[1], q[2]) {
                    let cap = room
                        .get_or_insert_with(|| self.routine_batch_room())
                        .allowance(&self.debris);
                    if cap == 0 {
                        let possibly_near_claim = if self.debris.claims() == 0 {
                            false
                        } else {
                            let grid = claimed_grid
                                .get_or_insert_with(|| ClaimedGrid::new(w, &self.debris));
                            grid.cell_pm4_possibly_touched(q)
                        };
                        if !possibly_near_claim
                            || !f.materials.iter().any(|&ym| {
                                !dust_materials.contains(&ym)
                                    && self.debris.can_claim_without_room(
                                        q,
                                        ym,
                                        self.fragment_box,
                                        &self.tuning,
                                    )
                            })
                        {
                            self.admission.felling[4] += 1;
                            after = Some(raw);
                            continue;
                        }
                    }
                }
            }
            let m = w.material_cached(&mut mat_cursor, q[0], q[1], q[2]);
            if m == AIR || !f.materials.contains(&m) {
                let next_after = if wrapped { Some(raw) } else { after.map(|_| raw) };
                self.felling.remove_popped(&raw, next_after, &mut cursor);
                self.admission.felling[2] += 1;
                after = next_after;
                continue;
            }
            if dust_materials.contains(&m) {
                self.felling.remove(&raw);
                cursor.invalidate();
                self.admission.felling[2] += 1;
                if wrapped || after.is_some() {
                    after = Some(raw);
                }
                if !w.has_pending_dig(q[0], q[1], q[2]) {
                    w.queue_edit(voxel::world::Edit::pulverize_if(q[0], q[1], q[2], m));
                    if p == seed {
                        let (cost, _) = self.cost_cached(m);
                        self.supplied_mj += cost;
                        self.spent_mj += cost;
                    }
                }
                self.admission.felling[3] += 1;
                if p != seed || !extra_dust.contains(&m) {
                    self.spread(p, seed, f.radius);
                }
                continue;
            }
            // Keep each cut's propagation origin; group only its physical pieces.
            let mut capacity = if optimized {
                room.get_or_insert_with(|| self.routine_batch_room())
                    .allowance(&self.debris)
            } else {
                match *room {
                    Some(batch) => {
                        let _ = self.routine_fragment_room();
                        batch.allowance(&self.debris)
                    }
                    None => {
                        let batch = self.routine_batch_room();
                        *room = Some(batch);
                        batch.allowance(&self.debris)
                    }
                }
            };
            let claimed = if optimized {
                (capacity > 0
                    || self
                        .debris
                        .can_claim_without_room(q, m, self.fragment_box, &self.tuning))
                    && self.debris.claim_voxel_with_room(
                        w,
                        q,
                        m,
                        seed,
                        0,
                        self.fragment_box,
                        &self.tuning,
                        &mut capacity,
                    )
            } else {
                self.debris.claim_voxel_with_room(
                    w,
                    q,
                    m,
                    seed,
                    0,
                    self.fragment_box,
                    &self.tuning,
                    &mut capacity,
                )
            };
            if !claimed {
                if optimized {
                    let next_epoch = if raw.0 == raw.1 {
                        word_epoch_tag(w, raw.0 >> 6)
                    } else {
                        w.chunk_of(q[0], q[1], q[2]).map(|ci| w.chunk_epoch(ci))
                    };
                    if let Some(ep) = next_epoch {
                        self.felling.mark_verified(&raw, ep, &mut cursor);
                    }
                }
                self.admission.felling[4] += 1;
                // Keep this work in place without B-tree remove/insert churn,
                // while still advancing bounded cleanup farther along the frontier.
                after = Some(raw);
                continue;
            }
            if let Some(grid) = &mut claimed_grid {
                grid.mark(q);
            }
            self.felling.remove(&raw);
            cursor.invalidate();
            self.admission.felling[2] += 1;
            if wrapped || after.is_some() {
                after = Some(raw);
            }
            // A self-seed is a hull contact rejected before a successful cut.
            // Charge its fracture once, on admission. The hull has already
            // left, so delayed contact debris starts without an outward kick.
            if p == seed {
                let (cost, _) = self.cost_cached(m);
                self.supplied_mj += cost;
                self.spent_mj += cost;
            }
            self.admission.felling[3] += 1;
            self.spread(p, seed, f.radius);
        }
        self.felling_cursor = if self.felling.len() == 0 {
            None
        } else {
            after.or(last_processed)
        };
    }
    pub(super) fn fragment_size(&mut self, size: u32) {
        self.fragment_box = size.clamp(1, 4) as u8;
    }
    /// Cells per side of the box the current burst's pieces are grouped in.
    pub(super) fn fragment_box(&self) -> u8 {
        self.fragment_box
    }
    pub fn begin(&mut self, joules: u32, fragment_box: u32) {
        self.begin_mj(u64::from(joules) * 1000, fragment_box);
    }
    /// Finite payload budget; shared by small charges and strategic warheads.
    pub fn begin_mj(&mut self, energy_mj: u64, fragment_box: u32) {
        self.fragment_box = fragment_box.clamp(1, 4) as u8;
        self.remaining_mj = energy_mj;
        self.supplied_mj += self.remaining_mj;
    }
    /// Count a ground claim the wave has no energy for, as `ground`
    /// would refuse it: on the frame, or unaffordable. Diagnostic only.
    #[cfg(test)]
    pub(crate) fn count_unpaid(&mut self, w: &World, p: [i32; 3]) {
        let gate = if claimable(w, p) { 1 } else { 5 };
        self.admission.ground[gate] += 1;
    }
    /// Same refused claims as the scalar path, without visiting every voxel.
    /// Only exact occupancy is needed when pressure is sufficient and no
    /// registered material is affordable. The world's frame remains separate.
    pub(super) fn count_unpaid_mask(
        &mut self,
        w: &World,
        p: [i32; 3],
        edge: i32,
        mask: &super::contact_mask::Mask,
        from: usize,
    ) {
        let total = mask.count_ones() as usize - mask.rank(from);
        if total == 0 {
            return;
        }
        let lo = [0, 1, 2].map(|a| (1 - p[a]).clamp(0, edge));
        // The top of the world is not part of its immutable frame.
        let end = [w.nx as i32 - 1, w.ny as i32, w.nz as i32 - 1];
        let hi = [0, 1, 2].map(|a| (end[a] - p[a]).clamp(0, edge));
        let inner = if lo == [0; 3] && hi == [edge; 3] {
            total
        } else {
            let mut count = 0;
            if lo[0] < hi[0] {
                for z in lo[2]..hi[2] {
                    for y in lo[1]..hi[1] {
                        let row = (edge * (y + edge * z)) as usize;
                        count += mask
                            .count_range((row + lo[0] as usize).max(from), row + hi[0] as usize)
                            as usize;
                    }
                }
            }
            count
        };
        self.admission.ground[1] += inner as u64;
        self.admission.ground[5] += (total - inner) as u64;
    }
    /// What claiming one voxel of this ground costs, millijoules.
    pub(crate) fn ground_price(&self, mat: u16) -> u64 {
        self.cost(mat).0
    }
    fn cost(&self, mat: u16) -> (u64, u64) {
        let d = self.economy.mats.get(mat).expect("range material");
        crate::burst::fracture_cost_mj(d.strength, voxel::unit::WORLD_MM, &self.tuning)
    }

    #[inline]
    fn cost_cached(&mut self, mat: u16) -> (u64, u64) {
        let key = [
            self.economy.mats.get(mat).expect("range material").strength,
            self.tuning.fracture_kj_m3_per_strength,
            self.tuning.motion_pct,
        ];
        let index = usize::from(mat) % self.prices.len();
        if let Some((saved, price)) = self.prices[index] {
            if saved == key {
                return price;
            }
        }
        let price = self.cost(mat);
        self.prices[index] = Some((key, price));
        price
    }

    fn pay(&mut self, cost: u64) {
        self.remaining_mj -= cost;
        self.spent_mj += cost;
    }
    /// Loose terrain the world let go of (ADR-299, ADR-300) crumbles into
    /// pieces of its own matter. Returns pieces made and cells put back.
    pub fn collapse(
        &mut self,
        w: &mut World,
        cells: &[([u32; 3], voxel::store::Mat)],
    ) -> (usize, usize) {
        let cap = self.ground_crumb_room();
        self.debris.pieces_from_cells_capped(
            w,
            cells,
            &mut self.economy,
            &self.tuning,
            self.fragment_box,
            cap,
        )
    }
    /// Loose terrain that fell on an annihilating range (ADR-285) leaves
    /// no pieces: its matter goes to the annihilation sink at once.
    pub fn annihilate_cells(&mut self, cells: &[([u32; 3], voxel::store::Mat)]) {
        for &(_, mat) in cells {
            let amount = self.economy.per_voxel(mat);
            self.economy.ledger.reveal(self.economy.ground, amount);
            self.economy
                .ledger
                .sink(self.economy.ground, amount, Sink::Annihilation);
        }
    }
    /// Confirmed unclaimed pulverize edits (`Edit::pulverize_if`) route to
    /// `Sink::Pulverised` rather than `Sink::Annihilation`.
    pub fn pulverize_cells(&mut self, cells: &[([u32; 3], voxel::store::Mat)]) {
        const VISUAL_CAP: usize = 512;
        for &(_, mat) in cells {
            let amount = self.economy.per_voxel(mat);
            self.economy.ledger.reveal(self.economy.ground, amount);
            self.economy
                .ledger
                .sink(self.economy.ground, amount, Sink::Pulverised);
        }
        let room = VISUAL_CAP.saturating_sub(self.pulverized_visual.len());
        if room > 0 && !cells.is_empty() {
            let step = (cells.len() / room).max(1);
            for &(p, mat) in cells.iter().step_by(step) {
                if (mat == 4 || mat == 5) && self.pulverized_visual.len() < VISUAL_CAP {
                    self.pulverized_visual.push((p, mat));
                }
            }
        }
    }
    /// A voxel that melted (ADR-290): it runs off as debris of its own
    /// material, its matter moving from the ground to the piece, with no
    /// throw. `false` when the pool has no room; it then stays hot.
    pub fn melt(&mut self, w: &mut World, p: [u32; 3]) -> bool {
        self.melt_with_room(w, p, &mut None, false)
    }
    /// Claim-only terrain pass. A reservation never survives confirmation,
    /// fragment physics, tuning changes, or the end of the caller's pass.
    fn melt_with_room(
        &mut self,
        w: &mut World,
        p: [u32; 3],
        room: &mut Option<RoutineBatchRoom>,
        thermal: bool,
    ) -> bool {
        self.admission.terrain_melt[0] += 1;
        let m = w.material(p[0], p[1], p[2]);
        if m == 0 || self.economy.mats.get(m).is_none() || !claimable(w, p.map(|v| v as i32)) {
            return false;
        }
        let batch = room.get_or_insert_with(|| {
            self.admission.terrain_melt[2] += 1;
            self.admission.terrain_melt[3] += self.debris.fragments.len() as u64;
            let reserve = self.non_pulverizing_hull_reserve();
            RoutineBatchRoom::new_melt(
                &mut self.admission,
                &self.debris,
                &self.tuning,
                thermal,
                self.body_heat_reserve,
                self.thermal_reserve,
                reserve,
            )
        });
        let mut capacity = batch.allowance(&self.debris);
        let at = p.map(|v| v as i32);
        let applied = self
            .debris
            .claim_voxel_with_room(w, p, m, at, 0, 2, &self.tuning, &mut capacity);
        self.admission.terrain_melt[1] += u64::from(applied);
        applied
    }
    /// Heat has already softened this cell. Transfer it without explosive
    /// fracture work or a launch impulse, like melted terrain.
    pub fn melt_unit(&mut self, id: usize, u: &RangeUnit, part: usize, cell: [usize; 3]) -> bool {
        let mut room = self.claim_room();
        let applied = self.melt_unit_with_room(id, u, part, cell, &mut room);
        if applied {
            self.consume_body_slot();
        }
        applied
    }
    /// Ordered thermal pass: only successful single-piece melts consume the
    /// caller's reservations; fragments cannot settle or wake inside the pass.
    pub(crate) fn melt_unit_with_room(
        &mut self,
        id: usize,
        u: &RangeUnit,
        part: usize,
        cell: [usize; 3],
        room: &mut u32,
    ) -> bool {
        if *room == 0 {
            self.admission.melt[1] += 1;
            return false;
        }
        let root_frame = u.root_frame(cell[1]);
        let (body, frame) = if part == 0 {
            (&u.body, &root_frame)
        } else {
            (&u.body.segments[part - 1].body, &u.seg_frames[part - 1])
        };
        let [x, y, z] = cell;
        if !body.vol.get(x, y, z) {
            return false;
        }
        let amount = self.body_quantum(id, part);
        let held = self.economy.ledger.create(Kind::Debris, 0, u64::MAX);
        assert_eq!(
            self.economy.ledger.transfer(self.bodies[id], held, amount),
            amount
        );
        let position = frame.world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
        let horiz = u
            .motion
            .velocity()
            .scale(Fx::from_ratio(1, crate::TICKS_PER_SECOND));
        let velocity = V3::new(
            horiz.x,
            u.motion.hull.vy.div(Fx::from_int(crate::TICKS_PER_SECOND)),
            horiz.z,
        );
        self.debris.emit_body_fragment(
            Fragment {
                id: 0,
                position,
                velocity,
                material: 3,
                paint: Some([1, body.finish_at(x, y, z), body.part_at(x, y, z) as u8]),
                mm: body.mm,
                basis: [frame.x, frame.y, frame.z],
                mass_g: self.body_mass(id, part),
                count: 1,
                shape: 1,
                side: 2,
                chunk: None,
                held,
                resting: false,
            },
            V3::ZERO,
            0,
            &self.tuning,
        );
        *room -= 1;
        self.admission.melt[0] += 1;
        true
    }
    pub(super) fn set_melt_tuning(&mut self, tuning: modding::heat::HeatTuning) {
        self.melt_tuning = tuning;
    }
    /// Preserve the physical quantum/grade and inherited motion; only its phase changes.
    /// Clamp detached droplet superheat to a physical ceiling (`8x` vaporisation
    /// threshold, at least `5000`) so `320_000_000`-heat siege-laser hits do not
    /// leave stationary droplets locked in `pool.flying` for 20-38 seconds.
    pub(super) fn liquefy_last_body_fragment(&mut self, heat: u32) {
        let idx = self
            .debris
            .fragments
            .len()
            .checked_sub(1)
            .expect("admitted body melt");
        let f = &mut self.debris.fragments[idx];
        if let Some(flow) = self.melt_flow.iter().flatten().find(|p| p.solid == f.material) {
            f.material = flow.liquid;
            f.basis = crate::burst::IDENTITY;
            f.side = 1;
            f.resting = false;
            let id = f.id;
            let base = self
                .economy
                .mats
                .get(flow.solid)
                .map_or(flow.freeze, |m| m.melt.max(flow.freeze))
                .saturating_mul(self.melt_tuning.vapor_heat_multiple.max(1));
            let vapor_threshold = ((u128::from(base) * u128::from(f.mm).pow(3))
                / u128::from(voxel::unit::WORLD_MM).pow(3))
                .clamp(1, u128::from(crate::heat::HEAT_CAP)) as u32;
            let max_liquid_heat = vapor_threshold
                .saturating_mul(8)
                .max(5000)
                .min(crate::heat::HEAT_CAP);
            self.debris
                .register_molten_fragment(idx, id, heat.min(max_liquid_heat));
        }
    }
    pub fn ground(&mut self, w: &mut World, p: [i32; 3], at: [i32; 3]) -> ClaimResult {
        if !claimable(w, p) {
            self.admission.ground[5] += 1;
            return ClaimResult::Indestructible;
        }
        let m = material(w, p);
        let (cost, motion) = self.cost_cached(m);
        if cost > self.remaining_mj {
            self.admission.ground[1] += 1;
            return ClaimResult::Unaffordable;
        }
        if self.canopy_pulverize(m) {
            let [x, y, z] = p.map(|v| v as u32);
            if w.has_pending_dig(x, y, z) || self.debris.claimed([x, y, z]) {
                self.admission.ground[4] += 1;
                return ClaimResult::Deferred;
            }
            w.queue_edit(voxel::world::Edit::pulverize_if(x, y, z, m));
            self.admission.pulverized += 1;
            self.pay(cost);
            return ClaimResult::Applied;
        }
        let mut room = self.claim_room();
        let applied = self.debris.claim_voxel_checked(
            w,
            p.map(|v| v as u32),
            m,
            at,
            motion,
            self.fragment_box,
            &self.tuning,
            &mut room,
        );
        if let Some(cached) = self.batch.as_mut().and_then(|batch| batch.room.as_mut()) {
            *cached = room;
        }
        if let Err(reason) = applied {
            use crate::burst::GroundClaimError;
            self.admission.ground[match reason {
                GroundClaimError::NoRoom => 2,
                GroundClaimError::ClaimLimit => 3,
                GroundClaimError::PendingCell => 4,
                GroundClaimError::Outside | GroundClaimError::Frame => 5,
            }] += 1;
            return ClaimResult::Deferred;
        }
        self.admission.ground[0] += 1;
        self.pay(cost);
        ClaimResult::Applied
    }
    /// A wave's ground cell (ADR-681). It becomes a piece where the pool
    /// has a slot and the claim ceiling has room; where neither has, the
    /// cell is dug all the same and its matter, taken by nobody, is the
    /// crater's (the "pulverised by a crater" sink). The price is the
    /// same either way, so the crater does not depend on how full the
    /// pool is. A cell another claim already holds still waits for it.
    /// `m` is the cell's material, as the caller has just read it.
    pub fn ground_or_pulverize(
        &mut self,
        w: &mut World,
        p: [i32; 3],
        m: voxel::store::Mat,
        at: [i32; 3],
    ) -> ClaimResult {
        self.ground_or_pulverize_scaled(w, p, m, at, 1000)
    }

    pub(crate) fn ground_or_pulverize_scaled(
        &mut self,
        w: &mut World,
        p: [i32; 3],
        m: voxel::store::Mat,
        at: [i32; 3],
        price_milli: u32,
    ) -> ClaimResult {
        if !claimable(w, p) {
            self.admission.ground[5] += 1;
            return ClaimResult::Indestructible;
        }
        if w.has_pending_dig(p[0] as u32, p[1] as u32, p[2] as u32) {
            self.admission.ground[4] += 1;
            return ClaimResult::Deferred;
        }
        let (cost, motion) = self.cost_cached(m);
        let cost = if price_milli == 1000 {
            cost
        } else {
            (u128::from(cost) * u128::from(price_milli) / 1000).min(u128::from(u64::MAX)) as u64
        };
        if cost > self.remaining_mj {
            self.admission.ground[1] += 1;
            return ClaimResult::Unaffordable;
        }
        if self.canopy_pulverize(m) {
            let [x, y, z] = p.map(|v| v as u32);
            if self.debris.claimed([x, y, z]) {
                self.admission.ground[4] += 1;
                return ClaimResult::Deferred;
            }
            w.queue_edit(voxel::world::Edit::pulverize_if(x, y, z, m));
            self.admission.pulverized += 1;
            self.pay(cost);
            return ClaimResult::Applied;
        }
        // At the claim ceiling a claim is refused for want of room or for
        // the ceiling, whichever is asked first, and either way the cell
        // is pulverised: neither question needs asking (the ceiling is
        // asked after the room, and both end the same here).
        if !self.ground_waits && self.debris.claims() >= self.tuning.max_claims as usize {
            let [x, y, z] = p.map(|v| v as u32);
            w.queue_edit(voxel::world::Edit::pulverize_if(x, y, z, m));
            self.admission.pulverized += 1;
            self.pay(cost);
            return ClaimResult::Applied;
        }
        // Ground pieces take only the room above the hulls' reserve. A
        // ground cell that waits for a slot waits for any: a reserve as
        // large as the pool would hold it for ever.
        let room = self.claim_room();
        let reserve = if self.ground_waits {
            0
        } else {
            self.hull_reserve
        };
        let before = room.saturating_sub(reserve);
        let mut ground = before;
        let applied = self.debris.claim_voxel_checked(
            w,
            p.map(|v| v as u32),
            m,
            at,
            motion,
            self.fragment_box,
            &self.tuning,
            &mut ground,
        );
        let room = (i64::from(room) - i64::from(before) + i64::from(ground)).max(0) as u32;
        if let Some(cached) = self.batch.as_mut().and_then(|batch| batch.room.as_mut()) {
            *cached = room;
        }
        use crate::burst::GroundClaimError;
        match applied {
            Ok(()) => self.admission.ground[0] += 1,
            Err(GroundClaimError::NoRoom | GroundClaimError::ClaimLimit) if !self.ground_waits => {
                let [x, y, z] = p.map(|v| v as u32);
                w.queue_edit(voxel::world::Edit::pulverize_if(x, y, z, m));
                self.admission.pulverized += 1;
            }
            Err(reason) => {
                self.admission.ground[match reason {
                    GroundClaimError::NoRoom => 2,
                    GroundClaimError::ClaimLimit => 3,
                    GroundClaimError::PendingCell => 4,
                    GroundClaimError::Outside | GroundClaimError::Frame => 5,
                }] += 1;
                return ClaimResult::Deferred;
            }
        }
        self.pay(cost);
        ClaimResult::Applied
    }
    pub fn body(
        &mut self,
        id: usize,
        u: &RangeUnit,
        cell: [usize; 3],
        pose: &crate::damage::Frame,
        at: [i32; 3],
    ) -> ClaimResult {
        self.claim_cell(id, 0, u, cell, pose, Some(at))
    }
    pub fn body_container(&self, id: usize) -> u32 {
        self.bodies[id]
    }
    /// A segment cell claimed by the wave: the same price and container as
    /// a root cell, thrown from the segment's own frame (ADR-278).
    pub fn body_segment(
        &mut self,
        id: usize,
        u: &RangeUnit,
        seg: usize,
        cell: [usize; 3],
        frame: &crate::damage::Frame,
        at: [i32; 3],
    ) -> ClaimResult {
        self.claim_cell(
            id,
            seg + 1,
            u,
            cell,
            frame,
            Some(at),
        )
    }
    /// A cell crushed where two hulls met (ADR-455): it pays the fracture
    /// alone and falls from where it stood instead of being thrown.
    /// `part` 0 is the root, `k` the segment `k - 1`.
    pub fn crush(
        &mut self,
        id: usize,
        u: &RangeUnit,
        part: usize,
        cell: [usize; 3],
        frame: &crate::damage::Frame,
    ) -> ClaimResult {
        self.claim_cell(id, part, u, cell, frame, None)
    }
    /// What crushing one body cell costs, millijoules: the fracture
    /// without the share a thrown piece carries (ADR-455).
    pub fn crush_price(&self) -> u64 {
        let (cost, motion) = self.cost(3);
        cost - motion
    }
    /// Exact mechanical price for this cell's physical volume and material grade.
    pub fn body_price(&mut self, body: &voxel::unit::UnitBody, cell: [usize; 3]) -> (u64, u64) {
        let strength = self.economy.mats.get(3).expect("body steel").strength;
        let role = body.part_at(cell[0], cell[1], cell[2]) as usize;
        let key = [
            strength,
            self.tuning.fracture_kj_m3_per_strength,
            self.tuning.motion_pct,
            u32::from(body.mm),
            body.fracture_milli[role],
        ];
        let index = (usize::from(body.mm) ^ role ^ body.fracture_milli[role] as usize)
            % self.body_prices.len();
        if let Some((saved, price)) = self.body_prices[index] {
            if saved == key {
                return price;
            }
        }
        let (cost, motion) = crate::burst::fracture_cost_mj(strength, body.mm, &self.tuning);
        let grade =
            u128::from(body.fracture_milli[body.part_at(cell[0], cell[1], cell[2]) as usize]);
        // Tougher material raises separation work, not the kinetic energy of
        // an otherwise identical fragment. Density, mass and momentum stay fixed.
        let fracture = ((u128::from(cost - motion) * grade).div_ceil(1000))
            .min(u128::from(u64::MAX - motion)) as u64;
        let price = (fracture + motion, motion);
        self.body_prices[index] = Some((key, price));
        price
    }
    /// Work beside a burst in flight pays from a budget of its own
    /// (ADR-455): the burst's remaining energy is set aside for the call
    /// and given back after it, so a crash in mid-burst neither spends nor
    /// refills what the burst has left.
    pub fn aside<R>(&mut self, mj: u64, work: impl FnOnce(&mut Self) -> R) -> R {
        let burst = std::mem::replace(&mut self.remaining_mj, mj);
        self.supplied_mj += mj;
        let r = work(self);
        self.remaining_mj = burst;
        r
    }
    /// One body cell leaves as a piece of its own and its matter moves
    /// from the body's container into the piece. Thrown from `from` with
    /// the kinetic share of its price, or, crushed, with no speed and for
    /// the fracture alone.
    fn claim_cell(
        &mut self,
        id: usize,
        part: usize,
        u: &RangeUnit,
        cell: [usize; 3],
        frame: &crate::damage::Frame,
        from: Option<[i32; 3]>,
    ) -> ClaimResult {
        let body = if part == 0 { &u.body } else { &u.body.segments[part - 1].body };
        let (mut cost, mut motion) = self.body_price(body, cell);
        if from.is_none() {
            (cost, motion) = (cost - motion, 0);
        }
        if cost > self.remaining_mj {
            self.admission.body[1] += 1;
            return ClaimResult::Unaffordable;
        }
        let reserved_component = self
            .batch
            .as_ref()
            .is_some_and(|batch| batch.room.is_some());
        let admitted = if reserved_component {
            self.batch.as_mut().unwrap().reserve(
                id,
                fracture::fracture_group(body, part, cell),
                cell,
                *frame,
                self.fragment_box,
                body.part_at(cell[0], cell[1], cell[2]) as u8,
                &self.tuning,
            )
        } else {
            self.claim_room() > 0
        };
        if !admitted {
            self.admission.body[2] += 1;
            return ClaimResult::Deferred;
        }
        let position = frame.world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
        let direction = match from {
            Some(at) => {
                let mut direction = position.sub(V3::new(
                    Fx::from_int(at[0]),
                    Fx::from_int(at[1]),
                    Fx::from_int(at[2]),
                ));
                direction.y = direction.y.add(
                    Fx::from_ratio(self.tuning.lift_pct as i32, 100)
                        .mul(direction.x.abs().add(direction.z.abs())),
                );
                if direction.len_sq() == Fx::ZERO {
                    frame.y
                } else {
                    direction
                }
            }
            None => frame.y,
        };
        let amount = self.body_quantum(id, part);
        let held = self.economy.ledger.create(Kind::Debris, 0, u64::MAX);
        assert_eq!(
            self.economy.ledger.transfer(self.bodies[id], held, amount),
            amount
        );
        let mass_g = self.body_mass(id, part);
        let [x, y, z] = cell;
        self.debris.emit_body_fragment(
            Fragment {
                id: 0,
                position,
                velocity: V3::ZERO,
                material: 3,
                paint: Some([1, body.finish_at(x, y, z), body.part_at(x, y, z) as u8]),
                mm: body.mm,
                basis: [frame.x, frame.y, frame.z],
                mass_g,
                count: 1,
                shape: 1,
                side: 2,
                chunk: None,
                held,
                resting: false,
            },
            direction,
            motion,
            &self.tuning,
        );
        if let Some(at) = from.filter(|_| u.body.joints.is_some()) {
            let chip = self.debris.fragments.last().expect("emitted chip");
            let used = release::work_mj(V3::ZERO, chip.velocity, mass_g);
            self.releases.credit(id, at, motion.saturating_sub(used));
        }
        if let Some(batch) = &mut self.batch {
            batch.record(
                self.debris.fragments.len() - 1,
                id,
                part,
                cell,
                *frame,
                self.fragment_box,
                &self.tuning,
                body,
                u.authored_template().is_some(),
                u.body.joints.is_some(),
            );
        }
        // Component admission already debited (or returned) the exact number
        // of final pieces. The scalar path still reserves one emitted cell.
        if !reserved_component {
            self.consume_body_slot();
        }
        self.admission.body[0] += 1;
        self.pay(cost);
        ClaimResult::Applied
    }
    /// Detached segments leave whole, with the body's motion, as chunks that
    /// keep their cells and shape; matter moves with them. A full pool only
    /// postpones the rest (ADR-278).
    pub fn shed_segments(&mut self, units: &mut [RangeUnit]) {
        self.shed_segments_budget(units, self.section_work);
    }
    pub fn shed_segments_budget(&mut self, units: &mut [RangeUnit], budget: u32) {
        self.releases.prepare(units, &self.body_masses);
        self.shed_segments_in(units, budget, &mut SectionRoom::default());
        self.releases.finish();
    }
    fn shed_segments_in(
        &mut self,
        units: &mut [RangeUnit],
        mut budget: u32,
        room: &mut SectionRoom,
    ) {
        for (id, u) in units.iter_mut().enumerate() {
            for &seg in &u.seg_shed {
                let i = usize::from(seg);
                if u.seg_sections[i].is_none() && u.body.segments[i].body.solid_count() > 0 {
                    u.seg_sections[i] = Some(crate::damage::SectionJob::new(
                        id as u32,
                        0,
                        u.body.segments[i].body.vol.clone(),
                    ));
                }
            }
            let mut changed = false;
            for seg in 0..u.seg_sections.len() {
                let Some(mut job) = u.seg_sections[seg].take() else {
                    continue;
                };
                loop {
                    let source = &u.body.segments[seg].body;
                    job.advance(source, &mut budget);
                    if !job.ready() || !room.take(self) {
                        break;
                    }
                    let (body, part) = job.commit(source);
                    let count = part.cells.len() as u32;
                    let mm = source.mm;
                    let frame = u.seg_frames[seg];
                    let chunk = crate::burst::chunk::Chunk::new(
                        id as u16, 1, part.cells, [frame; 2], part.shape,
                    )
                    .in_segment(seg as u8);
                    let amount = u64::from(count) * self.body_quantum(id, seg + 1);
                    let held = self.economy.ledger.create(Kind::Debris, 0, u64::MAX);
                    assert_eq!(
                        self.economy.ledger.transfer(self.bodies[id], held, amount),
                        amount
                    );
                    let speed = u
                        .motion
                        .drive
                        .vel
                        .div(Fx::from_int(crate::TICKS_PER_SECOND));
                    let mut velocity = V3::new(
                        fx::angle::cos(u.motion.drive.head).mul(speed),
                        u.motion.hull.vy.div(Fx::from_int(crate::TICKS_PER_SECOND)),
                        fx::angle::sin(u.motion.drive.head).mul(speed),
                    );
                    let vmax = Fx::from_ratio(
                        self.tuning.max_speed_mm_s as i32,
                        voxel::unit::WORLD_MM as i32 * crate::TICKS_PER_SECOND,
                    );
                    if velocity.len_sq() > vmax.mul(vmax) {
                        velocity = velocity.scale(vmax.div(velocity.len_sq().sqrt()));
                    }
                    let mut dents = voxel::impact::Dents::new();
                    for &cell in &chunk.cells {
                        let key = (seg as u8, cell);
                        if let Some(work) = u.seg_dents.remove(&key) {
                            dents.insert(cell, u64::from(work));
                        }
                        u.seg_removed.push(key);
                    }
                    let mut chunk = chunk.with_dents(dents);
                    chunk.enable_cell_contacts(u.authored_template().is_some() || u.body.joints.is_some());
                    let mass_g = self.body_mass(id, seg + 1) * u64::from(count);
                    let velocity = self.launch_section(id, mass_g, chunk.centre, velocity);
                    self.debris.emit_section(Fragment {
                        id: 0,
                        position: chunk.centre,
                        velocity,
                        material: 3,
                        paint: Some([1, 0, 0]),
                        mm,
                        // Its cells are placed by the captured segment frame:
                        // the basis is the turn since it left (ADR-468), and
                        // the frame's axes here turned it twice.
                        basis: crate::burst::IDENTITY,
                        mass_g,
                        count,
                        shape: 1,
                        side: 2,
                        chunk: Some(Box::new(chunk)),
                        held,
                        resting: false,
                    });
                    u.body.segments[seg].body = std::sync::Arc::unwrap_or_clone(body);
                    u.geom_rev = u.geom_rev.wrapping_add(1);
                    u.seg_detached += count as usize;
                    u.revision += u64::from(count);
                    changed = true;
                    if budget == 0 {
                        break;
                    }
                }
                if !job.finished() {
                    u.seg_sections[seg] = Some(job);
                }
                if u.body.segments[seg].body.solid_count() == 0 {
                    u.seg_shed.retain(|s| usize::from(*s) != seg);
                }
            }
            if changed {
                u.refresh_damage(id);
            }
        }
    }
    pub fn annihilate_body(&mut self, id: usize, count: usize) {
        let amount = count as u64 * self.body_quantum(id, 0);
        assert_eq!(
            self.economy
                .ledger
                .sink(self.bodies[id], amount, Sink::Annihilation),
            amount
        );
    }
    pub(super) fn annihilate_removed(&mut self, id: usize, u: &RangeUnit, root_before: usize, segment_before: usize) {
        let amount = (u.removed.len() - root_before) as u64 * self.body_quantum(id, 0)
            + u.seg_removed[segment_before..].iter().map(|(part, _)| self.body_quantum(id, usize::from(*part) + 1)).sum::<u64>();
        assert_eq!(self.economy.ledger.sink(self.bodies[id], amount, Sink::Annihilation), amount);
    }
    /// Same extractor and physical chunks as the game World. Disconnection
    /// was already paid for at the cut; the remaining section is transferred,
    /// never charged or annihilated a second time. A body shattered into many
    /// pieces sheds as many of them per tick as work and room allow, so the
    /// wave never waits a tick per piece.
    pub fn step_sections(&mut self, units: &mut [RangeUnit]) -> u32 {
        self.releases.prepare(units, &self.body_masses);
        let left = self.step_sections_in(units, &mut SectionRoom::default());
        self.releases.finish();
        left
    }
    /// One lazy capacity scan for root chunks followed by detached limbs.
    pub(super) fn step_unit_sections(&mut self, units: &mut [RangeUnit]) {
        self.releases.prepare(units, &self.body_masses);
        let mut room = SectionRoom::default();
        let work = self.step_sections_in(units, &mut room);
        self.shed_segments_in(units, work, &mut room);
        self.releases.finish();
    }
    fn step_sections_in(&mut self, units: &mut [RangeUnit], room: &mut SectionRoom) -> u32 {
        let n = units.len();
        if n == 0 {
            return self.section_work;
        }
        let mut left = self.section_work;
        let mut jobs = units
            .iter()
            .filter(|u| u.section.is_some())
            .count()
            .min(self.section_jobs as usize);
        for _ in 0..n {
            if jobs == 0 {
                break;
            }
            let id = self.section_cursor % n;
            self.section_cursor = (id + 1) % n;
            let u = &mut units[id];
            let Some(mut job) = u.section.take() else {
                continue;
            };
            let mut budget = left.div_ceil(jobs as u32);
            let start = budget;
            jobs -= 1;
            let mut committed = false;
            loop {
                job.advance(&u.body, &mut budget);
                if !job.ready() || !room.take(self) {
                    break;
                }
                committed = true;
                let (body, part) = job.commit(&u.body);
                let count = part.cells.len() as u32;
                let amount = u64::from(count) * self.body_quantum(id, 0);
                let held = self.economy.ledger.create(Kind::Debris, 0, u64::MAX);
                assert_eq!(
                    self.economy.ledger.transfer(self.bodies[id], held, amount),
                    amount
                );
                let chunk = crate::burst::chunk::Chunk::new(
                    id as u16,
                    1,
                    part.cells,
                    if (u.authored_template().is_some() || u.body.joints.is_some()) && u.body.turret_y != 0 {
                        [u.pose, u.root_frame(usize::from(u.body.turret_y))]
                    } else {
                        [u.pose; 2]
                    },
                    part.shape,
                )
                .with_turret_y(u.body.turret_y);
                let dents = chunk.cells.iter().filter_map(|c| {
                    u.dents.remove(c).map(|work| (*c, u64::from(work)))
                }).collect();
                let mut chunk = chunk.with_dents(dents);
                chunk.enable_cell_contacts(u.authored_template().is_some() || u.body.joints.is_some());
                u.removed.extend_from_slice(&chunk.cells);
                u.detached += count as usize;
                u.revision += u64::from(count);
                u.status.detached -= count;
                u.body = std::sync::Arc::unwrap_or_clone(body);
                u.geom_rev = u.geom_rev.wrapping_add(1);
                let horiz = u
                    .motion
                    .velocity()
                    .scale(Fx::from_ratio(1, crate::TICKS_PER_SECOND));
                let mut velocity = V3::new(
                    horiz.x,
                    u.motion.hull.vy.div(Fx::from_int(crate::TICKS_PER_SECOND)),
                    horiz.z,
                );
                let vmax = Fx::from_ratio(
                    self.tuning.max_speed_mm_s as i32,
                    voxel::unit::WORLD_MM as i32 * crate::TICKS_PER_SECOND,
                );
                if velocity.len_sq() > vmax.mul(vmax) {
                    velocity = velocity.scale(vmax.div(velocity.len_sq().sqrt()));
                }
                let mass_g = self.body_mass(id, 0) * u64::from(count);
                let velocity = self.launch_section(id, mass_g, chunk.centre, velocity);
                self.debris.emit_section(Fragment {
                    id: 0,
                    position: chunk.centre,
                    velocity,
                    material: 3,
                    paint: Some([1, 0, 0]),
                    mm: u.body.mm,
                    basis: [
                        V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                        V3::new(Fx::ZERO, Fx::ONE, Fx::ZERO),
                        V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
                    ],
                    mass_g,
                    count,
                    shape: 1,
                    side: 2,
                    chunk: Some(Box::new(chunk)),
                    held,
                    resting: false,
                });
                if budget == 0 {
                    break;
                }
            }
            left -= start - budget;
            let finished = job.finished();
            if !finished {
                u.section = Some(job);
            }
            // A job that ends without a commit still hands on: what was
            // cut loose outside its domain while it ran needs a job of
            // its own, or it hangs detached for good (ADR-444).
            if committed || finished {
                u.refresh_damage(id);
            }
        }
        left
    }
    pub fn flush(
        &mut self,
        w: &World,
        material: bool,
        gravity: i32,
        tick: u64,
        hulls: &[crate::burst::Hull],
        yielding: &[voxel::store::Mat],
    ) {
        self.flush_observed(
            w,
            material,
            gravity,
            tick,
            hulls,
            yielding,
            |_| {},
            &|_, _| {},
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn flush_observed(
        &mut self,
        w: &World,
        material: bool,
        gravity: i32,
        tick: u64,
        hulls: &[crate::burst::Hull],
        yielding: &[voxel::store::Mat],
        completed: impl FnMut(&'static str),
        task: &(impl Fn(usize, &'static str) + Sync),
    ) {
        self.flush_observed_interacting(
            w,
            material,
            gravity,
            tick,
            hulls,
            yielding,
            completed,
            task,
            |_, _, _| 0,
            |_, _| {},
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn flush_observed_interacting(
        &mut self,
        w: &World,
        material: bool,
        gravity: i32,
        tick: u64,
        hulls: &[crate::burst::Hull],
        yielding: &[voxel::store::Mat],
        mut completed: impl FnMut(&'static str),
        task: &(impl Fn(usize, &'static str) + Sync),
        water_op: impl FnMut([u32; 3], [u32; 3], u32) -> u32,
        heat_terrain: impl FnMut([u32; 3], u32),
    ) {
        // Unclaimed compare-and-remove edits are ablation, while dedicated
        // pulverize-if edits always credit `Sink::Pulverised`. Claimed
        // `dig_if` edits belong to debris, not these sinks.
        for &(edit, old) in w.completed() {
            if edit.mat == AIR
                && edit.by & voxel::world::RESERVED_BY_MASK != voxel::world::COLONY_DIG_PREFIX
                && edit.expected_material() == Some(old)
                && old != AIR
            {
                if edit.is_pulverize() {
                    self.pulverize_cells(&[([edit.x, edit.y, edit.z], old)]);
                } else if !self.debris.claimed([edit.x, edit.y, edit.z]) {
                    self.annihilate_cells(&[([edit.x, edit.y, edit.z], old)]);
                }
            }
        }
        // Extra pieces keep clear of the thermal reserve (ADR-659).
        self.debris.confirm_reserving(
            w.completed(),
            &mut self.economy,
            &self.tuning,
            self.thermal_reserve,
        );
        for &(by, mat) in w.taken() {
            // A voxel consumed by fire went to the combustion sink whatever
            // the weapon; the rest of an annihilating weapon's take is its.
            // A cell the collapse layer dug is nobody's take (ADR-300): it
            // falls as a body, crumbles into pieces, or was sunk already.
            let sink = if by == crate::heat::FIRE {
                Sink::Combustion
            } else if by == crate::heat::VAPOR {
                Sink::Pulverised
            } else if by == voxel::world::NOBODY
                || matches!(
                    by & voxel::world::RESERVED_BY_MASK,
                    voxel::world::COMPARE_IF_PREFIX
                        | voxel::world::PULVERIZE_IF_PREFIX
                        | 0xfffc_0000
                        | 0xfffb_0000
                        | super::rail::RAIL_BORER_DIG_TAG
                        | voxel::world::COLONY_DIG_PREFIX
                )
                || super::economy::dig_slot(by).is_some()
            {
                // Accounted by the associated edit owner, including the colony pipeline.
                continue;
            } else if !material {
                Sink::Annihilation
            } else {
                continue;
            };
            let amount = self.economy.per_voxel(mat);
            self.economy.ledger.reveal(self.economy.ground, amount);
            self.economy.ledger.sink(self.economy.ground, amount, sink);
        }
        completed("debris_confirm");
        self.debris.step_fragments_reserved(
            w,
            &mut self.economy,
            &self.tuning,
            Fx::from_ratio(gravity, crate::TICKS_PER_SECOND.pow(2)),
            tick,
            crate::burst::Surroundings { hulls, yielding },
            self.thermal_reserve,
            self.damage_waiting,
            completed,
            task,
        );
        let melt_tuning = modding::heat::HeatTuning { melt_flow: self.melt_flow, ..self.melt_tuning };
        self.debris.step_molten_interacting(
            w,
            &mut self.economy,
            &self.tuning,
            &melt_tuning,
            Fx::from_ratio(gravity, crate::TICKS_PER_SECOND.pow(2)),
            tick,
            hulls,
            water_op,
            heat_terrain,
        );
        self.thermal_reserve = 0;
        self.body_heat_reserve = 0;
        self.damage_waiting = false;
    }
    pub fn save(&self, b: &mut Blob) {
        assert!(self.batch.is_none(), "fracture batches are atomic");
        b.u8(self.fragment_box);
        b.u64(self.remaining_mj);
        b.u64(self.supplied_mj);
        b.u64(self.spent_mj);
        b.usize(self.section_cursor);
        b.u32(self.felling.len() as u32);
        for (p, seed) in self.felling.iter() {
            let (p, seed) = (fell_cell(p), fell_cell(seed));
            for v in p.iter().chain(seed.iter()) {
                b.i32(*v);
            }
        }
        self.debris.save(b);
        let (containers, sunk, initial, head, free) = self.economy.ledger.snapshot();
        b.usize(containers.len());
        for c in containers {
            b.u8(c.kind.code());
            b.u64(c.held);
            b.u64(c.cap);
            b.bool(c.alive);
        }
        for v in sunk {
            b.u64(v);
        }
        b.u64(initial);
        b.u32(head);
        b.u32s(&free);
    }
    pub fn load(&mut self, s: &mut Scan, w: &World, units: &[RangeUnit]) -> Option<()> {
        self.load_version(s, w, units, true)
    }
    /// `claim_materials`: the save holds each claim's material (ADR-659,
    /// snapshot version 61).
    pub fn load_version(
        &mut self,
        s: &mut Scan,
        w: &World,
        units: &[RangeUnit],
        claim_materials: bool,
    ) -> Option<()> {
        self.admission = AdmissionProfile::default();
        self.thermal_reserve = 0;
        self.body_heat_reserve = 0;
        self.damage_waiting = false;
        self.damage_tick = 0;
        self.pulverized_visual.clear();
        self.fragment_box = s.u8();
        if !(1..=4).contains(&self.fragment_box) {
            return None;
        }
        self.remaining_mj = s.u64();
        self.supplied_mj = s.u64();
        self.spent_mj = s.u64();
        self.section_cursor = s.usize();
        if self.section_cursor >= units.len().max(1) {
            return None;
        }
        if self.spent_mj > self.supplied_mj || self.remaining_mj > self.supplied_mj - self.spent_mj
        {
            return None;
        }
        let n = s.u32() as usize;
        // A kilometre-scale battle can have over 65k crown cells awaiting
        // support updates. Bound an untrusted count by the encoded bytes as
        // well as an absolute ceiling instead of rejecting valid snapshots.
        if n > 1 << 24 || n > s.left() / 24 {
            return None;
        }
        self.felling.clear();
        self.felling_cursor = None;
        for _ in 0..n {
            let p: [i32; 3] = std::array::from_fn(|_| s.i32());
            let seed: [i32; 3] = std::array::from_fn(|_| s.i32());
            let dims = [w.nx, w.ny, w.nz];
            if (0..3).any(|a| {
                p[a] < -1
                    || p[a] > dims[a] as i32
                    || seed[a] < 0
                    || seed[a] >= dims[a] as i32
                    || [p[a], seed[a]].into_iter().any(|v| {
                        let shifted = i64::from(v) + FELL_BIAS;
                        shifted < 0 || shifted > FELL_MASK as i64
                    })
            }) || !self.felling.insert((fell_key(p), fell_key(seed)))
            {
                return None;
            }
        }
        let templates = crate::damage::Bodies::new(
            units
                .iter()
                .map(|u| match u.kind {
                    _ if u.authored_template().is_some() => (**u.authored_template().unwrap()).clone(),
                    modding::range::RangeUnitKind::Meridian
                    | modding::range::RangeUnitKind::Iris
                    | modding::range::RangeUnitKind::Fumarole
                    | modding::range::RangeUnitKind::EclipseT1
                    | modding::range::RangeUnitKind::AegisVortexT1
                    | modding::range::RangeUnitKind::BehemothT3
                    | modding::range::RangeUnitKind::NimbusT4 => RangeUnit::of_kind(u.kind, u.at).body,
                    modding::range::RangeUnitKind::Tank => voxel::unit::tank(),
                    modding::range::RangeUnitKind::Crawler => voxel::unit::crawler(),
                    modding::range::RangeUnitKind::Artillery => voxel::unit::artillery(),
                    modding::range::RangeUnitKind::ArtilleryT2 => voxel::unit::artillery_t2(),
                    modding::range::RangeUnitKind::ArtilleryTurretT2 => {
                        voxel::unit::artillery_turret_t2()
                    }
                    modding::range::RangeUnitKind::ArtilleryTurretT3 => {
                        if u.articulated_siege() { voxel::unit::artillery_turret_t3() }
                        else { voxel::unit::artillery_turret_t3_legacy() }
                    }
                    modding::range::RangeUnitKind::NuclearSilo => voxel::unit::nuclear_silo(),
                    modding::range::RangeUnitKind::Walker04 => voxel::unit::walker04(),
                    modding::range::RangeUnitKind::Commander if u.legacy_commander => voxel::unit::commander_legacy(),
                    modding::range::RangeUnitKind::Commander => voxel::unit::commander(),
                    modding::range::RangeUnitKind::PowerPlantT1 => voxel::unit::power_plant_t1(),
                    modding::range::RangeUnitKind::PowerPlantT2 => voxel::unit::power_plant_t2(),
                    modding::range::RangeUnitKind::PowerPlantT3 => voxel::unit::power_plant_t3(),
                    modding::range::RangeUnitKind::PryahaT4 => voxel::unit::pryaha(),
                    modding::range::RangeUnitKind::KupelT4 => voxel::unit::kupel(),
                    modding::range::RangeUnitKind::RazlomT3 => voxel::unit::razlom_t3(),
                    modding::range::RangeUnitKind::GrebenStorage => {
                        if u.full_greben() { voxel::unit::greben_storage() }
                        else { voxel::unit::greben_storage_legacy() }
                    }
                    modding::range::RangeUnitKind::KilFactoryT1 => voxel::unit::kil_factory(1),
                    modding::range::RangeUnitKind::KilFactoryT2 => voxel::unit::kil_factory(2),
                    modding::range::RangeUnitKind::KilFactoryT3 => voxel::unit::kil_factory(3),
                    modding::range::RangeUnitKind::KilFactoryT4 => voxel::unit::kil_factory(4),
                    modding::range::RangeUnitKind::SkobaDrone => match u.skoba_form {
                        1 => voxel::unit::skoba_drone(true),
                        2 => voxel::unit::skoba_with_cargo(),
                        _ => voxel::unit::skoba(),
                    },
                    modding::range::RangeUnitKind::Strider => voxel::unit::strider(),
                    modding::range::RangeUnitKind::Spider => voxel::unit::spider(),
                    modding::range::RangeUnitKind::LightningTank => voxel::unit::lightning_tank(),
                    modding::range::RangeUnitKind::EidolonTank => voxel::unit::eidolon_tank(),
                    modding::range::RangeUnitKind::TurretT1 => voxel::unit::turret_t1(),
                    modding::range::RangeUnitKind::TurretT2 => voxel::unit::turret_t2(),
                    modding::range::RangeUnitKind::Base => voxel::unit::command_base(),
                    modding::range::RangeUnitKind::RailLoco => {
                        let width = usize::from(u.body.vol.nz) * usize::from(u.body.mm) / 100;
                        voxel::unit::rail_loco_bank(((width + 4) / 40).clamp(1, 8) as u8)
                    }
                    modding::range::RangeUnitKind::RailWagon => voxel::unit::rail_wagon(),
                    modding::range::RangeUnitKind::RailDeck => {
                        let world_wid = usize::from(u.body.vol.nz) * usize::from(u.body.mm) / 100;
                        let world_len = usize::from(u.body.vol.nx) * usize::from(u.body.mm) / 100;
                        let lanes_w = ((world_wid + 4) / 40).clamp(1, 8) as u8;
                        let len_slots = (world_len / 60).clamp(1, 4) as u8;
                        if lanes_w == 1 && len_slots == 2 {
                            voxel::unit::rail_deck_default()
                        } else {
                            voxel::unit::rail_deck(lanes_w, len_slots)
                        }
                    }
                    modding::range::RangeUnitKind::RailBorer => voxel::unit::rail_borer(),
                    modding::range::RangeUnitKind::RailLoader => voxel::unit::rail_loader(),
                    modding::range::RangeUnitKind::RailDepot => {
                        let world_wid = usize::from(u.body.vol.nz) * usize::from(u.body.mm) / 100;
                        let lanes = (world_wid.saturating_sub(16) / 40).clamp(1, 8) as u8;
                        if lanes == 2 {
                            voxel::unit::rail_depot_default()
                        } else {
                            voxel::unit::rail_depot(lanes)
                        }
                    }
                    modding::range::RangeUnitKind::RailFieldFactory => {
                        voxel::unit::rail_field_factory()
                    }
                })
                .collect(),
        );
        let next_render_seq = self.debris.render_seq().wrapping_add(1);
        // Old panels keep their original tier even when the owner upgrades
        // repeatedly. Build at most one template per tier across all pieces.
        let mut history: [Option<std::sync::Arc<voxel::UnitBody>>; 3] = Default::default();
        self.debris = Bursts::load_material_with_history(
            s,
            Some(w),
            &self.tuning,
            Some(&templates),
            0,
            false,
            claim_materials,
            &mut |id, tier| {
                let owner = units.get(id)?;
                let current = super::economy::produce::kil_tier(owner.kind)?;
                if tier == 0 || tier >= current {
                    return None;
                }
                if let Some(authored) = owner.authored_template() {
                    #[cfg(feature = "foundry")]
                    if super::foundry::kind_of(authored) == Some(owner.kind) {
                        let prior_kind = match tier {
                            1 => modding::range::RangeUnitKind::KilFactoryT1,
                            2 => modding::range::RangeUnitKind::KilFactoryT2,
                            3 => modding::range::RangeUnitKind::KilFactoryT3,
                            _ => return None,
                        };
                        if let Some(prior) = super::foundry::template(prior_kind) {
                            return Some(std::sync::Arc::clone(prior));
                        }
                        let slot = &mut history[usize::from(tier - 1)];
                        return Some(
                            slot.get_or_insert_with(|| {
                                std::sync::Arc::new(voxel::unit::kil_factory(tier))
                            })
                            .clone(),
                        );
                    }
                    #[cfg(not(feature = "foundry"))]
                    let _ = authored;
                    return None;
                }
                let slot = &mut history[usize::from(tier - 1)];
                Some(slot.get_or_insert_with(|| std::sync::Arc::new(voxel::unit::kil_factory(tier))).clone())
            },
        )?;
        // Recreate the same derived contact tree before building the settled index.
        for f in &mut self.debris.fragments {
            if let Some(chunk) = &mut f.chunk {
                let owner = units.get(usize::from(chunk.template))?;
                chunk.enable_cell_contacts(owner.authored_template().is_some() || owner.body.joints.is_some());
            }
        }
        self.debris.set_render_seq(next_render_seq);
        let n = s.usize();
        // An atomic body batch can use up to 64 temporary cell containers for
        // each reserved legacy component, before panels join them further.
        // Retired donor slots remain on the Ledger free list;
        // they are not live fragments, but must round-trip with the snapshot.
        // Also bound by encoded bytes before allocating an untrusted count.
        let ledger_limit = (self.tuning.max_fragments as usize)
            .saturating_mul(4usize.pow(3))
            .saturating_add(self.tuning.max_resting_fragments as usize)
            // Body, fuel and tank per unit, a blank per producer and one
            // per dead producer (ADR-675), the ground and two stores.
            .saturating_add(units.len().saturating_mul(5).saturating_add(3));
        if n > ledger_limit || n > s.left() / 18 {
            return None;
        }
        let mut containers = Vec::with_capacity(n);
        for _ in 0..n {
            let c = Container {
                kind: Kind::from_code(s.u8())?,
                held: s.u64(),
                cap: s.u64(),
                alive: s.bool(),
            };
            if c.held > c.cap {
                return None;
            }
            containers.push(c);
        }
        let sunk = (0..crate::matter::SINKS.len()).map(|_| s.u64()).collect();
        let initial = s.u64();
        let head = s.u32();
        let free = s.u32s();
        if free.len() != n
            || (head != u32::MAX && head as usize >= n)
            || free.iter().any(|&v| v != u32::MAX && v as usize >= n)
        {
            return None;
        }
        self.economy.ledger = Ledger::from_snapshot(containers, sunk, initial, head, free)?;
        let l = &self.economy.ledger;
        for (slot, (u, id)) in units.iter().zip(&self.bodies).enumerate() {
            let c = l.try_get(*id)?;
            // The delivered material has its own container. Changing Skoba's
            // depiction must not create or revalue intrinsic hull stock.
            let expected = self.checked_remaining_body_matter(slot, u)?;
            if !c.alive || c.kind != Kind::Body || c.held != expected {
                return None;
            }
        }
        let body_stock = (self.density_history && self.body_densities.iter().any(|&d| d > 0))
            .then(|| fragment_stock::Stock::for_roster(self, units));
        let mut ids = std::collections::BTreeSet::new();
        for f in &self.debris.fragments {
            let c = l.try_get(f.held)?;
            // A resting pile may combine material revealed at different densities.
            // Its ledger quantity and mass are conserved state, not a valuation
            // at today's registry setting. Old formats retain exact validation.
            let valid_quantity = if self.density_history {
                self.economy
                    .mats
                    .get(f.material)
                    .is_some_and(|d| d.density != 0)
                    && if let Some(stock) = body_stock.as_ref().filter(|_| f.paint.is_some()) {
                        stock.accepts(self, f, c.held)
                    } else if f.paint.is_some() {
                        c.held == u64::from(f.count) * u64::from(self.source_density(f.material))
                    } else {
                        c.held >= u64::from(f.count)
                            && c.held <= u64::from(f.count) * u64::from(modding::MAX_DENSITY)
                    }
            } else {
                c.held == u64::from(f.count) * self.economy.per_voxel(f.material)
            };
            if !c.alive || c.kind != Kind::Debris || !ids.insert(f.held) || !valid_quantity {
                return None;
            }
            if f.resting {
                self.economy.wrecks.push(Wreck {
                    held: f.held,
                    x: f.position.x.to_int_trunc(),
                    y: f.position.y.to_int_trunc(),
                    z: f.position.z.to_int_trunc(),
                });
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod felling_key_tests {
    use super::{fell_cell, fell_key, Matter};
    use fx::blob::{Blob, Scan};
    use std::collections::BTreeSet;

    #[test]
    fn blocked_felling_head_keeps_its_cell_but_does_not_lock_stale_cleanup() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 {
                    1
                } else if [x, y, z] == [4, 4, 4] {
                    5
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
        let mut matter = Matter::new(&[]);
        matter.tuning.max_flying = 0;
        let mut f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        f.cells_per_tick = 4;
        for x in 4..=8 {
            let p = fell_key([x, 4, 4]);
            matter.felling.insert((p, p));
        }
        matter.step_felling(&mut world, &f);
        assert_eq!(
            matter.admission.felling[1], 4,
            "the configured work budget must advance past the refused head"
        );
        assert_eq!(
            matter.admission.felling[2], 3,
            "stale cells behind the head must retire"
        );
        assert_eq!(matter.felling.len(), 2);
        let head = fell_key([4, 4, 4]);
        assert!(
            matter.felling.contains(&(head, head)),
            "refused work was lost"
        );
        assert_eq!(world.material(4, 4, 4), 5);
        assert_eq!(matter.spent_mj, 0);
        matter.tuning.max_flying = 128;
        matter.step_felling(&mut world, &f);
        assert!(
            matter.debris.claimed([4, 4, 4]),
            "the retained head never resumed"
        );
        assert!(matter.spent_mj > 0);
    }

    #[test]
    fn configured_foliage_dust_preserves_trunk_and_ledger() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 {
                    1
                } else if [x, y, z] == [4, 4, 4] {
                    4
                } else if [x, y, z] == [5, 4, 4] {
                    5
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
        let mut matter = Matter::new(&[]);
        let mut f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        f.dust_materials = [4]; // Explicit legacy-mode fixture; stock foliage stays physical.
        let cuts = [[4, 4, 4], [5, 4, 4]];
        matter.felling_phase(&mut world, [(&cuts[..], [4, 4, 4])], &f);
        let paid = matter.spent_mj;
        let queued = world.queued();
        matter.felling_phase(&mut world, [(&cuts[..], [4, 4, 4])], &f);
        assert_eq!(matter.spent_mj, paid);
        assert_eq!(world.queued(), queued);
        let mut pending_world = Blob::new();
        world.save(&mut pending_world);
        let mut pending_matter = Blob::new();
        matter.save(&mut pending_matter);
        let mut restored_world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
        assert!(restored_world.load(&mut Scan::new(&pending_world.v)));
        let mut restored_matter = Matter::new(&[]);
        restored_matter
            .load(&mut Scan::new(&pending_matter.v), &restored_world, &[])
            .unwrap();
        world.flush();
        matter.flush(&world, true, 98, 1, &[], &f.materials);
        restored_world.flush();
        restored_matter.flush(&restored_world, true, 98, 1, &[], &f.materials);
        let mut expected = Blob::new();
        world.save(&mut expected);
        matter.save(&mut expected);
        let mut actual = Blob::new();
        restored_world.save(&mut actual);
        restored_matter.save(&mut actual);
        assert_eq!(expected.v, actual.v);
        assert_eq!(world.material(4, 4, 4), 0);
        assert_eq!(world.material(5, 4, 4), 0);
        assert_eq!(matter.economy.sunk(crate::matter::Sink::Annihilation), 0);
        assert_eq!(
            matter.economy.sunk(crate::matter::Sink::Pulverised),
            matter.economy.per_voxel(4)
        );
        assert!(!matter.debris.fragments.is_empty());
        assert!(
            matter
                .debris
                .fragments
                .iter()
                .all(|piece| piece.material == 5)
        );
        assert!(matter.economy.ledger.balanced());
    }

    #[test]
    fn deferred_foliage_dust_survives_restore_and_pays_its_late_cut() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 {
                    1
                } else if [x, y, z] == [4, 4, 4] {
                    5
                } else if [x, y, z] == [20, 4, 4] {
                    4
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
        let mut matter = Matter::new(&[]);
        matter.tuning.max_flying = 0;
        let mut f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        f.dust_materials = [4]; // Explicit legacy-mode fixture; stock foliage stays physical.
        f.cells_per_tick = 1;
        let key = fell_key([20, 4, 4]);
        matter.felling.insert((key, key));
        assert_eq!(world.material(20, 4, 4), 4);
        assert_eq!(matter.spent_mj, 0);
        assert!(matter.felling.contains(&(key,key)));
        let mut world_bytes = Blob::new();
        world.save(&mut world_bytes);
        let mut matter_bytes = Blob::new();
        matter.save(&mut matter_bytes);
        let mut restored_world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
        assert!(restored_world.load(&mut Scan::new(&world_bytes.v)));
        let mut restored = Matter::new(&[]);
        restored
            .load(&mut Scan::new(&matter_bytes.v), &restored_world, &[])
            .unwrap();
        assert!(restored.felling.contains(&(key,key)));
        restored.tuning.max_flying = 0;
        matter.step_felling(&mut world, &f);
        restored.step_felling(&mut restored_world, &f);
        assert!(matter.spent_mj > 0 && matter.spent_mj <= matter.supplied_mj);
        assert_eq!(restored.spent_mj, matter.spent_mj);
        world.flush();
        matter.flush(&world, true, 98, 1, &[], &f.materials);
        restored_world.flush();
        restored.flush(&restored_world, true, 98, 1, &[], &f.materials);
        assert_eq!(restored_world.material(20, 4, 4), 0);
        assert_eq!(restored_world.material(4, 4, 4), 5);
        assert_eq!(restored.economy.sunk(crate::matter::Sink::Annihilation), 0);
        assert_eq!(
            restored.economy.sunk(crate::matter::Sink::Pulverised),
            restored.economy.per_voxel(4)
        );
        let mut expected = Blob::new();
        world.save(&mut expected);
        matter.save(&mut expected);
        let mut actual = Blob::new();
        restored_world.save(&mut actual);
        restored.save(&mut actual);
        assert_eq!(expected.v, actual.v);
        assert!(restored.economy.ledger.balanced());
    }

    #[test]
    fn foliage_dust_waits_in_fifo_and_restores_without_repeat_payment() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self,x:u32,y:u32,z:u32)->u16 {
                if y<4 {1} else if y==4 && z==4 && (4..=6).contains(&x) {4} else {0}
            }
        }
        let mut world=voxel::World::new(32,16,32,1,Box::new(Grove));
        let mut matter=Matter::new(&[]);matter.tuning.max_flying=0;
        let mut f=modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron")).unwrap().fell;
        f.dust_materials=[4]; // Explicit legacy-mode fixture, not production policy.
        let cells=[[6,4,4],[4,4,4],[5,4,4]];
        assert_eq!(matter.fell(&mut world,&cells,[4,4,4],&f),3);
        let paid=matter.spent_mj;assert!(paid>0);assert_eq!(world.queued(),3);
        assert_eq!(matter.fell(&mut world,&cells,[4,4,4],&f),0);
        assert_eq!(world.queued(),3);assert_eq!(matter.spent_mj,paid);
        let mut wb=Blob::new();world.save(&mut wb);let mut mb=Blob::new();matter.save(&mut mb);
        let mut copy_world=voxel::World::new(32,16,32,1,Box::new(Grove));
        assert!(copy_world.load(&mut Scan::new(&wb.v)));
        let mut copy=Matter::new(&[]);copy.load(&mut Scan::new(&mb.v),&copy_world,&[]).unwrap();
        for (tick,expected) in cells.into_iter().enumerate() {
            world.flush();copy_world.flush();
            assert_eq!(world.completed().len(),1,"world edit quota was bypassed");
            let edit=world.completed()[0].0;assert_eq!([edit.x,edit.y,edit.z],expected);
            matter.flush(&world,true,98,tick as u64,&[],&f.materials);
            copy.flush(&copy_world,true,98,tick as u64,&[],&f.materials);
            assert_eq!(matter.fell(&mut world,&cells,[4,4,4],&f),0);
            assert_eq!(copy.fell(&mut copy_world,&cells,[4,4,4],&f),0);
            assert_eq!(matter.spent_mj,paid);assert_eq!(copy.spent_mj,paid);
            let mut a=Blob::new();world.save(&mut a);matter.save(&mut a);
            let mut b=Blob::new();copy_world.save(&mut b);copy.save(&mut b);assert_eq!(a.v,b.v);
            assert!(matter.debris.fragments.is_empty());assert!(matter.economy.ledger.balanced());
        }
        assert_eq!(world.queued(),0);
        assert_eq!(matter.economy.sunk(crate::matter::Sink::Pulverised),3*matter.economy.per_voxel(4));
    }

    #[test]
    fn shared_felling_phase_matches_separate_claim_batches_at_pool_boundaries() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                if y < 4 {
                    1
                } else if y < 12 {
                    4
                } else {
                    0
                }
            }
        }
        let snapshot = |m: &Matter, w: &voxel::World| {
            let mut b = Blob::new();
            m.save(&mut b);
            w.save(&mut b);
            b.v
        };
        let cuts = [
            (vec![[4, 4, 4], [5, 4, 4], [4, 4, 4]], [4, 4, 4]),
            (vec![[5, 4, 4], [6, 4, 4], [7, 4, 4]], [6, 4, 4]),
            (vec![[12, 4, 4], [0, 4, 4], [13, 4, 4]], [12, 4, 4]),
        ];
        for cap in [0, 1, 3, 64] {
            for reserve in [0, 1, 4] {
                let mut actual = Matter::new(&[]);
                let mut reference = Matter::new(&[]);
                reference.felling = super::felling_front::Front::reference([]);
                let mut world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
                let mut old_world = voxel::World::new(32, 16, 32, 4096, Box::new(Grove));
                let mut f = modding::navigation::Navigation::from_ron(include_str!(
                    "../../../data/range-navigation.ron"
                ))
                .unwrap()
                .fell;
                f.cells_per_tick = 31;
                f.dust_materials = [0]; // Preserve the physical-pool contract.
                for tick in 0..4 {
                    for m in [&mut actual, &mut reference] {
                        // Invalidate at phase boundaries: capacity and thermal
                        // reservations change after the initial exhausted pass.
                        m.tuning.max_flying = if tick < 2 { cap } else { 128 };
                        m.tuning.max_fragments = if tick < 2 { cap } else { 128 };
                        m.tuning.max_claims = if tick < 2 { cap } else { 128 };
                        m.reserve_heat(0, if tick < 2 { reserve } else { 0 });
                    }
                    let fast = actual.admission.ordinary_room_scans;
                    actual.felling_phase(
                        &mut world,
                        cuts.iter().map(|(cells, at)| (cells.as_slice(), *at)),
                        &f,
                    );
                    for (cells, at) in &cuts {
                        reference.fell(&mut old_world, cells, *at, &f);
                    }
                    reference.step_felling(&mut old_world, &f);
                    assert!(actual.admission.ordinary_room_scans - fast <= 1);
                    assert_eq!(
                        snapshot(&actual, &world),
                        snapshot(&reference, &old_world),
                        "cap={cap}, reserve={reserve}, tick={tick}"
                    );
                    assert_eq!(actual.admission.felling, reference.admission.felling);
                    world.flush();
                    old_world.flush();
                }
                assert!(
                    actual.admission.ordinary_room_scans < reference.admission.ordinary_room_scans
                );
            }
        }
    }

    #[test]
    fn batched_felling_claims_preserve_frontier_edits_and_pool_deferral() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 {
                    1
                } else {
                    [4, 5, 3, 0][((x + y + z) % 4) as usize]
                }
            }
        }
        let initial: BTreeSet<_> = (2..24)
            .flat_map(|x| {
                (4..12).flat_map(move |y| {
                    (2..24).flat_map(move |z| {
                        [[x, 2, z], [x, 3, z]].map(|seed| (fell_key([x, y, z]), fell_key(seed)))
                    })
                })
            })
            .chain(
                [
                    ([-1, 4, 2], [2, 2, 2]),
                    ([0, 4, 2], [2, 2, 2]),
                    ([64, 4, 2], [63, 2, 2]),
                ]
                .map(|(p, seed)| (fell_key(p), fell_key(seed))),
            )
            .collect();
        let snapshot = |m: &Matter, w: &voxel::World| {
            let mut b = Blob::new();
            m.save(&mut b);
            w.save(&mut b);
            b.v
        };
        for workers in [1, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            for budget in [1, 31, 1023, 4096] {
                for (capacity, flying, fragments) in [
                    (0, 4096, 32768),
                    (7, 4096, 32768),
                    (4096, 3, 32768),
                    (4096, 4096, 5),
                    (4096, 4096, 32768),
                ] {
                    let mut reference = Matter::new(&[]);
                    let mut actual = Matter::new(&[]);
                    reference.felling =
                        super::felling_front::Front::reference(initial.iter().copied());
                    actual.felling = initial.iter().copied().collect();
                    reference.tuning.max_claims = capacity;
                    actual.tuning.max_claims = capacity;
                    reference.tuning.max_flying = flying;
                    actual.tuning.max_flying = flying;
                    reference.tuning.max_fragments = fragments;
                    actual.tuning.max_fragments = fragments;
                    let mut old_world = voxel::World::new(64, 32, 64, 4096, Box::new(Grove));
                    let mut world = voxel::World::new(64, 32, 64, 4096, Box::new(Grove));
                    let mut f = modding::navigation::Navigation::from_ron(include_str!(
                        "../../../data/range-navigation.ron"
                    ))
                    .unwrap()
                    .fell;
                    f.cells_per_tick = budget;
                    let cuts: Vec<_> = (2..10)
                        .flat_map(|x| (4..8).flat_map(move |y| (2..10).map(move |z| [x, y, z])))
                        .chain([[0, 5, 1], [3, 4, 3], [3, 4, 3]])
                        .collect();
                    assert_eq!(
                        actual.fell_in(&mut world, &cuts, [3, 4, 3], &f, true),
                        reference.fell_in(&mut old_world, &cuts, [3, 4, 3], &f, false)
                    );
                    assert_eq!(snapshot(&actual, &world), snapshot(&reference, &old_world));
                    // Warm rejected self-seeds must skip only redundant reads,
                    // including duplicate contacts and all pool boundaries.
                    for _ in 0..3 {
                        assert_eq!(
                            actual.fell_in(&mut world, &cuts, [3, 4, 3], &f, true),
                            reference.fell_in(&mut old_world, &cuts, [3, 4, 3], &f, false)
                        );
                        assert_eq!(snapshot(&actual, &world), snapshot(&reference, &old_world));
                        assert_eq!(actual.admission.felling, reference.admission.felling);
                    }
                    for tick in 0..4 {
                        if tick == 2 {
                            reference.tuning.max_claims = 4096;
                            actual.tuning.max_claims = 4096;
                            reference.tuning.max_flying = 4096;
                            actual.tuning.max_flying = 4096;
                            reference.tuning.max_fragments = 32768;
                            actual.tuning.max_fragments = 32768;
                        }
                        reference.step_felling_in(&mut old_world, &f, false);
                        pool.install(|| actual.step_felling_in(&mut world, &f, true));
                        let [arrivals, visits, retired, released, deferrals] =
                            actual.admission.felling;
                        assert_eq!(visits, retired + deferrals);
                        assert!(released <= retired);
                        assert_eq!(
                            initial.len() as u64 + arrivals - retired,
                            actual.felling.len() as u64,
                            "diagnostics must account for deduplication and retries"
                        );
                        assert_eq!(
                            snapshot(&actual, &world),
                            snapshot(&reference, &old_world),
                            "workers={workers}, budget={budget}, capacity={capacity}, tick={tick}"
                        );
                        if tick == 0
                            && budget == 4096
                            && capacity == 4096
                            && flying == 4096
                            && fragments == 32768
                        {
                            assert!(world.queued() > 0);
                            assert!(actual.debris.claims() > 0);
                            assert!(
                                actual.felling.iter().any(|key| !initial.contains(&key)),
                                "new frontier must be admitted during this phase"
                            );
                        }
                        world.flush();
                        old_world.flush();
                        assert_eq!(snapshot(&actual, &world), snapshot(&reference, &old_world));
                    }
                }
            }
        }
    }

    #[test]
    fn packed_felling_queue_preserves_signed_position_and_seed_order() {
        let cells = [
            [-1, 0, 0],
            [0, -1, 0],
            [0, 0, -1],
            [0, 0, 0],
            [10000, 191, 10000],
            [10001, 192, 10001],
        ];
        for p in cells {
            assert_eq!(fell_cell(fell_key(p)), p);
        }
        let old: BTreeSet<_> = cells
            .into_iter()
            .flat_map(|p| cells.into_iter().map(move |seed| (p, seed)))
            .collect();
        let packed: BTreeSet<_> = old
            .iter()
            .map(|&(p, seed)| (fell_key(p), fell_key(seed)))
            .collect();
        assert_eq!(
            old.into_iter().collect::<Vec<_>>(),
            packed
                .into_iter()
                .map(|(p, seed)| (fell_cell(p), fell_cell(seed)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn stock_physical_foliage_defers_in_a_full_pool_and_restores_its_mass() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self,x:u32,y:u32,z:u32)->u16 {
                if y<4 {1} else if [x,y,z]==[4,4,4] {4} else if [x,y,z]==[5,4,4] {5} else {0}
            }
        }
        let mut w=voxel::World::new(32,16,32,4096,Box::new(Grove));let mut m=Matter::new(&[]);
        let f=modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron")).unwrap().fell;
        assert_eq!(f.dust_materials,[0]);m.tuning.max_flying=0;
        let cuts=[[4,4,4],[5,4,4]];
        assert_eq!(m.fell(&mut w,&cuts,[4,4,4],&f),0);
        assert_eq!(w.queued(),0);assert_eq!(m.spent_mj,0);assert_eq!(m.felling_pending(),2);
        let mut wb=Blob::new();w.save(&mut wb);let mut mb=Blob::new();m.save(&mut mb);
        let mut cw=voxel::World::new(32,16,32,4096,Box::new(Grove));assert!(cw.load(&mut Scan::new(&wb.v)));
        let mut cm=Matter::new(&[]);cm.load(&mut Scan::new(&mb.v),&cw,&[]).unwrap();
        for (matter,world) in [(&mut m,&mut w),(&mut cm,&mut cw)] {
            matter.tuning.max_flying=4096;matter.step_felling(world,&f);world.flush();
            matter.flush(world,true,98,1,&[],&f.materials);
            assert_eq!(world.material(4,4,4),0);assert_eq!(world.material(5,4,4),0);
            assert!(matter.spent_mj>0);assert_eq!(matter.felling_pending(),0);
            assert_eq!(matter.economy.sunk(crate::matter::Sink::Pulverised),0);
            for material in [4,5] {
                let pieces:Vec<_>=matter.debris.fragments.iter().filter(|p|p.material==material).collect();
                assert_eq!(pieces.iter().map(|p|p.count).sum::<u32>(),1);
                assert_eq!(pieces.iter().map(|p|matter.economy.ledger.held(p.held)).sum::<u64>(),matter.economy.per_voxel(material));
            }
            assert!(matter.economy.ledger.balanced());
        }
        let mut a=Blob::new();w.save(&mut a);m.save(&mut a);let mut b=Blob::new();cw.save(&mut b);cm.save(&mut b);assert_eq!(a.v,b.v);
    }

    #[test]
    fn physical_foliage_partial_fifo_confirms_without_dust_or_repeat_payment() {
        struct Grove;
        impl voxel::Generator for Grove { fn material(&self,x:u32,y:u32,z:u32)->u16 {
            if y<4 {1} else if y==4 && z==4 && (4..=6).contains(&x) {4} else {0}
        }}
        let mut w=voxel::World::new(32,16,32,1,Box::new(Grove));let mut m=Matter::new(&[]);
        let f=modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron")).unwrap().fell;
        assert_eq!(f.dust_materials,[0]);let cells=[[6,4,4],[4,4,4],[5,4,4]];
        assert_eq!(m.fell(&mut w,&cells,[4,4,4],&f),3);let paid=m.spent_mj;
        let mut wb=Blob::new();w.save(&mut wb);let mut mb=Blob::new();m.save(&mut mb);
        let mut cw=voxel::World::new(32,16,32,1,Box::new(Grove));assert!(cw.load(&mut Scan::new(&wb.v)));
        let mut cm=Matter::new(&[]);cm.load(&mut Scan::new(&mb.v),&cw,&[]).unwrap();
        for (tick,expected) in cells.into_iter().enumerate() {
            w.flush();cw.flush();assert_eq!(w.completed().len(),1);
            let edit=w.completed()[0].0;assert_eq!([edit.x,edit.y,edit.z],expected,"edit FIFO changed");
            m.flush(&w,true,98,tick as u64,&[],&f.materials);cm.flush(&cw,true,98,tick as u64,&[],&f.materials);
            assert_eq!(m.fell(&mut w,&cells,[4,4,4],&f),0);assert_eq!(cm.fell(&mut cw,&cells,[4,4,4],&f),0);
            assert_eq!(m.spent_mj,paid);assert_eq!(cm.spent_mj,paid);
            let mut a=Blob::new();w.save(&mut a);m.save(&mut a);let mut b=Blob::new();cw.save(&mut b);cm.save(&mut b);assert_eq!(a.v,b.v);
            assert_eq!(m.economy.sunk(crate::matter::Sink::Pulverised),0);assert!(m.economy.ledger.balanced());
        }
        assert_eq!(w.queued(),0);assert_eq!(m.debris.fragments.iter().map(|p|p.count).sum::<u32>(),3);
        assert_eq!(m.debris.fragments.iter().map(|p|m.economy.ledger.held(p.held)).sum::<u64>(),3*m.economy.per_voxel(4));
    }


    #[test]
    fn stock_physical_foliage_uses_configured_four_cell_groups() {
        struct Crown;
        impl voxel::Generator for Crown {fn material(&self,x:u32,y:u32,z:u32)->u16 {
            if y<4 {1} else if (4..8).contains(&x) && (4..8).contains(&y) && (4..8).contains(&z) {4} else {0}
        }}
        let mut w=voxel::World::new(32,16,32,4096,Box::new(Crown));let mut m=Matter::new(&[]);
        let f=modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron")).unwrap().fell;
        assert_eq!(f.dust_materials,[0]);assert_eq!(m.fragment_box,4);
        let key=fell_key([4,4,4]);m.felling.insert((key,key));m.step_felling(&mut w,&f);w.flush();m.flush(&w,true,98,1,&[],&f.materials);
        assert_eq!(m.felling_pending(),0);assert_eq!(m.debris.fragments.len(),1,"a connected4cube mustnotbe eight2cubes or64points");
        let piece=&m.debris.fragments[0];assert_eq!(piece.material,4);assert_eq!(piece.side,4);assert_eq!(piece.count,64);assert_eq!(piece.shape,u64::MAX);
        assert_eq!(m.economy.ledger.held(piece.held),64*m.economy.per_voxel(4));
        assert_eq!(m.economy.sunk(crate::matter::Sink::Pulverised),0);assert!(m.economy.ledger.balanced());
    }

    #[test]
    fn hull_cut_batch_preserves_legacy_neighbor_quota_without_shifting_seed_or_radius() {
        struct Tree;
        impl voxel::Generator for Tree {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 {
                    1
                } else if (10..13).contains(&x) && (10..13).contains(&z) && (4..10).contains(&y) {
                    5
                } else if (8..15).contains(&x) && (8..15).contains(&z) && (10..13).contains(&y) {
                    4
                } else if [x, y, z] == [28, 10, 28] {
                    4
                } else {
                    0
                }
            }
        }
        let mut w = voxel::World::new(32, 32, 32, 4096, Box::new(Tree));
        let mut m = Matter::new(&[]);
        let f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        let cuts: Vec<_> = (10..13)
            .flat_map(|x| (4..8).flat_map(move |y| (10..13).map(move |z| [x, y, z])))
            .collect();
        assert_eq!(m.fell(&mut w, &cuts, [11, 5, 11], &f), 36);
        // Keep the legacy quota and exact (position, seed) ordering, including
        // air/interior visits: removing them admitted physical work earlier.
        let mut expected = BTreeSet::new();
        for cut in &cuts {
            let seed = cut.map(|v| v as i32);
            for axis in 0..3 {
                for direction in [-1, 1] {
                    let mut p = seed;
                    p[axis] += direction;
                    if p[1] >= seed[1]
                        && (0..3).map(|a| (p[a] - seed[a]).pow(2)).sum::<i32>() <= f.radius * f.radius
                    {
                        expected.insert((fell_key(p), fell_key(seed)));
                    }
                }
            }
        }
        assert_eq!(expected.len(), 180, "fixture must exercise stale quota visits");
        assert_eq!(m.felling.iter().collect::<BTreeSet<_>>(), expected);
        for _ in 0..8 {
            m.step_felling(&mut w, &f);
            w.flush();
            m.flush(&w, true, 98, 1, &[], &f.materials);
        }
        assert_eq!(m.felling_pending(), 0);
        assert_eq!(m.economy.sunk(crate::matter::Sink::Pulverised), 0);
        assert!(m.economy.ledger.balanced());
        for y in 8..13 {
            for z in 8..15 {
                for x in 8..15 {
                    assert_eq!(w.material(x, y, z), 0, "crown within radius stayed at {:?}", [x, y, z]);
                }
            }
        }
        assert_eq!(w.material(28, 10, 28), 4, "remote foliage outside radius was touched");
    }


    #[test]
    fn no_room_claim_filter_matches_exact_admission_for_join_bridge_and_caps() {
        struct Wood;
        impl voxel::Generator for Wood {fn material(&self,_:u32,_:u32,_:u32)->u16 {5}}
        let mut joins=0;let mut refusals=0;let mut bridges=0;
        for small_piece_pct in [0,100] {for side in [1u8,2,3,4] {
            let mut w=voxel::World::new(32,32,32,4096,Box::new(Wood));let mut m=Matter::new(&[]);m.tuning.max_claims=128;m.tuning.small_piece_pct=small_piece_pct;
            let base=[12,12,12];let mut room=8;
            for offset in [[0,0,0],[u32::from(side)-1,0,0]] {
                let p=std::array::from_fn(|a|base[a]+offset[a]);
                if !m.debris.claimed(p) {assert!(m.debris.claim_voxel_with_room(&mut w,p,5,[21,23,25],0,side,&m.tuning,&mut room));}
            }
            let mut cells:Vec<_>=(0..u32::from(side)).flat_map(|z|(0..u32::from(side)).flat_map(move|y|(0..u32::from(side)).map(move|x|[base[0]+x,base[1]+y,base[2]+z]))).collect();
            cells.extend([[20,20,20],[21,20,20]]);
            for p in cells {
                if m.debris.claimed(p) {continue;}
                let filter=m.debris.can_claim_without_room(p,5,side,&m.tuning);let mut zero=0;
                let actual=m.debris.claim_voxel_with_room(&mut w,p,5,[31,17,29],0,side,&m.tuning,&mut zero);
                assert_eq!(filter,actual,"side={side} p={p:?}");
                if actual {joins+=1;if zero>0 {bridges+=1;}}else{refusals+=1;}
            }
            m.tuning.max_claims=0;let p=[13,13,13];let mut zero=0;
            assert!(!m.debris.can_claim_without_room(p,5,side,&m.tuning));
            assert!(!m.debris.claim_voxel_with_room(&mut w,p,5,[0;3],0,side,&m.tuning,&mut zero));
        }
        }
        assert!(joins>0 && refusals>0 && bridges>0,"must cover full-pool joining, refusal and capacity-releasing bridges: joins={joins} refusals={refusals} bridges={bridges}");
    }

    #[test]
    fn verified_pristine_word_runs_and_seen_deferred_match_scalar_oracle_with_zero_repeat_reads() {
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        struct CountedForest {
            armed: Arc<AtomicBool>,
            reads: Arc<AtomicUsize>,
        }
        impl voxel::Generator for CountedForest {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if self.armed.load(Ordering::Relaxed) {
                    self.reads.fetch_add(1, Ordering::Relaxed);
                }
                if y < 8 {
                    1
                } else if y < 20 && (x + y + z) % 7 != 0 {
                    4 + ((x + z) % 2) as u16
                } else {
                    0
                }
            }
        }
        let armed = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut w_opt = voxel::World::new(
            96,
            32,
            128,
            4096,
            Box::new(CountedForest {
                armed: armed.clone(),
                reads: reads.clone(),
            }),
        );
        let mut w_ref = voxel::World::new(
            96,
            32,
            128,
            4096,
            Box::new(CountedForest {
                armed: Arc::new(AtomicBool::new(false)),
                reads: Arc::new(AtomicUsize::new(0)),
            }),
        );
        let mut f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        f.radius = 10;
        f.cells_per_tick = 256;
        let mut opt = Matter::new(&[]);
        let mut reference = Matter::new(&[]);
        opt.tuning.max_flying = 2;
        reference.tuning.max_flying = 2;

        let cuts: Vec<[u32; 3]> = (16..92)
            .flat_map(|z| (16..32).flat_map(move |x| (8..14).map(move |y| [x, y, z])))
            .collect();

        // Tick 1: saturate pool and populate verified contacts + spread neighbors.
        opt.felling_phase(&mut w_opt, [(&cuts[..], [24, 8, 48])], &f);
        reference.fell_in(&mut w_ref, &cuts, [24, 8, 48], &f, false);
        reference.step_felling_in(&mut w_ref, &f, false);
        w_opt.flush();
        w_ref.flush();
        opt.flush(&w_opt, true, 98, 1, &[], &f.materials);
        reference.flush(&w_ref, true, 98, 1, &[], &f.materials);
        assert_eq!(opt.felling.iter().collect::<Vec<_>>(), reference.felling.iter().collect::<Vec<_>>());
        assert_eq!(opt.admission.felling, reference.admission.felling);

        // Lock max_flying=0 and complete one full round-robin lap so every contact
        // and spread neighbor in `felling` has been verified once.
        opt.tuning.max_flying = 0;
        reference.tuning.max_flying = 0;
        let lap = opt.felling.len().div_ceil(f.cells_per_tick as usize) + 1;
        for _ in 0..lap {
            opt.felling_phase(&mut w_opt, [(&cuts[..], [24, 8, 48])], &f);
            reference.fell_in(&mut w_ref, &cuts, [24, 8, 48], &f, false);
            reference.step_felling_in(&mut w_ref, &f, false);
            assert_eq!(opt.admission.felling, reference.admission.felling);
        }

        // Now arm the procedural read counter: a full repeated round-robin lap over
        // all hull cuts, verified contact words, and verified nearby spread pairs
        // must perform ZERO procedural generator material reads!
        reads.store(0, Ordering::Relaxed);
        armed.store(true, Ordering::Relaxed);
        for _ in 0..lap {
            opt.felling_phase(&mut w_opt, [(&cuts[..], [24, 8, 48])], &f);
            reference.fell_in(&mut w_ref, &cuts, [24, 8, 48], &f, false);
            reference.step_felling_in(&mut w_ref, &f, false);
            assert_eq!(opt.admission.felling, reference.admission.felling);
        }
        armed.store(false, Ordering::Relaxed);
        assert_eq!(
            reads.load(Ordering::Relaxed),
            0,
            "repeated saturated felling lap over verified pristine contacts and nearby runs must do 0 procedural reads"
        );

        // Mutate previously pristine chunks via dig + non-yielding put, then drain everything to completion.
        for p in [[17, 9, 20], [18, 10, 40]] {
            w_opt.queue_dig(p[0], p[1], p[2]);
            w_ref.queue_dig(p[0], p[1], p[2]);
        }
        for p in [[19, 11, 22], [20, 10, 70]] {
            w_opt.queue_edit(voxel::Edit::put(p[0], p[1], p[2], 2));
            w_ref.queue_edit(voxel::Edit::put(p[0], p[1], p[2], 2));
        }
        w_opt.flush();
        w_ref.flush();
        opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
        reference.step_felling_in(&mut w_ref, &f, false);
        assert_eq!(opt.admission.felling, reference.admission.felling);
        assert_eq!(opt.felling.iter().collect::<Vec<_>>(), reference.felling.iter().collect::<Vec<_>>());

        opt.tuning.max_flying = 4096;
        reference.tuning.max_flying = 4096;
        for step in 0..512 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            reference.step_felling_in(&mut w_ref, &f, false);
            w_opt.flush();
            w_ref.flush();
            opt.flush(&w_opt, true, 98, step + 2, &[], &f.materials);
            reference.flush(&w_ref, true, 98, step + 2, &[], &f.materials);
            assert_eq!(opt.admission.felling, reference.admission.felling, "drain step {step}");
            if opt.felling_pending() == 0 {
                break;
            }
        }
        assert_eq!(opt.felling_pending(), 0);
        assert_eq!(reference.felling_pending(), 0);
        assert_eq!(opt.supplied_mj, reference.supplied_mj);
        assert_eq!(opt.spent_mj, reference.spent_mj);
        assert_eq!(w_opt.bits(), w_ref.bits());
    }

    #[test]
    fn verified_pristine_dust_profile_change_preserves_scalar_quota() {
        struct Trees;
        impl voxel::Generator for Trees {
            fn material(&self,_:u32,y:u32,_:u32)->u16 {if y<8 {1}else if y<16 {4}else{0}}
        }
        let mut a=voxel::World::new(96,32,128,4096,Box::new(Trees));let mut z=voxel::World::new(96,32,128,4096,Box::new(Trees));
        let mut f=modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron")).unwrap().fell;f.cells_per_tick=7;
        let cuts:Vec<_>=(16..80).map(|p|[20,9,p]).collect();let mut opt=Matter::new(&[]);let mut scalar=Matter::new(&[]);
        opt.tuning.max_flying=0;scalar.tuning.max_flying=0;
        opt.felling_phase(&mut a,[(&cuts[..],[20,9,16])],&f);scalar.fell_in(&mut z,&cuts,[20,9,16],&f,false);scalar.step_felling_in(&mut z,&f,false);
        assert_eq!(opt.admission.felling,scalar.admission.felling);assert_eq!(opt.felling.iter().collect::<Vec<_>>(),scalar.felling.iter().collect::<Vec<_>>());
        let visits=opt.admission.felling[1];f.dust_materials=[4];
        opt.step_felling_in(&mut a,&f,true);scalar.step_felling_in(&mut z,&f,false);
        assert_eq!(opt.admission.felling,scalar.admission.felling);assert_eq!(opt.admission.felling[1],visits+7);assert!(opt.admission.felling[3]>0,"configured dust must actually be processed, not capacity-deferred from a stale hint");
        assert_eq!(opt.felling.iter().collect::<Vec<_>>(),scalar.felling.iter().collect::<Vec<_>>());assert_eq!(opt.supplied_mj,scalar.supplied_mj);assert_eq!(opt.spent_mj,scalar.spent_mj);
        a.flush();z.flush();assert_eq!(a.bits(),z.bits());
    }


    #[test]
    fn deferred_word_cache_retains_locality_for_zxy_hull_cut_order() {
        let mut slots=[u64::MAX;super::DEFERRED_WORDS];let mut unique=std::collections::BTreeSet::new();let mut misses=0;
        for z in 16..92 {for x in 16..32 {for y in 8..14 {
            let word=super::fell_key([x,y,z])>>6;unique.insert(word);let i=super::deferred_word_bucket(word);
            assert!(i<slots.len());if slots[i]!=word {misses+=1;slots[i]=word;}
        }}}
        assert_eq!(unique.len(),192,"actual bounded hull-cut fixture working set");
        assert!(misses<=unique.len()*2,"bounded repeated hull cuts thrash the word memo: {misses} loads for {} unique words",unique.len());
    }

    #[test]
    fn edited_chunk_epoch_claims_branches_and_load_reset_match_reference_oracle() {
        #[derive(Clone, Copy)]
        struct DenseGrove(u16);
        impl voxel::Generator for DenseGrove {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 6 {
                    1
                } else if y < 22 && (x + y * 3 + z * 5) % 11 != 0 {
                    if (x + z) % 2 == 0 { self.0 } else { 5 }
                } else {
                    0
                }
            }
        }
        let assert_parity = |opt: &Matter,
                             w_opt: &voxel::World,
                             ref_front: &Matter,
                             w_front: &voxel::World,
                             ref_scalar: &Matter,
                             w_scalar: &voxel::World,
                             label: &str| {
            for (tag, rm, rw, check_scans) in [
                ("front_ref", ref_front, w_front, true),
                ("scalar_unopt", ref_scalar, w_scalar, false),
            ] {
                assert_eq!(opt.admission.felling, rm.admission.felling, "{label} ({tag}): admission");
                if check_scans {
                    assert_eq!(
                        opt.admission.ordinary_room_scans,
                        rm.admission.ordinary_room_scans,
                        "{label} ({tag}): room scans"
                    );
                    assert_eq!(
                        opt.admission.ordinary_room_items,
                        rm.admission.ordinary_room_items,
                        "{label} ({tag}): room items"
                    );
                }
                assert_eq!(
                    opt.felling.iter().collect::<Vec<_>>(),
                    rm.felling.iter().collect::<Vec<_>>(),
                    "{label} ({tag}): frontier pairs"
                );
                assert_eq!(opt.supplied_mj, rm.supplied_mj, "{label} ({tag}): supplied_mj");
                assert_eq!(opt.spent_mj, rm.spent_mj, "{label} ({tag}): spent_mj");
                let mut ba = Blob::new();
                w_opt.save(&mut ba);
                opt.save(&mut ba);
                let mut bb = Blob::new();
                rw.save(&mut bb);
                rm.save(&mut bb);
                assert_eq!(ba.v, bb.v, "{label} ({tag}): saved snapshot");
            }
        };

        let mut w_opt = voxel::World::new(96, 32, 160, 8192, Box::new(DenseGrove(4)));
        let mut w_front = voxel::World::new(96, 32, 160, 8192, Box::new(DenseGrove(4)));
        let mut w_ref = voxel::World::new(96, 32, 160, 8192, Box::new(DenseGrove(4)));
        w_opt.max_materialize_per_tick = 1024;
        w_front.max_materialize_per_tick = 1024;
        w_ref.max_materialize_per_tick = 1024;

        // 1) Pre-damage every target chunk (`!w.chunk_fresh(ci)`) across 64-Z multi-chunk spans.
        for cz in 0..5u32 {
            for cx in 0..3u32 {
                let p = [(cx * 32 + 3).min(94), 6, (cz * 32 + 3).min(158)];
                w_opt.queue_dig(p[0], p[1], p[2]);
                w_front.queue_dig(p[0], p[1], p[2]);
                w_ref.queue_dig(p[0], p[1], p[2]);
            }
        }
        w_opt.flush();
        w_front.flush();
        w_ref.flush();
        for z in [8u32, 40, 72, 104, 136] {
            let ci = w_opt.chunk_of(20, 10, z).unwrap();
            assert!(!w_opt.chunk_fresh(ci), "fixture chunk {ci} must be battle-edited");
        }

        let mut f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;
        f.radius = 18; // >= 16 so spread exercises `Front::branches` alongside `nearby` and `words`!
        f.cells_per_tick = 180;

        let mut opt = Matter::new(&[]);
        let mut ref_front = Matter::new(&[]);
        ref_front.felling = super::felling_front::Front::reference([]);
        let mut ref_m = Matter::new(&[]);
        ref_m.felling = super::felling_front::Front::reference([]);
        opt.tuning.max_flying = 4;
        ref_front.tuning.max_flying = 4;
        ref_m.tuning.max_flying = 4;

        // Interleave multi-chunk 64-Z `words` contacts (`z = 12..140`), `nearby` seeds, and `branches` (`dz = -17`).
        let cuts: Vec<[u32; 3]> = (12..140)
            .flat_map(|z| (18..22).map(move |x| [x, 10, z]))
            .collect();
        opt.felling_phase(&mut w_opt, [(&cuts[..], [20, 10, 64])], &f);
        ref_front.felling_phase(&mut w_front, [(&cuts[..], [20, 10, 64])], &f);
        ref_m.fell_in(&mut w_ref, &cuts, [20, 10, 64], &f, false);
        ref_m.step_felling_in(&mut w_ref, &f, false);
        w_opt.flush();
        w_front.flush();
        w_ref.flush();
        opt.flush(&w_opt, true, 98, 1, &[], &f.materials);
        ref_front.flush(&w_front, true, 98, 1, &[], &f.materials);
        ref_m.flush(&w_ref, true, 98, 1, &[], &f.materials);
        assert_parity(&opt, &w_opt, &ref_front, &w_front, &ref_m, &w_ref, "tick1_seed");

        // Add explicit nearby + far branch records around the contact span so 3-way merge is heavily interleaved.
        for z in (16..132).step_by(3) {
            let p = fell_key([19, 12, z]);
            for s in [
                fell_key([19, 10, z - 1]),
                fell_key([19, 10, z + 2]),
                fell_key([19, 10, (z - 17).max(2)]),
            ] {
                if p != s {
                    opt.felling.insert((p, s));
                    ref_front.felling.insert((p, s));
                    ref_m.felling.insert((p, s));
                }
            }
        }

        // Lock room == 0 across several ticks so edited chunks mark verified and then fast-skip!
        opt.tuning.max_flying = 0;
        ref_front.tuning.max_flying = 0;
        ref_m.tuning.max_flying = 0;
        for step in 0..5 {
            opt.felling_phase(&mut w_opt, [(&cuts[..8], [20, 10, 64])], &f);
            ref_front.felling_phase(&mut w_front, [(&cuts[..8], [20, 10, 64])], &f);
            ref_m.fell_in(&mut w_ref, &cuts[..8], [20, 10, 64], &f, false);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("zero_room_step_{step}"),
            );
        }

        // 2) Active `debris.claims()`: non-overlapping wave claims (`motion_mj > 0`) AND overlapping
        //    wave claims + `motion_mj == 0` open merge boxes joining/bridging verified cells!
        let mut wave_room_a = 8;
        let mut wave_room_f = 8;
        let mut wave_room_b = 8;
        for &(p, mj) in &[
            // Non-overlapping distant blast claim (`motion_mj > 0`).
            ([80u32, 10, 140], 500u64),
            // Overlapping blast claim directly on a verified cell (`claimed(q) == true` -> must prune!).
            ([19, 12, 22], 750),
            // Open `motion_mj == 0` merge box (`side = 4`) adjacent to verified contact/nearby cells!
            ([18, 10, 28], 0),
            ([21, 10, 28], 0),
        ] {
            let m_a = w_opt.material(p[0], p[1], p[2]);
            let m_f = w_front.material(p[0], p[1], p[2]);
            let m_b = w_ref.material(p[0], p[1], p[2]);
            assert_eq!(m_a, m_f);
            assert_eq!(m_a, m_b);
            if m_a != 0 {
                let side = opt.fragment_box;
                let ca = opt.debris.claim_voxel_with_room(
                    &mut w_opt,
                    p,
                    m_a,
                    [20, 10, 28],
                    mj,
                    side,
                    &opt.tuning,
                    &mut wave_room_a,
                );
                let cf = ref_front.debris.claim_voxel_with_room(
                    &mut w_front,
                    p,
                    m_f,
                    [20, 10, 28],
                    mj,
                    side,
                    &ref_front.tuning,
                    &mut wave_room_f,
                );
                let cb = ref_m.debris.claim_voxel_with_room(
                    &mut w_ref,
                    p,
                    m_b,
                    [20, 10, 28],
                    mj,
                    side,
                    &ref_m.tuning,
                    &mut wave_room_b,
                );
                assert_eq!(ca, cf);
                assert_eq!(ca, cb);
            }
        }
        assert!(opt.debris.claims() >= 3);
        for step in 0..4 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            ref_front.felling_phase(&mut w_front, [(&[][..], [0; 3])], &f);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("active_claims_step_{step}"),
            );
        }
        w_opt.flush();
        w_front.flush();
        w_ref.flush();
        opt.flush(&w_opt, true, 98, 10, &[], &f.materials);
        ref_front.flush(&w_front, true, 98, 10, &[], &f.materials);
        ref_m.flush(&w_ref, true, 98, 10, &[], &f.materials);
        assert_parity(&opt, &w_opt, &ref_front, &w_front, &ref_m, &w_ref, "after_claims_flush");

        // 3) Mutate verified cells to `AIR` and stone (`mat = 2`) in edited chunks -> must un-verify and prune!
        for z in [16u32, 25, 48, 70, 99] {
            w_opt.queue_dig(19, 12, z);
            w_front.queue_dig(19, 12, z);
            w_ref.queue_dig(19, 12, z);
            w_opt.queue_edit(voxel::Edit::put(18, 10, z, 2));
            w_front.queue_edit(voxel::Edit::put(18, 10, z, 2));
            w_ref.queue_edit(voxel::Edit::put(18, 10, z, 2));
        }
        w_opt.flush();
        w_front.flush();
        w_ref.flush();
        for step in 0..4 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            ref_front.felling_phase(&mut w_front, [(&[][..], [0; 3])], &f);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("post_air_edit_{step}"),
            );
        }

        // 4) `World::load` into an existing world with retained `Front` epochs + `restore_pristine` / `reset_generator_regions`:
        //    First dig more voxels in a separate world, save its blob, and `load` it directly onto `w_opt`/`w_front`/`w_ref`!
        let mut saved_world = voxel::World::new(96, 32, 160, 8192, Box::new(DenseGrove(4)));
        saved_world.max_materialize_per_tick = 1024;
        for z in 14..45u32 {
            saved_world.queue_dig(19, 10, z);
            saved_world.queue_dig(19, 12, z);
        }
        saved_world.flush();
        let mut world_blob = Blob::new();
        saved_world.save(&mut world_blob);
        assert!(w_opt.load(&mut Scan::new(&world_blob.v)));
        assert!(w_front.load(&mut Scan::new(&world_blob.v)));
        assert!(w_ref.load(&mut Scan::new(&world_blob.v)));
        for step in 0..3 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            ref_front.felling_phase(&mut w_front, [(&[][..], [0; 3])], &f);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("after_world_load_{step}"),
            );
        }

        // Also exercise `reset_generator_regions` changing yielding mat 4 -> stone mat 2!
        w_opt.reset_generator_regions(Box::new(DenseGrove(2)), &[([0, 0], [96, 160])]);
        w_front.reset_generator_regions(Box::new(DenseGrove(2)), &[([0, 0], [96, 160])]);
        w_ref.reset_generator_regions(Box::new(DenseGrove(2)), &[([0, 0], [96, 160])]);
        for step in 0..3 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            ref_front.felling_phase(&mut w_front, [(&[][..], [0; 3])], &f);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("after_world_reset_{step}"),
            );
        }

        // Finally reopen `room > 0` and drain the entire remaining frontier to zero!
        opt.tuning.max_flying = 4096;
        ref_front.tuning.max_flying = 4096;
        ref_m.tuning.max_flying = 4096;
        opt.tuning.max_fragments = 32768;
        ref_front.tuning.max_fragments = 32768;
        ref_m.tuning.max_fragments = 32768;
        for step in 0..64 {
            opt.felling_phase(&mut w_opt, [(&[][..], [0; 3])], &f);
            ref_front.felling_phase(&mut w_front, [(&[][..], [0; 3])], &f);
            ref_m.step_felling_in(&mut w_ref, &f, false);
            w_opt.flush();
            w_front.flush();
            w_ref.flush();
            opt.flush(&w_opt, true, 98, 30 + step, &[], &f.materials);
            ref_front.flush(&w_front, true, 98, 30 + step, &[], &f.materials);
            ref_m.flush(&w_ref, true, 98, 30 + step, &[], &f.materials);
            assert_parity(
                &opt,
                &w_opt,
                &ref_front,
                &w_front,
                &ref_m,
                &w_ref,
                &format!("reopen_drain_{step}"),
            );
            if opt.felling_pending() == 0 {
                break;
            }
        }
        assert_eq!(opt.felling_pending(), 0);
        assert!(opt.economy.ledger.balanced());
    }

    #[test]
    fn canopy_pulverize_foliage_graze_preserves_untouched_trunk_crown_and_matches_reference() {
        struct PinePair;
        impl voxel::Generator for PinePair {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 6 {
                    return 1;
                }
                for cx in [16i32, 44i32] {
                    let dx = x as i32 - cx;
                    let dz = z as i32 - 20;
                    let dy = y as i32 - 6;
                    if (0..22).contains(&dy) {
                        if dx.abs() <= 1 && dz.abs() <= 1 && dy < 18 {
                            return 5;
                        }
                        if dy >= 6 && dx * dx + dz * dz <= 49 {
                            return 4;
                        }
                    }
                }
                0
            }
        }
        let mut w_opt = voxel::World::new(64, 40, 40, 8192, Box::new(PinePair));
        let mut w_ref = voxel::World::new(64, 40, 40, 8192, Box::new(PinePair));
        let mut m_opt = Matter::new(&[]);
        let mut m_ref = Matter::new(&[]);
        m_ref.felling = super::felling_front::Front::reference([]);
        let f = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .unwrap()
        .fell;

        // 1) Both direct Mat 4 graze AND a manual-mode deferred `(p, p)` Mat 4 contact
        //    later drained in autonomous mode (`extra_dust = &[4]`) trim only the touched
        //    leaves without flood-stripping Tree 1's untouched trunk crown!
        m_opt.tuning.max_flying = 0;
        m_ref.tuning.max_flying = 0;
        assert_eq!(m_opt.fell_in(&mut w_opt, &[[22, 15, 20]], [22, 15, 20], &f, true), 0);
        assert_eq!(m_ref.fell_in(&mut w_ref, &[[22, 15, 20]], [22, 15, 20], &f, false), 0);
        assert_eq!(m_opt.felling_pending(), 1);
        m_opt.tuning.max_flying = 4096;
        m_ref.tuning.max_flying = 4096;

        let graze: Vec<[u32; 3]> = (12..15)
            .flat_map(|y| [[22, y, 20], [23, y, 20]])
            .collect();
        let mut room_opt = None;
        let mut room_ref = None;
        m_opt.fell_with_room(&mut w_opt, &graze, [23, 12, 20], &f, &[4], true, &mut room_opt);
        m_opt.step_felling_with_room(&mut w_opt, &f, &[4], true, &mut room_opt);
        m_ref.fell_with_room(&mut w_ref, &graze, [23, 12, 20], &f, &[4], false, &mut room_ref);
        m_ref.step_felling_with_room(&mut w_ref, &f, &[4], false, &mut room_ref);
        w_opt.flush();
        w_ref.flush();
        m_opt.flush(&w_opt, true, 98, 1, &[], &f.materials);
        m_ref.flush(&w_ref, true, 98, 1, &[], &f.materials);
        assert_eq!(m_opt.felling_pending(), 0);
        assert_eq!(m_opt.admission.felling, m_ref.admission.felling);
        assert_eq!(w_opt.bits(), w_ref.bits());
        assert_eq!(w_opt.material(22, 15, 20), 0);
        assert_eq!(
            w_opt.material(21, 15, 20),
            4,
            "deferred manual Mat 4 contact must not flood-strip neighbors when drained in autonomous mode"
        );
        assert_eq!(w_opt.material(12, 14, 20), 4);

        // 2) Overlapping two-seed crown traversal with tight `radius = 1` + full Tree 2 trunk cut:
        //    every cut keeps its exact radius origin and full crown reach on both Front and reference!
        let mut tight = f;
        tight.radius = 1;
        let two_cuts = [[43u32, 13, 20], [45u32, 13, 20]];
        let mut r_o = None;
        let mut r_r = None;
        m_opt.fell_with_room(&mut w_opt, &two_cuts, [44, 13, 20], &tight, &[4], true, &mut r_o);
        m_opt.step_felling_with_room(&mut w_opt, &tight, &[4], true, &mut r_o);
        m_ref.fell_with_room(&mut w_ref, &two_cuts, [44, 13, 20], &tight, &[4], false, &mut r_r);
        m_ref.step_felling_with_room(&mut w_ref, &tight, &[4], false, &mut r_r);
        w_opt.flush();
        w_ref.flush();
        m_opt.flush(&w_opt, true, 98, 2, &[], &f.materials);
        m_ref.flush(&w_ref, true, 98, 2, &[], &f.materials);
        assert_eq!(w_opt.material(42, 13, 20), 0, "first cut R=1 leaf must fall");
        assert_eq!(w_opt.material(46, 13, 20), 0, "second cut 2 cells away must keep its own R=1 reach");
        assert_eq!(w_opt.bits(), w_ref.bits());
        assert!(m_opt.economy.ledger.balanced());
    }
}
