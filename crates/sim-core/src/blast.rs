//! Material-aware explosion service and a deterministic single-gun range.
//! The renderer only reads this state. Gas consumes impact events and solid
//! geometry; no GPU result is allowed to alter the authoritative world.

use fx::Fx;
#[path = "range_blast_source.rs"]
mod blast_source;
#[path = "range_capture.rs"]
mod capture;
#[cfg(test)]
#[path = "range_crowd_tests.rs"]
mod crowd_tests;
#[path = "range_debris_tuning.rs"]
mod debris_tuning;
#[path = "range_economy.rs"]
pub mod economy;
#[path = "range_economic_ai.rs"]
mod economic_ai;
#[path = "range_formation.rs"]
mod formation;
#[path = "range_granular.rs"]
mod granular;
pub use granular::pull_ca;
#[cfg(test)]
#[path = "range_granular_tests.rs"]
mod granular_tests;
#[path = "range_gun_commands.rs"]
mod gun_commands;
#[path = "range_inspection.rs"]
pub mod inspection;
#[path = "range_lab_collectors.rs"]
mod lab_collectors;
#[cfg(test)]
#[path = "range_lab_physics_tests.rs"]
mod lab_physics_tests;
#[path = "range_lab_tools.rs"]
mod lab_tools;
#[path = "range_material_tuning.rs"]
mod material_tuning;
#[path = "range_matter.rs"]
pub mod matter;
#[path = "range_membership.rs"]
mod membership;
#[path = "range_motion.rs"]
pub mod motion;
#[path = "range_motion_tuning.rs"]
mod motion_tuning;
#[path = "range_obstacles.rs"]
mod obstacles;
#[path = "range_placement.rs"]
pub mod placement;
#[path = "range_plate.rs"]
mod plate;
#[path = "range_published_frame.rs"]
pub mod published_frame;
#[path = "range_read_model.rs"]
pub mod read_model;
#[path = "range_upheaval.rs"]
mod upheaval;
#[path = "range_water.rs"]
pub mod water;
#[path = "walking_arenas.rs"]
pub mod walking_arenas;
#[cfg(test)]
#[path = "range_water_tests.rs"]
mod water_tests;
#[path = "range_wave_cells.rs"]
mod wave_cells;
#[path = "range_wave_queue.rs"]
mod wave_queue;
#[path = "range_weapon_configuration.rs"]
mod weapon_configuration;
use crate::heat::Heat;
use crate::shield::{inside, Point, Shield};
use modding::explosion::{ExplosionConfig, ProjectileMotion};
use modding::range::{RangeLayout, RangeShieldDef, RangeUnitKind};
use motion::Motion;
use phys::blast::Wave;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicU32, AtomicU64, Ordering},
    OnceLock,
};
use voxel::bodies::Bodies;
use voxel::collapse::CollapseLayer;
use voxel::topo::unit::CoreBufs;
use voxel::unit::{Status, UnitBody};
use voxel::{Generator, World};

#[path = "range_snapshot_limits.rs"]
mod snapshot_limits;
pub use snapshot_limits::{SnapshotDecodeError, SnapshotLimits};

#[cfg(test)]
#[path = "range_contact_read_tests.rs"]
mod contact_read_tests;
#[cfg(test)]
#[path = "range_deferred_felling_tests.rs"]
mod deferred_felling_tests;
#[cfg(test)]
#[path = "range_reset_tests.rs"]
mod reset_tests;
#[path = "range_structure.rs"]
mod structure;
#[cfg(test)]
#[path = "range_support_tests.rs"]
mod support_tests;
#[cfg(test)]
#[path = "range_wave_resume_tests.rs"]
mod wave_resume_tests;

/// The range as it is without a layout to say otherwise. A layout
/// carries its own size (ADR-315), and the scene reads it from there.
pub const SIZE: [u32; 3] = modding::range::stock_size();
pub const FLOOR: i32 = 16;
pub const GUN: [i32; 3] = modding::range::stock_gun();
/// Muzzle of the vanilla 100 mm tank template relative to its base centre.
pub const MUZZLE: [i32; 3] = [GUN[0] + 30, GUN[1] + 23, GUN[2]];
pub const TARGET: [i32; 3] = [236, 24, 336];
pub const ENERGY_TARGET: [i32; 3] = [396, 24, 336];
pub const WITNESS: [i32; 3] = [377, FLOOR, 305];

#[path = "range_walker.rs"]
mod walker;
#[path = "range_commander.rs"]
mod commander;
#[path = "range_walker_save.rs"]
mod walker_save;

/// A stationary 100 mm body. Damage is a bounded, ordered ablation ledger;
/// the pristine template minus this ledger completely specifies its state.
pub struct RangeUnit {
    pub kind: RangeUnitKind,
    authored_fuel: Option<[u8; 3]>,
    authored_template: Option<std::sync::Arc<UnitBody>>,
    pub motion: Motion,
    pub pose: crate::damage::Frame,
    pub turret_delta: i32,
    pub turret_pitch: i32,
    pub body: UnitBody,
    pub at: [i32; 3],
    pub removed: Vec<[u8; 3]>,
    /// Wave pressure the body took this tick (ADR-297); the range turns it
    /// into a push on the hull and clears it. A cell the wave breaks off
    /// counts too: the plate took the blow before it went. Transient.
    pub absorbed: u32,
    /// The last push: the burst, the point it went through, the pressure
    /// absorbed and the newton-seconds. Diagnostics, not state.
    pub last_push: Option<([i32; 3], [i32; 3], u32, u64)>,
    /// Removed cells transferred to persistent debris, excluded from the sink.
    pub detached: usize,
    /// Local work already spent deforming surviving body cells.
    pub dents: BTreeMap<[u8; 3], u32>,
    pub revision: u64,
    pub(crate) geom_rev: u64,
    pub status: Status,
    pub mobility: crate::mobility::Mobility,
    pub integrity: crate::integrity::Report,
    original_shape: crate::burst::chunk::Shape,
    integrity_model: crate::integrity::Model,
    connectivity: CoreBufs,
    section: Option<crate::damage::SectionJob>,
    /// Rest-pose frames of the segments, refreshed with the pose (ADR-278).
    pub seg_frames: Vec<crate::damage::Frame>,
    /// Last independent arm aim. It persists between volleys and determines
    /// hit geometry, so snapshot wrapper 76 preserves it.
    pub arm_targets: Option<[[i32; 3]; 4]>,
    /// Skoba's historical body form: open, compact, loaded. Damage can freeze
    /// a form after the corresponding delivery has finished (snapshot 77).
    pub(crate) skoba_form: u8,
    /// Saved damage coordinates refer to the geometry the unit spawned with.
    legacy_commander: bool,
    /// Segment cells removed by damage or separation: index and cell. Saved.
    pub seg_removed: Vec<(u8, [u8; 3])>,
    seg_dents: BTreeMap<(u8, [u8; 3]), u32>,
    /// Segment cells handed to persistent debris rather than annihilated.
    pub seg_detached: usize,
    /// Segments that left the body whole; their volumes are emptied.
    pub seg_gone: Vec<bool>,
    /// Detached segments not yet handed to debris, in detachment order.
    seg_shed: Vec<u8>,
    seg_sections: Vec<Option<crate::damage::SectionJob>>,
    /// Root cells a segment hangs from, from the template; empty never sheds.
    seg_mounts: Vec<Vec<[u8; 3]>>,
    wreck_top_memo: WreckTopMemo,
}

#[derive(Default)]
struct WreckTopMemo(std::sync::atomic::AtomicU64);
impl Clone for WreckTopMemo {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicU64::new(
            self.0.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }
}
/// Root cells within one voxel of each root-mounted segment's attachment
/// point: the mount it hangs from. A segment mounted on another segment
/// leaves with it, so its own list is empty.
fn mounts_of(body: &UnitBody) -> Vec<Vec<[u8; 3]>> {
    body.segments
        .iter()
        .map(|seg| {
            let a = &seg.attach;
            if a.parent != 0 {
                return Vec::new();
            }
            let mut cells = Vec::new();
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let p = [
                            i32::from(a.at.0) + dx,
                            i32::from(a.at.1) + dy,
                            i32::from(a.at.2) + dz,
                        ];
                        if p[0] < 0
                            || p[1] < 0
                            || p[2] < 0
                            || p[0] >= i32::from(body.vol.nx)
                            || p[1] >= i32::from(body.vol.ny)
                            || p[2] >= i32::from(body.vol.nz)
                        {
                            continue;
                        }
                        if body.vol.get(p[0] as usize, p[1] as usize, p[2] as usize) {
                            cells.push(p.map(|v| v as u8));
                        }
                    }
                }
            }
            cells
        })
        .collect()
}
/// An L1 radius encloses this body's rotated volume about its frame base.
/// Keep the old small-body fast rejection; large templates must not lose tips.
fn body_query_radius(body: &UnitBody) -> i32 {
    let cells = u64::from(body.vol.nx) + 2 * u64::from(body.vol.ny) + u64::from(body.vol.nz);
    ((cells * u64::from(body.mm)).div_ceil(2 * u64::from(voxel::unit::WORLD_MM)) as i32 + 2).max(80)
}
/// A world point in a body's own cells through the given frame.
fn local_in(body: &UnitBody, p: [i32; 3], pose: &crate::damage::Frame) -> Option<[usize; 3]> {
    let distance = (p[0] - pose.base.x.to_int_trunc())
        .abs()
        .max((p[2] - pose.base.z.to_int_trunc()).abs());
    if distance > 80 && distance > body_query_radius(body) {
        return None;
    }
    let v = p.map(|v| Fx::from_int(v).add(Fx::from_ratio(1, 2)));
    let q = pose
        .local(phys::V3::new(v[0], v[1], v[2]))
        .map(|v| (v.raw() >> 32) as i32);
    let size = [body.vol.nx, body.vol.ny, body.vol.nz];
    (0..3)
        .all(|a| q[a] >= 0 && q[a] < size[a] as i32)
        .then_some(q.map(|v| v as usize))
}
/// Exact integer-point form of `Frame::local(p + 0.5)`. The integer part of
/// each world coordinate contributes `p * axis` without a Q32 multiply;
/// the fractional offset and frame translation are constant for this pose.
struct LocalMap {
    base_xz: [i32; 2],
    radius: i32,
    axes: [[i64; 3]; 3],
    offset: [i64; 3],
    scale: Fx,
    centre: [Fx; 3],
}
impl LocalMap {
    fn new(frame: &crate::damage::Frame, body: &UnitBody) -> Self {
        let base = [frame.base.x.raw(), frame.base.y.raw(), frame.base.z.raw()];
        let bias = base.map(|v| (1i64 << 31).wrapping_sub(v));
        let axes =
            [frame.x, frame.y, frame.z].map(|axis| [axis.x.raw(), axis.y.raw(), axis.z.raw()]);
        let offset = axes.map(|axis| {
            (0..3).fold(0i64, |sum, a| {
                sum.wrapping_add(((i128::from(bias[a]) * i128::from(axis[a])) >> 32) as i64)
            })
        });
        Self {
            base_xz: [frame.base.x.to_int_trunc(), frame.base.z.to_int_trunc()],
            radius: body_query_radius(body),
            axes,
            offset,
            scale: frame.scale,
            centre: frame.centre,
        }
    }
    #[inline]
    fn local_in(&self, body: &UnitBody, p: [i32; 3]) -> Option<[usize; 3]> {
        if (p[0] - self.base_xz[0]).abs() > self.radius
            || (p[2] - self.base_xz[1]).abs() > self.radius
        {
            return None;
        }
        let mut q = [0; 3];
        let size = [body.vol.nx, body.vol.ny, body.vol.nz];
        // Most samples above or below the root need no horizontal mapping.
        // Keep each accepted coordinate's original rounded arithmetic.
        for a in [1, 0, 2] {
            let dot = (0..3).fold(self.offset[a], |sum, b| {
                sum.wrapping_add(i64::from(p[b]).wrapping_mul(self.axes[a][b]))
            });
            let value = (Fx(dot).mul(self.scale).add(self.centre[a]).raw() >> 32) as i32;
            if value < 0 || value >= size[a] as i32 {
                return None;
            }
            q[a] = value as usize;
        }
        Some(q)
    }
}
/// Derived broad phase for a batch of voxel queries in one (possibly frozen)
/// pose. Damage is read live; only transforms and enclosing boxes are cached.
struct HitFrames {
    root: LocalMap,
    root_box: ([i32; 3], [i32; 3]),
    turret: crate::damage::Frame,
    turret_map: LocalMap,
    shared_root: bool,
    segments: Vec<LocalMap>,
    boxes: Vec<([i32; 3], [i32; 3])>,
}
const EMPTY_HIT_BOX: ([i32; 3], [i32; 3]) = ([i32::MAX; 3], [i32::MIN; 3]);

fn frame_world_bounds_span(
    frame: &crate::damage::Frame,
    min: [u8; 3],
    max: [u8; 3],
) -> ([i32; 3], [i32; 3]) {
    if (0..3).any(|a| min[a] >= max[a]) {
        return EMPTY_HIT_BOX;
    }
    let mut lo = [i32::MAX; 3];
    let mut hi = [i32::MIN; 3];
    for k in 0..8 {
        let p = frame.world(std::array::from_fn(|a| {
            Fx::from_int(if k & (1 << a) == 0 {
                min[a] as i32
            } else {
                max[a] as i32
            })
        }));
        for (a, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            let cell = (v.raw() >> 32) as i32;
            lo[a] = lo[a].min(cell - 1);
            hi[a] = hi[a].max(cell + 2);
        }
    }
    (lo, hi)
}
/// Encloses every world voxel `p` whose centre `Frame::local(p + 0.5)` (`LocalMap::local_in`)
/// maps into `[min, max)`, even when an analytic segment basis (e.g. close-aim `Walker04`
/// forearm) has orthogonal axes with `||axis||^2 != 1`.
fn frame_local_preimage_bounds_span(
    frame: &crate::damage::Frame,
    min: [u8; 3],
    max: [u8; 3],
) -> ([i32; 3], [i32; 3]) {
    let (mut lo, mut hi) = frame_world_bounds_span(frame, min, max);
    if lo[0] > hi[0] || frame.scale <= Fx::ZERO {
        return (lo, hi);
    }
    let n2 = [
        frame.x.dot(frame.x),
        frame.y.dot(frame.y),
        frame.z.dot(frame.z),
    ];
    let eps = Fx::from_ratio(1, 256);
    if n2
        .iter()
        .all(|&len2| len2 > Fx::ZERO && len2.sub(Fx::ONE).abs() <= eps)
    {
        return (lo, hi);
    }
    if n2.iter().any(|&len2| len2 <= Fx::from_ratio(1, 1024)) {
        return (lo, hi);
    }
    for k in 0..8 {
        let local = std::array::from_fn::<_, 3, _>(|a| {
            Fx::from_int(if k & (1 << a) == 0 {
                min[a] as i32
            } else {
                max[a] as i32
            })
        });
        let v = std::array::from_fn::<_, 3, _>(|a| {
            local[a].sub(frame.centre[a]).div(frame.scale).div(n2[a])
        });
        let p = frame
            .base
            .add(frame.x.scale(v[0]))
            .add(frame.y.scale(v[1]))
            .add(frame.z.scale(v[2]));
        for (a, coord) in [p.x, p.y, p.z].into_iter().enumerate() {
            let cell = (coord.raw() >> 32) as i32;
            lo[a] = lo[a].min(cell - 1);
            hi[a] = hi[a].max(cell + 2);
        }
    }
    (lo, hi)
}
fn frame_world_bounds(frame: &crate::damage::Frame, dims: [u8; 3]) -> ([i32; 3], [i32; 3]) {
    frame_local_preimage_bounds_span(frame, [0; 3], dims)
}
fn vol_occupied_span(
    vol: &voxel::topo::unit::UnitVol,
    y_range: std::ops::Range<usize>,
) -> Option<([u8; 3], [u8; 3])> {
    let (ny, nz, words) = (
        usize::from(vol.ny),
        usize::from(vol.nz),
        usize::from(vol.words),
    );
    let y0 = y_range.start.min(ny);
    let y1 = y_range.end.min(ny);
    if vol.nx == 0 || y0 >= y1 || nz == 0 || words == 0 {
        return None;
    }
    let mut x_words = [0u64; voxel::topo::unit::MAX_WORDS];
    let mut min_y = usize::MAX;
    let mut max_y = 0usize;
    let mut min_z = usize::MAX;
    let mut max_z = 0usize;
    for z in 0..nz {
        let mut z_any = 0u64;
        let base = (z * ny + y0) * words;
        for dy in 0..(y1 - y0) {
            let at = base + dy * words;
            let mut row = 0u64;
            for w in 0..words {
                let bits = vol.cols[at + w];
                x_words[w] |= bits;
                row |= bits;
            }
            if row != 0 {
                let y = y0 + dy;
                min_y = min_y.min(y);
                max_y = max_y.max(y + 1);
                z_any |= row;
            }
        }
        if z_any != 0 {
            min_z = min_z.min(z);
            max_z = max_z.max(z + 1);
        }
    }
    if min_y == usize::MAX {
        return None;
    }
    let min_x = x_words[..words]
        .iter()
        .enumerate()
        .find_map(|(w, &bits)| (bits != 0).then(|| w * 64 + bits.trailing_zeros() as usize))?;
    let max_x = x_words[..words]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(w, &bits)| (bits != 0).then(|| (w + 1) * 64 - bits.leading_zeros() as usize))?
        .min(usize::from(vol.nx));
    Some((
        [min_x as u8, min_y as u8, min_z as u8],
        [max_x as u8, max_y as u8, max_z as u8],
    ))
}
fn union_hit_boxes(a: ([i32; 3], [i32; 3]), b: ([i32; 3], [i32; 3])) -> ([i32; 3], [i32; 3]) {
    if a.0[0] > a.1[0] {
        return b;
    }
    if b.0[0] > b.1[0] {
        return a;
    }
    (
        std::array::from_fn(|k| a.0[k].min(b.0[k])),
        std::array::from_fn(|k| a.1[k].max(b.1[k])),
    )
}

#[derive(Clone, Copy)]
struct AffineCellSplat {
    origin0: phys::V3,
    step_x: phys::V3,
    step_y: phys::V3,
    step_z: phys::V3,
    rx: Fx,
    ry: Fx,
    rz: Fx,
}

impl AffineCellSplat {
    fn from_frame(frame: &crate::damage::Frame, mm: u16) -> Self {
        let cell_world = Fx::from_ratio(i32::from(mm), i32::from(voxel::unit::WORLD_MM));
        let step_x = frame.x.scale(cell_world);
        let step_y = frame.y.scale(cell_world);
        let step_z = frame.z.scale(cell_world);
        let half = Fx::from_ratio(1, 2);
        let origin0 = frame.world([half, half, half]);
        let skin = Fx::from_ratio(499, 1000);
        let rx = step_x.x.abs().add(step_y.x.abs()).add(step_z.x.abs()).mul(skin);
        let ry = step_x.y.abs().add(step_y.y.abs()).add(step_z.y.abs()).mul(skin);
        let rz = step_x.z.abs().add(step_y.z.abs()).add(step_z.z.abs()).mul(skin);
        Self {
            origin0,
            step_x,
            step_y,
            step_z,
            rx,
            ry,
            rz,
        }
    }

    fn rotated_chunk(
        frame: &crate::damage::Frame,
        mm: u16,
        chunk_centre: phys::V3,
        frag_pos: phys::V3,
        basis: &[phys::V3; 3],
    ) -> Self {
        let base = Self::from_frame(frame, mm);
        if *basis == crate::burst::IDENTITY {
            return Self {
                origin0: frag_pos.add(base.origin0.sub(chunk_centre)),
                ..base
            };
        }
        let rot = |v: phys::V3| {
            basis[0]
                .scale(v.x)
                .add(basis[1].scale(v.y))
                .add(basis[2].scale(v.z))
        };
        let step_x = rot(base.step_x);
        let step_y = rot(base.step_y);
        let step_z = rot(base.step_z);
        let origin0 = frag_pos.add(rot(base.origin0.sub(chunk_centre)));
        let skin = Fx::from_ratio(499, 1000);
        let rx = step_x.x.abs().add(step_y.x.abs()).add(step_z.x.abs()).mul(skin);
        let ry = step_x.y.abs().add(step_y.y.abs()).add(step_z.y.abs()).mul(skin);
        let rz = step_x.z.abs().add(step_y.z.abs()).add(step_z.z.abs()).mul(skin);
        Self {
            origin0,
            step_x,
            step_y,
            step_z,
            rx,
            ry,
            rz,
        }
    }

    fn box_xz(&self, dims: [u8; 3]) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        let max_c = dims.map(|d| Fx::from_int(i32::from(d.saturating_sub(1))));
        for mask in 0..8 {
            let cx = if mask & 1 == 0 { Fx::ZERO } else { max_c[0] };
            let cy = if mask & 2 == 0 { Fx::ZERO } else { max_c[1] };
            let cz = if mask & 4 == 0 { Fx::ZERO } else { max_c[2] };
            let p = self
                .origin0
                .add(self.step_x.scale(cx))
                .add(self.step_y.scale(cy))
                .add(self.step_z.scale(cz));
            lo[0] = lo[0].min((p.x.sub(self.rx).raw() >> 32) as i32);
            hi[0] = hi[0].max((p.x.add(self.rx).raw() >> 32) as i32);
            lo[1] = lo[1].min((p.z.sub(self.rz).raw() >> 32) as i32);
            hi[1] = hi[1].max((p.z.add(self.rz).raw() >> 32) as i32);
        }
        (lo, hi)
    }

    #[inline]
    fn splat_bar(&self, x: u8, z: u8, y_lo_c: u8, y_hi_c: u8, sink: &mut SpanSink) {
        let base_xz = self
            .origin0
            .add(self.step_x.scale(Fx::from_int(i32::from(x))))
            .add(self.step_z.scale(Fx::from_int(i32::from(z))));
        let c_lo = base_xz.add(self.step_y.scale(Fx::from_int(i32::from(y_lo_c))));
        let c_hi = base_xz.add(self.step_y.scale(Fx::from_int(i32::from(y_hi_c))));
        let y_min_fx = c_lo.y.min(c_hi.y).sub(self.ry);
        let y_max_fx = c_lo.y.max(c_hi.y).add(self.ry);
        if y_max_fx <= Fx::ZERO {
            return;
        }
        let y_lo_clamped = y_min_fx.max(Fx::ZERO);
        let y0_i = (y_lo_clamped.raw() >> 32) as i64;
        let y1_i = (y_max_fx.raw() >> 32) as i64 + i64::from((y_max_fx.raw() & 0xffff_ffff) != 0);
        let y0 = y0_i.clamp(0, i64::from(u16::MAX - 1)) as u16;
        let y1 = y1_i.clamp(i64::from(y0) + 1, i64::from(u16::MAX)) as u16;
        let x0 = (base_xz.x.sub(self.rx).raw() >> 32) as i32;
        let x1 = (base_xz.x.add(self.rx).raw() >> 32) as i32;
        let z0 = (base_xz.z.sub(self.rz).raw() >> 32) as i32;
        let z1 = (base_xz.z.add(self.rz).raw() >> 32) as i32;
        for wz in z0..=z1 {
            for wx in x0..=x1 {
                sink.push(wx, wz, y0, y1);
            }
        }
    }

    #[inline]
    fn splat(&self, c: [u8; 3], sink: &mut SpanSink) {
        let center = self
            .origin0
            .add(self.step_x.scale(Fx::from_int(i32::from(c[0]))))
            .add(self.step_y.scale(Fx::from_int(i32::from(c[1]))))
            .add(self.step_z.scale(Fx::from_int(i32::from(c[2]))));
        let y_hi_fx = center.y.add(self.ry);
        if y_hi_fx <= Fx::ZERO {
            return;
        }
        let y_lo_fx = center.y.sub(self.ry).max(Fx::ZERO);
        let y0_i = (y_lo_fx.raw() >> 32) as i64;
        let y1_i = (y_hi_fx.raw() >> 32) as i64 + i64::from((y_hi_fx.raw() & 0xffff_ffff) != 0);
        let y0 = y0_i.clamp(0, i64::from(u16::MAX - 1)) as u16;
        let y1 = y1_i.clamp(i64::from(y0) + 1, i64::from(u16::MAX)) as u16;
        let x0 = (center.x.sub(self.rx).raw() >> 32) as i32;
        let x1 = (center.x.add(self.rx).raw() >> 32) as i32;
        let z0 = (center.z.sub(self.rz).raw() >> 32) as i32;
        let z1 = (center.z.add(self.rz).raw() >> 32) as i32;
        for wz in z0..=z1 {
            for wx in x0..=x1 {
                sink.push(wx, wz, y0, y1);
            }
        }
    }
}

enum SpanSink {
    Dense {
        box_lo: [i32; 2],
        width: usize,
        depth: usize,
        lo: [i32; 3],
        hi: [i32; 3],
        cells: Vec<[u16; 2]>,
    },
    Spans(Vec<(i32, i32, u16, u16)>),
}

impl SpanSink {
    fn for_box(lo_xz: [i32; 2], hi_xz: [i32; 2]) -> Self {
        if lo_xz[0] <= hi_xz[0] && lo_xz[1] <= hi_xz[1] {
            let w = (i64::from(hi_xz[0]) - i64::from(lo_xz[0]) + 1).max(0) as usize;
            let d = (i64::from(hi_xz[1]) - i64::from(lo_xz[1]) + 1).max(0) as usize;
            if w > 0 && d > 0 && w.saturating_mul(d) <= 65_536 {
                return Self::Dense {
                    box_lo: lo_xz,
                    width: w,
                    depth: d,
                    lo: [i32::MAX; 3],
                    hi: [i32::MIN; 3],
                    cells: vec![[u16::MAX, 0u16]; w * d],
                };
            }
        }
        Self::Spans(Vec::new())
    }

    #[inline]
    fn push(&mut self, wx: i32, wz: i32, y0: u16, y1: u16) {
        if y0 >= y1 {
            return;
        }
        match self {
            Self::Dense {
                box_lo,
                width,
                depth,
                lo,
                hi,
                cells,
            } => {
                let dx = wx.wrapping_sub(box_lo[0]);
                let dz = wz.wrapping_sub(box_lo[1]);
                if dx >= 0 && (dx as usize) < *width && dz >= 0 && (dz as usize) < *depth {
                    let slot = &mut cells[dx as usize + *width * (dz as usize)];
                    nav::vehicle::support::merge_structure_span(slot, y0, y1);
                    lo[0] = lo[0].min(wx);
                    hi[0] = hi[0].max(wx);
                    lo[1] = lo[1].min(i32::from(slot[0]));
                    hi[1] = hi[1].max(i32::from(slot[1]));
                    lo[2] = lo[2].min(wz);
                    hi[2] = hi[2].max(wz);
                }
            }
            Self::Spans(spans) => spans.push((wx, wz, y0, y1)),
        }
    }

    fn into_structure(
        self,
        source: nav::vehicle::support::SupportRef,
        stable: bool,
        moving: bool,
    ) -> Option<nav::vehicle::support::Structure> {
        use nav::vehicle::support::Structure;
        match self {
            Self::Dense {
                box_lo,
                width,
                lo,
                hi,
                mut cells,
                ..
            } => {
                if lo[0] > hi[0] {
                    return None;
                }
                let tight_w = (i64::from(hi[0]) - i64::from(lo[0]) + 1) as usize;
                let tight_d = (i64::from(hi[2]) - i64::from(lo[2]) + 1) as usize;
                if lo[0] == box_lo[0] && lo[2] == box_lo[1] && tight_w == width && tight_w * tight_d == cells.len() {
                    Structure::from_dense_grid(source, stable, moving, lo, hi, width, cells)
                } else {
                    let mut tight = vec![[u16::MAX, 0u16]; tight_w * tight_d];
                    let ox = (lo[0] - box_lo[0]) as usize;
                    let oz = (lo[2] - box_lo[1]) as usize;
                    for tz in 0..tight_d {
                        let src_row = (oz + tz) * width + ox;
                        let dst_row = tz * tight_w;
                        tight[dst_row..dst_row + tight_w]
                            .copy_from_slice(&cells[src_row..src_row + tight_w]);
                    }
                    cells.clear();
                    Structure::from_dense_grid(source, stable, moving, lo, hi, tight_w, tight)
                }
            }
            Self::Spans(spans) => Structure::from_spans(source, stable, moving, &spans),
        }
    }
}

fn splat_vol_range(
    vol: &voxel::topo::unit::UnitVol,
    y_range: std::ops::Range<usize>,
    splat: &AffineCellSplat,
    sink: &mut SpanSink,
    work_spent: &mut usize,
) {
    let words = usize::from(vol.words);
    let nx = usize::from(vol.nx);
    let nz = usize::from(vol.nz);
    let vertical = splat.step_y.x == Fx::ZERO && splat.step_y.z == Fx::ZERO;
    if vertical {
        let max_gap_cells = Fx::from_int(36)
            .div(splat.step_y.y.abs().max(Fx::from_ratio(1, 16)))
            .to_int_trunc()
            .clamp(1, 255) as u8;
        let mut y_lo = [u8::MAX; 256];
        let mut y_hi = [0u8; 256];
        let mut gap_start = [0u8; 256];
        for z in 0..nz {
            y_lo[..nx].fill(u8::MAX);
            y_hi[..nx].fill(0);
            gap_start[..nx].fill(0);
            for y in y_range.clone() {
                let yu = y as u8;
                let row = (z * usize::from(vol.ny) + y) * words;
                for w_idx in 0..words {
                    let mut bits = vol.cols[row + w_idx];
                    while bits != 0 {
                        let tz = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let x = w_idx * 64 + tz;
                        if x < nx {
                            if y_lo[x] == u8::MAX {
                                y_lo[x] = yu;
                                y_hi[x] = yu;
                                gap_start[x] = yu;
                            } else if yu.saturating_sub(gap_start[x]) <= max_gap_cells {
                                y_hi[x] = yu;
                                gap_start[x] = yu;
                            }
                        }
                    }
                }
            }
            for x in 0..nx {
                if y_lo[x] != u8::MAX {
                    splat.splat_bar(x as u8, z as u8, y_lo[x], y_hi[x], sink);
                    *work_spent = work_spent.saturating_add(1);
                }
            }
        }
        return;
    }
    for z in 0..nz {
        for y in y_range.clone() {
            let row = (z * usize::from(vol.ny) + y) * words;
            for w_idx in 0..words {
                let mut bits = vol.cols[row + w_idx];
                while bits != 0 {
                    let tz = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let x = w_idx * 64 + tz;
                    if x < nx {
                        splat.splat([x as u8, y as u8, z as u8], sink);
                        *work_spent = work_spent.saturating_add(1);
                    }
                }
            }
        }
    }
}

fn hash_frame(h: u64, f: &crate::damage::Frame) -> u64 {
    use nav::vehicle::support::mix;
    [f.base, f.x, f.y, f.z]
        .into_iter()
        .flat_map(|v| [v.x, v.y, v.z])
        .chain([f.scale])
        .chain(f.centre)
        .fold(h, |acc, v| mix(acc, v.raw() as u64))
}

impl RangeUnit {
    /// Intact geometry from the validated layout, for rendering damage and debris.
    pub fn authored_template(&self) -> Option<&std::sync::Arc<UnitBody>> {
        self.authored_template.as_ref()
    }

    fn authored_body(kind: RangeUnitKind, def: &modding::range::RangeBody) -> Result<UnitBody, String> {
        use modding::range::RangeBodyFinish;
        use modding::PartTag;
        use voxel::unit::Part;

        let [nx, ny, nz] = def.size;
        let mm = def.cell_mm.unwrap_or(voxel::unit::BODY_MM);
        let mut body = UnitBody::new_scaled(nx, ny, nz, def.core_size, mm);
        let [width, height, _] = def.size.map(usize::from);
        for (index, code) in def.voxel_codes().enumerate() {
            let code = code.ok_or("invalid authored voxel byte")?;
            if code == 0 {
                continue;
            }
            let part = match code & 15 {
                1 => Part::Armour,
                2 => Part::Core,
                3 => Part::Engine,
                4 => Part::Weapon,
                5 => Part::Sensor,
                _ => return Err("invalid authored voxel role".into()),
            };
            let (x, y, z) = (index % width, index / width % height, index / (width * height));
            body.set(x, y, z, part);
            if code >> 4 != 0 {
                body.set_finish(x, y, z, code >> 4);
            }
        }
        for cuboid in &def.parts {
            let part = match cuboid.role {
                PartTag::Armour => Part::Armour,
                PartTag::Core => Part::Core,
                PartTag::Engine => Part::Engine,
                PartTag::Weapon => Part::Weapon,
                PartTag::Sensor => Part::Sensor,
            };
            let finish = cuboid.finish.map(|finish| match finish {
                RangeBodyFinish::Plate => voxel::unit::FINISH_PLATE,
                RangeBodyFinish::Gun => voxel::unit::FINISH_GUN,
                RangeBodyFinish::Optic => voxel::unit::FINISH_OPTIC,
                RangeBodyFinish::Rubber => voxel::unit::FINISH_RUBBER,
                RangeBodyFinish::Core => voxel::unit::FINISH_CORE,
                RangeBodyFinish::Steel => voxel::unit::FINISH_STEEL,
                RangeBodyFinish::Energy => voxel::unit::FINISH_ENERGY,
                RangeBodyFinish::Ivory => voxel::unit::FINISH_IVORY,
            });
            for z in cuboid.min[2]..cuboid.max[2] {
                for y in cuboid.min[1]..cuboid.max[1] {
                    for x in cuboid.min[0]..cuboid.max[0] {
                        let (x, y, z) = (x.into(), y.into(), z.into());
                        body.set(x, y, z, part);
                        if let Some(finish) = finish {
                            body.set_finish(x, y, z, finish);
                        }
                    }
                }
            }
        }
        if !body.seat_core() {
            return Err("body requires a complete core cube".into());
        }
        let mut connectivity = CoreBufs::new();
        let status = body.status(&mut connectivity);
        if !status.alive || status.detached > 0 {
            return Err("all body voxels must be connected to the core".into());
        }
        if kind == RangeUnitKind::Tank && (!status.engine || !status.sensor) {
            return Err("a custom Tank requires a connected Engine and Sensor".into());
        }
        if let Some([x, y, z]) = def.fuel.map(|p| p.map(usize::from)) {
            if !body.vol.get(x, y, z) || body.part_at(x, y, z) != Part::Engine {
                return Err("fuel must be anchored in an Engine voxel".into());
            }
        }
        if let Some((min, max, axis)) = def.barrel {
            let path = voxel::unit::WeaponPath { min, max, axis };
            if !body.barrel_connected(&path, connectivity.reached_cols()) {
                return Err("the barrel path must continuously cross connected Weapon voxels".into());
            }
            body.push_weapon_path(path);
        } else if status.weapon {
            return Err("Weapon voxels require an explicit barrel path".into());
        }
        Ok(body)
    }

    /// Canonical, history-independent geometry digest saved in persistent
    /// `SupportRef.content` (outer tag `90`). Must depend ONLY on current
    /// geometry and saved damage counts — never on transient edit/replace
    /// counters — so continuing and restored runs produce bit-exact support IDs.
    pub(crate) fn geometry_fingerprint(&self) -> u64 {
        use nav::vehicle::support::mix;
        let (root_solid, root_hash) = self.body.vol.solid_and_hash();
        let mut h = 0xcbf29ce484222325u64;
        h = mix(h, u64::from(self.body.mm));
        h = mix(
            h,
            u64::from(self.body.vol.nx)
                | (u64::from(self.body.vol.ny) << 8)
                | (u64::from(self.body.vol.nz) << 16)
                | (u64::from(self.body.core.0) << 24)
                | (u64::from(self.body.core.1) << 32)
                | (u64::from(self.body.core.2) << 40)
                | (u64::from(self.body.core_size) << 48)
                | (u64::from(self.body.turret_y) << 56),
        );
        h = mix(h, self.removed.len() as u64);
        h = mix(h, self.detached as u64);
        h = mix(h, self.seg_removed.len() as u64);
        h = mix(h, self.seg_detached as u64);
        h = mix(h, u64::from(root_solid));
        h = mix(h, root_hash);
        for (i, seg) in self.body.segments.iter().enumerate() {
            let gone = self.seg_gone.get(i).copied().unwrap_or(false);
            h = mix(h, u64::from(gone));
            if !gone {
                let (seg_solid, seg_hash) = seg.body.vol.solid_and_hash();
                h = mix(h, u64::from(seg_solid));
                h = mix(h, seg_hash);
            }
        }
        h
    }

    /// Transient in-memory cache key mixing [`Self::geometry_fingerprint`] with
    /// non-serialized `geom_rev` and `UnitBody::edit_rev()` (catches finish/part
    /// mutations and whole-body swaps without leaking into saved support IDs).
    pub(crate) fn cache_geometry_fingerprint(&self) -> u64 {
        use nav::vehicle::support::mix;
        let mut h = mix(self.geometry_fingerprint(), self.geom_rev);
        h = mix(h, self.body.edit_rev());
        for (i, seg) in self.body.segments.iter().enumerate() {
            if !self.seg_gone.get(i).copied().unwrap_or(false) {
                h = mix(h, seg.body.edit_rev());
            }
        }
        h
    }

    pub(crate) fn pose_fingerprint(&self) -> u64 {
        use nav::vehicle::support::mix;
        let mut pose = hash_frame(0xcbf29ce484222325, &self.pose);
        pose = mix(pose, self.turret_delta as u64);
        pose = mix(pose, self.turret_pitch as u64);
        for (i, sf) in self.seg_frames.iter().enumerate() {
            let gone = self.seg_gone.get(i).copied().unwrap_or(false);
            pose = mix(pose, u64::from(gone));
            if !gone {
                pose = hash_frame(pose, sf);
            }
        }
        pose
    }

    /// Exclusive world-Y ceiling of surviving occupied voxels for a dead unit/building,
    /// `Some(i32::MIN)` when zero solid voxels remain, or `None` when `self.pose` was
    /// never initialized (synthetic unit tests). Memoized in O(1) by `(geometry, pose)`.
    pub(crate) fn wreck_occupied_top(&self) -> Option<i32> {
        use nav::vehicle::support::mix;
        const NONE_VAL: u64 = 0x00ff_ffff;
        const EMPTY_VAL: u64 = 0x00ff_fffe;
        const BIAS: i64 = 524_288;

        let root_empty = self.body.solid_count() == 0;
        let segs_empty = self
            .body
            .segments
            .iter()
            .enumerate()
            .all(|(i, s)| self.seg_gone.get(i).copied().unwrap_or(false) || s.body.solid_count() == 0);
        if root_empty && segs_empty {
            return Some(i32::MIN);
        }
        if self.pose.scale <= Fx::ZERO {
            return None;
        }
        let key = (mix(self.cache_geometry_fingerprint(), self.pose_fingerprint())
            | (1u64 << 24))
            & !0x00ff_ffffu64;
        let cached = self.wreck_top_memo.0.load(std::sync::atomic::Ordering::Relaxed);
        if cached != 0 && (cached & !0x00ff_ffffu64) == key {
            let raw = cached & 0x00ff_ffff;
            return if raw == NONE_VAL {
                None
            } else if raw == EMPTY_VAL {
                Some(i32::MIN)
            } else {
                Some(((raw as i64) - BIAS) as i32)
            };
        }

        let ny = usize::from(self.body.vol.ny);
        let shared = self.turret_delta == 0 && self.turret_pitch == 0;
        let mut combined = if shared {
            vol_occupied_span(&self.body.vol, 0..ny)
                .map_or(EMPTY_HIT_BOX, |(lo, hi)| frame_world_bounds_span(&self.pose, lo, hi))
        } else {
            let turret = self.aimed_frame(&self.pose, self.turret_delta, self.turret_pitch);
            let split = usize::from(self.body.turret_y).min(ny);
            let lower = vol_occupied_span(&self.body.vol, 0..split)
                .map_or(EMPTY_HIT_BOX, |(lo, hi)| frame_world_bounds_span(&self.pose, lo, hi));
            let upper = vol_occupied_span(&self.body.vol, split..ny)
                .map_or(EMPTY_HIT_BOX, |(lo, hi)| frame_world_bounds_span(&turret, lo, hi));
            union_hit_boxes(lower, upper)
        };
        for (i, (seg, frame)) in self
            .body
            .segments
            .iter()
            .zip(&self.seg_frames)
            .enumerate()
        {
            if self.seg_gone.get(i).copied().unwrap_or(false) || frame.scale <= Fx::ZERO {
                continue;
            }
            if let Some((lo, hi)) = vol_occupied_span(&seg.body.vol, 0..usize::from(seg.body.vol.ny))
            {
                combined = union_hit_boxes(combined, frame_world_bounds_span(frame, lo, hi));
            }
        }
        let result = if combined.0[0] > combined.1[0] {
            Some(i32::MIN)
        } else {
            Some(combined.1[1].saturating_add(1))
        };
        let encoded = match result {
            None => NONE_VAL,
            Some(i32::MIN) => EMPTY_VAL,
            Some(v) => ((i64::from(v) + BIAS).clamp(0, 0x00ff_fffd) as u64) & 0x00ff_ffff,
        };
        self.wreck_top_memo
            .0
            .store(key | encoded, std::sync::atomic::Ordering::Relaxed);
        result
    }
}
impl HitFrames {
    fn new(
        u: &RangeUnit,
        root: crate::damage::Frame,
        segments: &[crate::damage::Frame],
        delta: i32,
        pitch: i32,
    ) -> Self {
        Self::build(u, root, segments, delta, pitch, false)
    }
    fn new_occupied(
        u: &RangeUnit,
        root: crate::damage::Frame,
        segments: &[crate::damage::Frame],
        delta: i32,
        pitch: i32,
    ) -> Self {
        Self::build(u, root, segments, delta, pitch, true)
    }
    fn build(
        u: &RangeUnit,
        root: crate::damage::Frame,
        segments: &[crate::damage::Frame],
        delta: i32,
        pitch: i32,
        tight_occupied: bool,
    ) -> Self {
        let boxes = u
            .body
            .segments
            .iter()
            .zip(segments)
            .map(|(s, frame)| {
                if tight_occupied {
                    vol_occupied_span(&s.body.vol, 0..usize::from(s.body.vol.ny))
                        .map_or(EMPTY_HIT_BOX, |(lo, hi)| {
                            frame_local_preimage_bounds_span(frame, lo, hi)
                        })
                } else {
                    frame_world_bounds(frame, [s.body.vol.nx, s.body.vol.ny, s.body.vol.nz])
                }
            })
            .collect();
        let turret = u.aimed_frame(&root, delta, pitch);
        let shared_root = delta == 0 && pitch == 0;
        let root_box = if tight_occupied {
            let ny = usize::from(u.body.vol.ny);
            if shared_root {
                vol_occupied_span(&u.body.vol, 0..ny)
                    .map_or(EMPTY_HIT_BOX, |(lo, hi)| {
                        frame_local_preimage_bounds_span(&root, lo, hi)
                    })
            } else {
                let split = usize::from(u.body.turret_y).min(ny);
                let lower = vol_occupied_span(&u.body.vol, 0..split).map_or(
                    EMPTY_HIT_BOX,
                    |(lo, hi)| frame_local_preimage_bounds_span(&root, lo, hi),
                );
                let upper = vol_occupied_span(&u.body.vol, split..ny).map_or(
                    EMPTY_HIT_BOX,
                    |(lo, hi)| frame_local_preimage_bounds_span(&turret, lo, hi),
                );
                union_hit_boxes(lower, upper)
            }
        } else {
            let root_dims = [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz];
            let mut root_box = frame_world_bounds(&root, root_dims);
            if !shared_root {
                root_box = union_hit_boxes(root_box, frame_world_bounds(&turret, root_dims));
            }
            root_box
        };
        Self {
            root: LocalMap::new(&root, &u.body),
            root_box,
            turret,
            turret_map: LocalMap::new(&turret, &u.body),
            shared_root,
            segments: segments
                .iter()
                .zip(&u.body.segments)
                .map(|(frame, s)| LocalMap::new(frame, &s.body))
                .collect(),
            boxes,
        }
    }
    fn occupied_bounds(&self, u: &RangeUnit) -> ([i32; 3], [i32; 3]) {
        let mut combined = self.root_box;
        for (i, &seg_box) in self.boxes.iter().take(u.body.segments.len()).enumerate() {
            if !u.seg_gone.get(i).copied().unwrap_or(false) {
                combined = union_hit_boxes(combined, seg_box);
            }
        }
        combined
    }
    fn overlaps_box(&self, u: &RangeUnit, lo: [i32; 3], hi: [i32; 3]) -> bool {
        if self.root_box.0[0] <= self.root_box.1[0]
            && (0..3).all(|a| hi[a] >= self.root_box.0[a] && lo[a] <= self.root_box.1[a])
        {
            return true;
        }
        self.boxes
            .iter()
            .take(u.body.segments.len())
            .enumerate()
            .any(|(i, (b_lo, b_hi))| {
                !u.seg_gone.get(i).copied().unwrap_or(false)
                    && b_lo[0] <= b_hi[0]
                    && (0..3).all(|a| hi[a] >= b_lo[a] && lo[a] <= b_hi[a])
            })
    }
    fn column_span(&self, u: &RangeUnit, x: i32, z: i32, base: i32, end: i32) -> Option<(i32, i32)> {
        if base >= end {
            return None;
        }
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        if x >= self.root_box.0[0]
            && x <= self.root_box.1[0]
            && z >= self.root_box.0[2]
            && z <= self.root_box.1[2]
        {
            min_y = min_y.min(self.root_box.0[1]);
            max_y = max_y.max(self.root_box.1[1]);
        }
        for (i, &(b_lo, b_hi)) in self.boxes.iter().take(u.body.segments.len()).enumerate() {
            if !u.seg_gone.get(i).copied().unwrap_or(false)
                && x >= b_lo[0]
                && x <= b_hi[0]
                && z >= b_lo[2]
                && z <= b_hi[2]
            {
                min_y = min_y.min(b_lo[1]);
                max_y = max_y.max(b_hi[1]);
            }
        }
        if min_y > max_y {
            return None;
        }
        let y0 = base.max(min_y);
        let y1 = end.min(max_y.saturating_add(1));
        (y0 < y1).then_some((y0, y1))
    }
    fn hit(&self, u: &RangeUnit, p: [i32; 3]) -> Option<(usize, [usize; 3])> {
        self.hit_parts(u, p, 0..self.boxes.len().min(u.body.segments.len()))
    }
    /// The same segment shortlist serves every voxel of a captured wave
    /// cell. Retain source order and the point test in `hit_parts`.
    fn parts_in(&self, u: &RangeUnit, lo: [i32; 3], hi: [i32; 3], out: &mut Vec<usize>) {
        out.clear();
        out.extend(
            self.boxes
                .iter()
                .take(u.body.segments.len())
                .enumerate()
                .filter_map(|(i, (p, end))| {
                    (!u.seg_gone.get(i).copied().unwrap_or(false)
                        && (0..3).all(|a| hi[a] >= p[a] && lo[a] <= end[a]))
                    .then_some(i)
                }),
        );
    }
    fn hit_parts(
        &self,
        u: &RangeUnit,
        p: [i32; 3],
        parts: impl IntoIterator<Item = usize>,
    ) -> Option<(usize, [usize; 3])> {
        if (0..3).all(|a| p[a] >= self.root_box.0[a] && p[a] <= self.root_box.1[a]) {
            let cell = self.root.local_in(&u.body, p);
            let cell = if self.shared_root {
                cell
            } else {
                cell.filter(|c| c[1] < usize::from(u.body.turret_y))
                    .or_else(|| {
                        self.turret_map
                            .local_in(&u.body, p)
                            .filter(|c| c[1] >= usize::from(u.body.turret_y))
                    })
            };
            if let Some(c) = cell {
                if u.body.vol.get(c[0], c[1], c[2]) {
                    return Some((0, c));
                }
            }
        }
        for i in parts {
            let (lo, hi) = self.boxes[i];
            if u.seg_gone.get(i).copied().unwrap_or(false)
                || (0..3).any(|a| p[a] < lo[a] || p[a] > hi[a])
            {
                continue;
            }
            let seg = &u.body.segments[i];
            if let Some(c) = self.segments[i].local_in(&seg.body, p) {
                if seg.body.vol.get(c[0], c[1], c[2]) {
                    return Some((i + 1, c));
                }
            }
        }
        None
    }
}
/// A live unit as the pieces meet it (ADR-469): its voxels in its pose,
/// asked through the pose's frames derived at the first question. A
/// piece against the hull asks the same cells substep after substep, and
/// the pieces thrown off one hull ask its cells together: past
/// `ASKED_BEFORE_KNOWN` questions in a step, each cell of the unit's box
/// is asked once and remembered, and a cell outside the box is none of
/// the unit's.
struct UnitVoxels<'a> {
    unit_slot: Option<u32>,
    unit: &'a RangeUnit,
    frames: OnceLock<HitFrames>,
    asked: AtomicU32,
    known: OnceLock<KnownCells>,
}
/// Questions a unit's voxels answer directly in a step before its cells
/// are remembered (ADR-469): remembering costs the box's bits.
const ASKED_BEFORE_KNOWN: u32 = 256;
/// Sparse `16³`-paged cache of asked cells (two bits per cell: asked and solid).
/// Giant articulated walkers span tens of millions of world cells in `bounds()`
/// while debris only touches ground-level pages around the feet.
struct KnownCells {
    lo: [i32; 3],
    size: [i64; 3],
    pages_dims: [usize; 3],
    pages: Vec<OnceLock<Box<[AtomicU64; 128]>>>,
}
impl<'a> UnitVoxels<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    fn of(unit: &'a RangeUnit) -> Self {
        Self::of_slot(None, unit)
    }
    fn of_slot(unit_slot: Option<u32>, unit: &'a RangeUnit) -> Self {
        Self {
            unit_slot,
            unit,
            frames: OnceLock::new(),
            asked: AtomicU32::new(0),
            known: OnceLock::new(),
        }
    }
    fn frames(&self) -> &HitFrames {
        let u = self.unit;
        self.frames.get_or_init(|| {
            HitFrames::new_occupied(u, u.pose, &u.seg_frames, u.turret_delta, u.turret_pitch)
        })
    }
    /// The unit's hull for the pieces (ADR-293): its motion box, how far
    /// it moved this tick from `was`, and these voxels.
    fn hull(&self, was: Option<&[Fx; 3]>) -> crate::burst::Hull<'_> {
        let u = self.unit;
        let o = motion::Obstacle::of_unit(u);
        let mut step_base = u.motion.ground_pos()[1];
        if !u.motion.feet.is_empty() {
            let mut min_sole: Option<Fx> = None;
            for (i, (rig, foot)) in u.motion.rigs().iter().zip(&u.motion.feet).enumerate() {
                if !u.motion.legs_lost[i] && !u.motion.legs_buckled[i] && foot.planted() {
                    if let Some(c) = foot.contact {
                        let sy = c.pos.y.add(rig.sole.min_y());
                        min_sole = Some(min_sole.map_or(sy, |m| m.min(sy)));
                    }
                }
            }
            if let Some(sy) = min_sole {
                step_base = step_base.max(sy);
            }
        }
        crate::burst::Hull {
            pos: o.pos,
            head: o.head,
            half: o.half,
            height: Fx::from_ratio(
                u.body.vol.ny as i32 * u.body.mm as i32,
                voxel::unit::WORLD_MM as i32,
            ),
            vel: was.map_or([Fx::ZERO; 3], |was| [0, 1, 2].map(|k| o.pos[k].sub(was[k]))),
            step: Fx::from_int(u.motion.step).add(step_base.sub(o.pos[1]).max(Fx::ZERO)),
            solid: Some(crate::burst::Solid(self)),
        }
    }
}
impl crate::burst::Voxels for UnitVoxels<'_> {
    fn carry_cache_key(&self) -> Option<crate::burst::HullCarryKey<'_>> {
        let unit_slot = self.unit_slot?;
        let u = self.unit;
        Some(crate::burst::HullCarryKey {
            unit_slot,
            kind_tag: u.kind as u8,
            skoba_form: u.skoba_form,
            revision: u.revision,
            turret_y: u.body.turret_y,
            root_dims: [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz],
            root_cols: &u.body.vol.cols,
            segments: &u.body.segments,
            pose: u.pose,
            turret_delta: u.turret_delta,
            turret_pitch: u.turret_pitch,
            seg_frames: &u.seg_frames,
            seg_gone: &u.seg_gone,
        })
    }
    fn evicts_under(&self) -> bool {
        self.unit.motion.rigs().is_empty()
    }
    fn may_overlap_box(&self, lo: [i32; 3], hi: [i32; 3]) -> bool {
        self.frames().overlaps_box(self.unit, lo, hi)
    }
    fn any_solid_box(&self, lo: [i32; 3], hi: [i32; 3]) -> bool {
        self.any_solid_box_capped(lo, hi, i64::MAX)
    }
    fn any_solid_box_capped(&self, lo: [i32; 3], hi: [i32; 3], cap: i64) -> bool {
        if (0..3).any(|a| lo[a] > hi[a]) {
            return false;
        }
        let frames = self.frames();
        let u = self.unit;
        let mut budget = 0i64;
        let mut scan_part = |b_lo: [i32; 3], b_hi: [i32; 3]| -> Option<bool> {
            if b_lo[0] > b_hi[0] || (0..3).any(|a| hi[a] < b_lo[a] || lo[a] > b_hi[a]) {
                return Some(false);
            }
            let p0: [i32; 3] = std::array::from_fn(|a| lo[a].max(b_lo[a]));
            let p1: [i32; 3] = std::array::from_fn(|a| hi[a].min(b_hi[a]));
            let cells = (0..3).fold(1i64, |n, a| {
                n.saturating_mul(i64::from(p1[a]) - i64::from(p0[a]) + 1)
            });
            budget = budget.saturating_add(cells);
            if budget > cap {
                return None;
            }
            Some(
                (p0[1]..=p1[1]).any(|y| {
                    (p0[2]..=p1[2]).any(|z| (p0[0]..=p1[0]).any(|x| self.solid([x, y, z])))
                }),
            )
        };
        match scan_part(frames.root_box.0, frames.root_box.1) {
            None | Some(true) => return true,
            Some(false) => {}
        }
        for (i, &(b_lo, b_hi)) in frames.boxes.iter().take(u.body.segments.len()).enumerate() {
            if u.seg_gone.get(i).copied().unwrap_or(false) {
                continue;
            }
            match scan_part(b_lo, b_hi) {
                None | Some(true) => return true,
                Some(false) => {}
            }
        }
        false
    }

    fn lowest_in(&self, x: i32, z: i32, base: i32, end: i32) -> Option<i32> {
        let (y0, y1) = self.frames().column_span(self.unit, x, z, base, end)?;
        (y0..y1).find(|&y| self.solid([x, y, z]))
    }

    fn solid(&self, p: [i32; 3]) -> bool {
        let u = self.unit;
        let known = if let Some(known) = self.known.get() {
            known
        } else {
            // Only cold queries count toward allocating the cache. Once
            // published, readers need no shared read-modify-write counter.
            let asked = self.asked.fetch_add(1, Ordering::Relaxed);
            if asked < ASKED_BEFORE_KNOWN {
                return self.frames().hit(u, p).is_some();
            }
            self.known.get_or_init(|| {
                let (lo, hi) = u.bounds();
                let size: [i64; 3] =
                    std::array::from_fn(|a| (i64::from(hi[a]) - i64::from(lo[a]) + 1).max(0));
                let pages_dims: [usize; 3] =
                    std::array::from_fn(|a| ((size[a] as usize) + 15) / 16);
                let page_count = pages_dims[0] * pages_dims[1] * pages_dims[2];
                KnownCells {
                    lo,
                    size,
                    pages_dims,
                    pages: (0..page_count).map(|_| OnceLock::new()).collect(),
                }
            })
        };
        let q: [i64; 3] = std::array::from_fn(|a| i64::from(p[a]) - i64::from(known.lo[a]));
        if (0..3).any(|a| q[a] < 0 || q[a] >= known.size[a]) {
            return false;
        }
        let px = (q[0] as usize) >> 4;
        let py = (q[1] as usize) >> 4;
        let pz = (q[2] as usize) >> 4;
        let page_idx = (py * known.pages_dims[2] + pz) * known.pages_dims[0] + px;
        let page = known.pages[page_idx]
            .get_or_init(|| Box::new(std::array::from_fn(|_| AtomicU64::new(0))));
        let local = (((q[1] as usize) & 15) << 8)
            | (((q[2] as usize) & 15) << 4)
            | ((q[0] as usize) & 15);
        let (word, shift) = (local >> 5, (local & 31) << 1);
        let cell = (page[word].load(Ordering::Relaxed) >> shift) & 3;
        if cell & 1 != 0 {
            return cell & 2 != 0;
        }
        let solid = self.frames().hit(u, p).is_some();
        page[word].fetch_or((1 | u64::from(solid) << 1) << shift, Ordering::Relaxed);
        solid
    }
}
impl RangeUnit {
    pub fn full_greben(&self) -> bool {
        self.kind == RangeUnitKind::GrebenStorage && self.body.vol.nx == 176
    }
    pub fn articulated_siege(&self) -> bool {
        self.kind == RangeUnitKind::ArtilleryTurretT3 && !self.body.segments.is_empty()
    }
    pub fn weapon_path(&self, index: usize) -> Option<&voxel::unit::WeaponPath> {
        if self.articulated_siege() {
            self.body.segments[0].body.weapon_paths().get(index)
        } else {
            self.body.weapon_paths().get(index)
        }
    }
    pub fn barrel_connected(&self, index: usize) -> bool {
        let feed = self.body.weapon_paths().get(index).is_some_and(|path| {
            self.body.barrel_connected(path, self.connectivity.reached_cols())
        });
        if !feed || !self.articulated_siege() { return feed; }
        if self.seg_gone[0] { return false; }
        let b = &self.body.segments[0].body;
        if !self.seg_removed.iter().any(|(part, _)| *part == 0) {
            return b.weapon_paths().get(index).is_some_and(|p| b.barrel_connected(p, &b.vol.cols));
        }
        let loose = self.segment_loose_mask(0);
        let reached: Vec<u64> = b.vol.cols.iter().zip(&loose.cols).map(|(w, l)| w & !l).collect();
        b.weapon_paths().get(index).is_some_and(|p| b.barrel_connected(p, &reached))
    }
    /// Physical muzzle frame: the siege head traverses, its barrel elevates.
    pub fn muzzle_frame(&self, pose: &crate::damage::Frame, delta: i32, pitch: i32) -> crate::damage::Frame {
        if !self.articulated_siege() { return self.aimed_frame(pose, delta, pitch); }
        let a = self.body.segments[0].attach;
        let parent = crate::damage::turned(pose, delta, 0);
        let frame = crate::damage::Frame {
            base: parent.world([a.at.0, a.at.1, a.at.2].map(|v| Fx::from_int(i32::from(v)))),
            centre: [a.pivot.0, a.pivot.1, a.pivot.2].map(|v| Fx::from_int(i32::from(v))),
            ..parent
        };
        crate::damage::elevated(&frame, pitch, Fx::ZERO)
    }
    pub fn new(at: [i32; 3]) -> Self {
        Self::of_kind(RangeUnitKind::Tank, at)
    }
    /// A unit as a layout places it: an enemy of a battle faces the other
    /// way. A produced unit is placed the same way (ADR-675).
    pub(crate) fn placed(kind: RangeUnitKind, allied: bool, at: [i32; 3], battle: bool) -> Self {
        Self::placed_geometry(kind, allied, at, battle, true)
    }
    pub(crate) fn placed_geometry(kind: RangeUnitKind, allied: bool, at: [i32; 3], battle: bool, full_greben: bool) -> Self {
        let mut u = Self::of_kind_geometry(kind, at, true, full_greben);
        if battle && !allied {
            u.motion.drive.head = fx::angle::FULL / 2;
            u.update_pose(u.motion.drive.head);
        }
        u
    }
    /// The layout course's speeds, steps and route tuning for this kind.
    pub(crate) fn apply_course(&mut self, c: &modding::range::RangeCourse) {
        let tracked = matches!(
            self.kind,
            RangeUnitKind::Tank
                | RangeUnitKind::LightningTank
                | RangeUnitKind::EidolonTank
                | RangeUnitKind::Crawler
                | RangeUnitKind::Artillery
                | RangeUnitKind::ArtilleryT2
        );
        self.motion.speed = motion::course_speed(self.kind,c);
        self.motion.step = if self.kind.emplacement() {
            0
        } else if self.kind == RangeUnitKind::Spider {
            motion::spider_tuning().step
        } else if tracked {
            c.step_height
        } else {
            c.walker_step_height
        };
        self.motion.arrival = c.arrival;
        self.motion.alignment = c.turn_alignment_pct;
        self.motion.replan = c.replan_ticks;
        self.motion.apply_walking_terrain(c);
    }
    pub fn of_kind(kind: RangeUnitKind, at: [i32; 3]) -> Self {
        Self::of_kind_model(kind, at, true)
    }
    fn of_kind_model(kind: RangeUnitKind, at: [i32; 3], articulated_siege: bool) -> Self {
        Self::of_kind_geometry(kind, at, articulated_siege, true)
    }
    fn of_kind_geometry(kind: RangeUnitKind, at: [i32; 3], articulated_siege: bool, full_greben: bool) -> Self {
        // Stock range bodies are immutable templates until a shot damages an
        // instance. Copy their prepared voxel data instead of redrawing the
        // same shapes for every placement and battle reset.
        static TANK: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static LIGHTNING_TANK: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static EIDOLON_TANK: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static CRAWLER: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static ARTILLERY_T2: std::sync::OnceLock<voxel::unit::UnitBody> =
            std::sync::OnceLock::new();
        static ARTILLERY_TURRET_T2: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static NUCLEAR: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static ARTILLERY_TURRET_T3: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static ARTILLERY: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static TURRET_T1: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static TURRET_T2: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static BASE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static SPIDER: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static STRIDER: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static WALKER04: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static COMMANDER: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static POWER_PLANT_T1: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static POWER_PLANT_T2: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static POWER_PLANT_T3: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static RAZLOM: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static GREBEN: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static KIL_T1: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static KIL_T2: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static KIL_T3: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static KIL_T4: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        static SKOBA: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
        let body = match kind {
            RangeUnitKind::ArtilleryTurretT3 if !articulated_siege => voxel::unit::artillery_turret_t3_legacy(),
            RangeUnitKind::Tank => TANK.get_or_init(voxel::unit::tank).clone(),
            RangeUnitKind::LightningTank => LIGHTNING_TANK
                .get_or_init(voxel::unit::lightning_tank)
                .clone(),
            RangeUnitKind::EidolonTank => {
                EIDOLON_TANK.get_or_init(voxel::unit::eidolon_tank).clone()
            }
            RangeUnitKind::Crawler => CRAWLER.get_or_init(voxel::unit::crawler).clone(),
            RangeUnitKind::Artillery => ARTILLERY.get_or_init(voxel::unit::artillery).clone(),
            RangeUnitKind::ArtilleryT2 => {
                ARTILLERY_T2.get_or_init(voxel::unit::artillery_t2).clone()
            }
            RangeUnitKind::ArtilleryTurretT2 => ARTILLERY_TURRET_T2
                .get_or_init(voxel::unit::artillery_turret_t2)
                .clone(),
            RangeUnitKind::ArtilleryTurretT3 => ARTILLERY_TURRET_T3
                .get_or_init(voxel::unit::artillery_turret_t3)
                .clone(),
            RangeUnitKind::NuclearSilo => NUCLEAR.get_or_init(voxel::unit::nuclear_silo).clone(),
            RangeUnitKind::TurretT1 => TURRET_T1.get_or_init(voxel::unit::turret_t1).clone(),
            RangeUnitKind::TurretT2 => TURRET_T2.get_or_init(voxel::unit::turret_t2).clone(),
            RangeUnitKind::Base => BASE.get_or_init(voxel::unit::command_base).clone(),
            RangeUnitKind::Strider => STRIDER.get_or_init(voxel::unit::strider).clone(),
            RangeUnitKind::Spider => SPIDER.get_or_init(voxel::unit::spider).clone(),
            RangeUnitKind::Walker04 => WALKER04.get_or_init(voxel::unit::walker04).clone(),
            RangeUnitKind::RazlomT3 => RAZLOM.get_or_init(voxel::unit::razlom_t3).clone(),
            RangeUnitKind::GrebenStorage if !full_greben => voxel::unit::greben_storage_legacy(),
            RangeUnitKind::GrebenStorage => GREBEN.get_or_init(voxel::unit::greben_storage).clone(),
            RangeUnitKind::KilFactoryT1 => {
                KIL_T1.get_or_init(|| voxel::unit::kil_factory(1)).clone()
            }
            RangeUnitKind::KilFactoryT2 => {
                KIL_T2.get_or_init(|| voxel::unit::kil_factory(2)).clone()
            }
            RangeUnitKind::KilFactoryT3 => {
                KIL_T3.get_or_init(|| voxel::unit::kil_factory(3)).clone()
            }
            RangeUnitKind::KilFactoryT4 => {
                KIL_T4.get_or_init(|| voxel::unit::kil_factory(4)).clone()
            }
            RangeUnitKind::SkobaDrone => SKOBA.get_or_init(voxel::unit::skoba).clone(),
            RangeUnitKind::Commander => COMMANDER.get_or_init(voxel::unit::commander).clone(),
            RangeUnitKind::PowerPlantT1 => POWER_PLANT_T1.get_or_init(voxel::unit::power_plant_t1).clone(),
            RangeUnitKind::PowerPlantT2 => POWER_PLANT_T2.get_or_init(voxel::unit::power_plant_t2).clone(),
            RangeUnitKind::PowerPlantT3 => POWER_PLANT_T3.get_or_init(voxel::unit::power_plant_t3).clone(),
        };
        Self::with_body(kind, at, body)
    }
    fn legacy_commander_at(at: [i32; 3]) -> Self {
        static LEGACY: OnceLock<UnitBody> = OnceLock::new();
        let body = LEGACY.get_or_init(voxel::unit::commander_legacy).clone();
        let mut unit = Self::with_body(RangeUnitKind::Commander, at, body);
        unit.legacy_commander = true;
        unit
    }
    fn with_body(kind: RangeUnitKind, at: [i32; 3], mut body: UnitBody) -> Self {
        static ARMOUR: OnceLock<modding::unit_armour::Armour> = OnceLock::new();
        let grade = ARMOUR
            .get_or_init(|| {
                modding::unit_armour::Armour::from_ron(include_str!(
                    "../../../data/unit-armour.ron"
                ))
                .expect("unit armour grades")
            })
            .grade(kind);
        body.ablation_milli = grade.ablation_milli;
        body.fracture_milli = grade.fracture_milli;
        for segment in &mut body.segments {
            segment.body.ablation_milli = grade.ablation_milli;
            segment.body.fracture_milli = grade.fracture_milli;
        }
        let mut connectivity = CoreBufs::new();
        let integrity_model = crate::integrity::Model::new(&body);
        let (status, integrity) = integrity_model.evaluate(&body, &mut connectivity);
        let motion = Motion::new(at, kind, &body);
        let pose = motion.frame(&body);
        let original_shape = crate::burst::chunk::Shape::from_body(&body);
        let seg_frames =
            crate::damage::segment_frames(&pose, &body, motion.drive.head, motion.drive.head);
        let seg_mounts = mounts_of(&body);
        let seg_gone = vec![false; body.segments.len()];
        let seg_sections = (0..body.segments.len()).map(|_| None).collect();
        let mut unit = Self {
            motion,
            pose,
            turret_delta: 0,
            turret_pitch: 0,
            kind,
            authored_fuel: None,
            authored_template: None,
            body,
            at,
            removed: Vec::new(),
            absorbed: 0,
            last_push: None,
            detached: 0,
            dents: BTreeMap::new(),
            revision: 0,
            geom_rev: 0,
            status,
            mobility: crate::mobility::Mobility::intact(status.engine)
                .with_traction(integrity.drive),
            integrity,
            original_shape,
            integrity_model,
            connectivity,
            section: None,
            seg_frames,
            arm_targets: None,
            skoba_form: 0,
            legacy_commander: false,
            seg_removed: Vec::new(),
            seg_dents: BTreeMap::new(),
            seg_detached: 0,
            seg_gone,
            seg_shed: Vec::new(),
            seg_sections,
            seg_mounts,
            wreck_top_memo: WreckTopMemo::default(),
        };
        if matches!(kind, RangeUnitKind::Walker04 | RangeUnitKind::Commander) {
            unit.aim_walker_arms(0);
        }
        if !unit.motion.rigs().is_empty() {
            unit.update_pose(0);
        }
        unit
    }
    fn refresh_damage(&mut self, id: usize) {
        self.update_response();
        for (li, severed) in self
            .integrity_model
            .severed_legs(&self.body)
            .into_iter()
            .enumerate()
        {
            if severed {
                self.shed(self.body.legs[li].thigh as usize);
            }
        }
        // A leg that lost more than the buckling share of its links folds
        // and stays folded (ADR-281).
        for (li, buckled) in self
            .integrity_model
            .buckled(&self.body)
            .into_iter()
            .enumerate()
        {
            if buckled {
                if let Some(flag) = self.motion.legs_buckled.get_mut(li) {
                    *flag = true;
                }
            }
        }
        // A dead body's legs carry nothing: they all fold, and the hull
        // comes down on them (ADR-304). Drop any in-flight navigation searches
        // immediately so corpses never consume route-planning budgets.
        if !self.status.alive {
            self.motion.legs_buckled.fill(true);
            self.motion.clear_dead_navigation();
            self.motion.hull.vy = self.motion.hull.vy.min(Fx::ZERO);
        }
        // A segment whose mount in the root is gone leaves whole, and
        // everything hanging from it goes with it (ADR-278).
        for i in 0..self.body.segments.len() {
            if self.seg_gone[i]
                || self.seg_mounts[i].is_empty()
                || self.seg_mounts[i].iter().any(|m| {
                    let word = (usize::from(m[2]) * usize::from(self.body.vol.ny)
                        + usize::from(m[1]))
                        * usize::from(self.body.vol.words)
                        + usize::from(m[0]) / 64;
                    self.connectivity.reached_cols()[word] & (1u64 << (m[0] % 64)) != 0
                })
            {
                continue;
            }
            self.shed(i);
        }
        if self.status.detached > 0 && self.section.is_none() {
            let mut mask = self.body.vol.clone();
            for (w, r) in mask.cols.iter_mut().zip(self.connectivity.reached_cols()) {
                *w &= !r;
            }
            self.section = Some(crate::damage::SectionJob::new(id as u32, 0, mask));
        }
        self.refresh_segment_sections(id);
    }
    fn update_response(&mut self) {
        (self.status, self.integrity) = self
            .integrity_model
            .evaluate(&self.body, &mut self.connectivity);
        if self.articulated_siege() && !self.barrel_connected(0) { self.status.weapon = false; }
        let engine = if self.status.alive && self.status.engine {
            self.integrity.engine
        } else {
            Fx::ZERO
        };
        self.mobility = crate::mobility::Mobility::from_shapes(
            &self.original_shape,
            &crate::burst::chunk::Shape::from_body(&self.body),
            [self.body.vol.nx, self.body.vol.ny, self.body.vol.nz],
            engine,
        )
        .with_traction(self.integrity.drive);
    }
    /// Mark a segment as detached, with its descendants and, for a leg
    /// part, the rest of the leg: the links are mounted on the root
    /// separately and only the kinematic description ties them. Debris
    /// takes them when the pool has room.
    fn shed(&mut self, seg: usize) {
        let mut stack = vec![seg];
        while let Some(i) = stack.pop() {
            if self.seg_gone[i] {
                continue;
            }
            self.seg_gone[i] = true;
            self.seg_shed.push(i as u8);
            if self.kind == RangeUnitKind::Walker04 && (26..30).contains(&i) {
                stack.push(10 + (i - 26) * 4);
            }
            for (j, other) in self.body.segments.iter().enumerate() {
                if other.attach.parent as usize == i + 1 && !self.seg_gone[j] {
                    stack.push(j);
                }
            }
            for (li, leg) in self.body.legs.iter().enumerate() {
                let parts = [
                    Some(leg.thigh),
                    Some(leg.shin),
                    leg.knee_ball,
                    leg.ankle_ball,
                    leg.foot,
                ];
                if parts.contains(&Some(i as u8)) {
                    // The leg is gone: it neither steps nor carries (ADR-280).
                    if let Some(lost) = self.motion.legs_lost.get_mut(li) {
                        *lost = true;
                    }
                    for part in parts.into_iter().flatten() {
                        if !self.seg_gone[part as usize] {
                            stack.push(part as usize);
                        }
                    }
                }
            }
        }
    }
    pub fn update_pose(&mut self, turret_yaw: i32) {
        self.turret_delta = fx::angle::diff(turret_yaw, self.motion.drive.head);
        self.at = self.motion.pos.map(|v| v.to_int_trunc());
        self.pose = self.motion.frame(&self.body);
        self.seg_frames = crate::damage::segment_frames(
            &self.pose,
            &self.body,
            turret_yaw,
            self.motion.drive.head,
        );
        // Legs stand where their feet are, not where the template rests
        // them (ADR-279).
        for (rig, foot) in self.motion.rigs().iter().zip(&self.motion.feet) {
            if let Some(c) = &foot.contact {
                crate::gait::leg_frames(rig, &self.pose, c, &mut self.seg_frames);
            }
        }
        self.aim_walker_arms(turret_yaw);
        if self.articulated_siege() {
            self.seg_frames[0] = self.muzzle_frame(&self.pose, self.turret_delta, self.turret_pitch);
        }
    }
    pub fn set_arm_targets(&mut self, mut targets: [[i32; 3]; 4], turret_yaw: i32) {
        if self.kind == RangeUnitKind::Commander {
            let active = targets[2][0].clamp(0, 1) as usize;
            let rest = self.commander_rest_targets(turret_yaw);
            for arm in 0..2 {
                if arm != active { targets[arm] = rest[arm]; }
                let prior = self.arm_targets.map_or(rest[arm], |old| old[arm]);
                for axis in 0..3 {
                    let delta = i64::from(targets[arm][axis]) - i64::from(prior[axis]);
                    let rig = commander::tuning();
                    let step = (delta / i64::from(rig.settle_ticks))
                        .clamp(-i64::from(rig.target_step_cm), i64::from(rig.target_step_cm));
                    targets[arm][axis] = (i64::from(prior[axis]) + if step == 0 { delta.signum() } else { step }) as i32;
                }
                targets[arm] = self.commander_limit_slew(arm, prior, targets[arm], turret_yaw);
            }
        } else if self.kind == RangeUnitKind::Walker04 {
            for arm in 0..4 {
                let prior = self.arm_targets.map(|old| old[arm]).unwrap_or_else(|| {
                    let tip = &self.seg_frames[13 + arm * 4];
                    let p = tip.world([Fx::from_int(i32::from(self.body.segments[13 + arm * 4].body.vol.nx)), tip.centre[1], tip.centre[2]])
                        .add(tip.x.scale(Fx::from_int(300)));
                    [p.x.to_int_trunc(), p.y.to_int_trunc(), p.z.to_int_trunc()]
                });
                targets[arm] = self.walker_servo_target(arm, prior, targets[arm]);
            }
        }
        self.arm_targets = Some(targets);
        self.update_pose(turret_yaw);
    }
    /// Turn the planted chassis toward a working target with normal angular
    /// acceleration. A moving unit keeps its navigation heading.
    pub(super) fn commander_face(&mut self, target: [i32; 3]) -> bool {
        if self.kind != RangeUnitKind::Commander { return true; }
        let pos = self.motion.pos.map(Fx::to_int_trunc);
        let dx = target[0] - pos[0];
        let dz = target[2] - pos[2];
        if dx == 0 && dz == 0 { return true; }
        let desired = fx::angle::atan2(Fx::from_int(dz).raw(), Fx::from_int(dx).raw());
        // Leave room for the lateral offset between the shoulder and the
        // chassis centre when working on a nearby target.
        let limit = fx::angle::FULL * 20 / 360;
        if fx::angle::diff(desired, self.motion.drive.head).abs() > limit
            && self.motion.destination.is_none() && self.motion.drive.vel.abs() < Fx::from_ratio(1, 10)
        {
            let mut limits = crate::drive::Limits::of(&self.motion.chassis, crate::TICKS_PER_SECOND);
            // The ordinary idle motion phase damps yaw between work ticks;
            // compensate for it while retaining bounded angular acceleration.
            limits.turn_acc = limits.turn_acc.mul(Fx::from_int(8));
            let (next, _) = crate::drive::advance(self.motion.drive, desired, Fx::ZERO, &limits, Fx::ONE, Fx::from_ratio(1, crate::TICKS_PER_SECOND));
            self.motion.drive = next;
        }
        fx::angle::diff(desired, self.motion.drive.head).abs() <= limit
    }
    pub(super) fn relax_commander_arms(&mut self, turret_yaw: i32) {
        if self.kind != RangeUnitKind::Commander || self.arm_targets.is_none() { return; }
        let rest = self.commander_rest_targets(turret_yaw);
        let active = self.arm_targets.unwrap()[2];
        self.set_arm_targets([rest[0], rest[1], active, [0, 0, 0]], turret_yaw);
    }
    /// Where a world point lands on this body: `0` the root, `i + 1` the
    /// segment `i`, with the cell there. Segments are tested in the given
    /// rest-pose frames.
    pub fn hit_at(
        &self,
        p: [i32; 3],
        pose: &crate::damage::Frame,
        segs: &[crate::damage::Frame],
    ) -> Option<(usize, [usize; 3])> {
        self.hit_with_turret(p, pose, segs, self.turret_delta, self.turret_pitch)
    }
    fn hit_with_turret(
        &self,
        p: [i32; 3],
        pose: &crate::damage::Frame,
        segs: &[crate::damage::Frame],
        delta: i32,
        pitch: i32,
    ) -> Option<(usize, [usize; 3])> {
        if let Some(c) = self.root_local(p, pose, delta, pitch) {
            if self.body.vol.get(c[0], c[1], c[2]) {
                return Some((0, c));
            }
        }
        self.segment_hit(p, segs)
    }
    fn segment_hit(
        &self,
        p: [i32; 3],
        segs: &[crate::damage::Frame],
    ) -> Option<(usize, [usize; 3])> {
        for (i, (seg, f)) in self.body.segments.iter().zip(segs).enumerate() {
            if self.seg_gone.get(i).copied().unwrap_or(false) {
                continue;
            }
            if let Some(c) = local_in(&seg.body, p, f) {
                if seg.body.vol.get(c[0], c[1], c[2]) {
                    return Some((i + 1, c));
                }
            }
        }
        None
    }
    /// The body part under a world point in the current pose.
    pub fn hit(&self, p: [i32; 3]) -> Option<(usize, [usize; 3])> {
        if let Some(c) = self.local(p) {
            if self.body.vol.get(c[0], c[1], c[2]) {
                return Some((0, c));
            }
        }
        self.segment_hit(p, &self.seg_frames)
    }
    pub fn seg_dent(&self, seg: usize, cell: [usize; 3]) -> u32 {
        self.seg_dents
            .get(&(seg as u8, cell.map(|v| v as u8)))
            .copied()
            .unwrap_or(0)
    }
    pub fn segment_dents(&self) -> &BTreeMap<(u8, [u8; 3]), u32> {
        &self.seg_dents
    }
    pub fn segment_shed_pending(&self) -> &[u8] {
        &self.seg_shed
    }
    pub fn segment_mounts(&self, seg: usize) -> &[[u8; 3]] {
        &self.seg_mounts[seg]
    }
    pub fn world_pos(&self, p: [usize; 3]) -> [i32; 3] {
        let v = self
            .root_frame(p[1])
            .world(p.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
        [v.x, v.y, v.z].map(|v| v.to_int_trunc())
    }
    pub fn root_frame(&self, y: usize) -> crate::damage::Frame {
        if y >= usize::from(self.body.turret_y) {
            self.aimed_frame(&self.pose, self.turret_delta, self.turret_pitch)
        } else {
            self.pose
        }
    }
    pub fn aimed_frame(
        &self,
        pose: &crate::damage::Frame,
        delta: i32,
        pitch: i32,
    ) -> crate::damage::Frame {
        if self.articulated_siege() { return crate::damage::turned(pose, delta, 0); }
        crate::damage::elevated(
            &crate::damage::turned(pose, delta, 0),
            pitch,
            Fx::from_int(i32::from(self.body.turret_y)),
        )
    }
    fn root_local(
        &self,
        p: [i32; 3],
        pose: &crate::damage::Frame,
        delta: i32,
        pitch: i32,
    ) -> Option<[usize; 3]> {
        if delta == 0 && pitch == 0 {
            return local_in(&self.body, p, pose);
        }
        if let Some(c) = local_in(&self.body, p, pose) {
            if c[1] < usize::from(self.body.turret_y) {
                return Some(c);
            }
        }
        local_in(&self.body, p, &self.aimed_frame(pose, delta, pitch))
            .filter(|c| c[1] >= usize::from(self.body.turret_y))
    }
    pub fn local_at(&self, p: [i32; 3], pose: &crate::damage::Frame) -> Option<[usize; 3]> {
        self.root_local(p, pose, self.turret_delta, self.turret_pitch)
    }
    pub fn local(&self, p: [i32; 3]) -> Option<[usize; 3]> {
        self.local_at(p, &self.pose)
    }
    pub fn solid(&self, p: [i32; 3]) -> bool {
        self.hit(p).is_some()
    }
    /// The world box every cell of the body and of its segments lies in,
    /// a unit of margin around it (ADR-296): a point outside it hits
    /// nothing, and the pose-mapped lookups need not be asked.
    pub fn bounds(&self) -> ([i32; 3], [i32; 3]) {
        self.bounds_for(Some(&self.pose), &self.seg_frames)
    }
    /// An enclosing box in the supplied frames, including a burst's frozen
    /// poses. Current motion must never move that burst's broad phase.
    fn bounds_for(
        &self,
        pose: Option<&crate::damage::Frame>,
        segments: &[crate::damage::Frame],
    ) -> ([i32; 3], [i32; 3]) {
        self.bounds_aimed(pose, segments, self.turret_delta, self.turret_pitch)
    }
    fn bounds_aimed(
        &self,
        pose: Option<&crate::damage::Frame>,
        segments: &[crate::damage::Frame],
        delta: i32,
        pitch: i32,
    ) -> ([i32; 3], [i32; 3]) {
        let mut lo = [i32::MAX; 3];
        let mut hi = [i32::MIN; 3];
        let mut take = |v: phys::V3| {
            let p = [v.x, v.y, v.z].map(|c| c.to_int_trunc());
            for a in 0..3 {
                lo[a] = lo[a].min(p[a] - 1);
                hi[a] = hi[a].max(p[a] + 1);
            }
        };
        let corners = |n: [i32; 3]| {
            (0..8).map(move |k| {
                [
                    if k & 1 != 0 { n[0] } else { 0 },
                    if k & 2 != 0 { n[1] } else { 0 },
                    if k & 4 != 0 { n[2] } else { 0 },
                ]
            })
        };
        let size = |b: &UnitBody| {
            [
                i32::from(b.vol.nx),
                i32::from(b.vol.ny),
                i32::from(b.vol.nz),
            ]
        };
        if let Some(pose) = pose {
            let aimed=(delta != 0 || pitch != 0).then(||self.aimed_frame(pose,delta,pitch));
            for l in corners(size(&self.body)) {
                take(pose.world(l.map(Fx::from_int)));
                if let Some(aimed)=aimed {
                    take(aimed.world(l.map(Fx::from_int)));
                }
            }
        } else {
            let o = self.world_pos([0; 3]);
            let n = size(&self.body);
            take(phys::V3::new(
                Fx::from_int(o[0]),
                Fx::from_int(o[1]),
                Fx::from_int(o[2]),
            ));
            take(phys::V3::new(
                Fx::from_int(o[0] + n[0]),
                Fx::from_int(o[1] + n[1]),
                Fx::from_int(o[2] + n[2]),
            ));
        }
        for (seg, frame) in self.body.segments.iter().zip(segments) {
            for l in corners(size(&seg.body)) {
                take(frame.world(l.map(Fx::from_int)));
            }
        }
        (lo, hi)
    }
    pub fn resistance(&self, p: [i32; 3], c: &ExplosionConfig) -> u32 {
        self.hit_resistance(self.hit(p), c)
    }
    fn hit_resistance(&self, hit: Option<(usize, [usize; 3])>, c: &ExplosionConfig) -> u32 {
        match hit {
            Some((0, cell)) => unit_work(&self.body, cell, c)
                .saturating_sub(self.dents.get(&cell.map(|v| v as u8)).copied().unwrap_or(0)),
            Some((part, cell)) => unit_work(&self.body.segments[part - 1].body, cell, c)
                .saturating_sub(self.seg_dent(part - 1, cell)),
            None => 0,
        }
    }
    #[cfg(test)]
    fn receive(&mut self, p: [i32; 3], pressure: u32, c: &ExplosionConfig) {
        let Some(cell) = self.local(p) else {
            return;
        };
        self.receive_cell(cell, pressure, c);
    }
    fn receive_cell(&mut self, cell: [usize; 3], pressure: u32, c: &ExplosionConfig) {
        let [x, y, z] = cell;
        if !self.body.vol.get(x, y, z) {
            return;
        }
        let key = cell.map(|v| v as u8);
        let need = unit_work(&self.body, cell, c)
            .saturating_sub(self.dents.get(&key).copied().unwrap_or(0));
        if pressure == 0 {
            return;
        }
        if pressure >= need {
            if self.body.remove(x, y, z) {
                self.removed.push(key);
                self.dents.remove(&key);
                self.revision += 1;
            }
        } else {
            let cell = key;
            *self.dents.entry(cell).or_default() += pressure;
            self.revision += 1;
        }
    }
    fn receive_seg_cell(
        &mut self,
        seg: usize,
        cell: [usize; 3],
        pressure: u32,
        c: &ExplosionConfig,
    ) {
        let [x, y, z] = cell;
        let key = (seg as u8, cell.map(|v| v as u8));
        let body = &mut self.body.segments[seg].body;
        if pressure == 0 || !body.vol.get(x, y, z) {
            return;
        }
        let need =
            unit_work(body, cell, c).saturating_sub(self.seg_dents.get(&key).copied().unwrap_or(0));
        if pressure >= need {
            if body.remove(x, y, z) {
                self.seg_removed.push(key);
                self.seg_dents.remove(&key);
                self.revision += 1;
            }
        } else {
            *self.seg_dents.entry(key).or_default() += pressure;
            self.revision += 1;
        }
    }
    /// Explicit matter sink for this anti-matter weapon, never particle count.
    pub fn annihilated_mm3(&self) -> u64 {
        (self.removed.len() - self.detached) as u64 * u64::from(self.body.mm).pow(3)
    }
}

pub fn unit_work(body: &UnitBody, p: [usize; 3], c: &ExplosionConfig) -> u32 {
    role_work(body, body.part_at(p[0], p[1], p[2]) as usize, c)
}
fn role_work(body: &UnitBody, role: usize, c: &ExplosionConfig) -> u32 {
    // Strategic crater-forming warheads saturate the benefit of extra
    // composite reinforcement. Ordinary blast and energy weapons still
    // encounter the full grade; the original T1/T2/T3 nuclear resistance
    // remains unchanged, including the spider's reactor and weapon.
    let ablation = if c.soil_crater.is_some() {
        body.ablation_milli[role].min([2000, 1500, 1500, 2000, 1500][role])
    } else {
        body.ablation_milli[role]
    };
    (u64::from(c.unit_ablation_resistance)
        * u64::from(c.unit_role_resistance_milli[role])
        * u64::from(ablation)
        / 1_000_000)
        .clamp(1, 1_000_000) as u32
}
fn maximum_unit_work(body: &UnitBody, c: &ExplosionConfig) -> u32 {
    (0..5).map(|role| role_work(body, role, c)).max().unwrap()
}

pub type SurfaceWork = BTreeMap<[i32; 3], u32>;
#[cfg(test)]
#[path = "range_armour_tests.rs"]
mod armour_tests;
#[cfg(test)]
#[path = "range_wave_damage_tests.rs"]
mod wave_damage_tests;
pub fn material_work(m: u16, c: &ExplosionConfig) -> u32 {
    if let Some(work) = c
        .material_resistance
        .as_ref()
        .and_then(|work| work.get(usize::from(m)))
    {
        return *work;
    }
    match m {
        0 => 0,
        1 | 4 | 5 | 7 | 8 | 10 => c.soil_resistance,
        2 | 6 => c.concrete_resistance,
        _ => c.steel_resistance,
    }
}

/// The pristine ground excludes hulls and buildings. A buried impact begins
/// at its own depth, allowing successive hits to excavate further. Generator
/// metadata is immutable for the life of a wave and needs no snapshot bytes.
fn soil_reference(w: &World, at: [i32; 3]) -> i32 {
    if at[0] < 0 || at[2] < 0 {
        return at[1];
    }
    w.soil_height(at[0] as u32, at[2] as u32)
        .map_or(at[1], |y| at[1].min(y as i32))
}

/// Confinement grows with depth below this impact, rather than reducing
/// hull damage or widening the pressure grid. Constant work per contact.
fn terrain_work(m: u16, y: i32, impact_y: i32, c: &ExplosionConfig) -> u32 {
    let base = material_work(m, c);
    if c.soil_depth_cost == 0 || !matches!(m, 1 | 7 | 8) {
        return base;
    }
    let depth = (i64::from(impact_y) - i64::from(y)).max(0) as u64;
    (u64::from(base) + depth * u64::from(c.soil_depth_cost)).min(1_000_000) as u32
}

fn soil_confinement(y: i32, plane: i32, c: &ExplosionConfig) -> u32 {
    terrain_work(1, y, plane, c).saturating_sub(material_work(1, c))
}

/// Strategic soil uses square terraces, without widening the air-blast grid.
/// Authored geometric spread compensates the existing pressure attenuation.
/// Terrace width and layer depth never change the world's voxel size.
#[cfg(test)]
fn soil_lateral_work(q: [i32; 3], crater: Option<[i32; 3]>, c: &ExplosionConfig) -> u32 {
    let Some(at) = crater.filter(|_| c.soil_depth_cost != 0) else {
        return 0;
    };
    nuclear_soil_column(q, at, c).0
}

/// Lateral resistance and vertical work per unit depth, shared by every
/// voxel in a horizontal terrace. Use the cheap u64 path at gameplay scales;
/// extreme modded coordinates retain a saturating, overflow-safe fallback.
fn nuclear_soil_column(q: [i32; 3], at: [i32; 3], c: &ExplosionConfig) -> (u32, u32, u32, u32) {
    let dx = (i64::from(q[0]) - i64::from(at[0])).unsigned_abs();
    let dz = (i64::from(q[2]) - i64::from(at[2])).unsigned_abs();
    let Some(shape) = c.soil_crater else {
        let depth = u128::from(c.soil_depth_cost);
        let work = (u128::from(dx).pow(2) + u128::from(dz).pow(2))
            .saturating_mul(depth)
            .saturating_mul(depth);
        return (
            (work / u128::from(c.energy.max(1))).min(u128::from(u32::MAX)) as u32,
            c.soil_depth_cost,
            u32::MAX,
            1,
        );
    };
    let radius = dx.max(dz);
    let step = u64::from(shape.step);
    let ring = radius / step;
    let reach = ring * step;
    let scaled = u128::from(reach) * u128::from(c.soil_depth_cost);
    let divisor = u64::from(c.energy.max(1)) * u64::from(shape.spread).pow(2);
    let lateral = u64::try_from(scaled)
        .ok()
        .and_then(|v| v.checked_mul(v))
        .map_or_else(
            || (scaled * scaled / u128::from(divisor)).min(u128::from(u32::MAX)) as u32,
            |v| (v / divisor).min(u64::from(u32::MAX)) as u32,
        );
    // Keep the deep core, with shallow outer shelves. Widening a deep bowl
    // everywhere would multiply excavated volume and world edits by ~36.
    let vertical = u64::from(c.soil_depth_cost)
        .saturating_mul(1 + reach / u64::from(shape.taper_units))
        .min(u64::from(u32::MAX)) as u32;
    (
        lateral,
        vertical,
        if radius < u64::from(shape.deep_half_width) {
            u32::MAX
        } else if radius < u64::from(shape.middle_half_width) {
            shape.middle_depth
        } else {
            shape.outer_depth
        },
        shape.layer,
    )
}

fn nuclear_column_load(column: (u32, u32, u32, u32), y: i32, plane: i32) -> u32 {
    let depth = (i64::from(plane) - i64::from(y)).max(0) as u64;
    // Price the bottom of the authored layer: remove complete cubical
    // shelves, rather than millions of individually dented boundary voxels.
    if column.2 != u32::MAX && depth >= u64::from(column.2) {
        return u32::MAX;
    }
    let layer = u64::from(column.3);
    let bottom = depth / layer * layer + layer - 1;
    (u64::from(column.0) + bottom.saturating_mul(u64::from(column.1))).min(u64::from(u32::MAX))
        as u32
}

fn soil_load(q: [i32; 3], plane: i32, crater: Option<[i32; 3]>, c: &ExplosionConfig) -> u32 {
    match crater.filter(|_| c.soil_depth_cost != 0) {
        Some(at) if c.soil_crater.is_some() => {
            nuclear_column_load(nuclear_soil_column(q, at, c), q[1], plane)
        }
        Some(at) => {
            soil_confinement(q[1], plane, c).saturating_add(nuclear_soil_column(q, at, c).0)
        }
        None => soil_confinement(q[1], plane, c),
    }
}

fn soil_contact_pressure(
    pressure: u32,
    load: u32,
    mat: u16,
    nuclear: bool,
    c: &ExplosionConfig,
) -> u32 {
    let remaining = pressure.saturating_sub(load);
    if nuclear
        && c.soil_depth_cost != 0
        && c.soil_crater.is_some()
        && remaining < material_work(mat, c)
    {
        0
    } else {
        remaining
    }
}

/// Minimum confinement anywhere in a pressure cell, including its air part.
fn soil_box_confinement(
    p: [i32; 3],
    edge: i32,
    plane: i32,
    crater: Option<[i32; 3]>,
    c: &ExplosionConfig,
) -> u32 {
    let mut q = p;
    q[1] += edge - 1;
    if let Some(at) = crater {
        for a in [0, 2] {
            q[a] = at[a].clamp(p[a], p[a] + edge - 1);
        }
    }
    let load = soil_load(q, plane, crater, c);
    if crater.is_some() && c.soil_crater.is_some() && c.soil_depth_cost != 0 {
        let work = [1, 7, 8]
            .map(|m| material_work(m, c))
            .into_iter()
            .min()
            .unwrap();
        load.saturating_add(work.saturating_sub(1))
    } else {
        load
    }
}

/// Even the nearest soil cannot receive work beyond the confinement load.
/// No dents or fracture claims are produced by any voxel of this cell.
fn silent_soil(c: &ExplosionConfig, pressure: u32, mats: &[u16], top: i32, plane: i32) -> bool {
    c.soil_depth_cost != 0
        && pressure <= soil_confinement(top, plane, c)
        && !mats.is_empty()
        && mats.iter().all(|m| matches!(m, 1 | 7 | 8))
}

#[path = "range_foundation.rs"]
mod foundation;
#[path = "range_kinetic.rs"]
mod kinetic;
#[path = "range_index.rs"]
mod range_index;

#[cfg(test)]
#[path = "range_terrain_column_tests.rs"]
mod terrain_column_tests;

#[cfg(test)]
#[path = "range_basalt_rift_tests.rs"]
mod basalt_rift_tests;

pub struct RangeTerrain {
    index: range_index::Index,
    extended: bool,
    layout: Option<RangeLayout>,
    tree_cache: Option<TreeCache>,
}

struct TreeCache {
    width: usize,
    cells: Vec<Option<(u32, u32, u32, u32)>>,
}
/// The range as it was before it could be bigger: everything inside this
/// square keeps exactly the relief it had (ADR-320).
const STOCK_SIDE: i32 = 640;

/// Relief beyond the stock range, so that a bigger map is not a plain
/// (P-34). A hill sits in each cell of a lattice, placed, sized and
/// raised by the cell's own number, and fades to nothing at its own
/// radius like the hills of the stock range do. A hill whose reach could
/// touch the stock square is not raised at all, so the range as it was
/// is untouched to the voxel.
fn far_ridge(x: u32, z: u32) -> u32 {
    const CELL: i32 = 320;
    let mut ridge = 0;
    let (xi, zi) = (x as i32, z as i32);
    let (gx, gz) = (xi / CELL, zi / CELL);
    let (ux, uz) = (xi - gx * CELL, zi - gz * CELL);
    // Hill radius is at most 191, so strict d^2 < r^2 requires |dx|, |dz| <= 190.
    let ox_lo = if ux < 190 && gx > 0 { -1 } else { 0 };
    let ox_hi = if ux >= CELL - 190 { 1 } else { 0 };
    let oz_lo = if uz < 190 && gz > 0 { -1 } else { 0 };
    let oz_hi = if uz >= CELL - 190 { 1 } else { 0 };
    for ox in ox_lo..=ox_hi {
        for oz in oz_lo..=oz_hi {
            let (cx, cz) = (gx + ox, gz + oz);
            let seed =
                (cx as u32).wrapping_mul(2_654_435_761) ^ ((cz as u32).wrapping_mul(2_246_822_519));
            if seed.is_multiple_of(5) {
                continue;
            }
            let radius = 96 + (seed >> 3) as i32 % 96;
            let hx = cx * CELL + (seed >> 11) as i32 % CELL;
            let hz = cz * CELL + (seed >> 19) as i32 % CELL;
            if hx - radius < STOCK_SIDE && hz - radius < STOCK_SIDE {
                continue;
            }
            let (dx, dz) = (xi - hx, zi - hz);
            let r2 = radius * radius;
            let d2 = dx * dx + dz * dz;
            if d2 < r2 {
                let height = 10 + (seed >> 27) as i32 % 22;
                ridge = ridge.max(((r2 - d2) * height / r2) as u32);
            }
        }
    }
    ridge
}

/// A flat firing lane surrounded by terraced woodland. Integer-only world data.
pub fn range_height(x: u32, z: u32) -> u32 {
    let mut ridge = 0;
    if x < 452 && z < 536 {
        for (cx, cz, radius, height) in [
            (65, 65, 108, 25),
            (181, 36, 112, 32),
            (322, 100, 111, 29),
            (363, 319, 89, 18),
        ] {
            let dx = x as i32 - cx;
            let dz = z as i32 - (cz + 128);
            let r2 = radius * radius;
            let d2 = dx * dx + dz * dz;
            if d2 < r2 {
                ridge = ridge.max(((r2 - d2) * height / r2) as u32);
            }
        }
        // Blend the wooded hills into the level range without a straight escarpment.
        ridge = ridge * (302u32.saturating_sub(z) + x.saturating_sub(285)).min(48) / 48;
    }
    ridge = ridge.max(far_ridge(x, z));
    let relief = if ridge > 0 {
        let a = (x / 48).wrapping_mul(17) ^ (z / 48).wrapping_mul(31);
        let b = (x / 48 + 1).wrapping_mul(17) ^ (z / 48).wrapping_mul(31);
        let c = (x / 48).wrapping_mul(17) ^ (z / 48 + 1).wrapping_mul(31);
        let d = (x / 48 + 1).wrapping_mul(17) ^ (z / 48 + 1).wrapping_mul(31);
        let u = x % 48;
        let v = z % 48;
        ((a % 7 * (48 - u) + b % 7 * u) * (48 - v) + (c % 7 * (48 - u) + d % 7 * u) * v) / (48 * 48)
    } else {
        0
    };
    FLOOR as u32 + ridge + relief
}
/// Break the flat test pads into broad, irregular earth/grass patches while
/// retaining a clear stone strip wherever a road crosses them.
fn range_pad_surface(x: u32, z: u32, road: bool) -> u16 {
    if road {
        return 6;
    }
    const CELL: u32 = 80;
    let (gx, gz, u, v) = (x / CELL, z / CELL, x % CELL, z % CELL);
    let sample = |a: u32, b: u32| {
        let n = a.wrapping_mul(73_856_093) ^ b.wrapping_mul(19_349_663);
        (n ^ n >> 11 ^ n >> 21) & 255
    };
    let blend = sample(gx, gz) * (CELL - u) * (CELL - v)
        + sample(gx + 1, gz) * u * (CELL - v)
        + sample(gx, gz + 1) * (CELL - u) * v
        + sample(gx + 1, gz + 1) * u * v;
    let fine = (x / 20).wrapping_mul(83_492_791) ^ (z / 20).wrapping_mul(53_422_681);
    if blend / (CELL * CELL) + fine % 17 < 102 {
        7
    } else {
        8
    }
}
/// Everything about a column of the range that does not depend on its
/// height (ADR-319). Worked out once a column instead of once a voxel:
/// building the world asks the generator for every voxel of it, and on a
/// range of a kilometre that is nineteen billion asks.
struct Column {
    shift: u32,
    /// Layout blocks this column runs through, latest first, as the
    /// per-voxel walk sees them (it takes the last that contains the
    /// voxel).
    blocks: Vec<(i32, i32, u16)>,
    /// Height of the obstacle course here, when the column is on it.
    course: Option<i32>,
    /// Ground height, with the pads levelled.
    ground: u32,
    mountain: bool,
    cut: Option<i32>,
    ramp: Option<i32>,
    road: bool,
    pad_surface: u16,
    lane: bool,
    wall: bool,
    target: bool,
    /// Trunk and crown of the tree whose cell this column belongs to:
    /// its base, its height and the offset of this column from it.
    tree: Option<(u32, u32, i32, i32)>,
    rock: Option<(u32, i32, i32)>,
}

/// The smallest contiguous edit after preserving equal ordered ends. This
/// also confines insertions and removals in the middle of an authored list:
/// later entries keep their override order and need no terrain rebuild.
fn changed_span<T: PartialEq>(
    old: &[T],
    next: &[T],
) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let prefix = old.iter().zip(next).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(next[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix..old.len() - suffix, prefix..next.len() - suffix)
}

const ROAD_GRADE_SHOULDER: i32 = 80;

/// Height above the road floor at `(x, z)` for one road segment, out of
/// `rise` for the untouched ground: zero within `half` of the centre line,
/// then a linear shoulder `ROAD_GRADE_SHOULDER` wide, rounded half up.
/// `None` for a degenerate segment.
///
/// Integer-only (`CLAUDE.md`: no float, no libm in the simulation). The
/// distance is never taken: every threshold and the rounding are decided by
/// comparing squares exactly in `i128`. It replaces an `f64`/`hypot` form
/// whose last bit depended on the platform's maths library (analysis 239,
/// P-74); the test `road_grade_matches_the_former_float_profile` holds the
/// two equal on every road column of the stock kilometre map.
fn road_grade(x: i32, z: i32, a: [i32; 2], b: [i32; 2], half: i32, rise: u32) -> Option<u32> {
    let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
    let len2 = dx * dx + dz * dz;
    if len2 == 0 {
        return None;
    }
    let (px, pz) = (i128::from(x - a[0]), i128::from(z - a[1]));
    let along = px * dx + pz * dz;
    // Squared distance to the segment as num / den, exactly.
    let (num, den) = if along <= 0 {
        (px * px + pz * pz, 1)
    } else if along >= len2 {
        let (qx, qz) = (px - dx, pz - dz);
        (qx * qx + qz * qz, 1)
    } else {
        ((px * px + pz * pz) * len2 - along * along, len2)
    };
    // distance >= v, for an integer v.
    let at_least = |v: i128| v <= 0 || num >= v * v * den;
    let half = i128::from(half);
    let shoulder = i128::from(ROAD_GRADE_SHOULDER);
    if half >= 0 && num <= half * half * den {
        return Some(0);
    }
    if at_least(half + shoulder) {
        return Some(rise);
    }
    // round(rise * (d - half) / shoulder) = the largest k with
    // 2·rise·d >= 2·shoulder·k + 2·rise·half - shoulder.
    let h = i128::from(rise);
    let holds = |k: i128| {
        let r = 2 * shoulder * k + 2 * h * half - shoulder;
        r <= 0 || 4 * h * h * num >= r * r * den
    };
    let (mut lo, mut hi) = (0i128, h);
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if holds(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(lo as u32)
}

/// Exact squared-distance road membership. Cancel the common segment-length
/// factors before squaring; the interior uses the 2D cross product identity.
fn road_contains(x: u32, z: u32, a: [i32; 2], b: [i32; 2], radius: i128) -> bool {
    let dx = i128::from(b[0]) - i128::from(a[0]);
    let dz = i128::from(b[1]) - i128::from(a[1]);
    let px = i128::from(x) - i128::from(a[0]);
    let pz = i128::from(z) - i128::from(a[1]);
    let len2 = dx * dx + dz * dz;
    // The previous projection formula admits zero-length segments everywhere.
    // Preserve that behavior even though validated roads normally omit them.
    if len2 == 0 {
        return true;
    }
    let radius2 = radius * radius;
    let dot = px * dx + pz * dz;
    if dot <= 0 {
        px * px + pz * pz <= radius2
    } else if dot >= len2 {
        let qx = px - dx;
        let qz = pz - dz;
        qx * qx + qz * qz <= radius2
    } else {
        let cross = px * dz - pz * dx;
        cross * cross <= radius2 * len2
    }
}

impl RangeTerrain {
    fn ground_level(&self) -> i32 {
        self.layout.as_ref().map_or(FLOOR, |l| l.ground_level)
    }
    fn subsoil(&self) -> u16 {
        self.layout.as_ref().map_or(1, |l| l.subsoil_material)
    }
    fn stock_surface_features(&self) -> bool {
        self.layout.as_ref().is_none_or(|r| !r.authored_surface)
    }
    fn heightfield_material(&self, x: u32, z: u32, ground: u32) -> Option<u16> {
        self.layout.as_ref().and_then(|r| {
            let field = r.heightfield.as_ref()?;
            (field.height(x as i32, z as i32) == Some(ground as i32))
                .then(|| field.material(x as i32, z as i32))
                .flatten()
        })
    }
    fn canyon_floor_bin(&self, bin: &range_index::Bin, x: u32, z: u32) -> Option<i32> {
        self.layout.as_ref().and_then(|r| {
            if bin.necks.iter().any(|&i| r.necks[i].contains(x as i32, z as i32)) {
                return None;
            }
            bin.canyons
                .iter()
                .filter_map(|&i| r.canyons[i].floor(x as i32, z as i32, self.ground_level()))
                .min()
        })
    }
    fn canyon_floor(&self, x: u32, z: u32) -> Option<i32> {
        self.canyon_floor_bin(self.index.at(x, z), x, z)
    }
    fn canyon_ramp_height_bin(&self, bin: &range_index::Bin, x: u32, z: u32) -> Option<i32> {
        self.layout.as_ref().and_then(|r| {
            bin.canyon_ramps
                .iter()
                .filter_map(|&i| r.canyon_ramps[i].height(x as i32, z as i32))
                // A level floor joining a descent must not cap the slope
                // behind their shared endpoint. Keep the higher approach.
                .max()
        })
    }
    fn canyon_ramp_height(&self, x: u32, z: u32) -> Option<i32> {
        self.canyon_ramp_height_bin(self.index.at(x, z), x, z)
    }
    // A road must be a drivable cut through procedural hills, including at
    // the edge of an authored flat zone. Fade the cut into the surrounding
    // terrain so it does not create a vertical wall along the verge.
    fn mound_ground_bin(&self, bin: &range_index::Bin, x: u32, z: u32) -> u32 {
        self.layout
            .as_ref()
            .map_or(self.ground_level() as u32, |r| {
                let base = r
                    .heightfield
                    .as_ref()
                    .and_then(|field| field.height(x as i32, z as i32))
                    .unwrap_or(self.ground_level());
                bin.mounds
                    .iter()
                    .filter_map(|&i| r.mounds[i].height(x as i32, z as i32))
                    .chain(
                        bin.peaks
                            .iter()
                            .filter_map(|&i| r.peaks[i].height(x as i32, z as i32, self.ground_level())),
                    )
                    .chain(
                        bin.ridges
                            .iter()
                            .filter_map(|&i| r.ridges[i].height(x as i32, z as i32, self.ground_level())),
                    )
                    .max()
                    .unwrap_or(base)
                    .max(base) as u32
            })
    }
    fn mound_ground(&self, x: u32, z: u32) -> u32 {
        self.mound_ground_bin(self.index.at(x, z), x, z)
    }
    fn relief_ground_bin(&self, bin: &range_index::Bin, x: u32, z: u32) -> u32 {
        if self.layout.as_ref().is_some_and(|layout| layout.heightfield.is_some()) {
            return self.mound_ground_bin(bin, x, z);
        }
        let procedural = self.layout.as_ref().is_none_or(|r| r.procedural_relief);
        let natural = if procedural {
            range_height(x, z) + (self.ground_level() - FLOOR) as u32
        } else {
            self.ground_level() as u32
        };
        natural.max(self.mound_ground_bin(bin, x, z))
    }
    fn relief_ground(&self, x: u32, z: u32) -> u32 {
        self.relief_ground_bin(self.index.at(x, z), x, z)
    }
    fn rock_mound_bin(&self, bin: &range_index::Bin, x: u32, z: u32, ground: u32) -> bool {
        self.layout.as_ref().is_some_and(|r| {
            ground > self.ground_level() as u32
                && (bin.mounds.iter().any(|&i| {
                    r.rock_mounds.contains(&(i as u16))
                        && r.mounds[i].height(x as i32, z as i32) == Some(ground as i32)
                }) || bin.peaks.iter().any(|&i| {
                    r.peaks[i].height(x as i32, z as i32, self.ground_level())
                        == Some(ground as i32)
                }) || bin.ridges.iter().any(|&i| {
                    r.ridges[i].height(x as i32, z as i32, self.ground_level())
                        == Some(ground as i32)
                }))
        })
    }
    fn rock_mound(&self, x: u32, z: u32, ground: u32) -> bool {
        self.rock_mound_bin(self.index.at(x, z), x, z, ground)
    }
    fn road_ground_bin(&self, bin: &range_index::Bin, x: u32, z: u32, natural: u32) -> u32 {
        if natural <= self.ground_level() as u32 {
            return natural;
        }
        let Some(layout) = &self.layout else {
            return natural;
        };
        // The grade is monotone in the distance past the verge, so the
        // nearest segment decides and each one can be graded on its own.
        let rise = natural - self.ground_level() as u32;
        let mut grade = rise;
        for &(i, segment) in &bin.roads {
            let road = &layout.roads[i];
            let (a, b) = (road.points[segment], road.points[segment + 1]);
            if let Some(g) = road_grade(x as i32, z as i32, a, b, road.width / 2, rise) {
                grade = grade.min(g);
            }
        }
        self.ground_level() as u32 + grade
    }
    fn road_ground(&self, x: u32, z: u32, natural: u32) -> u32 {
        self.road_ground_bin(self.index.at(x, z), x, z, natural)
    }

    fn road_at_bin(&self, bin: &range_index::Bin, x: u32, z: u32, margin: i32) -> bool {
        let Some(layout) = &self.layout else {
            return false;
        };
        bin.roads.iter().any(|&(i, segment)| {
            let road = &layout.roads[i];
            road_contains(
                x,
                z,
                road.points[segment],
                road.points[segment + 1],
                (road.width / 2 + margin) as i128,
            )
        })
    }
    fn road_at(&self, x: u32, z: u32, margin: i32) -> bool {
        self.road_at_bin(self.index.at(x, z), x, z, margin)
    }
    /// Conservative XZ domains of changes to terrain, including footings
    /// derived from stationary placements. Mobile rosters do not generate terrain.
    fn changed_areas(old: &RangeLayout, next: &RangeLayout) -> Vec<([i32; 2], [i32; 2])> {
        if old.ground_level != next.ground_level
            || old.procedural_relief != next.procedural_relief
            || old.authored_surface != next.authored_surface
            || old.rock_mounds != next.rock_mounds
            || old.canyons != next.canyons
            || old.necks != next.necks
            || old.canyon_ramps != next.canyon_ramps
            || old.heightfield != next.heightfield
            || old.peaks != next.peaks
            || old.ridges != next.ridges
            || old.subsoil_material != next.subsoil_material
            || old.forest_regions != next.forest_regions
            || old.zones.iter().map(|z| z.level).ne(next.zones.iter().map(|z| z.level))
        {
            return vec![([0, 0], [next.size[0] as i32, next.size[2] as i32])];
        }
        let mut areas = Vec::new();
        let old_foundations = foundation::blocks(old);
        let next_foundations = foundation::blocks(next);
        let (a, b) = changed_span(&old_foundations, &next_foundations);
        for f in old_foundations[a].iter().chain(&next_foundations[b]) {
            areas.push(([f.min[0], f.min[2]], [f.max[0], f.max[2]]));
        }
        if old.clear_min != next.clear_min || old.clear_max != next.clear_max {
            // Trees are selected by their lattice centre outside the queried
            // column. One full tree cell covers both the clearing margin and
            // the crown reaching back across it.
            for r in [old, next] {
                areas.push((r.clear_min.map(|v| v - 28), r.clear_max.map(|v| v + 28)));
            }
        }
        let (old_blocks, next_blocks) = changed_span(&old.blocks, &next.blocks);
        for b in old.blocks[old_blocks]
            .iter()
            .chain(&next.blocks[next_blocks])
        {
            areas.push(([b.min[0], b.min[2]], [b.max[0], b.max[2]]));
        }
        let (old_mounds, next_mounds) = changed_span(&old.mounds, &next.mounds);
        for m in old.mounds[old_mounds]
            .iter()
            .chain(&next.mounds[next_mounds])
        {
            // Tree bases move with relief; include crowns reaching outside its bounds.
            areas.push((
                [m.min[0] - 28, m.min[2] - 28],
                [m.max[0] + 28, m.max[2] + 28],
            ));
        }
        let (old_roads, next_roads) = changed_span(&old.roads, &next.roads);
        for road in old.roads[old_roads].iter().chain(&next.roads[next_roads]) {
            for segment in road.points.windows(2) {
                let pad = road.width / 2 + ROAD_GRADE_SHOULDER;
                areas.push((
                    [
                        segment[0][0].min(segment[1][0]) - pad,
                        segment[0][1].min(segment[1][1]) - pad,
                    ],
                    [
                        segment[0][0].max(segment[1][0]) + pad + 1,
                        segment[0][1].max(segment[1][1]) + pad + 1,
                    ],
                ));
            }
        }
        for (a, b) in [(old, next), (next, old)] {
            for z in &a.zones {
                if !b.zones.iter().any(|v| z.min == v.min && z.max == v.max && z.level == v.level) {
                    areas.push((z.min, z.max));
                }
            }
        }
        if old.course.as_ref().map(|c| (c.min, c.max))
            != next.course.as_ref().map(|c| (c.min, c.max))
        {
            for c in old.course.iter().chain(&next.course) {
                areas.push((c.min, c.max));
            }
        }
        let old_ramps = old.course.as_ref().map_or(&[][..], |c| c.ramps.as_slice());
        let next_ramps = next.course.as_ref().map_or(&[][..], |c| c.ramps.as_slice());
        let (old_changed, next_changed) = changed_span(old_ramps, next_ramps);
        for r in old_ramps[old_changed]
            .iter()
            .chain(&next_ramps[next_changed])
        {
            areas.push(([r.min[0], r.min[2]], [r.max[0], r.max[2]]));
        }
        areas
    }
    fn new(extended: bool, layout: Option<RangeLayout>) -> Self {
        Self {
            index: range_index::Index::new(layout.as_ref()),
            extended,
            layout,
            tree_cache: None,
        }
    }
    fn tree_selected(&self, tx: u32, tz: u32, seed: u32) -> bool {
        self.layout
            .as_ref()
            .and_then(|r| r.forest_regions.as_ref())
            .map_or_else(
                || !seed.is_multiple_of(5),
                |regions| regions.iter().any(|f| f.admits(tx as i32, tz as i32, seed)),
            )
    }
    fn tree_cell(&self, cx: u32, cz: u32) -> Option<(u32, u32, u32, u32)> {
        let seed = cx.wrapping_mul(73856093) ^ cz.wrapping_mul(19349663);
        let tx = cx * 28 + 8 + seed % 11;
        let tz = cz * 28 + 8 + (seed >> 7) % 11;
        let layout_tree = self.layout.as_ref().is_some_and(|r| {
            tx as i32 >= r.clear_min[0] - 10
                && (tx as i32) < r.clear_max[0] + 10
                && tz as i32 >= r.clear_min[1] - 10
                && (tz as i32) < r.clear_max[1] + 10
        });
        let unit_trees = self.extended && (328..425).contains(&tx) && (273..332).contains(&tz);
        let shift = if self.extended { 160 } else { 0 };
        (!layout_tree
            && !unit_trees
            && !self.road_at(tx, tz, 10)
            && self.canyon_floor(tx, tz).is_none()
            && self.canyon_ramp_height(tx, tz).is_none()
            && !(tx < 288 + shift && (298..=386).contains(&tz))
            && self.tree_selected(tx, tz, seed))
        .then(|| {
            (
                self.road_ground(tx, tz, self.relief_ground(tx, tz)),
                19 + (seed >> 13) % 18,
                tx,
                tz,
            )
        })
    }

    // The initial occupancy build visits every column of a large map. Tree
    // placement is constant across all 28x28 columns of one lattice cell;
    // cache it for that build without adding work to the warm-reset path.
    fn with_tree_cache(mut self, size: [u32; 3]) -> Self {
        let width = size[0].div_ceil(28) as usize;
        let height = size[2].div_ceil(28) as usize;
        let mut cells = Vec::with_capacity(width * height);
        for cz in 0..height as u32 {
            for cx in 0..width as u32 {
                cells.push(self.tree_cell(cx, cz));
            }
        }
        self.tree_cache = Some(TreeCache { width, cells });
        self
    }
    fn in_zone(&self, x: u32, z: u32) -> bool {
        self.layout.as_ref().is_some_and(|r| {
            self.index
                .at(x, z)
                .zones
                .iter()
                .any(|&i| r.zones[i].contains([x as i32, z as i32], 0))
        })
    }
    fn natural_neck(&self, x: u32, z: u32) -> bool {
        self.layout.as_ref().is_some_and(|r| {
            self.index.at(x, z).necks.iter().any(|&i| r.necks[i].contains(x as i32, z as i32))
        })
    }
    fn zone_height_bin(&self, bin: &range_index::Bin, x: u32, z: u32) -> Option<i32> {
        let layout = self.layout.as_ref()?;
        let mut height = None;
        for &i in &bin.zones {
            let zone = &layout.zones[i];
            if !zone.contains([x as i32, z as i32], 0) {
                continue;
            }
            if let Some(level) = zone.level {
                return Some(level);
            }
            height = Some(self.road_ground_bin(bin, x, z, self.mound_ground_bin(bin, x, z)) as i32);
        }
        height
    }
    fn zone_height(&self, x: u32, z: u32) -> Option<i32> {
        self.zone_height_bin(self.index.at(x, z), x, z)
    }
    fn near_prepared_zone(&self, x: u32, z: u32) -> bool {
        self.layout.as_ref().is_some_and(|r| {
            if r.canyons.is_empty() && r.necks.is_empty() && r.heightfield.is_none() {
                return false;
            }
            // The widest stock hull extends twenty metres from its centre.
            // Keep scattered stones clear of the complete turning footprint.
            r.zones.iter().any(|zone| zone.contains([x as i32, z as i32], -256))
        })
    }
    fn column_of(&self, x: u32, z: u32) -> Column {
        let shift = if self.extended { 160 } else { 0 };
        let road = self.road_at(x, z, 0);
        let mut blocks: Vec<_> = self
            .index
            .at(x, z)
            .foundations
            .iter()
            .rev()
            .map(|&i| &self.index.foundations[i])
            .filter(|b| {
                x as i32 >= b.min[0]
                    && (x as i32) < b.max[0]
                    && z as i32 >= b.min[2]
                    && (z as i32) < b.max[2]
            })
            .map(|b| (b.min[1], b.max[1], b.material))
            .collect();
        if let Some(r) = &self.layout {
            blocks.extend(
                self.index
                    .at(x, z)
                    .blocks
                    .iter()
                    .rev()
                    .map(|&i| &r.blocks[i])
                    .filter(|b| b.material != modding::water::MATERIAL)
                    .filter(|b| {
                        x as i32 >= b.min[0]
                            && (x as i32) < b.max[0]
                            && z as i32 >= b.min[2]
                            && (z as i32) < b.max[2]
                    })
                    .map(|b| (b.min[1], b.max[1], b.material)),
            );
        }
        let course = self
            .layout
            .as_ref()
            .and_then(|r| r.course.as_ref())
            .filter(|c| {
                (x as i32 >= c.min[0]
                    && (x as i32) < c.max[0]
                    && z as i32 >= c.min[1]
                    && (z as i32) < c.max[1])
                    || self.in_zone(x, z)
            })
            .map(|c| {
                let mut h = self.road_ground(x, z, self.mound_ground(x, z)) as i32;
                for r in self.index.at(x, z).ramps.iter().map(|&i| &c.ramps[i]) {
                    if (x as i32) >= r.min[0]
                        && (x as i32) < r.max[0]
                        && (z as i32) >= r.min[2]
                        && (z as i32) < r.max[2]
                    {
                        let v = if r.axis == 0 { x as i32 } else { z as i32 };
                        let n = r.max[r.axis] - r.min[r.axis];
                        let along = if r.reverse {
                            r.max[r.axis] - v
                        } else {
                            v - r.min[r.axis]
                        };
                        h = h.max(r.min[1] + along * (r.max[1] - r.min[1]) / n);
                    }
                }
                h
            })
            .or_else(|| self.zone_height(x, z));
        let pad_surface = course.map_or(8, |_| range_pad_surface(x, z, road));
        if let Some(height) = course {
            // Course material replaces the entire natural column, including
            // its sky. Only authored blocks/foundations take precedence.
            // Do not prepare relief, trees or rocks that at() cannot read.
            return Column {
                shift,
                blocks,
                course,
                ground: height.max(0) as u32,
                mountain: false,
                cut: self.canyon_floor(x, z),
                ramp: self.canyon_ramp_height(x, z),
                road,
                pad_surface,
                lane: false,
                wall: false,
                target: false,
                tree: None,
                rock: None,
            };
        }
        let stock = self.stock_surface_features();
        let layout_pad = stock && self.layout.as_ref().is_some_and(|r| {
            x as i32 >= r.clear_min[0]
                && (x as i32) < r.clear_max[0]
                && z as i32 >= r.clear_min[1]
                && (z as i32) < r.clear_max[1]
        });
        let unit_pad = stock && self.extended && (337..415).contains(&x) && (282..322).contains(&z);
        let ground =
            if layout_pad || unit_pad || (stock && self.extended && x < 448 && (298..387).contains(&z)) {
                self.ground_level() as u32
            } else {
                self.road_ground(x, z, self.relief_ground(x, z))
            };
        let lane = stock && (322..351).contains(&z) && x < 254 + shift;
        let wall = self.layout.is_none()
            && (256 + shift..264 + shift).contains(&x)
            && (291..383).contains(&z)
            && (x > 257 + shift || z % 12 < 3);
        let target = self.layout.is_none()
            && (232 + shift..250 + shift).contains(&x)
            && (321..352).contains(&z);
        let tree_cell = if let Some(cache) = &self.tree_cache {
            cache.cells[(z / 28) as usize * cache.width + (x / 28) as usize]
        } else {
            self.tree_cell(x / 28, z / 28)
        };
        let tree = tree_cell.map(|(base, height, tx, tz)| {
            (base, height, x as i32 - tx as i32, z as i32 - tz as i32)
        });
        let cut = self.canyon_floor(x, z);
        let ramp = self.canyon_ramp_height(x, z);
        let rock = (stock && cut.is_none()
            && ramp.is_none()
            && !road
            && !layout_pad
            && !unit_pad
            && !self.near_prepared_zone(x, z)
            && !self.natural_neck(x, z)
            && !(x < 254 + shift && (319..354).contains(&z)))
        .then(|| {
            let stone = (x / 13).wrapping_mul(9173) ^ (z / 13).wrapping_mul(6151);
            (stone, x as i32 % 13 - 6, z as i32 % 13 - 6)
        })
        .filter(|(stone, _, _)| stone.is_multiple_of(7));
        Column {
            shift,
            blocks,
            course,
            ground,
            mountain: self.rock_mound(x, z, ground),
            cut,
            ramp,
            road,
            pad_surface,
            lane,
            wall,
            target,
            tree,
            rock,
        }
    }
    /// The material at this height of a column already worked out. The
    /// same answer as [`RangeTerrain::material`], to the bit; the test
    /// `the_column_of_the_range_matches_its_voxels` holds them together.
    fn at(&self, c: &Column, x: u32, y: u32, z: u32) -> u16 {
        if let Some(&(_, _, mat)) = c
            .blocks
            .iter()
            .find(|(lo, hi, _)| (y as i32) >= *lo && (y as i32) < *hi)
        {
            return mat;
        }
        if let Some(height) = c.ramp {
            return if y as i32 >= height {
                0
            } else if y as i32 + 1 == height {
                8
            } else {
                6
            };
        }
        if c.cut.is_some_and(|floor| y as i32 >= floor) {
            return 0;
        }
        if let Some(h) = c.course {
            return if (y as i32) < h {
                if y as i32 == h - 1 {
                    c.pad_surface
                } else {
                    self.subsoil()
                }
            } else {
                0
            };
        }
        if y < c.ground {
            return if y + 1 == c.ground {
                if c.lane || c.road {
                    8
                } else if c.mountain {
                    6
                } else if let Some(mat) = self.heightfield_material(x, z, c.ground) {
                    mat
                } else {
                    7
                }
            } else if c.mountain && y >= self.ground_level() as u32 {
                6
            } else {
                self.subsoil()
            };
        }
        // A massive rear wall channels the gas upward and sideways.
        // Ribbed revetment, with a broken parapet instead of a blank slab.
        if c.wall && y < 66 && (y < 55 || !(z / 9).is_multiple_of(3)) {
            return 3;
        }
        // Hollow concrete target, with a face struck by the shell.
        if c.target
            && y < 45
            && (x < 236 + c.shift || x >= 247 + c.shift || !(325..348).contains(&z) || y >= 41)
        {
            return 2;
        }
        // Voxel trees are actual matter: rays, shadows and gas see the same tree.
        if let Some((base, tall, dx, dz)) = c.tree {
            let dy = y as i32 - base as i32;
            if dy >= 0 && dy < tall as i32 {
                if dx.abs() <= 1 && dz.abs() <= 1 && dy < tall as i32 - 4 {
                    return 5;
                }
                let crown = tall as i32 - dy;
                let radius = (crown / 3 + (dy % 5) / 2).clamp(1, 9);
                if dy > 5 && dx * dx + dz * dz < radius * radius {
                    return 4;
                }
            }
        }
        // Small broken rocks on the shoulders, out of the firing lane. No
        // taller than the course step: a hull climbs a shoulder rock rather
        // than steering round it (ADR-275).
        if let Some((stone, dx, dz)) = c.rock {
            if y >= c.ground
                && y < c.ground + 2 + stone % 3
                && dx * dx + dz * dz < (5 - (y - c.ground).min(4)) as i32 * 3
            {
                return 6;
            }
        }
        0
    }
}

impl Generator for RangeTerrain {
    fn material_candidates(&self, min: [u32; 3], max: [u32; 3]) -> Option<Vec<u16>> {
        let gl = self.ground_level().max(0) as u32;
        let mut materials = vec![0, self.subsoil()];
        if let Some(field) = self.layout.as_ref().and_then(|r| r.heightfield.as_ref()) {
            let bounds = |axis: usize, horizontal: usize| {
                let clamp = |p: u32| ((p as i32 - field.origin[axis]).div_euclid(field.cell))
                    .clamp(0, field.size[axis] as i32 - 1) as usize;
                clamp(min[horizontal])..=clamp(max[horizontal] - 1)
            };
            let xs = bounds(0, 0);
            let pitch = field.size[0] as usize;
            let mut present = 1u16 << 7;
            for z in bounds(1, 2) {
                for x in xs.clone() {
                    present |= 1u16 << field.materials[z * pitch + x];
                }
            }
            materials.extend([6, 7, 8, 10].into_iter().filter(|m| present & (1u16 << m) != 0));
        }
        if max[1] > gl.saturating_sub(1) {
            materials.extend([7, 8]);
        }
        let inside = |lo: [i32; 2], hi: [i32; 2]| {
            min[0] as i32 >= lo[0]
                && max[0] as i32 <= hi[0]
                && min[2] as i32 >= lo[1]
                && max[2] as i32 <= hi[1]
        };
        let course_or_zone = self.layout.as_ref().is_some_and(|l| {
            l.zones.iter().any(|z| inside(z.min, z.max))
                || l.course.as_ref().is_some_and(|c| inside(c.min, c.max))
        });
        let padded = course_or_zone
            || self
                .layout
                .as_ref()
                .is_some_and(|l| inside(l.clear_min, l.clear_max));
        if max[1] > gl {
            if !course_or_zone {
                let mut any_tree = false;
                'trees: for cz in min[2] / 28..=(max[2] - 1) / 28 {
                    for cx in min[0] / 28..=(max[0] - 1) / 28 {
                        let cell = if let Some(cache) = &self.tree_cache {
                            // A flattened in-bounds index can alias the next
                            // row when X is outside a partial tree cache.
                            if (cx as usize) < cache.width {
                                let idx = cz as usize * cache.width + cx as usize;
                                cache.cells.get(idx).copied()
                                    .unwrap_or_else(|| self.tree_cell(cx, cz))
                            } else {
                                self.tree_cell(cx, cz)
                            }
                        } else {
                            self.tree_cell(cx, cz)
                        };
                        if let Some((base, tall, tx, tz)) = cell {
                            if max[1] > base
                                && min[1] < base + tall
                                && (min[0] as i32) < tx as i32 + 9
                                && (max[0] as i32) > tx as i32 - 9
                                && (min[2] as i32) < tz as i32 + 9
                                && (max[2] as i32) > tz as i32 - 9
                            {
                                any_tree = true;
                                break 'trees;
                            }
                        }
                    }
                }
                if any_tree {
                    materials.extend([4, 5]);
                }
            }
            if !padded {
                let mut any_rock = false;
                'rocks: for rz in min[2] / 13..=(max[2] - 1) / 13 {
                    for rx in min[0] / 13..=(max[0] - 1) / 13 {
                        let stone = rx.wrapping_mul(9173) ^ rz.wrapping_mul(6151);
                        if stone.is_multiple_of(7) {
                            any_rock = true;
                            break 'rocks;
                        }
                    }
                }
                if any_rock {
                    materials.push(6);
                }
            }
            if self.layout.is_none() {
                let shift = if self.extended { 160 } else { 0 };
                if min[1] < 66
                    && max[0] > 256 + shift
                    && min[0] < 264 + shift
                    && max[2] > 291
                    && min[2] < 383
                {
                    materials.push(3);
                }
                if min[1] < 45
                    && max[0] > 232 + shift
                    && min[0] < 250 + shift
                    && max[2] > 321
                    && min[2] < 352
                {
                    materials.push(2);
                }
            }
        }
        let overlaps = |b: &modding::range::RangeBlock| {
            (0..3).all(|a| (min[a] as i32) < b.max[a] && (max[a] as i32) > b.min[a])
        };
        let tile = range_index::TILE as u32;
        for z in min[2] / tile..=(max[2] - 1) / tile {
            for x in min[0] / tile..=(max[0] - 1) / tile {
                let bin = self.index.at(x * tile, z * tile);
                if max[1] > gl.saturating_sub(1) && !bin.roads.is_empty() {
                    materials.push(6);
                }
                if max[1] > gl
                    && (!bin.peaks.is_empty()
                        || !bin.ridges.is_empty()
                        || self.layout.as_ref().is_some_and(|r| {
                            bin.mounds.iter().any(|&i| r.rock_mounds.contains(&(i as u16)))
                        }))
                {
                    materials.push(6);
                }
                if !bin.canyon_ramps.is_empty() {
                    materials.extend([6, 8]);
                }
                materials.extend(
                    bin.foundations
                        .iter()
                        .map(|&i| &self.index.foundations[i])
                        .filter(|b| overlaps(b))
                        .map(|b| b.material),
                );
                if let Some(l) = &self.layout {
                    materials.extend(
                        bin.blocks
                            .iter()
                            .map(|&i| &l.blocks[i])
                            .filter(|b| overlaps(b))
                            .map(|b| b.material),
                    );
                }
            }
        }
        materials.sort_unstable();
        materials.dedup();
        Some(materials)
    }
    fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
        if self.layout.as_ref().is_some_and(|r| r.heightfield.is_some()) {
            return None;
        }
        // Natural terrain, roads and courses never cut below the base plane.
        // Stay below its surface material and reject every authored overlap.
        if max[1] > (self.ground_level() - 1) as u32 {
            return None;
        }
        let overlaps = |b: &modding::range::RangeBlock| {
            (0..3).all(|a| (min[a] as i32) < b.max[a] && (max[a] as i32) > b.min[a])
        };
        // Inspect each touched tile once. A bounded explosion cell touches
        // at most four tiles; larger callers retain the same exact proof.
        let tile = range_index::TILE as u32;
        for z in min[2] / tile..=(max[2] - 1) / tile {
            for x in min[0] / tile..=(max[0] - 1) / tile {
                let bin = self.index.at(x * tile, z * tile);
                if !bin.canyons.is_empty()
                    || !bin.canyon_ramps.is_empty()
                    || bin.zones.iter().any(|&i| {
                        self.layout.as_ref().is_some_and(|l| l.zones[i].level.is_some())
                    })
                    || bin
                        .foundations
                        .iter()
                        .any(|&i| overlaps(&self.index.foundations[i]))
                    || self
                        .layout
                        .as_ref()
                        .is_some_and(|l| bin.blocks.iter().any(|&i| overlaps(&l.blocks[i])))
                {
                    return None;
                }
            }
        }
        Some(self.subsoil())
    }
    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        let c = self.column_of(x, z);
        if let Some(ramp) = c.ramp {
            return Some(ramp.max(0) as u32);
        }
        let mut h = c.ground;
        if let Some(floor) = c.cut {
            h = h.min(floor.max(0) as u32);
        }
        Some(h)
    }
    fn batches_columns(&self) -> bool {
        true
    }
    /// A whole column at once (ADR-114, ADR-319): what depends only on
    /// `(x, z)` is worked out once instead of once a voxel. Building a
    /// world asks for every voxel of it, and that is where the time goes.
    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        if out.is_empty() {
            return;
        }
        let y_end = y0.saturating_add(out.len() as u32);
        let bin = self.index.at(x, z);
        let (xi, zi) = (x as i32, z as i32);
        let mut inline_blocks = [(0i32, 0i32, 0u16); 8];
        let mut block_len = 0usize;
        let mut spill_blocks: Vec<(i32, i32, u16)> = Vec::new();
        let mut push_block = |span: (i32, i32, u16)| {
            if spill_blocks.is_empty() {
                if block_len < inline_blocks.len() {
                    inline_blocks[block_len] = span;
                    block_len += 1;
                } else {
                    spill_blocks.reserve(inline_blocks.len() + 4);
                    spill_blocks.extend_from_slice(&inline_blocks);
                    spill_blocks.push(span);
                }
            } else {
                spill_blocks.push(span);
            }
        };
        for &i in bin.foundations.iter().rev() {
            let b = &self.index.foundations[i];
            if xi >= b.min[0] && xi < b.max[0] && zi >= b.min[2] && zi < b.max[2] {
                push_block((b.min[1], b.max[1], b.material));
            }
        }
        if let Some(r) = &self.layout {
            for &i in bin.blocks.iter().rev() {
                let b = &r.blocks[i];
                if b.material != modding::water::MATERIAL
                    && xi >= b.min[0]
                    && xi < b.max[0]
                    && zi >= b.min[2]
                    && zi < b.max[2]
                {
                    push_block((b.min[1], b.max[1], b.material));
                }
            }
        }
        let blocks: &[(i32, i32, u16)] = if spill_blocks.is_empty() {
            &inline_blocks[..block_len]
        } else {
            spill_blocks.as_slice()
        };
        let overlay_blocks = |buf: &mut [u16], base_y: u32, blocks: &[(i32, i32, u16)]| {
            for &(lo, hi, mat) in blocks.iter().rev() {
                let start = (i64::from(lo) - i64::from(base_y)).clamp(0, buf.len() as i64);
                let end = (i64::from(hi) - i64::from(base_y)).clamp(0, buf.len() as i64);
                if start < end {
                    buf[start as usize..end as usize].fill(mat);
                }
            }
        };
        let cut = self.canyon_floor_bin(bin, x, z);
        let overlay_cut = |buf: &mut [u16], base_y: u32| {
            if let Some(floor) = cut {
                let start = (i64::from(floor) - i64::from(base_y)).clamp(0, buf.len() as i64);
                buf[start as usize..].fill(0);
            }
        };
        let ramp = self.canyon_ramp_height_bin(bin, x, z);
        let overlay_ramp = |buf: &mut [u16], base_y: u32| {
            if let Some(height) = ramp {
                let rel = i64::from(height) - i64::from(base_y);
                let end = rel.clamp(0, buf.len() as i64) as usize;
                buf[..end].fill(6);
                if rel >= 1 && rel <= buf.len() as i64 {
                    buf[end - 1] = 8;
                }
                buf[end..].fill(0);
            }
        };

        // Deep subsurface below ground_level - 1 is pure soil unless cut by a block.
        let gl = self.ground_level();
        if gl >= FLOOR && y_end <= (gl - 1) as u32
            && self.layout.as_ref().is_none_or(|layout| layout.heightfield.is_none())
            && !bin.zones.iter().any(|&i| {
                self.layout.as_ref().is_some_and(|r| r.zones[i].level.is_some())
            })
        {
            out.fill(self.subsoil());
            overlay_cut(out, y0);
            overlay_ramp(out, y0);
            if !blocks.is_empty() {
                overlay_blocks(out, y0, blocks);
            }
            return;
        }

        let in_zone = self.layout.as_ref().is_some_and(|r| {
            bin.zones
                .iter()
                .any(|&i| r.zones[i].contains([xi, zi], 0))
        });
        let course = self
            .layout
            .as_ref()
            .and_then(|r| r.course.as_ref())
            .filter(|c| {
                (xi >= c.min[0] && xi < c.max[0] && zi >= c.min[1] && zi < c.max[1]) || in_zone
            })
            .map(|c| {
                let mut h = self.road_ground_bin(bin, x, z, self.mound_ground_bin(bin, x, z)) as i32;
                for &i in &bin.ramps {
                    let r = &c.ramps[i];
                    if xi >= r.min[0] && xi < r.max[0] && zi >= r.min[2] && zi < r.max[2] {
                        let v = if r.axis == 0 { xi } else { zi };
                        let n = r.max[r.axis] - r.min[r.axis];
                        let along = if r.reverse {
                            r.max[r.axis] - v
                        } else {
                            v - r.min[r.axis]
                        };
                        h = h.max(r.min[1] + along * (r.max[1] - r.min[1]) / n);
                    }
                }
                h
            })
            .or_else(|| self.zone_height_bin(bin, x, z));

        if let Some(height) = course {
            let live = (height.max(0) as u32)
                .saturating_sub(y0)
                .min(out.len() as u32) as usize;
            out[..live].fill(self.subsoil());
            out[live..].fill(0);
            if height > 0 {
                if let Some(top) = (height as u32 - 1).checked_sub(y0) {
                    if (top as usize) < out.len() {
                        let road = self.road_at_bin(bin, x, z, 0);
                        out[top as usize] = range_pad_surface(x, z, road);
                    }
                }
            }
            overlay_cut(out, y0);
            overlay_ramp(out, y0);
            if !blocks.is_empty() {
                overlay_blocks(out, y0, blocks);
            }
            return;
        }

        let shift = if self.extended { 160 } else { 0 };
        let stock = self.stock_surface_features();
        let layout_pad = stock && self.layout.as_ref().is_some_and(|r| {
            xi >= r.clear_min[0]
                && xi < r.clear_max[0]
                && zi >= r.clear_min[1]
                && zi < r.clear_max[1]
        });
        let unit_pad = stock && self.extended && (337..415).contains(&x) && (282..322).contains(&z);
        let ground = if layout_pad || unit_pad || (stock && self.extended && x < 448 && (298..387).contains(&z))
        {
            gl as u32
        } else {
            self.road_ground_bin(bin, x, z, self.relief_ground_bin(bin, x, z))
        };

        let mountain = self.rock_mound_bin(bin, x, z, ground);
        // Below or ending at natural ground, neither trees, rocks, walls nor targets apply.
        if y_end < ground && !mountain {
            out.fill(self.subsoil());
            overlay_cut(out, y0);
            overlay_ramp(out, y0);
            if !blocks.is_empty() {
                overlay_blocks(out, y0, blocks);
            }
            return;
        }
        let lane = stock && (322..351).contains(&z) && x < 254 + shift;
        if y_end == ground {
            let soil = (ground - 1 - y0) as usize;
            out[..soil].fill(self.subsoil());
            if mountain {
                let start = (gl as u32).saturating_sub(y0).min(soil as u32) as usize;
                out[start..soil].fill(6);
            }
            let road = !lane && self.road_at_bin(bin, x, z, 0);
            out[soil] = if lane || road {
                8
            } else if mountain {
                6
            } else {
                self.heightfield_material(x, z, ground).unwrap_or(7)
            };
            overlay_cut(out, y0);
            overlay_ramp(out, y0);
            if !blocks.is_empty() {
                overlay_blocks(out, y0, blocks);
            }
            return;
        }

        let road = self.road_at_bin(bin, x, z, 0);
        let wall = self.layout.is_none()
            && (256 + shift..264 + shift).contains(&x)
            && (291..383).contains(&z)
            && (x > 257 + shift || z % 12 < 3);
        let target = self.layout.is_none()
            && (232 + shift..250 + shift).contains(&x)
            && (321..352).contains(&z);
        let tree_cell = if let Some(cache) = &self.tree_cache {
            cache.cells[(z / 28) as usize * cache.width + (x / 28) as usize]
        } else {
            self.tree_cell(x / 28, z / 28)
        };
        let tree = tree_cell.map(|(base, height, tx, tz)| {
            (base, height, xi - tx as i32, zi - tz as i32)
        });
        let rock = (stock && cut.is_none()
            && ramp.is_none()
            && !road
            && !layout_pad
            && !unit_pad
            && !self.near_prepared_zone(x, z)
            && !self.natural_neck(x, z)
            && !(x < 254 + shift && (319..354).contains(&z)))
        .then(|| {
            let stone = (x / 13).wrapping_mul(9173) ^ (z / 13).wrapping_mul(6151);
            (stone, xi % 13 - 6, zi % 13 - 6)
        })
        .filter(|(stone, _, _)| stone.is_multiple_of(7));

        let mut top = ground;
        if let Some(height) = ramp {
            top = top.max(height.max(0) as u32);
        }
        for &(_, hi, _) in blocks {
            top = top.max(hi.max(0) as u32);
        }
        if wall {
            top = top.max(66);
        }
        if target {
            top = top.max(45);
        }
        if let Some((base, tall, _, _)) = tree {
            top = top.max(base.saturating_add(tall));
        }
        if let Some((stone, _, _)) = rock {
            top = top.max(ground.saturating_add(2 + stone % 3));
        }
        let live = top.saturating_sub(y0).min(out.len() as u32) as usize;
        let (material, sky) = out.split_at_mut(live);
        let soil = ground
            .saturating_sub(1)
            .saturating_sub(y0)
            .min(live as u32) as usize;
        material[..soil].fill(self.subsoil());
        if mountain {
            let start = (gl as u32).saturating_sub(y0).min(soil as u32) as usize;
            material[start..soil].fill(6);
        }
        overlay_cut(material, y0);
        overlay_ramp(material, y0);
        if !blocks.is_empty() {
            overlay_blocks(&mut material[..soil], y0, blocks);
        }
        let c = Column {
            shift,
            blocks: blocks.to_vec(),
            course: None,
            ground,
            mountain,
            cut,
            ramp,
            road,
            pad_surface: 8,
            lane,
            wall,
            target,
            tree,
            rock,
        };
        for (i, o) in material.iter_mut().enumerate().skip(soil) {
            *o = self.at(&c, x, y0 + i as u32, z);
        }
        sky.fill(0);
    }
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        if let Some(b) = self
            .index
            .at(x, z)
            .foundations
            .iter()
            .rev()
            .map(|&i| &self.index.foundations[i])
            .find(|b| b.contains([x as i32, y as i32, z as i32]))
        {
            return b.material;
        }
        let shift = if self.extended { 160 } else { 0 };
        let stock = self.stock_surface_features();
        let layout_pad = stock && self.layout.as_ref().is_some_and(|r| {
            x as i32 >= r.clear_min[0]
                && (x as i32) < r.clear_max[0]
                && z as i32 >= r.clear_min[1]
                && (z as i32) < r.clear_max[1]
        });
        if let Some(r) = &self.layout {
            if let Some(b) = self
                .index
                .at(x, z)
                .blocks
                .iter()
                .rev()
                .map(|&i| &r.blocks[i])
                .find(|b| {
                    b.material != modding::water::MATERIAL
                        && b.contains([x as i32, y as i32, z as i32])
                })
            {
                return b.material;
            }
        }
        // Authored matter (and authored air cutouts) overrides the ground.
        // Large detached slabs query these cells repeatedly; road distances
        // cannot affect their material and need not be evaluated first.
        let cut = self.canyon_floor(x, z);
        let ramp = self.canyon_ramp_height(x, z);
        if let Some(height) = ramp {
            return if y as i32 >= height {
                0
            } else if y as i32 + 1 == height {
                8
            } else {
                6
            };
        }
        if cut.is_some_and(|floor| y as i32 >= floor) {
            return 0;
        }
        let road = self.road_at(x, z, 0);
        if let Some(c) = self.layout.as_ref().and_then(|r| r.course.as_ref()) {
            if (x as i32 >= c.min[0]
                && (x as i32) < c.max[0]
                && z as i32 >= c.min[1]
                && (z as i32) < c.max[1])
                || self.in_zone(x, z)
            {
                let mut h = self.road_ground(x, z, self.mound_ground(x, z)) as i32;
                for r in self.index.at(x, z).ramps.iter().map(|&i| &c.ramps[i]) {
                    if (x as i32) >= r.min[0]
                        && (x as i32) < r.max[0]
                        && (z as i32) >= r.min[2]
                        && (z as i32) < r.max[2]
                    {
                        let v = if r.axis == 0 { x as i32 } else { z as i32 };
                        let n = r.max[r.axis] - r.min[r.axis];
                        let along = if r.reverse {
                            r.max[r.axis] - v
                        } else {
                            v - r.min[r.axis]
                        };
                        h = h.max(r.min[1] + along * (r.max[1] - r.min[1]) / n);
                    }
                }
                return if (y as i32) < h {
                    if y as i32 == h - 1 {
                        range_pad_surface(x, z, road)
                    } else {
                        self.subsoil()
                    }
                } else {
                    0
                };
            }
        }
        if let Some(h) = self.zone_height(x, z) {
            return if (y as i32) < h {
                if (y as i32) + 1 == h {
                    range_pad_surface(x, z, road)
                } else {
                    self.subsoil()
                }
            } else {
                0
            };
        }
        let unit_pad = stock && self.extended && (337..415).contains(&x) && (282..322).contains(&z);
        let h = if layout_pad || unit_pad || (stock && self.extended && x < 448 && (298..387).contains(&z)) {
            self.ground_level() as u32
        } else {
            self.road_ground(x, z, self.relief_ground(x, z))
        };
        if y < h {
            let lane = stock && (322..351).contains(&z) && x < 254 + shift;
            let mountain = self.rock_mound(x, z, h);
            return if y + 1 == h {
                if lane || road {
                    8
                } else if mountain {
                    6
                } else if let Some(mat) = self.heightfield_material(x, z, h) {
                    mat
                } else {
                    7
                }
            } else if mountain && y >= self.ground_level() as u32 {
                6
            } else {
                self.subsoil()
            };
        }
        // A massive rear wall channels the gas upward and sideways.
        if self.layout.is_none()
            && (256 + shift..264 + shift).contains(&x)
            && (291..383).contains(&z)
            && y < 66
        {
            // Ribbed revetment, with a broken parapet instead of a blank slab.
            if (y < 55 || !(z / 9).is_multiple_of(3)) && (x > 257 + shift || z % 12 < 3) {
                return 3;
            }
        }
        // Hollow concrete target, with a face struck by the shell.
        if self.layout.is_none()
            && (232 + shift..250 + shift).contains(&x)
            && (321..352).contains(&z)
            && y < 45
            && (x < 236 + shift || x >= 247 + shift || !(325..348).contains(&z) || y >= 41)
        {
            return 2;
        }
        // Voxel trees are actual matter: rays, shadows and gas see the same tree.
        // Leave the vehicle, firing lane and immediate target readable.
        let cx = x / 28;
        let cz = z / 28;
        let seed = cx.wrapping_mul(73856093) ^ cz.wrapping_mul(19349663);
        let tx = cx * 28 + 8 + seed % 11;
        let tz = cz * 28 + 8 + (seed >> 7) % 11;
        let layout_tree = self.layout.as_ref().is_some_and(|r| {
            tx as i32 >= r.clear_min[0] - 10
                && (tx as i32) < r.clear_max[0] + 10
                && tz as i32 >= r.clear_min[1] - 10
                && (tz as i32) < r.clear_max[1] + 10
        });
        let unit_trees = self.extended && (328..425).contains(&tx) && (273..332).contains(&tz);
        if !layout_tree
            && !unit_trees
            && !self.road_at(tx, tz, 10)
            && self.canyon_floor(tx, tz).is_none()
            && self.canyon_ramp_height(tx, tz).is_none()
            && !(tx < 288 + shift && (298..=386).contains(&tz))
            && self.tree_selected(tx, tz, seed)
        {
            let base = self.road_ground(tx, tz, self.relief_ground(tx, tz));
            let tall = 19 + (seed >> 13) % 18;
            let dx = x as i32 - tx as i32;
            let dz = z as i32 - tz as i32;
            let dy = y as i32 - base as i32;
            if dy >= 0 && dy < tall as i32 {
                if dx.abs() <= 1 && dz.abs() <= 1 && dy < tall as i32 - 4 {
                    return 5;
                }
                let crown = tall as i32 - dy;
                let radius = (crown / 3 + (dy % 5) / 2).clamp(1, 9);
                if dy > 5 && dx * dx + dz * dz < radius * radius {
                    return 4;
                }
            }
        }
        // Small broken rocks on the shoulders, out of the firing lane. No
        // taller than the course step: a hull climbs a shoulder rock rather
        // than steering round it (ADR-275).
        if stock
            && cut.is_none()
            && ramp.is_none()
            && !road
            && !layout_pad
            && !unit_pad
            && !self.near_prepared_zone(x, z)
            && !self.natural_neck(x, z)
            && !(x < 254 + shift && (319..354).contains(&z))
        {
            let stone = (x / 13).wrapping_mul(9173) ^ (z / 13).wrapping_mul(6151);
            let dx = x as i32 % 13 - 6;
            let dz = z as i32 % 13 - 6;
            if stone.is_multiple_of(7)
                && y >= h
                && y < h + 2 + stone % 3
                && dx * dx + dz * dz < (5 - (y - h).min(4)) as i32 * 3
            {
                return 6;
            }
        }
        0
    }
}

/// The sizes of a unit's body and segments: what its box and the cells
/// a wave cell owns of it depend on besides the frozen poses.
fn body_sizes(u: &RangeUnit) -> Vec<u16> {
    let b = &u.body;
    let mut key = vec![b.vol.nx, b.vol.ny, b.vol.nz, b.turret_y];
    for seg in &b.segments {
        key.extend([seg.body.vol.nx, seg.body.vol.ny, seg.body.vol.nz]);
    }
    let mut out: Vec<u16> = key.into_iter().map(u16::from).collect();
    out.push(u16::from(u.articulated_siege()));
    out
}

/// `u` has the body sizes `sizes`, as [`body_sizes`] lists them.
fn same_sizes(u: &RangeUnit, sizes: &[u16]) -> bool {
    let b = &u.body;
    sizes.len() == 5 + 3 * b.segments.len()
        && sizes[..4] == [b.vol.nx, b.vol.ny, b.vol.nz, b.turret_y].map(u16::from)
        && b.segments.iter().enumerate().all(|(i, seg)| {
            sizes[4 + 3 * i..7 + 3 * i]
                == [seg.body.vol.nx, seg.body.vol.ny, seg.body.vol.nz].map(u16::from)
        })
        && sizes.last().copied() == Some(u16::from(u.articulated_siege()))
}

#[path = "range_contact_mask.rs"]
mod contact_mask;

#[path = "range_wave_hibernation.rs"]
pub(crate) mod wave_hibernation;

#[cfg(test)]
#[path = "range_nuclear_crater_tests.rs"]
mod nuclear_crater_tests;

pub struct Explosion {
    pub at: [i32; 3],
    origin: [i32; 3],
    cell: i32,
    offsets: Vec<[i32; 3]>,
    pub wave: Wave,
    pub queued: usize,
    // None preserves legacy/shared energy; Some reserves remaining body work.
    body_energy_mj: Option<u64>,
    /// Pure generator metadata at the impact; rebuilt after restore.
    soil_plane_y: Option<i32>,
    /// Derived from the owning battle weapon, including after restore.
    nuclear_ground: bool,
    // Next subcell/actor in the first pending contact; committed work is never replayed.
    contact_cursor: usize,
    // Stable local-cell cursor within the current coarse contact/actor.
    body_cursor: usize,
    // Cursors of contacts that yielded admission, keyed by unique wave cell.
    // The front's cursor remains in the two legacy fields above.
    contact_resumes: BTreeMap<[i32; 3], (usize, usize)>,
    // Old saved bursts finish with their original point-sampling semantics.
    point_contacts: bool,
    poses: Vec<crate::damage::Frame>,
    turret_deltas: Vec<i32>,
    turret_pitches: Vec<i32>,
    /// Segment frames of each unit when the burst began (ADR-278).
    seg_poses: Vec<Vec<crate::damage::Frame>>,
    /// Each unit's box at the frozen poses above, with the body sizes it
    /// was measured on (plan 240, F3). The poses never change during the
    /// burst; a box is measured again only if the sizes did. Derived, not
    /// saved: a loaded burst measures on its first step.
    boxes: Vec<Vec<u16>>,
    box_bounds: Vec<([i32; 3], [i32; 3])>,
    pending: std::collections::VecDeque<phys::blast::Hit>,
    /// Cells of the grid whose resistance is captured (ADR-311). The
    /// capture runs under a ceiling per tick and the wave waits for all
    /// of them, so a charge that reaches further costs more ticks rather
    /// than one longer tick.
    captured: usize,
    /// The frontier of this tick's step was already advanced, in
    /// parallel with the other waves' (ADR-681). Read and cleared by the
    /// contact step that follows in the same phase; never saved.
    frontier_ready: bool,
    /// The matter under the cells this tick's contacts visit, read ahead
    /// in parallel with the other waves (ADR-681): per cell in visiting
    /// order, a bit per subcell holding matter and the start of its
    /// materials in `solid_mats`. The world's voxels do not change while
    /// the waves step; the cache is dropped when the step ends. Never saved.
    solid: Vec<([i32; 3], contact_mask::Mask, u32)>,
    /// `solid` by cell, for visits out of the order it was read in.
    solid_index: Vec<([i32; 3], u32)>,
    solid_next: usize,
    solid_mats: Vec<u16>,
    /// Each hull's cells by the wave cell owning them, built when a
    /// contact first needs them (ADR-681): a function of the frozen poses
    /// and the body sizes, kept while the sizes hold. Never saved.
    body_maps: Vec<Option<wave_cells::BodyMap>>,
    pub(crate) hibernation: Option<wave_hibernation::WaveHibernation>,
    step_mutated: bool,
    #[cfg(test)]
    read_work: ContactReadWork,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct ContactReadWork {
    batches: usize,
    prepared_cells: usize,
    prepared_solids: usize,
    retained_cells: usize,
    retained_solids: usize,
    peak_batch: usize,
    air_cells: usize,
    confined_cells: usize,
}

impl Explosion {
    fn prepare_soil_plane(&mut self, w: &World, c: &ExplosionConfig) {
        if c.soil_depth_cost != 0 && self.soil_plane_y.is_none() {
            self.soil_plane_y = Some(soil_reference(w, self.at));
        }
    }
    fn soil_y(&self) -> i32 {
        self.soil_plane_y.unwrap_or(self.at[1])
    }
    fn crater(&self) -> Option<[i32; 3]> {
        self.nuclear_ground.then_some(self.at)
    }
    /// Each unit's box at the burst's frozen poses: as
    /// `bounds_aimed` measures it, measured once per body size.
    fn unit_boxes(&mut self, units: &[RangeUnit]) -> &[([i32; 3], [i32; 3])] {
        if self.boxes.len() < units.len() {
            self.boxes.resize_with(units.len(), Vec::new);
        }
        if self.box_bounds.len() < units.len() {
            self.box_bounds.resize(units.len(), ([0; 3], [0; 3]));
        }
        for (i, u) in units.iter().enumerate() {
            if self.boxes[i].is_empty() || !same_sizes(u, &self.boxes[i]) {
                self.box_bounds[i] = u.bounds_aimed(
                    Some(&self.poses[i]),
                    &self.seg_poses[i],
                    self.turret_deltas[i],
                    self.turret_pitches[i],
                );
                self.boxes[i] = body_sizes(u);
            }
        }
        &self.box_bounds[..units.len()]
    }
    /// Capture material resistance once. Results do not depend on how many
    /// edits the world has drained when a later piece of the wave is visited.
    pub fn new(w: &World, at: [i32; 3], c: &ExplosionConfig, units: &[RangeUnit]) -> Self {
        Self::with_damage(w, at, c, units, &SurfaceWork::new())
    }
    /// The whole grid at once. The range captures it in slices instead
    /// (ADR-311); this is the same burst with every slice already run.
    pub fn with_damage(
        w: &World,
        at: [i32; 3],
        c: &ExplosionConfig,
        units: &[RangeUnit],
        dents: &SurfaceWork,
    ) -> Self {
        let mut e = Self::begin(at, c, units);
        e.capture(w, c, units, dents, usize::MAX);
        e
    }

    /// A burst with its grid still empty. Nothing may read the grid until
    /// [`Explosion::capture`] reports it whole.
    pub fn begin(at: [i32; 3], c: &ExplosionConfig, units: &[RangeUnit]) -> Self {
        // The grid is as wide as the charge can reach through the cheapest
        // matter — a step and the matter's own cost per cell — and never
        // narrower than the data's, up to the wave's ceiling of 65 cells a
        // side; and the wave stops at the sphere inscribed in it (ADR-303).
        // A crater that met the grid's cube came out square (P-21).
        let cheapest = c
            .air_cost
            .min(c.soil_resistance)
            .min(c.concrete_resistance)
            .min(c.steel_resistance)
            .max(1);
        let half = c
            .half_cells
            .max((c.energy / (100 + cheapest)) as usize + 2)
            .min(32);
        let n = half * 2 + 1;
        let cell = c.propagation_cell_units();
        let h = half as i32 * cell;
        let origin = at.map(|v| v - h);
        Self {
            at,
            pending: Default::default(),
            contact_cursor: 0,
            body_cursor: 0,
            contact_resumes: BTreeMap::new(),
            point_contacts: false,
            poses: units.iter().map(|u| u.pose).collect(),
            turret_deltas: units.iter().map(|u| u.turret_delta).collect(),
            turret_pitches: units.iter().map(|u| u.turret_pitch).collect(),
            seg_poses: units.iter().map(|u| u.seg_frames.clone()).collect(),
            boxes: Default::default(),
            box_bounds: Default::default(),
            origin,
            cell,
            offsets: subcell_offsets(cell),
            wave: Wave::new(n, c.energy, vec![0; n * n * n]).expect("validated explosion"),
            queued: 0,
            body_energy_mj: None,
            soil_plane_y: None,
            nuclear_ground: false,
            captured: 0,
            frontier_ready: false,
            solid: Vec::new(),
            solid_index: Vec::new(),
            solid_next: 0,
            solid_mats: Vec::new(),
            body_maps: Vec::new(),
            hibernation: None,
            step_mutated: false,
            #[cfg(test)]
            read_work: ContactReadWork::default(),
        }
    }

    /// The grid still has cells to capture.
    pub fn capturing(&self) -> bool {
        let n = self.wave.size();
        self.captured < n * n * n
    }

    /// Capture up to `budget` cells, resuming where the last slice
    /// stopped, and report whether the grid is whole. Cells the inscribed
    /// sphere cuts are free and do not count against the budget: they are
    /// out of the wave's reach and cost nothing to answer.
    pub fn capture(
        &mut self,
        w: &World,
        c: &ExplosionConfig,
        units: &[RangeUnit],
        dents: &SurfaceWork,
        budget: usize,
    ) -> bool {
        self.hibernation = None;
        let units = &units[..self.roster(units.len())];
        capture::capture(self, w, c, units, dents, budget, true)
    }
    /// Units the burst knows: the roster when it began. A unit produced
    /// while it works is not in its frozen poses, and its contact cursor
    /// counts the roster it began with; the unit meets bursts that begin
    /// after it (ADR-675).
    pub(crate) fn roster(&self, units: usize) -> usize {
        self.poses.len().min(units)
    }

    /// The wave has cells still to reach or hits still to apply. The
    /// collapse layer waits for it (ADR-300), so that what it takes does
    /// not depend on how the wave is sliced across ticks.
    pub fn working(&self) -> bool {
        self.capturing() || !self.pending.is_empty() || !self.wave.finished()
    }
    /// World box the wave's field covers: inclusive minimum, exclusive maximum.
    pub(super) fn domain(&self) -> ([i32; 3], [i32; 3]) {
        let span = self.wave.size() as i32 * self.cell;
        (self.origin, self.origin.map(|v| v + span))
    }
    // Separate authoritative outputs keep world edits and material claims explicit.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        w: &mut World,
        budget: usize,
        units: &mut [RangeUnit],
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        matter: Option<&mut matter::Matter>,
    ) {
        self.step_with_room::<false>(w, budget, units, dents, changed, c, matter, None);
    }
    /// Reuse capacity only between consecutive atomic wave batches. Physics,
    /// terrain confirmation and section extraction must not run between them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step_with_room<const FAIR: bool>(
        &mut self,
        w: &mut World,
        budget: usize,
        units: &mut [RangeUnit],
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        matter: Option<&mut matter::Matter>,
        room: Option<&mut u32>,
    ) {
        self.step_with_room_observed::<FAIR>(
            w,
            budget,
            units,
            dents,
            changed,
            c,
            matter,
            room,
            &|_| {},
        );
    }
    /// Split the serial wave commit without reading a clock in SIM.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step_with_room_observed<const FAIR: bool>(
        &mut self,
        w: &mut World,
        budget: usize,
        units: &mut [RangeUnit],
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        mut matter: Option<&mut matter::Matter>,
        room: Option<&mut u32>,
        observe: &impl Fn(&'static str),
    ) {
        self.prepare_soil_plane(w, c);
        if FAIR {
            if let Some(m) = matter.as_deref_mut() {
                let cur_room = room
                    .as_deref()
                    .copied()
                    .unwrap_or_else(|| m.peek_claim_room());
                if self.can_skip_hibernated(w, m, units, c, m.remaining_mj, cur_room, budget) {
                    if room.is_none() {
                        let _ = m.claim_room();
                    }
                    observe("physics_wave_claims_begin");
                    self.apply_hibernated_step(budget, units, Some(m));
                    observe("physics_wave_claims_end");
                    observe("physics_wave_contact_release_begin");
                    observe("physics_wave_contact_release_end");
                    observe("physics_wave_body_join_begin");
                    observe("physics_wave_body_join_end");
                    return;
                }
            }
        }
        self.hibernation = None;
        self.step_mutated = false;
        let min_hib_budget = self
            .pending
            .len()
            .saturating_add(usize::from(self.nuclear_ground));
        let probe = if FAIR
            && matter.is_some()
            && !self.capturing()
            && self.wave.finished()
            && !self.pending.is_empty()
            && budget >= min_hib_budget
        {
            Some(wave_hibernation::WaveHibernationProbe::begin(
                self,
                w,
                dents,
                changed,
                matter.as_deref().unwrap(),
            ))
        } else {
            None
        };
        observe("physics_wave_claims_begin");
        let n = self.roster(units.len());
        let roster_units = &mut units[..n];
        if let Some(m) = matter.as_deref_mut() {
            if let Some(room) = room.as_deref() {
                m.begin_body_batch_with_room(*room);
            } else {
                m.begin_body_batch();
            }
        }
        self.step_inner::<FAIR>(
            w,
            budget,
            roster_units,
            dents,
            changed,
            c,
            matter.as_deref_mut(),
        );
        observe("physics_wave_claims_end");
        observe("physics_wave_contact_release_begin");
        self.drop_contacts();
        observe("physics_wave_contact_release_end");
        observe("physics_wave_body_join_begin");
        if let Some(m) = matter {
            let remaining = m.finish_body_batch();
            if let Some(room) = room {
                *room = remaining;
            }
            if let Some(probe) = probe {
                probe.finish(self, w, units, dents, changed, c, m, remaining);
            }
        }
        observe("physics_wave_body_join_end");
    }
    /// Read ahead the matter under the cells the next fair step of
    /// `budget` visits (ADR-681). Read-only on the world; the contact
    /// step that follows uses it and drops it.
    ///
    /// `spent` is the wave's matter, preset and energy when its contacts
    /// claim matter: a cell the wave has no energy for at the start of
    /// the step costs its visit alone, as the step walks it (energy only
    /// falls during a step, so such a cell is spent when it is visited
    /// too). Batches of cells are read in parallel and laid out in
    /// visiting order. What is read is the world's matter only: how far
    /// ahead the cache reaches never changes what a visit finds.
    #[cfg(test)]
    pub(crate) fn read_contacts(&mut self, w: &World, budget: usize) {
        self.read_contacts_with(w, budget, &[], None);
    }
    /// [`Explosion::read_contacts`] with the hulls, whose cells each read
    /// wave cell owns are mapped too, and with the wave's matter, preset
    /// and energy when its claims pay (`spent`).
    #[cfg(test)]
    pub(crate) fn read_contacts_with(
        &mut self,
        w: &World,
        budget: usize,
        units: &[RangeUnit],
        spent: Option<(&matter::Matter, &ExplosionConfig, u64)>,
    ) {
        self.read_contacts_observed(w, budget, units, spent, &|_| {});
    }
    pub(crate) fn read_contacts_observed(
        &mut self,
        w: &World,
        budget: usize,
        units: &[RangeUnit],
        spent: Option<(&matter::Matter, &ExplosionConfig, u64)>,
        observe: &impl Fn(&'static str),
    ) {
        self.read_contacts_inner::<1>(w, budget, units, spent, observe);
    }
    // Policy 0 is the previous implementation, instantiated only by tests.
    // Policy 1 bounds physical read-ahead; policy 2 measures an adaptive variant.
    fn read_contacts_inner<const POLICY: u8>(
        &mut self,
        w: &World,
        budget: usize,
        units: &[RangeUnit],
        spent: Option<(&matter::Matter, &ExplosionConfig, u64)>,
        observe: &impl Fn(&'static str),
    ) {
        self.drop_contacts();
        #[cfg(test)]
        {
            self.read_work = ContactReadWork::default();
        }
        // A wave with no share of the tick's contacts visits nothing.
        if budget == 0 || self.pending.is_empty() {
            return;
        }
        if let Some((_, c, _)) = spent {
            self.prepare_soil_plane(w, c);
        }
        observe("physics_wave_read_ground_begin");
        let offsets = std::mem::take(&mut self.offsets);
        let result = (|| {
            // A step visits at most this many cells, in about this order: the
            // billable prefix of the queue, except that a step with contacts
            // to resume visits those still owing body work first
            // (`prefer_body_contacts`), which only a hull near the field can.
            // Read in another order, the cells are found all the same, by the
            // index below; a cell not read is read when visited.
            let visits = self.pending.len().min(budget);
            let roster = &units[..self.roster(units.len())];
            let _ = self.unit_boxes(roster);
            let near_boxes = self.near_boxes(&self.box_bounds[..roster.len()]);
            let order: Vec<phys::blast::Hit> =
                if self.contact_resumes.is_empty() || near_boxes.is_empty() {
                    self.pending.range(..visits).copied().collect()
                } else {
                    let count = roster.len();
                    let mut first: Vec<phys::blast::Hit> = Vec::new();
                    let mut rest: Vec<phys::blast::Hit> = Vec::new();
                    for (k, hit) in self.pending.iter().enumerate() {
                        if self.owes_body_work(hit, k == 0, &near_boxes, count) {
                            first.push(*hit);
                        } else if rest.len() < visits {
                            rest.push(*hit);
                        }
                    }
                    first.extend(rest);
                    first.truncate(visits);
                    first
                };
            let mut left_mj = spent.map(|(_, _, energy)| self.ground_share(energy));
            let mut prices = Prices::default();
            let (origin, edge) = (self.origin, self.cell);
            let crater = self.crater();
            let soil_y = self.soil_y();
            let scale = (edge as usize).pow(3).max(8);
            // Inline masks (up to 4^3 voxels) retain the previous packing. Large
            // cells price material preparation by physical volume, not grid cells.
            let coarse = scale > u64::BITS as usize;
            observe(if coarse {
                "physics_wave_read_coarse_begin"
            } else {
                "physics_wave_read_fine_begin"
            });
            let chunk = if POLICY == 0 || (POLICY == 1 && !coarse) {
                READ_CHUNK
            } else if POLICY == 1 {
                (16_384 / scale).clamp(1, READ_CHUNK)
            } else {
                (READ_CHUNK * 8).div_ceil(scale).clamp(1, READ_CHUNK)
            };
            let batch_limit = if POLICY == 1 && coarse {
                (262_144 / scale).clamp(4, READ_BATCH)
            } else {
                READ_BATCH
            };
            // Keep a small physical batch parallel even when one coarse cell
            // exceeds the logical budget. Four cells cap the read-ahead at 2 MiB
            // of material for 64^3 cells, while 9^3 siege cells coalesce into
            // 256..512 KiB batches instead of ~1300 four-cell fork-joins.
            let batch_min = if POLICY == 1 && coarse {
                (131_072 / scale).clamp(4, batch_limit)
            } else {
                chunk
            };
            let mut estimated = if POLICY == 0 || (POLICY == 1 && !coarse) {
                8
            } else {
                scale
            };
            // If every registered solid material is unaffordable at the read's
            // conservative energy estimate, sufficiently strong contacts cost only
            // their visit. Skip the whole-domain candidate scan while the live
            // share can still afford the costliest registered ground material.
            let spent_bounds = if POLICY == 1 && crater.is_none() {
                spent.and_then(|(m, c, live)| {
                    (self.ground_share(live) < economy_max_ground_price(m, c))
                        .then(|| unpaid_bounds(m, c, w, self.domain()))
                        .flatten()
                })
            } else {
                None
            };
            // The same pace as the visits: a cell and each voxel of matter in
            // it, unless the cell is spent.
            let mut left = budget;
            let mut next = 0;
            let wave_n = self.wave.size();
            let mut col_ceilings = vec![i32::MIN; wave_n * wave_n];
            'read: while left > 0 && next < visits {
                observe("physics_wave_read_proofs_begin");
                if POLICY == 1 {
                    // Proven air or completely confined soil costs only its
                    // ordered visit. No material payload is needed for either.
                    while left > 0 && next < visits {
                        let hit = order[next];
                        let p = std::array::from_fn(|a| origin[a] + hit.cell[a] * edge);
                        let confined = spent.is_some_and(|(_, c, _)| {
                            confined_soil_box_cached(
                                w,
                                p,
                                edge,
                                hit.cell,
                                wave_n,
                                &mut col_ceilings,
                                hit.pressure,
                                soil_y,
                                crater,
                                c,
                            )
                        });
                        if !confined
                            && !cell_has_no_solid_cached(
                                w,
                                p,
                                edge,
                                hit.cell,
                                wave_n,
                                &mut col_ceilings,
                            )
                        {
                            break;
                        }
                        self.solid.push((
                            hit.cell,
                            contact_mask::Mask::default(),
                            if confined {
                                CONFINED_SOIL
                            } else {
                                self.solid_mats.len() as u32
                            },
                        ));
                        next += 1;
                        left -= 1;
                        #[cfg(test)]
                        {
                            self.read_work.prepared_cells += 1;
                            self.read_work.air_cells += usize::from(!confined);
                            self.read_work.confined_cells += usize::from(confined);
                        }
                    }
                    if left == 0 || next == visits {
                        observe("physics_wave_read_proofs_end");
                        break;
                    }
                }
                // Every cell costs at least its visit: no batch reaches past
                // what is left to bill, and a batch read past the last billed
                // cell is not kept (review 252: only the billable prefix).
                let packed = (visits - next)
                    .min(left)
                    .min((left / 8).clamp(READ_CHUNK, READ_BATCH));
                let mut unpriced_run = 0;
                if let (Some((m, c, live)), Some(global)) = (spent, spent_bounds) {
                    for hit in &order[next..next + packed] {
                        let p = std::array::from_fn(|a| origin[a] + hit.cell[a] * edge);
                        let (price, work) =
                            if self.ground_share(live) < global.0 && hit.pressure >= global.1 {
                                global
                            } else {
                                unpaid_bounds(m, c, w, (p, p.map(|v| v + edge))).unwrap_or(global)
                            };
                        if self.ground_share(live) >= price
                            || hit.pressure
                                < work.max(terrain_work(1, p[1].max(0), self.soil_y(), c))
                        {
                            break;
                        }
                        unpriced_run += 1;
                    }
                }
                // An estimated budget can run out early on deferred claims.
                // Only an already-unaffordable live share can omit materials;
                // otherwise retain parallel material reads instead of falling
                // back to thousands of serial reads during application.
                let unpriced = unpriced_run > 0;
                // An exhausted estimate may still have live money when earlier
                // claims deferred. Only occupancy-only batches are cheap enough
                // to grow to a proven run; material reads keep their physical bound.
                let batch = if unpriced {
                    unpriced_run
                } else {
                    (visits - next)
                        .min(left)
                        .min((left / estimated).clamp(batch_min, batch_limit))
                };
                let task_chunk = if unpriced { READ_CHUNK } else { chunk };
                let hits = &order[next..next + batch];
                next += batch;
                observe("physics_wave_read_proofs_end");
                observe("physics_wave_read_payload_begin");
                observe(if unpriced {
                    "physics_wave_read_bits_begin"
                } else {
                    "physics_wave_read_materials_begin"
                });
                let parts: Vec<ContactReadPart> = hits
                    .par_chunks(task_chunk)
                    .map(|chunk| {
                        let mut masks = Vec::with_capacity(chunk.len());
                        let mut mats = Vec::new();
                        let mut kinds = Vec::new();
                        for hit in chunk {
                            let start = mats.len();
                            let crater_mask = if !unpriced {
                                spent.and_then(|(_, c, _)| {
                                    crater.and_then(|at| {
                                        let p =
                                            std::array::from_fn(|a| origin[a] + hit.cell[a] * edge);
                                        read_crater_cell_into(
                                            w,
                                            p,
                                            edge,
                                            hit.pressure,
                                            soil_y,
                                            at,
                                            c,
                                            &mut mats,
                                        )
                                    })
                                })
                            } else {
                                None
                            };
                            let direct_soil = crater_mask.is_some();
                            let mut mask = if let Some(mask) = crater_mask {
                                mask
                            } else if unpriced {
                                read_occupancy(w, origin, edge, hit.cell)
                            } else {
                                read_cell_into(w, origin, edge, hit.cell, &offsets, &mut mats)
                            };
                            if let Some((_, c, _)) =
                                spent.filter(|_| crater.is_some() && !unpriced && !direct_soil)
                            {
                                let p: [i32; 3] =
                                    std::array::from_fn(|a| origin[a] + hit.cell[a] * edge);
                                // Horizontal work is invariant down a column.
                                // Compute it edge^2 times instead of edge^3, then
                                // perform only a multiply/add per soil voxel.
                                let columns: Vec<_> = (0..edge)
                                    .flat_map(|z| (0..edge).map(move |x| [p[0] + x, 0, p[2] + z]))
                                    .map(|q| nuclear_soil_column(q, crater.unwrap(), c))
                                    .collect();
                                let mut kept = contact_mask::Mask::for_voxels(scale);
                                let mut write = start;
                                for (rank, subcell) in mask.ranked_from(0) {
                                    let mat = mats[start + rank];
                                    let q: [i32; 3] =
                                        std::array::from_fn(|a| p[a] + offsets[subcell][a]);
                                    let silent = matches!(mat, 1 | 7 | 8)
                                        && soil_contact_pressure(
                                            hit.pressure,
                                            if c.soil_depth_cost == 0 {
                                                0
                                            } else if c.soil_crater.is_none() {
                                                let o = offsets[subcell];
                                                soil_confinement(q[1], soil_y, c).saturating_add(
                                                    columns[(o[2] * edge + o[0]) as usize].0,
                                                )
                                            } else {
                                                let o = offsets[subcell];
                                                nuclear_column_load(
                                                    columns[(o[2] * edge + o[0]) as usize],
                                                    q[1],
                                                    soil_y,
                                                )
                                            },
                                            mat,
                                            true,
                                            c,
                                        ) == 0;
                                    if !silent {
                                        kept.insert(subcell);
                                        mats[write] = mat;
                                        write += 1;
                                    }
                                }
                                mats.truncate(write);
                                mask = kept;
                            }
                            masks.push(mask);
                            if coarse && !unpriced && spent.is_some() {
                                kinds.push(material_kinds(&mats[start..]));
                            }
                        }
                        ContactReadPart { masks, mats, kinds }
                    })
                    .collect();
                observe("physics_wave_read_payload_end");
                observe(if unpriced {
                    "physics_wave_read_bits_end"
                } else {
                    "physics_wave_read_materials_end"
                });
                #[cfg(test)]
                {
                    self.read_work.batches += 1;
                    self.read_work.prepared_cells += hits.len();
                    self.read_work.prepared_solids +=
                        parts.iter().map(|p| p.mats.len()).sum::<usize>();
                    self.read_work.peak_batch = self.read_work.peak_batch.max(hits.len());
                }
                let before = left;
                let mut k = 0;
                observe("physics_wave_read_pack_begin");
                let add_mats: usize = parts.iter().map(|p| p.mats.len()).sum();
                self.solid.reserve(hits.len());
                self.solid_mats.reserve(add_mats);
                for ContactReadPart { masks, mats, kinds } in parts {
                    let mut start = self.solid_mats.len();
                    self.solid_mats.extend_from_slice(&mats);
                    for (local, mask) in masks.into_iter().enumerate() {
                        if left == 0 {
                            self.solid_mats.truncate(start);
                            observe("physics_wave_read_pack_end");
                            break 'read;
                        }
                        let hit = hits[k];
                        k += 1;
                        let count = mask.count_ones() as usize;
                        if unpriced {
                            // Store occupancy only, and recheck the live proof at use.
                            self.solid.push((hit.cell, mask, UNPRICED));
                            left -= 1;
                            continue;
                        }
                        self.solid.push((hit.cell, mask, start as u32));
                        let cell_mats = &self.solid_mats[start..start + count];
                        start += count;
                        let mut worked = count;
                        if let (Some((m, c, _)), Some(left_mj)) = (spent, left_mj.as_mut()) {
                            if crater.is_none()
                                && spent_cell(
                                    m,
                                    c,
                                    hit.pressure,
                                    kinds.get(local).map_or(cell_mats, Vec::as_slice),
                                    *left_mj,
                                    [(origin[1] + hit.cell[1] * edge).max(0), self.soil_y()],
                                    origin[1] + (hit.cell[1] + 1) * edge - 1,
                                )
                            {
                                worked = 0;
                            } else if c.material_energy_j > 0 {
                                // Spend as the claims would, so that a wave whose
                                // energy runs out within the step is read ahead
                                // over the spent cells it walks after that. The
                                // estimate pays for claims that will wait too,
                                // so it runs out no later than the wave does.
                                for &mat in cell_mats {
                                    let price = prices.get(m, c, mat);
                                    if hit.pressure >= material_work(mat, c) && price <= *left_mj {
                                        *left_mj -= price;
                                    }
                                }
                            }
                        }
                        left -= left.min(1 + worked);
                    }
                }
                if POLICY == 2 {
                    estimated = (before - left).div_ceil(k).max(8);
                }
                observe("physics_wave_read_pack_end");
            }
            #[cfg(test)]
            {
                self.read_work.retained_cells = self.solid.len();
                self.read_work.retained_solids = self.solid_mats.len();
            }
            observe(if coarse {
                "physics_wave_read_coarse_end"
            } else {
                "physics_wave_read_fine_end"
            });
            observe("physics_wave_read_ground_end");
            if !self.point_contacts {
                observe("physics_wave_body_map_begin");
                self.read_bodies(units);
                observe("physics_wave_body_map_end");
            }
        })();
        self.offsets = offsets;
        result
    }
    /// The body cells each cell read ahead owns of every hull whose frozen
    /// box meets it, as the contact step asks for them: a function of the
    /// frozen poses and the body sizes alone, computed in parallel.
    fn read_bodies(&mut self, units: &[RangeUnit]) {
        let units = &units[..self.roster(units.len())];
        if units.is_empty() || self.solid.is_empty() {
            return;
        }
        let (domain_lo, domain_hi) = self.domain();
        let boxes = self.unit_boxes(units);
        let near: Vec<usize> = (0..units.len())
            .filter(|&i| {
                let (lo, hi) = boxes[i];
                (0..3).all(|a| domain_lo[a] <= hi[a] && domain_hi[a] > lo[a])
            })
            .collect();
        let boxes = &self.box_bounds[..units.len()];
        if near.is_empty() {
            return;
        }
        let (origin, edge) = (self.origin, self.cell);
        let grid = wave_cells::Grid {
            origin,
            edge,
            n: self.wave.size(),
        };
        // Hulls whose box meets a cell read ahead and whose map is missing
        // or was built at other body sizes.
        self.body_maps.resize_with(units.len(), || None);
        let wanted: Vec<usize> = near
            .into_iter()
            .filter(|&i| {
                if self.body_maps[i]
                    .as_ref()
                    .is_some_and(|m| same_sizes(&units[i], &m.sizes))
                {
                    return false;
                }
                let (lo, hi) = boxes[i];
                let (first, last) = grid.overlapping_cells(lo, hi);
                self.solid
                    .iter()
                    .any(|&(cell, _, _)| (0..3).all(|a| cell[a] >= first[a] && cell[a] <= last[a]))
            })
            .collect();
        if wanted.is_empty() {
            return;
        }
        let (poses, seg_poses) = (&self.poses, &self.seg_poses);
        let (deltas, pitches) = (&self.turret_deltas, &self.turret_pitches);
        let maps: Vec<Option<wave_cells::BodyMap>> = wanted
            .par_iter()
            .map(|&i| {
                let frames =
                    HitFrames::new(&units[i], poses[i], &seg_poses[i], deltas[i], pitches[i]);
                frames.body_map(
                    &units[i],
                    &poses[i],
                    &seg_poses[i],
                    grid,
                    body_sizes(&units[i]),
                )
            })
            .collect();
        for (i, map) in wanted.into_iter().zip(maps) {
            self.body_maps[i] = map;
        }
    }
    /// The ground's share of `energy`, as `claim_energy` gives it.
    fn ground_share(&self, energy: u64) -> u64 {
        match self.body_energy_mj {
            Some(reserved) => energy.saturating_sub(reserved),
            None => energy,
        }
    }
    fn drop_contacts(&mut self) {
        self.solid.clear();
        self.solid_index.clear();
        self.solid_next = 0;
        self.solid_mats.clear();
    }
    /// Read a cell's matter: a bit per subcell holding some, and where its
    /// materials start in `solid_mats`.
    fn read_cell(
        &mut self,
        w: &World,
        cell: [i32; 3],
        offsets: &[[i32; 3]],
    ) -> (contact_mask::Mask, usize) {
        let start = self.solid_mats.len();
        let mask = read_cell_into(
            w,
            self.origin,
            self.cell,
            cell,
            offsets,
            &mut self.solid_mats,
        );
        (mask, start)
    }
    /// Every voxel of matter in the cell would refuse the wave's claim for
    /// want of energy, and none is a dent: its ground contacts change
    /// nothing, and the wave does not walk them (ADR-681).
    fn unpaid_contact_at(
        w: &World,
        c: &ExplosionConfig,
        share_opt: Option<(&matter::Matter, u64)>,
        p: [i32; 3],
        cell_w: i32,
        soil_y: i32,
        pressure: u32,
        global: Option<(u64, u32)>,
    ) -> bool {
        let Some((m, share)) = share_opt else {
            return false;
        };
        let enough = |(price, work): (u64, u32)| {
            share < price && pressure >= work.max(terrain_work(1, p[1].max(0), soil_y, c))
        };
        global.is_some_and(enough)
            || unpaid_bounds(m, c, w, (p, p.map(|v| v + cell_w))).is_some_and(enough)
    }
    fn ground_spent(
        &self,
        matter: Option<&matter::Matter>,
        c: &ExplosionConfig,
        pressure: u32,
        mask: &contact_mask::Mask,
        start: usize,
        floor: i32,
    ) -> bool {
        if start == UNPRICED as usize {
            return true;
        }
        if self.nuclear_ground {
            return false;
        }
        let Some(m) = matter else {
            return false;
        };
        let left = self.ground_share(m.remaining_mj);
        spent_cell(
            m,
            c,
            pressure,
            &self.solid_mats[start..start + mask.count_ones() as usize],
            left,
            [floor.max(0), self.soil_y()],
            floor + self.cell - 1,
        )
    }
    fn ground_silent(
        &self,
        c: &ExplosionConfig,
        pressure: u32,
        mask: &contact_mask::Mask,
        start: usize,
        p: [i32; 3],
    ) -> bool {
        start == CONFINED_SOIL as usize
            || (start != UNPRICED as usize
                && c.soil_depth_cost != 0
                && pressure <= soil_box_confinement(p, self.cell, self.soil_y(), self.crater(), c)
                && self.solid_mats[start..start + mask.count_ones() as usize]
                    .iter()
                    .all(|m| matches!(m, 1 | 7 | 8)))
    }
    /// The matter of the cell being visited: as read ahead when it is the
    /// next one read (or a few further on, past a cell that yielded before
    /// its ground), else read now.
    #[cfg(test)]
    fn solid_cell(
        &mut self,
        w: &World,
        cell: [i32; 3],
        offsets: &[[i32; 3]],
        unpaid: bool,
        confined: bool,
    ) -> (contact_mask::Mask, usize) {
        self.solid_cell_lazy(w, cell, offsets, || unpaid, || confined)
    }
    fn solid_cell_lazy(
        &mut self,
        w: &World,
        cell: [i32; 3],
        offsets: &[[i32; 3]],
        unpaid: impl FnOnce() -> bool,
        confined: impl FnOnce() -> bool,
    ) -> (contact_mask::Mask, usize) {
        let end = (self.solid_next + 4).min(self.solid.len());
        for k in self.solid_next..end {
            let (c, mask, start) = self.solid[k].clone();
            if c == cell {
                self.solid_next = k + 1;
                return if (start == UNPRICED && !unpaid())
                    || (start == CONFINED_SOIL && !confined())
                {
                    self.read_cell(w, cell, offsets)
                } else {
                    (mask, start as usize)
                };
            }
        }
        // Canonical visits normally consume the read-ahead in order. Build
        // the lookup only when a deferred/reordered contact needs it.
        if self.solid_index.is_empty() && !self.solid.is_empty() {
            self.solid_index = self
                .solid
                .iter()
                .enumerate()
                .map(|(k, &(cell, _, _))| (cell, k as u32))
                .collect();
            self.solid_index.sort_unstable();
        }
        if let Ok(i) = self.solid_index.binary_search_by_key(&cell, |e| e.0) {
            let k = self.solid_index[i].1 as usize;
            let (_, mask, start) = self.solid[k].clone();
            self.solid_next = k + 1;
            return if (start == UNPRICED && !unpaid())
                || (start == CONFINED_SOIL && !confined())
            {
                self.read_cell(w, cell, offsets)
            } else {
                (mask, start as usize)
            };
        }
        self.read_cell(w, cell, offsets)
    }
    /// Advance the frontier by the heap pops a fair step of `budget` would
    /// take before its contacts: a function of this wave alone, so waves
    /// advance theirs in parallel (ADR-681). The contact step that follows
    /// does not advance again.
    ///
    /// A cell the frontier finds empty, with no matter in the world and
    /// no hull's frozen box reaching it, has nothing to contact: it is not
    /// queued for a visit (ADR-681).
    #[cfg(test)]
    pub(crate) fn advance_frontier(&mut self, budget: usize, w: &World, units: &[RangeUnit]) {
        self.advance_frontier_observed(budget, w, units, &|_| {});
    }
    pub(crate) fn advance_frontier_observed(
        &mut self,
        budget: usize,
        w: &World,
        units: &[RangeUnit],
        observe: &impl Fn(&'static str),
    ) {
        self.frontier_ready = true;
        if budget == 0 {
            return;
        }
        // Only the roster the burst began with (ADR-675).
        let units = &units[..self.roster(units.len())];
        let room = budget.saturating_sub(self.pending.len());
        observe("physics_wave_heap_begin");
        let hits = self.wave.advance_contacts(room);
        observe("physics_wave_heap_end");
        observe("physics_wave_filter_begin");
        let (domain_lo, domain_hi) = self.domain();
        let boxes = self.unit_boxes(units);
        let near: Vec<([i32; 3], [i32; 3])> = boxes
            .iter()
            .copied()
            .filter(|(lo, hi)| (0..3).all(|a| domain_lo[a] <= hi[a] && domain_hi[a] > lo[a]))
            .collect();
        let near_bounds = near.iter().copied().reduce(|(alo, ahi), (blo, bhi)| {
            (
                std::array::from_fn(|a| alo[a].min(blo[a])),
                std::array::from_fn(|a| ahi[a].max(bhi[a])),
            )
        });
        let (origin, edge) = (self.origin, self.cell);
        let wave_n = self.wave.size();
        let mut col_ceilings = vec![i32::MIN; wave_n * wave_n];
        if hits.len() >= 1024 && edge >= 16 && wave_n > 0 {
            let mut wanted = vec![false; wave_n * wave_n];
            for hit in &hits {
                let y = origin[1] + hit.cell[1] * edge;
                if y + edge > 0
                    && y.max(0) < w.ny as i32
                    && hit.cell[0] >= 0
                    && hit.cell[2] >= 0
                    && (hit.cell[0] as usize) < wave_n
                    && (hit.cell[2] as usize) < wave_n
                {
                    wanted[hit.cell[2] as usize * wave_n + hit.cell[0] as usize] = true;
                }
            }
            col_ceilings
                .par_chunks_mut(wave_n)
                .enumerate()
                .for_each(|(cz, row)| {
                    let z0 = (origin[2] + cz as i32 * edge).max(0);
                    let z1 = (origin[2] + (cz as i32 + 1) * edge).min(w.nz as i32);
                    for (cx, slot) in row.iter_mut().enumerate() {
                        if !wanted[cz * wave_n + cx] {
                            continue;
                        }
                        let x0 = (origin[0] + cx as i32 * edge).max(0);
                        let x1 = (origin[0] + (cx as i32 + 1) * edge).min(w.nx as i32);
                        *slot = if x0 >= x1 || z0 >= z1 {
                            0
                        } else {
                            w.column_box_ceiling([x0 as u32, z0 as u32], [x1 as u32, z1 as u32])
                                as i32
                        };
                    }
                });
        }
        self.pending.extend(hits.into_iter().filter(|hit| {
            let p: [i32; 3] = std::array::from_fn(|a| origin[a] + hit.cell[a] * edge);
            !cell_is_air_cached(w, p, edge, hit.cell, wave_n, &mut col_ceilings)
                || near_bounds.is_some_and(|(ulo, uhi)| {
                    (0..3).all(|a| p[a] <= uhi[a] && p[a] + edge > ulo[a])
                        && near
                            .iter()
                            .any(|(lo, hi)| (0..3).all(|a| p[a] <= hi[a] && p[a] + edge > lo[a]))
                })
        }));
        self.frontier_ready = true;
        observe("physics_wave_filter_end");
    }
    #[allow(clippy::too_many_arguments)]
    fn step_inner<const FAIR: bool>(
        &mut self,
        w: &mut World,
        budget: usize,
        units: &mut [RangeUnit],
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        matter: Option<&mut matter::Matter>,
    ) {
        self.step_contacts::<true, FAIR>(w, budget, units, dents, changed, c, matter);
    }
    #[allow(clippy::too_many_arguments)]
    fn step_contacts<const LAZY_GEOMETRY: bool, const FAIR: bool>(
        &mut self,
        w: &mut World,
        budget: usize,
        units: &mut [RangeUnit],
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        mut matter: Option<&mut matter::Matter>,
    ) {
        let advanced = std::mem::take(&mut self.frontier_ready);
        if !LAZY_GEOMETRY || !FAIR {
            self.step_mutated = true;
        }
        if FAIR && budget == 0 {
            return;
        }
        // Keep the pressure frontier moving past deferred material contacts,
        // but do not grow an unbounded retry backlog. The existing work slice
        // bounds both new heap pops and contacts revisited in this call.
        if FAIR {
            if !advanced {
                let room = budget.saturating_sub(self.pending.len());
                self.pending.extend(self.wave.advance_contacts(room));
            }
        } else if self.pending.is_empty() {
            self.pending.extend(self.wave.advance_contacts(budget));
        }
        if FAIR && !self.contact_resumes.is_empty() {
            self.yield_contact();
        }
        let mut visits = if !FAIR {
            self.pending.len()
        } else {
            self.pending.len().min(budget)
        };
        // The pace of a fair step (ADR-681): a cell visited and each voxel
        // of matter its ground contacts work spend the same budget.
        let mut work = if FAIR { budget } else { usize::MAX };
        let edge = self.cell as usize;
        let actors = units.len() + 1;
        let resume_ground = !self.pending.is_empty()
            && self.body_cursor == 0
            && self.contact_cursor % actors == units.len();
        if let Some(m) = matter.as_deref_mut() {
            m.admission.wave_geometry[2] += u64::from(resume_ground);
        }
        // This cursor has already passed every unit for the current subcell.
        // Retry its live ground contact before rebuilding any unit transforms.
        // The test-only eager instantiation exercises the old preparation order.
        if LAZY_GEOMETRY
            && resume_ground
            && (!FAIR || self.pending.len() == 1)
            && !(FAIR && self.nuclear_ground)
        {
            let hit = self.pending.front().copied().unwrap();
            let subcell = self.contact_cursor / actors;
            let p = std::array::from_fn::<_, 3, _>(|a| self.origin[a] + hit.cell[a] * self.cell);
            let o = self.offsets[subcell];
            let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
            let mat = material(w, q);
            if !self.ground_contact_known(
                w,
                q,
                mat,
                hit.pressure,
                dents,
                changed,
                c,
                matter.as_deref_mut(),
            ) {
                if let Some(m) = matter.as_deref_mut() {
                    m.admission.wave_geometry[3] += 1;
                }
                return;
            }
            if FAIR && !self.point_contacts && mat != 0 {
                work = work.saturating_sub(1).max(1);
            }
            self.contact_cursor += 1;
            if self.contact_cursor == edge.pow(3) * actors {
                self.finish_contact();
            }
            if self.pending.is_empty() {
                if let Some(m) = matter.as_deref_mut() {
                    m.admission.wave_geometry[3] += 1;
                }
                return;
            }
        }
        // A heap slice can advance without reaching any material contact.
        // There is no geometry to prepare, even while the frontier remains live.
        if LAZY_GEOMETRY && self.pending.is_empty() {
            return;
        }
        // Saved cursors can prove that every unit contact has already paid
        // its prefix. The remaining terrain still runs under the same quota;
        // no broad phase or body-priority partition can change this queue.
        if LAZY_GEOMETRY && self.only_ground_contacts(units.len()) {
            self.step_ground_contacts::<FAIR>(
                w,
                [visits, work],
                units.len(),
                dents,
                changed,
                c,
                matter.as_deref_mut(),
            );
            return;
        }
        if let Some(m) = matter.as_deref_mut() {
            m.admission.wave_geometry[0] += 1;
            if !LAZY_GEOMETRY {
                m.admission.wave_geometry[1] += units.len() as u64;
            }
        }
        // Bounds still cover the complete frozen roster. Narrow-phase maps
        // are built only for actors whose contacts actually reach the body.
        // The eager test instantiation remains an independent reference.
        let mut queries: Vec<Option<HitFrames>> = units
            .iter()
            .enumerate()
            .map(|(i, u)| {
                (!LAZY_GEOMETRY).then(|| {
                    HitFrames::new(
                        u,
                        self.poses[i],
                        &self.seg_poses[i],
                        self.turret_deltas[i],
                        self.turret_pitches[i],
                    )
                })
            })
            .collect();
        let _ = self.unit_boxes(units);
        if FAIR && !self.contact_resumes.is_empty() {
            self.prefer_body_contacts(units.len());
        }
        // For each coarse wave cell, skip actors whose complete frozen box
        // cannot intersect it. Keep the canonical contact cursor and actor
        // order: a deferred material claim resumes at exactly the same hit.
        // Only bodies whose box meets the field's domain can meet one of
        // its cells: the rest are left out of the per-cell test once.
        let (domain_lo, domain_hi) = self.domain();
        let near: Vec<usize> = (0..units.len())
            .filter(|&i| {
                let (lo, hi) = self.box_bounds[i];
                (0..3).all(|a| domain_lo[a] <= hi[a] && domain_hi[a] > lo[a])
            })
            .collect();
        let mut here: Vec<usize> = Vec::new();
        let offsets = std::mem::take(&mut self.offsets);
        let result = (|| {
            let mut contacts = Vec::new();
            let max_price = matter
                .as_deref()
                .map_or(0, |m| economy_max_ground_price(m, c));
            let unpaid_bounds = matter.as_deref().and_then(|m| {
                (self.ground_share(m.remaining_mj) < max_price)
                    .then(|| unpaid_bounds(m, c, w, self.domain()))
                    .flatten()
            });
            'contact: while visits > 0 && work > 0 {
                let Some(hit) = self.pending.front().copied() else {
                    break;
                };
                visits -= 1;
                work -= 1;
                let p =
                    std::array::from_fn::<_, 3, _>(|a| self.origin[a] + hit.cell[a] * self.cell);
                let ground = units.len();
                here.clear();
                if self.point_contacts || self.contact_cursor < ground {
                    here.extend(near.iter().copied().filter(|&i| {
                        let (lo, hi) = self.box_bounds[i];
                        (0..3).all(|a| p[a] <= hi[a] && p[a] + self.cell > lo[a])
                    }));
                }
                // The first actor at or after `k` whose box meets this cell;
                // the ground, numbered after every body, when none does.
                let next_actor =
                    |k: usize| here.iter().copied().find(|&i| i >= k).unwrap_or(ground);
                while self.contact_cursor < edge.pow(3) * actors {
                    let subcell = self.contact_cursor / actors;
                    let actor = if self.body_cursor > 0 {
                        // A segment may have detached during pool pressure. Finish
                        // its stable cursor before using the live broad phase.
                        self.contact_cursor % actors
                    } else {
                        next_actor(self.contact_cursor % actors)
                    };
                    self.contact_cursor = subcell * actors + actor;
                    let o = offsets[subcell];
                    let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                    // Advance only after successful application or an unaffordable
                    // hit. Pool pressure retries this exact actor on the next tick.
                    if let Some(u) = units.get_mut(actor) {
                        // New bursts visit local voxel centres once per coarse
                        // contact, not world-grid samples once per subcell.
                        if !self.point_contacts && subcell != 0 {
                            self.contact_cursor += 1;
                            continue;
                        }
                        let (lo, hi) = self.box_bounds[actor];
                        if self.point_contacts && (0..3).any(|a| q[a] < lo[a] || q[a] > hi[a]) {
                            self.contact_cursor += 1;
                            continue;
                        }
                        contacts.clear();
                        if queries[actor].is_none() {
                            queries[actor] = Some(HitFrames::new(
                                u,
                                self.poses[actor],
                                &self.seg_poses[actor],
                                self.turret_deltas[actor],
                                self.turret_pitches[actor],
                            ));
                            if let Some(m) = matter.as_deref_mut() {
                                m.admission.wave_geometry[1] += 1;
                            }
                        }
                        let query = queries[actor].as_ref().expect("prepared hit frames");
                        // The cells read ahead, or else asked now.
                        let read = (!self.point_contacts)
                            .then(|| {
                                let map = self.body_maps.get(actor)?.as_ref()?;
                                same_sizes(u, &map.sizes).then(|| {
                                    let n = self.wave.size();
                                    let c = hit.cell.map(|v| v as usize);
                                    map.range(((c[2] * n + c[1]) * n + c[0]) as u32)
                                })
                            })
                            .flatten();
                        if self.point_contacts {
                            contacts.extend(query.hit(u, q));
                        } else if read.is_none() {
                            query.wave_cells(
                                u,
                                &self.poses[actor],
                                &self.seg_poses[actor],
                                p,
                                self.cell,
                                &mut contacts,
                            );
                        }
                        let listed = read.map_or(contacts.len(), |(_, len)| len);
                        while self.body_cursor < listed {
                            let (part, cell) = match read {
                                Some((start, _)) => self.body_maps[actor]
                                    .as_ref()
                                    .expect("body map read")
                                    .contact(start + self.body_cursor),
                                None => contacts[self.body_cursor],
                            };
                            let solid = if part == 0 {
                                u.body.vol.get(cell[0], cell[1], cell[2])
                            } else {
                                !u.seg_gone[part - 1]
                                    && u.body.segments[part - 1]
                                        .body
                                        .vol
                                        .get(cell[0], cell[1], cell[2])
                            };
                            if !solid {
                                self.body_cursor += 1;
                                continue;
                            }
                            match part {
                                0 => {
                                    // A cell already cut loose leaves with its whole
                                    // section; the wave neither ablates it nor waits
                                    // for it. Every other cell takes the impulse as
                                    // it arrives.
                                    let leaving = u
                                        .section
                                        .as_ref()
                                        .is_some_and(|j| j.holds(cell.map(|v| v as u8)));
                                    if !leaving {
                                        let need = unit_work(&u.body, cell, c).saturating_sub(
                                            u.dents
                                                .get(&cell.map(|v| v as u8))
                                                .copied()
                                                .unwrap_or(0),
                                        );
                                        let mut apply = true;
                                        if hit.pressure >= need && hit.pressure > 0 {
                                            if let Some(m) = matter
                                                .as_deref_mut()
                                                .filter(|_| c.material_energy_j > 0)
                                            {
                                                let frame =
                                                    if cell[1] >= usize::from(u.body.turret_y) {
                                                        query.turret
                                                    } else {
                                                        self.poses[actor]
                                                    };
                                                let at = self.at;
                                                match self.claim_energy(m, true, |m| {
                                                    m.body(actor, u, cell, &frame, at)
                                                }) {
                                                    matter::ClaimResult::Applied => u.detached += 1,
                                                    matter::ClaimResult::Unaffordable
                                                    | matter::ClaimResult::Indestructible => {
                                                        apply = false
                                                    }
                                                    matter::ClaimResult::Deferred => {
                                                        if !FAIR {
                                                            return;
                                                        }
                                                        self.yield_contact();
                                                        continue 'contact;
                                                    }
                                                }
                                            }
                                        }
                                        if apply {
                                            self.step_mutated = true;
                                            u.receive_cell(cell, hit.pressure, c);
                                            u.absorbed = u.absorbed.saturating_add(hit.pressure);
                                        }
                                    }
                                }
                                part => {
                                    if u.section_holds(part, cell.map(|v| v as u8)) {
                                        self.body_cursor += 1;
                                        continue;
                                    }
                                    // A segment takes the impulse in its own frame.
                                    let seg = part - 1;
                                    let need = unit_work(&u.body.segments[seg].body, cell, c)
                                        .saturating_sub(u.seg_dent(seg, cell));
                                    let mut apply = true;
                                    if hit.pressure >= need && hit.pressure > 0 {
                                        if let Some(m) = matter
                                            .as_deref_mut()
                                            .filter(|_| c.material_energy_j > 0)
                                        {
                                            let at = self.at;
                                            let frame = self.seg_poses[actor][seg];
                                            match self.claim_energy(m, true, |m| {
                                                m.body_segment(actor, u, seg, cell, &frame, at)
                                            }) {
                                                matter::ClaimResult::Applied => u.seg_detached += 1,
                                                matter::ClaimResult::Unaffordable
                                                | matter::ClaimResult::Indestructible => {
                                                    apply = false
                                                }
                                                matter::ClaimResult::Deferred => {
                                                    if !FAIR {
                                                        return;
                                                    }
                                                    self.yield_contact();
                                                    continue 'contact;
                                                }
                                            }
                                        }
                                    }
                                    if apply {
                                        self.step_mutated = true;
                                        u.receive_seg_cell(seg, cell, hit.pressure, c);
                                        u.absorbed = u.absorbed.saturating_add(hit.pressure);
                                    }
                                }
                            }
                            self.body_cursor += 1;
                        }
                        self.body_cursor = 0;
                    } else if !self.point_contacts {
                        // Bodies meet a cell only in its first subcell: what is
                        // left of it is ground alone, subcell by subcell in the
                        // same order, without walking the bodies again; and an
                        // empty cell has none (ADR-681).
                        let (cell_w, soil_y, crater) = (self.cell, self.soil_y(), self.crater());
                        let share_opt = (!self.nuclear_ground)
                            .then(|| matter.as_deref().map(|m| (m, self.ground_share(m.remaining_mj))))
                            .flatten()
                            .filter(|&(_, share)| share < max_price);
                        let unpaid_lazy = || {
                            Self::unpaid_contact_at(
                                w,
                                c,
                                share_opt,
                                p,
                                cell_w,
                                soil_y,
                                hit.pressure,
                                unpaid_bounds,
                            )
                        };
                        let confined_lazy = || {
                            c.soil_depth_cost != 0
                                && hit.pressure
                                    <= soil_box_confinement(p, cell_w, soil_y, crater, c)
                        };
                        let (mask, start) = self.solid_cell_lazy(
                            w,
                            hit.cell,
                            &offsets,
                            unpaid_lazy,
                            confined_lazy,
                        );
                        if self.ground_silent(c, hit.pressure, &mask, start, p) {
                            self.finish_contact();
                            continue 'contact;
                        }
                        let spent = self.ground_spent(
                            matter.as_deref(),
                            c,
                            hit.pressure,
                            &mask,
                            start,
                            p[1],
                        );
                        if spent {
                            if let Some(m) = matter.as_deref_mut() {
                                m.count_unpaid_mask(w, p, self.cell, &mask, subcell);
                            }
                            self.finish_contact();
                            continue 'contact;
                        }
                        let mut z_cols = [None; 64];
                        let mut cur_oz = i32::MIN;
                        for (rank, s) in mask.ranked_from(subcell) {
                            if self.nuclear_ground && work == 0 {
                                self.step_mutated = true;
                                self.contact_cursor = s * actors + units.len();
                                return;
                            }
                            let m = self.solid_mats[start + rank];
                            self.contact_cursor = s * actors + units.len();
                            let o = offsets[s];
                            let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                            let eff_pressure =
                                if c.soil_depth_cost != 0 && matches!(m, 1 | 7 | 8) {
                                    let load = match crater {
                                        Some(at) if edge <= 64 => {
                                            if o[2] != cur_oz {
                                                z_cols[..edge as usize].fill(None);
                                                cur_oz = o[2];
                                            }
                                            let col = *z_cols[o[0] as usize].get_or_insert_with(
                                                || nuclear_soil_column(q, at, c),
                                            );
                                            if c.soil_crater.is_some() {
                                                nuclear_column_load(col, q[1], soil_y)
                                            } else {
                                                soil_confinement(q[1], soil_y, c)
                                                    .saturating_add(col.0)
                                            }
                                        }
                                        _ => soil_load(q, soil_y, crater, c),
                                    };
                                    soil_contact_pressure(
                                        hit.pressure,
                                        load,
                                        m,
                                        self.nuclear_ground,
                                        c,
                                    )
                                } else {
                                    hit.pressure
                                };
                            if !self.ground_contact_preloaded(
                                w,
                                q,
                                m,
                                eff_pressure,
                                dents,
                                changed,
                                c,
                                matter.as_deref_mut(),
                            ) {
                                if !FAIR {
                                    return;
                                }
                                self.yield_contact();
                                continue 'contact;
                            }
                            // A voxel of matter worked pays the pace.
                            work = work.saturating_sub(1);
                        }
                        self.contact_cursor = edge.pow(3) * actors;
                        break;
                    } else if !self.ground_contact(
                        w,
                        q,
                        hit.pressure,
                        dents,
                        changed,
                        c,
                        matter.as_deref_mut(),
                    ) {
                        if !FAIR {
                            return;
                        }
                        self.yield_contact();
                        continue 'contact;
                    }
                    self.contact_cursor += 1;
                }
                self.finish_contact();
            }
        })();
        self.offsets = offsets;
        result
    }
    /// Local-cell waves visit each body's voxels only in the first subcell.
    /// Legacy point-sampled waves may still reach a body in later subcells:
    /// only their last ground cursor proves that no body work remains.
    fn only_ground_contacts(&self, count: usize) -> bool {
        let last = (self.cell as usize).pow(3) * (count + 1) - 1;
        self.pending.iter().enumerate().all(|(i, hit)| {
            let (cursor, local) = if i == 0 {
                (self.contact_cursor, self.body_cursor)
            } else {
                self.contact_resumes
                    .get(&hit.cell)
                    .copied()
                    .unwrap_or_default()
            };
            local == 0
                && (count == 0
                    || if self.point_contacts {
                        cursor == last
                    } else {
                        cursor >= count
                    })
        })
    }
    /// Same ordered live ground applications as the full contact loop, after
    /// every body cursor has been proved complete. A failed claim keeps its
    /// exact subcell, yields in FAIR mode and spends one ordinary visit.
    #[allow(clippy::too_many_arguments)]
    fn step_ground_contacts<const FAIR: bool>(
        &mut self,
        w: &mut World,
        [mut visits, mut work]: [usize; 2],
        count: usize,
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        mut matter: Option<&mut matter::Matter>,
    ) {
        if let Some(m) = matter.as_deref_mut() {
            m.admission.wave_ground_only[0] += 1;
        }
        let actors = count + 1;
        let offsets = std::mem::take(&mut self.offsets);
        let result = (|| {
            let max_price = matter
                .as_deref()
                .map_or(0, |m| economy_max_ground_price(m, c));
            let unpaid_bounds = matter.as_deref().and_then(|m| {
                (self.ground_share(m.remaining_mj) < max_price)
                    .then(|| unpaid_bounds(m, c, w, self.domain()))
                    .flatten()
            });
            'contact: while visits > 0 && work > 0 {
                let Some(hit) = self.pending.front().copied() else {
                    break;
                };
                visits -= 1;
                work -= 1;
                if let Some(m) = matter.as_deref_mut() {
                    m.admission.wave_ground_only[1] += 1;
                }
                let p: [i32; 3] = std::array::from_fn(|a| self.origin[a] + hit.cell[a] * self.cell);
                let from = self.contact_cursor / actors;
                // Only ground is left of this contact: its cells with matter,
                // read ahead, or read now.
                let (cell_w, soil_y, crater) = (self.cell, self.soil_y(), self.crater());
                let share_opt = (!self.nuclear_ground)
                    .then(|| matter.as_deref().map(|m| (m, self.ground_share(m.remaining_mj))))
                    .flatten()
                    .filter(|&(_, share)| share < max_price);
                let unpaid_lazy = || {
                    Self::unpaid_contact_at(
                        w,
                        c,
                        share_opt,
                        p,
                        cell_w,
                        soil_y,
                        hit.pressure,
                        unpaid_bounds,
                    )
                };
                let confined_lazy = || {
                    c.soil_depth_cost != 0
                        && hit.pressure <= soil_box_confinement(p, cell_w, soil_y, crater, c)
                };
                let (mask, start) = self.solid_cell_lazy(
                    w,
                    hit.cell,
                    &offsets,
                    unpaid_lazy,
                    confined_lazy,
                );
                if self.ground_silent(c, hit.pressure, &mask, start, p) {
                    self.finish_contact();
                    continue 'contact;
                }
                let spent =
                    self.ground_spent(matter.as_deref(), c, hit.pressure, &mask, start, p[1]);
                if spent {
                    if let Some(m) = matter.as_deref_mut() {
                        m.count_unpaid_mask(w, p, self.cell, &mask, from);
                    }
                    self.finish_contact();
                    continue 'contact;
                }
                let mut z_cols = [None; 64];
                let mut cur_oz = i32::MIN;
                for (rank, subcell) in mask.ranked_from(from) {
                    if self.nuclear_ground && work == 0 {
                        self.step_mutated = true;
                        self.contact_cursor = subcell * actors + count;
                        return;
                    }
                    let m = self.solid_mats[start + rank];
                    // No body can remain in this subcell. Preserve the canonical
                    // ground cursor before attempting a possibly deferred claim.
                    self.contact_cursor = subcell * actors + count;
                    let o = offsets[subcell];
                    let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                    let eff_pressure = if c.soil_depth_cost != 0 && matches!(m, 1 | 7 | 8) {
                        let load = match crater {
                            Some(at) if cell_w <= 64 => {
                                if o[2] != cur_oz {
                                    z_cols[..cell_w as usize].fill(None);
                                    cur_oz = o[2];
                                }
                                let col = *z_cols[o[0] as usize]
                                    .get_or_insert_with(|| nuclear_soil_column(q, at, c));
                                if c.soil_crater.is_some() {
                                    nuclear_column_load(col, q[1], soil_y)
                                } else {
                                    soil_confinement(q[1], soil_y, c).saturating_add(col.0)
                                }
                            }
                            _ => soil_load(q, soil_y, crater, c),
                        };
                        soil_contact_pressure(hit.pressure, load, m, self.nuclear_ground, c)
                    } else {
                        hit.pressure
                    };
                    if !self.ground_contact_preloaded(
                        w,
                        q,
                        m,
                        eff_pressure,
                        dents,
                        changed,
                        c,
                        matter.as_deref_mut(),
                    ) {
                        if !FAIR {
                            return;
                        }
                        self.yield_contact();
                        continue 'contact;
                    }
                    // A voxel of matter worked pays the pace.
                    work = work.saturating_sub(1);
                    self.contact_cursor += 1;
                }
                self.finish_contact();
            }
        })();
        self.offsets = offsets;
        result
    }
    /// A refused claim retains every unpaid cell and its frozen transform.
    /// Another contact can use admission without replaying the paid prefix.
    fn yield_contact(&mut self) {
        if self.pending.len() <= 1 {
            return;
        }
        let hit = self.pending.pop_front().expect("pending contact");
        self.contact_resumes
            .insert(hit.cell, (self.contact_cursor, self.body_cursor));
        self.pending.push_back(hit);
        self.resume_front();
    }
    fn finish_contact(&mut self) {
        self.step_mutated = true;
        self.pending.pop_front();
        self.resume_front();
    }
    fn resume_front(&mut self) {
        let (contact, body) = self
            .pending
            .front()
            .and_then(|hit| self.contact_resumes.remove(&hit.cell))
            .unwrap_or_default();
        self.contact_cursor = contact;
        self.body_cursor = body;
    }
    /// During pool contention, reached unit contacts precede crater retries.
    /// Stable partition preserves pressure order within both classes; a hit
    /// stops having priority as soon as its unit actors have been visited.
    fn prefer_body_contacts(&mut self, count: usize) {
        let Some(front) = self.pending.front() else {
            return;
        };
        let boxes = self.near_boxes(&self.box_bounds[..count]);
        self.contact_resumes
            .insert(front.cell, (self.contact_cursor, self.body_cursor));
        let (mut body, mut ground) = (
            std::collections::VecDeque::new(),
            std::collections::VecDeque::new(),
        );
        for hit in std::mem::take(&mut self.pending) {
            if self.owes_body_work(&hit, false, &boxes, count) {
                body.push_back(hit);
            } else {
                ground.push_back(hit);
            }
        }
        body.append(&mut ground);
        self.pending = body;
        self.resume_front();
    }
    /// A pending contact has body work left: a body cursor inside a hull,
    /// or a hull box still ahead of its actor cursor that meets the cell.
    /// The front's cursor is the live one when `front` is set.
    /// `near` holds the hull boxes that meet the field, with their actors
    /// ([`Explosion::near_boxes`]): no other box meets one of its cells.
    fn owes_body_work(
        &self,
        hit: &phys::blast::Hit,
        front: bool,
        near: &[(usize, [i32; 3], [i32; 3])],
        count: usize,
    ) -> bool {
        let (cursor, local) = if front {
            (self.contact_cursor, self.body_cursor)
        } else {
            self.contact_resumes
                .get(&hit.cell)
                .copied()
                .unwrap_or_default()
        };
        let subcell = cursor / (count + 1);
        let actor = cursor % (count + 1);
        let low: [i32; 3] = std::array::from_fn(|a| self.origin[a] + hit.cell[a] * self.cell);
        local > 0
            || ((self.point_contacts || subcell == 0)
                && near.iter().any(|&(i, lo, hi)| {
                    i >= actor && (0..3).all(|a| low[a] <= hi[a] && low[a] + self.cell > lo[a])
                }))
    }
    /// The hull boxes that meet the field's domain, with their actors.
    fn near_boxes(&self, boxes: &[([i32; 3], [i32; 3])]) -> Vec<(usize, [i32; 3], [i32; 3])> {
        let (domain_lo, domain_hi) = self.domain();
        boxes
            .iter()
            .enumerate()
            .filter(|(_, (lo, hi))| (0..3).all(|a| domain_lo[a] <= hi[a] && domain_hi[a] > lo[a]))
            .map(|(i, &(lo, hi))| (i, lo, hi))
            .collect()
    }
    /// Apply exactly one live terrain contact. False leaves its cursor and
    /// unpaid work intact, so the same contact can be retried after admission.
    #[allow(clippy::too_many_arguments)]
    fn ground_contact(
        &mut self,
        w: &mut World,
        q: [i32; 3],
        pressure: u32,
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        matter: Option<&mut matter::Matter>,
    ) -> bool {
        let mat = material(w, q);
        self.ground_contact_known(w, q, mat, pressure, dents, changed, c, matter)
    }
    /// [`Explosion::ground_contact`] with the voxel's material already read.
    #[allow(clippy::too_many_arguments)]
    fn ground_contact_known(
        &mut self,
        w: &mut World,
        q: [i32; 3],
        mat: u16,
        pressure: u32,
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        matter: Option<&mut matter::Matter>,
    ) -> bool {
        let pressure = if c.soil_depth_cost != 0 && matches!(mat, 1 | 7 | 8) {
            soil_contact_pressure(
                pressure,
                soil_load(q, self.soil_y(), self.crater(), c),
                mat,
                self.nuclear_ground,
                c,
            )
        } else {
            pressure
        };
        self.ground_contact_preloaded(w, q, mat, pressure, dents, changed, c, matter)
    }

    #[allow(clippy::too_many_arguments)]
    fn ground_contact_preloaded(
        &mut self,
        w: &mut World,
        q: [i32; 3],
        mat: u16,
        pressure: u32,
        dents: &mut SurfaceWork,
        changed: &mut Vec<[i32; 3]>,
        c: &ExplosionConfig,
        mut matter: Option<&mut matter::Matter>,
    ) -> bool {
        if mat != 0 && pressure > 0 {
            let work = material_work(mat, c);
            // A dent only matters to a pressure that alone would not break
            // the cell; the sum is the same either way.
            let total = if pressure >= work {
                pressure
            } else {
                dents.get(&q).copied().unwrap_or(0).saturating_add(pressure)
            };
            let mut apply = true;
            if total >= work {
                if let Some(m) = matter.as_deref_mut().filter(|_| c.material_energy_j > 0) {
                    let at = self.at;
                    match self.claim_energy(m, false, |m| {
                        m.ground_or_pulverize_scaled(w, q, mat, at, soil_price_milli(mat, c))
                    }) {
                        matter::ClaimResult::Applied => (),
                        matter::ClaimResult::Unaffordable | matter::ClaimResult::Indestructible => {
                            apply = false
                        }
                        matter::ClaimResult::Deferred => return false,
                    }
                } else if matter
                    .as_ref()
                    .is_some_and(|m| m.debris.claimed(q.map(|v| v as u32)))
                {
                    apply = false;
                } else {
                    w.queue_edit(voxel::world::Edit::dig_if(
                        q[0] as u32,
                        q[1] as u32,
                        q[2] as u32,
                        mat,
                    ));
                }
                if apply {
                    if !dents.is_empty() {
                        dents.remove(&q);
                    }
                    self.queued += 1;
                }
            } else {
                self.step_mutated = true;
                dents.insert(q, total);
            }
            if apply {
                self.step_mutated = true;
                changed.push(q);
            }
        }
        true
    }
}

/// The same material as [`material`], to the bit, with the chunk index
/// kept between neighbouring voxels (ADR-310).
fn material_cached(w: &World, cursor: &mut voxel::world::MatCursor, p: [i32; 3]) -> u16 {
    if p[0] < 0
        || p[1] < 0
        || p[2] < 0
        || p[0] >= w.nx as i32
        || p[1] >= w.ny as i32
        || p[2] >= w.nz as i32
    {
        return 0;
    }
    w.material_cached(cursor, p[0] as u32, p[1] as u32, p[2] as u32)
}

/// Whether a ballistic round is still inside the space it can come back
/// from: the sides and the floor of the range bound it, the ceiling does not.
///
/// The firing solution lobs a shell over `g·T²/8` above its muzzle, and at
/// the far third of a tank's reach that is higher than the world: a shell
/// retired at the ceiling silently missed every such target. Above the world
/// there is nothing to hit and gravity brings it back; only a round rising
/// with no gravity to return it is retired there (ADR-419).
/// Whether a round read from a snapshot is one flight can hold (ADR-459):
/// within the margin around the range that a round may leave it by, a
/// lobbed one up to its highest arc (at most its remaining flight of ten
/// thousand), and no faster on any axis than ten thousand units a second.
/// A corrupt place overflowed the dome and body tests, and a corrupt speed
/// turned the swept flight into a billion steps.
fn restored_round(pos: [Fx; 3], velocity: [Fx; 3], size: [u32; 3]) -> bool {
    let above = |k: usize| if k == 1 { 10_000 } else { 384 };
    (0..3)
        .all(|k| pos[k] >= Fx::from_int(-384) && pos[k] <= Fx::from_int(size[k] as i32 + above(k)))
        && velocity.iter().all(|v| v.abs() <= Fx::from_int(10_000))
}
fn in_flight_bounds(q: [Fx; 3], size: [u32; 3], vy: Fx, gravity: i32) -> bool {
    (0..3).all(|a| q[a] >= Fx::ZERO && (a == 1 || q[a] < Fx::from_int(size[a] as i32)))
        && (q[1] < Fx::from_int(size[1] as i32) || (gravity > 0 || vy < Fx::ZERO))
}

pub fn material(w: &World, p: [i32; 3]) -> u16 {
    if p[0] < 0
        || p[1] < 0
        || p[2] < 0
        || p[0] >= w.nx as i32
        || p[1] >= w.ny as i32
        || p[2] >= w.nz as i32
    {
        return 0;
    }
    // Above its column's ceiling a voxel is air: the same answer without
    // asking the generator of a chunk nobody has edited (ADR-681).
    if p[1] as u32 >= w.column_ceiling(p[0] as u32, p[2] as u32) {
        return 0;
    }
    w.material(p[0] as u32, p[1] as u32, p[2] as u32)
}

/// The index of each cell's last item, in ascending cell order: what a
/// stable sort by cell that keeps each cell's last entry gives, by one
/// unstable sort of keys that carry the index (a salvo's drain sorts
/// tens of thousands of edits a tick).
fn last_per_cell<T>(items: &[T], cell: impl Fn(&T) -> [u32; 3]) -> Vec<usize> {
    const BITS: u32 = 21;
    let fits = items.len() <= u32::MAX as usize
        && items.iter().all(|t| cell(t).iter().all(|&v| v < 1 << BITS));
    let mut out = Vec::new();
    if fits {
        let keys: Vec<u128> = items
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let [x, y, z] = cell(t).map(u128::from);
                (((x << (2 * BITS)) | (y << BITS) | z) << 32) | i as u128
            })
            .collect();
        let keys = sort_distinct(keys);
        for (k, key) in keys.iter().enumerate() {
            if keys.get(k + 1).is_none_or(|next| next >> 32 != key >> 32) {
                out.push((key & u128::from(u32::MAX)) as usize);
            }
        }
    } else {
        let mut keys: Vec<([u32; 3], usize)> = items
            .iter()
            .enumerate()
            .map(|(i, t)| (cell(t), i))
            .collect();
        keys.sort_unstable();
        for (k, key) in keys.iter().enumerate() {
            if keys.get(k + 1).is_none_or(|next| next.0 != key.0) {
                out.push(key.1);
            }
        }
    }
    out
}

/// Distinct keys in ascending order. A long list is sorted in four runs
/// side by side and the runs merged: keys are distinct, so the order is
/// the one order there is, whoever sorts which run.
fn sort_distinct(mut keys: Vec<u128>) -> Vec<u128> {
    const RUNS: usize = 4;
    if keys.len() < 8192 {
        keys.sort_unstable();
        return keys;
    }
    let run = keys.len().div_ceil(RUNS);
    keys.par_chunks_mut(run).for_each(|r| r.sort_unstable());
    let runs: Vec<&[u128]> = keys.chunks(run).collect();
    let mut heads = vec![0usize; runs.len()];
    let mut out = Vec::with_capacity(keys.len());
    while out.len() < keys.len() {
        let mut best: Option<(usize, u128)> = None;
        for (r, slice) in runs.iter().enumerate() {
            if let Some(&key) = slice.get(heads[r]) {
                if best.is_none_or(|(_, b)| key < b) {
                    best = Some((r, key));
                }
            }
        }
        let (r, key) = best.expect("a run with keys left");
        heads[r] += 1;
        out.push(key);
    }
    out
}

/// The set bits of a mask, lowest first.
struct BitIter(u64);
impl Iterator for BitIter {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        (self.0 != 0).then(|| {
            let s = self.0.trailing_zeros() as usize;
            self.0 &= self.0 - 1;
            s
        })
    }
}

/// Each subcell's offset in its wave cell, in the canonical contact order:
/// x fastest, then y, then z.
fn subcell_offsets(edge: i32) -> Vec<[i32; 3]> {
    let e = edge as usize;
    (0..e * e * e)
        .map(|s| [(s % e) as i32, (s / e % e) as i32, (s / (e * e)) as i32])
        .collect()
}

/// Cells of a wave's pending contacts read ahead per parallel batch, and
/// per task within a batch (ADR-681). Sizes of work, not of the game.
const READ_BATCH: usize = 2048;
const READ_CHUNK: usize = 64;

struct ContactReadPart {
    masks: Vec<contact_mask::Mask>,
    mats: Vec<u16>,
    kinds: Vec<Vec<u16>>,
}

/// A cell's cost/refusal predicate depends on material kinds, not multiplicity.
/// Build the tiny set on its existing worker, before the ordered pack phase.
/// The fixed bitmap accepts every u16 ID and cannot degrade quadratically.
fn material_kinds(mats: &[u16]) -> Vec<u16> {
    let mut bits = 0u64;
    for (i, &mat) in mats.iter().enumerate() {
        if mat >= u64::BITS as u16 {
            return material_kinds_wide(&mats[i..], bits);
        }
        bits |= 1u64 << mat;
    }
    let mut kinds = Vec::with_capacity(bits.count_ones() as usize);
    while bits != 0 {
        kinds.push(bits.trailing_zeros() as u16);
        bits &= bits - 1;
    }
    kinds
}

// Keep the full u16 scratch off the common path's stack, including its clear.
// Foreign material IDs retain the original exact sorted-set implementation.
#[cold]
#[inline(never)]
fn material_kinds_wide(mats: &[u16], low: u64) -> Vec<u16> {
    let mut bits = [0u64; 1024];
    bits[0] = low;
    let mut end = usize::from(low != 0);
    for &mat in mats {
        let word = usize::from(mat) / 64;
        bits[word] |= 1u64 << (mat % 64);
        end = end.max(word + 1);
    }
    let mut kinds = Vec::new();
    for (word, &present) in bits[..end].iter().enumerate() {
        let mut present = present;
        while present != 0 {
            kinds.push((word * 64 + present.trailing_zeros() as usize) as u16);
            present &= present - 1;
        }
    }
    kinds
}

// Transient cache tag: no material payload was read for a provably unpaid cell.
const UNPRICED: u32 = u32::MAX;
/// A read-only uniform-soil proof. Rechecked against live pressure/config at use.
const CONFINED_SOIL: u32 = u32::MAX - 1;

fn soil_price_milli(mat: u16, c: &ExplosionConfig) -> u32 {
    if matches!(mat, 1 | 7 | 8) {
        c.soil_fracture_milli
    } else {
        1000
    }
}
fn blast_ground_price(m: &matter::Matter, c: &ExplosionConfig, mat: u16) -> u64 {
    let base = m.ground_price(mat);
    let milli = soil_price_milli(mat, c);
    if milli == 1000 {
        base
    } else {
        (u128::from(base) * u128::from(milli) / 1000).min(u128::from(u64::MAX)) as u64
    }
}

fn economy_max_ground_price(m: &matter::Matter, c: &ExplosionConfig) -> u64 {
    if c.material_energy_j == 0 {
        return 0;
    }
    m.economy
        .mats
        .definitions()
        .filter(|mat| mat.id != 0)
        .map(|mat| blast_ground_price(m, c, mat.id))
        .max()
        .unwrap_or(0)
}

fn unpaid_bounds(
    m: &matter::Matter,
    c: &ExplosionConfig,
    w: &World,
    domain: ([i32; 3], [i32; 3]),
) -> Option<(u64, u32)> {
    if c.material_energy_j == 0 {
        return None;
    }
    let mut price = u64::MAX;
    let mut work = 0;
    let candidates = terrain_candidates(w, domain.0, domain.1);
    for mat in m.economy.mats.definitions().filter(|mat| mat.id != 0) {
        if candidates
            .as_ref()
            .is_some_and(|ids| ids.binary_search(&mat.id).is_err())
        {
            continue;
        }
        price = price.min(blast_ground_price(m, c, mat.id));
        work = work.max(material_work(mat.id, c));
    }
    (price != u64::MAX).then_some((price, work))
}

pub(super) fn terrain_candidates(w: &World, lo: [i32; 3], hi: [i32; 3]) -> Option<Vec<u16>> {
    let size = [w.nx, w.ny, w.nz];
    let min = lo.map(|v| v.max(0) as u32);
    let max = std::array::from_fn(|a| (hi[a].max(0) as u32).min(size[a]));
    if (0..3).any(|a| min[a] >= max[a]) {
        return Some(vec![0]);
    }
    w.material_candidates(min, max)
}

/// Occupancy only: no procedural material generation for unaffordable work.
fn read_occupancy(w: &World, origin: [i32; 3], edge: i32, cell: [i32; 3]) -> contact_mask::Mask {
    let p: [i32; 3] = std::array::from_fn(|a| origin[a] + cell[a] * edge);
    // Exhausted waves can visit thousands of empty/out-of-world coarse cells
    // in one slice. Allocate a wide mask only after finding actual matter.
    let mut mask = contact_mask::Mask::default();
    let x0 = p[0].max(0);
    let x1 = (p[0] + edge).min(w.nx as i32);
    if x0 < x1 {
        let top = w.column_box_ceiling(
            [x0 as u32, p[2].max(0) as u32],
            [x1 as u32, (p[2] + edge).max(0) as u32],
        ) as i32;
        for z in p[2].max(0)..(p[2] + edge).min(w.nz as i32) {
            for y in p[1].max(0)..(p[1] + edge).min(top) {
                let bits = w.solid_bits(x0 as u32, y as u32, z as u32, (x1 - x0) as u32);
                if bits == 0 {
                    continue;
                }
                if matches!(mask, contact_mask::Mask::Small(0)) {
                    mask = contact_mask::Mask::for_voxels((edge as usize).pow(3));
                }
                let index = (x0 - p[0] + edge * (y - p[1] + edge * (z - p[2]))) as usize;
                mask.insert_bits(index, bits);
            }
        }
    }
    mask
}

/// Ground prices by material, asked once each per read-ahead.
#[derive(Default)]
struct Prices(Vec<Option<u64>>);
impl Prices {
    fn get(&mut self, m: &matter::Matter, c: &ExplosionConfig, mat: u16) -> u64 {
        let i = usize::from(mat);
        if self.0.len() <= i {
            self.0.resize(i + 1, None);
        }
        *self.0[i].get_or_insert_with(|| blast_ground_price(m, c, mat))
    }
}

/// Read the matter of the wave cell `cell` of a grid at `origin` with
/// cells of `edge`: a bit per subcell holding some, its materials
/// appended to `mats` in subcell order.
/// A certified single-soil region needs only its live occupied rows and the
/// terrace floor per column. Never decode or allocate the untouched depth.
/// Mixed/unknown materials retain the ordinary exact reader and filter.
#[allow(clippy::too_many_arguments)]
fn read_terraced_soil(
    w: &World,
    p: [i32; 3],
    edge: i32,
    pressure: u32,
    plane: i32,
    at: [i32; 3],
    c: &ExplosionConfig,
    mats: &mut Vec<u16>,
) -> Option<contact_mask::Mask> {
    if !(1..=64).contains(&edge) || c.soil_depth_cost == 0 || c.soil_crater.is_none() {
        return None;
    }
    let min = p.map(|v| v.max(0) as u32);
    let size = [w.nx, w.ny, w.nz];
    let max = std::array::from_fn(|a| ((p[a] + edge).max(0) as u32).min(size[a]));
    if (0..3).any(|a| min[a] >= max[a]) {
        return Some(contact_mask::Mask::default());
    }
    let mat = if w.box_is_material_or_air(min, max, 1) {
        1
    } else {
        let ids = w.material_candidates(min, max)?;
        let mat = ids.iter().copied().find(|&m| m != 0)?;
        if !matches!(mat, 1 | 7 | 8) || ids.iter().any(|&m| m != 0 && m != mat) {
            return None;
        }
        mat
    };
    let work = material_work(mat, c);
    let floors: Vec<_> = (0..edge)
        .flat_map(|z| (0..edge).map(move |x| [p[0] + x, 0, p[2] + z]))
        .map(|q| {
            let col = nuclear_soil_column(q, at, c);
            let room = pressure.checked_sub(col.0)?.checked_sub(work)?;
            let depth = ((room / col.1 + 1) / col.3 * col.3).min(col.2);
            (depth != 0).then_some(i64::from(plane) - i64::from(depth) + 1)
        })
        .collect();
    let Some(floor) = floors.iter().flatten().min().copied() else {
        return Some(contact_mask::Mask::default());
    };
    let mut mask = contact_mask::Mask::for_voxels((edge as usize).pow(3));
    let y0 = i64::from(min[1]).max(floor).min(i64::from(max[1])) as u32;
    for z in min[2]..max[2] {
        for y in y0..max[1] {
            let mut allowed = 0u64;
            for x in min[0]..max[0] {
                let column = ((z as i32 - p[2]) * edge + x as i32 - p[0]) as usize;
                if floors[column].is_some_and(|floor| i64::from(y) >= floor) {
                    allowed |= 1u64 << (x - min[0]);
                }
            }
            if allowed == 0 {
                continue;
            }
            let bits = w.solid_bits(min[0], y, z, max[0] - min[0]) & allowed;
            if bits != 0 {
                let index =
                    min[0] as i32 - p[0] + edge * (y as i32 - p[1] + edge * (z as i32 - p[2]));
                mask.insert_bits(index as usize, bits);
                mats.resize(mats.len() + bits.count_ones() as usize, mat);
            }
        }
    }
    Some(mask)
}

#[allow(clippy::too_many_arguments)]
fn read_crater_cell_into(
    w: &World,
    p: [i32; 3],
    edge: i32,
    pressure: u32,
    plane: i32,
    at: [i32; 3],
    c: &ExplosionConfig,
    mats: &mut Vec<u16>,
) -> Option<contact_mask::Mask> {
    if let Some(mask) = read_terraced_soil(w, p, edge, pressure, plane, at, c, mats) {
        return Some(mask);
    }
    if c.soil_depth_cost == 0 || !(2..=64).contains(&edge) || !w.batches_material_columns() {
        return None;
    }
    let min = p.map(|v| v.max(0) as u32);
    let size = [w.nx, w.ny, w.nz];
    let max = std::array::from_fn(|a| ((p[a] + edge).max(0) as u32).min(size[a]));
    if (0..3).any(|a| min[a] >= max[a]) || cell_is_air(w, p, edge) {
        return Some(contact_mask::Mask::default());
    }
    if !w.any_solid_box(min, max.map(|v| v - 1)) {
        return Some(contact_mask::Mask::default());
    }
    let cols_len = (edge * edge) as usize;
    let mut columns = Vec::with_capacity(cols_len);
    for dz in 0..edge {
        for dx in 0..edge {
            columns.push(nuclear_soil_column([p[0] + dx, 0, p[2] + dz], at, c));
        }
    }
    let y0 = min[1] as i32;
    let y1 = max[1] as i32;
    let load_at = |col: (u32, u32, u32, u32), y: i32| -> u32 {
        if c.soil_crater.is_none() {
            soil_confinement(y, plane, c).saturating_add(col.0)
        } else {
            nuclear_column_load(col, y, plane)
        }
    };
    let top_y = y1 - 1;
    let all_soil_silent = columns.iter().all(|&col| {
        let load = load_at(col, top_y);
        [1u16, 7, 8]
            .into_iter()
            .all(|m| soil_contact_pressure(pressure, load, m, true, c) == 0)
    });
    let live_top = max[1].min(w.column_box_ceiling([min[0], min[2]], [max[0], max[2]]));
    if min[1] >= live_top {
        return Some(contact_mask::Mask::default());
    }
    if all_soil_silent
        && w.material_candidates(min, [max[0], live_top, max[2]])
            .is_some_and(|ids| ids.into_iter().all(|m| matches!(m, 0 | 1 | 7 | 8)))
    {
        return Some(contact_mask::Mask::default());
    }
    let mut floors_mat1 = Vec::with_capacity(cols_len);
    if all_soil_silent {
        floors_mat1.resize(cols_len, y1);
    } else {
        for &col in &columns {
            if soil_contact_pressure(pressure, load_at(col, top_y), 1, true, c) == 0 {
                floors_mat1.push(y1);
            } else if soil_contact_pressure(pressure, load_at(col, y0), 1, true, c) != 0 {
                floors_mat1.push(y0);
            } else {
                let (mut lo, mut hi) = (y0 + 1, top_y);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if soil_contact_pressure(pressure, load_at(col, mid), 1, true, c) != 0 {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                floors_mat1.push(lo);
            }
        }
    }
    let cert_y1 = if w.box_is_material_or_air(min, [max[0], live_top, max[2]], 1) {
        live_top
    } else if !w.box_is_material_or_air(min, [max[0], min[1] + 1, max[2]], 1) {
        min[1]
    } else {
        let (mut lo, mut hi) = (min[1] + 1, live_top - 1);
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if w.box_is_material_or_air(min, [max[0], mid, max[2]], 1) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    };

    let mut mask = contact_mask::Mask::default();
    let scale = (edge as usize).pow(3);
    if edge <= 4 {
        read_crater_planes(
            w,
            p,
            edge,
            scale,
            pressure,
            plane,
            c,
            cert_y1 as i32,
            &columns,
            &floors_mat1,
            &mut mask,
            mats,
            &mut [0u16; 4 * 4],
        );
    } else if edge <= 16 {
        read_crater_planes(
            w,
            p,
            edge,
            scale,
            pressure,
            plane,
            c,
            cert_y1 as i32,
            &columns,
            &floors_mat1,
            &mut mask,
            mats,
            &mut [0u16; 16 * 16],
        );
    } else {
        read_crater_planes(
            w,
            p,
            edge,
            scale,
            pressure,
            plane,
            c,
            cert_y1 as i32,
            &columns,
            &floors_mat1,
            &mut mask,
            mats,
            &mut [0u16; 64 * 64],
        );
    }
    Some(mask)
}

#[allow(clippy::too_many_arguments)]
fn read_crater_planes(
    w: &World,
    p: [i32; 3],
    edge: i32,
    scale: usize,
    pressure: u32,
    plane_y: i32,
    c: &ExplosionConfig,
    cert_y1: i32,
    columns: &[(u32, u32, u32, u32)],
    floors_mat1: &[i32],
    mask: &mut contact_mask::Mask,
    mats: &mut Vec<u16>,
    plane_buf: &mut [u16],
) {
    let x0 = p[0].max(0);
    let x1 = (p[0] + edge).min(w.nx as i32);
    let y0 = p[1].max(0);
    let y1 = (p[1] + edge).min(w.ny as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let width = (x1 - x0) as u32;
    let full = u64::MAX >> (64 - width);
    let x_off = (x0 - p[0]) as usize;
    let mut row_bits = [0u64; 64];
    for z in p[2].max(0)..(p[2] + edge).min(w.nz as i32) {
        let row_top =
            y1.min(w.column_box_ceiling([x0 as u32, z as u32], [x1 as u32, z as u32 + 1]) as i32);
        if row_top <= y0 {
            continue;
        }
        let dz = (z - p[2]) as usize;
        let col_row = &columns[dz * edge as usize..(dz + 1) * edge as usize];
        let floor_row = &floors_mat1[dz * edge as usize..(dz + 1) * edge as usize];
        let sub_end = cert_y1.min(row_top);
        if y0 < sub_end {
            let active_floors = &floor_row[x_off..x_off + width as usize];
            let z_min = active_floors.iter().copied().min().unwrap_or(y1);
            let z_max = active_floors.iter().copied().max().unwrap_or(y1);
            for y in z_min.max(y0)..sub_end {
                let allowed = if y >= z_max {
                    full
                } else {
                    let mut m = 0u64;
                    for (dx, &fl) in active_floors.iter().enumerate() {
                        if y >= fl {
                            m |= 1u64 << dx;
                        }
                    }
                    m
                };
                if allowed == 0 {
                    continue;
                }
                let bits = w.solid_bits(x0 as u32, y as u32, z as u32, width) & allowed;
                if bits != 0 {
                    if scale > 64 && matches!(mask, contact_mask::Mask::Small(0)) {
                        *mask = contact_mask::Mask::for_voxels(scale);
                    }
                    let mask_index = (x0 - p[0] + edge * (y - p[1] + edge * (z - p[2]))) as usize;
                    mask.insert_bits(mask_index, bits);
                    mats.resize(mats.len() + bits.count_ones() as usize, 1);
                }
            }
        }
        let mix_y0 = cert_y1.max(y0);
        if mix_y0 >= row_top {
            continue;
        }
        let (mut first, mut last) = (usize::MAX, 0usize);
        for (dy, slot) in row_bits[..(row_top - mix_y0) as usize].iter_mut().enumerate() {
            let bits = w.solid_bits(x0 as u32, (mix_y0 + dy as i32) as u32, z as u32, width);
            *slot = bits;
            if bits != 0 {
                if first == usize::MAX {
                    first = dy;
                }
                last = dy + 1;
            }
        }
        if first == usize::MAX {
            continue;
        }
        let y_base = mix_y0 + first as i32;
        w.material_plane(
            [x0 as u32, y_base as u32, z as u32],
            width as usize,
            last - first,
            edge as usize,
            plane_buf,
        );
        for (local_y, &bits_word) in row_bits[first..last].iter().enumerate() {
            if bits_word == 0 {
                continue;
            }
            let y = y_base + local_y as i32;
            let index = local_y * edge as usize;
            let mut bits = bits_word;
            let mut kept_bits = 0u64;
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let mat = plane_buf[index + bit];
                let col_x = x_off + bit;
                let silent = match mat {
                    1 => y < floor_row[col_x],
                    7 | 8 => {
                        let col = col_row[col_x];
                        let load = if c.soil_crater.is_none() {
                            soil_confinement(y, plane_y, c).saturating_add(col.0)
                        } else {
                            nuclear_column_load(col, y, plane_y)
                        };
                        soil_contact_pressure(pressure, load, mat, true, c) == 0
                    }
                    _ => false,
                };
                if !silent {
                    kept_bits |= 1u64 << bit;
                    mats.push(mat);
                }
            }
            if kept_bits != 0 {
                if scale > 64 && matches!(mask, contact_mask::Mask::Small(0)) {
                    *mask = contact_mask::Mask::for_voxels(scale);
                }
                let mask_index = (x0 - p[0] + edge * (y - p[1] + edge * (z - p[2]))) as usize;
                mask.insert_bits(mask_index, kept_bits);
            }
        }
    }
}

fn read_cell_into(
    w: &World,
    origin: [i32; 3],
    edge: i32,
    cell: [i32; 3],
    _offsets: &[[i32; 3]],
    mats: &mut Vec<u16>,
) -> contact_mask::Mask {
    let p: [i32; 3] = std::array::from_fn(|a| origin[a] + cell[a] * edge);
    let mut mask = contact_mask::Mask::default();
    let min = p.map(|v| v.max(0) as u32);
    let size = [w.nx, w.ny, w.nz];
    let max = std::array::from_fn(|a| ((p[a] + edge).max(0) as u32).min(size[a]));
    if (0..3).any(|a| min[a] >= max[a]) {
        return mask;
    }
    // Outside-world air has no material payload. Certify only the live
    // intersection, then restore its exact position in the full cell mask.
    if let Some(mat) = w.uniform_box(min, max) {
        if mat != 0 {
            let extent = std::array::from_fn::<_, 3, _>(|a| (max[a] - min[a]) as usize);
            let count = extent[0] * extent[1] * extent[2];
            if extent == [edge as usize; 3] {
                mask = contact_mask::Mask::filled(count);
            } else {
                mask = contact_mask::Mask::for_voxels((edge as usize).pow(3));
                for z in min[2]..max[2] {
                    for y in min[1]..max[1] {
                        let index = (min[0] as i32 - p[0]
                            + edge * (y as i32 - p[1] + edge * (z as i32 - p[2])))
                            as usize;
                        for x in (0..extent[0]).step_by(64) {
                            let width = (extent[0] - x).min(64);
                            mask.insert_bits(index + x, u64::MAX >> (64 - width));
                        }
                    }
                }
            }
            mats.resize(mats.len() + count, mat);
        }
        return mask;
    }
    if !cell_is_air(w, p, edge) {
        mask = contact_mask::Mask::for_voxels((edge as usize).pow(3));
        // Column ceilings only certify sky. A crater/cavity under a surviving
        // roof can be empty too: the live bit volume proves it without decoding
        // or generating any material. Keep the same mask shape and visit cost.
        if !w.any_solid_box(min, max.map(|v| v - 1)) {
            return mask;
        }
        if (2..=64).contains(&edge) && w.batches_material_columns() {
            // Small cells share vertical terrain preparation too, without
            // clearing an 8 KiB plane for a 2x2 or 4x4 read.
            if edge <= 4 {
                read_cell_planes(w, p, edge, &mut mask, mats, &mut [0u16; 4 * 4]);
            } else if edge <= 16 {
                read_cell_planes(w, p, edge, &mut mask, mats, &mut [0u16; 16 * 16]);
            } else {
                read_cell_planes(w, p, edge, &mut mask, mats, &mut [0u16; 64 * 64]);
            }
            return mask;
        }
        let x0 = p[0].max(0);
        let x1 = (p[0] + edge).min(w.nx as i32);
        let mut cursor = World::mat_cursor();
        if x0 < x1 {
            for z in p[2].max(0)..(p[2] + edge).min(w.nz as i32) {
                for y in p[1].max(0)..(p[1] + edge).min(w.ny as i32) {
                    let mut bits = w.solid_bits(x0 as u32, y as u32, z as u32, (x1 - x0) as u32);
                    while bits != 0 {
                        let x = x0 + bits.trailing_zeros() as i32;
                        bits &= bits - 1;
                        let s = x - p[0] + edge * (y - p[1] + edge * (z - p[2]));
                        mask.insert(s as usize);
                        mats.push(material_cached(w, &mut cursor, [x, y, z]));
                    }
                }
            }
        }
    }
    mask
}

/// Canonical X/Y/Z payload from exact procedural columns and edited X rows.
fn read_cell_planes(
    w: &World,
    p: [i32; 3],
    edge: i32,
    mask: &mut contact_mask::Mask,
    mats: &mut Vec<u16>,
    plane: &mut [u16],
) {
    let x0 = p[0].max(0);
    let x1 = (p[0] + edge).min(w.nx as i32);
    let y0 = p[1].max(0);
    let y1 = (p[1] + edge).min(w.ny as i32);
    if x0 < x1 && y0 < y1 {
        let width = (x1 - x0) as u32;
        let full = u64::MAX >> (64 - width);
        let mut row_bits = [0u64; 64];
        for z in p[2].max(0)..(p[2] + edge).min(w.nz as i32) {
            let row_top = y1
                .min(w.column_box_ceiling([x0 as u32, z as u32], [x1 as u32, z as u32 + 1]) as i32);
            if row_top <= y0 {
                continue;
            }
            let (mut first, mut last) = (usize::MAX, 0usize);
            for (dy, slot) in row_bits[..(row_top - y0) as usize].iter_mut().enumerate() {
                let bits = w.solid_bits(x0 as u32, (y0 + dy as i32) as u32, z as u32, width);
                *slot = bits;
                if bits != 0 {
                    if first == usize::MAX {
                        first = dy;
                    }
                    last = dy + 1;
                }
            }
            if first == usize::MAX {
                continue;
            }
            let y_base = y0 + first as i32;
            w.material_plane(
                [x0 as u32, y_base as u32, z as u32],
                width as usize,
                last - first,
                edge as usize,
                plane,
            );
            // The live occupancy word is already the row's contact
            // mask. Copy solid runs at once; do not test and insert
            // every voxel again, or clear air that will never be read.
            for (local_y, &bits_word) in row_bits[first..last].iter().enumerate() {
                let mut bits = bits_word;
                if bits == 0 {
                    continue;
                }
                let y = y_base + local_y as i32;
                let index = local_y * edge as usize;
                let mask_index = (x0 - p[0] + edge * (y - p[1] + edge * (z - p[2]))) as usize;
                mask.insert_bits(mask_index, bits);
                if bits == full {
                    mats.extend_from_slice(&plane[index..index + width as usize]);
                } else {
                    while bits != 0 {
                        mats.push(plane[index + bits.trailing_zeros() as usize]);
                        bits &= bits - 1;
                    }
                }
            }
        }
    }
}

/// Every voxel of matter in a cell (`mats`, at least one) would refuse a
/// claim of the ground's `left` millijoules for want of energy, and none
/// is a dent at this pressure: the cell's ground contacts change nothing
/// (ADR-681).
fn spent_cell(
    m: &matter::Matter,
    c: &ExplosionConfig,
    pressure: u32,
    mats: &[u16],
    left: u64,
    depth: [i32; 2],
    top: i32,
) -> bool {
    if silent_soil(c, pressure, mats, top, depth[1]) {
        return true;
    }
    if c.material_energy_j == 0 || mats.is_empty() {
        return false;
    }
    // The predicate uses the deepest included voxel as a conservative
    // work bound, plus material, pressure and the remaining energy. Homogeneous ground must not recompute
    // the same fracture price for every one of its 8/27/64 subcells. IDs above
    // the bitmap retain the exact scalar path; there is no material limit.
    let mut seen = 0u64;
    for &mat in mats {
        if mat < 64 {
            let bit = 1u64 << mat;
            if seen & bit != 0 {
                continue;
            }
            seen |= bit;
        }
        if pressure < terrain_work(mat, depth[0], depth[1], c)
            || blast_ground_price(m, c, mat) <= left
        {
            return false;
        }
    }
    true
}

/// Cached horizontal column ceiling for wave cell `(cell[0], cell[2])`,
/// computed at most once per `(cx, cz)` column across a wave slice.
fn cell_ceiling_cached(
    w: &World,
    p: [i32; 3],
    edge: i32,
    cell: [i32; 3],
    n: usize,
    ceilings: &mut [i32],
) -> i32 {
    if cell[0] >= 0 && cell[2] >= 0 && (cell[0] as usize) < n && (cell[2] as usize) < n {
        let (cx, cz) = (cell[0] as usize, cell[2] as usize);
        let idx = cz * n + cx;
        let cached = ceilings[idx];
        if cached != i32::MIN {
            return cached;
        }
        let x0 = p[0].max(0);
        let z0 = p[2].max(0);
        let x1 = (p[0] + edge).min(w.nx as i32);
        let z1 = (p[2] + edge).min(w.nz as i32);
        let top = if x0 >= x1 || z0 >= z1 {
            0
        } else {
            w.column_box_ceiling([x0 as u32, z0 as u32], [x1 as u32, z1 as u32]) as i32
        };
        ceilings[idx] = top;
        top
    } else {
        let x0 = p[0].max(0);
        let z0 = p[2].max(0);
        let x1 = (p[0] + edge).min(w.nx as i32);
        let z1 = (p[2] + edge).min(w.nz as i32);
        if x0 >= x1 || z0 >= z1 {
            0
        } else {
            w.column_box_ceiling([x0 as u32, z0 as u32], [x1 as u32, z1 as u32]) as i32
        }
    }
}

fn cell_is_air_cached(
    w: &World,
    p: [i32; 3],
    edge: i32,
    cell: [i32; 3],
    n: usize,
    ceilings: &mut [i32],
) -> bool {
    let floor = p[1].max(0);
    if p[1] + edge <= 0 || floor >= w.ny as i32 {
        return true;
    }
    floor >= cell_ceiling_cached(w, p, edge, cell, n, ceilings)
}

/// No voxel of the wave cell at `p` with edge `edge` holds matter: every
/// column under it tops out below it (ADR-681). Exact, from the world's
/// column ceilings; a cell partly outside the world counts only its inside.
fn cell_is_air(w: &World, p: [i32; 3], edge: i32) -> bool {
    // Outside the world in height there is no matter; inside, only the
    // part of the cell from the floor up counts.
    let floor = p[1].max(0);
    if p[1] + edge <= 0 || floor >= w.ny as i32 {
        return true;
    }
    let x0 = p[0].max(0);
    let z0 = p[2].max(0);
    let x1 = (p[0] + edge).min(w.nx as i32);
    let z1 = (p[2] + edge).min(w.nz as i32);
    x0 >= x1
        || z0 >= z1
        || floor >= w.column_box_ceiling([x0 as u32, z0 as u32], [x1 as u32, z1 as u32]) as i32
}

fn cell_has_no_solid_cached(
    w: &World,
    p: [i32; 3],
    edge: i32,
    cell: [i32; 3],
    n: usize,
    ceilings: &mut [i32],
) -> bool {
    if cell_is_air_cached(w, p, edge, cell, n, ceilings) {
        return true;
    }
    let size = [w.nx as i32, w.ny as i32, w.nz as i32];
    let lo = std::array::from_fn(|a| p[a].max(0));
    let hi = std::array::from_fn(|a| (p[a] + edge).min(size[a]));
    (0..3).any(|a| lo[a] >= hi[a])
        || !w.any_solid_box(lo.map(|v| v as u32), hi.map(|v| (v - 1) as u32))
}

#[cfg(test)]
fn cell_has_no_solid(w: &World, p: [i32; 3], edge: i32) -> bool {
    if cell_is_air(w, p, edge) {
        return true;
    }
    let size = [w.nx as i32, w.ny as i32, w.nz as i32];
    let lo = std::array::from_fn(|a| p[a].max(0));
    let hi = std::array::from_fn(|a| (p[a] + edge).min(size[a]));
    (0..3).any(|a| lo[a] >= hi[a])
        || !w.any_solid_box(lo.map(|v| v as u32), hi.map(|v| (v - 1) as u32))
}

/// Every solid voxel is soil and even the nearest receives no pressure after
/// confinement. The exact world certificate includes committed chunk edits.
#[allow(clippy::too_many_arguments)]
fn confined_soil_box_cached(
    w: &World,
    p: [i32; 3],
    edge: i32,
    cell: [i32; 3],
    n: usize,
    ceilings: &mut [i32],
    pressure: u32,
    plane: i32,
    crater: Option<[i32; 3]>,
    c: &ExplosionConfig,
) -> bool {
    if c.soil_depth_cost == 0
        || pressure > soil_box_confinement(p, edge, plane, crater, c)
        || p.iter().any(|&v| v < 0)
    {
        return false;
    }
    let min = p.map(|v| v as u32);
    let max = p.map(|v| (v + edge) as u32);
    if max[0] > w.nx || max[1] > w.ny || max[2] > w.nz {
        return false;
    }
    let live_top =
        max[1].min(cell_ceiling_cached(w, p, edge, cell, n, ceilings).max(0) as u32);
    if min[1] >= live_top {
        return false;
    }
    let live_max = [max[0], live_top, max[2]];
    w.box_is_material_or_air(min, live_max, 1)
        || w.material_candidates(min, live_max)
            .is_some_and(|ids| ids.into_iter().all(|m| matches!(m, 0 | 1 | 7 | 8)))
}

#[cfg(test)]
fn confined_soil_box(
    w: &World,
    p: [i32; 3],
    edge: i32,
    pressure: u32,
    plane: i32,
    crater: Option<[i32; 3]>,
    c: &ExplosionConfig,
) -> bool {
    let mut ceilings = [i32::MIN; 1];
    confined_soil_box_cached(w, p, edge, [0; 3], 1, &mut ceilings, pressure, plane, crater, c)
}

/// A dome on the range (ADR-276): geometry from the layout, charge in the
/// wave units of the weapons.
#[derive(Clone, Debug)]
pub struct RangeShield {
    pub at: [i32; 3],
    pub radius: i32,
    pub charge: u32,
    /// Ticks left before a collapsed dome stands again; zero while it stands.
    pub down: u32,
    pub hits: u32,
}
impl RangeShield {
    fn new(d: &RangeShieldDef, capacity: u32) -> Self {
        Self {
            at: d.at,
            radius: d.radius,
            charge: capacity,
            down: 0,
            hits: 0,
        }
    }
    /// The predicate's view of the dome: a collapsed one catches nothing.
    pub fn dome(&self) -> Shield {
        Shield {
            x: self.at[0],
            y: self.at[1],
            z: self.at[2],
            r: self.radius,
            owner: 0,
            charge: if self.down > 0 {
                0
            } else {
                self.charge.min(i32::MAX as u32) as i32
            },
        }
    }
    pub fn standing(&self) -> bool {
        self.down == 0 && self.charge > 0
    }
}
/// A round caught by a dome this tick, for the renderer's flash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShieldHit {
    pub shield: usize,
    pub at: [i32; 3],
    pub drained: u32,
    pub collapsed: bool,
}
fn shot_point(p: [i32; 3]) -> Point {
    Point {
        x: p[0],
        y: p[1],
        z: p[2],
        owner: 1,
    }
}

#[path = "range_artillery.rs"]
mod artillery;
#[path = "range_contact.rs"]
mod contact;
#[path = "range_fire.rs"]
pub mod fire;
#[path = "range_heat_exchange.rs"]
pub mod heat_exchange;
#[path = "range_thermal.rs"]
pub mod thermal;
#[path = "range_weapons.rs"]
pub mod weapons;

#[path = "range_ai.rs"]
pub mod ai;
#[path = "range_battle.rs"]
pub mod battle;
#[path = "range_build_plans.rs"]
pub mod build_plans;

/// Per-tick diagnostics only; never serialized or included in the state hash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollapseWork {
    pub fresh_edits: usize,
    pub queued: usize,
    pub submitted: usize,
    /// Why edits waited this tick (analysis 240, C1). Bit 0: some edits lie
    /// in a live wave's field; bit 1: some lie next to a claimed cell; bit 2:
    /// a body's source digs have not drained, and the whole pass waits.
    pub blocked_by: u8,
    /// Consecutive ticks with collapse work and no pass at all, in this
    /// runtime (starts anew after restore).
    pub blocked_ticks: u32,
    pub gather_candidates: usize,
    pub gather_buffer_peak: usize,
    pub frontier_walks: usize,
    pub frontier_reuses: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlateRetryGate {
    crumb_room: usize,
    bodies_free: usize,
    usable_body_cap: usize,
    fragments_len: usize,
    resting_fragments: usize,
    max_fragments: u32,
    max_flying: u32,
    max_resting: u32,
    hull_reserve: u32,
    autonomous_resting_cap: u32,
    rebake_resting_threshold: u32,
    rebake_batch_hysteresis: u32,
    rebake_cells_per_tick: usize,
    rebake_materials_hash: u64,
    canopy_pulverize_mask: u32,
    fragment_side: u8,
    autonomous: bool,
    battle_mode: bool,
    backlog_len: usize,
}

pub struct BlastRange {
    // Derived once from the constructed layout; never part of tick work.
    motion_defaults: Vec<motion_tuning::Values>,
    debris_defaults: modding::tuning::Blast,
    material_defaults: Vec<material_tuning::DefaultValues>,
    pub battle: battle::Battle,
    pub combustion: fire::Combustion,
    pub heat_exchange: heat_exchange::Exchange,
    pub thermals: thermal::Thermals,
    pub thermal_tuning: modding::unit_heat::Tuning,
    pub streams: weapons::Streams,
    pub matter: matter::Matter,
    pub world: World,
    /// Side, height and side of this range in world units (ADR-315). The
    /// layout says it; without a layout it is the stock [`SIZE`].
    size: [u32; 3],
    pub config: ExplosionConfig,
    weapon_initial: ExplosionConfig,
    weapon_configured: bool,
    pub tick: u32,
    pub shell: Option<[Fx; 3]>,
    velocity: [Fx; 3],
    pub impact: Option<[i32; 3]>,
    pub impact_tick: u32,
    pub explosion: Option<Explosion>,
    pub removed: usize,
    pub units: Vec<RangeUnit>,
    pub layout: Option<RangeLayout>,
    // Immutable generator/roster selection, independent of the equipped weapon.
    extended: bool,
    witness: bool,
    pub removed_materials: [usize; 16],
    pub surface_work: SurfaceWork,
    kinetic: kinetic::Pending,
    /// Transient renderer notification; authoritative values live above.
    pub surface_changed: Vec<[i32; 3]>,
    pub fire_tick: u32,
    pub gun: RangeUnit,
    pub player: bool,
    pub patrols_running: bool,
    pub attack: Option<usize>,
    /// Automatically acquire a live range target; moving keeps it enabled.
    pub auto_attack: bool,
    /// A player-issued route survives aiming and automatic target changes.
    /// Stream pursuit routes may still stop or replan at firing distance.
    manual_route: bool,
    pub aim: Option<[i32; 3]>,
    pub turret: crate::turret::Traverse,
    turret_limits: crate::turret::Limits,
    pub navigation: modding::navigation::Navigation,
    /// Fixed-size, local pool for terrain-only route continuations. Runtime
    /// infrastructure, never part of the authoritative snapshot or hash.
    navigation_pool: Option<rayon::ThreadPool>,
    /// Differential oracle only; never part of a product build or snapshot.
    #[cfg(test)]
    full_hull_lists: bool,
    navigation_workers: usize,
    /// Fixed-size pool every tick runs in (analysis 240, B4): the physics
    /// phases' Rayon work used the global pool, sized by the machine's
    /// core count. Built on the first step; runtime infrastructure, never
    /// in the snapshot or the hash.
    physics_pool: Option<rayon::ThreadPool>,
    physics_workers: usize,
    /// Client read-replica mode: retains configured worker counts for telemetry
    /// without instantiating duplicate Rayon thread pools on the render thread.
    pub(crate) replica_mode: bool,
    pub(crate) published_explosion_or_section_busy: Option<bool>,
    pub(crate) published_unloading_bays: Option<Vec<(u16, usize, [i32; 2])>>,
    pub(crate) walking_ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    pub shields: Vec<RangeShield>,
    /// Transient renderer notification, like `surface_changed`.
    pub shield_hits: Vec<ShieldHit>,
    shield_tuning: modding::shield::ShieldTuning,
    /// Authoritative heat and fire (ADR-277).
    pub heat: Heat,
    heat_tuning: modding::heat::HeatTuning,
    /// Columns of resting debris and their tops, rebuilt each tick from
    /// the pieces (ADR-292); derived, not saved.
    pub rubble: nav::vehicle::Rubble,
    /// Allocation-only scratch, rebuilt from current inputs; not saved/hashed.
    rubble_scratch: crate::burst::RubbleScratch,
    /// Derived hull/world change tracker for `SettledGrid` support wake; not saved/hashed.
    debris_env_tracker: DebrisEnvTracker,
    /// Prints of `rubble` by page as the last step built it (ADR-426,
    /// ADR-427). In the snapshot: the pages the rubble changed on read the
    /// same in a restored run as in the continuing one.
    rubble_print: nav::vehicle::RubblePrint,
    /// Whether `rubble` is the map `rubble_print` was built from: false
    /// until the first step of a new or restored range, whose `rubble`
    /// holds nothing (ADR-465). Derived, not saved.
    rubble_fresh: bool,
    /// Diagnostic reference path and last publication work, not saved/hashed.
    full_rubble_print: bool,
    pub rubble_print_work: nav::vehicle::RubblePrintWork,
    /// The batch's support graph over the range's world (ADR-299): what
    /// the tick's edits leave hanging is dug out and becomes pieces.
    collapse: CollapseLayer,
    granular: granular::Flow,
    pub water: water::Water,
    lab_tools_tuning: modding::lab_tools::Tuning,
    upheaval: upheaval::Upheaval,
    /// Cohesive terrain the layer tore loose, falling whole until it
    /// lands and bakes back into the world (ADR-300). In the snapshot.
    pub bodies: Bodies,
    /// Cells that fell for want of support. In the snapshot and the hash.
    pub collapsed_cells: u64,
    /// Pages the last drain's applied edits touched (ADR-306, ADR-427): a
    /// route search in flight keeps what it scanned elsewhere. In the
    /// snapshot.
    world_changed: nav::vehicle::Changed,
    /// Edits the layer has not seen yet: each waits while its chunk lies in
    /// a live wave's field or next to a claimed cell, and the layer takes
    /// the rest in a batch. The latest edit per cell. In the snapshot.
    collapse_backlog: CollapseBacklog,
    /// Persisted (optional snapshot section 94) gate pausing pure capacity-deferred
    /// plate triggers while all plate capacity/policy inputs remain bit-identical
    /// and no edits occur, avoiding tick-by-tick retries with exact save/restore parity.
    plate_retry_gate: Option<PlateRetryGate>,
    /// The data ceiling on one fallen body; the room in the pool caps it
    /// further tick by tick.
    collapse_cap: usize,
    pub collapse_work: CollapseWork,
    /// Whole-map search work spent since construction (ADR-680), in the
    /// units of `global_work_per_tick`. Diagnostics: not saved, not hashed.
    pub coarse_work: u64,
    /// What the motion phase left of the tick's start allowance for
    /// fine searches (ADR-691): the orders phase after it starts searches
    /// in place while a whole start slice fits, and sets the rest up
    /// unwalked. Scratch, recomputed each tick before the orders; not
    /// saved, not hashed.
    fine_start_left: usize,
    /// Dig economy, on a layout with an economy section (ADR-672). In the
    /// snapshot from version 62.
    mining: Option<economy::Mining>,
    economic_power: Option<(u32, Vec<Option<(u64, u64)>>)>,
    build_plans: build_plans::Plans,
    /// Units produced during the run, appended after the layout's (ADR-675):
    /// with the authored layout they are the roster. In the snapshot from
    /// version 65, right after the layout.
    spawned: Vec<economy::produce::Spawned>,
}

/// The refused source motion is already normal to the other hull. Subtract
/// that hull's own motion on the same line: a convoy closing slowly should
/// not shove like a head-on collision at the same engine speed.
fn relative_contact_velocity(
    incoming: phys::V3,
    source: [Fx; 3],
    target: [Fx; 3],
    target_velocity: phys::V3,
) -> phys::V3 {
    let line = phys::V3::new(target[0].sub(source[0]), Fx::ZERO, target[2].sub(source[2]));
    let distance2 = line.len_sq();
    if distance2 == Fx::ZERO {
        return phys::V3::ZERO;
    }
    let other_normal = line.scale(target_velocity.dot(line).div(distance2));
    let relative = line
        .scale(incoming.dot(line).div(distance2))
        .sub(other_normal);
    if relative.dot(line) <= Fx::ZERO {
        phys::V3::ZERO
    } else {
        relative
    }
}

/// Physics workers of a scene until told otherwise: a constant, never the
/// machine's core count (CLAUDE.md, ADR-080).
const DEFAULT_PHYSICS_WORKERS: usize = 8;

// The crowded full-map battle uses a larger persistent pool; smaller
// rosters retain the training battle's pool. This affects scheduling only.
fn default_navigation_workers(units: usize) -> usize {
    if units >= 48 {
        8
    } else {
        4
    }
}

impl BlastRange {
    /// Physics and route workers of this scene, both fixed pools.
    pub fn worker_counts(&self) -> [usize; 2] {
        [self.physics_workers, self.navigation_workers]
    }
    #[inline]
    pub fn is_replica(&self) -> bool {
        self.replica_mode
    }
    /// Marks this `BlastRange` as a client read-replica so worker count changes
    /// update telemetry metadata without spawning duplicate Rayon pools or retaining
    /// a duplicate world-scale `CollapseLayer`.
    pub fn set_replica_mode(&mut self, enabled: bool) {
        let was_replica = self.replica_mode;
        self.replica_mode = enabled;
        if enabled {
            self.physics_pool = None;
            self.navigation_pool = None;
            let tiny = World::new(1, 1, 1, 1, Box::new(RangeTerrain::new(false, None)));
            self.collapse = CollapseLayer::new(&tiny);
        } else if was_replica {
            let mut collapse = CollapseLayer::new(&self.world);
            collapse.set_max_body_cells(self.collapse_cap);
            collapse.set_chunk_map(Box::new(|n, f| {
                if n < 4 {
                    (0..n).map(f).collect()
                } else {
                    (0..n).into_par_iter().map(f).collect()
                }
            }));
            self.collapse = collapse;
            self.published_explosion_or_section_busy = None;
            self.published_unloading_bays = None;
            self.matter.published_felling_pending = None;
            self.kinetic.published_pending = None;
            self.battle.published_wave_progress = None;
            self.world.clear_published_state();
            let seq = self.matter.debris.render_seq();
            self.matter.debris.set_published_replica_state(seq, None, &[]);
        }
    }
    /// Set a fixed physics-worker count for this scene (1..=8). The tick's
    /// result does not depend on it; only its wall time does.
    pub fn set_physics_workers(&mut self, workers: usize) -> bool {
        if !(1..=8).contains(&workers) {
            return false;
        }
        if workers != self.physics_workers {
            self.physics_workers = workers;
            self.physics_pool = None;
        }
        true
    }
    /// Set a fixed route-worker count for this scene. One keeps the serial
    /// path; all worker counts execute the same logical search allowances.
    pub fn set_navigation_workers(&mut self, workers: usize) -> bool {
        if !(1..=8).contains(&workers) {
            return false;
        }
        if self.replica_mode {
            self.navigation_pool = None;
            self.navigation_workers = workers;
            return true;
        }
        let pool = if workers == 1 {
            None
        } else {
            match rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .thread_name(|i| format!("range-nav-{i}"))
                .build()
            {
                Ok(pool) => Some(pool),
                Err(_) => return false,
            }
        };
        self.navigation_pool = pool;
        self.navigation_workers = workers;
        true
    }
    /// Runtime `.ron` tuning overrides across all six walking data packs.
    /// Locomotion mode and `walking-ml` weights round-trip through `BlastRange` snapshots.
    pub fn apply_walking_overrides(
        &mut self,
        wt: Option<std::sync::Arc<modding::walking_terrain::Tuning>>,
        ml: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
        nav: Option<modding::navigation::Navigation>,
    ) {
        self.apply_full_walking_overrides(wt, ml, nav, None, None, None);
    }

    /// Sets a range-wide runtime `walking-ml` override across all existing units,
    /// `gun.motion`, and any future factory-produced or spawned units.
    /// Normalizes a stock-identical pack to `None` so default `Hybrid` emits zero
    /// extra snapshot bytes while non-stock modes and custom packs round-trip.
    pub fn set_walking_ml_override(
        &mut self,
        ml: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    ) {
        let ml = ml.filter(|m| **m != *motion::stock_walking_ml());
        self.walking_ml_override = ml.clone();
        self.gun.motion.set_walking_ml_override(ml.clone());
        for u in &mut self.units {
            u.motion.set_walking_ml_override(ml.clone());
        }
    }

    /// Enables or clears opt-in per-tick locomotion & ML diagnostics on all units (`0` snapshot/hash bytes).
    pub fn set_locomotion_trace(&mut self, enabled: bool) {
        for u in &mut self.units {
            u.motion.trace_anchors(enabled);
            if enabled {
                u.motion.clear_anchor_trace();
            }
        }
    }

    /// Resets per-tick locomotion trace buffers before stepping one tick.
    pub fn clear_locomotion_traces(&mut self) {
        for u in &mut self.units {
            u.motion.clear_anchor_trace();
        }
    }

    /// Laboratory-only helper: buckles the next healthy leg on `actor` to test limp locomotion.
    pub fn lab_buckle_next_leg(&mut self, actor: usize) -> Option<(usize, usize)> {
        if !self.layout.as_ref().is_some_and(|l| l.laboratory) {
            return None;
        }
        let yaw = self.turret.angle;
        let u = self.units.get_mut(actor)?;
        let total = u.motion.rigs().len();
        if total == 0 {
            return None;
        }
        let leg = (0..total)
            .find(|&i| !u.motion.legs_lost[i] && !u.motion.legs_buckled[i])?;
        u.motion.legs_buckled[leg] = true;
        u.revision = u.revision.wrapping_add(1);
        u.update_pose(yaw);
        let healthy = (0..total)
            .filter(|&i| !u.motion.legs_lost[i] && !u.motion.legs_buckled[i])
            .count();
        Some((leg, healthy))
    }

    /// Laboratory-only helper: restores buckled/lost legs on `actor`.
    pub fn lab_restore_legs(&mut self, actor: usize) -> bool {
        if !self.layout.as_ref().is_some_and(|l| l.laboratory) {
            return false;
        }
        let yaw = self.turret.angle;
        let Some(u) = self.units.get_mut(actor) else {
            return false;
        };
        if u.motion.rigs().is_empty() {
            return false;
        }
        u.motion.legs_buckled.fill(false);
        u.motion.legs_lost.fill(false);
        u.revision = u.revision.wrapping_add(1);
        u.update_pose(yaw);
        true
    }

    /// Laboratory-only helper: applies a lateral test impulse (`shove`) to `actor` to test balance recovery.
    pub fn lab_shove_unit(&mut self, actor: usize, side_sign: i32) -> bool {
        if !self.layout.as_ref().is_some_and(|l| l.laboratory) {
            return false;
        }
        let Some(u) = self.units.get_mut(actor) else {
            return false;
        };
        let head = u.motion.drive.head;
        let (hc, hs) = crate::ride::heading_of(head);
        let sign = Fx::from_int(side_sign.signum());
        let mag = Fx::from_int(18);
        let impulse = phys::V3::new(hs.neg().mul(mag).mul(sign), Fx::ZERO, hc.mul(mag).mul(sign));
        u.motion.shove = u.motion.shove.add(impulse);
        true
    }

    /// Applies runtime `.ron` tuning overrides (`walking-terrain`, `walking-ml`,
    /// `range-navigation`, `sim`, `spider`, `walker-rig`) across the range and
    /// every spawned unit without recompiling.
    pub fn apply_full_walking_overrides(
        &mut self,
        wt: Option<std::sync::Arc<modding::walking_terrain::Tuning>>,
        ml: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
        nav: Option<modding::navigation::Navigation>,
        sim: Option<&crate::Tuning>,
        spider: Option<&modding::spider::Tuning>,
        walker_rig: Option<&modding::walker_rig::Tuning>,
    ) {
        let ml_provided = ml.is_some();
        let ml = ml.filter(|m| **m != *motion::stock_walking_ml());
        if ml_provided {
            self.walking_ml_override = ml.clone();
            self.gun.motion.set_walking_ml_override(ml.clone());
        }
        if let Some(n) = nav {
            self.navigation = n;
            self.world.prepare_navigation(n.fell.materials);
        }
        let fallback_course;
        let course = match self.layout.as_ref().and_then(|l| l.course.as_ref()) {
            Some(c) => c,
            None => {
                fallback_course = RangeLayout::from_ron(include_str!(
                    "../../../data/range-motion-yard.ron"
                ))
                .expect("stock motion yard")
                .course
                .expect("stock course");
                &fallback_course
            }
        };
        let turret_yaw = self.turret.angle;
        let world_size = [self.world.nx, self.world.nz];
        let search_env_changed = wt.is_some() || nav.is_some();
        for u in &mut self.units {
            u.motion.set_walking_terrain_override(wt.clone(), course);
            if ml_provided {
                u.motion.set_walking_ml_override(ml.clone());
            }
            if let Some(n) = nav {
                u.motion.set_navigation_override(&u.body, u.kind, n);
            }
            let resettled = u.motion.apply_chassis_overrides(
                &u.body,
                u.kind,
                course,
                sim,
                spider,
                walker_rig,
            );
            if search_env_changed {
                u.motion.rehydrate_active_searches(world_size);
            }
            if resettled {
                u.update_pose(turret_yaw);
            }
        }
    }
    /// Known chunks, component nodes, chunks needing an anchor path and edges.
    pub fn support_graph_size(&self) -> [usize; 4] {
        self.collapse.graph_size()
    }
    pub fn target(&self) -> [i32; 3] {
        if let Some(id) = self.attack {
            if let Some(u) = self.units.get(id) {
                let mut p = if self.config.delivery == modding::explosion::Delivery::Kinetic {
                    battle::aim_point(u)
                } else {
                    u.world_pos([
                        u.body.core.0 as usize,
                        u.body.core.1 as usize,
                        u.body.core.2 as usize,
                    ])
                };
                let dx = Fx::from_int(p[0]).sub(self.gun.motion.pos[0]);
                let dz = Fx::from_int(p[2]).sub(self.gun.motion.pos[2]);
                let time = if self.config.delivery == modding::explosion::Delivery::Laser {
                    Fx::ZERO
                } else {
                    dx.mul(dx)
                        .add(dz.mul(dz))
                        .sqrt()
                        .div(Fx::from_int(self.config.shell_speed))
                        .max(Fx::from_ratio(1, 1000))
                };
                let velocity = u.motion.velocity();
                p[0] += velocity.x.mul(time).to_int_trunc();
                p[2] += velocity.z.mul(time).to_int_trunc();
                return p;
            }
        }
        if let Some(p) = self.aim {
            return p;
        }
        self.layout.as_ref().map_or(
            if self.config.motion == ProjectileMotion::Direct {
                ENERGY_TARGET
            } else {
                TARGET
            },
            |r| r.target,
        )
    }

    pub fn aim_angle(&self) -> i32 {
        let target = self.target();
        let origin = if self.point_gun() {
            self.layout.as_ref().unwrap().gun.map(Fx::from_int)
        } else {
            self.gun.motion.pos
        };
        let x = Fx::from_int(target[0]).sub(origin[0]);
        let z = Fx::from_int(target[2]).sub(origin[2]);
        fx::angle::atan2(z.raw(), x.raw())
    }
    /// Actual actuator direction, shared by muzzle, flight and presentation.
    pub fn heading(&self) -> [Fx; 3] {
        Self::heading_at(self.turret.angle)
    }
    fn heading_at(angle: i32) -> [Fx; 3] {
        let x = fx::angle::cos(angle);
        let z = fx::angle::sin(angle);
        let length = x.mul(x).add(z.mul(z)).sqrt();
        if length == Fx::ZERO {
            return [Fx::ONE, Fx::ZERO, Fx::ZERO];
        }
        [x.div(length), Fx::ZERO, z.div(length)]
    }
    pub fn muzzle(&self) -> [Fx; 3] {
        if let Some(l) = self.layout.as_ref().filter(|l| l.gun_point) {
            return l.gun.map(Fx::from_int);
        }
        {
            let muzzles = self.stream_muzzles();
            if !muzzles.is_empty() {
                // Heavy rounds use one barrel per reload. Keep the launched
                // barrel selected through flight and impact so its charge,
                // projectile trail and flash all start at the same place.
                let fired = u32::from(self.shell.is_some() || self.impact.is_some());
                return muzzles[self.streams.serial.wrapping_sub(fired) as usize % muzzles.len()];
            }
        }
        Self::tank_muzzle(&self.gun, self.heading())
    }
    fn tank_muzzle(gun: &RangeUnit, d: [Fx; 3]) -> [Fx; 3] {
        [
            gun.motion.pos[0].add(d[0].mul(Fx::from_int(30))),
            gun.motion.pos[1].add(Fx::from_int(23)),
            gun.motion.pos[2].add(d[2].mul(Fx::from_int(30))),
        ]
    }
    /// Author an editable point at the original gun's aimed barrel, without
    /// building another world or copying weapon dimensions into the editor.
    pub fn authored_muzzle(layout: &RangeLayout) -> [i32; 3] {
        if layout.gun_point {
            return layout.gun;
        }
        let gun = RangeUnit::of_kind(layout.gun_kind, layout.gun);
        let x = Fx::from_int(layout.target[0]).sub(gun.motion.pos[0]);
        let z = Fx::from_int(layout.target[2]).sub(gun.motion.pos[2]);
        let angle = fx::angle::atan2(z.raw(), x.raw());
        let muzzle = weapons::muzzles(&gun, angle)
            .first()
            .copied()
            .unwrap_or_else(|| Self::tank_muzzle(&gun, Self::heading_at(angle)));
        muzzle.map(Fx::to_int_trunc)
    }
    pub fn new(config: ExplosionConfig) -> Self {
        Self::build(config, None)
    }
    pub fn with_layout(
        config: ExplosionConfig,
        mut layout: RangeLayout,
    ) -> Result<Self, String> {
        economy::produce::starting_crews(&mut layout);
        Self::with_saved_layout(config, layout)
    }

    /// A snapshot already records its complete starting roster. Reapplying
    /// today's scenario defaults here would silently change older saves.
    fn with_saved_layout(mut config: ExplosionConfig, layout: RangeLayout) -> Result<Self, String> {
        placement::Validator::default()
            .validate(&layout)
            .map_err(|e| e.to_string())?;
        config.unit_ablation_resistance = layout.unit_resistance;
        Ok(Self::build(config, Some(layout)))
    }

    /// Replace an experiment in place. All recoverable validation happens
    /// before moving the old world; errors leave the experiment usable.
    /// Authored layouts retain AI tuning. The layout-less factory retains
    /// its legacy defaults, just as a newly constructed experiment does.
    pub fn reset_world(
        &mut self,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &placement::Validator,
    ) -> Result<(), String> {
        let next = self.reset_candidate(config, layout, validator)?;
        *self = next;
        Ok(())
    }
    // On success the caller commits immediately. Runtime can move the existing
    // navigation pool into the candidate before discarding the old experiment.
    fn reset_candidate(
        &mut self,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &placement::Validator,
    ) -> Result<Self, String> {
        if let Some(layout) = layout {
            self.rebuilt_with_layout(config, layout, validator)
        } else {
            config.validate()?;
            Ok(Self::new(config))
        }
    }

    /// Reuse the occupancy allocation, restoring only damaged or reauthored
    /// columns. Validation precedes mutation: errors preserve the old scene.
    /// On success the caller must replace/discard `self` immediately; its world
    /// has moved into the returned fresh experiment.
    pub fn rebuilt_with_layout(
        &mut self,
        config: ExplosionConfig,
        layout: RangeLayout,
        validator: &placement::Validator,
    ) -> Result<Self, String> {
        self.rebuilt_with_layout_observed(config, layout, validator, |_| {})
    }
    /// Same reset with phase markers for the manual interaction benchmark.
    pub fn rebuilt_with_layout_observed(
        &mut self,
        mut config: ExplosionConfig,
        mut layout: RangeLayout,
        validator: &placement::Validator,
        mut completed: impl FnMut(&'static str),
    ) -> Result<Self, String> {
        economy::produce::starting_crews(&mut layout);
        config.unit_ablation_resistance = layout.unit_resistance;
        config.validate()?;
        let ai_tuning = self.battle.ai.tuning;
        ai_tuning.validate()?;
        let ml_allied = self.battle.ai.ml_allied.clone();
        let ml_enemy = self.battle.ai.ml_enemy.clone();
        let walking_ml = self.walking_ml_override.clone();
        let terrain = validator.prepare(&layout).map_err(|e| e.to_string())?;
        completed("validate");
        let Some(old) = self.layout.as_ref().filter(|old| old.size == layout.size) else {
            let world = World::new(
                layout.size[0],
                layout.size[1],
                layout.size[2],
                config.edits_per_tick,
                Box::new(terrain.with_tree_cache(layout.size)),
            );
            completed("world");
            let witness = config.unit_ablation_resistance > 0;
            let mut next = Self::build_in_world_observed_for(
                config,
                Some(layout),
                true,
                witness,
                world,
                self.replica_mode,
                &mut completed,
            );
            next.configure_enemy_ai(ai_tuning)
                .expect("validated AI tuning");
            next.set_battle_ai_ml_overrides(Some(ml_allied), Some(ml_enemy));
            next.set_walking_ml_override(walking_ml);
            completed("ai");
            return Ok(next);
        };
        let areas = RangeTerrain::changed_areas(old, &layout);
        // Leave only a tiny placeholder in the scene being retired.
        let mut world = std::mem::replace(
            &mut self.world,
            World::new(1, 1, 1, 1, Box::new(RangeTerrain::new(false, None))),
        );
        world.reset_generator_regions(Box::new(terrain), &areas);
        completed("world");
        world.max_edits_per_tick = config.edits_per_tick;
        let witness = config.unit_ablation_resistance > 0;
        let mut next = Self::build_in_world_observed_for(
            config,
            Some(layout),
            true,
            witness,
            world,
            self.replica_mode,
            &mut completed,
        );
        next.configure_enemy_ai(ai_tuning)
            .expect("validated AI tuning");
        next.set_battle_ai_ml_overrides(Some(ml_allied), Some(ml_enemy));
        next.set_walking_ml_override(walking_ml);
        completed("ai");
        Ok(next)
    }
    pub fn same_authored_terrain(&self, layout: &RangeLayout) -> bool {
        self.layout.as_ref().is_some_and(|old| {
            old.size == layout.size && RangeTerrain::changed_areas(old, layout).is_empty()
        })
    }

    fn build(config: ExplosionConfig, layout: Option<RangeLayout>) -> Self {
        let extended = layout.is_some() || config.motion == ProjectileMotion::Direct;
        let witness = config.unit_ablation_resistance > 0;
        Self::build_scene(config, layout, extended, witness)
    }
    fn build_scene(
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        extended: bool,
        witness: bool,
    ) -> Self {
        let size = layout.as_ref().map_or(SIZE, |r| r.size);
        let world = World::new(
            size[0],
            size[1],
            size[2],
            config.edits_per_tick,
            Box::new(RangeTerrain::new(extended, layout.clone()).with_tree_cache(size)),
        );
        Self::build_in_world(config, layout, extended, witness, world)
    }
    fn build_in_world(
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        extended: bool,
        witness: bool,
        world: World,
    ) -> Self {
        Self::build_in_world_observed(config, layout, extended, witness, world, &mut |_| {})
    }
    fn build_in_world_observed(
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        extended: bool,
        witness: bool,
        world: World,
        completed: &mut impl FnMut(&'static str),
    ) -> Self {
        Self::build_in_world_observed_for(
            config, layout, extended, witness, world, false, completed,
        )
    }
    fn build_in_world_observed_for(
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        extended: bool,
        witness: bool,
        world: World,
        replica: bool,
        completed: &mut impl FnMut(&'static str),
    ) -> Self {
        let navigation = modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .expect("navigation");
        world.prepare_navigation(navigation.fell.materials);
        completed("navigation");
        let size = [world.nx, world.ny, world.nz];
        let stock =
            crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("stock tuning");
        let mut collapse = if replica {
            let tiny = World::new(1, 1, 1, 1, Box::new(RangeTerrain::new(false, None)));
            CollapseLayer::new(&tiny)
        } else {
            CollapseLayer::new(&world)
        };
        collapse.set_max_body_cells(stock.max_body_cells as usize);
        // Chunks label on the tick's pool; results come back in index
        // order, so the layer's answers do not depend on it (plan 240, G4).
        collapse.set_chunk_map(Box::new(|n, f| {
            if n < 4 {
                (0..n).map(f).collect()
            } else {
                (0..n).into_par_iter().map(f).collect()
            }
        }));
        completed("collapse");
        let bodies = Bodies::new(
            stock.max_bodies,
            Fx::from_ratio(
                config.gravity,
                crate::TICKS_PER_SECOND * crate::TICKS_PER_SECOND,
            ),
        );
        let mut units: Vec<RangeUnit> = if let Some(r) = &layout {
            r.units
                .iter()
                .enumerate()
                .map(|(i, u)| {
                    let mut unit = if let Some(def) = r.unit_bodies.get(&i) {
                        let body = RangeUnit::authored_body(u.kind, def).expect("validated body");
                        let mut unit = RangeUnit::with_body(u.kind, u.at, body);
                        unit.authored_fuel = def.fuel;
                        unit.authored_template = Some(std::sync::Arc::new(unit.body.clone()));
                        unit
                    } else {
                        RangeUnit::placed(u.kind, u.allied, u.at, r.battle)
                    };
                    let head = i32::from(r.unit_yaw(i)) * fx::angle::FULL / 4;
                    if unit.motion.drive.head != head {
                        unit.motion.drive.head = head;
                        unit.update_pose(head);
                    }
                    unit
                })
                .collect()
        } else {
            witness
                .then(|| RangeUnit::new(WITNESS))
                .into_iter()
                .collect()
        };
        let mut gun = RangeUnit::of_kind(
            layout.as_ref().map_or(RangeUnitKind::Tank, |r| r.gun_kind),
            layout.as_ref().map_or(GUN, |r| r.gun),
        );
        completed("units");
        if let Some(c) = layout.as_ref().and_then(|r| r.course.as_ref()) {
            for u in units.iter_mut().chain(std::iter::once(&mut gun)) {
                u.apply_course(c);
            }
            for p in &c.patrols {
                if !units[p.unit].kind.emplacement() {
                    units[p.unit].motion.route = p.points.clone();
                    units[p.unit].motion.enabled = true;
                }
            }
        }
        let mut matter = matter::Matter::with_economy(&units, layout.as_ref().and_then(|l| l.economy.as_ref()));
        let combustion = fire::Combustion::new(&units, &mut matter);
        let mut mining = layout.as_ref().and_then(|l| {
            let data = l.economy.clone()?;
            // Sides as `allied` reads them (ADR-673).
            let sides = (0..units.len())
                .map(|id| l.units.get(id).is_some_and(|u| u.allied))
                .collect();
            let allied_store = matter.economy.banks[0].stock;
            Some(economy::Mining::new(
                data,
                &units,
                sides,
                &mut matter.economy.ledger,
                allied_store,
            ))
        });
        if let Some(m) = mining.as_mut() {
            m.price_products(&matter);
        }
        let shield_tuning =
            modding::shield::ShieldTuning::from_ron(include_str!("../../../data/shield.ron"))
                .expect("shield tuning");
        let shields = layout.as_ref().map_or_else(Vec::new, |r| {
            r.shields
                .iter()
                .map(|d| RangeShield::new(d, shield_tuning.capacity))
                .collect()
        });
        let mut battle = battle::Battle::new(&units, config.unit_ablation_resistance);
        if let Some(layout) = &layout {
            battle.apply_loadouts(&layout.units);
        }
        let mut streams = weapons::Streams::default();
        if gun.kind == RangeUnitKind::Spider {
            streams.tuning.laser = motion::spider_tuning().laser.clone();
        }
        let navigation_workers = default_navigation_workers(units.len());
        let motion_defaults = units
            .iter()
            .chain(std::iter::once(&gun))
            .map(|u| motion_tuning::values(&u.motion))
            .collect();
        let mut water = water::Water::new();
        water.seed(&world, layout.as_ref());
        let mut granular = granular::Flow::new();
        granular.seed(layout.as_ref());
        let mut result = Self {
            granular,
            water,
            lab_tools_tuning: modding::lab_tools::Tuning::stock(),
            upheaval: upheaval::Upheaval::new(),
            motion_defaults,
            debris_defaults: matter.tuning,
            material_defaults: material_tuning::defaults(&matter.economy.mats),
            battle,
            combustion,
            streams,
            heat_exchange: heat_exchange::Exchange::default(),
            thermals: thermal::Thermals::default(),
            kinetic: kinetic::Pending::default(),
            thermal_tuning: modding::unit_heat::Tuning::from_ron(include_str!(
                "../../../data/unit-heat.ron"
            ))
            .expect("unit heat tuning"),
            matter,
            gun,
            player: false,
            patrols_running: true,
            attack: None,
            auto_attack: false,
            manual_route: false,
            aim: None,
            world,
            size,
            fire_tick: config.fire_tick,
            weapon_initial: config,
            weapon_configured: false,
            config,
            tick: 0,
            shell: None,
            velocity: [Fx::ZERO; 3],
            impact: None,
            impact_tick: 0,
            explosion: None,
            removed: 0,
            units,
            layout,
            extended,
            witness,
            removed_materials: [0; 16],
            surface_work: SurfaceWork::new(),
            surface_changed: Vec::new(),
            turret: crate::turret::Traverse::new(0),
            turret_limits: crate::turret::Limits::of(
                modding::turret::Turret::from_ron(include_str!("../../../data/turret.ron"))
                    .expect("turret limits"),
                crate::TICKS_PER_SECOND,
            ),
            navigation,
            navigation_pool: None,
            #[cfg(test)]
            full_hull_lists: false,
            navigation_workers,
            physics_pool: None,
            physics_workers: DEFAULT_PHYSICS_WORKERS,
            replica_mode: replica,
            published_explosion_or_section_busy: None,
            published_unloading_bays: None,
            walking_ml_override: None,
            shields,
            shield_hits: Vec::new(),
            shield_tuning,
            heat: Heat::default(),
            heat_tuning: modding::heat::HeatTuning::from_ron(include_str!(
                "../../../data/heat.ron"
            ))
            .expect("heat tuning"),
            rubble: nav::vehicle::Rubble::new(),
            rubble_scratch: Default::default(),
            debris_env_tracker: Default::default(),
            rubble_print: nav::vehicle::RubblePrint::default(),
            rubble_fresh: false,
            full_rubble_print: false,
            rubble_print_work: Default::default(),
            collapse,
            bodies,
            collapsed_cells: 0,
            world_changed: nav::vehicle::Changed::default(),
            collapse_backlog: CollapseBacklog::default(),
            plate_retry_gate: None,
            collapse_cap: stock.max_body_cells as usize,
            collapse_work: CollapseWork::default(),
            coarse_work: 0,
            fine_start_left: 0,
            mining,
            economic_power: None,
            spawned: Vec::new(),
            build_plans: build_plans::Plans::default(),
        };
        result.turret = crate::turret::Traverse::new(result.aim_angle());
        result.gun.update_pose(result.turret.angle);
        result.sync_ground_admission();
        if let Some(layout) = result
            .layout
            .as_ref()
            .filter(|l| !l.initial_debris.is_empty())
        {
            let mut cells = Vec::new();
            for piece in &layout.initial_debris {
                for z in piece.min[2]..piece.max[2] {
                    for y in piece.min[1]..piece.max[1] {
                        for x in piece.min[0]..piece.max[0] {
                            cells.push(([x as u32, y as u32, z as u32], piece.material));
                        }
                    }
                }
            }
            let start = result.matter.debris.fragments.len();
            let (_, returned) = result.matter.debris.pieces_from_cells(
                &mut result.world,
                &cells,
                &mut result.matter.economy,
                &result.matter.tuning,
                4,
            );
            if returned > 0 {
                eprintln!("authored debris: {returned} cells retained as terrain because the fragment pool is full");
            }
            for f in &mut result.matter.debris.fragments[start..] {
                f.resting = true;
            }
        }
        // Generator-authored laboratory blocks have no initial edit event.
        // Wake their support checks too: a suspended solid must fall when the
        // experiment starts, even if the sand below it is already at rest.
        if let Some(l) = result.layout.as_ref().filter(|l| l.laboratory) {
            for b in &l.blocks {
                if b.min[1] <= l.ground_level
                    || b.material == 0
                    || b.material == modding::water::MATERIAL
                    || result.granular.tuning.material(b.material).is_some()
                {
                    continue;
                }
                for k in 0..8 {
                    let p: [u32; 3] = std::array::from_fn(|a| {
                        if k & (1 << a) == 0 {
                            b.min[a] as u32
                        } else {
                            b.max[a] as u32 - 1
                        }
                    });
                    result.collapse_backlog.insert(voxel::Edit::put(
                        p[0],
                        p[1],
                        p[2],
                        result.world.material(p[0], p[1], p[2]),
                    ));
                }
            }
        }
        result.apply_ready().expect("ready scenario initialization");
        completed("components");
        result
    }
    fn apply_ready(&mut self) -> Result<(), String> {
        let Some(ready) = self.layout.as_ref().and_then(|layout| layout.ready.clone()) else {
            return Ok(());
        };
        if ready.store > 0 {
            let store = self
                .mining
                .as_ref()
                .and_then(|m| m.haul())
                .map(|h| h.store(true))
                .ok_or("ready stock needs a store")?;
            let economy = &mut self.matter.economy;
            if economy.ledger.reveal(economy.ground, ready.store) != ready.store
                || economy.ledger.transfer(economy.ground, store, ready.store) != ready.store
            {
                return Err("ready stock exceeds its capacity".into());
            }
        }
        if ready.commander_stock > 0 || ready.enemy_commander_stock.unwrap_or(0) > 0 {
            let tanks: Vec<_> = self.units.iter().enumerate().filter_map(|(id, u)| {
                (u.kind == RangeUnitKind::Commander).then(|| self.mining.as_ref()?.tank(id).map(|tank| (tank, self.allied(id)))).flatten()
            }).collect();
            if tanks.len() != self.units.iter().filter(|u| u.kind == RangeUnitKind::Commander).count()
                || tanks.is_empty()
            {
                return Err("commander starting stock requires a tank".into());
            }
            let economy = &mut self.matter.economy;
            for (tank, allied) in tanks {
                let stock = if allied { ready.commander_stock } else { ready.enemy_commander_stock.unwrap_or(ready.commander_stock) };
                if economy.ledger.room(tank) < stock
                    || economy.ledger.reveal(economy.ground, stock) != stock
                    || economy.ledger.transfer(economy.ground, tank, stock) != stock
                {
                    return Err("commander starting stock exceeds its capacity".into());
                }
            }
        }
        for stock in ready.tank_stock {
            let tank = self.mining.as_ref().and_then(|m| m.tank(stock.actor))
                .ok_or("ready cargo needs a unit tank")?;
            let ledger = &mut self.matter.economy.ledger;
            let ground = self.matter.economy.ground;
            if ledger.room(tank) < stock.amount || ledger.reveal(ground, stock.amount) != stock.amount
                || ledger.transfer(ground, tank, stock.amount) != stock.amount {
                return Err("ready cargo exceeds its capacity".into());
            }
        }
        for order in ready.construction {
            let site = self
                .create_construction_site(order.kind, true, order.at)
                .ok_or("ready construction site is occupied")?;
            if !self.set_construction_quota_inner(site, order.quota) {
                return Err("ready construction quota is invalid".into());
            }
        }
        for order in ready.production {
            if self.enqueue_product(order.actor, order.kind, true)
                != battle::commands::Outcome::Applied
            {
                return Err("ready production order was rejected".into());
            }
        }
        Ok(())
    }
    pub fn heat_tuning(&self) -> &modding::heat::HeatTuning {
        &self.heat_tuning
    }
    pub fn shield_tuning(&self) -> &modding::shield::ShieldTuning {
        &self.shield_tuning
    }
    /// The first dome whose surface lies between two swept points: a dome
    /// is a wall for a round crossing it either way (ADR-040).
    fn dome_crossed(&self, a: [i32; 3], b: [i32; 3]) -> Option<usize> {
        let (pa, pb) = (shot_point(a), shot_point(b));
        self.shields.iter().position(|s| {
            let d = s.dome();
            inside(&d, &pa) != inside(&d, &pb)
        })
    }
    /// The round is spent against the dome: its wave energy leaves the
    /// charge, and a dome drained to nothing collapses for the tuned outage.
    fn absorb(&mut self, i: usize, at: [i32; 3]) {
        self.absorb_work(i, at, self.config.energy);
    }
    fn absorb_work(&mut self, i: usize, at: [i32; 3], drain: u32) {
        let overload = self.shield_tuning.overload_ticks;
        let s = &mut self.shields[i];
        let drained = drain.min(s.charge);
        let collapsed = s.charge <= drain;
        s.charge -= drained;
        s.hits += 1;
        if collapsed {
            s.down = overload;
        }
        self.shield_hits.push(ShieldHit {
            shield: i,
            at,
            drained,
            collapsed,
        });
    }

    /// Complete authoritative snapshot of this test range. Visual gas is absent.
    /// Side, height and side of this range in world units (ADR-315).
    pub fn ground_level(&self) -> i32 {
        self.layout.as_ref().map_or(FLOOR, |l| l.ground_level)
    }
    pub fn size(&self) -> [u32; 3] {
        self.size
    }
    /// Whether ground claims wait for their digs: their materials need
    /// snapshot version 61 (ADR-659).
    fn has_open_claims(&self) -> bool {
        self.matter.debris.claims() > 0
    }
    /// Whether a hull has a whole-map search in flight: the snapshot then
    /// wraps its format in version 66 and appends the searches (ADR-680).
    fn has_coarse_searches(&self) -> bool {
        self.units
            .iter()
            .chain(std::iter::once(&self.gun))
            .any(|u| u.motion.coarse_waited().is_some())
    }
    /// The whole-map searches in flight, by slot; the gun is the last slot.
    fn save_coarse_searches(&self, b: &mut fx::blob::Blob) {
        let slots: Vec<_> = self
            .units
            .iter()
            .chain(std::iter::once(&self.gun))
            .enumerate()
            .filter(|(_, u)| u.motion.coarse_waited().is_some())
            .collect();
        b.u32(slots.len() as u32);
        for (id, u) in slots {
            b.u32(id as u32);
            u.motion.save_coarse(b);
        }
    }
    fn load_coarse_searches(&mut self, s: &mut fx::blob::Scan) -> Option<()> {
        let count = s.u32() as usize;
        if count > self.units.len() + 1 {
            return None;
        }
        let size = [self.world.nx, self.world.nz];
        let mut last = None;
        for _ in 0..count {
            let id = s.u32() as usize;
            if last.is_some_and(|l| id <= l) || id > self.units.len() {
                return None;
            }
            last = Some(id);
            let u = if id == self.units.len() {
                &mut self.gun
            } else {
                &mut self.units[id]
            };
            if !u.motion.load_coarse(s, size) {
                return None;
            }
        }
        // Version 66 exists only to carry searches.
        (count > 0).then_some(())
    }
    pub fn snapshot(&self) -> Vec<u8> {
        let mut b = fx::blob::Blob::new();
        self.snapshot_into(&mut b);
        b.v
    }
    fn save_policy_overrides(&self, b: &mut fx::blob::Blob) {
        let stock_ai = ai::Controller::stock_ml();
        let default_ai = ai::Controller::default_ml();
        let allied_diff = self.battle.ai.ml_allied.as_ref() != default_ai.as_ref();
        let enemy_diff = self.battle.ai.ml_enemy.as_ref() != default_ai.as_ref();
        let walking_diff = self
            .walking_ml_override
            .as_ref()
            .filter(|m| ***m != *motion::stock_walking_ml());
        let flags = u8::from(allied_diff)
            | (u8::from(enemy_diff) << 1)
            | (u8::from(walking_diff.is_some()) << 2);
        if flags == 0 {
            return;
        }
        b.u32(88);
        b.u8(flags);
        let save_ai = |t: &modding::battle_ai_ml::Tuning, b: &mut fx::blob::Blob| {
            if *t == stock_ai.with_mode(t.mode) {
                b.u8(0);
                b.u8(t.mode as u8);
            } else {
                b.u8(1);
                b.bool(t.enabled);
                b.u8(t.mode as u8);
                b.u32(t.version);
                for v in [
                    t.target_weight_milli,
                    t.los_block_penalty,
                    t.focus_bonus,
                    t.wounded_finish_bonus,
                    t.kite_threshold,
                    t.flank_threshold,
                    t.cover_threshold,
                    t.kite_step,
                ] {
                    b.i32(v);
                }
                for &w in &t.target_l1.w {
                    b.u8(w as u8);
                }
                for &bi in &t.target_l1.b {
                    b.u16(bi as u16);
                }
                for &w in &t.target_l2.w {
                    b.u8(w as u8);
                }
                for &bi in &t.target_l2.b {
                    b.u16(bi as u16);
                }
            }
        };
        if allied_diff {
            save_ai(&self.battle.ai.ml_allied, b);
        }
        if enemy_diff {
            save_ai(&self.battle.ai.ml_enemy, b);
        }
        if let Some(wml) = walking_diff {
            let stock_walk = motion::stock_walking_ml();
            if **wml == stock_walk.with_mode(wml.mode) {
                b.u8(0);
                b.u8(wml.mode as u8);
            } else {
                let has_dmg = wml.has_damage_route();
                b.u8(if has_dmg { 2 } else { 1 });
                b.bool(wml.enabled);
                b.u8(wml.mode as u8);
                for v in [
                    wml.motor_weight_milli,
                    wml.quad_motor_weight_milli,
                    wml.octo_motor_weight_milli,
                    wml.foothold_weight_milli,
                    wml.limp_sway_max_pct,
                    wml.limp_speed_min_pct,
                    wml.limp_stance_bias_max_pct,
                    wml.limp_lift_max_pct,
                    wml.limp_deadline_bias_max_milli,
                    wml.nav_weight_milli,
                    wml.nav_steer_max_deg,
                    wml.nav_speed_min_pct,
                ] {
                    b.i32(v);
                }
                if has_dmg {
                    b.i32(wml.damage_route_margin);
                }
                for s in [
                    wml.leg_w1.as_slice(),
                    wml.leg_w2.as_slice(),
                    wml.motor_w1.as_slice(),
                    wml.motor_w2.as_slice(),
                    wml.foot_w1.as_slice(),
                    wml.foot_w2.as_slice(),
                    wml.limp_hull_w1.as_slice(),
                    wml.limp_hull_w2.as_slice(),
                    wml.limp_leg_w1.as_slice(),
                    wml.limp_leg_w2.as_slice(),
                    wml.nav_w1.as_slice(),
                    wml.nav_w2.as_slice(),
                ] {
                    for &w in s {
                        b.u8(w as u8);
                    }
                }
                if has_dmg {
                    for s in [
                        wml.damage_route_w1.as_slice(),
                        wml.damage_route_w2.as_slice(),
                    ] {
                        for &w in s {
                            b.u8(w as u8);
                        }
                    }
                }
                for s in [
                    wml.leg_b1.as_slice(),
                    wml.leg_b2.as_slice(),
                    wml.motor_b1.as_slice(),
                    wml.motor_b2.as_slice(),
                    wml.foot_b1.as_slice(),
                    wml.foot_b2.as_slice(),
                    wml.limp_hull_b1.as_slice(),
                    wml.limp_hull_b2.as_slice(),
                    wml.limp_leg_b1.as_slice(),
                    wml.limp_leg_b2.as_slice(),
                    wml.nav_b1.as_slice(),
                    wml.nav_b2.as_slice(),
                ] {
                    for &bi in s {
                        b.u16(bi as u16);
                    }
                }
                if has_dmg {
                    for s in [
                        wml.damage_route_b1.as_slice(),
                        wml.damage_route_b2.as_slice(),
                    ] {
                        for &bi in s {
                            b.u16(bi as u16);
                        }
                    }
                }
            }
        }
    }
    #[allow(clippy::type_complexity)]
    fn load_policy_overrides(
        s: &mut fx::blob::Scan,
    ) -> Option<(
        Option<std::sync::Arc<modding::battle_ai_ml::Tuning>>,
        Option<std::sync::Arc<modding::battle_ai_ml::Tuning>>,
        Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    )> {
        let flags = s.u8();
        if flags == 0 || (flags & !0b111) != 0 {
            return None;
        }
        let stock_ai = ai::Controller::stock_ml();
        let default_ai = ai::Controller::default_ml();
        let load_ai =
            |s: &mut fx::blob::Scan| -> Option<std::sync::Arc<modding::battle_ai_ml::Tuning>> {
                use modding::battle_ai_ml::{BattleAiMode, RawLayer, Tuning, TGT_HID, TGT_IN, TGT_OUT};
                let parse_mode = |code: u8| match code {
                    0 => Some(BattleAiMode::Rules),
                    1 => Some(BattleAiMode::Hybrid),
                    2 => Some(BattleAiMode::Ml),
                    _ => None,
                };
                match s.u8() {
                    0 => {
                        let mode = parse_mode(s.u8())?;
                        let decoded = stock_ai.with_mode(mode);
                        if decoded == **default_ai {
                            return None;
                        }
                        Some(std::sync::Arc::new(decoded))
                    }
                    1 => {
                        let min_bytes =
                            1 + 1 + 4 + 8 * 4 + TGT_IN * TGT_HID + TGT_HID * 2 + TGT_HID * TGT_OUT + TGT_OUT * 2;
                        if s.left() < min_bytes {
                            return None;
                        }
                        let enabled = s.bool();
                        let mode = parse_mode(s.u8())?;
                        let version = s.u32();
                        let target_weight_milli = s.i32();
                        let los_block_penalty = s.i32();
                        let focus_bonus = s.i32();
                        let wounded_finish_bonus = s.i32();
                        let kite_threshold = s.i32();
                        let flank_threshold = s.i32();
                        let cover_threshold = s.i32();
                        let kite_step = s.i32();
                        let target_l1 = RawLayer {
                            in_dim: TGT_IN,
                            out_dim: TGT_HID,
                            w: (0..TGT_IN * TGT_HID).map(|_| s.u8() as i8).collect(),
                            b: (0..TGT_HID).map(|_| s.u16() as i16).collect(),
                        };
                        let target_l2 = RawLayer {
                            in_dim: TGT_HID,
                            out_dim: TGT_OUT,
                            w: (0..TGT_HID * TGT_OUT).map(|_| s.u8() as i8).collect(),
                            b: (0..TGT_OUT).map(|_| s.u16() as i16).collect(),
                        };
                        let decoded = Tuning {
                            enabled,
                            mode,
                            version,
                            target_weight_milli,
                            los_block_penalty,
                            focus_bonus,
                            wounded_finish_bonus,
                            kite_threshold,
                            flank_threshold,
                            cover_threshold,
                            kite_step,
                            target_l1,
                            target_l2,
                        };
                        decoded.validate().ok()?;
                        if decoded == **stock_ai || decoded == stock_ai.with_mode(decoded.mode) {
                            return None;
                        }
                        Some(std::sync::Arc::new(decoded))
                    }
                    _ => None,
                }
            };
        let allied = if (flags & 1) != 0 {
            Some(load_ai(s)?)
        } else {
            None
        };
        let enemy = if (flags & 2) != 0 {
            Some(load_ai(s)?)
        } else {
            None
        };
        let walking = if (flags & 4) != 0 {
            use modding::walking_ml::{
                LocomotionMode, Tuning, DMG_ROUTE_HID, DMG_ROUTE_IN, DMG_ROUTE_OUT, FOOT_HID,
                FOOT_IN, FOOT_OUT, LEG_EMB, LEG_HID, LEG_IN, LIMP_HULL_HID, LIMP_HULL_IN,
                LIMP_HULL_OUT, LIMP_LEG_HID, LIMP_LEG_IN, LIMP_LEG_OUT, MOTOR_HID, MOTOR_IN,
                MOTOR_OUT, NAV_HID, NAV_IN, NAV_OUT,
            };
            let stock_walk = motion::stock_walking_ml();
            let parse_mode = |code: u8| match code {
                0 => Some(LocomotionMode::Classical),
                1 => Some(LocomotionMode::Hybrid),
                2 => Some(LocomotionMode::Ml),
                _ => None,
            };
            match s.u8() {
                0 => {
                    let mode = parse_mode(s.u8())?;
                    let decoded = stock_walk.with_mode(mode);
                    if decoded == *stock_walk {
                        return None;
                    }
                    Some(std::sync::Arc::new(decoded))
                }
                tag @ (1 | 2) => {
                    let has_dmg = tag == 2;
                    let weight_bytes = LEG_HID * LEG_IN
                        + LEG_EMB * LEG_HID
                        + MOTOR_HID * MOTOR_IN
                        + MOTOR_OUT * MOTOR_HID
                        + FOOT_HID * FOOT_IN
                        + FOOT_OUT * FOOT_HID
                        + LIMP_HULL_HID * LIMP_HULL_IN
                        + LIMP_HULL_OUT * LIMP_HULL_HID
                        + LIMP_LEG_HID * LIMP_LEG_IN
                        + LIMP_LEG_OUT * LIMP_LEG_HID
                        + NAV_HID * NAV_IN
                        + NAV_OUT * NAV_HID
                        + if has_dmg {
                            DMG_ROUTE_HID * DMG_ROUTE_IN + DMG_ROUTE_OUT * DMG_ROUTE_HID
                        } else {
                            0
                        };
                    let bias_bytes = 2
                        * (LEG_HID
                            + LEG_EMB
                            + MOTOR_HID
                            + MOTOR_OUT
                            + FOOT_HID
                            + FOOT_OUT
                            + LIMP_HULL_HID
                            + LIMP_HULL_OUT
                            + LIMP_LEG_HID
                            + LIMP_LEG_OUT
                            + NAV_HID
                            + NAV_OUT
                            + if has_dmg {
                                DMG_ROUTE_HID + DMG_ROUTE_OUT
                            } else {
                                0
                            });
                    let scalar_bytes = (12 + usize::from(has_dmg)) * 4;
                    if s.left() < 1 + 1 + scalar_bytes + weight_bytes + bias_bytes {
                        return None;
                    }
                    let enabled = s.bool();
                    let mode = parse_mode(s.u8())?;
                    let motor_weight_milli = s.i32();
                    let quad_motor_weight_milli = s.i32();
                    let octo_motor_weight_milli = s.i32();
                    let foothold_weight_milli = s.i32();
                    let limp_sway_max_pct = s.i32();
                    let limp_speed_min_pct = s.i32();
                    let limp_stance_bias_max_pct = s.i32();
                    let limp_lift_max_pct = s.i32();
                    let limp_deadline_bias_max_milli = s.i32();
                    let nav_weight_milli = s.i32();
                    let nav_steer_max_deg = s.i32();
                    let nav_speed_min_pct = s.i32();
                    let damage_route_margin = if has_dmg { s.i32() } else { 0 };
                    let leg_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let leg_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let motor_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let motor_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let foot_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let foot_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let limp_hull_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let limp_hull_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let limp_leg_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let limp_leg_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let nav_w1 = std::array::from_fn(|_| s.u8() as i8);
                    let nav_w2 = std::array::from_fn(|_| s.u8() as i8);
                    let damage_route_w1 = if has_dmg {
                        std::array::from_fn(|_| s.u8() as i8)
                    } else {
                        [0; DMG_ROUTE_HID * DMG_ROUTE_IN]
                    };
                    let damage_route_w2 = if has_dmg {
                        std::array::from_fn(|_| s.u8() as i8)
                    } else {
                        [0; DMG_ROUTE_OUT * DMG_ROUTE_HID]
                    };
                    let leg_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let leg_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let motor_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let motor_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let foot_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let foot_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let limp_hull_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let limp_hull_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let limp_leg_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let limp_leg_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let nav_b1 = std::array::from_fn(|_| s.u16() as i16);
                    let nav_b2 = std::array::from_fn(|_| s.u16() as i16);
                    let damage_route_b1 = if has_dmg {
                        std::array::from_fn(|_| s.u16() as i16)
                    } else {
                        [0; DMG_ROUTE_HID]
                    };
                    let damage_route_b2 = if has_dmg {
                        std::array::from_fn(|_| s.u16() as i16)
                    } else {
                        [0; DMG_ROUTE_OUT]
                    };
                    let decoded = Tuning {
                        enabled,
                        mode,
                        motor_weight_milli,
                        quad_motor_weight_milli,
                        octo_motor_weight_milli,
                        foothold_weight_milli,
                        limp_sway_max_pct,
                        limp_speed_min_pct,
                        limp_stance_bias_max_pct,
                        limp_lift_max_pct,
                        limp_deadline_bias_max_milli,
                        nav_weight_milli,
                        nav_steer_max_deg,
                        nav_speed_min_pct,
                        damage_route_margin,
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
                        nav_w1,
                        nav_b1,
                        nav_w2,
                        nav_b2,
                        damage_route_w1,
                        damage_route_b1,
                        damage_route_w2,
                        damage_route_b2,
                    };
                    decoded.validate().ok()?;
                    if decoded == *stock_walk || decoded == stock_walk.with_mode(decoded.mode) {
                        return None;
                    }
                    Some(std::sync::Arc::new(decoded))
                }
                _ => None,
            }
        } else {
            None
        };
        s.ok().then_some((allied, enemy, walking))
    }
    fn snapshot_into(&self, out: &mut fx::blob::Blob) {
        assert!(
            !self.replica_mode,
            "client replica cannot be snapshotted as authoritative simulation state"
        );
        let mut b = std::mem::take(out);
        b.v.clear();
        // The nested layout versions describe geometry; the outer envelope
        // also identifies the clock used by velocities and deadlines.
        b.u32(67);
        b.u32(crate::TICKS_PER_SECOND as u32);
        if let Some(gate) = self.plate_retry_gate {
            b.u32(94);
            b.u64(gate.crumb_room as u64);
            b.u64(gate.bodies_free as u64);
            b.u64(gate.usable_body_cap as u64);
            b.u64(gate.fragments_len as u64);
            b.u64(gate.resting_fragments as u64);
            b.u32(gate.max_fragments);
            b.u32(gate.max_flying);
            b.u32(gate.max_resting);
            b.u32(gate.hull_reserve);
            b.u32(gate.autonomous_resting_cap);
            b.u32(gate.rebake_resting_threshold);
            b.u32(gate.rebake_batch_hysteresis);
            b.u64(gate.rebake_cells_per_tick as u64);
            b.u64(gate.rebake_materials_hash);
            b.u32(gate.canopy_pulverize_mask);
            b.u8(gate.fragment_side);
            b.bool(gate.autonomous);
            b.bool(gate.battle_mode);
            b.u64(gate.backlog_len as u64);
        }
        let damage_detours: Vec<(u32, motion::DamageOpeningDetour)> = self
            .units
            .iter()
            .chain(std::iter::once(&self.gun))
            .enumerate()
            .filter_map(|(idx, u)| u.motion.damage_detour().map(|d| (idx as u32, d)))
            .collect();
        if !damage_detours.is_empty() {
            b.u32(93);
            b.u32(damage_detours.len() as u32);
            for (idx, d) in damage_detours {
                b.u32(idx);
                b.i32(d.waypoint[0]);
                b.i32(d.waypoint[1]);
                b.i32(d.final_goal[0]);
                b.i32(d.final_goal[1]);
                b.i32(d.origin[0]);
                b.i32(d.origin[1]);
                b.i32(d.head);
                b.i32(d.away_sign);
                b.i32(d.clearance);
                b.u32(d.ticks_elapsed);
            }
        }
        let razlom_origins: Vec<(u32, [Fx; 3])> = self
            .battle
            .rounds
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| {
                (r.weapon == battle::Weapon::Laser
                    && self
                        .units
                        .get(r.owner)
                        .is_some_and(|u| u.kind == RangeUnitKind::RazlomT3)
                    && r.previous != r.pos)
                    .then_some((idx as u32, r.previous))
            })
            .collect();
        let rebake_cursor_id = self
            .matter
            .debris
            .rebake_cursor_id
            .filter(|&rc| {
                !self.matter.debris.fragments.is_empty()
                    && rc > 0
                    && rc <= self.matter.debris.next_id
            });
        let felling_cursor = self
            .matter
            .felling_cursor
            .filter(|_| self.matter.felling_pending() > 0);
        let explosion_hib = self.explosion.as_ref().and_then(|e| {
            e.clean_hibernation_for_snapshot(
                &self.world,
                &self.matter,
                &self.units,
                &self.config,
                self.matter.remaining_mj,
            )
        });
        let wave_hibs =
            self.battle
                .collect_wave_hibernations(&self.world, &self.matter, &self.units);
        let env92_flags = u8::from(rebake_cursor_id.is_some())
            | (u8::from(felling_cursor.is_some()) << 1)
            | (u8::from(explosion_hib.is_some()) << 2)
            | (u8::from(!wave_hibs.is_empty()) << 3);
        if env92_flags != 0 {
            b.u32(92);
            b.u8(env92_flags);
            if let Some(rc) = rebake_cursor_id {
                b.u64(rc);
            }
            if let Some((p0, p1)) = felling_cursor {
                b.u64(p0);
                b.u64(p1);
            }
            if let Some(saved) = explosion_hib {
                saved.save(&mut b);
            }
            if !wave_hibs.is_empty() {
                b.u32(wave_hibs.len() as u32);
                for (idx, saved) in wave_hibs {
                    b.u32(idx);
                    saved.save(&mut b);
                }
            }
        }
        if !razlom_origins.is_empty() {
            b.u32(91);
            b.u32(razlom_origins.len() as u32);
            for (idx, prev) in razlom_origins {
                b.u32(idx);
                for v in prev {
                    b.fx(v);
                }
            }
        }
        if !self.rubble.structures().is_empty() {
            b.u32(90);
            self.rubble.structures().save_baseline(&mut b);
        }
        let commander_slots: Vec<_> = self.units.iter().chain(std::iter::once(&self.gun))
            .enumerate().filter(|(_, u)| u.kind == RangeUnitKind::Commander && !u.legacy_commander)
            .map(|(id, _)| id).collect();
        if !commander_slots.is_empty() {
            b.u32(89);
            b.u32(commander_slots.len() as u32);
            for id in commander_slots { b.u32(id as u32); }
        }
        self.save_policy_overrides(&mut b);
        if self.matter.debris.has_molten() {
            if let Some(dc) = self.matter.debris.molten.drain_cursor {
                b.u32(87);
                b.u64(dc);
            }
        }
        let water_pressure = self.water.has_state() && self.water.has_pressure_state();
        if water_pressure {
            b.u32(86);
        }
        let greben_slots: Vec<_> = self.units.iter().chain(std::iter::once(&self.gun))
            .enumerate().filter(|(_, u)| u.full_greben()).map(|(i, _)| i).collect();
        let greben_sites = self.full_greben_sites();
        if self.units.iter().chain(std::iter::once(&self.gun)).any(|u|!u.motion.feet.is_empty()) {
            b.u32(85);
        }
        if !greben_slots.is_empty() || !greben_sites.is_empty() {
            b.u32(84);
            b.u32(greben_slots.len() as u32);
            for id in greben_slots { b.u32(id as u32); }
            b.u32(greben_sites.len() as u32);
            for id in greben_sites { b.u32(id as u32); }
        }
        if self.units.iter().chain(std::iter::once(&self.gun)).any(|u|!u.motion.feet.is_empty()) {
            b.u32(83);
            self.rubble.sources().save_baseline(&mut b);
        }
        let siege_slots: Vec<_> = self.units.iter().chain(std::iter::once(&self.gun))
            .enumerate().filter(|(_, u)| u.articulated_siege()).map(|(i, _)| i).collect();
        if !siege_slots.is_empty() {
            b.u32(82);
            b.u32(siege_slots.len() as u32);
            for id in siege_slots { b.u32(id as u32); }
        }
        if !self.matter.debris.molten.cells.is_empty() {
            b.u32(81);
            self.matter.debris.molten.save(&mut b);
        }
        if self.units.iter().chain(std::iter::once(&self.gun)).any(|u|!u.motion.feet.is_empty()) {b.u32(80);}
        if self.build_plans.active() || self.construction_history_count()>32 {b.u32(79);self.build_plans.save(&mut b);}
        if self.has_pipes() {
            b.u32(78);
            self.save_pipes(&mut b);
        }
        let forms: Vec<_> = self
            .units
            .iter()
            .chain(std::iter::once(&self.gun))
            .enumerate()
            .filter(|(id, u)| u.skoba_form != 0 || self.drone_cargo(*id).is_some())
            .collect();
        if !forms.is_empty() {
            b.u32(77);
            b.u32(forms.len() as u32);
            for (id, u) in forms {
                b.u32(id as u32);
                b.u8(u.skoba_form);
            }
        }
        let walker_poses = self.has_walker_poses();
        if walker_poses {
            b.u32(76);
        }
        if self.upheaval.has_state() {
            b.u32(74);
        }
        let water_thermal = self.water.has_thermal_remainder();
        if water_thermal {
            b.u32(73);
        }
        let water_motion = self.water.has_motion();
        if water_motion {
            b.u32(72);
        }
        let grain_motion = self.granular.has_motion();
        if grain_motion {
            b.u32(71);
        }
        let upheaval = self.upheaval.has_state();
        if upheaval {
            b.u32(70);
        }
        let water = self.water.has_state();
        if water {
            b.u32(69);
        }
        let flow = self.granular.has_state();
        if flow {
            b.u32(68);
        }
        let construction = self.has_construction();
        if construction {
            b.u32(75);
        }
        // Whole-map searches in flight wrap the format below in version 66
        // and follow everything else (ADR-680); without one the bytes are
        // those of the version the range otherwise needs.
        let coarse = self.has_coarse_searches();
        if coarse {
            b.u32(66);
        }
        let version = if construction {
            75
        } else if self.has_production() {
            65
        } else if self.has_reclaim() {
            64
        } else if self.has_banks() {
            63
        } else if self.has_economy() {
            62
        } else if self.has_open_claims() {
            61
        } else if self.battle.has_wave_sides() {
            60
        } else if self.has_wave_energy() {
            59
        } else if self.weapon_configured {
            58
        } else if self.matter.density_history {
            57
        } else if self.has_material_tuning() {
            56
        } else if self.has_debris_tuning() {
            55
        } else if self.has_motion_tuning() {
            54
        } else if self.has_contact_resumes() {
            53
        } else if self.has_elevation() {
            52
        } else if self.gun.kind.canister() || self.units.iter().any(|u| u.kind.canister()) {
            51
        } else {
            self.kinetic.version()
        };
        b.u32(version);
        b.bool(self.extended);
        b.bool(self.witness);
        b.u32(self.fire_tick);
        if version >= 59 {
            b.bool(self.weapon_configured);
        }
        if version >= 58 {
            weapon_configuration::save(&self.weapon_initial, &mut b);
            weapon_configuration::save(&self.config, &mut b);
        }
        b.bool(self.layout.is_some());
        if let Some(r) = &self.layout {
            b.u8s(r.to_ron().expect("validated layout").as_bytes());
        }
        // Produced units, before every per-unit section (ADR-675).
        if version >= 65 {
            self.save_spawned(&mut b);
        }
        let material_format = if self.matter.density_history {
            57
        } else if self.has_material_tuning() {
            56
        } else {
            0
        };
        if version >= 58 {
            b.u8(material_format);
        }
        if version >= 56 {
            if version < 58 || material_format != 0 {
                self.save_material_tuning(&mut b);
            }
            b.bool(self.has_debris_tuning());
        }
        if version >= 55 {
            if self.has_debris_tuning() {
                self.save_debris_tuning(&mut b);
            }
            b.bool(self.has_motion_tuning());
        }
        self.turret.save(&mut b);
        b.bool(self.player);
        b.bool(self.patrols_running);
        b.usize(self.attack.unwrap_or(usize::MAX));
        b.bool(self.auto_attack);
        b.bool(self.aim.is_some());
        if let Some(p) = self.aim {
            for v in p {
                b.i32(v);
            }
        }
        b.u32(self.tick);
        b.bool(self.shell.is_some());
        if let Some(p) = self.shell {
            for v in p {
                b.fx(v);
            }
        }
        for v in self.velocity {
            b.fx(v);
        }
        b.bool(self.impact.is_some());
        if let Some(at) = self.impact {
            for v in at {
                b.i32(v);
            }
        }
        b.u32(self.impact_tick);
        b.usize(self.removed);
        for n in self.removed_materials {
            b.usize(n);
        }
        b.u32(self.surface_work.len() as u32);
        for (p, work) in &self.surface_work {
            for v in p {
                b.i32(*v);
            }
            b.u32(*work);
        }
        b.u32(self.units.len() as u32 + 1);
        for u in self.units.iter().chain(std::iter::once(&self.gun)) {
            for v in u.at {
                b.i32(v);
            }
            u.motion.save(&mut b);
            b.u64(u.revision);
            b.u32(u.dents.len() as u32);
            for (p, work) in &u.dents {
                for v in p {
                    b.u8(*v);
                }
                b.u32(*work);
            }
            b.usize(u.removed.len());
            b.usize(u.detached);
            for p in &u.removed {
                for v in p {
                    b.u8(*v);
                }
            }
            b.bool(u.section.is_some());
            if let Some(j) = &u.section {
                j.save_cut(&mut b);
            }
            b.u32(u.seg_removed.len() as u32);
            for (seg, p) in &u.seg_removed {
                b.u8(*seg);
                for v in p {
                    b.u8(*v);
                }
            }
            b.u32(u.seg_dents.len() as u32);
            for ((seg, p), work) in &u.seg_dents {
                b.u8(*seg);
                for v in p {
                    b.u8(*v);
                }
                b.u32(*work);
            }
            for gone in &u.seg_gone {
                b.bool(*gone);
            }
            b.u32(u.seg_shed.len() as u32);
            for seg in &u.seg_shed {
                b.u8(*seg);
            }
            b.usize(u.seg_detached);
        }
        self.world.save(&mut b);
        self.matter.save(&mut b);
        b.bool(self.explosion.is_some());
        if let Some(e) = &self.explosion {
            e.save(&mut b);
        }
        b.u32(self.shields.len() as u32);
        for s in &self.shields {
            b.u32(s.charge);
            b.u32(s.down);
            b.u32(s.hits);
        }
        self.heat.save(&mut b);
        self.collapse.save(&mut b);
        b.u64(self.collapsed_cells);
        b.u32(self.collapse_backlog.len() as u32);
        for (p, e) in self.collapse_backlog.cells() {
            for v in p {
                b.u32(*v);
            }
            b.u32(u32::from(e.mat));
        }
        self.bodies.save(&mut b);
        // Whether the last drain applied nothing; before version 40 all
        // that was known of it.
        b.bool(self.world_changed.is_empty());
        self.save_after(&mut b, 30);
        if coarse {
            self.save_coarse_searches(&mut b);
        }
        if flow {
            self.granular.save_legacy(&mut b);
        }
        if water {
            self.water.save_legacy(&mut b);
        }
        if upheaval {
            self.upheaval.save(&mut b);
        }
        if grain_motion {
            self.granular.save_motion(&mut b);
        }
        if water_motion {
            self.water.save_motion(&mut b);
        }
        if water_thermal {
            self.water.save_thermal_remainder(&mut b);
        }
        if walker_poses {
            self.save_walker_poses(&mut b);
        }
        if water_pressure {
            self.water.save_pressure(&mut b);
        }
        *out = b;
    }
    /// The sections appended to the snapshot after `version`, in order:
    /// the whole tail after the version-30 layout for a snapshot, and the
    /// part a test cuts off to forge an older one.
    fn save_after(&self, b: &mut fx::blob::Blob, version: u32) {
        let motion_tuned = self.has_motion_tuning();
        let debris_tuned = self.has_debris_tuning();
        let material_tuned = self.matter.density_history || self.has_material_tuning();
        let energy_split = self.has_wave_energy();
        // Version 62 holds every section of 61 (ADR-672), and 61 every
        // section of 60 (ADR-659).
        let economy = self.has_economy();
        let claims = self.has_open_claims() || economy;
        let sides = self.battle.has_wave_sides() || claims;
        let tuned = self.weapon_configured
            || motion_tuned
            || debris_tuned
            || material_tuned
            || energy_split
            || sides;
        if version < 31 {
            self.streams.save(b);
        }
        if version < 32 {
            self.thermals.save(b);
        }
        if version < 33 {
            self.heat_exchange.save(b);
        }
        if version < 34 {
            self.combustion.save(b);
        }
        if version < 35 {
            self.save_structure(b);
        }
        if version < 36 {
            self.battle.save(b);
        }
        // Version 39 held one print of the whole rubble map here.
        if version < 40 {
            self.world_changed.save(b);
            self.rubble_print.save(b);
        }
        if version < 41 {
            self.world.save_transfers(b);
        }
        if version < 42 {
            for actor in &self.battle.actors {
                b.u8(actor.weapon.map_or(0, |w| w as u8));
            }
        }
        if version < 45 {
            b.bool(self.manual_route);
        }
        if version < 46 {
            b.bool(self.battle.autonomous);
        }
        if version < 47 {
            if let Some(e) = &self.explosion {
                e.save_contacts(b);
            }
            self.battle.save_wave_contacts(b);
        }
        if version < 49
            && (tuned
                || self.has_contact_resumes()
                || !self.kinetic.jobs.is_empty()
                || self.gun.kind.canister()
                || self
                    .units
                    .iter()
                    .any(|u| u.kind.canister() || artillery::elevates(u.kind))
                || artillery::elevates(self.gun.kind))
        {
            let format = if self.has_production() {
                65
            } else if self.has_reclaim() {
                64
            } else if self.has_banks() {
                63
            } else if economy {
                62
            } else if claims {
                61
            } else if sides {
                60
            } else if energy_split {
                59
            } else if self.weapon_configured {
                58
            } else if material_tuned {
                56
            } else if debris_tuned {
                55
            } else if tuned {
                54
            } else if self.has_contact_resumes() {
                53
            } else if self.has_elevation() {
                52
            } else if self.gun.kind.canister() || self.units.iter().any(|u| u.kind.canister()) {
                51
            } else {
                self.kinetic.version()
            };
            self.kinetic.save_as(b, format);
        }
        if version < 52 && (tuned || self.has_contact_resumes() || self.has_elevation()) {
            self.save_laser_tracking(b);
        }
        if version < 53 && (tuned || self.has_contact_resumes()) {
            self.save_contact_resumes(b);
        }
        if version < 54 && motion_tuned {
            self.save_motion_tuning(b);
        }
        if version < 59 && (energy_split || sides) {
            self.save_wave_energy(b);
        }
        if version < 60 && sides {
            self.battle.save_wave_sides(b);
        }
        if let Some(m) = self.mining.as_ref().filter(|_| version < 62) {
            m.save(b);
        }
        // Version 63 holds every section of 62 and then the haul (ADR-673).
        if let Some(h) = self.mining.as_ref().and_then(|m| m.haul()) {
            if version < 63 {
                h.save(b);
            }
        }
        // Version 64 holds every section of 62, the haul when the range has
        // banks, and then the reclaim (ADR-674).
        if let Some(rc) = self.mining.as_ref().and_then(|m| m.reclaim()) {
            if version < 64 {
                rc.save(b);
            }
        }
        // Version 65 holds every section of 62, the haul and the reclaim
        // when the range has them, and then production (ADR-675).
        if (self.has_production() || self.has_construction()) && version < 65 {
            self.save_production(b);
        }
        // Version 75 adds drone assignments, typed batches and site progress.
        if self.has_construction() && version < 75 {
            self.save_construction(b);
        }
    }
    fn save_laser_tracking(&self, b: &mut fx::blob::Blob) {
        b.i32(self.gun.turret_pitch);
        for u in &self.units {
            b.i32(u.turret_pitch);
        }
        self.battle.save_laser_tracking(b);
        if let Some(e) = &self.explosion {
            for p in &e.turret_pitches {
                b.i32(*p);
            }
        }
        self.kinetic.save_pitches(b);
    }
    fn load_laser_tracking(&mut self, s: &mut fx::blob::Scan) -> Option<()> {
        let valid = artillery::valid_pitch;
        self.gun.turret_pitch = s.i32();
        if !valid(self.gun.turret_pitch, self.gun.kind) {
            return None;
        }
        for u in &mut self.units {
            u.turret_pitch = s.i32();
            if !valid(u.turret_pitch, u.kind) {
                return None;
            }
        }
        self.battle.load_laser_tracking(s, &self.units)?;
        self.gun.update_pose(self.turret.angle);
        for (u, actor) in self.units.iter_mut().zip(&self.battle.actors) {
            u.update_pose(actor.turret.angle);
        }
        if let Some(e) = &mut self.explosion {
            for (p, u) in e.turret_pitches.iter_mut().zip(&self.units) {
                *p = s.i32();
                if !valid(*p, u.kind) {
                    return None;
                }
            }
        }
        self.kinetic.load_pitches(s, &self.units)?;
        if let Some(e) = &self.explosion {
            e.validate_contacts(&self.units)?;
        }
        s.ok().then_some(())
    }
    fn has_elevation(&self) -> bool {
        std::iter::once(&self.gun)
            .chain(&self.units)
            .any(|u| artillery::elevates(u.kind) || u.kind == RangeUnitKind::Walker04)
    }
    fn save_structure(&self, b: &mut fx::blob::Blob) {
        for u in &self.units {
            for job in &u.seg_sections {
                b.bool(job.is_some());
                if let Some(job) = job {
                    job.save_cut(b);
                }
            }
        }
    }

    pub fn restore(config: ExplosionConfig, bytes: &[u8]) -> Option<Self> {
        Self::restore_with_limits(config, bytes, SnapshotLimits::DEFAULT).ok()
    }

    pub fn restore_with_limits(
        config: ExplosionConfig,
        bytes: &[u8],
        limits: SnapshotLimits,
    ) -> Result<Self, SnapshotDecodeError> {
        Self::restore_bounded_observed(config, bytes, limits, |_, _, _| {})
    }
    /// Pure decoder progress for diagnostics. Offset and optional unit index
    /// describe the last entered section if the snapshot is refused. Observing
    /// does not change validation, saved bytes, reconstructed state or hashes.
    pub fn restore_observed(
        config: ExplosionConfig,
        bytes: &[u8],
        observe: impl FnMut(&'static str, usize, Option<usize>),
    ) -> Option<Self> {
        Self::restore_bounded_observed(config, bytes, SnapshotLimits::DEFAULT, observe).ok()
    }

    fn restore_bounded_observed(
        config: ExplosionConfig,
        bytes: &[u8],
        limits: SnapshotLimits,
        observe: impl FnMut(&'static str, usize, Option<usize>),
    ) -> Result<Self, SnapshotDecodeError> {
        if bytes.len() > limits.encoded_bytes {
            return Err(SnapshotDecodeError::InputTooLarge {
                bytes: bytes.len() as u64,
                limit: limits.encoded_bytes as u64,
            });
        }
        let mut error = SnapshotDecodeError::InvalidSnapshot;
        Self::restore_inner(config, bytes, observe, |size| {
            limits.check_world(size).map_err(|why| error = why).ok()
        })
        .ok_or(error)
    }

    fn restore_inner(
        config: ExplosionConfig,
        bytes: &[u8],
        mut observe: impl FnMut(&'static str, usize, Option<usize>),
        check_world: impl FnOnce([u32; 3]) -> Option<()>,
    ) -> Option<Self> {
        observe("header", 0, None);
        let mut s = fx::blob::Scan::new(bytes);
        let mut version = s.u32();
        if version == 67 {
            if s.u32() != crate::TICKS_PER_SECOND as u32 {
                return None;
            }
            version = s.u32();
        } else if crate::TICKS_PER_SECOND != modding::clock::STREAM_HZ as i32 {
            return None;
        }
        let plate_retry_gate = if version == 94 {
            let gate = PlateRetryGate {
                crumb_room: usize::try_from(s.u64()).ok()?,
                bodies_free: usize::try_from(s.u64()).ok()?,
                usable_body_cap: usize::try_from(s.u64()).ok()?,
                fragments_len: usize::try_from(s.u64()).ok()?,
                resting_fragments: usize::try_from(s.u64()).ok()?,
                max_fragments: s.u32(),
                max_flying: s.u32(),
                max_resting: s.u32(),
                hull_reserve: s.u32(),
                autonomous_resting_cap: s.u32(),
                rebake_resting_threshold: s.u32(),
                rebake_batch_hysteresis: s.u32(),
                rebake_cells_per_tick: usize::try_from(s.u64()).ok()?,
                rebake_materials_hash: s.u64(),
                canopy_pulverize_mask: s.u32(),
                fragment_side: s.u8(),
                autonomous: s.bool(),
                battle_mode: s.bool(),
                backlog_len: usize::try_from(s.u64()).ok()?,
            };
            if !s.ok() || gate.backlog_len == 0 || !(1..=4).contains(&gate.fragment_side) {
                return None;
            }
            version = s.u32();
            Some(gate)
        } else {
            None
        };
        let damage_detours = if version == 93 {
            let count = s.u32() as usize;
            if count == 0
                || count > modding::range::MAX_RANGE_UNITS + 1
                || count > s.left() / 44
            {
                return None;
            }
            let mut list = Vec::with_capacity(count);
            let mut last_idx = None;
            for _ in 0..count {
                let idx = s.u32() as usize;
                if last_idx.is_some_and(|prev| prev >= idx) {
                    return None;
                }
                last_idx = Some(idx);
                let d = motion::DamageOpeningDetour {
                    waypoint: [s.i32(), s.i32()],
                    final_goal: [s.i32(), s.i32()],
                    origin: [s.i32(), s.i32()],
                    head: s.i32(),
                    away_sign: s.i32(),
                    clearance: s.i32(),
                    ticks_elapsed: s.u32(),
                };
                if !(0..fx::angle::FULL).contains(&d.head)
                    || !matches!(d.away_sign, -1 | 1)
                    || !(1..=256).contains(&d.clearance)
                {
                    return None;
                }
                list.push((idx, d));
            }
            version = s.u32();
            list
        } else {
            Vec::new()
        };
        let (rebake_cursor_id, felling_cursor, explosion_hib, wave_hibs) = if version == 92 {
            if s.left() < 5 {
                return None;
            }
            let flags = s.u8();
            if flags == 0 || (flags & !0x0f) != 0 {
                return None;
            }
            let rc = if flags & 1 != 0 {
                if s.left() < 8 {
                    return None;
                }
                let rc = s.u64();
                if rc == 0 {
                    return None;
                }
                Some(rc)
            } else {
                None
            };
            let fc = if flags & 2 != 0 {
                if s.left() < 16 {
                    return None;
                }
                Some((s.u64(), s.u64()))
            } else {
                None
            };
            let exp_hib = if flags & 4 != 0 {
                Some(wave_hibernation::WaveHibernationSaved::load(&mut s)?)
            } else {
                None
            };
            let whibs = if flags & 8 != 0 {
                if s.left() < 4 {
                    return None;
                }
                let count = s.u32() as usize;
                let per_entry = 4 + wave_hibernation::WaveHibernationSaved::WIRE_BYTES;
                if count == 0 || count > 1024 || count > s.left() / per_entry {
                    return None;
                }
                let mut list = Vec::with_capacity(count);
                let mut last_idx = None;
                for _ in 0..count {
                    let idx = s.u32() as usize;
                    if last_idx.is_some_and(|prev| prev >= idx) {
                        return None;
                    }
                    last_idx = Some(idx);
                    let saved = wave_hibernation::WaveHibernationSaved::load(&mut s)?;
                    list.push((idx, saved));
                }
                list
            } else {
                Vec::new()
            };
            version = s.u32();
            (rc, fc, exp_hib, whibs)
        } else {
            (None, None, None, Vec::new())
        };
        let razlom_origins = if version == 91 {
            let count = s.u32() as usize;
            if count == 0 || count > s.left() / 28 {
                return None;
            }
            let mut list = Vec::with_capacity(count);
            let mut last_idx = None;
            for _ in 0..count {
                let idx = s.u32() as usize;
                if last_idx.is_some_and(|prev| prev >= idx) {
                    return None;
                }
                last_idx = Some(idx);
                let prev = [s.fx(), s.fx(), s.fx()];
                list.push((idx, prev));
            }
            version = s.u32();
            Some(list)
        } else {
            None
        };
        let structures_baseline = if version == 90 {
            let baseline = nav::vehicle::support::Structures::load_baseline(&mut s)?;
            version = s.u32();
            Some(baseline)
        } else {
            None
        };
        let mut commander_slots = std::collections::BTreeSet::new();
        if version == 89 {
            let count = s.u32() as usize;
            if count == 0 || count > modding::range::MAX_RANGE_UNITS + 1 || count > s.left() / 4 {
                return None;
            }
            for _ in 0..count {
                let id = s.u32() as usize;
                if commander_slots.last().is_some_and(|&prev| prev >= id) { return None; }
                commander_slots.insert(id);
            }
            version = s.u32();
        }
        let policy_overrides = if version == 88 {
            let loaded = Self::load_policy_overrides(&mut s)?;
            version = s.u32();
            Some(loaded)
        } else {
            None
        };
        let molten_drain_cursor = if version == 87 {
            let dc = s.u64();
            if dc == 0 {
                return None;
            }
            version = s.u32();
            Some(dc)
        } else {
            None
        };
        let water_pressure = version == 86;
        if water_pressure {
            version = s.u32();
        }
        let mut greben_slots = std::collections::BTreeSet::new();
        let mut greben_sites = std::collections::BTreeSet::new();
        let foot_v2 = version == 85;
        if foot_v2 {
            version = s.u32();
        }
        if version == 84 {
            let count = s.u32() as usize;
            if count > modding::range::MAX_RANGE_UNITS + 1 || count > s.left() / 4 { return None; }
            let mut previous = None;
            for _ in 0..count {
                let id = s.u32() as usize;
                if previous.is_some_and(|p| p >= id) || !greben_slots.insert(id) { return None; }
                previous = Some(id);
            }
            let sites = s.u32() as usize;
            if sites > s.left() / 4 || sites > 1 << 20 || count + sites == 0 { return None; }
            let mut previous = None;
            for _ in 0..sites {
                let id = s.u32() as usize;
                if previous.is_some_and(|p| p >= id) || !greben_sites.insert(id) { return None; }
                previous = Some(id);
            }
            version = s.u32();
        }
        let support_baseline=if version==83 {
            let baseline=nav::vehicle::support::Sources::load_baseline(&mut s)?;
            version=s.u32();Some(baseline)
        } else {None};
        let mut siege_slots = std::collections::BTreeSet::new();
        if version == 82 {
            let count = s.u32() as usize;
            if count == 0 || count > bytes.len() / 4 { return None; }
            for _ in 0..count {
                if !siege_slots.insert(s.u32() as usize) { return None; }
            }
            version = s.u32();
        }
        let molten = if version == 81 {
            let state = crate::burst::molten::State::load(&mut s)?;
            version = s.u32();
            Some(state)
        } else { None };
        let live_support=version==80;
        if live_support {version=s.u32();}
        let plans=if version==79 {let plans=build_plans::Plans::load(&mut s)?;version=s.u32();plans}else{build_plans::Plans::default()};
        let mut pipes = Vec::new();
        if version == 78 {
            let n = s.u32() as usize;
            if n == 0 || n > modding::range::MAX_RANGE_UNITS || n > s.left() / 8 { return None; }
            for _ in 0..n {
                let entry = (s.u16(), s.u16(), s.u32());
                if pipes.last().is_some_and(|last: &(u16, u16, u32)| last.0 >= entry.0) { return None; }
                pipes.push(entry);
            }
            version = s.u32();
        }
        let mut skoba_forms = Vec::new();
        let explicit_skoba_forms = version == 77;
        if explicit_skoba_forms {
            let n = s.u32() as usize;
            if n == 0 || n > modding::range::MAX_RANGE_UNITS + 1 || n > s.left() / 5 {
                return None;
            }
            for _ in 0..n {
                let id = s.u32() as usize;
                let form = s.u8();
                if id > modding::range::MAX_RANGE_UNITS
                    || form > 2
                    || skoba_forms.last().is_some_and(|&(last, _)| id <= last)
                {
                    return None;
                }
                skoba_forms.push((id, form));
            }
            version = s.u32();
        }
        let walker_poses = version == 76;
        if walker_poses {
            version = s.u32();
        }
        let upheaval_scaled = version == 74;
        if upheaval_scaled {
            version = s.u32();
        }
        let water_thermal = version == 73;
        if water_thermal {
            version = s.u32();
        }
        let water_motion = version == 72;
        if water_motion {
            version = s.u32();
        }
        let grain_motion = version == 71;
        if grain_motion {
            version = s.u32();
        }
        let upheaval = version == 70;
        if upheaval {
            version = s.u32();
        }
        let water = version == 69;
        if water {
            version = s.u32();
        }
        let flow = version == 68;
        if flow {
            version = s.u32();
        }
        if version == 75 {
            version = s.u32();
        }
        // Version 66 wraps another with the whole-map searches in flight
        // (ADR-680).
        let coarse = version == 66;
        if coarse {
            version = s.u32();
        }
        if !(27..=75).contains(&version) {
            return None;
        }
        let extended = s.bool();
        let witness = s.bool();
        let fire_tick = s.u32();
        let weapon_configured = if version >= 59 {
            match s.u8() {
                0 => false,
                1 => true,
                _ => return None,
            }
        } else {
            version >= 58
        };
        let (config, configured) = if version >= 58 {
            let initial = weapon_configuration::load(&mut s)?;
            let current = weapon_configuration::load(&mut s)?;
            initial.validate().ok()?;
            current.validate().ok()?;
            (initial, Some(current))
        } else {
            (config, None)
        };
        let layout = if s.bool() {
            // A valid full catalogue exceeds 64 KiB in canonical pretty RON.
            // This is a decoder ceiling, not a different snapshot wire format.
            // Two million packed elevation/material samples take eight million bytes.
            let data = s.bounded_u8s(8 * 1024 * 1024)?;
            Some(RangeLayout::from_ron(std::str::from_utf8(data).ok()?).ok()?)
        } else {
            None
        };
        if !s.ok() || s.left() == 0 {
            return None;
        }
        check_world(layout.as_ref().map_or(SIZE, |layout| layout.size))?;
        observe("world_allocation", bytes.len() - s.left(), None);
        let mut r = if let Some(layout) = layout {
            Self::with_saved_layout(config, layout).ok()?
        } else {
            Self::build_scene(config, None, extended, witness)
        };
        // Version 65 is production's, with whatever sections the economy
        // has; 64 is the reclaim's, with or without banks; below it 63 is
        // exactly the banks'.
        if (version >= 62) != r.has_economy()
            || (version == 65 && !r.mining.as_ref().is_some_and(|m| m.production().is_some()))
            || (version < 65 && (version >= 64) != r.has_reclaim())
            || (version < 64 && (version >= 63) != r.has_banks())
        {
            return None;
        }
        if version >= 65 {
            observe("spawned", bytes.len() - s.left(), None);
            r.load_spawned(&mut s)?;
        }
        if let Some(current) = configured {
            // The constructor's pack and world limits come from the saved base.
            if r.config != config
                || r.layout
                    .as_ref()
                    .is_some_and(|l| current.unit_ablation_resistance != l.unit_resistance)
            {
                return None;
            }
            if !weapon_configured && current != r.config {
                return None;
            }
            r.config = current;
            r.weapon_configured = weapon_configured;
        }
        let material_format = if version >= 58 {
            match s.u8() {
                n @ (0 | 56 | 57) => n,
                _ => return None,
            }
        } else {
            version as u8
        };
        let debris_tuned = if version >= 56 {
            if material_format >= 56 {
                r.load_material_tuning(&mut s, material_format == 57)?;
            }
            match s.u8() {
                0 => false,
                1 => true,
                _ => return None,
            }
        } else {
            version == 55
        };
        let motion_tuned = if version >= 55 {
            // The following body/debris loaders validate against these ceilings.
            if debris_tuned {
                r.load_debris_tuning(&mut s)?;
            }
            match s.u8() {
                0 => false,
                1 => true,
                _ => return None,
            }
        } else {
            version == 54
        };
        if version < 51 && (r.gun.kind.canister() || r.units.iter().any(|u| u.kind.canister())) {
            return None;
        }
        if r.extended != extended {
            return None;
        }
        r.witness = witness;
        r.turret = crate::turret::Traverse::load(&mut s, r.turret_limits)?;
        r.player = s.bool();
        r.patrols_running = s.bool();
        let attack = s.usize();
        if attack != usize::MAX {
            if attack >= r.units.len() {
                return None;
            }
            r.attack = Some(attack);
        }
        r.auto_attack = version >= 30 && s.bool();
        if s.bool() {
            let aim: [i32; 3] = std::array::from_fn(|_| s.i32());
            if (0..3).any(|k| !(-384..=r.size[k] as i32 + 384).contains(&aim[k])) {
                return None;
            }
            r.aim = Some(aim);
        }
        r.fire_tick = fire_tick;
        r.tick = s.u32();
        if s.bool() {
            r.shell = Some(std::array::from_fn(|_| s.fx()));
        }
        r.velocity = std::array::from_fn(|_| s.fx());
        if !restored_round(r.shell.unwrap_or_default(), r.velocity, r.size) {
            return None;
        }
        if s.bool() {
            r.impact = Some(std::array::from_fn(|_| s.i32()));
        }
        r.impact_tick = s.u32();
        r.removed = s.usize();
        r.removed_materials = std::array::from_fn(|_| s.usize());
        observe("surface", bytes.len() - s.left(), None);
        let count = s.u32() as usize;
        if count > bytes.len() / 16 {
            return None;
        }
        for _ in 0..count {
            let p = std::array::from_fn(|_| s.i32());
            let work = s.u32();
            if work == 0
                || work > 1_000_000
                || (0..3).any(|a| p[a] < 0 || p[a] >= r.size[a] as i32)
                || r.surface_work.insert(p, work).is_some()
            {
                return None;
            }
        }
        if s.u32() as usize != r.units.len() + 1 {
            return None;
        }
        let gun_id = r.units.len();
        if commander_slots.last().is_some_and(|&id| id > gun_id) { return None; }
        for (id, u) in r.units.iter_mut().chain(std::iter::once(&mut r.gun)).enumerate() {
            if commander_slots.contains(&id) {
                if u.kind != RangeUnitKind::Commander { return None; }
            } else if u.kind == RangeUnitKind::Commander {
                *u = RangeUnit::legacy_commander_at(u.at);
                if id < gun_id { r.matter.replace_body_tables(id, u); }
                if let Some(c) = r.layout.as_ref().and_then(|l| l.course.as_ref()) { u.apply_course(c); }
            }
            if greben_slots.contains(&id) {
                if u.kind != RangeUnitKind::GrebenStorage { return None; }
            } else if u.kind == RangeUnitKind::GrebenStorage {
                *u = RangeUnit::of_kind_geometry(u.kind, u.at, true, false);
                if id < gun_id { r.matter.replace_body_tables(id, u); }
                if let Some(c) = r.layout.as_ref().and_then(|l| l.course.as_ref()) { u.apply_course(c); }
            }
            if siege_slots.contains(&id) {
                if u.kind != RangeUnitKind::ArtilleryTurretT3 { return None; }
            } else if u.kind == RangeUnitKind::ArtilleryTurretT3 {
                *u = RangeUnit::of_kind_model(u.kind, u.at, false);
                if id < gun_id { r.matter.replace_body_tables(id, u); }
                if let Some(c) = r.layout.as_ref().and_then(|l| l.course.as_ref()) { u.apply_course(c); }
            }
        }
        if siege_slots.iter().any(|&id| id > gun_id) { return None; }
        if greben_slots.iter().any(|&id| id > gun_id) { return None; }
        let turret_angle = r.turret.angle;
        // Choose the saved intact variant before validating dents/removals.
        // Cargo-only cells do not exist in the ordinary open template.
        for (id, form) in skoba_forms {
            let u = if id == gun_id {
                &mut r.gun
            } else {
                r.units.get_mut(id)?
            };
            if u.kind != RangeUnitKind::SkobaDrone {
                return None;
            }
            u.restore_skoba_form(form);
        }
        for (id, u) in r
            .units
            .iter_mut()
            .chain(std::iter::once(&mut r.gun))
            .enumerate()
        {
            observe("unit_motion", bytes.len() - s.left(), Some(id));
            let at = std::array::from_fn(|_| s.i32());
            if !u.motion.load_version(
                &mut s, version >= 29, live_support, foot_v2, r.size[1] as i32,
            ) {
                return None;
            }
            let head = u.motion.drive.head;
            u.update_pose(if id == gun_id { turret_angle } else { head });
            if u.at != at {
                return None;
            }
            observe("unit_damage", bytes.len() - s.left(), Some(id));
            let revision = s.u64();
            let count = s.u32() as usize;
            if count > u.body.solid_count() as usize {
                return None;
            }
            for _ in 0..count {
                let p = [s.u8(), s.u8(), s.u8()];
                let work = s.u32();
                if p[0] >= u.body.vol.nx
                    || p[1] >= u.body.vol.ny
                    || p[2] >= u.body.vol.nz
                    || !u.body.vol.get(p[0] as usize, p[1] as usize, p[2] as usize)
                    || work == 0
                    || work >= 1_000_000
                    || u.dents.insert(p, work).is_some()
                {
                    return None;
                }
            }
            let count = s.usize();
            u.detached = s.usize();
            if u.detached > count {
                return None;
            }
            if count > u.body.solid_count() as usize {
                return None;
            }
            for _ in 0..count {
                let p = [s.u8(), s.u8(), s.u8()];
                let [x, y, z] = p.map(usize::from);
                if x >= u.body.vol.nx as usize
                    || y >= u.body.vol.ny as usize
                    || z >= u.body.vol.nz as usize
                    || !u.body.vol.get(x, y, z)
                    || u.dents.contains_key(&p)
                {
                    return None;
                }
                u.body.remove(x, y, z);
                u.removed.push(p);
            }
            u.revision = revision;
            u.update_response();
            if s.bool() {
                u.section = Some(crate::damage::SectionJob::load_cut(
                    id as u32,
                    0,
                    &mut s,
                    &u.body,
                    &mut u.connectivity,
                )?);
            }
            if (u.status.alive || version >= 35) && u.status.detached > 0 && u.section.is_none() {
                return None;
            }
            let count = s.u32() as usize;
            if count > bytes.len() / 4 {
                return None;
            }
            for _ in 0..count {
                let seg = s.u8() as usize;
                let p = [s.u8(), s.u8(), s.u8()];
                let [x, y, z] = p.map(usize::from);
                let segment = u.body.segments.get_mut(seg)?;
                let b = &mut segment.body;
                if x >= b.vol.nx as usize
                    || y >= b.vol.ny as usize
                    || z >= b.vol.nz as usize
                    || !b.vol.get(x, y, z)
                {
                    return None;
                }
                b.remove(x, y, z);
                u.seg_removed.push((seg as u8, p));
            }
            let count = s.u32() as usize;
            if count > bytes.len() / 8 {
                return None;
            }
            for _ in 0..count {
                let seg = s.u8() as usize;
                let p = [s.u8(), s.u8(), s.u8()];
                let work = s.u32();
                let segment = u.body.segments.get(seg)?;
                let [x, y, z] = p.map(usize::from);
                if x >= segment.body.vol.nx as usize
                    || y >= segment.body.vol.ny as usize
                    || z >= segment.body.vol.nz as usize
                    || !segment.body.vol.get(x, y, z)
                    || work == 0
                    || work >= 1_000_000
                    || u.seg_dents.insert((seg as u8, p), work).is_some()
                {
                    return None;
                }
            }
            for i in 0..u.body.segments.len() {
                u.seg_gone[i] = s.bool();
            }
            let count = s.u32() as usize;
            if count > u.body.segments.len() {
                return None;
            }
            for _ in 0..count {
                let seg = s.u8();
                if seg as usize >= u.body.segments.len() || !u.seg_gone[seg as usize] {
                    return None;
                }
                u.seg_shed.push(seg);
            }
            // A segment already handed to debris has no cells left; one
            // still waiting for pool room keeps them until its turn.
            for i in 0..u.body.segments.len() {
                if u.seg_gone[i] && !u.seg_shed.contains(&(i as u8)) {
                    let b = &mut u.body.segments[i].body;
                    for z in 0..b.vol.nz as usize {
                        for y in 0..b.vol.ny as usize {
                            for x in 0..b.vol.nx as usize {
                                b.remove(x, y, z);
                            }
                        }
                    }
                }
            }
            u.seg_detached = s.usize();
            if u.articulated_siege() { u.update_response(); }
            // A lost leg is a shed thigh, and the motion's own record of it
            // must agree; a buckled leg is one whose links lost the buckling
            // share, unless it is gone altogether.
            // A dead body folds every leg (`refresh_damage`, ADR-304), so
            // its record is "buckled" whatever the links' structure says;
            // requiring the structure here refused every snapshot taken
            // after a walker died of core damage.
            observe("unit_legs", bytes.len() - s.left(), Some(id));
            let buckled = u.integrity_model.buckled(&u.body);
            for (li, leg) in u.body.legs.iter().enumerate() {
                let lost = u.seg_gone[leg.thigh as usize];
                if u.motion.legs_lost.get(li).copied() != Some(lost) {
                    return None;
                }
                let want = if u.status.alive {
                    buckled.get(li).copied()
                } else {
                    Some(true)
                };
                if !lost && u.motion.legs_buckled.get(li).copied() != want {
                    return None;
                }
            }
        }
        observe("world", bytes.len() - s.left(), None);
        if !r.world.load(&mut s) {
            return None;
        }
        r.world.prepare_navigation(r.navigation.fell.materials);
        observe("matter", bytes.len() - s.left(), None);
        r.matter
            .load_version(&mut s, &r.world, &r.units, version >= 61)?;
        if let Some(state) = molten {
            state.validate(&r.matter.debris, &r.heat_tuning)?;
            r.matter.debris.molten = state;
            r.matter.debris.rebuild_molten_slots();
        }

        observe("surface_validation", bytes.len() - s.left(), None);
        if r.surface_work.iter().any(|(p, work)| {
            let m = material(&r.world, *p);
            m == 0 || *work >= 1_000_000
        }) {
            return None;
        }
        observe("explosion", bytes.len() - s.left(), None);
        if s.bool() {
            let authored = r.authored_units();
            r.explosion = Some(Explosion::load(
                &mut s,
                &r.units,
                authored,
                r.size,
                version >= 36,
            )?);
        }
        if s.u32() as usize != r.shields.len() {
            return None;
        }
        for sh in &mut r.shields {
            sh.charge = s.u32();
            sh.down = s.u32();
            sh.hits = s.u32();
            if sh.charge > r.shield_tuning.capacity || sh.down > r.shield_tuning.overload_ticks {
                return None;
            }
        }
        observe("heat", bytes.len() - s.left(), None);
        r.heat = Heat::load(&mut s, &r.world, &r.heat_tuning)?;
        observe("collapse", bytes.len() - s.left(), None);
        if let Err(reason) = r.collapse.load_diagnostic(&mut s) {
            observe(reason, bytes.len() - s.left(), None);
            return None;
        }
        observe("collapse_backlog", bytes.len() - s.left(), None);
        r.collapsed_cells = s.u64();
        r.collapse_backlog = CollapseBacklog::from_cells(load_collapse_backlog(&mut s, r.size)?);
        observe("body_jobs", bytes.len() - s.left(), None);
        if !r.bodies.load_version(&mut s, version >= 37) {
            return None;
        }
        let steady = s.bool();
        if version >= 31 {
            observe("streams", bytes.len() - s.left(), None);
            r.streams.load(&mut s)?;
            if !r
                .streams
                .rounds
                .iter()
                .all(|x| restored_round(x.pos, x.velocity, r.size))
            {
                return None;
            }
        }
        if version >= 32 {
            observe("thermals", bytes.len() - s.left(), None);
            r.thermals.load(&mut s, &r.units, &r.thermal_tuning)?;
        }
        if version >= 33 {
            observe("heat_exchange", bytes.len() - s.left(), None);
            r.heat_exchange.load(&mut s, r.size, &r.units)?;
        }
        if version >= 34 {
            observe("combustion", bytes.len() - s.left(), None);
            r.combustion.load(&mut s, &r.units, &r.matter, r.size)?;
        } else {
            if r.matter
                .economy
                .ledger
                .snapshot()
                .0
                .iter()
                .any(|c| c.kind == crate::matter::Kind::Fuel)
            {
                return None;
            }
            r.combustion = fire::Combustion::empty(r.units.len());
        }
        observe("section_jobs", bytes.len() - s.left(), None);
        if version >= 35 {
            for (id, u) in r.units.iter_mut().enumerate() {
                for i in 0..u.seg_sections.len() {
                    if s.bool() {
                        let mask = u.segment_loose_mask(i);
                        u.seg_sections[i] = Some(crate::damage::SectionJob::load_domain(
                            id as u32,
                            0,
                            &mut s,
                            &u.body.segments[i].body,
                            &mask,
                        )?);
                    }
                }
            }
        } else {
            // Old snapshots could leave dead roots and severed limbs
            // suspended. Rebuild their structural work under today's rules.
            for (id, u) in r.units.iter_mut().enumerate() {
                u.refresh_damage(id);
            }
        }
        observe("battle", bytes.len() - s.left(), None);
        if version >= 36 {
            // Sides of the authored and the produced units (ADR-675).
            let allied: Vec<_> = r.roster().map(|u| u.allied).collect();
            let authored = r.authored_units();
            r.battle.load(
                &mut s,
                &r.units,
                r.size,
                r.turret_limits,
                (version, r.tick, &allied, authored),
            )?;
            if version < 42 {
                // Earlier snapshots had no explicit loadout. Restore their
                // target-based ammunition instead of the new tank default.
                for actor in &mut r.battle.actors {
                    actor.weapon = None;
                }
            }
            if r.battle_mode() {
                for (u, a) in r.units.iter_mut().zip(&r.battle.actors) {
                    u.update_pose(a.turret.angle);
                }
            }
        }
        observe("navigation", bytes.len() - s.left(), None);
        let columns = [r.size[0], r.size[2]];
        if version >= 40 {
            r.world_changed = nav::vehicle::Changed::load(&mut s, columns)?;
            r.rubble_print = nav::vehicle::RubblePrint::load(&mut s, columns)?;
            if r.world_changed.is_empty() != steady {
                return None;
            }
        } else {
            // An older snapshot knows only whether the last drain changed
            // the world, not where, and no rubble of its last step: the
            // present rubble stands in for it.
            if version == 39 {
                s.u64();
            }
            if !steady {
                r.world_changed = nav::vehicle::Changed::everywhere();
            }
            r.rubble_print = nav::vehicle::RubblePrint::of(&r.current_rubble(), columns);
        }
        // Transfers between world and bodies still to drain (ADR-431);
        // an older snapshot queued its detach digs with the orders.
        observe("transfers", bytes.len() - s.left(), None);
        if version >= 41 {
            if !r.world.load_transfers(&mut s) {
                return None;
            }
        } else {
            let origins = r.bodies.pending_origin_cells();
            r.world.tag_legacy_body_source_digs(&origins);
        }
        observe("loadouts", bytes.len() - s.left(), None);
        if version >= 42 {
            for (actor, unit) in r.battle.actors.iter_mut().zip(&r.units) {
                actor.weapon = match s.u8() {
                    0 => None,
                    1 => Some(battle::Weapon::Blast),
                    2 => Some(battle::Weapon::Kinetic),
                    3 if version >= 43 => Some(battle::Weapon::Energy),
                    4 if version >= 43 => Some(battle::Weapon::Annihilation),
                    6 if version >= 51 && unit.kind.canister() => Some(battle::Weapon::Canister),
                    8 if unit.kind == RangeUnitKind::NuclearSilo => Some(battle::Weapon::Nuclear),
                    7 if unit.kind == RangeUnitKind::ArtilleryTurretT3 => {
                        Some(battle::Weapon::Siege)
                    }
                    _ => return None,
                };
                if !matches!(
                    unit.kind,
                    RangeUnitKind::Tank
                        | RangeUnitKind::Artillery
                        | RangeUnitKind::ArtilleryT2
                        | RangeUnitKind::ArtilleryTurretT2
                        | RangeUnitKind::ArtilleryTurretT3
                        | RangeUnitKind::NuclearSilo
                ) && actor.weapon.is_some()
                {
                    return None;
                }
                if unit.kind == RangeUnitKind::NuclearSilo
                    && !matches!(actor.weapon, None | Some(battle::Weapon::Nuclear))
                {
                    return None;
                }
                if unit.kind == RangeUnitKind::ArtilleryTurretT3
                    && !matches!(actor.weapon, None | Some(battle::Weapon::Siege))
                {
                    return None;
                }
                if unit.kind.canister()
                    && !matches!(actor.weapon, None | Some(battle::Weapon::Canister))
                {
                    return None;
                }
            }
        }
        if version >= 45 {
            r.manual_route = s.bool();
        }
        if version >= 46 {
            r.battle.autonomous = s.bool();
        }
        observe("wave_contacts", bytes.len() - s.left(), None);
        if version >= 47 {
            if let Some(e) = &mut r.explosion {
                let n = e.roster(r.units.len());
                e.load_contacts(&mut s, &r.units[..n], version >= 52)?;
            }
            r.battle
                .load_wave_contacts_deferred(&mut s, &r.units, version >= 52)?;
        }
        if version >= 49 {
            observe("kinetic_jobs", bytes.len() - s.left(), None);
            // Already accepted jobs can exceed the current budget after AI
            // control changes. The encoded size still bounds the allocation.
            let max_kinetic_jobs = r.streams.tuning.kinetic.max_jobs.max(s.left() / 100);
            r.kinetic = kinetic::Pending::load(
                &mut s,
                &r.config,
                &r.units,
                r.size,
                max_kinetic_jobs,
                version,
            )?;
            let outstanding = r
                .kinetic
                .jobs
                .iter()
                .try_fold(0u64, |n, j| n.checked_add(j.remaining_energy()))?;
            if outstanding > r.matter.supplied_mj - r.matter.spent_mj {
                return None;
            }
        }
        if version >= 52 {
            observe("laser_tracking", bytes.len() - s.left(), None);
            r.load_laser_tracking(&mut s)?;
        }
        if version >= 53 {
            observe("contact_resumes", bytes.len() - s.left(), None);
            r.load_contact_resumes(&mut s)?;
        }
        if motion_tuned {
            observe("motion_tuning", bytes.len() - s.left(), None);
            r.load_motion_tuning(&mut s)?;
        }
        if version >= 59 {
            observe("wave_energy", bytes.len() - s.left(), None);
            r.load_wave_energy(&mut s)?;
        }
        if version >= 60 {
            observe("wave_sides", bytes.len() - s.left(), None);
            r.battle.load_wave_sides(&mut s)?;
        }
        if version >= 62 {
            observe("economy", bytes.len() - s.left(), None);
            r.load_mining(&mut s)?;
        }
        if version >= 63 && r.has_banks() {
            observe("haul", bytes.len() - s.left(), None);
            r.load_haul(&mut s)?;
        }
        if version >= 64 && r.has_reclaim() {
            observe("reclaim", bytes.len() - s.left(), None);
            r.load_reclaim(&mut s)?;
        }
        if !pipes.is_empty() { r.load_pipes(&pipes)?; }
        if version >= 65 {
            observe("production", bytes.len() - s.left(), None);
            r.load_production(&mut s, version >= 75)?;
        }
        if version >= 75 {
            observe("construction", bytes.len() - s.left(), None);
            r.load_construction(&mut s, !explicit_skoba_forms)?;
        }
        if let Some(gate) = plate_retry_gate {
            if gate.backlog_len != r.collapse_backlog.len() {
                return None;
            }
            r.plate_retry_gate = Some(gate);
        }
        if let Some(dc) = molten_drain_cursor {
            if !r.matter.debris.has_molten() || dc > r.matter.debris.next_id {
                return None;
            }
            r.matter.debris.molten.drain_cursor = Some(dc);
        }
        if let Some((ml_allied, ml_enemy, walking_ml)) = policy_overrides {
            r.set_battle_ai_ml_overrides(ml_allied, ml_enemy);
            if walking_ml.is_some() {
                r.set_walking_ml_override(walking_ml);
            }
        }
        let total_slots = r.units.len() + 1;
        let (world_nx, world_nz) = (r.world.nx as i32, r.world.nz as i32);
        for (idx, d) in damage_detours {
            if idx >= total_slots
                || !(0..world_nx).contains(&d.waypoint[0])
                || !(0..world_nz).contains(&d.waypoint[1])
                || !(0..world_nx).contains(&d.final_goal[0])
                || !(0..world_nz).contains(&d.final_goal[1])
                || !(0..world_nx).contains(&d.origin[0])
                || !(0..world_nz).contains(&d.origin[1])
            {
                return None;
            }
            let m = if idx == r.units.len() {
                &mut r.gun.motion
            } else {
                &mut r.units[idx].motion
            };
            if m.destination != Some(d.final_goal) {
                return None;
            }
            m.set_damage_detour(Some(d));
        }
        r.load_greben_sites(&greben_sites)?;
        if r.battle.actors.iter().enumerate().any(|(id, actor)| {
            matches!(actor.order, battle::Order::Build(site) if !r.valid_commander_site(id, site))
        }) {
            return None;
        }
        r.build_plans=plans;r.validate_build_plans()?;
        r.check_blank_work()?;
        if coarse {
            observe("coarse", bytes.len() - s.left(), None);
            r.load_coarse_searches(&mut s)?;
        }
        if flow {
            r.granular.load_legacy(&mut s, r.size)?;
        } else {
            r.granular = granular::Flow::new();
        }
        if water {
            r.water.load_legacy(&mut s, r.size)?;
        } else {
            r.water = water::Water::new();
        }
        if upheaval {
            r.upheaval.load(&mut s, r.size, upheaval_scaled)?;
        } else if upheaval_scaled {
            return None;
        }
        if grain_motion {
            if !flow {
                return None;
            }
            r.granular.load_motion(&mut s, r.size)?;
        }
        if water_motion {
            if !water {
                return None;
            }
            r.water.load_motion(&mut s, r.size)?;
        }
        if water_thermal {
            if !water {
                return None;
            }
            r.water.load_thermal_remainder(&mut s, r.size)?;
        }
        if walker_poses {
            observe("walker_poses", bytes.len() - s.left(), None);
            r.load_walker_poses(&mut s)?;
        }
        if water_pressure {
            if !water {
                return None;
            }
            r.water.load_pressure(&mut s, r.size)?;
        }
        let mut device_containers = std::collections::BTreeSet::new();
        for d in r.layout.as_ref().into_iter().flat_map(|l| &l.lab_devices) {
            if let Some(id) = d.container {
                let c = r.matter.economy.ledger.try_get(id)?;
                if c.kind != crate::matter::Kind::Hauler
                    || !c.alive
                    || !device_containers.insert(id)
                {
                    return None;
                }
                if d.collector.as_ref().is_some_and(|s| s.capacity != c.cap) {
                    return None;
                }
            }
            if let Some(id) = d.collector.as_ref().and_then(|c| c.depot) {
                let c = r.matter.economy.ledger.try_get(id)?;
                if c.kind != crate::matter::Kind::Depot || !c.alive || !device_containers.insert(id)
                {
                    return None;
                }
            }
        }
        observe("tail", bytes.len() - s.left(), None);
        if !s.ok() || s.left() != 0 {
            return None;
        }
        if let Some(baseline)=support_baseline {
            if !live_support {return None;}
            r.rubble.replace_sources(baseline);
        }
        if let Some(structures) = structures_baseline {
            r.rubble.replace_structures(structures);
        }
        if let Some(origins) = razlom_origins {
            for (idx, prev) in origins {
                let round = r.battle.rounds.get_mut(idx)?;
                if round.weapon != battle::Weapon::Laser
                    || !r
                        .units
                        .get(round.owner)
                        .is_some_and(|u| u.kind == RangeUnitKind::RazlomT3)
                    || prev == round.pos
                    || prev.iter().any(|v| v.abs() > Fx::from_int(10000))
                {
                    return None;
                }
                round.previous = prev;
            }
        }
        r.sync_ground_admission();
        if let Some(rc) = rebake_cursor_id {
            if r.matter.debris.fragments.is_empty() || rc == 0 || rc > r.matter.debris.next_id {
                return None;
            }
            r.matter.debris.rebake_cursor_id = Some(rc);
        }
        if let Some(fc) = felling_cursor {
            r.matter.set_restored_felling_cursor(fc, r.size)?;
        }
        if let Some(saved) = explosion_hib {
            let e = r.explosion.as_mut()?;
            if e.capturing() || !e.wave.finished() || e.pending.is_empty() {
                return None;
            }
            e.rebase_hibernation_from_saved(saved, &r.world, &r.matter, &r.units);
        }
        if !wave_hibs.is_empty() {
            r.battle.restore_wave_hibernations(
                &wave_hibs,
                &r.world,
                &r.matter,
                &r.units,
            )?;
        }
        if r.battle_mode() && r.units.len() >= 16 {
            r.set_navigation_workers(default_navigation_workers(r.units.len()));
        }
        Some(r)
    }

    /// Moved cells, contact displacements, queued patches, last scan count.
    pub fn material_flow(&self) -> (u64, u64, usize, u32) {
        (
            self.granular.moved,
            self.granular.pushed,
            self.granular.pending(),
            self.granular.scanned,
        )
    }
    pub fn state_hash(&self) -> u64 {
        self.state_hash_with_scratch(&mut fx::blob::Blob::new())
    }
    /// The caller owns derived storage; no global/TLS state or saved scratch.
    pub fn state_hash_with_scratch(&self, scratch: &mut fx::blob::Blob) -> u64 {
        self.snapshot_into(scratch);
        scratch.v.iter().fold(0xcbf29ce484222325, |h, &v| {
                (h ^ u64::from(v)).wrapping_mul(0x100000001b3)
            })
    }

    /// Charge another round against the current, already damaged world.
    fn gun_armed(&self) -> bool {
        self.gun.kind != RangeUnitKind::Crawler && self.gun.status.alive && self.gun.status.weapon
    }
    pub fn ready(&self) -> bool {
        !self.battle_mode() && (self.point_gun() || self.gun_armed()) && self.shot_ready()
    }
    fn shot_ready(&self) -> bool {
        let busy = self.published_explosion_or_section_busy.unwrap_or_else(|| {
            self.explosion
                .as_ref()
                .is_some_and(|e| !e.wave.finished() || !e.pending.is_empty())
                || self.units.iter().any(|u| u.section.is_some())
        });
        self.streams.ready(self.tick)
            && self.shell.is_none()
            && self.solid_flight_room(&self.battle.rounds, 1)
            && (self.fire_tick == u32::MAX || self.tick > self.fire_tick)
            && !busy
            && self.world.queued() == 0
    }
    fn refire_inner(&mut self) -> bool {
        if !self.ready() {
            return false;
        }
        let Some(fire_tick) = self
            .tick
            .checked_add(self.config.charge_ticks)
            .and_then(|t| t.checked_add(1))
            .filter(|&t| t < u32::MAX)
        else {
            return false;
        };
        self.fire_tick = fire_tick;
        self.impact = None;
        self.explosion = None;
        true
    }

    fn control_inner(&mut self) {
        if !self.player && self.impact.is_none() && self.shell.is_none() {
            self.fire_tick = u32::MAX;
        }
        self.player = true;
    }
    fn order_move_inner(&mut self, to: [i32; 2]) -> bool {
        if self.gun.kind.emplacement() {
            return false;
        }
        self.control_inner();
        self.gun.motion.route.clear();
        let rubble = self.current_rubble();
        self.gun
            .motion
            .allow_coarse(Some(self.navigation.global_work_per_search));
        let mut gun_others: Vec<_> = self
            .units
            .iter()
            .map(|u| motion::Obstacle::of_unit(u))
            .collect();
        self.append_large_debris_obstacles(&mut gun_others);
        let accepted = self.gun.motion.move_to(
            &self.world,
            to,
            &self.gun.body,
            &gun_others,
            &rubble,
        );
        self.gun.motion.allow_coarse(None);
        self.manual_route = accepted && self.gun.motion.destination.is_some();
        accepted
    }
    fn order_attack_inner(&mut self, id: usize) -> bool {
        if id >= self.units.len() || !self.units[id].status.alive {
            return false;
        }
        self.set_auto_attack_inner(false);
        self.control_inner();
        if self.attack.is_some_and(|old| old != id) {
            self.cancel_target_stream();
        }
        self.attack = Some(id);
        true
    }
    /// All placed range units are targets. Team rules belong to the battle
    /// scenario; this mode never retargets a manual order (ADR-338).
    fn set_auto_attack_inner(&mut self, enabled: bool) {
        if self.auto_attack && !enabled && !self.manual_route {
            self.gun.motion.stop();
        }
        if self.auto_attack || enabled {
            if self.attack.is_some() {
                self.cancel_target_stream();
            }
            self.attack = None;
            // Cancel a charged but unfired automatic round. A flying round
            // and its explosion remain physical events when the mode ends.
            if self.shell.is_none() && self.fire_tick >= self.tick {
                self.fire_tick = u32::MAX;
            }
        }
        self.auto_attack = enabled && self.layout.is_some();
        if self.auto_attack {
            self.control_inner();
        }
    }
    fn reload_ticks(&self) -> u32 {
        self.layout
            .as_ref()
            .and_then(|r| r.course.as_ref())
            .map_or(0, |c| c.reload_ticks)
    }
    fn stream_tuning(&self) -> Option<&modding::range_weapon::Stream> {
        match self.config.delivery {
            modding::explosion::Delivery::Flame => Some(&self.streams.tuning.flame),
            modding::explosion::Delivery::MachineGun => Some(&self.streams.tuning.machine_gun),
            modding::explosion::Delivery::Laser => Some(&self.streams.tuning.laser),
            modding::explosion::Delivery::Blast | modding::explosion::Delivery::Kinetic => None,
        }
    }
    /// Tactical horizontal reach of the current trial gun. The same resolved
    /// packs feed battle admission, controllers and presentation.
    pub fn gun_attack_range(&self) -> i32 {
        if let Some(stream) = self.stream_tuning() {
            return stream.range;
        }
        let weapon = if self.config.delivery == modding::explosion::Delivery::Kinetic {
            battle::Weapon::Kinetic
        } else if self.config.motion == ProjectileMotion::Direct {
            // Direct field projectiles share tactical reach; heat/fracture
            // tuning must not act as an implicit weapon-type switch.
            battle::Weapon::Energy
        } else if self.gun.kind == RangeUnitKind::NuclearSilo {
            battle::Weapon::Nuclear
        } else if self.gun.kind == RangeUnitKind::ArtilleryTurretT3 {
            battle::Weapon::Siege
        } else if self.gun.kind.canister() {
            battle::Weapon::Canister
        } else {
            battle::Weapon::Blast
        };
        battle::attack_range(
            &self.battle.tuning,
            self.gun.kind,
            weapon,
            self.streams.tuning.machine_gun.range,
        )
    }
    fn acquire_auto_target(&mut self) {
        if !self.auto_attack {
            return;
        }
        if !self.gun_armed() {
            self.set_auto_attack_inner(false);
            return;
        }
        let radius = self
            .layout
            .as_ref()
            .map_or(0, |r| i64::from(r.auto_attack_range));
        let from = self.gun.motion.pos.map(Fx::to_int_trunc);
        let stationary_reach = self
            .gun
            .kind
            .emplacement()
            .then(|| i64::from(self.gun_attack_range()));
        // Layout validation caps this scan at eight slots. Integer world
        // coordinates keep squared distance safe on future 10 km layouts.
        let distance = |id: usize| -> Option<i64> {
            let u = self.units.get(id)?;
            let p = u.motion.pos.map(Fx::to_int_trunc);
            let dx = i64::from(p[0]) - i64::from(from[0]);
            let dz = i64::from(p[2]) - i64::from(from[2]);
            let d = dx * dx + dz * dz;
            (u.status.alive
                && d <= radius * radius
                && stationary_reach.is_none_or(|reach| d <= reach * reach))
            .then_some(d)
        };
        if self.attack.is_some_and(|id| distance(id).is_some()) {
            return;
        }
        let chosen = (0..self.units.len())
            .filter_map(|id| distance(id).map(|d| (d, id)))
            .min()
            .map(|(_, id)| id);
        if self.attack.is_some() {
            self.cancel_target_stream();
        }
        self.attack = None;
        if !self.manual_route && self.gun.motion.destination.is_some() {
            self.gun.motion.stop();
        }
        if self.shell.is_none() && self.fire_tick >= self.tick {
            self.fire_tick = u32::MAX;
        }
        // A new target does not bypass reload or replace a live projectile.
        if self.ready()
            && (self.impact.is_none()
                || self.tick.saturating_sub(self.impact_tick) >= self.reload_ticks())
        {
            self.attack = chosen;
        }
    }
    /// A unit-target order closes to the same tactical reach shown by the UI.
    /// Keep the saved route while its destination is still useful; restarting
    /// the bounded planner each tick would strand the vehicle indefinitely.
    fn keep_attack_target_in_range(&mut self, id: usize) -> bool {
        let reach = self.gun_attack_range();
        let standoff_milli = self
            .stream_tuning()
            .map_or(self.battle.tuning.standoff_milli, |s| s.standoff_milli);
        let standoff = reach * standoff_milli / 1000;
        let from = self.gun.motion.pos;
        let to = self.units[id].motion.pos;
        let dx = to[0].sub(from[0]);
        let dz = to[2].sub(from[2]);
        let distance = dx.mul(dx).add(dz.mul(dz)).sqrt();
        if distance <= Fx::from_int(reach) {
            if !self.manual_route && self.gun.motion.destination.is_some() {
                self.gun.motion.stop();
            }
            return true;
        }
        if self.gun.kind.emplacement() {
            return false;
        }
        // An explicit move keeps its destination while the turret tracks the
        // target. Once that route finishes, a stream weapon can pursue again.
        if self.manual_route && self.gun.motion.destination.is_some() {
            return false;
        }
        let approach = distance.sub(Fx::from_int(standoff)).div(distance);
        let dest = [
            from[0].add(dx.mul(approach)).to_int_trunc(),
            from[2].add(dz.mul(approach)).to_int_trunc(),
        ];
        let changed = self.gun.motion.destination.is_none_or(|old| {
            (old[0] - dest[0]).abs().max((old[1] - dest[1]).abs()) > reach - standoff
        });
        if changed {
            let mut others: Vec<_> = self
                .units
                .iter()
                .map(|u| motion::Obstacle::of_unit(u))
                .collect();
            self.append_large_debris_obstacles(&mut others);
            self.gun
                .motion
                .move_to(&self.world, dest, &self.gun.body, &others, &self.rubble);
        }
        false
    }
    /// Отмена приказа: цель снята, машина останавливается.
    fn order_stop_inner(&mut self) {
        self.set_auto_attack_inner(false);
        self.attack = None;
        self.manual_route = false;
        self.gun.motion.stop();
        self.streams.left = 0;
        if self.shell.is_none() {
            self.fire_tick = u32::MAX;
        }
    }
    /// Пуск и остановка маршрутов мишеней.
    pub fn toggle_patrols(&mut self) {
        self.execute_command(battle::commands::Command::SetPatrols {
            enabled: !self.patrols_running,
        });
    }
    /// Выстрел по точке земли вместо тела: прежняя цель снимается.
    /// Возвращает `false`, если орудие ещё занято.
    fn order_ground_fire_inner(&mut self, at: [i32; 3]) -> bool {
        self.set_auto_attack_inner(false);
        self.attack = None;
        self.aim = Some(at);
        self.refire_inner()
    }
    /// Замена пресета оружия.
    ///
    /// Стойкость тел задаёт **раскладка**, а не пресет: она пришла из
    /// `range.ron` и переживает смену оружия. Правило живёт здесь, потому
    /// что забыть его на стороне вызывающего — значит молча обнулить
    /// стойкость мишеней при каждом переключении.
    pub fn reconfigure(&mut self, config: ExplosionConfig) {
        self.execute_command(battle::commands::Command::ConfigureWeapon { config });
    }

    /// Opt-in diagnostic oracle; ordinary execution keeps it disabled.
    pub fn verify_collapse_frontier_reuse(&mut self, enabled: bool) {
        self.collapse.verify_frontier_reuse(enabled);
    }

    /// Diagnostic full-publication reference, with identical navigation state.
    pub fn use_full_rubble_print(&mut self, enabled: bool) {
        self.full_rubble_print = enabled;
    }

    pub fn step(&mut self) {
        self.step_observed(|_| {});
    }
    /// The untouched chunks the coming drain changes are built ahead on
    /// the physics pool, in the order the queue meets them, up to the
    /// battle tuning's ceiling (ADR-681). Each is a function of the
    /// generator alone, collected by index; the drain then finds it
    /// built, and its own ceiling on materialisation does not hold the
    /// crater back. A dig of air changes nothing and builds nothing.
    fn build_drain_chunks(&mut self) {
        use rayon::prelude::*;
        let ceiling = self.battle.tuning.drain_chunk_ceiling;
        if ceiling == 0 {
            return;
        }
        let w = &self.world;
        let mut wanted: Vec<usize> = Vec::new();
        for e in w.queued_edits().take(w.max_edits_per_tick) {
            let Some(ci) = w.chunk_of(e.x, e.y, e.z) else {
                continue;
            };
            if wanted.last() == Some(&ci) || !w.chunk_fresh(ci) {
                continue;
            }
            if e.mat == voxel::store::AIR && !w.solid(e.x, e.y, e.z) {
                continue;
            }
            if !wanted.contains(&ci) {
                wanted.push(ci);
                if wanted.len() == ceiling {
                    break;
                }
            }
        }
        let built: Vec<_> = wanted.par_iter().map(|&ci| w.build_chunk(ci)).collect();
        for (ci, chunk) in wanted.into_iter().zip(built) {
            self.world.install_chunk(ci, chunk);
        }
    }
    /// Resting debris is floor for this tick's motion (ADR-292), except
    /// a piece lying against a live hull's flank under that hull
    /// (ADR-302). Returns where the floor changed since the last step:
    /// the pages the last drain's edits touched and those the rubble
    /// changed on (ADR-427).
    ///
    /// A pending route search keeps its probed floors and poses across
    /// ticks; the rubble is part of that floor, and it changes without a
    /// single world edit — a piece coming to rest, a hull moving beside
    /// one. A search restored from a snapshot has no such memo and asks
    /// afresh, so a memo left from older rubble found a different route
    /// than the restored run (ADR-426).
    fn refresh_rubble(
        &mut self,
        task: &(impl Fn(usize, &'static str) + Sync),
        detail: &mut impl FnMut(&'static str),
    ) -> nav::vehicle::Changed {
        self.matter
            .debris
            .sync_settled_index(self.matter.tuning.pile_cell);
        let mut scratch = std::mem::take(&mut self.rubble_scratch);
        std::mem::swap(
            &mut scratch.carry_cache,
            &mut self.matter.debris.index.carry_cache,
        );
        let cold = nav::vehicle::Changed::everywhere();
        let mut rubble = self.current_rubble_incremental(
            &mut scratch,
            task,
            Some(if self.rubble_fresh {
                &self.world_changed
            } else {
                &cold
            }),
            Some(self.rubble.sources()),
        );
        std::mem::swap(
            &mut scratch.carry_cache,
            &mut self.matter.debris.index.carry_cache,
        );
        self.rubble_scratch = scratch;
        detail("rubble_print_begin");
        let mut changed = self.world_changed.clone();
        // Identity, shape and motion can change while every column retains
        // its height. Publish those local support events independently.
        let mut support_changed=nav::vehicle::Changed::default();
        self.rubble.mark_support_changes(&rubble,&mut support_changed);
        // Destroyed unit hulks and large detached chunks (`Structures`) contribute
        // directly to `Probe` terrain heights cached in `Motion::terrain_columns`
        // and `Hunt::columns`, while `RubblePrint` hashes only `rubble.0` columns.
        // Propagate `Structures` page deltas into `changed` so live caches stay
        // bit-identical with cold `restore()`.
        self.rubble
            .structures()
            .changes(rubble.structures(), &mut changed);
        self.rubble_print_work = Default::default();
        // The print is a function of the map: an unchanged map has the
        // print it had and changes no page (ADR-465). Most steps leave
        // the heap as it lay.
        if !(self.rubble_fresh && rubble == self.rubble) {
            let size = [self.size[0], self.size[2]];
            if self.rubble_fresh && !self.full_rubble_print {
                self.rubble_print_work =
                    self.rubble_print
                        .update(&self.rubble, &rubble, size, &mut changed);
            } else {
                let (print, work) = nav::vehicle::RubblePrint::of_counted(&rubble, size);
                self.rubble_print.changes(&print, &mut changed);
                self.rubble_print = print;
                self.rubble_print_work = work;
            }
            self.rubble = rubble;
        } else if self.rubble.sources() != rubble.sources()
            || self.rubble.structures() != rubble.structures()
        {
            self.rubble.replace_sources(rubble.take_sources());
            self.rubble.replace_structures(rubble.take_structures());
        }
        self.rubble_scratch
            .sync_sources_gen(self.rubble.sources().generation());
        self.rubble.set_support_changes(support_changed);
        // Equal columns have equal derived queries. Retain the previous
        // map, including its lazy coarse tiles, across quiet ticks.
        self.rubble_fresh = true;
        detail("rubble_print_end");
        changed
    }
    /// The rubble map of the present state, for a command given between
    /// ticks. `self.rubble` is the map of the last step, derived and not
    /// saved: a restored range holds none until it steps, so a move ordered
    /// right after a restore planned over bare ground while the continuing
    /// run planned over the heap (ADR-426).
    fn current_rubble(&self) -> nav::vehicle::Rubble {
        self.current_rubble_observed(&|_, _| {})
    }
    fn current_rubble_observed(
        &self,
        task: &(impl Fn(usize, &'static str) + Sync),
    ) -> nav::vehicle::Rubble {
        self.current_rubble_with_scratch(&mut crate::burst::RubbleScratch::default(), task)
    }
    fn current_rubble_with_scratch(
        &self,
        scratch: &mut crate::burst::RubbleScratch,
        task: &(impl Fn(usize, &'static str) + Sync),
    ) -> nav::vehicle::Rubble {
        self.current_rubble_incremental(scratch, task, None, None)
    }
    fn current_rubble_incremental(
        &self,
        scratch: &mut crate::burst::RubbleScratch,
        task: &(impl Fn(usize, &'static str) + Sync),
        changed: Option<&nav::vehicle::Changed>,
        prev_sources: Option<&nav::vehicle::support::Sources>,
    ) -> nav::vehicle::Rubble {
        let live: Vec<UnitVoxels> = self
            .units
            .iter()
            .enumerate()
            .filter_map(|(i, u)| u.status.alive.then(|| UnitVoxels::of_slot(Some(i as u32), u)))
            .chain(
                (self.physical_gun() && self.gun.status.alive)
                    .then(|| UnitVoxels::of_slot(Some(u32::MAX), &self.gun)),
            )
            .collect();
        let hulls: Vec<crate::burst::Hull> = live.iter().map(|v| v.hull(None)).collect();
        let structures = self.build_structures(Some(self.rubble.structures()));
        self.matter
            .debris
            .rubble_with_scratch_incremental(
                &self.world,
                &self.navigation.fell.materials,
                &hulls,
                scratch,
                task,
                changed,
                prev_sources,
            )
            .with_structures(structures)
    }

    fn push_large_debris_fragment_obstacle(
        f: &crate::burst::Fragment,
        min_voxels: usize,
        min_h: Fx,
        min_half: Fx,
        half_scale: Fx,
        out: &mut Vec<motion::Obstacle>,
    ) {
        if f.chunk.is_none()
            || !f.resting
            || f.velocity != phys::V3::ZERO
            || (f.count as usize) < min_voxels
        {
            return;
        }
        let (low, high) = f.bounds();
        let lo = [
            f.position.x.add(low[0]),
            f.position.y.add(low[1]),
            f.position.z.add(low[2]),
        ];
        let hi = [
            f.position.x.add(high[0]),
            f.position.y.add(high[1]),
            f.position.z.add(high[2]),
        ];
        let hx = hi[0].sub(lo[0]).mul(half_scale);
        let hz = hi[2].sub(lo[2]).mul(half_scale);
        let height = hi[1].sub(lo[1]);
        if height < min_h || hx.max(hz) < min_half {
            return;
        }
        out.push(motion::Obstacle {
            moving: false,
            has_goal: false,
            wreck: true,
            pos: [lo[0].add(hx), lo[1], lo[2].add(hz)],
            height,
            clearance: Fx::ZERO,
            head: 0,
            half: [hx, hz],
        });
    }

    fn push_large_debris_body_obstacles(
        bodies: &[voxel::bodies::Body],
        min_voxels: usize,
        min_h: Fx,
        min_half: Fx,
        half_scale: Fx,
        out: &mut Vec<motion::Obstacle>,
    ) {
        for b in bodies {
            if !b.resting || b.fresh || b.vy != Fx::ZERO || b.voxels.len() < min_voxels {
                continue;
            }
            let (lo, hi) = b.bounds();
            let hx = Fx::from_int((hi[0] - lo[0]).clamp(0, i64::from(i32::MAX)) as i32).mul(half_scale);
            let hz = Fx::from_int((hi[2] - lo[2]).clamp(0, i64::from(i32::MAX)) as i32).mul(half_scale);
            let height = Fx::from_int((hi[1] - lo[1]).clamp(0, i64::from(i32::MAX)) as i32);
            if height < min_h || hx.max(hz) < min_half {
                continue;
            }
            out.push(motion::Obstacle {
                moving: false,
                has_goal: false,
                wreck: true,
                pos: [
                    Fx::from_int(lo[0].clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32).add(hx),
                    Fx::from_int(lo[1].clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32),
                    Fx::from_int(lo[2].clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32).add(hz),
                ],
                height,
                clearance: Fx::ZERO,
                head: 0,
                half: [hx, hz],
            });
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn push_large_debris_obstacles(
        fragments: &[crate::burst::Fragment],
        bodies: &[voxel::bodies::Body],
        out: &mut Vec<motion::Obstacle>,
    ) {
        let step_h = motion::tracked_step_height();
        let min_h = Fx::from_int(step_h.saturating_add(1));
        let min_half = Fx::from_int((step_h - 1).max(2));
        let min_voxels = (step_h as usize).saturating_mul(step_h as usize).max(16);
        let half_scale = Fx::from_ratio(1, 2);
        for f in fragments {
            Self::push_large_debris_fragment_obstacle(f, min_voxels, min_h, min_half, half_scale, out);
        }
        Self::push_large_debris_body_obstacles(bodies, min_voxels, min_h, min_half, half_scale, out);
    }

    pub(crate) fn push_large_debris_obstacles_from_debris(
        debris: &crate::burst::Bursts,
        bodies: &[voxel::bodies::Body],
        out: &mut Vec<motion::Obstacle>,
    ) {
        let step_h = motion::tracked_step_height();
        let min_h = Fx::from_int(step_h.saturating_add(1));
        let min_half = Fx::from_int((step_h - 1).max(2));
        let min_voxels = (step_h as usize).saturating_mul(step_h as usize).max(16);
        let half_scale = Fx::from_ratio(1, 2);
        debris.for_each_chunk_fragment(|_, f| {
            Self::push_large_debris_fragment_obstacle(f, min_voxels, min_h, min_half, half_scale, out);
        });
        Self::push_large_debris_body_obstacles(bodies, min_voxels, min_h, min_half, half_scale, out);
    }

    pub(crate) fn append_large_debris_obstacles(&self, out: &mut Vec<motion::Obstacle>) {
        Self::push_large_debris_obstacles_from_debris(&self.matter.debris, &self.bodies.list, out);
    }

    pub(crate) fn append_large_debris_bounds(&self, out: &mut Vec<([i32; 3], [i32; 3])>) {
        let step_h = motion::tracked_step_height();
        let min_voxels = (step_h as usize).saturating_mul(step_h as usize).max(16);
        self.matter.debris.for_each_chunk_fragment(|_, f| {
            if !f.resting || (f.count as usize) < min_voxels {
                return;
            }
            let (low, high) = f.bounds();
            let lo = [
                (f.position.x.add(low[0]).raw() >> 32) as i32,
                (f.position.y.add(low[1]).raw() >> 32) as i32,
                (f.position.z.add(low[2]).raw() >> 32) as i32,
            ];
            let hi = [
                (f.position.x.add(high[0]).raw() >> 32) as i32 + 1,
                (f.position.y.add(high[1]).raw() >> 32) as i32 + 1,
                (f.position.z.add(high[2]).raw() >> 32) as i32 + 1,
            ];
            if hi[1] - lo[1] > step_h {
                out.push((lo, hi));
            }
        });
        for b in &self.bodies.list {
            if !b.resting || b.fresh || b.voxels.len() < min_voxels {
                continue;
            }
            let (lo64, hi64) = b.bounds();
            let lo = lo64.map(|v| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            let hi = hi64.map(|v| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            if hi[1].saturating_sub(lo[1]) > step_h {
                out.push((lo, hi));
            }
        }
    }

    fn build_structures(
        &self,
        prev: Option<&nav::vehicle::support::Structures>,
    ) -> nav::vehicle::support::Structures {
        use nav::vehicle::support::{mix, Structures, SupportRef, STRUCTURE_KIND};
        const ID_MASK: u64 = (1u64 << 60) - 1;
        const MAX_STRUCTURE_SPLATS_PER_TICK: usize = 131_072;

        let mut items = Vec::new();
        let mut work_spent = 0usize;
        let mut all_reused_in_order = prev.is_some();

        let find_cached = |source: SupportRef, stable: bool, moving: bool| {
            let p = prev?;
            let idx = p.items().binary_search_by_key(&source.id, |s| s.source.id).ok()?;
            let old = &p.items()[idx];
            (old.source == source
                && old.stable == stable
                && old.moving == moving
                && old.columns.is_some())
            .then(|| old.clone())
        };
        let find_deferred_prior = |id: u64, moving: bool| {
            let p = prev?;
            let idx = p.items().binary_search_by_key(&id, |s| s.source.id).ok()?;
            let old = &p.items()[idx];
            old.columns.is_some().then(|| {
                let mut stale = old.clone();
                stale.stable = false;
                stale.moving = moving;
                stale
            })
        };

        // 1. Destroyed unit & unit-building hulks (`tag = 0`).
        let unit_len = self.units.len();
        for (slot, u) in self
            .units
            .iter()
            .chain(self.physical_gun().then_some(&self.gun))
            .enumerate()
        {
            if u.status.alive || u.pose.scale <= Fx::ZERO {
                continue;
            }
            if u.wreck_occupied_top() == Some(i32::MIN) {
                continue;
            }
            let moving = !u.kind.emplacement()
                && (u.motion.shove != phys::V3::ZERO || u.motion.hull.vy != Fx::ZERO);
            let stable = !moving;
            let content = u.geometry_fingerprint();
            let pose = u.pose_fingerprint();
            let raw_id = if slot < unit_len {
                slot as u64 & ID_MASK
            } else {
                ID_MASK
            };
            let source = SupportRef {
                kind: STRUCTURE_KIND,
                id: raw_id,
                content,
                pose,
            };
            if let Some(cached) = find_cached(source, stable, moving) {
                if prev.is_some_and(|p| p.items().get(items.len()).map(|s| s.source.id) != Some(source.id)) {
                    all_reused_in_order = false;
                }
                items.push(cached);
                continue;
            }
            all_reused_in_order = false;
            if work_spent >= MAX_STRUCTURE_SPLATS_PER_TICK {
                if let Some(stale) = find_deferred_prior(source.id, moving) {
                    items.push(stale);
                }
                continue;
            }
            let ny = usize::from(u.body.vol.ny);
            let dims = [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz];
            let splat_root = AffineCellSplat::from_frame(&u.pose, u.body.mm);
            let (mut box_lo, mut box_hi) = splat_root.box_xz(dims);
            let splat_turret = if u.turret_delta != 0 || u.turret_pitch != 0 {
                let turret = u.aimed_frame(&u.pose, u.turret_delta, u.turret_pitch);
                let st = AffineCellSplat::from_frame(&turret, u.body.mm);
                let (t_lo, t_hi) = st.box_xz(dims);
                box_lo = [box_lo[0].min(t_lo[0]), box_lo[1].min(t_lo[1])];
                box_hi = [box_hi[0].max(t_hi[0]), box_hi[1].max(t_hi[1])];
                Some(st)
            } else {
                None
            };
            for (i, (seg, sf)) in u.body.segments.iter().zip(&u.seg_frames).enumerate() {
                if u.seg_gone.get(i).copied().unwrap_or(false) || sf.scale <= Fx::ZERO {
                    continue;
                }
                let ss = AffineCellSplat::from_frame(sf, seg.body.mm);
                let (s_lo, s_hi) = ss.box_xz([seg.body.vol.nx, seg.body.vol.ny, seg.body.vol.nz]);
                box_lo = [box_lo[0].min(s_lo[0]), box_lo[1].min(s_lo[1])];
                box_hi = [box_hi[0].max(s_hi[0]), box_hi[1].max(s_hi[1])];
            }
            let mut sink = SpanSink::for_box(box_lo, box_hi);
            if let Some(splat_hi) = splat_turret {
                let split = usize::from(u.body.turret_y).min(ny);
                splat_vol_range(&u.body.vol, 0..split, &splat_root, &mut sink, &mut work_spent);
                splat_vol_range(&u.body.vol, split..ny, &splat_hi, &mut sink, &mut work_spent);
            } else {
                splat_vol_range(&u.body.vol, 0..ny, &splat_root, &mut sink, &mut work_spent);
            }
            for (i, (seg, sf)) in u.body.segments.iter().zip(&u.seg_frames).enumerate() {
                if u.seg_gone.get(i).copied().unwrap_or(false) || sf.scale <= Fx::ZERO {
                    continue;
                }
                let splat_seg = AffineCellSplat::from_frame(sf, seg.body.mm);
                splat_vol_range(
                    &seg.body.vol,
                    0..usize::from(seg.body.vol.ny),
                    &splat_seg,
                    &mut sink,
                    &mut work_spent,
                );
            }
            if let Some(st) = sink.into_structure(source, stable, moving) {
                items.push(st);
            }
        }

        // 2. Detached unit/building sections (`f.chunk.is_some()`, `tag = 1`).
        self.matter.debris.for_each_chunk_fragment(|_, f| {
            let Some(chunk) = &f.chunk else {
                return;
            };
            if f.mm == 0 || self.navigation.fell.materials.contains(&f.material) {
                return;
            }
            let moving = !f.resting || f.velocity != phys::V3::ZERO;
            let stable = !moving;
            let content = mix(
                chunk.geom_hash(),
                u64::from(f.mm) | (u64::from(f.material) << 16) | (u64::from(f.count) << 32),
            );
            let pose = [f.position]
                .into_iter()
                .chain(f.basis)
                .flat_map(|v| [v.x, v.y, v.z])
                .fold(0xcbf29ce484222325, |h, v| mix(h, v.raw() as u64));
            let source = SupportRef {
                kind: STRUCTURE_KIND,
                id: (1u64 << 60) | (f.id & ID_MASK),
                content,
                pose,
            };
            if let Some(cached) = find_cached(source, stable, moving) {
                if prev.is_some_and(|p| p.items().get(items.len()).map(|s| s.source.id) != Some(source.id)) {
                    all_reused_in_order = false;
                }
                items.push(cached);
                return;
            }
            all_reused_in_order = false;
            if work_spent >= MAX_STRUCTURE_SPLATS_PER_TICK {
                if let Some(stale) = find_deferred_prior(source.id, moving) {
                    items.push(stale);
                }
                return;
            }
            let (low, high) = f.bounds();
            let box_lo = [
                (f.position.x.add(low[0]).raw() >> 32) as i32 - 2,
                (f.position.z.add(low[2]).raw() >> 32) as i32 - 2,
            ];
            let box_hi = [
                (f.position.x.add(high[0]).raw() >> 32) as i32 + 2,
                (f.position.z.add(high[2]).raw() >> 32) as i32 + 2,
            ];
            let mut sink = SpanSink::for_box(box_lo, box_hi);
            if let Some(body) = &chunk.body {
                let ny = usize::from(body.vol.ny);
                if chunk.frames[0] == chunk.frames[1] || body.turret_y == 0 {
                    let splat = AffineCellSplat::rotated_chunk(
                        &chunk.frames[0],
                        f.mm,
                        chunk.centre,
                        f.position,
                        &f.basis,
                    );
                    splat_vol_range(&body.vol, 0..ny, &splat, &mut sink, &mut work_spent);
                } else {
                    let split = usize::from(body.turret_y).min(ny);
                    let s0 = AffineCellSplat::rotated_chunk(
                        &chunk.frames[0],
                        f.mm,
                        chunk.centre,
                        f.position,
                        &f.basis,
                    );
                    let s1 = AffineCellSplat::rotated_chunk(
                        &chunk.frames[1],
                        f.mm,
                        chunk.centre,
                        f.position,
                        &f.basis,
                    );
                    splat_vol_range(&body.vol, 0..split, &s0, &mut sink, &mut work_spent);
                    splat_vol_range(&body.vol, split..ny, &s1, &mut sink, &mut work_spent);
                }
            } else if chunk.segment.is_some() || chunk.frames[0] == chunk.frames[1] || chunk.turret_y == 0 {
                let s0 = AffineCellSplat::rotated_chunk(
                    &chunk.frames[0],
                    f.mm,
                    chunk.centre,
                    f.position,
                    &f.basis,
                );
                for &c in &chunk.cells {
                    s0.splat(c, &mut sink);
                }
                work_spent = work_spent.saturating_add(chunk.cells.len());
            } else {
                let turret_y = chunk.turret_y;
                let s0 = AffineCellSplat::rotated_chunk(
                    &chunk.frames[0],
                    f.mm,
                    chunk.centre,
                    f.position,
                    &f.basis,
                );
                let s1 = AffineCellSplat::rotated_chunk(
                    &chunk.frames[1],
                    f.mm,
                    chunk.centre,
                    f.position,
                    &f.basis,
                );
                for &c in &chunk.cells {
                    if c[1] >= turret_y {
                        s1.splat(c, &mut sink);
                    } else {
                        s0.splat(c, &mut sink);
                    }
                }
                work_spent = work_spent.saturating_add(chunk.cells.len());
            }
            if let Some(st) = sink.into_structure(source, stable, moving) {
                items.push(st);
            }
        });

        // 3. Detached world building/terrain bodies (`self.bodies.list`, `tag = 2`).
        for b in &self.bodies.list {
            if b.voxels.is_empty() {
                continue;
            }
            let moving = !b.resting || b.vy != Fx::ZERO || b.tilt_speed != 0;
            let stable = !moving;
            let (content, pose) = b.support_fingerprints();
            let source = SupportRef {
                kind: STRUCTURE_KIND,
                id: (2u64 << 60) | (b.id & ID_MASK),
                content,
                pose,
            };
            if let Some(cached) = find_cached(source, stable, moving) {
                if prev.is_some_and(|p| p.items().get(items.len()).map(|s| s.source.id) != Some(source.id)) {
                    all_reused_in_order = false;
                }
                items.push(cached);
                continue;
            }
            all_reused_in_order = false;
            if work_spent >= MAX_STRUCTURE_SPLATS_PER_TICK {
                if let Some(stale) = find_deferred_prior(source.id, moving) {
                    items.push(stale);
                }
                continue;
            }
            let (lo64, hi64) = b.bounds();
            let box_lo = [
                lo64[0].clamp(i64::from(i32::MIN) + 2, i64::from(i32::MAX) - 2) as i32 - 2,
                lo64[2].clamp(i64::from(i32::MIN) + 2, i64::from(i32::MAX) - 2) as i32 - 2,
            ];
            let box_hi = [
                hi64[0].clamp(i64::from(i32::MIN) + 2, i64::from(i32::MAX) - 2) as i32 + 2,
                hi64[2].clamp(i64::from(i32::MIN) + 2, i64::from(i32::MAX) - 2) as i32 + 2,
            ];
            let mut sink = SpanSink::for_box(box_lo, box_hi);
            b.visit_world_columns(|wx, wz, y0, y1| {
                sink.push(wx, wz, y0, y1);
                work_spent = work_spent.saturating_add(1);
            });
            if let Some(st) = sink.into_structure(source, stable, moving) {
                items.push(st);
            }
        }

        if all_reused_in_order {
            if let Some(p) = prev {
                if p.items().len() == items.len() {
                    return p.clone();
                }
            }
        }
        items.sort_unstable_by_key(|s| s.source.id);
        items.dedup_by_key(|s| s.source.id);
        Structures::from_sorted(items)
    }
    /// Report completed phases to a read-only observer. The simulation never
    /// reads clocks or consumes a result from it; benches own their timers.
    pub fn step_observed(&mut self, completed: impl FnMut(&'static str) + Send) {
        self.step_observed_detail(completed, |_| {}, |_, _| {});
    }
    /// Optional boundaries inside motion for external profilers. The
    /// simulation never reads their timing or changes scheduling from them.
    pub fn step_observed_detail(
        &mut self,
        completed: impl FnMut(&'static str) + Send,
        detail: impl FnMut(&'static str) + Send,
        unit_detail: impl FnMut(usize, &'static str) + Send,
    ) {
        self.step_observed_tasks(completed, detail, unit_detail, |_, _| {});
    }
    /// Read-only task boundaries on the navigation pool's worker thread.
    /// Observers own any clocks or collection; their output never enters the tick.
    pub fn step_observed_tasks(
        &mut self,
        completed: impl FnMut(&'static str) + Send,
        detail: impl FnMut(&'static str) + Send,
        unit_detail: impl FnMut(usize, &'static str) + Send,
        task_detail: impl Fn(usize, &'static str) + Sync + Send,
    ) {
        self.step_observed_all_tasks(completed, detail, unit_detail, task_detail, |_, _| {});
    }
    /// Also observe independent physics jobs on their executing threads.
    /// Physics IDs name caller stages (0: rubble, 1: debris, 2: laser,
    /// 3: heat exchange, 4: terrain heat, 5: unit heat, 6: explosion waves), not actor IDs;
    /// observers pair them by OS thread and event family. Navigation-only
    /// observers keep the existing API and receive no physics events.
    pub fn step_observed_all_tasks(
        &mut self,
        completed: impl FnMut(&'static str) + Send,
        detail: impl FnMut(&'static str) + Send,
        unit_detail: impl FnMut(usize, &'static str) + Send,
        task_detail: impl Fn(usize, &'static str) + Sync + Send,
        physics_detail: impl Fn(usize, &'static str) + Sync + Send,
    ) {
        assert!(
            !self.replica_mode,
            "client replica cannot execute an authoritative simulation step"
        );
        // Every parallel phase of the tick runs on this scene's fixed pool;
        // the route pool is entered explicitly from inside it.
        let pool = self.physics_pool.take().unwrap_or_else(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(self.physics_workers)
                .thread_name(|i| format!("range-physics-{i}"))
                .build()
                .expect("physics pool")
        });
        pool.install(|| {
            self.step_in_pool(completed, detail, unit_detail, task_detail, physics_detail)
        });
        self.physics_pool = Some(pool);
    }
    fn step_in_pool(
        &mut self,
        mut completed: impl FnMut(&'static str),
        mut detail: impl FnMut(&'static str),
        mut unit_detail: impl FnMut(usize, &'static str),
        task_detail: impl Fn(usize, &'static str) + Sync,
        physics_detail: impl Fn(usize, &'static str) + Sync,
    ) {
        self.surface_changed.clear();
        self.shield_hits.clear();
        self.water.vapor_events.clear();
        self.matter.pulverized_visual.clear();
        self.step_upheaval();
        if self.water.has_free_water() {
            let resistance = Fx::from_ratio((1000 - self.water.tuning.drag_milli) as i32, 1000);
            for u in self.units.iter_mut().chain(std::iter::once(&mut self.gun)) {
                let (lo, hi) = u.bounds();
                let middle = [(lo[0] + hi[0]) / 2, lo[1] + 1, (lo[2] + hi[2]) / 2];
                let wet = [
                    [lo[0] - 1, middle[1], middle[2]],
                    [hi[0] + 1, middle[1], middle[2]],
                    [middle[0], middle[1], lo[2] - 1],
                    [middle[0], middle[1], hi[2] + 1],
                ]
                .iter()
                .any(|p| {
                    p.iter().all(|v| *v >= 0)
                        && self.water.amount(p.map(|v| v as u32))
                            > self.water.tuning.units_per_voxel / 4
                });
                if wet {
                    u.motion.drive.vel = u.motion.drive.vel.mul(resistance);
                    u.motion.hull.vy = u.motion.hull.vy.mul(resistance);
                }
            }
        }
        // Retain fields that may retire during this tick, including their
        // final confirmed trunk cuts. Newly arrived waves join after stepping.
        let mut nuclear_fields: Vec<_> = self.battle.nuclear_domains().collect();
        self.sync_ground_admission();
        self.reserve_pending_damage();
        self.reserve_thermal_fragments();
        if self.relieve_autonomous_damage_pressure() {
            self.reserve_thermal_fragments();
        }
        let changed = self.refresh_rubble(&physics_detail, &mut detail);
        completed("rubble");
        self.step_kinetic_jobs();
        completed("kinetic_resume");
        detail("motion_begin");
        // Domes recover before this tick's round flies: a collapsed one
        // counts its outage down, a standing one refills to capacity.
        for s in &mut self.shields {
            if s.down > 0 {
                s.down -= 1;
            } else {
                s.charge = s
                    .charge
                    .saturating_add(modding::clock::rate(
                        self.shield_tuning.recharge_per_tick,
                        self.tick,
                    ))
                    .min(self.shield_tuning.capacity);
            }
        }
        // Refresh any 8x8 navigation floor tiles dirtied by out-of-band or
        // upheaval edits so `prepared_floor_tile` stays bit-exact with `restore()`.
        self.world
            .refresh_dirty_floor_tiles(self.navigation.fell.materials);
        // Graduate completed factory launches before capturing `positions` so
        // newly-departed hulls immediately publish `has_goal = true` in the
        // phase's obstacle snapshot.
        self.finish_factory_launches();
        let launch_owners: Vec<_> = (0..self.units.len())
            .map(|id| self.factory_launch_owner(id))
            .collect();
        // Commit motion in stable spatial order. Later actors see accepted
        // positions, so two approaching tanks cannot each consume the same
        // free gap. Physical contact must not depend on which unit was placed
        // into the first battle slot.
        let before: Vec<[Fx; 3]> = self.units.iter().map(|u| u.motion.pos).collect();
        let gun_before = self.gun.motion.pos;
        let mut positions: Vec<_> = self
            .units
            .iter()
            .map(|u| motion::Obstacle::of_unit(u))
            .collect();
        self.append_large_debris_obstacles(&mut positions);
        // Contact capture and physical admission are separate: even a full
        // claim queue must retain plants touched before the hull departs.
        // Keep a bounded prefix, large enough for immediate claims and at
        // least the configured felling work slice when claim slots are zero.
        let cut_limit = (self.matter.tuning.max_claims as usize)
            .saturating_add(1)
            .max(self.navigation.fell.cells_per_tick as usize);
        // Bound concurrent starts as well as each search's work (ADR-312,
        // ADR-326). Hulls over this ceiling retain their orders and ask
        // again next tick, in the same stable spatial order as motion below.
        let battle_mode = self.battle_mode();
        let physical_gun = self.physical_gun();
        let mut starts = self.navigation.searches_started_per_tick;
        let can_plan_unit = |u: &RangeUnit| -> bool {
            u.status.alive
                && u.status.engine
                && u.motion.can_drive(u.mobility)
                && u.motion.enabled
        };
        let can_plan: Vec<bool> = self.units.iter().map(can_plan_unit).collect();
        let gun_can_plan = physical_gun && can_plan_unit(&self.gun);
        const WRECK_STRUCTURE_ID_MASK: u64 = (1u64 << 60) - 1;
        self.gun.motion.clear_contact();
        self.gun.motion.set_excluded_wreck_structure(
            (physical_gun && !self.gun.status.alive).then_some(WRECK_STRUCTURE_ID_MASK),
        );
        if physical_gun {
            if !self.gun.status.alive {
                self.gun.motion.clear_dead_navigation();
            } else if !gun_can_plan && !changed.is_empty() {
                self.gun.motion.note_parked_terrain_change(&changed);
            }
        }
        for id in 0..self.units.len() {
            let docking_pilot = self.crawler_docking_pilot(id);
            let u = &mut self.units[id];
            u.motion.clear_contact();
            u.motion.set_excluded_wreck_structure(
                (!u.status.alive).then_some((id as u64) & WRECK_STRUCTURE_ID_MASK),
            );
            if !u.status.alive {
                u.motion.clear_dead_navigation();
            } else if !can_plan[id] && !changed.is_empty() {
                u.motion.note_parked_terrain_change(&changed);
            }
            u.motion.pilot = self.battle.actors.get(id).and_then(|a| match a.order {
                battle::Order::Pilot { throttle, turn, .. }
                    if battle_mode && !u.kind.emplacement() =>
                {
                    Some([throttle, turn])
                }
                _ => None,
            }).or(docking_pilot);
        }
        let manual_flight = self.units.iter().any(|u| {
            u.status.alive
                && u.kind == RangeUnitKind::SkobaDrone
                && (u.motion.pilot.is_some()
                    || u.motion.drive.vel != Fx::ZERO
                    || u.motion.drive.yaw_rate != 0)
        });
        let mut flight_bounds =
            manual_flight.then(|| self.units.iter().map(RangeUnit::bounds).collect::<Vec<_>>());
        let flight_homes = manual_flight.then(|| (0..self.units.len())
            .map(|id| self.drone_home(id)).collect::<Vec<_>>());
        let driven = self.patrols_running && (!battle_mode || self.battle_movement_active());
        if driven && !changed.is_empty() {
            let pass_id = motion::next_traffic_probe_pass();
            let mut traffic_order: Vec<usize> = (0..self.units.len())
                .filter(|&id| {
                    let u = &self.units[id];
                    u.status.alive && u.status.engine && u.motion.can_drive(u.mobility)
                })
                .collect();
            traffic_order.sort_unstable_by_key(|&id| {
                let u = &self.units[id];
                (
                    std::cmp::Reverse(!u.motion.rigs().is_empty()),
                    std::cmp::Reverse(u.motion.path.len().saturating_sub(u.motion.cursor)),
                    id,
                )
            });
            if traffic_order.len() >= 2 {
                if let Some(pool) = &self.navigation_pool {
                    let world = &self.world;
                    let rubble = &self.rubble;
                    let tick = self.tick;
                    let unit_slots: Vec<std::sync::Mutex<Option<&mut RangeUnit>>> = self
                        .units
                        .iter_mut()
                        .map(|u| std::sync::Mutex::new(Some(u)))
                        .collect();
                    let next_idx = std::sync::atomic::AtomicUsize::new(0);
                    let workers = pool.current_num_threads().min(traffic_order.len()).max(1);
                    pool.install(|| {
                        (0..workers).into_par_iter().for_each(|_| loop {
                            let idx =
                                next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if idx >= traffic_order.len() {
                                break;
                            }
                            let id = traffic_order[idx];
                            let u = unit_slots[id]
                                .lock()
                                .unwrap()
                                .take()
                                .expect("unique traffic job slot");
                            u.motion.terrain_changed_in_world_pass(
                                world,
                                rubble,
                                &u.body,
                                tick,
                                &changed,
                                pass_id,
                            );
                        });
                    });
                } else {
                    for id in traffic_order {
                        let u = &mut self.units[id];
                        u.motion.terrain_changed_in_world_pass(
                            &self.world,
                            &self.rubble,
                            &u.body,
                            self.tick,
                            &changed,
                            pass_id,
                        );
                    }
                }
            } else {
                for id in traffic_order {
                    let u = &mut self.units[id];
                    u.motion.terrain_changed_in_world_pass(
                        &self.world,
                        &self.rubble,
                        &u.body,
                        self.tick,
                        &changed,
                        pass_id,
                    );
                }
            }
            if physical_gun && self.gun.status.alive && self.gun.status.engine {
                self.gun.motion.terrain_changed_in_world_pass(
                    &self.world,
                    &self.rubble,
                    &self.gun.body,
                    self.tick,
                    &changed,
                    pass_id,
                );
            }
        }
        let traffic: Vec<_> = self
            .units
            .iter()
            .map(motion::Traffic::of_unit)
            .collect();
        let traffic_index = (traffic.len() >= 32).then(|| motion::TrafficIndex::new(
            &traffic, self.world.nx.max(self.world.nz) as i32,
            self.navigation.global_cell_units.saturating_mul(4).max(1)));
        let mut traffic_hints = vec![None; self.units.len()];
        if self.units.len() >= 16 {
            if let Some(pool) = &self.navigation_pool {
                let units = &self.units;
                let can_plan_ref = &can_plan;
                let traffic_ref = &traffic;
                let index_ref = traffic_index.as_ref();
                pool.install(|| {
                    traffic_hints
                        .par_chunks_mut(8)
                        .enumerate()
                        .for_each(|(chunk_idx, out)| {
                            let base = chunk_idx * 8;
                            let mut traffic_candidates = Vec::new();
                            for (offset, slot) in out.iter_mut().enumerate() {
                                let id = base + offset;
                                let u = &units[id];
                                if !can_plan_ref[id] || u.motion.destination.is_none() {
                                    continue;
                                }
                                *slot = if let Some(index) = index_ref {
                                    index.candidates(&traffic_ref[id], &mut traffic_candidates);
                                    u.motion.traffic_hint_near(
                                        &u.body,
                                        id,
                                        traffic_ref,
                                        u.mobility,
                                        &traffic_candidates,
                                    )
                                } else {
                                    u.motion.traffic_hint(&u.body, id, traffic_ref, u.mobility)
                                };
                            }
                        });
                });
            } else {
                let mut traffic_candidates = Vec::new();
                for (id, u) in self.units.iter().enumerate() {
                    if !can_plan[id] || u.motion.destination.is_none() {
                        continue;
                    }
                    traffic_hints[id] = if let Some(index) = &traffic_index {
                        index.candidates(&traffic[id], &mut traffic_candidates);
                        u.motion.traffic_hint_near(
                            &u.body,
                            id,
                            &traffic,
                            u.mobility,
                            &traffic_candidates,
                        )
                    } else {
                        u.motion.traffic_hint(&u.body, id, &traffic, u.mobility)
                    };
                }
            }
        } else {
            let mut traffic_candidates = Vec::new();
            for (id, u) in self.units.iter().enumerate() {
                if !can_plan[id] || u.motion.destination.is_none() {
                    continue;
                }
                traffic_hints[id] = if let Some(index) = &traffic_index {
                    index.candidates(&traffic[id], &mut traffic_candidates);
                    u.motion.traffic_hint_near(
                        &u.body,
                        id,
                        &traffic,
                        u.mobility,
                        &traffic_candidates,
                    )
                } else {
                    u.motion.traffic_hint(&u.body, id, &traffic, u.mobility)
                };
            }
        }
        detail("motion_traffic");
        // Whole-map searches in flight walk on before any hull moves
        // (ADR-680): one shared work allowance a tick, the oldest search
        // first, ties by slot, each up to its ceiling; what the first round
        // leaves goes round once more in the same order without the
        // ceiling. A search that reaches its share continues next tick;
        // none stops the queue. What is left after both rounds goes to
        // searches hulls begin in their own steps.
        let mut coarse_left = self.navigation.global_work_per_tick;
        // One allowance a tick for fine searches started in place (ADR-691):
        // coarse hand-overs, then the orders phase's pursuit starts, each
        // priced at one start slice. Past it, searches are set up unwalked
        // and walk under the continuation shares.
        let start_slice = self.navigation.search_nodes_per_tick;
        let mut start_left = self.navigation.search_start_budget;
        {
            let gun_id = self.units.len();
            let gun_obstacle =
                physical_gun.then(|| motion::Obstacle::of_unit(&self.gun));
            let mut queue: Vec<(std::cmp::Reverse<u32>, usize)> = self
                .units
                .iter()
                .map(|u| &u.motion)
                .chain(physical_gun.then_some(&self.gun.motion))
                .enumerate()
                .filter(|&(id, _)| if id == gun_id { gun_can_plan } else { can_plan[id] })
                .filter_map(|(id, m)| m.coarse_waited().map(|w| (std::cmp::Reverse(w), id)))
                .collect();
            queue.sort_unstable();
            let unchanged = nav::vehicle::Changed::default();
            let mut round0_start = 0usize;
            if driven && coarse_left > 0 && queue.len() >= 2 && self.navigation_pool.is_some() {
                let mut sum = 0u64;
                let mut prefix_budgets = Vec::with_capacity(queue.len());
                for (place, &(_, id)) in queue.iter().enumerate() {
                    let u = if id == gun_id {
                        &self.gun
                    } else {
                        &self.units[id]
                    };
                    let offer = if place == 0 {
                        coarse_left.min(
                            self.navigation
                                .global_work_per_search
                                .max(u.motion.coarse_max_test()),
                        )
                    } else {
                        coarse_left.min(self.navigation.global_work_per_search)
                    };
                    let Some(next_sum) = sum.checked_add(offer).filter(|&s| s <= coarse_left) else {
                        break;
                    };
                    sum = next_sum;
                    prefix_budgets.push((
                        id,
                        offer,
                        offer == self.navigation.global_work_per_tick,
                    ));
                }
                if prefix_budgets.len() >= 2 {
                    round0_start = prefix_budgets.len();
                    let mut unit_refs: Vec<Option<&mut RangeUnit>> =
                        self.units.iter_mut().map(Some).collect();
                    unit_refs.push(physical_gun.then_some(&mut self.gun));
                    let mut batch = Vec::with_capacity(round0_start);
                    for &(id, budget, full_tick_budget) in &prefix_budgets {
                        let u = unit_refs[id].take().expect("unique coarse queue slot");
                        batch.push((id, budget, full_tick_budget, u));
                    }
                    let world = &self.world;
                    let rubble = &self.rubble;
                    let tick = self.tick;
                    let outcomes: Vec<(usize, motion::PreparedCoarse)> = self
                        .navigation_pool
                        .as_ref()
                        .unwrap()
                        .install(|| {
                            batch
                                .into_par_iter()
                                .map(|(id, budget, full_tick_budget, u)| {
                                    let out = u.motion.prepare_coarse_round0(
                                        world,
                                        &u.body,
                                        rubble,
                                        tick,
                                        &changed,
                                        budget,
                                        full_tick_budget,
                                    );
                                    (id, out)
                                })
                                .collect()
                        });
                    drop(unit_refs);
                    for (id, outcome) in outcomes {
                        let others = || {
                            let mut others = Vec::with_capacity(positions.len() + 1);
                            others.extend(
                                positions
                                    .iter()
                                    .enumerate()
                                    .filter(|(i, _)| id == gun_id || *i != id)
                                    .map(|(_, p)| *p)
                                    .chain(gun_obstacle.filter(|_| id != gun_id)),
                            );
                            others
                        };
                        let u = if id == gun_id {
                            &mut self.gun
                        } else {
                            &mut self.units[id]
                        };
                        u.motion.defer_fine(start_left < start_slice);
                        let spent = u.motion.commit_coarse_round0(
                            &self.world,
                            &u.body,
                            others,
                            &self.rubble,
                            self.tick,
                            outcome,
                        );
                        if u.motion.walked_start() {
                            start_left -= start_slice;
                        }
                        u.motion.defer_fine(false);
                        coarse_left = coarse_left.saturating_sub(spent);
                        self.coarse_work = self.coarse_work.wrapping_add(spent);
                    }
                }
            }
            for round in 0..2 {
                let skip = if round == 0 { round0_start } else { 0 };
                for (place, &(_, id)) in queue.iter().enumerate().skip(skip) {
                    let u = if id == gun_id {
                        &self.gun
                    } else {
                        &self.units[id]
                    };
                    let budget = match (driven, round) {
                        (false, _) => 0,
                        // Offer the oldest search one test when it fits;
                        // even this offer stays inside the tick's remainder.
                        (true, 0) if place == 0 => coarse_left.min(
                            self.navigation
                                .global_work_per_search
                                .max(u.motion.coarse_max_test()),
                        ),
                        (true, 0) => coarse_left.min(self.navigation.global_work_per_search),
                        (true, _) => coarse_left,
                    };
                    // Changes are noted once a tick, in the first round.
                    if round == 1 && (budget == 0 || u.motion.coarse_waited().is_none()) {
                        continue;
                    }
                    // No hull has committed motion yet. Only a fine fallback
                    // reads this exact snapshot, with the same slot order.
                    let others = || {
                        let mut others = Vec::with_capacity(positions.len() + 1);
                        others.extend(
                            positions
                                .iter()
                                .enumerate()
                                .filter(|(i, _)| id == gun_id || *i != id)
                                .map(|(_, p)| *p)
                                .chain(gun_obstacle.filter(|_| id != gun_id)),
                        );
                        others
                    };
                    let u = if id == gun_id {
                        &mut self.gun
                    } else {
                        &mut self.units[id]
                    };
                    // A hand-over starts its fine search in place while
                    // the tick's start allowance holds a whole slice, and
                    // sets it up unwalked past it (ADR-691).
                    u.motion.defer_fine(start_left < start_slice);
                    let spent = u.motion.continue_coarse(
                        &self.world,
                        &u.body,
                        others,
                        &self.rubble,
                        self.tick,
                        if round == 0 { &changed } else { &unchanged },
                        budget,
                        round == 0,
                        budget == self.navigation.global_work_per_tick,
                    );
                    if u.motion.walked_start() {
                        start_left -= start_slice;
                    }
                    u.motion.defer_fine(false);
                    coarse_left = coarse_left.saturating_sub(spent);
                    self.coarse_work = self.coarse_work.wrapping_add(spent);
                }
            }
        }
        detail("motion_coarse");
        // Share continuation work before stepping any hull, and after the
        // whole-map phase: a fine search it handed an order to walks in
        // this tick's shares (ADR-691). Slot-order ranks and tick-based
        // remainders survive saves without scheduler state.
        let count = (0..self.units.len())
            .filter(|&id| can_plan[id] && self.units[id].motion.hunting())
            .count()
            + usize::from(gun_can_plan && self.gun.motion.hunting());
        let mut rank = 0;
        for (slot_idx, m) in self
            .units
            .iter_mut()
            .map(|u| &mut u.motion)
            .chain(physical_gun.then_some(&mut self.gun.motion))
            .enumerate()
        {
            let slot_can_plan = if slot_idx < can_plan.len() {
                can_plan[slot_idx]
            } else {
                gun_can_plan
            };
            let work = if slot_can_plan && m.hunting() {
                let work = motion::resume_share(
                    self.navigation.search_resume_budget,
                    self.navigation.search_resume_per_unit,
                    count,
                    rank,
                    self.tick,
                );
                rank += 1;
                work
            } else {
                0
            };
            m.allow_resume(work);
        }
        // What the hand-overs left of the start allowance goes to the
        // orders phase's pursuit starts (ADR-691).
        self.fine_start_left = start_left;
        // Fair start allowance (analysis 240, C3). Spatial order decides who
        // commits motion first, but it used to decide who may begin a search
        // too: the hull with the smallest X took the single start every tick
        // it wanted one. The offer now rotates with the tick over the hulls
        // that want a start, in slot order; no scheduler state is kept.
        let offered = start_offers(
            (0..self.units.len())
                .filter(|&id| can_plan[id] && self.units[id].motion.wants_start(self.tick))
                .collect(),
            starts,
            self.tick,
        );
        // Optional route repair gets its own bounded, fair offers. It cannot
        // consume a real route search's start or evict an in-flight search.
        let shortcut_offers = start_offers(
            (0..self.units.len())
                .filter(|&id| can_plan[id] && self.units[id].motion.wants_visible_shortcut())
                .collect(),
            self.navigation.searches_started_per_tick,
            self.tick,
        );
        let mut motion_order: Vec<_> = (0..self.units.len()).collect();
        motion_order.sort_unstable_by_key(|&id| {
            let p = self.units[id].motion.pos;
            (p[0], p[2], id)
        });
        let parallel_feet = self.units.len() >= 4 && self.navigation_pool.is_some();
        #[cfg(test)]
        let force_full_hulls = self.full_hull_lists;
        #[cfg(not(test))]
        let force_full_hulls = false;
        let gun_obstacle = physical_gun.then(|| motion::Obstacle::of_unit(&self.gun));
        let mut live_hulls: Option<motion::LiveHulls> = (!force_full_hulls
            && positions.len() >= 4
            && (driven || self.units.iter().any(|u| u.motion.needs_obstacles(false))))
        .then(|| {
            motion::LiveHulls::new(
                &positions,
                self.navigation.global_cell_units.saturating_mul(4).max(1),
            )
        });
        let mut local_hunts: Vec<Option<motion::PreparedLocalHunt>> =
            (0..self.units.len()).map(|_| None).collect();
        let mut prepared_ground: Vec<_> = (0..self.units.len()).map(|_| None).collect();
        let mut prepared_steps: Vec<Option<motion::PreparedMotionStep>> =
            (0..self.units.len()).map(|_| None).collect();
        if count >= 2 || (driven && self.units.len() >= 4) {
            if let Some(pool) = &self.navigation_pool {
                // Cost-sorted dynamic queue: heavy local route continuations and
                // multi-legged walkers launch immediately at t=0 across all workers,
                // while speculative unobstructed vehicle & walker steps run in parallel.
                let unit_count = self.units.len();
                let mut job_order: Vec<usize> = (0..unit_count).collect();
                job_order.sort_unstable_by_key(|&id| {
                    let u = &self.units[id];
                    let tier = if driven && can_plan[id] && u.motion.needs_local_hunt() {
                        0u8
                    } else if driven && !u.motion.rigs().is_empty() && u.motion.enabled {
                        1u8
                    } else if driven && u.motion.enabled {
                        2u8
                    } else {
                        3u8
                    };
                    (tier, id)
                });
                let world = &self.world;
                let rubble = &self.rubble;
                let tick = self.tick;
                let gravity = self.config.gravity;
                let can_plan_ref = &can_plan;
                let live_hulls_ref = live_hulls.as_ref();
                let unit_slots: Vec<std::sync::Mutex<Option<&mut RangeUnit>>> = self
                    .units
                    .iter_mut()
                    .map(|u| std::sync::Mutex::new(Some(u)))
                    .collect();
                let out_slots: Vec<
                    std::sync::Mutex<
                        Option<(
                            Option<motion::PreparedLocalHunt>,
                            Option<motion::PreparedGround<'_>>,
                            Option<motion::PreparedMotionStep>,
                        )>,
                    >,
                > = (0..unit_count).map(|_| std::sync::Mutex::new(None)).collect();
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let workers = pool.current_num_threads().min(unit_count).max(1);
                pool.install(|| {
                    (0..workers).into_par_iter().for_each(|_| {
                        loop {
                            let idx =
                                next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if idx >= job_order.len() {
                                break;
                            }
                            let id = job_order[idx];
                            let u = unit_slots[id]
                                .lock()
                                .unwrap()
                                .take()
                                .expect("unique motion job slot");
                            let local = if can_plan_ref[id]
                                && (count >= 2
                                    || (count == 1
                                        && driven
                                        && !u.motion.emplaced
                                        && u.motion.enabled
                                        && u.motion.needs_local_hunt()))
                            {
                                task_detail(id, "route_begin");
                                // Every speculative continuation is validated against the
                                // live commit list. Even an empty blocker snapshot can gain
                                // a stopped hull after an earlier actor commits this tick.
                                if !driven || !u.motion.needs_local_hunt() {
                                    task_detail(id, "route_end");
                                    None
                                } else {
                                    let mut others = Vec::with_capacity(positions.len() + 1);
                                    others.extend(
                                        positions
                                            .iter()
                                            .enumerate()
                                            .filter(|(i, _)| {
                                                *i != id && Some(*i) != launch_owners[id]
                                            })
                                            .map(|(_, p)| *p)
                                            .chain(gun_obstacle),
                                    );
                                    let prepared = u.motion.prepare_local_hunt_tasks(
                                        world,
                                        &u.body,
                                        &others,
                                        rubble,
                                        &changed,
                                        |stage| task_detail(id, stage),
                                        |batch, begin| {
                                            task_detail(id, motion::sweep_event(batch, begin))
                                        },
                                    );
                                    task_detail(id, "route_end");
                                    prepared
                                }
                            } else {
                                None
                            };
                            let (ground, spec_step) =
                                if driven && u.kind != RangeUnitKind::SkobaDrone {
                                    task_detail(id, "ground_begin");
                                    let mut prepared =
                                        u.motion.prepare_ground(world, &u.body, rubble, &changed);
                                    let has_shortcut_offer =
                                        shortcut_offers.binary_search(&id).is_ok();
                                    let idle_vehicle = u.motion.rigs().is_empty()
                                        && u.motion.destination.is_none()
                                        && u.motion.pilot.is_none()
                                        && u.motion.drive.vel == Fx::ZERO
                                        && u.motion.drive.yaw_rate == 0
                                        && u.motion.shove == phys::V3::ZERO;
                                    let spec = if can_plan_ref[id]
                                        && !idle_vehicle
                                        && !u.motion.emplaced
                                        && u.motion.enabled
                                        && !manual_flight
                                        && offered.binary_search(&id).is_err()
                                        && (!u.motion.hunting() || local.is_some())
                                        && u.motion.anchor_trace().is_none()
                                    {
                                        let ground_meta =
                                            prepared.as_ref().map(motion::PreparedGround::meta);
                                        let mut spec_motion = u.motion.clone();
                                        spec_motion.set_traffic_hint(traffic_hints[id]);
                                        if parallel_feet && u.status.alive {
                                            spec_motion.defer_feet();
                                        }
                                        spec_motion.cut_limit = cut_limit;
                                        spec_motion.allow_start(false);
                                        spec_motion.allow_coarse(Some(0));
                                        let used_local_hunt = if let Some(ref local_hunt) = local {
                                            spec_motion
                                                .apply_spec_local_hunt(local_hunt.clone(), tick);
                                            true
                                        } else {
                                            false
                                        };
                                        if spec_motion.has_unsmoothed_plan() {
                                            None
                                        } else {
                                            let needs_full_shortcut_hulls = has_shortcut_offer
                                                && spec_motion
                                                    .can_attempt_visible_shortcut(&u.body);
                                            let mut has_other_units = false;
                                            let mut spec_neighbors =
                                                motion::HullNeighbors::new(positions.len() + 1);
                                            if spec_motion.needs_obstacles(driven)
                                                || needs_full_shortcut_hulls
                                            {
                                                let excluded = 1
                                                    + usize::from(launch_owners[id].is_some_and(
                                                        |o| o < positions.len() && o != id,
                                                    ));
                                                has_other_units = positions.len()
                                                    + usize::from(gun_obstacle.is_some())
                                                    > excluded;
                                                let region = if force_full_hulls
                                                    || positions.len() < 4
                                                    || needs_full_shortcut_hulls
                                                {
                                                    None
                                                } else {
                                                    spec_motion.step_neighbor_region(
                                                        &positions[id],
                                                        u.mobility,
                                                    )
                                                };
                                                spec_neighbors.gather_step(
                                                    &positions,
                                                    id,
                                                    launch_owners[id],
                                                    gun_obstacle,
                                                    live_hulls_ref,
                                                    region,
                                                );
                                            }
                                            let mut stages = Vec::with_capacity(8);
                                            if has_shortcut_offer {
                                                if needs_full_shortcut_hulls {
                                                    spec_motion.shorten_visible_route(
                                                        world,
                                                        &u.body,
                                                        spec_neighbors.as_slice(),
                                                        rubble,
                                                    );
                                                }
                                                stages.push("visible_shortcut");
                                            }
                                            spec_motion.step_observed_ground(
                                                world,
                                                &u.body,
                                                u.status.alive,
                                                u.status.engine,
                                                u.mobility,
                                                spec_neighbors.as_slice(),
                                                has_other_units,
                                                tick,
                                                gravity,
                                                rubble,
                                                &changed,
                                                prepared.take(),
                                                |stage| stages.push(stage),
                                            );
                                            if !spec_motion.started_search()
                                                && spec_motion.coarse_spent() == 0
                                                && !(coarse_left > 0
                                                    && spec_motion.coarse_touched())
                                            {
                                                let blockers = spec_neighbors.as_slice().to_vec();
                                                let blocker_targets: Vec<usize> =
                                                    (0..blockers.len())
                                                        .map(|i| spec_neighbors.target(i))
                                                        .collect();
                                                Some(motion::PreparedMotionStep {
                                                    used_local_hunt,
                                                    has_other_units,
                                                    blockers,
                                                    blocker_targets,
                                                    motion: spec_motion,
                                                    stages,
                                                    ground_meta,
                                                })
                                            } else {
                                                let mut failed = motion::PreparedMotionStep {
                                                    used_local_hunt,
                                                    has_other_units,
                                                    blockers: Vec::new(),
                                                    blocker_targets: Vec::new(),
                                                    motion: spec_motion,
                                                    stages: Vec::new(),
                                                    ground_meta,
                                                };
                                                prepared = u.motion.recover_spec_ground(
                                                    &mut failed,
                                                    world,
                                                    rubble,
                                                );
                                                None
                                            }
                                        }
                                    } else {
                                        None
                                    };
                                    task_detail(id, "ground_end");
                                    (prepared, spec)
                                } else {
                                    (None, None)
                                };
                            *out_slots[id].lock().unwrap() = Some((local, ground, spec_step));
                        }
                    });
                });
                drop(unit_slots);
                for (id, slot) in out_slots.into_iter().enumerate() {
                    let (local, ground, step) =
                        slot.into_inner().unwrap().expect("completed motion slot");
                    local_hunts[id] = local;
                    prepared_ground[id] = ground;
                    prepared_steps[id] = step;
                }
            }
        }
        detail("motion_routes_ground");
        // Accepted hull positions remain ordered. Feet and articulated poses
        // read only each actor and frozen terrain; later hulls use Obstacle,
        // which does not depend on foot state or segment frames.
        let mut contacts = Vec::new();
        let mut neighbors = motion::HullNeighbors::new(positions.len() + 1);
        let unit_count = self.units.len();
        for id in motion_order {
            unit_detail(id, "begin");
            let u = &mut self.units[id];
            u.motion.set_traffic_hint(traffic_hints[id]);
            if parallel_feet && u.status.alive {
                u.motion.defer_feet();
            }
            u.motion.cut_limit = cut_limit;
            u.motion
                .allow_start(starts > 0 && offered.binary_search(&id).is_ok());
            u.motion.allow_coarse(Some(
                coarse_left.min(self.navigation.global_work_per_search),
            ));
            {
                let mut local_hunt_accepted = false;
                if driven && !(u.kind == RangeUnitKind::SkobaDrone && u.status.alive) {
                    if let Some(prepared) = local_hunts[id].take() {
                        neighbors.gather(&positions, id, launch_owners[id], gun_obstacle);
                        local_hunt_accepted = u.motion.accept_local_hunt(
                            prepared,
                            &u.body,
                            neighbors.as_slice(),
                            self.tick,
                        );
                        unit_detail(
                            id,
                            if local_hunt_accepted {
                                "local_hunt_accepted"
                            } else {
                                "local_hunt_rejected"
                            },
                        );
                    }
                }
                let has_shortcut_offer =
                    driven && !(u.kind == RangeUnitKind::SkobaDrone && u.status.alive)
                        && shortcut_offers.binary_search(&id).is_ok();
                let needs_full_shortcut_hulls =
                    has_shortcut_offer && u.motion.can_attempt_visible_shortcut(&u.body);
                let mut has_other_units = false;
                neighbors.clear();
                if (u.kind != RangeUnitKind::SkobaDrone || !u.status.alive)
                    && (u.motion.needs_obstacles(driven) || needs_full_shortcut_hulls) {
                    let excluded = 1 + usize::from(
                        launch_owners[id].is_some_and(|o| o < positions.len() && o != id),
                    );
                    has_other_units =
                        positions.len() + usize::from(gun_obstacle.is_some()) > excluded;
                    let region = if force_full_hulls || positions.len() < 4 || needs_full_shortcut_hulls {
                        None
                    } else { u.motion.step_neighbor_region(&positions[id], u.mobility) };
                    if region.is_some() && positions.len() >= 4 && live_hulls.is_none() {
                        live_hulls = Some(motion::LiveHulls::new(&positions,
                            self.navigation.global_cell_units.saturating_mul(4).max(1)));
                    }
                    neighbors.gather_step(&positions, id, launch_owners[id], gun_obstacle,
                        live_hulls.as_ref(), region);
                }
                let others = neighbors.as_slice();
                let mut committed_targets: Option<Vec<usize>> = None;
                if u.kind == RangeUnitKind::SkobaDrone && u.status.alive {
                    if driven
                        && (u.motion.pilot.is_some()
                            || u.motion.drive.vel != Fx::ZERO
                            || u.motion.drive.yaw_rate != 0)
                    {
                        let bounds = flight_bounds.as_ref().unwrap();
                        let escaping_home = flight_homes.as_ref().unwrap()[id].filter(|home| {
                            let (a, b) = (bounds[id], bounds[*home]);
                            (0..3).all(|axis| a.0[axis] < b.1[axis] && b.0[axis] < a.1[axis])
                        });
                        let blockers = bounds
                            .iter()
                            .enumerate()
                            .filter(|(other, _)| *other != id && Some(*other) != escaping_home)
                            .map(|(_, bounds)| *bounds);
                        u.motion.step_pilot_flight(
                            &self.world,
                            &u.body,
                            u.status.engine,
                            u.skoba_form == 1,
                            u.mobility,
                            blockers,
                        );
                    }
                } else if driven {
                    if let Some(mut spec) = prepared_steps[id].take() {
                        let valid = (!spec.used_local_hunt || local_hunt_accepted)
                            && has_other_units == spec.has_other_units
                            && others.len() == spec.blockers.len()
                            && others.iter().enumerate().all(|(i, a)| {
                                *a == spec.blockers[i]
                                    && neighbors.target(i) == spec.blocker_targets[i]
                            });
                        if valid {
                            u.motion = spec.motion;
                            for stage in spec.stages {
                                unit_detail(id, stage);
                            }
                            unit_detail(id, "spec_step_accepted");
                            committed_targets = Some(spec.blocker_targets);
                        } else {
                            unit_detail(id, "spec_step_rejected");
                            let recovered =
                                u.motion.recover_spec_ground(&mut spec, &self.world, &self.rubble);
                            if has_shortcut_offer {
                                u.motion.shorten_visible_route(&self.world, &u.body, others, &self.rubble);
                                unit_detail(id, "visible_shortcut");
                            }
                            u.motion.step_observed_ground(
                                &self.world,
                                &u.body,
                                u.status.alive,
                                u.status.engine,
                                u.mobility,
                                others,
                                has_other_units,
                                self.tick,
                                self.config.gravity,
                                &self.rubble,
                                &changed,
                                recovered,
                                |stage| unit_detail(id, stage),
                            );
                        }
                    } else {
                        if has_shortcut_offer {
                            u.motion.shorten_visible_route(&self.world, &u.body, others, &self.rubble);
                            unit_detail(id, "visible_shortcut");
                        }
                        u.motion.step_observed_ground(
                            &self.world,
                            &u.body,
                            u.status.alive,
                            u.status.engine,
                            u.mobility,
                            others,
                            has_other_units,
                            self.tick,
                            self.config.gravity,
                            &self.rubble,
                            &changed,
                            prepared_ground[id].take(),
                            |stage| unit_detail(id, stage),
                        );
                    }
                } else {
                    u.motion.passive_changed(
                        &self.world,
                        &self.rubble,
                        &u.body,
                        self.config.gravity,
                        u.mobility,
                        others,
                        Some(&changed),
                    );
                }
                let head = if battle_mode {
                    self.battle.actors[id].turret.angle
                } else {
                    u.motion.drive.head
                };
                if !parallel_feet || manual_flight || !u.status.alive {
                    u.update_pose(head);
                }
                if let Some(bounds) = &mut flight_bounds {
                    bounds[id] = u.bounds();
                }
                positions[id] = motion::Obstacle::of_unit(u);
                if let Some(index) = &mut live_hulls { index.relocate(id, &positions[id]); }
                if let Some((other, velocity)) = u.motion.take_contact() {
                    let target = if let Some(targets) = &committed_targets {
                        debug_assert_eq!(targets[other], neighbors.target(other));
                        targets[other]
                    } else {
                        neighbors.target(other)
                    };
                    let contact_target = if target < unit_count {
                        Some(target)
                    } else if physical_gun && target == positions.len() {
                        Some(unit_count)
                    } else {
                        None
                    };
                    if let Some(contact_target) = contact_target {
                        contacts.push((id, contact_target, velocity));
                    }
                }
            }
            starts = starts.saturating_sub(usize::from(u.motion.started_search()));
            let spent = u.motion.coarse_spent();
            coarse_left = coarse_left.saturating_sub(spent);
            self.coarse_work = self.coarse_work.wrapping_add(spent);
            u.motion.allow_coarse(None);
            unit_detail(id, "unit_done");
        }
        drop(prepared_ground);
        if self.physical_gun() {
            self.gun.motion.cut_limit = cut_limit;
            self.gun.motion.allow_start(starts > 0);
            self.gun.motion.allow_coarse(Some(
                coarse_left.min(self.navigation.global_work_per_search),
            ));
            self.gun.motion.step(
                &self.world,
                &self.gun.body,
                self.gun.status.alive,
                self.gun.status.engine,
                self.gun.mobility,
                &positions,
                self.tick,
                self.config.gravity,
                &self.rubble,
                &changed,
            );
            self.gun.motion.allow_coarse(None);
            self.gun.update_pose(self.turret.angle);
            if let Some((target, velocity)) = self.gun.motion.take_contact() {
                if target < self.units.len() {
                    contacts.push((self.units.len(), target, velocity));
                }
            }
        }
        detail("motion_commit");
        if parallel_feet {
            let world = &self.world;
            let rubble = &self.rubble;
            let actors = &self.battle.actors;
            self.navigation_pool.as_ref().unwrap().install(|| {
                self.units.par_iter_mut().enumerate().for_each(|(id, u)| {
                    task_detail(id, "feet_begin");
                    if u.status.alive {
                        u.motion.finish_feet(world, rubble, &u.body);
                        if !manual_flight {
                            let head = if battle_mode {
                                actors[id].turret.angle
                            } else {
                                u.motion.drive.head
                            };
                            u.update_pose(head);
                        }
                    }
                    task_detail(id, "feet_end");
                });
            });
        }
        detail("motion_feet");
        // Position acceptance above remains in stable spatial order. Sample all
        // contact velocities before transferring any shove. An unobstructed
        // target contributes its velocity before braking, just like the
        // refused source. A target that already spent its normal motion on
        // another hull contributes only its remaining velocity to transfer.
        let mut refused = vec![
            false;
            if contacts.is_empty() {
                0
            } else {
                self.units.len() + 1
            }
        ];
        for &(source, _, _) in &contacts {
            refused[source] = true;
        }
        let contact_state: Vec<_> = if contacts.is_empty() {
            Vec::new()
        } else {
            (0..=self.units.len())
                .map(|id| {
                    let motion = if id == self.units.len() {
                        &self.gun.motion
                    } else {
                        &self.units[id].motion
                    };
                    let velocity = motion.velocity().add(motion.shove);
                    (
                        motion.pos,
                        if refused[id] {
                            velocity
                        } else {
                            motion.contact_velocity()
                        },
                        motion.contact_velocity(),
                    )
                })
                .collect()
        };
        // Price each pair once using both attempted velocities from this
        // phase. Adding two relative velocities would double head-on speed
        // and quadruple damage when both hulls report the same contact.
        let mut impacts: BTreeMap<(usize, usize), phys::V3> = BTreeMap::new();
        for (source, target, incoming) in contacts {
            let velocity = relative_contact_velocity(
                incoming,
                contact_state[source].0,
                contact_state[target].0,
                contact_state[target].1,
            );
            let (a, b) = if source < target {
                (source, target)
            } else {
                (target, source)
            };
            impacts.entry((a, b)).or_insert_with(|| {
                relative_contact_velocity(
                    contact_state[a].2,
                    contact_state[a].0,
                    contact_state[b].0,
                    contact_state[b].2,
                )
            });
            let mass = |id: usize| {
                if id == self.units.len() {
                    self.gun.motion.chassis.mass.max(1)
                } else {
                    self.units[id].motion.chassis.mass.max(1)
                }
            };
            let source_mass = mass(source);
            let target_mass = mass(target);
            let transferred = velocity.scale(Fx::from_ratio(
                source_mass,
                source_mass.saturating_add(target_mass),
            ));
            if target == self.units.len() {
                self.gun.motion.receive_contact(transferred);
            } else {
                self.units[target].motion.receive_contact(transferred);
            }
        }
        for ((a, b), closing) in impacts {
            self.contact_damage(a, b, closing);
        }
        detail("motion_contacts");
        // Hulls cut yielding vegetation along their path; the crown that
        // hung from those cells follows over the next ticks.
        let cuts = self
            .units
            .iter()
            .chain(self.physical_gun().then_some(&self.gun))
            .filter(|u| u.status.alive && !u.motion.cut.is_empty())
            .map(|u| (u.motion.cut.as_slice(), u.at));
        let mut felling = self.navigation.fell;
        if battle_mode && self.battle.autonomous {
            let backlog = self
                .matter
                .felling_pending()
                .div_ceil(crate::TICKS_PER_SECOND as usize)
                .min(self.battle.tuning.autonomous_felling_cells_ceiling as usize);
            felling.cells_per_tick = felling.cells_per_tick.max(backlog as u32);
        }
        let extra_dust: &[u16] =
            if battle_mode && self.battle.autonomous && self.battle.phase != battle::Phase::Setup {
                &self.battle.tuning.canopy_pulverize_materials
            } else {
                &[]
            };
        self.matter
            .felling_phase_with_dust(&mut self.world, cuts, &felling, extra_dust);
        self.battle.backlog_ages[2] = if self.matter.felling_pending() > 0 {
            self.battle.backlog_ages[2].saturating_add(1)
        } else {
            0
        };
        detail("motion_felling");
        if battle_mode {
            completed("motion");
        }
        if !battle_mode {
            if self.gun.motion.destination.is_none() {
                self.manual_route = false;
            }
            self.acquire_auto_target();
            let gun_weapon = if self.config.delivery == modding::explosion::Delivery::Kinetic {
                battle::Weapon::Kinetic
            } else if self.config.motion == ProjectileMotion::Direct {
                battle::Weapon::Energy
            } else {
                battle::Weapon::Blast
            };
            let artillery_aim = self
                .gun
                .kind
                .artillery()
                .then(|| artillery::solve(&self.gun, self.target(), gun_weapon, &self.config, 1000))
                .flatten();
            let travel_aim = self.player && !self.point_gun() && self.attack.is_none()
                && (self.manual_route || self.aim.is_none()) && self.streams.left == 0
                && (self.fire_tick == u32::MAX || self.fire_tick < self.tick);
            let target_angle = if travel_aim { self.gun.motion.travel_heading() } else { artillery_aim
                .as_ref()
                .map_or_else(|| self.aim_angle(), |a| a.yaw) };
            self.turret.step(target_angle, self.turret_limits);
            if travel_aim {
                self.gun.turret_pitch += fx::angle::diff(0, self.gun.turret_pitch)
                    .clamp(-self.turret_limits.speed, self.turret_limits.speed);
            } else if let Some(a) = &artillery_aim {
                self.gun.turret_pitch += fx::angle::diff(a.pitch, self.gun.turret_pitch)
                    .clamp(-self.turret_limits.speed, self.turret_limits.speed);
            }
            self.gun.update_pose(self.turret.angle);
            if let Some(id) = self.attack {
                if !self.units[id].status.alive {
                    self.cancel_target_stream();
                    self.attack = None;
                    if !self.manual_route {
                        self.gun.motion.stop();
                    }
                } else {
                    let in_range = self.keep_attack_target_in_range(id);
                    if !in_range && self.shell.is_none() && self.fire_tick >= self.tick {
                        self.fire_tick = u32::MAX;
                    }
                    let reload = self.reload_ticks();
                    if in_range
                        && (self.fire_tick == u32::MAX
                            || (self.impact.is_some() && self.tick >= self.impact_tick + reload))
                    {
                        self.refire_inner();
                    }
                }
            }
            completed("motion");
            let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
            let gravity = match self.config.motion {
                ProjectileMotion::Ballistic => self.config.gravity,
                ProjectileMotion::Direct => 0,
            };
            if self.tick == self.fire_tick
                && !self.point_gun()
                && (!self.turret.aligned(target_angle, self.turret_limits)
                    || artillery_aim.as_ref().is_some_and(|a| {
                        fx::angle::diff(a.pitch, self.gun.turret_pitch).abs()
                            > self.turret_limits.tolerance
                            || !artillery::same_direction(self.turret.angle, a.yaw)
                            || !artillery::same_direction(self.gun.turret_pitch, a.pitch)
                    }))
            {
                // Keep the charged round until the actual barrel has traversed.
                self.fire_tick = self.fire_tick.saturating_add(1);
            }
            if self.tick == self.fire_tick
                && (self.point_gun() || self.gun_armed())
                && matches!(
                    self.config.delivery,
                    modding::explosion::Delivery::Blast | modding::explosion::Delivery::Kinetic
                )
            {
                let from = self.muzzle();
                let target = self.target();
                let dx = Fx::from_int(target[0]).sub(from[0]);
                let dz = Fx::from_int(target[2]).sub(from[2]);
                let time = dx
                    .mul(dx)
                    .add(dz.mul(dz))
                    .sqrt()
                    .div(Fx::from_int(self.config.shell_speed))
                    .max(Fx::from_ratio(1, 1000));
                self.velocity = if self.gun.kind.artillery() {
                    artillery::along_barrel(
                        &self.gun,
                        artillery::velocity(from, target, gun_weapon, &self.config, 1000),
                    )
                } else if self.point_gun() && self.config.motion == ProjectileMotion::Direct {
                    weapons::flight_velocity(
                        std::array::from_fn(|a| Fx::from_int(target[a]).sub(from[a])),
                        self.config.shell_speed,
                    )
                } else if self.config.delivery == modding::explosion::Delivery::Kinetic
                    || self.point_gun()
                {
                    weapons::kinetic_velocity(from, target, &self.config)
                } else {
                    [
                        self.heading()[0].mul(Fx::from_int(self.config.shell_speed)),
                        Fx::from_int(target[1])
                            .sub(from[1])
                            .div(time)
                            .add(Fx::from_int(gravity).mul(time).mul(Fx::from_ratio(1, 2))),
                        self.heading()[2].mul(Fx::from_int(self.config.shell_speed)),
                    ]
                };
                self.shell = Some(from);
                if self.gun.kind != RangeUnitKind::Tank {
                    self.streams.serial = self.streams.serial.wrapping_add(1);
                }
            }
            self.step_streams_observed(&physics_detail);
            if let Some(p) = self.shell {
                self.velocity[1] = self.velocity[1].sub(Fx::from_int(gravity).mul(dt));
                let q = std::array::from_fn(|a| p[a].add(self.velocity[a].mul(dt)));
                // Sweep at sub-voxel intervals; never jump through a thin target.
                let span = (0..3)
                    .map(|a| q[a].sub(p[a]).abs().to_int_trunc())
                    .max()
                    .unwrap_or(0)
                    + 1;
                let mut impact = None;
                let mut caught = None;
                let mut prev = p.map(Fx::to_int_trunc);
                let mut last_free = p;
                for s in 1..=span * 2 {
                    let f = Fx::from_ratio(s, span * 2);
                    let sample = std::array::from_fn(|a| p[a].add(q[a].sub(p[a]).mul(f)));
                    let v = sample.map(Fx::to_int_trunc);
                    if let Some(i) = self.dome_crossed(prev, v) {
                        caught = Some((i, v));
                        break;
                    }
                    if self.layout.as_ref().is_some_and(|r| {
                        !self.player && r.airburst_on_target && v[0] >= r.target[0]
                    }) || material(&self.world, v) != 0
                        || self.units.iter().any(|u| u.solid(v))
                    {
                        impact = Some((v, prev, last_free, sample));
                        break;
                    }
                    prev = v;
                    last_free = sample;
                }
                if let Some((i, at)) = caught {
                    // Spent against the dome: no impact, no crater, another
                    // order may follow at once.
                    self.absorb(i, at);
                    self.shell = None;
                    self.fire_tick = u32::MAX;
                } else if let Some((at, from, last_free, contact)) = impact {
                    self.impact = Some(at);
                    self.impact_tick = self.tick;
                    if self.config.delivery == modding::explosion::Delivery::Kinetic
                        && self.kinetic_ricochet(at, from)
                    {
                        self.shell = Some(last_free);
                    } else if self.config.delivery == modding::explosion::Delivery::Kinetic {
                        let config = self.config;
                        self.kinetic_hit_at(at, contact, self.velocity, &config);
                        self.shell = None;
                    } else {
                        self.begin_charge_impact(at, from);
                    }
                } else if !in_flight_bounds(q, self.size, self.velocity[1], gravity) {
                    // A miss retires at the map boundary, allowing another order.
                    self.shell = None;
                    self.fire_tick = u32::MAX;
                } else {
                    self.shell = Some(q);
                }
            }
            completed("flight");
        }
        // Authored charges also use the single-explosion pipeline during
        // free-control battle scenes. Ordinary combat rounds have their own
        // bounded processing and do not populate this slot.
        if !battle_mode || self.explosion.is_some() {
            {
                // The grid of resistance is captured under a ceiling per tick
                // (ADR-311): a charge that reaches further costs the burst
                // more ticks rather than one longer tick. The wave waits for
                // the whole grid, so how the capture is sliced never decides
                // what the wave finds.
                let Self {
                    explosion,
                    world,
                    config,
                    units,
                    surface_work,
                    ..
                } = self;
                if let Some(e) = explosion.as_mut() {
                    if e.capturing() {
                        e.capture(
                            world,
                            config,
                            units,
                            surface_work,
                            config.capture_cells_per_tick,
                        );
                    }
                }
            }
            completed("capture");
            self.reserve_pending_damage();
            self.reserve_thermal_fragments();
            self.sync_ground_admission();
            if let Some(e) = self.explosion.as_mut().filter(|e| !e.capturing()) {
                let before: Vec<_> = self
                    .units
                    .iter()
                    .map(|u| (u.removed.len(), u.seg_removed.len()))
                    .collect();
                // The proving ground uses the same bounded frontier/read/contact
                // pipeline as combat: a wide cell never buys unlimited voxel work.
                let observe = |event| physics_detail(6, event);
                let budget = self.config.wave_work_per_tick;
                let can_skip = self.config.material_energy_j > 0 && {
                    let cur_room = self.matter.peek_claim_room();
                    e.can_skip_hibernated(
                        &self.world,
                        &self.matter,
                        &self.units,
                        &self.config,
                        self.matter.remaining_mj,
                        cur_room,
                        budget,
                    )
                };
                if !can_skip {
                    e.advance_frontier_observed(budget, &self.world, &self.units, &observe);
                    e.read_contacts_observed(
                        &self.world,
                        budget,
                        &self.units,
                        Some((&self.matter, &self.config, self.matter.remaining_mj)),
                        &observe,
                    );
                }
                e.step_with_room_observed::<true>(
                    &mut self.world,
                    budget,
                    &mut self.units,
                    &mut self.surface_work,
                    &mut self.surface_changed,
                    &self.config,
                    (self.config.material_energy_j > 0).then_some(&mut self.matter),
                    None,
                    &observe,
                );
                for (id, (u, (n, m))) in self.units.iter_mut().zip(before).enumerate() {
                    if u.removed.len() != n || u.seg_removed.len() != m {
                        if self.config.material_energy_j == 0 {
                            self.matter
                                .annihilate_removed(id, u, n, m);
                        }
                        u.refresh_damage(id);
                    }
                }
                // The wave's pressure on a body pushes its hull (ADR-297): what
                // dents and breaks the side is what throws the machine, so a
                // hull behind cover or out of the wave is not pushed at all.
                // The push lands on the hull's near face at the burst's height
                // (ADR-302): sideways from a blast beside the hull, upward from
                // one under its belly.
                let milli = u64::from(self.config.hull_impulse_milli);
                let at = e.at;
                for u in &mut self.units {
                    if u.absorbed > 0 {
                        if u.status.alive {
                            let newton_s = u64::from(u.absorbed).saturating_mul(milli) / 1000;
                            let through = u.motion.impulse(&u.body, at, newton_s);
                            u.last_push = Some((at, through, u.absorbed, newton_s));
                        }
                        u.absorbed = 0;
                    }
                }
            }
        }
        self.battle_tick_observed(&mut completed, &physics_detail);
        completed("wave");
        self.step_unit_fire();
        completed("unit_fire");
        self.exchange_heat_observed(&|_, event| physics_detail(3, event));
        completed("heat_exchange");
        if !self.water.is_empty() {
            self.water
                .cool(&self.world, &mut self.heat, &self.matter.economy.mats);
        }
        detail("heat_begin");
        {
            // Fire consumes voxels through the same edit queue as the wave;
            // cells the wave has claimed wait for it.
            let Self {
                heat,
                world,
                matter,
                heat_tuning,
                ..
            } = self;
            heat.step_observed(
                world,
                &matter.economy.mats,
                heat_tuning,
                |p| matter.debris.claimed(p),
                &|_, event| physics_detail(4, event),
            );
            detail("heat_world");
            // Melted voxels run off as debris (ADR-290); one the pool
            // cannot take keeps its heat for the next tick.
            matter.melt_ground(world, heat);
            detail("heat_melt");
        }
        self.step_unit_heat_observed(&mut detail, &|_, event| physics_detail(5, event));
        detail("heat_units");
        self.reserve_pending_damage();
        self.reserve_thermal_fragments();
        // Digging joins the queue last, under its own sub-pool, and the
        // drain's removals are credited before anything else reads them.
        self.step_lab_devices();
        self.dig_phase();
        let normal_edit_budget = self.world.max_edits_per_tick;
        if battle_mode && self.battle.autonomous {
            // Pending edits own matter and must not be trapped indefinitely
            // behind a fixed drain quota while an AI battle keeps firing,
            // yet stay bounded per tick (ADR-913).
            self.world.max_edits_per_tick = normal_edit_budget.max(
                self.world
                    .queued()
                    .div_ceil(10)
                    .min(self.battle.tuning.autonomous_drain_ceiling),
            );
        }
        self.build_drain_chunks();
        if let Some(prev_sig) = self.debris_env_tracker.last_world_sig {
            if DebrisEnvTracker::world_sig(&self.world) != prev_sig {
                // Out-of-band `world.flush()` / `restore_pristine` / `load` between steps!
                self.matter.debris.invalidate_all_support_verified();
                self.rubble_fresh = false;
            }
        }
        self.world.flush();
        self.world.max_edits_per_tick = normal_edit_budget;
        self.heat.record_confirmed_burnouts(self.world.completed());
        self.credit_digs();
        self.credit_lab_edits();
        nuclear_fields.extend(self.battle.nuclear_domains());
        if !nuclear_fields.is_empty() {
            nuclear_fields.sort_unstable();
            nuclear_fields.dedup();
            self.matter
                .release_nuclear_crowns(&self.world, &self.navigation.fell, &nuclear_fields);
        }
        // A tank this drain filled turns to haul the same tick (ADR-673).
        self.haul_phase();
        self.world_changed = nav::vehicle::Changed::default();
        self.world_changed
            .columns(self.world.edits().iter().map(|e| [e.x as i32, e.z as i32]));
        detail("heat_edits");
        completed("heat_flush");
        self.granular.observe(self.world.edits(), self.size);
        let flow_begin = self.world.edits().len();
        let has_molten = self.heat.has_molten();
        let need_flow_obstacles = has_molten || self.granular.pending() > 0;
        let flow_obstacles = need_flow_obstacles.then(|| {
            let mut flow_boxes: Vec<_> = self
                .bodies
                .list
                .iter()
                .map(|b| {
                    let (min, max) = b.bounds();
                    obstacles::Obstacle { min, max }
                })
                .collect();
            let mut flow_tags = vec![obstacles::TAG_BODY; flow_boxes.len()];
            if has_molten {
                for u in self.units.iter().filter(|u| u.status.alive) {
                    let (lo, hi) = u.bounds();
                    flow_boxes.push(obstacles::Obstacle {
                        min: lo.map(i64::from),
                        max: hi.map(|v| i64::from(v) + 1),
                    });
                    flow_tags.push(obstacles::TAG_UNIT);
                }
            }
            obstacles::Index::new_tagged(flow_boxes, flow_tags)
        });
        if has_molten {
            if self.water.has_free_water() {
                let size = self.size;
                let Self {
                    heat,
                    world,
                    heat_tuning,
                    water,
                    ..
                } = self;
                heat.quench_molten(world, heat_tuning, |p, avail| {
                    let mut remaining = avail;
                    let mut total = 0u32;
                    for d in [
                        [0i32, -1, 0],
                        [-1, 0, 0],
                        [1, 0, 0],
                        [0, 0, -1],
                        [0, 0, 1],
                        [0, 1, 0],
                    ] {
                        if remaining == 0 {
                            break;
                        }
                        let q = [
                            p[0] as i64 + i64::from(d[0]),
                            p[1] as i64 + i64::from(d[1]),
                            p[2] as i64 + i64::from(d[2]),
                        ];
                        if (0..3).any(|a| q[a] < 0 || q[a] >= i64::from(size[a])) {
                            continue;
                        }
                        let q = q.map(|v| v as u32);
                        if water.amount(q) > 0 {
                            let absorbed = water.absorb_heat(q, remaining, size);
                            total = total.saturating_add(absorbed);
                            remaining = remaining.saturating_sub(absorbed);
                        }
                    }
                    total
                });
            }
            let obs = flow_obstacles.as_ref();
            self.heat
                .step_molten(&mut self.world, &self.heat_tuning, self.tick, |p| {
                    self.matter.debris.claimed(p)
                        || obs.is_some_and(|idx| idx.contains_mask(p, obstacles::TAG_ALL))
                        || self.water.amount(p) > 0
                });
        }
        // Recompute `buoyant_rest` after molten quenching/flow and right before
        // granular flow, then refresh again before collapse if granular movement
        // or moisture transfer changed the world or water fields.
        self.refresh_buoyant_rest();
        let carry_wet = self.water.has_wet();
        let obs = flow_obstacles.as_ref();
        let moved_grains = self.granular.step_moist_carrying(
            &mut self.world,
            |p| {
                self.matter.debris.claimed(p)
                    || (obs.is_some_and(|idx| idx.contains_mask(p, obstacles::TAG_BODY))
                        && self.bodies.list.iter().any(|b| {
                            let (lo, hi) = b.bounds();
                            let [qx, qy, qz] = p.map(i64::from);
                            qx >= lo[0]
                                && qx < hi[0]
                                && qy >= lo[1]
                                && qy < hi[1]
                                && qz >= lo[2]
                                && qz < hi[2]
                                && (!(b.resting || b.buoyant_rest)
                                    || b.voxels.iter().any(|&v| b.world_of(v) == (qx, qy, qz)))
                        }))
            },
            |p| self.water.repose_bonus(p),
            self.tick,
            carry_wet,
        );
        let moved_any_grains = !moved_grains.is_empty();
        if carry_wet {
            for (from, to, mat) in moved_grains {
                let from_vacated = !self.world.solid(from[0], from[1], from[2]);
                self.water
                    .transfer_wet(&self.world, from, to, mat, from_vacated, self.size);
            }
        }
        let flow_edits_nonempty = self.world.edits().len() > flow_begin;
        let flow_edits = &self.world.edits()[flow_begin..];
        self.world_changed
            .columns(flow_edits.iter().map(|e| [e.x as i32, e.z as i32]));
        if flow_edits_nonempty || moved_any_grains {
            self.refresh_buoyant_rest();
        }
        completed("material_flow");
        // Everything without support falls (ADR-299): the batch's collapse
        // layer finds what the edits left hanging and digs it out as
        // bodies. The cohesive cells of a body fall on as the body and
        // bake back where it lands (ADR-300); its loose cells crumble
        // into debris pieces at once, or sink under an annihilating
        // weapon. Edits in a live wave's field, or next to a claimed cell,
        // wait for it (ADR-645) — a slow wave would otherwise lose cells to
        // bodies torn off a half-dug crater, or have a claimed cell taken
        // from under it. Cohesive bodies have their own pool; spare
        // particle slots must not decide whether a building can fall.
        // This drain's edits join the backlog below: in one pass when the
        // layer takes the whole backlog this tick, one by one when it waits.
        detail("collapse_admit_begin");
        let fresh: Vec<voxel::world::Edit> = self.world.edits().to_vec();
        let fresh_edits = fresh.len();
        detail("collapse_admit_fresh");
        let mut crumbs: Vec<([u32; 3], u16)> = Vec::new();
        let mut pulv_crumbs: Vec<([u32; 3], u16)> = Vec::new();
        // Regional readiness (analysis 240, C1). The layer used to wait for
        // every wave and claim on the map, and under steady fire it never ran
        // again (3436 blocked ticks in a 3600-tick battle, analysis 237).
        // Now only edits in chunks a live wave's field reaches, or next to a
        // claimed cell, wait; the rest of the map collapses this tick. A
        // body torn off here may still reach into a busy region: its source
        // digs are transfers and drain before any claim, so a claim on one of
        // its cells finds air and is released, and no matter is taken twice
        // (`confirmed_noop_releases_claim_without_duplicating_a_removed_voxel`).
        let chunk = voxel::store::CS as i32;
        let mut wave_boxes: Vec<([i32; 3], [i32; 3])> = self
            .explosion
            .as_ref()
            .filter(|e| e.working())
            .map(|e| e.domain())
            .into_iter()
            .chain(self.battle.domains())
            .map(|(lo, hi)| (lo.map(|v| v - chunk), hi.map(|v| v + chunk)))
            .collect();
        wave_boxes.sort_unstable();
        detail("collapse_admit_waves");
        let claim_chunks: std::collections::BTreeSet<[i32; 3]> = {
            let own: std::collections::BTreeSet<[i32; 3]> = self
                .matter
                .debris
                .claimed_cells()
                .map(|p| p.map(|v| v as i32 / chunk))
                .collect();
            own.iter()
                .flat_map(|c| {
                    (0..27).map(move |k| [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])
                })
                .collect()
        };
        detail("collapse_admit_claims");
        let has_collapse =
            !self.collapse_backlog.is_empty() || !fresh.is_empty() || self.collapse.pending();
        // A body whose source digs have not drained yet still stands in the
        // world; a pass now could tear the same cells off twice. Global, and
        // short: the transfer queue drains whole each flush (ADR-431).
        let awaiting = has_collapse
            && self
                .bodies
                .list
                .iter()
                .any(|b| b.awaiting_removal(&self.world));
        detail("collapse_admit_awaiting");
        // Every edit reaches the layer at once: it learns about the world
        // only from edits it is shown, and a pass over a copy missing some
        // would tear off cells already dug, or hold ones already gone
        // (ADR-421). What waits is the tearing off: a group touching a
        // chunk in a live wave's field, or next to a claimed cell, is left
        // for a later pass (ADR-645).
        let by_wave = std::cell::Cell::new(false);
        let by_claim = std::cell::Cell::new(false);
        let held = |c: [u32; 3]| -> bool {
            let lo = c.map(|v| v as i32 * chunk);
            let in_wave = wave_boxes
                .iter()
                .any(|(blo, bhi)| (0..3).all(|a| lo[a] < bhi[a] && lo[a] + chunk > blo[a]));
            let near_claim = claim_chunks.contains(&c.map(|v| v as i32));
            by_wave.set(by_wave.get() | in_wave);
            by_claim.set(by_claim.get() | (!in_wave && near_claim));
            in_wave || near_claim
        };
        let plate_capacity_gated = self.plate_retry_gate.is_some_and(|gated| {
            fresh.is_empty()
                && !self.world.has_pending_edits()
                && !self.collapse.pending()
                && self.plate_retry_state(battle_mode) == gated
        });
        let mut ready: Vec<voxel::world::Edit> = Vec::new();
        if has_collapse && !awaiting && !plate_capacity_gated {
            // The latest edit of each cell, in cell order: what inserting
            // the drain into the backlog and admitting all of it gives
            // (ADR-681), without a map entry per edit.
            self.plate_retry_gate = None;
            ready = self.collapse_backlog.prepare(&fresh, &mut detail);
        } else if !fresh.is_empty() {
            self.plate_retry_gate = None;
            self.collapse_backlog.extend(&fresh);
        }
        detail("collapse_admit_ready");
        let runs = has_collapse
            && !awaiting
            && !plate_capacity_gated
            && (!ready.is_empty() || self.collapse.pending());
        let queued = ready.len() + self.collapse_backlog.len();
        self.collapse_work = CollapseWork {
            fresh_edits,
            queued,
            blocked_by: u8::from(awaiting) << 2,
            blocked_ticks: if has_collapse && !runs && !plate_capacity_gated {
                self.collapse_work.blocked_ticks.saturating_add(1)
            } else {
                0
            },
            ..CollapseWork::default()
        };
        completed("collapse_admit");
        if runs {
            self.collapse.set_max_body_cells(self.collapse_cap);
            self.collapse_work.submitted = ready.len();
            let collapse_stats = self.collapse.apply_iter_held_policy(
                &mut self.world,
                ready.iter().copied(),
                &mut self.bodies,
                &mut completed,
                &held,
                &|mat| {
                    self.granular.tuning.material(mat).is_none()
                        && !self
                            .heat_tuning
                            .melt_flow
                            .iter()
                            .flatten()
                            .any(|f| f.liquid == mat)
                },
                &|mat| {
                    !self
                        .heat_tuning
                        .melt_flow
                        .iter()
                        .flatten()
                        .any(|f| f.liquid == mat)
                },
            );
            if collapse_stats.held > 0 {
                self.collapse_work.blocked_by |=
                    u8::from(by_wave.get()) | (u8::from(by_claim.get()) << 1);
            }
            if !self.collapse.retained_unanchored().is_empty() {
                self.granular
                    .observe_positions(self.collapse.retained_unanchored(), self.size);
            }
            self.collapse_work.gather_candidates = collapse_stats.gather_candidates;
            self.collapse_work.gather_buffer_peak = collapse_stats.gather_buffer_peak;
            self.collapse_work.frontier_walks = collapse_stats.frontier_walks;
            self.collapse_work.frontier_reuses = collapse_stats.frontier_reuses;
            // Each cell goes by its own matter, not by the body it came
            // off in — else the wave's slicing would decide what crumbles.
            // A body torn off this tick keeps its cohesive cells, rebuilt
            // without the loose ones, which crumble; one of loose cells
            // alone is all crumbs. Bodies already falling pass through.
            //
            // Crumbs become pieces only where the fragment pool has a slot
            // for every one of them (analysis 240, C1). A body whose loose
            // cells would not all fit falls whole instead and bakes where
            // it lands, loose cells and all. Shedding them anyway put the
            // rest back as hanging cells, found again next tick: under
            // steady fire the pool is full of flying ejecta, and the same
            // five thousand cells were torn off and put back every tick,
            // their transfers draining ahead of the claims that hold the
            // pool (ADR-431), so it never freed.
            let mut crumb_room = if battle_mode || self.config.material_energy_j > 0 {
                self.matter.ground_crumb_room() as usize
            } else {
                usize::MAX
            };
            let mats = &self.matter.economy.mats;
            let old_bodies = std::mem::take(&mut self.bodies.list);
            let total_old = old_bodies.len();
            let mut whole = Vec::with_capacity(total_old);
            for (bi, b) in old_bodies.into_iter().enumerate() {
                let remaining_old = total_old - bi - 1;
                if !self.bodies.spawned.contains(&b.id) || b.vy < Fx::ZERO {
                    whole.push(b);
                    continue;
                }
                self.collapsed_cells += b.voxels.len() as u64;
                let mut keep: Vec<([u32; 3], u16)> = Vec::new();
                let mut shed: Vec<([u32; 3], u16)> = Vec::new();
                let mut pulv: Vec<([u32; 3], u16)> = Vec::new();
                for v in &b.voxels {
                    let p = [
                        (b.ox + i64::from(v.x)) as u32,
                        (b.oy + i64::from(v.y)) as u32,
                        (b.oz + i64::from(v.z)) as u32,
                    ];
                    if mats.get(v.mat).is_some_and(|d| !d.loose) {
                        keep.push((p, v.mat));
                    } else if self.matter.canopy_pulverize(v.mat) {
                        pulv.push((p, v.mat));
                    } else {
                        shed.push((p, v.mat));
                    }
                }
                let side = self.matter.fragment_box();
                let shed_pieces = crate::burst::Bursts::pieces_needed(&shed, side);
                if shed_pieces > crumb_room {
                    whole.push(b);
                    continue;
                }
                let keep_islands = split_cohesive_islands(&keep);
                let is_severed_trunk = |comp: &[([u32; 3], u16)]| -> bool {
                    if !self.matter.canopy_pulverize(4)
                        || comp.is_empty()
                        || comp.len() > 384
                        || !comp.iter().all(|&(_, m)| m == 5)
                    {
                        return false;
                    }
                    let (mut min_x, mut max_x) = (u32::MAX, 0u32);
                    let (mut min_z, mut max_z) = (u32::MAX, 0u32);
                    for &(p, _) in comp {
                        min_x = min_x.min(p[0]);
                        max_x = max_x.max(p[0]);
                        min_z = min_z.min(p[2]);
                        max_z = max_z.max(p[2]);
                    }
                    max_x - min_x < 6 && max_z - min_z < 6
                };
                let any_trunk = keep_islands.iter().any(|c| is_severed_trunk(c));
                if shed.is_empty() && pulv.is_empty() && keep_islands.len() <= 1 && !any_trunk {
                    whole.push(b);
                    continue;
                }
                // Pieces, not cells: one piece holds a box of cells.
                // Stripping loose foliage/soil can split `keep` into multiple
                // disconnected cohesive islands (e.g. two touching-crown trunks
                // or severed upper/lower branches). Crumble narrow `Mat 5`
                // timber trunks (up to 3x3x32 tall pines) into tumbling logs
                // when `crumb_room` permits, and keep remaining cohesive
                // islands as separate dynamic bodies so one grounded island
                // never bakes another floating in mid-air.
                let mut retained_islands: Vec<Vec<(u32, u32, u32)>> = Vec::new();
                let mut trunk_crumbs: Vec<([u32; 3], u16)> = Vec::new();
                let mut temp_room = crumb_room - shed_pieces;
                for comp in keep_islands {
                    if is_severed_trunk(&comp) {
                        let need = crate::burst::Bursts::pieces_needed(&comp, side);
                        if need <= temp_room {
                            temp_room -= need;
                            trunk_crumbs.extend(comp);
                            continue;
                        }
                    }
                    retained_islands.push(comp.into_iter().map(|(p, _)| (p[0], p[1], p[2])).collect());
                }
                let mut built_bodies = Vec::new();
                if !retained_islands.is_empty() {
                    let max_slots = self
                        .bodies
                        .max_bodies
                        .saturating_sub(whole.len() + remaining_old)
                        .max(1);
                    if retained_islands.len() > max_slots {
                        let tail: Vec<(u32, u32, u32)> = retained_islands
                            .drain(max_slots - 1..)
                            .flatten()
                            .collect();
                        retained_islands.push(tail);
                    }
                    let mut all_ok = true;
                    for island in &retained_islands {
                        if let Some(body) = voxel::bodies::Body::from_world_cells(&self.world, island)
                        {
                            built_bodies.push(body);
                        } else {
                            all_ok = false;
                            break;
                        }
                    }
                    if !all_ok {
                        whole.push(b);
                        continue;
                    }
                }
                crumb_room = temp_room;
                crumbs.append(&mut shed);
                crumbs.append(&mut trunk_crumbs);
                pulv_crumbs.append(&mut pulv);
                for (idx, mut rest) in built_bodies.into_iter().enumerate() {
                    rest.id = if idx == 0 {
                        b.id
                    } else {
                        self.bodies.alloc_id()
                    };
                    whole.push(rest);
                }
            }
            self.bodies.list = whole;
            self.bodies.spawned.clear();
            completed("collapse_crumble");
            if let Some(layout) = &self.layout {
                let before = self.bodies.list.len();
                // Plates in a waiting region are checked once it is free;
                // the edits that would look at them wait in the backlog,
                // and showing them to the layer again is idempotent: it
                // keeps the latest edit per cell.
                let cs = voxel::store::CS as u32;
                let waiting = |e: &voxel::world::Edit| held([e.x / cs, e.y / cs, e.z / cs]);
                // Which edits wait is asked once per edit, not once per
                // roof the plate check walks; a byte each, not a copy.
                let waits: Vec<bool> = ready.iter().map(waiting).collect();
                let watch = plate::Watch::of(layout);
                for (e, _) in ready
                    .iter()
                    .zip(&waits)
                    .filter(|(e, w)| **w && watch.watches(e))
                {
                    self.collapse_backlog.insert(*e);
                }
                let mut deferred_plate = Vec::new();
                let side = self.matter.fragment_box();
                let pulv_mask = self.matter.canopy_pulverize_mask;
                let battle_ref = &self.battle;
                let material_energy_j = self.config.material_energy_j;
                plate::fracture_iter_budgeted_lazy(
                    layout,
                    &mut self.world,
                    &mut self.bodies,
                    ready
                        .iter()
                        .zip(&waits)
                        .filter(|(_, w)| !**w)
                        .map(|(e, _)| *e),
                    &mut crumbs,
                    &mut crumb_room,
                    &mut self.matter,
                    |matter_ref, world_ref, _bodies_ref| {
                        if battle_mode || material_energy_j > 0 {
                            let autonomous_weathering = battle_mode
                                && battle_ref.autonomous
                                && matter_ref.tuning.max_resting_fragments
                                    >= battle_ref.tuning.autonomous_pool_caps[2].min(
                                        u32::MAX.saturating_sub(matter_ref.tuning.max_fragments),
                                    );
                            let rebake_allowance = battle_mode.then_some(matter::RebakeAllowance {
                                resting_threshold: battle_ref.tuning.rebake_resting_threshold
                                    as usize,
                                batch_hysteresis: battle_ref.tuning.rebake_batch_hysteresis
                                    as usize,
                                cell_budget: battle_ref.tuning.rebake_cells_per_tick,
                                materials: &battle_ref.tuning.rebake_materials,
                            });
                            // Treat water, idle units, and bodies over settled rubble as
                            // temporary blockers (not permanent) so a failed plate keeps its
                            // trigger deferred in `collapse_backlog` and fractures as soon as
                            // they clear and capacity opens up.
                            matter_ref.max_admissible_ground_crumb_room(
                                world_ref,
                                autonomous_weathering,
                                rebake_allowance,
                                || |_| false,
                            )
                        } else {
                            // Annihilation / pressure-only mode sends crushed supports
                            // directly to the sink with unlimited `crumb_room`.
                            usize::MAX
                        }
                    },
                    side,
                    pulv_mask,
                    &mut deferred_plate,
                    |matter_ref, mat| {
                        matter_ref
                            .economy
                            .mats
                            .get(mat)
                            .map(|m| (m.strength, m.density, m.bend_span))
                    },
                );
                let backlog_before_plate = self.collapse_backlog.len();
                let had_deferred_plate = !deferred_plate.is_empty();
                for e in deferred_plate {
                    self.collapse_backlog.insert(e);
                }
                if had_deferred_plate
                    && backlog_before_plate == 0
                    && !self.collapse.pending()
                    && self.collapse.retained_unanchored().is_empty()
                    && !self.world.has_pending_edits()
                {
                    let mut state = self.plate_retry_state(battle_mode);
                    state.crumb_room = crumb_room;
                    self.plate_retry_gate = Some(state);
                } else {
                    self.plate_retry_gate = None;
                }
                self.collapsed_cells += self.bodies.list[before..]
                    .iter()
                    .map(|b| b.voxels.len() as u64)
                    .sum::<u64>();
                self.bodies.spawned.clear();
            }
        }
        completed("collapse_plate");
        if self.matter.canopy_pulverize_mask != 0 && !crumbs.is_empty() {
            let mut keep_crumbs = Vec::with_capacity(crumbs.len());
            for item in crumbs {
                if self.matter.canopy_pulverize(item.1) {
                    pulv_crumbs.push(item);
                } else {
                    keep_crumbs.push(item);
                }
            }
            crumbs = keep_crumbs;
        }
        if !pulv_crumbs.is_empty() {
            self.matter.pulverize_cells(&pulv_crumbs);
            self.removed += pulv_crumbs.len();
            for &(_, mat) in &pulv_crumbs {
                if let Some(n) = self.removed_materials.get_mut(usize::from(mat)) {
                    *n += 1;
                }
            }
        }
        if !crumbs.is_empty() {
            // Crumbled cells — the layer's loose ones and the supports a
            // tearing plate crushed (ADR-439) — are removed matter now
            // held by pieces, or sunk; their digs are nobody's and not
            // counted below.
            let transfers_before = self.world.transfers_queued();
            let returned = if battle_mode || self.config.material_energy_j > 0 {
                self.matter.collapse(&mut self.world, &crumbs).1
            } else {
                self.matter.annihilate_cells(&crumbs);
                0
            };
            self.removed += crumbs.len().saturating_sub(returned);
            for (_, mat) in &crumbs {
                if let Some(n) = self.removed_materials.get_mut(usize::from(*mat)) {
                    *n += 1;
                }
            }
            if returned > 0 {
                for tr in self.world.transfers().skip(transfers_before) {
                    if tr.mat != voxel::store::AIR {
                        if let Some(n) = self.removed_materials.get_mut(usize::from(tr.mat)) {
                            *n = n.saturating_sub(1);
                        }
                    }
                }
            }
        }
        completed("collapse");
        detail("debris_begin");
        // Whole bodies fall a voxel at a time and bake back where they
        // land, through the edit queue like everything else.
        let contact_begin = self.world.edits().len();
        let carry_impact_wet = self.water.has_wet();
        let pushed_grains = self.granular.impact_carrying(
            &mut self.world,
            &self.bodies,
            &self.matter.economy.mats,
            self.tick,
            |p| self.matter.debris.claimed(p),
            carry_impact_wet,
        );
        if carry_impact_wet {
            for (from, to, mat) in pushed_grains {
                let from_vacated = !self.world.solid(from[0], from[1], from[2]);
                self.water
                    .transfer_wet(&self.world, from, to, mat, from_vacated, self.size);
            }
            self.granular
                .observe_positions(&self.water.wet_changed, self.size);
        }
        self.world_changed.columns(
            self.world.edits()[contact_begin..]
                .iter()
                .map(|e| [e.x as i32, e.z as i32]),
        );
        if self.world.edits().len() > contact_begin {
            self.plate_retry_gate = None;
            self.collapse_backlog
                .extend(&self.world.edits()[contact_begin..]);
        }
        let water = &self.water;
        let materials = &self.matter.economy.mats;
        let mut slope_checks = self.granular.tuning.slope.checks_per_tick;
        let slopes = self
            .bodies
            .list
            .iter()
            .any(|b| self.granular.slope_candidate(b))
            && self.bodies.list.len() + self.units.len() + self.matter.debris.fragments.len() + 1
                <= slope_checks as usize / (8 * self.granular.tuning.slope.reach as usize);
        let mut occupied: Vec<_> = if slopes {
            self.bodies
                .list
                .iter()
                .map(|b| {
                    let (lo, hi) = b.bounds();
                    (b.id, lo, hi)
                })
                .collect()
        } else {
            Vec::new()
        };
        if !occupied.is_empty() {
            occupied.extend(
                self.units
                    .iter()
                    .chain(physical_gun.then_some(&self.gun))
                    .filter(|u| u.status.alive)
                    .enumerate()
                    .map(|(i, u)| {
                        let (lo, hi) = u.bounds();
                        (
                            u64::MAX - i as u64,
                            lo.map(i64::from),
                            hi.map(|v| i64::from(v) + 1),
                        )
                    }),
            );
            occupied.extend(
                self.matter
                    .debris
                    .fragments
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let (lo, hi) = f.bounds();
                        (
                            u64::MAX - self.units.len() as u64 - 2 - i as u64,
                            lo.map(|v| v.raw() >> 32),
                            hi.map(|v| (v.raw() >> 32) + 1),
                        )
                    }),
            );
        }
        // Reserve enough of the shared budget for one grounded candidate.
        // Otherwise small bodies processed first can indefinitely defer a
        // large one, leaving it suspended at first contact. Rotate priority
        // by simulation tick, without exceeding the existing phase limit.
        let candidates: Vec<_> = if slopes {
            self.bodies
                .list
                .iter()
                .filter(|b| self.granular.slope_candidate(b) && !b.can_fall(&self.world))
                .filter_map(|b| {
                    let cost = self.granular.slope_query_budget(b, occupied.len());
                    (cost <= slope_checks).then_some((b.id, cost))
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut priority = if candidates.is_empty() {
            None
        } else {
            Some(candidates[self.tick as usize % candidates.len()])
        };
        let prev_body_boxes: Vec<(u64, [i64; 3], [i64; 3], i32)> = self
            .bodies
            .list
            .iter()
            .filter(|b| !b.fresh)
            .map(|b| {
                let (lo, hi) = b.bounds();
                (b.id, lo, hi, b.tilt_angle)
            })
            .collect();
        let granular = &mut self.granular;
        let earlier = self.world.edits().len();
        self.bodies.step_contact(
            &mut self.world,
            |b, w| water.support_body(b, w, materials),
            |b, w| {
                if let Some((id, reserved)) = priority {
                    if id != b.id
                        && granular.slope_candidate(b)
                        && granular
                            .slope_query_budget(b, occupied.len())
                            .saturating_add(reserved)
                            > slope_checks
                    {
                        return true;
                    }
                    if id == b.id {
                        priority = None;
                    }
                }
                let held = slopes && granular.slide_body(b, w, &mut slope_checks, &occupied);
                if let Some((_, lo, hi)) = occupied.iter_mut().find(|(id, _, _)| *id == b.id) {
                    (*lo, *hi) = b.bounds();
                }
                held
            },
        );
        detail("debris_body_motion");
        // Collapse and landing produce transfers after the main drain.
        // Complete them this tick, preserving its deltas (ADR-684): a
        // detached body must not leave a second copy standing in the world.
        self.world.flush_transfers();
        detail("debris_body_transfers");
        let transfers = &self.world.edits()[earlier..];
        self.world_changed
            .columns(transfers.iter().map(|e| [e.x as i32, e.z as i32]));
        if !transfers.is_empty() {
            self.plate_retry_gate = None;
            self.collapse_backlog.extend(transfers);
        }
        self.granular
            .observe(&self.world.edits()[contact_begin..], self.size);
        if !prev_body_boxes.is_empty() {
            let mut vacated = Vec::new();
            let [nx, ny, nz] = self.size;
            for (id, lo, hi, prev_tilt) in prev_body_boxes {
                let moved = match self.bodies.list.iter().find(|b| b.id == id) {
                    Some(b) => b.bounds() != (lo, hi) || b.tilt_angle != prev_tilt,
                    None => true,
                };
                if !moved {
                    continue;
                }
                let x0 = lo[0].max(0) as u32;
                let x1 = hi[0].clamp(0, i64::from(nx)) as u32;
                let y0 = lo[1].max(0) as u32;
                let y1 = (hi[1] + 1).clamp(0, i64::from(ny)) as u32;
                let z0 = lo[2].max(0) as u32;
                let z1 = hi[2].clamp(0, i64::from(nz)) as u32;
                if x0 >= x1 || y0 >= y1 || z0 >= z1 {
                    continue;
                }
                for z in (z0..z1).step_by(8).chain(std::iter::once(z1 - 1)) {
                    for y in (y0..y1).step_by(8).chain(std::iter::once(y1 - 1)) {
                        for x in (x0..x1).step_by(8).chain(std::iter::once(x1 - 1)) {
                            vacated.push([x, y, z]);
                        }
                    }
                }
            }
            if !vacated.is_empty() {
                self.granular.observe_positions(&vacated, self.size);
            }
        }
        detail("debris_bodies");
        if !self.water.is_empty() {
            self.water.observe(self.world.edits(), self.size);
            let mut obstacles: Vec<_> = self
                .bodies
                .list
                .iter()
                .filter(|b| !b.fresh)
                .map(|b| water::Obstacle {
                    min: [b.ox, b.oy, b.oz],
                    max: [
                        b.ox + i64::from(b.sx),
                        b.oy + i64::from(b.height()),
                        b.oz + i64::from(b.sz),
                    ],
                })
                .collect();
            obstacles.extend(
                self.units
                    .iter()
                    .chain(physical_gun.then_some(&self.gun))
                    .filter(|u| u.status.alive)
                    .map(|u| {
                        let (lo, hi) = u.bounds();
                        water::Obstacle {
                            min: lo.map(i64::from),
                            max: hi.map(|v| i64::from(v) + 1),
                        }
                    }),
            );
            let obstacles_index = obstacles::Index::new(obstacles);
            self.water
                .step_indexed(&self.world, obstacles_index.boxes(), &obstacles_index);
            let erosion_begin = self.world.edits().len();
            self.granular
                .erode(&mut self.world, &mut self.water, self.tick, |p| {
                    self.matter.debris.claimed(p) || obstacles_index.contains(p)
                });
            let erosion_edits = &self.world.edits()[erosion_begin..];
            self.world_changed
                .columns(erosion_edits.iter().map(|e| [e.x as i32, e.z as i32]));
            if !erosion_edits.is_empty() {
                self.plate_retry_gate = None;
                self.collapse_backlog.extend(erosion_edits);
            }
            self.water.observe(erosion_edits, self.size);
            self.granular.observe(erosion_edits, self.size);
            self.granular
                .observe_positions(&self.water.wet_changed, self.size);
        }
        completed("water_flow");
        self.matter.step_unit_sections(&mut self.units);
        detail("debris_sections");
        let size = self.size;
        let Self {
            matter,
            world,
            config,
            tick,
            navigation,
            water,
            heat,
            heat_tuning,
            debris_env_tracker,
            units,
            gun,
            ..
        } = self;
        // Live hulls catch falling pieces (ADR-293) and bulldoze the ones
        // they drive into (ADR-294); the dead lie as debris.
        let live: Vec<(UnitVoxels, &[Fx; 3])> = units
            .iter()
            .zip(&before)
            .enumerate()
            .filter_map(|(i, (u, was))| {
                u.status
                    .alive
                    .then(|| (UnitVoxels::of_slot(Some(i as u32), u), was))
            })
            .chain(
                (physical_gun && gun.status.alive)
                    .then(|| (UnitVoxels::of_slot(Some(u32::MAX), &*gun), &gun_before)),
            )
            .collect();
        let hulls: Vec<crate::burst::Hull> =
            live.iter().map(|(v, was)| v.hull(Some(was))).collect();
        detail("debris_hulls");
        matter.debris.sync_settled_index(matter.tuning.pile_cell);
        debris_env_tracker.observe_units_and_world(
            units,
            physical_gun.then_some(&*gun),
            &hulls,
            world,
            &mut matter.debris,
        );
        let mut active_heat_mask = 0u64;
        let mut wide_active_heat: Vec<u16> = Vec::new();
        for d in matter.economy.mats.definitions() {
            if d.id != 0 && (d.kindling > 0 || d.melt > 0) {
                if d.id < 64 {
                    active_heat_mask |= 1u64 << d.id;
                } else {
                    wide_active_heat.push(d.id);
                }
            }
        }
        for f in heat_tuning.melt_flow.iter().flatten() {
            if f.liquid != 0 {
                if f.liquid < 64 {
                    active_heat_mask |= 1u64 << f.liquid;
                } else if !wide_active_heat.contains(&f.liquid) {
                    wide_active_heat.push(f.liquid);
                }
            }
        }
        wide_active_heat.sort_unstable();
        matter.flush_observed_interacting(
            world,
            battle_mode || config.material_energy_j > 0,
            config.gravity,
            u64::from(*tick),
            &hulls,
            &navigation.fell.materials,
            detail,
            &|_, event| physics_detail(1, event),
            |lo, hi, energy| {
                if water.is_empty() {
                    0
                } else if energy == 0 {
                    u32::from(water.has_water_in_box(lo, hi))
                } else if water.amount(lo) > 0 {
                    water.absorb_heat(lo, energy, size)
                } else {
                    0
                }
            },
            |p, share| {
                let m = world.material(p[0], p[1], p[2]);
                let accepts = if m < 64 {
                    (active_heat_mask & (1u64 << m)) != 0
                } else {
                    wide_active_heat.binary_search(&m).is_ok()
                };
                if accepts {
                    heat.add(world, p, share);
                }
            },
        );
        // Merge settled full-voxel molten droplets into cellular world melt
        // while conserving exact matter in `Ledger`, rejecting live/dead units,
        // tilted `Bodies`, wave domains, pending fills, and active reclaim pieces.
        if self.matter.debris.has_molten() && self.heat_tuning.melt_moves_per_tick > 0 {
            let (melt_obstacles, pending_fills, reclaim_busy) = self.world_deposit_blockers();
            let melt_begin = self.world.edits().len();
            let merged_melt = self.matter.debris.drain_settled_world_melt(
                &mut self.world,
                &mut self.matter.economy,
                &self.matter.tuning,
                &self.heat_tuning,
                &reclaim_busy,
                |p| {
                    self.water.amount(p) > 0
                        || pending_fills.contains(&p)
                        || melt_obstacles.contains(p)
                },
            );
            let melt_edits = &self.world.edits()[melt_begin..];
            if !melt_edits.is_empty() {
                self.world_changed
                    .columns(melt_edits.iter().map(|e| [e.x as i32, e.z as i32]));
            if !melt_edits.is_empty() {
                self.plate_retry_gate = None;
                self.collapse_backlog.extend(melt_edits);
            }
                self.water.observe(melt_edits, self.size);
                self.granular.observe(melt_edits, self.size);
            }
            for (p, _, energy) in merged_melt {
                // Clear any stale `HeatCell` or `surface_work` entry on the
                // confirmed deposit cell before recording fresh molten heat.
                self.heat.forget(p);
                if !self.surface_work.is_empty() {
                    self.surface_work
                        .remove(&[p[0] as i32, p[1] as i32, p[2] as i32]);
                }
                self.heat.add(&self.world, p, energy);
                self.heat.mark_molten(p);
            }
        }
        if battle_mode && self.battle.tuning.rebake_cells_per_tick > 0 {
            self.rebake_settled_natural_debris_hysteresis(
                self.battle.tuning.rebake_resting_threshold as usize,
                self.battle.tuning.rebake_batch_hysteresis as usize,
                self.battle.tuning.rebake_cells_per_tick,
            );
        }
        if battle_mode && self.battle.autonomous {
            let reclaim_busy = self.collect_reclaim_busy();
            self.matter.debris.drain_settled_autonomous_overflow(
                &mut self.matter.economy,
                &self.matter.tuning,
                self.battle.tuning.autonomous_pool_caps,
                &reclaim_busy,
            );
        }
        completed("debris");
        if !self.surface_work.is_empty() {
            for e in self.world.edits() {
                if e.mat == 0 {
                    self.surface_work
                        .remove(&[e.x as i32, e.y as i32, e.z as i32]);
                }
            }
        }
        // What left the world for good this tick: a cell dug and put back
        // within one drain (ADR-299) was not removed, and nobody's digs —
        // the collapse layer's — are counted where they crumble (ADR-300)
        // or not at all when the body bakes back.
        // Each cell's last say decides: a dig marks it removed with what it
        // held, a confirmed fill clears the mark (zero), and a dig that removed
        // nobody's matter says nothing. In drain order, the last
        // entry of each cell is that say.
        let mut says: Vec<([u32; 3], u16)> = Vec::new();
        for &(e, previous) in self.world.completed() {
            let p = [e.x, e.y, e.z];
            if e.mat == 0 {
                if previous != 0
                    && e.by != voxel::world::NOBODY
                    && e.expected_material().is_none_or(|x| x == previous)
                {
                    says.push((p, previous));
                }
            } else if previous != e.mat && e.expected_material().is_none_or(|x| x == previous) {
                says.push((p, 0));
            }
        }
        for i in last_per_cell(&says, |s| s.0) {
            let mat = says[i].1;
            if mat == 0 {
                continue;
            }
            self.removed += 1;
            if let Some(n) = self.removed_materials.get_mut(mat as usize) {
                *n += 1;
            }
        }
        // Every death of the tick is in: a dead digger's tank breaches
        // (ADR-674).
        self.breach_dead_tanks();
        self.commander_matter_phase();
        self.economic_ai_phase();
        self.order_plan_phase();
        self.construction_phase();
        // Production pays, and finished units join the roster last of all:
        // no phase of the tick sees a half-grown roster (ADR-675).
        self.production_phase();
        self.debris_env_tracker.last_world_sig = Some(DebrisEnvTracker::world_sig(&self.world));
        self.tick += 1;
        self.world
            .refresh_dirty_floor_tiles(self.navigation.fell.materials);
        completed("accounting");
    }

    fn plate_retry_state(&self, battle_mode: bool) -> PlateRetryGate {
        let crumb_room = if battle_mode || self.config.material_energy_j > 0 {
            self.matter.ground_crumb_room() as usize
        } else {
            usize::MAX
        };
        let resting_bodies = self
            .bodies
            .list
            .iter()
            .filter(|b| {
                b.resting
                    && !b.awaiting_removal(&self.world)
                    && !b.can_fall_after_pending_digs(&self.world)
            })
            .count();
        let resting_fragments = self
            .matter
            .debris
            .fragments
            .iter()
            .filter(|f| f.resting)
            .count();
        let mut rebake_materials_hash = 0xcbf2_9ce4_8422_2325u64;
        for &m in &self.battle.tuning.rebake_materials {
            rebake_materials_hash ^= u64::from(m);
            rebake_materials_hash = rebake_materials_hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        PlateRetryGate {
            crumb_room,
            bodies_free: self.bodies.max_bodies.saturating_sub(self.bodies.list.len()),
            usable_body_cap: self.bodies.max_bodies.saturating_sub(resting_bodies),
            fragments_len: self.matter.debris.fragments.len(),
            resting_fragments,
            max_fragments: self.matter.tuning.max_fragments,
            max_flying: self.matter.tuning.max_flying,
            max_resting: self.matter.tuning.max_resting_fragments,
            hull_reserve: self.matter.non_pulverizing_hull_reserve(),
            autonomous_resting_cap: self.battle.tuning.autonomous_pool_caps[2],
            rebake_resting_threshold: self.battle.tuning.rebake_resting_threshold,
            rebake_batch_hysteresis: self.battle.tuning.rebake_batch_hysteresis,
            rebake_cells_per_tick: self.battle.tuning.rebake_cells_per_tick,
            rebake_materials_hash,
            canopy_pulverize_mask: self.matter.canopy_pulverize_mask,
            fragment_side: self.matter.fragment_box(),
            autonomous: self.battle.autonomous,
            battle_mode,
            backlog_len: self.collapse_backlog.len(),
        }
    }

    fn refresh_buoyant_rest(&mut self) {
        if self.bodies.list.is_empty() {
            return;
        }
        for b in &mut self.bodies.list {
            b.buoyant_rest = !b.fresh
                && !b.resting
                && !b.awaiting_removal(&self.world)
                && self.water.body_is_buoyant_stationary(
                    b,
                    &self.world,
                    &self.matter.economy.mats,
                );
        }
    }

    fn world_deposit_blockers(
        &self,
    ) -> (
        obstacles::Index,
        std::collections::BTreeSet<[u32; 3]>,
        std::collections::BTreeSet<u64>,
    ) {
        let physical_gun = self.physical_gun();
        let mut boxes: Vec<water::Obstacle> = self
            .bodies
            .list
            .iter()
            .filter(|b| !b.voxels.is_empty())
            .map(|b| {
                if b.tilt_axis == 0 || b.tilt_angle == 0 {
                    let (min, max) = b.bounds();
                    water::Obstacle { min, max }
                } else {
                    let (mut min, mut max) = ([i64::MAX; 3], [i64::MIN; 3]);
                    for &cx in &[0u16, b.sx.saturating_sub(1)] {
                        for &cy in &[0u16, b.height().saturating_sub(1)] {
                            for &cz in &[0u16, b.sz.saturating_sub(1)] {
                                let (wx, wy, wz) = b.world_of(voxel::bodies::BodyVoxel {
                                    x: cx,
                                    y: cy,
                                    z: cz,
                                    mat: 1,
                                });
                                min[0] = min[0].min(wx - 1);
                                min[1] = min[1].min(wy - 1);
                                min[2] = min[2].min(wz - 1);
                                max[0] = max[0].max(wx + 2);
                                max[1] = max[1].max(wy + 2);
                                max[2] = max[2].max(wz + 2);
                            }
                        }
                    }
                    water::Obstacle { min, max }
                }
            })
            .collect();
        let mut pending_fills = std::collections::BTreeSet::new();
        self.world.collect_pending_fills(&mut pending_fills);
        boxes.extend(
            self.units
                .iter()
                .chain(physical_gun.then_some(&self.gun))
                .map(|u| {
                    let (lo, hi) = u.bounds();
                    water::Obstacle {
                        min: lo.map(i64::from),
                        max: hi.map(|v| i64::from(v) + 1),
                    }
                }),
        );
        boxes.extend(
            self.explosion
                .as_ref()
                .filter(|e| e.working())
                .map(|e| e.domain())
                .into_iter()
                .chain(self.battle.domains())
                .map(|(lo, hi)| water::Obstacle {
                    min: lo.map(i64::from),
                    max: hi.map(i64::from),
                }),
        );
        let reclaim_busy = self.collect_reclaim_busy();
        (obstacles::Index::new(boxes), pending_fills, reclaim_busy)
    }

    fn collect_reclaim_busy(&self) -> std::collections::BTreeSet<u64> {
        let mut reclaim_busy = std::collections::BTreeSet::new();
        if let Some(reclaim) = self.mining.as_ref().and_then(|m| m.reclaim()) {
            reclaim.collect_active_pieces(&mut reclaim_busy);
        }
        if let Some(layout) = self.layout.as_ref().filter(|l| l.laboratory) {
            for d in &layout.lab_devices {
                if let Some(id) = d.collector.as_ref().and_then(|c| c.target) {
                    reclaim_busy.insert(id);
                }
            }
        }
        reclaim_busy
    }

    #[inline]
    pub(crate) fn sync_ground_admission(&mut self) {
        self.matter.sync_ground_admission(
            self.battle.tuning.hull_piece_reserve,
            self.battle.tuning.ground_waits_for_pool,
        );
        if self.battle_mode()
            && self.battle.autonomous
            && self.battle.phase != battle::Phase::Setup
        {
            self.matter
                .set_canopy_pulverize_materials(&self.battle.tuning.canopy_pulverize_materials);
        } else {
            self.matter.set_canopy_pulverize_materials(&[]);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn rebake_settled_natural_debris(
        &mut self,
        resting_threshold: usize,
        cell_budget: usize,
    ) -> usize {
        self.rebake_settled_natural_debris_hysteresis(resting_threshold, 0, cell_budget)
    }

    pub(crate) fn rebake_settled_natural_debris_hysteresis(
        &mut self,
        resting_threshold: usize,
        batch_hysteresis: usize,
        cell_budget: usize,
    ) -> usize {
        if self.matter.debris.fragments.is_empty() {
            self.matter.debris.rebake_cursor_id = None;
            return 0;
        }
        let min_parked = resting_threshold.saturating_add(batch_hysteresis.max(1));
        if cell_budget == 0
            || self.battle.tuning.rebake_materials.is_empty()
            || self.matter.debris.fragments.len() < min_parked
        {
            return 0;
        }
        let pools = self.matter.debris.fragment_pools(&self.matter.tuning);
        if pools.parked < min_parked {
            return 0;
        }
        let (obstacles, pending_fills, reclaim_busy) = self.world_deposit_blockers();
        let allowed = &self.battle.tuning.rebake_materials;
        let rebake_begin = self.world.edits().len();
        let edits = self.matter.debris.drain_settled_natural_rebake(
            &mut self.world,
            &mut self.matter.economy,
            &self.matter.tuning,
            resting_threshold,
            batch_hysteresis,
            cell_budget,
            allowed,
            &reclaim_busy,
            |p| self.water.amount(p) > 0 || pending_fills.contains(&p) || obstacles.contains(p),
        );
        if edits.is_empty() {
            return 0;
        }
        let rebake_edits = &self.world.edits()[rebake_begin..];
        if !rebake_edits.is_empty() {
            self.world_changed
                .columns(rebake_edits.iter().map(|e| [e.x as i32, e.z as i32]));
            if !rebake_edits.is_empty() {
                self.plate_retry_gate = None;
                self.collapse_backlog.extend(rebake_edits);
            }
            self.water.observe(rebake_edits, self.size);
            self.granular.observe(rebake_edits, self.size);
        }
        for &(p, _) in &edits {
            self.heat.forget(p);
            if !self.surface_work.is_empty() {
                self.surface_work
                    .remove(&[p[0] as i32, p[1] as i32, p[2] as i32]);
            }
        }
        edits.len()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct UnitHullSig {
    kind: RangeUnitKind,
    pos: [Fx; 3],
    head: i32,
    half: [Fx; 2],
    height: Fx,
    revision: u64,
    geom_fp: u64,
    pose_hash: u64,
    turret_delta: i32,
    turret_pitch: i32,
    removed_len: usize,
    seg_removed_len: usize,
    skoba_form: u8,
}

#[derive(Clone, Copy)]
struct UnitHullExtent {
    min_xz: [Fx; 2],
    max_xz: [Fx; 2],
    pos_y: Fx,
    height: Fx,
}

impl UnitHullExtent {
    #[inline]
    fn padded_box(self) -> ([Fx; 3], [Fx; 3]) {
        (
            [
                self.min_xz[0].sub(Fx::ONE),
                self.pos_y.sub(Fx::ONE),
                self.min_xz[1].sub(Fx::ONE),
            ],
            [
                self.max_xz[0].add(Fx::ONE),
                self.pos_y.add(self.height).add(Fx::from_int(2)),
                self.max_xz[1].add(Fx::ONE),
            ],
        )
    }
}

#[derive(Default)]
struct DebrisEnvTracker {
    initialized: bool,
    last_world_sig: Option<(u64, u64)>,
    unit_sigs: BTreeMap<usize, (UnitHullSig, UnitHullExtent)>,
}

impl DebrisEnvTracker {
    fn mix_frame(h: &mut u64, f: &crate::damage::Frame) {
        let mut m = |v: u64| *h = h.wrapping_mul(0x100000001b3).wrapping_add(v);
        for v in [
            f.base.x, f.base.y, f.base.z, f.x.x, f.x.y, f.x.z, f.y.x, f.y.y, f.y.z, f.z.x, f.z.y,
            f.z.z, f.scale, f.centre[0], f.centre[1], f.centre[2],
        ] {
            m(v.raw() as u64);
        }
    }

    fn sig_of(u: &RangeUnit, hull: &crate::burst::Hull<'_>) -> (UnitHullSig, UnitHullExtent) {
        let mut h = 0xcbf29ce484222325u64;
        Self::mix_frame(&mut h, &u.pose);
        for sf in &u.seg_frames {
            Self::mix_frame(&mut h, sf);
        }
        for &gone in &u.seg_gone {
            h = h.wrapping_mul(0x100000001b3).wrapping_add(u64::from(gone));
        }
        let (min_xz, max_xz) = hull.footprint_box();
        (
            UnitHullSig {
                kind: u.kind,
                pos: hull.pos,
                head: hull.head,
                half: hull.half,
                height: hull.height,
                revision: u.revision,
                geom_fp: u.cache_geometry_fingerprint(),
                pose_hash: h,
                turret_delta: u.turret_delta,
                turret_pitch: u.turret_pitch,
                removed_len: u.removed.len(),
                seg_removed_len: u.seg_removed.len(),
                skoba_form: u.skoba_form,
            },
            UnitHullExtent {
                min_xz,
                max_xz,
                pos_y: hull.pos[1],
                height: hull.height,
            },
        )
    }

    #[inline]
    fn world_sig(world: &voxel::World) -> (u64, u64) {
        (world.mutation_epoch(), world.flush_epoch())
    }

    fn observe_units_and_world(
        &mut self,
        units: &[RangeUnit],
        gun: Option<&RangeUnit>,
        hulls: &[crate::burst::Hull<'_>],
        world: &voxel::World,
        debris: &mut crate::burst::Bursts,
    ) {
        let mut next_sigs = BTreeMap::new();
        let mut hull_idx = 0usize;

        for (slot, u) in units.iter().enumerate() {
            if !u.status.alive {
                continue;
            }
            let h = &hulls[hull_idx];
            hull_idx += 1;
            let (sig, ext) = Self::sig_of(u, h);
            if self.initialized {
                match self.unit_sigs.remove(&slot) {
                    Some((old_sig, old_ext)) => {
                        if old_sig != sig {
                            let (lo0, hi0) = old_ext.padded_box();
                            let (lo1, hi1) = ext.padded_box();
                            debris.notify_hull_dirty_box(lo0, hi0);
                            debris.notify_hull_dirty_box(lo1, hi1);
                        }
                    }
                    None => {
                        let (lo1, hi1) = ext.padded_box();
                        debris.notify_hull_dirty_box(lo1, hi1);
                    }
                }
            }
            next_sigs.insert(slot, (sig, ext));
        }

        if let Some(g) = gun.filter(|g| g.status.alive) {
            let slot = usize::MAX;
            let h = &hulls[hull_idx];
            let (sig, ext) = Self::sig_of(g, h);
            if self.initialized {
                match self.unit_sigs.remove(&slot) {
                    Some((old_sig, old_ext)) => {
                        if old_sig != sig {
                            let (lo0, hi0) = old_ext.padded_box();
                            let (lo1, hi1) = ext.padded_box();
                            debris.notify_hull_dirty_box(lo0, hi0);
                            debris.notify_hull_dirty_box(lo1, hi1);
                        }
                    }
                    None => {
                        let (lo1, hi1) = ext.padded_box();
                        debris.notify_hull_dirty_box(lo1, hi1);
                    }
                }
            }
            next_sigs.insert(slot, (sig, ext));
        }

        if self.initialized {
            // Any unit remaining in `self.unit_sigs` died since last tick!
            for (_, (_, old_ext)) in std::mem::take(&mut self.unit_sigs) {
                let (lo0, hi0) = old_ext.padded_box();
                debris.notify_hull_dirty_box(lo0, hi0);
            }
        }

        self.unit_sigs = next_sigs;
        self.initialized = true;
        debris.begin_trusted_step_env(world.edits());
    }
}

impl Explosion {
    fn save_contacts(&self, b: &mut fx::blob::Blob) {
        b.bool(self.point_contacts);
        b.usize(self.body_cursor);
    }
    fn load_contacts(
        &mut self,
        s: &mut fx::blob::Scan,
        units: &[RangeUnit],
        defer: bool,
    ) -> Option<()> {
        self.point_contacts = s.bool();
        self.body_cursor = s.usize();
        if !s.ok() {
            return None;
        }
        if defer {
            return Some(());
        }
        self.validate_contacts(units)
    }
    fn validate_contacts(&self, units: &[RangeUnit]) -> Option<()> {
        let units = &units[..self.roster(units.len())];
        self.validate_contact_cursor(
            self.pending.front(),
            self.contact_cursor,
            self.body_cursor,
            units,
        )
    }
    fn validate_contact_cursor(
        &self,
        hit: Option<&phys::blast::Hit>,
        contact: usize,
        body: usize,
        units: &[RangeUnit],
    ) -> Option<()> {
        if contact >= (self.cell as usize).pow(3) * (units.len() + 1) {
            return None;
        }
        if body == 0 {
            return Some(());
        }
        let actor = contact % (units.len() + 1);
        if self.point_contacts || contact >= units.len() {
            return None;
        }
        let unit = units.get(actor)?;
        let hit = hit?;
        let low = [0, 1, 2].map(|a| self.origin[a] + hit.cell[a] * self.cell);
        let query = HitFrames::new(
            unit,
            self.poses[actor],
            &self.seg_poses[actor],
            self.turret_deltas[actor],
            self.turret_pitches[actor],
        );
        let mut cells = Vec::new();
        query.wave_cells(
            unit,
            &self.poses[actor],
            &self.seg_poses[actor],
            low,
            self.cell,
            &mut cells,
        );
        (body < cells.len()).then_some(())
    }
    fn save(&self, b: &mut fx::blob::Blob) {
        for v in self.at {
            b.i32(v);
        }
        for v in self.origin {
            b.i32(v);
        }
        b.i32(self.cell);
        b.usize(self.queued);
        b.usize(self.captured);
        self.wave.save(b);
        b.usize(self.contact_cursor);
        b.usize(self.pending.len());
        for hit in &self.pending {
            for v in hit.cell {
                b.i32(v);
            }
            b.u32(hit.pressure);
            b.bool(hit.broken);
        }
        b.u32(self.poses.len() as u32);
        for f in &self.poses {
            for v in [f.base, f.x, f.y, f.z] {
                b.fx(v.x);
                b.fx(v.y);
                b.fx(v.z);
            }
            b.fx(f.scale);
            for v in f.centre {
                b.fx(v);
            }
        }
        for frames in &self.seg_poses {
            b.u32(frames.len() as u32);
            for f in frames {
                for v in [f.base, f.x, f.y, f.z] {
                    b.fx(v.x);
                    b.fx(v.y);
                    b.fx(v.z);
                }
                b.fx(f.scale);
                for v in f.centre {
                    b.fx(v);
                }
            }
        }
        for d in &self.turret_deltas {
            b.i32(*d);
        }
    }
    /// `authored`: units of the layout. A burst saved while units were
    /// produced knows the roster it began with, at least the layout's
    /// (ADR-675); before production every burst knows them all.
    fn load(
        s: &mut fx::blob::Scan,
        all: &[RangeUnit],
        authored: usize,
        size: [u32; 3],
        aimed: bool,
    ) -> Option<Self> {
        let at = std::array::from_fn(|_| s.i32());
        let origin = std::array::from_fn(|_| s.i32());
        let cell = s.i32();
        let queued = s.usize();
        let captured = s.usize();
        let wave = Wave::load(s)?;
        if captured > wave.size().pow(3) {
            return None;
        }
        let contact_cursor = s.usize();
        let n = s.usize();
        // Each queued contact is a distinct cell of the grid; a wave's
        // budget no longer bounds the queue at the old 8192 (ADR-681).
        if n > wave.size().pow(3) || n > s.left() / 17 {
            return None;
        }
        let mut pending = std::collections::VecDeque::new();
        for _ in 0..n {
            let hit = phys::blast::Hit {
                cell: std::array::from_fn(|_| s.i32()),
                pressure: s.u32(),
                broken: s.bool(),
            };
            if hit.cell.iter().any(|&v| v < 0 || v >= wave.size() as i32)
                || hit.pressure > 1_000_000
            {
                return None;
            }
            pending.push_back(hit);
        }
        if !(1..=64).contains(&cell)
            || (pending.is_empty() && contact_cursor != 0)
            || (0..3).any(|a| {
                at[a] < 0
                    || at[a] >= size[a] as i32
                    || i64::from(origin[a])
                        != i64::from(at[a]) - (wave.size() / 2) as i64 * i64::from(cell)
            })
        {
            return None;
        }
        let n = s.u32() as usize;
        if n > all.len() || n < authored.min(all.len()) {
            return None;
        }
        let units = &all[..n];
        if contact_cursor >= (cell as usize).pow(3) * (units.len() + 1) {
            return None;
        }
        let mut poses = Vec::new();
        for u in units {
            let mut v = || phys::V3::new(s.fx(), s.fx(), s.fx());
            let (base, x, y, z) = (v(), v(), v(), v());
            let scale = s.fx();
            let centre = std::array::from_fn(|_| s.fx());
            if scale != u.pose.scale
                || centre != u.pose.centre
                || [base.x, base.y, base.z].iter().any(|v| {
                    *v < Fx::from_int(-384)
                        || *v > Fx::from_int(size.into_iter().max().unwrap_or(1024) as i32 + 384)
                })
                || [x, y, z].iter().any(|v| {
                    [v.x, v.y, v.z]
                        .iter()
                        .any(|c| *c < Fx::from_int(-2) || *c > Fx::from_int(2))
                })
            {
                return None;
            }
            poses.push(crate::damage::Frame {
                base,
                x,
                y,
                z,
                scale,
                centre,
            });
        }
        let mut seg_poses = Vec::new();
        for u in units {
            let n = s.u32() as usize;
            if n != u.body.segments.len() {
                return None;
            }
            let mut frames = Vec::with_capacity(n);
            for _ in 0..n {
                let mut v = || phys::V3::new(s.fx(), s.fx(), s.fx());
                let (base, x, y, z) = (v(), v(), v(), v());
                let scale = s.fx();
                let centre = std::array::from_fn(|_| s.fx());
                if scale <= Fx::ZERO
                    || [base.x, base.y, base.z].iter().any(|v| {
                        *v < Fx::from_int(-384)
                            || *v
                                > Fx::from_int(size.into_iter().max().unwrap_or(1024) as i32 + 384)
                    })
                    || [x, y, z].iter().any(|v| {
                        [v.x, v.y, v.z]
                            .iter()
                            .any(|c| *c < Fx::from_int(-2) || *c > Fx::from_int(2))
                    })
                {
                    return None;
                }
                frames.push(crate::damage::Frame {
                    base,
                    x,
                    y,
                    z,
                    scale,
                    centre,
                });
            }
            seg_poses.push(frames);
        }
        let turret_deltas = if aimed {
            (0..units.len()).map(|_| s.i32()).collect()
        } else {
            vec![0; units.len()]
        };
        if turret_deltas
            .iter()
            .any(|d| i64::from(*d).abs() > i64::from(fx::angle::FULL))
        {
            return None;
        }
        Some(Self {
            turret_deltas,
            turret_pitches: vec![0; units.len()],
            poses,
            seg_poses,
            boxes: Default::default(),
            box_bounds: Default::default(),
            pending,
            contact_cursor,
            body_cursor: 0,
            contact_resumes: BTreeMap::new(),
            point_contacts: true,
            at,
            origin,
            cell,
            offsets: subcell_offsets(cell),
            queued,
            wave,
            captured,
            body_energy_mj: None,
            soil_plane_y: None,
            nuclear_ground: false,
            frontier_ready: false,
            solid: Vec::new(),
            solid_index: Vec::new(),
            solid_next: 0,
            solid_mats: Vec::new(),
            body_maps: Vec::new(),
            hibernation: None,
            step_mutated: false,
            #[cfg(test)]
            read_work: ContactReadWork::default(),
        })
    }
}

/// Who is offered a search start this tick (analysis 240, C3): all who
/// want one when they fit, else a window of `starts` over them that moves
/// with the tick. Ascending slot order in and out; no scheduler state.
fn start_offers(wanting: Vec<usize>, starts: usize, tick: u32) -> Vec<usize> {
    if wanting.len() <= starts {
        return wanting;
    }
    // The window moves by its own width, so every hull is reached within
    // ⌈wanting / starts⌉ ticks.
    let first = (u64::from(tick) * starts as u64 % wanting.len() as u64) as usize;
    let mut chosen: Vec<usize> = (0..starts)
        .map(|k| wanting[(first + k) % wanting.len()])
        .collect();
    chosen.sort_unstable();
    chosen
}

/// Pending latest edit per cell in canonical cell order. The consumer admits
/// the complete batch; regional ownership is decided by CollapseLayer, not by
/// selecting chunks here. A single tree avoids reconstructing global order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CollapseBacklog {
    edits: BTreeMap<[u32; 3], voxel::world::Edit>,
}

impl CollapseBacklog {
    fn insert(&mut self, e: voxel::world::Edit) {
        self.edits.insert([e.x, e.y, e.z], e);
    }
    /// Normalize a large transfer once, then bulk-build its ordered tree.
    /// Stable source indices decide last writers before map construction;
    /// duplicates therefore never depend on a collection's sort policy.
    fn extend(&mut self, fresh: &[voxel::world::Edit]) {
        // Keep sparse inserts proportional to the arriving batch, rather
        // than rebuilding a large old backlog for a few changed cells.
        if fresh.len() < 256 || self.edits.len() / 4 > fresh.len() {
            for &edit in fresh {
                self.insert(edit);
            }
            return;
        }
        let latest = last_per_cell(fresh, |e| [e.x, e.y, e.z]);
        let mut incoming = latest
            .into_iter()
            .map(|i| {
                let e = fresh[i];
                ([e.x, e.y, e.z], e)
            })
            .collect();
        // append keeps the incoming value at equal keys, just as the
        // original ordered sequence of individual insert calls did.
        self.edits.append(&mut incoming);
    }
    fn from_cells(edits: BTreeMap<[u32; 3], voxel::world::Edit>) -> Self {
        Self { edits }
    }
    fn len(&self) -> usize {
        self.edits.len()
    }
    fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }
    /// Same canonical snapshot order as the former chunk-grouped map.
    fn cells(&self) -> Vec<(&[u32; 3], &voxel::world::Edit)> {
        self.edits.iter().collect()
    }
    fn admit(&mut self) -> Vec<voxel::world::Edit> {
        std::mem::take(&mut self.edits).into_values().collect()
    }

    /// The backlog is already unique and ordered by cell. Only
    /// fresh edits need last-writer normalization; they win over old edits.
    /// Never sort the whole old + fresh batch a second time (ADR-727).
    fn prepare(
        &mut self,
        fresh: &[voxel::world::Edit],
        detail: &mut impl FnMut(&'static str),
    ) -> Vec<voxel::world::Edit> {
        let old = self.admit();
        detail("collapse_admit_drained");
        let latest = last_per_cell(fresh, |e| [e.x, e.y, e.z]);
        detail("collapse_admit_dedup");
        if latest.is_empty() {
            detail("collapse_admit_merged");
            return old;
        }
        if old.is_empty() {
            let ready = latest.into_iter().map(|i| fresh[i]).collect();
            detail("collapse_admit_merged");
            return ready;
        }
        let mut ready = Vec::with_capacity(old.len() + latest.len());
        let mut head = 0;
        for index in latest {
            let e = fresh[index];
            let key = [e.x, e.y, e.z];
            let end = head + collapse_prefix_before(&old[head..], key);
            // Copy runs in bulk. When few fresh cells interrupt millions of
            // old cells, neither sorting nor a comparison per old cell is due.
            ready.extend_from_slice(&old[head..end]);
            head = end;
            if old.get(head).is_some_and(|e| [e.x, e.y, e.z] == key) {
                head += 1;
            }
            ready.push(e);
        }
        ready.extend_from_slice(&old[head..]);
        detail("collapse_admit_merged");
        ready
    }
}

/// Length of the sorted prefix below key. Exponential bracketing keeps dense
/// interleaved batches cheap too; binary search only examines the next run.
fn collapse_prefix_before(edits: &[voxel::world::Edit], key: [u32; 3]) -> usize {
    if edits.first().is_none_or(|e| [e.x, e.y, e.z] >= key) {
        return 0;
    }
    let mut low = 1;
    let mut high = 2.min(edits.len());
    while high < edits.len() && {
        let e = edits[high - 1];
        [e.x, e.y, e.z] < key
    } {
        low = high;
        high = high.saturating_mul(2).min(edits.len());
    }
    low + edits[low..high].partition_point(|e| [e.x, e.y, e.z] < key)
}

/// One pending edit per world cell. Bound by the actual encoded records and
/// map volume instead of rejecting a valid long battle at a fixed count.
fn load_collapse_backlog(
    s: &mut fx::blob::Scan,
    size: [u32; 3],
) -> Option<BTreeMap<[u32; 3], voxel::world::Edit>> {
    let count = s.u32() as usize;
    let cells = size
        .into_iter()
        .fold(1u64, |n, side| n.saturating_mul(u64::from(side)));
    if count as u64 > cells || count > s.left() / 16 {
        return None;
    }
    let mut edits = BTreeMap::new();
    for _ in 0..count {
        let p = std::array::from_fn(|_| s.u32());
        let mat = s.u32();
        if mat > u32::from(u16::MAX) || (0..3).any(|a| p[a] >= size[a]) {
            return None;
        }
        let edit = if mat == 0 {
            voxel::world::Edit::dig(p[0], p[1], p[2])
        } else {
            voxel::world::Edit::put(p[0], p[1], p[2], mat as u16)
        };
        if edits.insert(p, edit).is_some() {
            return None;
        }
    }
    s.ok().then_some(edits)
}

fn split_cohesive_islands(cells: &[([u32; 3], u16)]) -> Vec<Vec<([u32; 3], u16)>> {
    if cells.len() <= 1 {
        return if cells.is_empty() {
            Vec::new()
        } else {
            vec![cells.to_vec()]
        };
    }
    let mut sorted = cells.to_vec();
    sorted.sort_unstable_by_key(|&(p, _)| p);
    sorted.dedup_by_key(|&mut (p, _)| p);
    let mut seen = vec![false; sorted.len()];
    let mut comps = Vec::new();
    let mut queue = Vec::new();
    const DIRS: [[i32; 3]; 6] = [
        [-1, 0, 0],
        [1, 0, 0],
        [0, -1, 0],
        [0, 1, 0],
        [0, 0, -1],
        [0, 0, 1],
    ];
    for start in 0..sorted.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        queue.clear();
        queue.push(start);
        let mut comp = Vec::new();
        let mut head = 0;
        while head < queue.len() {
            let cur = sorted[queue[head]];
            head += 1;
            comp.push(cur);
            for [dx, dy, dz] in DIRS {
                let (nx, ny, nz) = (
                    cur.0[0] as i64 + dx as i64,
                    cur.0[1] as i64 + dy as i64,
                    cur.0[2] as i64 + dz as i64,
                );
                if nx < 0 || ny < 0 || nz < 0 {
                    continue;
                }
                let nb = [nx as u32, ny as u32, nz as u32];
                if let Ok(idx) = sorted.binary_search_by_key(&nb, |&(p, _)| p) {
                    if !seen[idx] {
                        seen[idx] = true;
                        queue.push(idx);
                    }
                }
            }
        }
        comps.push(comp);
    }
    comps
}

#[cfg(test)]
#[path = "range_collapse_admission_tests.rs"]
mod collapse_admission_tests;

#[cfg(test)]
#[path = "range_transition_tests.rs"]
mod transition_contract_tests;

#[cfg(test)]
#[path = "range_walking_smoothness_tests.rs"]
mod walking_smoothness_tests;

#[cfg(test)]
#[path = "range_all_surfaces_walking_tests.rs"]
mod all_surfaces_walking_tests;

#[cfg(test)]
mod tests {
    // Snapshot/frontier regressions deliberately select a suspended fine search.
    // Restore the runtime configuration before saving or advancing either copy.
    fn fine_order(r: &mut super::BlastRange, goal: [i32; 2]) -> bool {
        r.gun.motion.set_global_search_limit(0);
        let accepted = r.order_move(goal);
        r.gun
            .motion
            .set_global_search_limit(r.navigation.global_nodes);
        accepted
    }
    use super::*;

    #[test]
    fn a_tank_falls_to_the_floor_of_a_real_explosion_crater() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.energy = 5400;
        // Deliberately deep pit for the falling/support fixture.
        c.soil_depth_cost = 0;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.course = None;
        layout.clear_min = [150, 150];
        layout.clear_max = [550, 550];
        layout.units.clear();
        layout.target = [350, FLOOR - 1, 350];
        layout.blocks.clear();
        layout.shields.clear();
        layout.airburst_on_target = false;
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..400 {
            r.step();
        }
        let rubble = r.current_rubble();
        let body = voxel::unit::tank();
        let mut m = motion::Motion::new([350, FLOOR, 350], RangeUnitKind::Tank, &body);
        m.enabled = true;
        let at = [Fx::from_int(350); 2];
        let bare = nav::vehicle::Probe::with_yield(&r.world, &[4, 5]).support_floors(
            at,
            0,
            m.shape(&body),
        );
        let debris = nav::vehicle::Probe::with_yield(&r.world, &[4, 5])
            .with_rubble(&rubble)
            .support_floors(at, 0, m.shape(&body));
        assert!(r.removed > 0);
        assert_eq!(bare, [Fx::ONE; 4]);
        assert_eq!(debris, bare);
        for tick in 0..120 {
            m.step(
                &r.world,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                tick,
                98,
                &rubble,
                &nav::vehicle::Changed::default(),
            );
        }
        assert_eq!(m.floors, [Fx::ONE; 4]);
        assert!(m.pos[1] < Fx::from_int(FLOOR - 2));
    }

    /// The integer road profile equals the former `f64`/`hypot` one on every
    /// column of every road shoulder of the stock kilometre map (P-74). The
    /// float reference lives only here, in test code.
    #[test]
    fn road_grade_matches_the_former_float_profile() {
        fn float(x: i32, z: i32, a: [i32; 2], b: [i32; 2], half: i32, rise: u32) -> u32 {
            let shoulder = ROAD_GRADE_SHOULDER as f64;
            let dx = (b[0] - a[0]) as f64;
            let dz = (b[1] - a[1]) as f64;
            let along = (((x - a[0]) as f64 * dx + (z - a[1]) as f64 * dz) / (dx * dx + dz * dz))
                .clamp(0.0, 1.0);
            let ox = x as f64 - (a[0] as f64 + along * dx);
            let oz = z as f64 - (a[1] as f64 + along * dz);
            let edge = shoulder.min(ox.hypot(oz) - f64::from(half));
            if edge <= 0.0 {
                0
            } else if edge < shoulder {
                (rise as f64 * edge / shoulder).round() as u32
            } else {
                rise
            }
        }
        let layout =
            RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).expect("km layout");
        let (mut columns, mut mismatches) = (0u64, Vec::new());
        for road in &layout.roads {
            let half = road.width / 2;
            let reach = half + ROAD_GRADE_SHOULDER + 2;
            for seg in road.points.windows(2) {
                let (a, b) = (seg[0], seg[1]);
                for x in a[0].min(b[0]) - reach..=a[0].max(b[0]) + reach {
                    for z in a[1].min(b[1]) - reach..=a[1].max(b[1]) + reach {
                        if x < 0 || z < 0 {
                            continue;
                        }
                        let natural = range_height(x as u32, z as u32);
                        let rise = natural.saturating_sub(FLOOR as u32);
                        let exact = road_grade(x, z, a, b, half, rise).expect("segment");
                        columns += 1;
                        if exact != float(x, z, a, b, half, rise) && mismatches.len() < 8 {
                            mismatches.push((x, z, exact, float(x, z, a, b, half, rise)));
                        }
                    }
                }
            }
        }
        assert!(
            columns > 1_000_000,
            "the comparison saw too little road: {columns}"
        );
        assert!(
            mismatches.is_empty(),
            "integer profile differs: {mismatches:?}"
        );
    }

    #[test]
    #[ignore = "stock 1x weapon balance on the full range"]
    fn stock_weapons_against_exposed_tank() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        for (weapon, ron, expected) in [
            ("shell", include_str!("../../../data/explosion.ron"), 5),
            ("energy", include_str!("../../../data/energy-cannon.ron"), 3),
            ("anni", include_str!("../../../data/anni-cannon.ron"), 1),
        ] {
            let config = ExplosionConfig::from_ron(ron).unwrap();
            let mut range = BlastRange::with_layout(config, layout.clone()).unwrap();
            assert!(range.order_attack(0));
            let mut impacts = 0;
            let mut last = u32::MAX;
            for _ in 0..1600 {
                range.step();
                if range.impact.is_some() && range.impact_tick != last {
                    last = range.impact_tick;
                    impacts += 1;
                }
                if !range.units[0].status.alive || impacts >= 9 {
                    break;
                }
            }
            assert!(
                !range.units[0].status.alive,
                "{weapon} failed to destroy tank"
            );
            assert_eq!(impacts, expected, "{weapon} impact count");
        }
    }
    #[test]
    fn capture_local_map_matches_frame_at_integer_voxels() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let unit = RangeUnit::of_kind(kind, [128, 16, 336]);
            let frames = std::iter::once((&unit.body, unit.pose))
                .chain(std::iter::once((
                    &unit.body,
                    crate::damage::turned(&unit.pose, 2713, 0),
                )))
                .chain(
                    unit.body
                        .segments
                        .iter()
                        .zip(&unit.seg_frames)
                        .map(|(seg, frame)| (&seg.body, *frame)),
                );
            for (body, frame) in frames {
                let map = LocalMap::new(&frame, body);
                let centre = [
                    frame.base.x.to_int_trunc(),
                    frame.base.y.to_int_trunc(),
                    frame.base.z.to_int_trunc(),
                ];
                for dz in (-20..=20).step_by(2) {
                    for dy in (-10..=20).step_by(2) {
                        for dx in (-20..=20).step_by(2) {
                            let p = [centre[0] + dx, centre[1] + dy, centre[2] + dz];
                            assert_eq!(
                                map.local_in(body, p),
                                local_in(body, p, &frame),
                                "{kind:?} {p:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn contact_uses_closing_speed_between_two_moving_hulls() {
        let source = [Fx::ZERO; 3];
        let target = [Fx::from_int(20), Fx::ZERO, Fx::ZERO];
        let along = |speed| phys::V3::new(Fx::from_int(speed), Fx::ZERO, Fx::ZERO);
        let stopped = relative_contact_velocity(along(10), source, target, along(0));
        let convoy = relative_contact_velocity(along(10), source, target, along(8));
        let head_on = relative_contact_velocity(along(10), source, target, along(-8));
        let separating = relative_contact_velocity(along(10), source, target, along(12));
        assert_eq!(stopped, along(10));
        assert!(convoy.x > Fx::ZERO && convoy.x < stopped.x);
        assert!(head_on.x > stopped.x);
        assert_eq!(separating, phys::V3::ZERO);
        let crossing = relative_contact_velocity(
            phys::V3::new(Fx::from_int(10), Fx::ZERO, Fx::from_int(80)),
            source,
            target,
            phys::V3::new(Fx::from_int(8), Fx::ZERO, Fx::from_int(-80)),
        );
        assert_eq!(
            crossing, convoy,
            "tangential motion must not become normal crash energy"
        );
    }
    #[test]
    fn cached_stock_templates_keep_damage_private_to_each_unit() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut first = RangeUnit::of_kind(kind, [200, 24, 200]);
            let second = RangeUnit::of_kind(kind, [240, 24, 200]);
            let cell = (0..first.body.vol.nz as usize)
                .flat_map(|z| (0..first.body.vol.ny as usize).map(move |y| (y, z)))
                .find_map(|(y, z)| {
                    (0..first.body.vol.nx as usize)
                        .find(|&x| first.body.vol.get(x, y, z))
                        .map(|x| (x, y, z))
                })
                .expect("stock unit has solid root cells");
            assert!(first.body.remove(cell.0, cell.1, cell.2));
            assert!(second.body.vol.get(cell.0, cell.1, cell.2));
            assert!(RangeUnit::of_kind(kind, [280, 24, 200])
                .body
                .vol
                .get(cell.0, cell.1, cell.2));
        }
    }
    fn auto_range() -> BlastRange {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.blocks.clear();
        layout.shields.clear();
        layout.clear_min = [64, 240];
        layout.clear_max = [480, 570];
        layout.course.as_mut().unwrap().patrols.clear();
        layout.course.as_mut().unwrap().ramps.clear();
        layout.units.truncate(3);
        for (u, at) in layout
            .units
            .iter_mut()
            .zip([[300, 16, 336], [128, 16, 508], [430, 16, 336]])
        {
            u.at = at;
        }
        layout.auto_attack_range = 200;
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        r.control();
        r
    }
    #[test]
    fn automatic_targeting_has_stable_ties_range_and_reload() {
        let mut r = auto_range();
        r.set_auto_attack(true);
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(0), "equal distances resolve by slot");
        r.units[0].status.alive = false;
        r.impact = Some([300, 20, 336]);
        r.impact_tick = r.tick;
        r.acquire_auto_target();
        assert!(r.attack.is_none(), "retarget bypassed reload");
        r.tick += r.reload_ticks();
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(1));
        r.units[1].motion.pos[2] = Fx::from_int(900);
        r.acquire_auto_target();
        assert!(r.attack.is_none(), "selected an out-of-range target");
        assert!(r.auto_attack, "mode must wait for a new target");
        r.units[2].motion.pos[0] = Fx::from_int(310);
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(2));
    }
    #[test]
    fn auto_attack_detects_then_closes_to_the_active_weapon_range() {
        let mut r = auto_range();
        r.layout.as_mut().unwrap().auto_attack_range = 1200;
        for unit in r.units.iter_mut().skip(1) {
            unit.status.alive = false;
        }
        // Dead hulls remain physical cover; move the third target away so
        // this test measures range and pursuit rather than occlusion.
        r.units[2].motion.pos[2] = Fx::from_int(550);
        let [x, _, z] = r.gun.motion.pos.map(Fx::to_int_trunc);
        r.units[0].motion.pos[0] = Fx::from_int(x + 315);
        r.units[0].motion.pos[2] = Fx::from_int(z);
        r.reconfigure(
            ExplosionConfig::from_ron(include_str!("../../../data/flamethrower.ron")).unwrap(),
        );
        r.set_auto_attack(true);
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(0), "sensor did not see the target");
        r.step();
        assert!(r.gun.motion.destination.is_some(), "flame did not pursue");
        assert_eq!(r.streams.emitted(), 0, "flame fired beyond its range");
        let mut replay = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        for _ in 0..300 {
            replay.step();
            if replay.units[0].revision > 0 {
                break;
            }
        }
        assert!(replay.streams.emitted() > 0);
        assert!(replay.units[0].revision > 0, "automatic approach never hit");
        r.set_auto_attack(false);
        assert!(r.gun.motion.destination.is_none(), "cancel kept the route");
        r.units[0].motion.pos[0] = Fx::from_int(x + 250);
        r.set_auto_attack(true);
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(0));

        r.set_auto_attack(false);
        r.units[0].motion.pos[0] = Fx::from_int(x + 350);
        r.reconfigure(
            ExplosionConfig::from_ron(include_str!("../../../data/machine-gun.ron")).unwrap(),
        );
        r.set_auto_attack(true);
        r.acquire_auto_target();
        assert_eq!(r.attack, Some(0), "machine gun lost its longer reach");
        r.step();
        assert!(
            r.gun.motion.destination.is_none(),
            "machine gun pursued in range"
        );
    }
    #[test]
    fn manual_flame_attack_approaches_before_firing_and_reaches_the_target() {
        let config =
            ExplosionConfig::from_ron(include_str!("../../../data/flamethrower.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.blocks.clear();
        layout.shields.clear();
        layout.course.as_mut().unwrap().patrols.clear();
        layout.course.as_mut().unwrap().ramps.clear();
        layout.clear_min = [64, 240];
        layout.clear_max = [480, 570];
        layout.units.truncate(1);
        layout.units[0].at = [443, 16, 336];
        let mut r = BlastRange::with_layout(config, layout).unwrap();
        r.control();
        let start = r.gun.motion.pos[0];
        assert!(r.order_attack(0));
        r.step();
        assert!(r.gun.motion.destination.is_some(), "no approach route");
        assert_eq!(r.streams.emitted(), 0, "fired beyond flame range");
        let mut abandoned = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        abandoned.units[0].status.alive = false;
        abandoned.step();
        assert!(abandoned.attack.is_none());
        assert!(abandoned.gun.motion.destination.is_none());
        let mut moving = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        let old_destination = moving.gun.motion.destination;
        moving.units[0].motion.pos[2] = Fx::from_int(546);
        moving.step();
        assert_ne!(moving.gun.motion.destination, old_destination);
        for _ in 0..300 {
            r.step();
            if r.units[0].revision > 0 {
                break;
            }
        }
        assert!(r.gun.motion.pos[0] > start, "tank did not approach");
        assert!(r.streams.emitted() > 0, "never fired from range");
        assert!(r.units[0].revision > 0, "flame never touched the target");
    }
    #[test]
    fn stop_or_attack_replaces_auto_fire_but_a_move_keeps_it() {
        for command in 0..4 {
            let mut r = auto_range();
            r.set_auto_attack(true);
            r.acquire_auto_target();
            assert!(r.refire());
            assert_ne!(r.fire_tick, u32::MAX);
            match command {
                0 => {
                    r.order_stop();
                }
                1 => {
                    r.order_move([200, 336]);
                }
                2 => {
                    assert!(r.order_attack(1));
                }
                _ => {
                    assert!(r.order_ground_fire([320, 16, 336]));
                }
            }
            if command == 1 {
                assert!(r.auto_attack);
                assert_eq!(r.attack, Some(0));
                assert_ne!(r.fire_tick, u32::MAX);
                assert!(r.gun.motion.destination.is_some());
            } else {
                assert!(!r.auto_attack);
            }
            if command == 0 {
                assert!(r.attack.is_none());
                assert_eq!(r.fire_tick, u32::MAX, "cancelled charge still fires");
            }
            if command == 2 {
                assert_eq!(r.attack, Some(1));
            }
        }
        let mut r = auto_range();
        r.set_auto_attack(true);
        r.shell = Some([Fx::from_int(200), Fx::from_int(30), Fx::from_int(336)]);
        let shell = r.shell;
        r.set_auto_attack(false);
        assert_eq!(r.shell, shell, "turning off erased an airborne round");
    }
    #[test]
    fn solo_weapons_keep_firing_during_an_explicit_route() {
        for (name, ron) in [
            ("energy", include_str!("../../../data/energy-cannon.ron")),
            ("flame", include_str!("../../../data/flamethrower.ron")),
            ("machine gun", include_str!("../../../data/machine-gun.ron")),
            ("laser", include_str!("../../../data/laser.ron")),
        ] {
            let mut r = auto_range();
            r.reconfigure(ExplosionConfig::from_ron(ron).unwrap());
            r.set_auto_attack(true);
            assert!(r.order_move([300, 520]), "{name}");
            let start = r.gun.motion.pos;
            let mut firing_on_route = false;
            for _ in 0..240 {
                let before = r.streams.emitted();
                let shell_before = r.shell.is_some();
                r.step();
                firing_on_route |= r.gun.motion.pos != start
                    && r.gun.motion.destination.is_some()
                    && (r.streams.emitted() > before || (!shell_before && r.shell.is_some()));
                if firing_on_route {
                    let restored = BlastRange::restore(r.config, &r.snapshot()).unwrap();
                    assert_eq!(restored.state_hash(), r.state_hash(), "{name}");
                    break;
                }
            }
            assert!(
                firing_on_route,
                "{name} never fired while moving: tick={} attack={:?} fire={} shell={} emitted={} destination={:?} pos={:?}",
                r.tick,
                r.attack,
                r.fire_tick,
                r.shell.is_some(),
                r.streams.emitted(),
                r.gun.motion.destination,
                r.gun.motion.pos,
            );
        }
    }
    #[test]
    fn automatic_fire_damages_a_target_and_resumes_bit_for_bit() {
        let mut a = auto_range();
        a.set_auto_attack(true);
        a.step();
        assert_eq!(a.attack, Some(0));
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert!(b.auto_attack);
        let mut impacted = false;
        for tick in 0..240 {
            a.step();
            b.step();
            impacted |= a.impact.is_some();
            assert_eq!(
                a.state_hash(),
                b.state_hash(),
                "automatic fire diverged at {tick}"
            );
        }
        assert!(impacted);
        assert!(
            !a.units[0].removed.is_empty(),
            "auto fire did not damage the acquired target"
        );
    }
    #[test]
    fn range_version_29_restores_with_auto_attack_off() {
        let mut r = auto_range();
        r.set_auto_attack(true);
        r.acquire_auto_target();
        r.matter = matter::Matter::new(&r.units);
        r.combustion = fire::Combustion::empty(r.units.len());
        let mut bytes = r.snapshot();
        let mut tail = fx::blob::Blob::new();
        r.save_after(&mut tail, 30);
        bytes.truncate(bytes.len() - tail.v.len());
        let mut s = fx::blob::Scan::new(&bytes[8..]);
        s.u32();
        s.bool();
        s.bool();
        s.u32();
        assert!(s.bool());
        s.u8s();
        crate::turret::Traverse::load(&mut s, r.turret_limits).unwrap();
        s.bool();
        s.bool();
        s.usize();
        let offset = bytes.len() - s.left();
        bytes.remove(offset);
        bytes[8..12].copy_from_slice(&29u32.to_le_bytes());
        let old = BlastRange::restore(r.config, &bytes).unwrap();
        assert!(!old.auto_attack);
        assert_eq!(old.attack, r.attack);
    }
    #[test]
    fn snapshots_reject_a_different_clock_before_reading_dynamic_state() {
        let r = auto_range();
        let bytes = r.snapshot();
        assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), 67);
        assert!(BlastRange::restore(r.config, &bytes).is_some());
        let mut wrong = bytes.clone();
        wrong[4..8].copy_from_slice(&(crate::TICKS_PER_SECOND as u32 + 1).to_le_bytes());
        assert!(BlastRange::restore(r.config, &wrong).is_none());
        assert!(BlastRange::restore(r.config, &bytes[8..]).is_none());
    }
    #[test]
    fn range_engine_damage_uses_the_shared_physical_mobility_response() {
        // Compare propulsion on flat ground; route search latency is tested
        // separately and must not turn this into two stationary hulls.
        struct Flat;
        impl Generator for Flat {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                u16::from(y < 16)
            }
        }
        let world = World::new(640, 64, 640, 100, Box::new(Flat));
        let rubble = nav::vehicle::Rubble::new();
        let mut intact = RangeUnit::new(GUN);
        let mut damaged = RangeUnit::new(GUN);
        for z in 0..30 {
            for y in 0..30 {
                for x in 0..16 {
                    if damaged.body.vol.get(x, y, z)
                        && damaged.body.part_at(x, y, z) == voxel::Part::Engine
                    {
                        damaged.body.remove(x, y, z);
                    }
                }
            }
        }
        damaged.update_response();
        assert!(damaged.status.alive && damaged.status.engine);
        assert!(
            damaged.mobility.engine > Fx::ZERO && damaged.mobility.engine < Fx::from_ratio(1, 2)
        );
        for u in [&mut intact, &mut damaged] {
            assert!(u.motion.move_to(&world, [205, 336], &u.body, &[], &rubble));
        }
        for tick in 0..30 {
            for u in [&mut intact, &mut damaged] {
                u.motion.step(
                    &world,
                    &u.body,
                    u.status.alive,
                    u.status.engine,
                    u.mobility,
                    &[],
                    tick,
                    config().gravity,
                    &rubble,
                    &nav::vehicle::Changed::default(),
                );
            }
        }
        assert!(damaged.motion.drive.vel < intact.motion.drive.vel);
        assert!(damaged.motion.pos[0] < intact.motion.pos[0]);
        assert!(
            damaged.motion.pos[0] > Fx::from_int(GUN[0]),
            "damaged engine still has some thrust"
        );
    }
    #[test]
    fn a_severed_barrel_stops_an_already_charged_range_shot() {
        let c = config();
        let mut r = BlastRange::new(c);
        for z in 0..30 {
            for y in 0..30 {
                r.gun.body.remove(54, y, z);
            }
        }
        r.gun.status = r.gun.body.status(&mut r.gun.connectivity);
        assert!(r.gun.status.alive && !r.gun.status.weapon);
        r.fire_tick = 0;
        r.step();
        assert!(r.shell.is_none() && r.impact.is_none());
        assert!(!r.refire());
    }

    #[test]
    fn a_track_break_brakes_the_range_tank_and_resumes_without_powered_turning() {
        let c = config();
        let mut a = BlastRange::new(c);
        a.control();
        a.gun.motion.drive.vel = Fx::from_int(30);
        for y in 0..10 {
            for z in 1..7 {
                if a.gun.body.remove(30, y, z) {
                    a.gun.removed.push([30, y as u8, z as u8]);
                }
            }
        }
        a.gun.refresh_damage(a.units.len());
        assert!(a.gun.status.alive && a.gun.status.engine && a.gun.status.weapon);
        assert_eq!(a.gun.mobility.traction, Fx::ZERO);
        a.order_move([205, 336]);
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        let mut first = Fx::ZERO;
        for i in 0..120 {
            a.step();
            b.step();
            if i == 0 {
                first = a.gun.motion.drive.vel;
            }
            assert_eq!(a.state_hash(), b.state_hash());
            assert_eq!(a.gun.motion.drive.head, 0);
        }
        assert!(first > Fx::ZERO && first < Fx::from_int(30));
        assert_eq!(a.gun.motion.drive.vel, Fx::ZERO);
        assert!(a.gun.motion.pos[0] < Fx::from_int(205));
    }
    #[test]
    fn changing_aim_traverses_before_firing_and_resumes_mid_turn() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut a = BlastRange::new(c);
        a.control();
        let start = a.muzzle();
        a.aim = Some([128, 30, 520]);
        assert_eq!(start, a.muzzle(), "new aim teleported the barrel");
        assert!(a.refire());
        for _ in 0..10 {
            a.step();
        }
        assert!(a.shell.is_none());
        assert!(a.turret.rate > 0 && a.turret.angle != 0);
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        let mut fired = false;
        for _ in 0..200 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
            if a.shell.is_some() {
                assert!(a.turret.aligned(a.aim_angle(), a.turret_limits));
                let speed = a.velocity[0]
                    .mul(a.velocity[0])
                    .add(a.velocity[2].mul(a.velocity[2]))
                    .sqrt();
                assert!(
                    speed.sub(Fx::from_int(a.config.shell_speed)).abs() < Fx::from_ratio(1, 1000)
                );
                fired = true;
                break;
            }
        }
        assert!(fired);
    }

    #[test]
    fn range_sections_wait_atomically_resume_and_keep_mass_and_pose() {
        check_range_sections_wait_atomically_resume_and_keep_mass_and_pose(false);
    }
    #[test]
    fn density_range_sections_wait_atomically_resume_and_keep_mass_and_pose() {
        check_range_sections_wait_atomically_resume_and_keep_mass_and_pose(true);
    }
    fn check_range_sections_wait_atomically_resume_and_keep_mass_and_pose(tune_density: bool) {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        if tune_density {
            assert_eq!(
                a.execute_command(battle::commands::Command::TuneMaterial {
                    material: 3,
                    field: battle::commands::MaterialField::Density,
                    value: modding::MAX_DENSITY,
                }),
                battle::commands::Outcome::Applied
            );
        }
        a.control();
        a.patrols_running = false;
        let initial = a.units[0].body.solid_count();
        let u = &mut a.units[0];
        // Cut the protruding barrel while retaining the core and turret.
        for z in 0..30 {
            for y in 0..30 {
                if u.body.remove(54, y, z) {
                    u.removed.push([54, y as u8, z as u8]);
                }
            }
        }
        u.revision = u.removed.len() as u64;
        a.matter.annihilate_body(0, u.removed.len());
        u.refresh_damage(0);
        assert!(u.status.alive && u.status.detached > 8);
        let detached = u.status.detached;
        let after_cut = u.body.solid_count();
        let sink = a.matter.economy.ledger.sunk_total();
        for mut budget in [1, 40, 100] {
            let u = &mut a.units[0];
            u.section.as_mut().unwrap().advance(&u.body, &mut budget);
            if tune_density {
                a.execute_command(battle::commands::Command::TuneMaterial {
                    material: 3,
                    field: battle::commands::MaterialField::Density,
                    value: 1,
                });
            }
            let restored = BlastRange::restore(c, &a.snapshot()).unwrap();
            assert_eq!(a.state_hash(), restored.state_hash(), "partial extraction");
        }
        a.matter.tuning.max_flying = 0;
        for _ in 0..30 {
            a.matter.step_sections(&mut a.units);
        }
        assert_eq!(a.units[0].body.solid_count(), after_cut);
        assert!(a.matter.debris.fragments.is_empty());
        assert!(a.units[0].section.as_ref().unwrap().ready());
        let snapshot = a.snapshot();
        let mut b = BlastRange::restore(c, &snapshot).unwrap();
        assert_eq!(b.matter.tuning.max_flying, 0);
        assert_eq!(a.state_hash(), b.state_hash());
        // Reopening capacity is explicit; restore preserves the closed ceiling.
        a.matter.tuning.max_flying = a.debris_defaults.max_flying;
        b.matter.tuning.max_flying = a.matter.tuning.max_flying;
        let frame = a.units[0].pose;
        for _ in 0..40 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        assert!(a.units[0].section.is_none());
        assert_eq!(a.units[0].body.solid_count(), after_cut - detached);
        assert_eq!(a.units[0].status.detached, 0);
        assert_eq!(a.matter.economy.ledger.sunk_total(), sink);
        assert!(a.matter.economy.ledger.balanced());
        let fragments = &a.matter.debris.fragments;
        assert!(
            fragments.iter().any(|f| f.count > 8),
            "barrel was reduced to crumbs"
        );
        assert_eq!(fragments.iter().map(|f| f.count).sum::<u32>(), detached);
        assert_eq!(
            fragments.iter().map(|f| f.mass_g).sum::<u64>(),
            u64::from(detached) * 7850
        );
        let mut cells = std::collections::BTreeSet::new();
        for f in fragments {
            let chunk = f.chunk.as_ref().unwrap();
            assert_eq!(chunk.cells.len(), f.count as usize);
            assert_eq!(chunk.frames[0].base, frame.base);
            for c in &chunk.cells {
                assert!(cells.insert(*c));
            }
        }
        assert_eq!(
            initial,
            a.units[0].body.solid_count() + a.units[0].removed.len() as u32
        );
        let restored = BlastRange::restore(b.config, &a.snapshot()).unwrap();
        assert_eq!(
            a.state_hash(),
            restored.state_hash(),
            "saved whole fragment"
        );
    }
    /// The owner's second report: craters came out square at high power
    /// (P-21, ADR-303). A double charge of the energy cannon into a wide
    /// flat clearing wants a crater wider than the data's wave grid; the
    /// grid grows with the charge and the wave stops at the sphere in it,
    /// so the rim reaches as far along the axes as along the diagonals.
    #[test]
    fn a_high_charge_crater_stays_round_where_the_grid_would_cut_it() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        // Fix the reference charge: the shipped cannon is balanced separately.
        c.energy = 2700;
        c.energy *= 2;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.clear_min = [150, 150];
        layout.clear_max = [550, 550];
        layout.units.clear();
        layout.target = [350, FLOOR - 1, 350];
        layout.blocks.clear();
        layout.airburst_on_target = false;
        if let Some(course) = &mut layout.course {
            course.patrols.clear();
        }
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..300 {
            r.step();
            if r.impact.is_some() {
                break;
            }
        }
        let at = r.impact.expect("the bolt never landed");
        let grid = r.explosion.as_ref().map(|e| e.wave.size()).unwrap_or(0);
        assert!(grid > 41, "the grid did not grow with the charge: {grid}");
        for _ in 0..40 {
            r.step();
        }
        let y = FLOOR - 1;
        let reach = |dx: i32, dz: i32| {
            (1..120)
                .take_while(|&k| material(&r.world, [at[0] + dx * k, y, at[2] + dz * k]) == 0)
                .count() as i64
        };
        let axes = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| reach(dx, dz) * 1000);
        let diagonals = [(1, 1), (1, -1), (-1, 1), (-1, -1)].map(|(dx, dz)| reach(dx, dz) * 1414);
        let radii: Vec<i64> = axes.into_iter().chain(diagonals).collect();
        let (low, high) = (
            radii.iter().copied().min().unwrap(),
            radii.iter().copied().max().unwrap(),
        );
        eprintln!("grid {grid} radii (thousandths): axes {axes:?} diagonals {diagonals:?}");
        assert!(low >= 40_000, "no crater to speak of: {radii:?}");
        // Before ADR-303 the axes stopped at the grid's face, 41 units, and
        // the diagonals ran on to its corners, 58: a square.
        assert!(
            (high - low) * 100 <= high * 15,
            "the crater is not round: {radii:?}"
        );
    }
    /// The owner's report: craters came out square (ADR-274). A shell into
    /// flat soil must dig a crater whose rim reaches as far along the
    /// diagonals as along the axes.
    #[test]
    fn a_shell_crater_in_flat_soil_is_round() {
        // Actual authored 1x shell and a flat clearing: the historical 18 MJ
        // structural fixture and lane shoulders are not a stock crater test.
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.course = None;
        layout.units.clear();
        layout.blocks.clear();
        layout.shields.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.airburst_on_target = false;
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        r.aim = Some([200, FLOOR, 336]);
        for _ in 0..600 {
            r.step();
            if r.impact.is_some() && r.ready() {
                break;
            }
        }
        let at = r.impact.expect("the shell never landed");
        let column: Vec<u16> = (0..=FLOOR + 2)
            .map(|y| material(&r.world, [at[0], y, at[2]]))
            .collect();
        eprintln!("impact {at:?} removed {} column {column:?}", r.removed);
        let reach_at = |layer: i32, dx: i32, dz: i32| {
            (1..40)
                .take_while(|&k| material(&r.world, [at[0] + dx * k, layer, at[2] + dz * k]) == 0)
                .count() as i64
        };
        // The widest layer: the rim. The clearing has no shoulders clipping
        // it, so both horizontal axes and all four diagonals are compared.
        let layer = (at[1] - 8..=at[1].min(FLOOR - 1))
            .max_by_key(|&y| reach_at(y, 1, 0) + reach_at(y, -1, 0))
            .unwrap();
        let reach = |dx: i32, dz: i32| reach_at(layer, dx, dz);
        let axes = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| reach(dx, dz) * 1000);
        let diagonals = [(1, 1), (1, -1), (-1, 1), (-1, -1)].map(|(dx, dz)| reach(dx, dz) * 1414);
        let radii: Vec<i64> = axes.into_iter().chain(diagonals).collect();
        let (low, high) = (
            radii.iter().copied().min().unwrap(),
            radii.iter().copied().max().unwrap(),
        );
        eprintln!(
            "crater layer {layer} radii (thousandths): axes {axes:?} diagonals {diagonals:?}"
        );
        assert!(low >= 3000, "no crater to speak of: {radii:?}");
        // One diagonal cell is 1.41 units, so single rays quantise coarsely;
        // the means must agree closely, every ray roughly. Before ADR-274
        // the diagonals ran a quarter longer than the axes.
        let axis = axes.iter().sum::<i64>() / axes.len() as i64;
        let diagonal = diagonals.iter().sum::<i64>() / diagonals.len() as i64;
        assert!(
            (axis - diagonal).abs() * 100 <= axis * 12,
            "the crater is not round: axes {axis} diagonals {diagonal}"
        );
        assert!(high * 100 <= low * 125, "a ray is far off: {radii:?}");
    }
    #[test]
    fn surface_shell_preserves_stock_steel_shielding_and_heavy_blast_wraps_its_edges() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units.truncate(1);
        layout.units[0].at = [300, 16, 336];
        layout.target = [286, 20, 336];
        layout.blocks = vec![modding::range::RangeBlock {
            min: [260, 0, 290],
            max: [269, 64, 382],
            material: 3,
        }];
        let mut stock = config();
        let mut heavy = stock;
        heavy.energy *= 4;
        heavy.material_energy_j *= 4;
        for (c, should_chip) in [(&mut stock, false), (&mut heavy, true)] {
            let mut sim = BlastRange::with_layout(*c, layout.clone()).unwrap();
            let mut steel = 0;
            let mut soil = 0;
            for _ in 0..240 {
                sim.step();
                for &(edit, before) in sim.world.completed() {
                    if edit.mat == 0 {
                        steel += usize::from(before == 3);
                        soil += usize::from(matches!(before, 1 | 7 | 8));
                    }
                }
            }
            assert!(sim.impact.is_some());
            eprintln!(
                "steel cover heavy={should_chip} steel={steel} soil={soil} body={}",
                sim.units[0].removed.len() + sim.units[0].seg_removed.len()
            );
            assert_eq!(
                steel > 0,
                should_chip,
                "count steel separately from adjacent soil"
            );
            assert!(
                soil > 0,
                "the exposed ground must receive the surface pulse"
            );
            // This finite wall has open upper and side edges. A strong
            // exterior pulse can go around them; the stock pulse cannot.
            assert_eq!(
                sim.units[0].removed.len() + sim.units[0].seg_removed.len() > 0,
                should_chip
            );
            assert!(sim.units[0].status.alive);
            assert!(
                !sim.surface_work.is_empty(),
                "the exposed face has no scars"
            );
        }
    }
    /// Trees are matter a tracked hull pushes over (ADR-271): the cut is paid
    /// by the vehicle, the crown falls for free, and nothing is erased.
    /// The default range as the capture script drives it: the player's
    /// tank is sent from its start into the far woods with the patrols
    /// running. Its first turn happens beside two boulders that no planner
    /// sample sees at the heading the executor reaches; it must leave that
    /// spot on its own and arrive (ADR-275).
    #[test]
    fn the_player_tank_reaches_the_far_woods_from_the_start() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        assert!(a.order_move([96, 540]));
        let mut still = 0;
        let mut longest_still = 0;
        let mut last = [a.gun.motion.pos[0], a.gun.motion.pos[2]];
        let mut arrived = None;
        for tick in 0..1500 {
            a.step();
            let m = &a.gun.motion;
            let here = [m.pos[0], m.pos[2]];
            if here == last {
                still += 1;
                longest_still = longest_still.max(still);
            } else {
                still = 0;
            }
            last = here;
            if m.destination.is_none() {
                arrived = Some(tick);
                break;
            }
        }
        eprintln!("arrived {arrived:?} longest stand {longest_still} ticks");
        assert!(
            arrived.is_some(),
            "stuck at {:?} for {longest_still} ticks",
            a.gun.motion.pos
        );
        // Ninety ticks of waiting for the next try (`replan_ticks`) and
        // the slices of the search that follows it (ADR-306).
        assert!(longest_still <= 120, "stood {longest_still} ticks");
    }
    /// One walker alone on the open pad: a body with legs to shoot at.
    fn walker_layout() -> RangeLayout {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.units = vec![modding::range::RangeUnitDef {
            weapon: None,
            allied: false,
            kind: RangeUnitKind::Strider,
            at: [300, FLOOR, 336],
        }];
        layout.blocks.clear();
        layout.airburst_on_target = false;
        if let Some(c) = &mut layout.course {
            c.patrols.clear();
        }
        layout
    }
    /// A walker ordered across the pad with the patrols running.
    fn walking_walker() -> BlastRange {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        a.patrols_running = true;
        let u = &mut a.units[0];
        u.motion.enabled = true;
        u.motion.destination = Some([420, 336]);
        u.motion.path = vec![[420, 336]];
        a
    }
    fn near_v3(a: phys::V3, b: phys::V3, tol: Fx) -> bool {
        a.sub(b).len_sq() < tol.mul(tol)
    }
    /// A parked walker's feet plant at the template's rest ankles and its
    /// leg frames stay the rest frames (ADR-279).
    #[test]
    fn a_parked_walker_plants_its_feet_where_the_template_rests_them() {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        a.patrols_running = true;
        let rest: Vec<_> = a.units[0].seg_frames.iter().map(|f| f.base).collect();
        assert_eq!(a.units[0].motion.feet.len(), 4);
        for _ in 0..30 {
            a.step();
        }
        let u = &a.units[0];
        assert!(u.motion.feet.iter().all(|f| f.planted()));
        for (leg, foot) in u.body.legs.iter().zip(&u.motion.feet) {
            let c = foot.contact.unwrap();
            let ankle = u.pose.world([
                Fx::from_int(i32::from(leg.ankle.0)),
                Fx::from_int(i32::from(leg.ankle.1)),
                Fx::from_int(i32::from(leg.ankle.2)),
            ]);
            assert!(
                near_v3(c.pos, ankle, Fx::from_ratio(1, 2)),
                "{c:?} vs {ankle:?}"
            );
            assert_eq!(c.normal, phys::V3::UP);
        }
        for (f, r) in u.seg_frames.iter().zip(&rest) {
            assert!(
                near_v3(f.base, *r, Fx::from_ratio(1, 2)),
                "{:?} vs {r:?}",
                f.base
            );
        }
    }
    /// A walking walker lifts its feet, and a point of a lifted shin maps
    /// to the shin through the stepped frames but not through the rest
    /// frames (ADR-279).
    #[test]
    fn feet_follow_the_walk_and_a_hit_finds_a_lifted_shin_where_it_is() {
        let mut a = walking_walker();
        let mut found = None;
        for _ in 0..600 {
            a.step();
            let u = &a.units[0];
            for (i, leg) in u.body.legs.iter().enumerate() {
                let Some(c) = u.motion.feet[i].contact else {
                    continue;
                };
                let floor = Fx::from_int(motion::floor(
                    &a.world,
                    c.pos.x.to_int_trunc(),
                    c.pos.z.to_int_trunc(),
                ));
                let rest = Fx::from_int(i32::from(leg.ankle.1));
                if c.pos.y.sub(floor).sub(rest) > Fx::from_int(2) {
                    found = Some(i);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let leg = found.expect("no foot lifted in 600 ticks");
        let u = &a.units[0];
        assert!(!u.motion.feet[leg].planted());
        let shin = u.body.legs[leg].shin as usize;
        let b = &u.body.segments[shin].body;
        let cell = [
            b.vol.nx as usize / 2,
            b.vol.ny as usize / 2,
            b.vol.nz as usize / 2,
        ];
        assert!(b.vol.get(cell[0], cell[1], cell[2]));
        let w = u.seg_frames[shin]
            .world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
        let p = [w.x.to_int_trunc(), w.y.to_int_trunc(), w.z.to_int_trunc()];
        let hit = u.hit_at(p, &u.pose, &u.seg_frames);
        assert_eq!(
            hit.map(|(part, _)| part),
            Some(shin + 1),
            "{hit:?} at {p:?}"
        );
        let rest = crate::damage::segment_frames(
            &u.pose,
            &u.body,
            u.motion.drive.head,
            u.motion.drive.head,
        );
        assert_ne!(
            u.hit_at(p, &u.pose, &rest),
            hit,
            "the lifted leg is not at rest"
        );
    }
    /// Feet in mid-step survive the snapshot: the restored range keeps the
    /// same contacts and frames and walks on tick for tick (ADR-279).
    #[test]
    fn feet_state_round_trips_through_the_snapshot_mid_step() {
        let mut a = walking_walker();
        for _ in 0..150 {
            a.step();
        }
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.units[0].motion.feet, b.units[0].motion.feet);
        for (x, y) in a.units[0].seg_frames.iter().zip(&b.units[0].seg_frames) {
            assert_eq!(x.base, y.base);
            assert_eq!(x.x, y.x);
        }
        assert_eq!(a.state_hash(), b.state_hash());
        for _ in 0..90 {
            a.step();
            b.step();
        }
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(a.units[0].motion.feet, b.units[0].motion.feet);
        assert!(
            a.units[0].motion.pos[0] > Fx::from_int(310),
            "the walker did not walk"
        );
    }
    /// Aim points on a walker parked at the pad, for captures: each leg's
    /// hip mount and outer thigh cell in world units. Also writes
    /// `out/leg-demo.ron`, the same walker with the gun laid on its first
    /// hip, for `capture-range.ps1 -RangePath out/leg-demo.ron`.
    #[test]
    #[ignore]
    fn print_walker_aim_points() {
        let a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        let u = &a.units[0];
        let hip0 = u.body.legs[0].hip;
        let mut demo = walker_layout();
        demo.target = u.world_pos([hip0.0 as usize, hip0.1 as usize, hip0.2 as usize]);
        std::fs::create_dir_all("../../out").ok();
        std::fs::write("../../out/leg-demo.ron", demo.to_ron().unwrap()).expect("demo layout");
        for (i, leg) in u.body.legs.iter().enumerate() {
            let hip = u.world_pos([leg.hip.0 as usize, leg.hip.1 as usize, leg.hip.2 as usize]);
            let thigh = leg.thigh as usize;
            let b = &u.body.segments[thigh].body;
            let cell = [
                b.vol.nx as usize - 2,
                b.vol.ny as usize / 2,
                b.vol.nz as usize / 2,
            ];
            let w = u.seg_frames[thigh]
                .world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
            eprintln!(
                "leg {i}: hip {hip:?} mounts {} thigh cell at [{}, {}, {}]",
                u.segment_mounts(thigh).len(),
                w.x.to_int_trunc(),
                w.y.to_int_trunc(),
                w.z.to_int_trunc()
            );
        }
    }
    /// Writes `out/walk-demo.ron`: the walker on a short out-and-back
    /// patrol at the pad, the target laid on the shin of a leg that is in
    /// the air, on the gun's side of the body, at the tick the bolt lands
    /// (ADR-279). The route's first heading is chosen so that such a leg
    /// exists at the impact tick, then the aim is refined until the impact
    /// maps to that leg. For `capture-range.ps1 -RangePath out/walk-demo.ron
    /// -Weapon energy -Power 500 -View target`.
    #[test]
    #[ignore]
    fn print_walking_leg_demo() {
        // `-Power 500` of the capture script.
        let mut config =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        config.energy = config.energy * 500 / 1000;
        config.material_energy_j = (u64::from(config.material_energy_j) * 500 / 1000) as u32;
        config.gas_pressure_milli = (config.gas_pressure_milli * 500 / 1000).min(10000);
        config.gas_source_radius = config.gas_source_radius * 1500 / 2000;
        let start = [300, 336];
        let mut routes = Vec::new();
        for k in 0..8 {
            let a = fx::angle::FULL / 8 * k;
            routes.push([
                start[0] + Fx::from_int(48).mul(fx::angle::cos(a)).to_int_trunc(),
                start[1] + Fx::from_int(48).mul(fx::angle::sin(a)).to_int_trunc(),
            ]);
        }
        for far in routes {
            let mut demo = walker_layout();
            {
                let c = demo.course.as_mut().unwrap();
                c.min = [150, 250];
                c.max = [500, 450];
                c.ramps.clear();
                c.patrols = vec![modding::range::Patrol {
                    unit: 0,
                    points: vec![start, far, start],
                }];
            }
            demo.target = [start[0], 22, start[1]];
            for round in 0..8 {
                let mut a = BlastRange::with_layout(config, demo.clone()).unwrap();
                let mut impact = None;
                for _ in 0..600 {
                    a.step();
                    if let Some(p) = a.impact {
                        impact = Some((a.impact_tick, p));
                        break;
                    }
                }
                let (tick, p) = impact.expect("no impact");
                let u = &a.units[0];
                let ys: Vec<Fx> = u
                    .motion
                    .feet
                    .iter()
                    .map(|f| f.contact.map_or(Fx::ZERO, |c| c.pos.y))
                    .collect();
                let lowest = ys.iter().copied().fold(Fx::from_int(1000), Fx::min);
                // A leg in the air on the gun's side: nearer the gun than
                // the body's centre, so the bolt meets it first.
                let lifted = u.motion.feet.iter().enumerate().find(|(i, f)| {
                    ys[*i] > lowest.add(Fx::ONE)
                        && f.contact
                            .is_some_and(|c| c.pos.x < u.motion.pos[0].sub(Fx::from_int(3)))
                });
                let lifted = lifted.map(|(i, _)| i);
                let l = lifted.map(|i| u.body.legs[i]);
                // The wave takes the struck cells within the impact tick, so
                // the point is tested against the pristine template in the
                // frames of that tick.
                let pristine = voxel::unit::strider();
                let struck = l.is_some_and(|l| {
                    [
                        Some(l.thigh),
                        Some(l.shin),
                        l.knee_ball,
                        l.ankle_ball,
                        l.foot,
                    ]
                    .into_iter()
                    .flatten()
                    .any(|seg| {
                        let seg = seg as usize;
                        local_in(&pristine.segments[seg].body, p, &u.seg_frames[seg])
                            .is_some_and(|c| pristine.segments[seg].body.vol.get(c[0], c[1], c[2]))
                    })
                });
                let in_root = local_in(&pristine, p, &u.pose)
                    .is_some_and(|c| pristine.vol.get(c[0], c[1], c[2]));
                let shin_world = l.map(|l| {
                    let shin = l.shin as usize;
                    let b = &u.body.segments[shin].body;
                    let cell = [
                        b.vol.nx as usize / 2,
                        b.vol.ny as usize / 2,
                        b.vol.nz as usize / 2,
                    ];
                    u.seg_frames[shin]
                        .world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))))
                });
                for _ in 0..3 {
                    a.step();
                }
                let u = &a.units[0];
                let parts = l.map_or(Vec::new(), |l| {
                    [
                        Some(l.thigh),
                        Some(l.shin),
                        l.knee_ball,
                        l.ankle_ball,
                        l.foot,
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<u8>>()
                });
                let leg_cells = u
                    .seg_removed
                    .iter()
                    .filter(|(seg, _)| parts.contains(seg))
                    .count();
                eprintln!(
                    "route {far:?} round {round}: impact tick {tick} at {p:?} feet {:?} walker {:?} lifted {lifted:?} struck {struck} in root {in_root} leg cells {leg_cells} root {} other segments {}",
                    ys.iter().map(|y| y.to_int_trunc()).collect::<Vec<_>>(),
                    u.at,
                    u.removed.len(),
                    u.seg_removed.len() - leg_cells
                );
                let Some(w) = shin_world else {
                    break;
                };
                if struck && leg_cells > 0 {
                    std::fs::create_dir_all("../../out").ok();
                    std::fs::write("../../out/walk-demo.ron", demo.to_ron().unwrap())
                        .expect("demo layout");
                    eprintln!(
                        "written: route {far:?} target {:?} impact tick {tick}",
                        demo.target
                    );
                    return;
                }
                demo.target = [w.x.to_int_trunc(), w.y.to_int_trunc(), w.z.to_int_trunc()];
            }
        }
        panic!("no route put a lifted gun-side leg under the bolt");
    }
    /// Segment frames sit each pivot on its mount, chain through parents,
    /// and turn turret-mounted parts with the traverse (ADR-278).
    #[test]
    fn segment_frames_sit_on_their_mounts_and_turret_parts_turn_with_the_aim() {
        let body = voxel::unit::tank();
        let base = phys::V3::new(Fx::from_int(100), Fx::from_int(16), Fx::from_int(100));
        let root = crate::damage::Frame::new(&body, base, 0, phys::V3::UP);
        let fx3 = |v: (i16, i16, i16)| {
            [
                Fx::from_int(i32::from(v.0)),
                Fx::from_int(i32::from(v.1)),
                Fx::from_int(i32::from(v.2)),
            ]
        };
        let pivot = |v: (u8, u8, u8)| {
            [
                Fx::from_int(i32::from(v.0)),
                Fx::from_int(i32::from(v.1)),
                Fx::from_int(i32::from(v.2)),
            ]
        };
        let straight = crate::damage::segment_frames(&root, &body, 0, 0);
        let turned = crate::damage::segment_frames(&root, &body, fx::angle::FULL / 4, 0);
        assert_eq!(straight.len(), body.segments.len());
        let mut turret_parts = 0;
        for (i, seg) in body.segments.iter().enumerate() {
            let a = &seg.attach;
            let mount = if a.parent == 0 {
                (if a.turret {
                    crate::damage::turned(&root, 0, 0)
                } else {
                    root
                })
                .world(fx3(a.at))
            } else {
                straight[a.parent as usize - 1].world(fx3(a.at))
            };
            let here = straight[i].world(pivot(a.pivot));
            let d = here.sub(mount);
            assert!(
                d.len_sq() < Fx::from_ratio(1, 1000),
                "segment {i} left its mount"
            );
            let moved = turned[i].base.sub(straight[i].base);
            if a.turret {
                turret_parts += 1;
                // A quarter turn about the root: same distance, right angle.
                let (r0, r1) = (straight[i].base.sub(base), turned[i].base.sub(base));
                assert!(
                    r0.len_sq().sub(r1.len_sq()).abs() < Fx::from_ratio(1, 100),
                    "segment {i} changed its distance to the root"
                );
                let dot = r0.x.mul(r1.x).add(r0.z.mul(r1.z));
                assert!(
                    dot.abs() < Fx::from_ratio(1, 10),
                    "segment {i} did not turn a right angle"
                );
            } else if a.parent == 0 {
                assert_eq!(
                    moved.len_sq(),
                    Fx::ZERO,
                    "hull segment {i} moved with the turret"
                );
            }
        }
        assert!(turret_parts > 0, "the tank has no turret-mounted segment");
    }
    /// A bolt at a walker's thigh lands on the thigh: segment cells go, the
    /// impact maps to that segment, and the wave is priced by its material.
    #[test]
    fn a_bolt_at_a_walker_thigh_takes_thigh_cells() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, walker_layout()).unwrap();
        a.control();
        let thigh = a.units[0].body.legs[0].thigh as usize;
        let cell = {
            let b = &a.units[0].body.segments[thigh].body;
            [
                b.vol.nx as usize - 2,
                b.vol.ny as usize / 2,
                b.vol.nz as usize / 2,
            ]
        };
        assert!(a.units[0].body.segments[thigh]
            .body
            .vol
            .get(cell[0], cell[1], cell[2]));
        let world = a.units[0].seg_frames[thigh]
            .world(cell.map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1, 2))));
        let aim = [world.x, world.y, world.z].map(|v| v.to_int_trunc());
        assert_eq!(a.units[0].hit(aim).map(|(part, _)| part), Some(thigh + 1));
        a.aim = Some(aim);
        for _ in 0..120 {
            a.step();
        }
        assert!(a.refire());
        for _ in 0..200 {
            a.step();
            if a.impact.is_some() {
                break;
            }
        }
        let at = a.impact.expect("the bolt never landed");
        let u = &a.units[0];
        assert!(
            u.seg_removed.iter().any(|(seg, _)| *seg as usize == thigh),
            "no thigh cell was taken: impact {at:?}, removed {:?}",
            u.seg_removed
        );
        assert!(u.seg_removed.iter().all(|(seg, c)| {
            let [x, y, z] = c.map(usize::from);
            !u.body.segments[*seg as usize].body.vol.get(x, y, z)
        }));
        assert!(a.matter.economy.ledger.balanced());
    }
    /// A leg whose hip mount is shot away leaves as one piece: its cells
    /// become a debris chunk with the leg's mass, the ledger balances, and
    /// the body no longer has it.
    #[test]
    fn a_leg_whose_mount_is_gone_falls_off_whole() {
        check_a_leg_whose_mount_is_gone_falls_off_whole(false);
    }
    #[test]
    fn density_a_leg_whose_mount_is_gone_falls_off_whole() {
        check_a_leg_whose_mount_is_gone_falls_off_whole(true);
    }
    fn check_a_leg_whose_mount_is_gone_falls_off_whole(tune_density: bool) {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        if tune_density {
            assert_eq!(
                a.execute_command(battle::commands::Command::TuneMaterial {
                    material: 3,
                    field: battle::commands::MaterialField::Density,
                    value: modding::MAX_DENSITY,
                }),
                battle::commands::Outcome::Applied
            );
        }
        a.control();
        let leg = a.units[0].body.legs[0];
        let thigh = leg.thigh as usize;
        let shin = leg.shin as usize;
        let mounts = a.units[0].segment_mounts(thigh).to_vec();
        assert!(!mounts.is_empty(), "the thigh has no mount");
        let leg_cells: u32 = a.units[0]
            .body
            .segments
            .iter()
            .enumerate()
            .filter(|(i, s)| *i == thigh || s.attach.parent as usize == thigh + 1 || *i == shin)
            .map(|(_, s)| s.body.solid_count())
            .sum();
        let held = a.matter.economy.ledger.held(a.matter.body_container(0));
        // Shoot the mount away by hand, with the accounting a weapon would
        // do for the cells it removes.
        for m in &mounts {
            let [x, y, z] = m.map(usize::from);
            assert!(a.units[0].body.remove(x, y, z));
            a.units[0].removed.push(*m);
        }
        a.matter.annihilate_body(0, mounts.len());
        a.units[0].refresh_damage(0);
        let u = &a.units[0];
        assert!(
            u.seg_gone[thigh] && u.seg_gone[shin],
            "the leg stayed on: {:?}",
            u.seg_gone
        );
        assert!(!u.segment_shed_pending().is_empty());
        let fragments = a.matter.debris.fragments.len();
        a.matter.shed_segments(&mut a.units);
        let u = &a.units[0];
        assert!(
            u.segment_shed_pending().is_empty(),
            "shedding did not finish"
        );
        assert_eq!(u.body.segments[thigh].body.solid_count(), 0);
        assert_eq!(u.body.segments[shin].body.solid_count(), 0);
        let shed: u32 = a.matter.debris.fragments[fragments..]
            .iter()
            .map(|f| {
                assert!(f.chunk.is_some(), "a shed segment lost its shape");
                f.count
            })
            .sum();
        assert!(shed >= leg_cells, "shed {shed} of {leg_cells} leg cells");
        assert!(a.matter.economy.ledger.balanced());
        let amount = 785;
        assert_eq!(
            a.matter.economy.ledger.held(a.matter.body_container(0)),
            held - (u64::from(shed) + mounts.len() as u64) * amount
        );
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(b.units[0].seg_gone, a.units[0].seg_gone);
    }
    /// A leg that fell off carries nothing (ADR-280): the walker stands on
    /// three feet, sinks, and leans towards the missing corner.
    #[test]
    fn a_lost_leg_carries_nothing_and_the_hull_leans_over_it() {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        a.control();
        for _ in 0..30 {
            a.step();
        }
        let level = a.units[0].motion.hull;
        assert!(a.units[0].motion.feet.iter().all(|f| f.planted()));
        let leg = a.units[0].body.legs[0];
        let thigh = leg.thigh as usize;
        let mounts = a.units[0].segment_mounts(thigh).to_vec();
        for m in &mounts {
            let [x, y, z] = m.map(usize::from);
            assert!(a.units[0].body.remove(x, y, z));
            a.units[0].removed.push(*m);
        }
        a.matter.annihilate_body(0, mounts.len());
        a.units[0].refresh_damage(0);
        assert!(a.units[0].seg_gone[thigh]);
        assert_eq!(a.units[0].motion.legs_lost, [true, false, false, false]);
        for _ in 0..90 {
            a.step();
        }
        let u = &a.units[0];
        let hull = u.motion.hull;
        // Leg 0 hangs at the hull's `-x, -z` corner in the hull frame; with
        // the hull heading `+x` those are world axes too. The corner sinks,
        // and the hull's normal leans towards the sunk corner.
        assert_eq!(u.motion.drive.head, 0);
        assert!(
            hull.y < level.y.sub(Fx::from_ratio(1, 10)),
            "did not sink: {hull:?}"
        );
        assert!(
            hull.up.x < Fx::from_ratio(-1, 200) && hull.up.z < Fx::from_ratio(-1, 200),
            "did not lean over the lost leg: {:?}",
            hull.up
        );
        assert!(hull.load > Fx::ZERO);
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(b.units[0].motion.legs_lost, a.units[0].motion.legs_lost);
    }
    /// Severing a thin slice breaks a leg even when most of its metal
    /// remains. It leaves the skeleton and becomes independent debris.
    #[test]
    fn a_leg_cut_through_its_shin_detaches_though_most_of_it_stands() {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        a.control();
        for _ in 0..30 {
            a.step();
        }
        let leg = a.units[0].body.legs[1];
        let shin = leg.shin as usize;
        let (nx, ny, nz) = {
            let b = &a.units[0].body.segments[shin].body;
            (b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize)
        };
        let cut = nx / 2;
        let mut taken = 0;
        for z in 0..nz {
            for y in 0..ny {
                if a.units[0].body.segments[shin].body.remove(cut, y, z) {
                    a.units[0]
                        .seg_removed
                        .push((shin as u8, [cut as u8, y as u8, z as u8]));
                    taken += 1;
                }
            }
        }
        assert!(taken > 0 && taken < 60, "the cut took {taken} cells");
        a.matter.annihilate_body(0, taken);
        a.units[0].refresh_damage(0);
        let u = &a.units[0];
        assert!(u.seg_gone[shin], "severed shin stayed on the skeleton");
        assert_eq!(u.motion.legs_lost, [false, true, false, false]);
        assert!(u.status.alive);
    }
    /// A dead walker folds every leg and comes down on them (ADR-304): a
    /// treble bolt into its core kills it, and within three seconds its
    /// hull sits well below where it stood.
    #[test]
    fn a_dead_walker_folds_its_legs_and_comes_down() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.energy *= 3;
        // No `control()`: it would silence the gun of a range nobody plays.
        let mut a = BlastRange::with_layout(c, walker_layout()).unwrap();
        let core = {
            let u = &a.units[0];
            let (x, y, z) = u.body.core;
            let half = usize::from(u.body.core_size) / 2;
            u.world_pos([
                usize::from(x) + half,
                usize::from(y) + half,
                usize::from(z) + half,
            ])
        };
        a.aim = Some(core);
        for _ in 0..30 {
            a.step();
        }
        let level = a.units[0].motion.hull.y;
        let floor = a.units[0].motion.pos[1];
        let mut dead = None;
        for _ in 0..400 {
            a.step();
            if !a.units[0].status.alive {
                dead = Some(a.tick);
                break;
            }
        }
        dead.expect("the bolt did not kill the walker");
        assert!(
            a.units[0].motion.legs_buckled.iter().all(|b| *b),
            "a dead walker's legs did not all fold: {:?}",
            a.units[0].motion.legs_buckled
        );
        // Folded by death, not by broken links: the snapshot still loads
        // and replays bit for bit.
        let mut b = BlastRange::restore(a.config, &a.snapshot())
            .expect("the snapshot of a dead walker does not load");
        for _ in 0..30 {
            a.step();
            b.step();
        }
        assert_eq!(
            a.state_hash(),
            b.state_hash(),
            "the restored walker diverged"
        );
        for _ in 0..90 {
            a.step();
        }
        let u = &a.units[0];
        let drop = level.sub(u.motion.hull.y);
        assert!(
            drop > level.sub(floor).mul(Fx::from_ratio(2, 5)),
            "the hull did not come down: stood {level:?} over {floor:?}, now {:?}; pos={:?} floors={:?} root_low={:?} clearance={:?}",
            u.motion.hull.y, u.motion.pos, u.motion.floors,
            (0..u.body.vol.ny as usize).find(|&y| (0..u.body.vol.nz as usize).any(|z| u.body.vol.col(y,z).iter().any(|b| *b != 0))),
            u.motion.chassis.clearance_cm
        );
    }

    #[test]
    fn a_dead_spider_comes_down_without_upward_pop_or_skyward_shins() {
        let mut layout = walker_layout();
        layout.clear_min = [160, 160];
        layout.clear_max = [560, 520];
        if let Some(c) = &mut layout.course {
            c.ramps.clear();
        }
        layout.units[0].kind = RangeUnitKind::Spider;
        layout.units[0].at = [336, FLOOR, 336];
        let mut a = BlastRange::with_layout(config(), layout).unwrap();
        a.control();
        a.patrols_running = true;
        {
            let u = &mut a.units[0];
            u.motion.enabled = true;
            u.motion.destination = Some([450, 336]);
            u.motion.path = vec![[450, 336]];
        }
        for _ in 0..25 {
            a.step();
        }
        let standing_y = a.units[0].motion.hull.y;
        {
            let mut taken = 0usize;
            {
                let u = &mut a.units[0];
                // Simulate an under-belly lethal battle wave injecting +4.0 units/s
                // upward hull velocity immediately before core destruction.
                u.motion.hull.vy = Fx::from_int(4);
                let (cx, cy, cz) = u.body.core;
                let cs = usize::from(u.body.core_size);
                for dz in 0..cs {
                    for dy in 0..cs {
                        for dx in 0..cs {
                            let (x, y, z) = (
                                usize::from(cx) + dx,
                                usize::from(cy) + dy,
                                usize::from(cz) + dz,
                            );
                            if u.body.remove(x, y, z) {
                                u.removed.push([x as u8, y as u8, z as u8]);
                                taken += 1;
                            }
                        }
                    }
                }
                u.revision = u.removed.len() as u64;
            }
            a.matter.annihilate_body(0, taken);
            a.units[0].refresh_damage(0);
        }
        assert!(!a.units[0].status.alive);
        assert!(a.units[0].motion.hull.vy <= Fx::ZERO);

        let mut prev_y = standing_y;
        let mut restored = None;
        for step_idx in 0..60 {
            if step_idx == 25 {
                // Strip remaining root voxels to exercise the `low == None`
                // full-carapace detachment path (`ride_now` fallback belly).
                for w in &mut a.units[0].body.vol.cols {
                    *w = 0;
                }
            }
            a.step();
            if step_idx == 8 {
                restored = Some(
                    BlastRange::restore(a.config, &a.snapshot())
                        .expect("dead spider snapshot loads"),
                );
            } else if let Some(b) = restored.as_mut() {
                b.step();
                if step_idx < 24 {
                    assert_eq!(
                        a.state_hash(),
                        b.state_hash(),
                        "restored dead spider diverged at step {step_idx}"
                    );
                }
            }
            let u = &a.units[0];
            assert!(
                u.motion.hull.y <= prev_y.add(Fx::from_ratio(1, 20)),
                "dead spider hull popped upward at step {step_idx}: prev={prev_y:?}, cur={:?}, vy={:?}",
                u.motion.hull.y,
                u.motion.hull.vy
            );
            prev_y = u.motion.hull.y;
            let root = u.motion.frame(&u.body);
            for (li, (rig, foot)) in u
                .motion
                .rigs()
                .iter()
                .zip(u.motion.feet.iter())
                .enumerate()
            {
                if u.motion.legs_lost[li] {
                    continue;
                }
                let c = foot.contact.expect("folded spider foot has contact");
                let d = c.pos.sub(root.base);
                let loc = crate::damage::V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                let pose = rig.solve_contact(loc);
                let knee_w = root
                    .base
                    .add(root.x.scale(pose.knee.x))
                    .add(root.y.scale(pose.knee.y))
                    .add(root.z.scale(pose.knee.z));
                let ankle_w = root
                    .base
                    .add(root.x.scale(pose.ankle.x))
                    .add(root.y.scale(pose.ankle.y))
                    .add(root.z.scale(pose.ankle.z));
                assert!(
                    ankle_w.y <= knee_w.y.add(Fx::from_ratio(1, 5)),
                    "dead spider leg {li} twisted skyward at step {step_idx}: ankle_y={:?} > knee_y={:?}",
                    ankle_w.y,
                    knee_w.y
                );
            }
        }
        assert!(
            standing_y.sub(a.units[0].motion.hull.y) > Fx::from_int(20),
            "dead spider hull did not settle down: stood={standing_y:?}, end={:?}",
            a.units[0].motion.hull.y
        );
    }
    /// A leg whose thigh and shin lost more than half their cells buckles
    /// (ADR-281, ADR-288): it folds on its foot, carries nothing, the
    /// walker sinks and leans over it, and the snapshot keeps the fold.
    #[test]
    fn a_leg_that_lost_more_than_half_its_cells_buckles() {
        let mut a = BlastRange::with_layout(config(), walker_layout()).unwrap();
        a.control();
        for _ in 0..30 {
            a.step();
        }
        let level = a.units[0].motion.hull;
        let leg = a.units[0].body.legs[0];
        let thigh = leg.thigh as usize;
        let shin = leg.shin as usize;
        // Thin but continuous beams still join each link's endpoints.
        let mut taken = 0;
        for seg in [thigh, shin] {
            let cells: Vec<[usize; 3]> = {
                let b = &a.units[0].body.segments[seg].body;
                let (nx, ny, nz) = (b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize);
                let mut cells = Vec::new();
                for z in 0..nz {
                    for y in 0..ny {
                        for x in 0..nx {
                            if b.vol.get(x, y, z) {
                                cells.push([x, y, z]);
                            }
                        }
                    }
                }
                cells
            };
            for c in &cells {
                if c[1] >= 2 || c[2] >= 2 {
                    assert!(a.units[0].body.segments[seg].body.remove(c[0], c[1], c[2]));
                    a.units[0].seg_removed.push((seg as u8, c.map(|v| v as u8)));
                    taken += 1;
                }
            }
        }
        a.matter.annihilate_body(0, taken);
        a.units[0].refresh_damage(0);
        let u = &a.units[0];
        assert!(!u.seg_gone[thigh], "the leg fell off instead of buckling");
        assert_eq!(u.motion.legs_buckled, [true, false, false, false]);
        assert_eq!(u.motion.legs_lost, [false; 4]);
        for _ in 0..90 {
            a.step();
        }
        let u = &a.units[0];
        let hull = u.motion.hull;
        assert!(
            hull.y < level.y.sub(Fx::from_ratio(1, 10)),
            "did not sink: {hull:?}"
        );
        assert!(
            hull.up.x < Fx::from_ratio(-1, 200) && hull.up.z < Fx::from_ratio(-1, 200),
            "did not lean over the buckled leg: {:?}",
            hull.up
        );
        let c = u.motion.feet[0].contact.unwrap();
        // Folded on its foot: on the ground, drawn in under the hip; both
        // measured from the hip's projection at ankle height.
        let under = u.pose.world([
            Fx::from_int(i32::from(leg.hip.0)),
            Fx::from_int(i32::from(leg.ankle.1)),
            Fx::from_int(i32::from(leg.hip.2)),
        ]);
        let rest = u.pose.world([
            Fx::from_int(i32::from(leg.ankle.0)),
            Fx::from_int(i32::from(leg.ankle.1)),
            Fx::from_int(i32::from(leg.ankle.2)),
        ]);
        let on_ground = Fx::from_int(FLOOR + i32::from(leg.ankle.1));
        assert!(
            (c.pos.y.sub(on_ground)).abs() < Fx::from_ratio(1, 2),
            "foot off the ground: {c:?}"
        );
        let flat =
            |p: phys::V3| phys::V3::new(p.x.sub(under.x), Fx::ZERO, p.z.sub(under.z)).len_sq();
        assert!(
            flat(c.pos) < flat(rest).div(Fx::from_int(4)),
            "not drawn in: {c:?}"
        );
        // The folded leg's frames follow the fold: the shin's base, the knee,
        // left its rest place.
        let rest = crate::damage::segment_frames(
            &u.pose,
            &u.body,
            u.motion.drive.head,
            u.motion.drive.head,
        );
        let moved = u.seg_frames[shin].base.sub(rest[shin].base).len_sq().sqrt();
        assert!(moved > Fx::ONE, "the shin stayed at rest: moved {moved:?}");
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(
            b.units[0].motion.legs_buckled,
            a.units[0].motion.legs_buckled
        );
        assert!(a.matter.economy.ledger.balanced());
    }
    /// A material shell keeps large connected fragments alongside chips.
    #[test]
    fn shell_throws_a_mix_of_connected_sizes_and_restores_it() {
        {
            let config = config();
            let mut range = BlastRange::new(config);
            let (mut large, mut small) = (false, false);
            for _ in 0..400 {
                range.step();
                for f in &range.matter.debris.fragments {
                    if f.chunk.is_some() || f.resting {
                        continue;
                    }
                    large |= f.count > 8;
                    small |= f.count <= 4;
                    assert_eq!(crate::burst::shape_components(f.shape, f.side), [f.shape]);
                }
            }
            assert!(
                large && small,
                "missing mixed sizes: large={large}, small={small}"
            );
            assert!(range.matter.economy.ledger.balanced());
            let restored = BlastRange::restore(range.config, &range.snapshot()).unwrap();
            assert_eq!(range.state_hash(), restored.state_hash());
        }
    }
    /// The annihilation bolt (ADR-285) takes matter whatever its strength
    /// and leaves no debris: everything it removes goes to the annihilation
    /// sink, and the ledger still balances.
    #[test]
    fn the_annihilation_bolt_leaves_no_debris_and_sinks_what_it_takes() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/anni-cannon.ron")).unwrap();
        assert_eq!(c.material_energy_j, 0);
        assert_eq!(c.heat_units, 0);
        assert_eq!(c.soil_resistance, c.steel_resistance);
        let mut a = BlastRange::new(c);
        for _ in 0..300 {
            a.step();
        }
        assert!(a.impact.is_some(), "the bolt never landed");
        assert!(a.removed > 0, "the bolt took nothing");
        assert!(
            a.matter
                .economy
                .ledger
                .sunk(crate::matter::Sink::Annihilation)
                > 0
        );
        assert!(
            a.matter.debris.fragments.iter().all(|f| f.chunk.is_some()),
            "an annihilating bolt threw loose pieces"
        );
        assert!(a.matter.economy.ledger.balanced());
    }
    /// A shell landing beside a parked tank on the range shoves it, hops
    /// it, and the snapshot mid-shove restores tick for tick (ADR-286).
    #[test]
    fn a_shell_beside_a_target_shoves_it_and_the_snapshot_keeps_the_shove() {
        let mut layout = walker_layout();
        layout.units = vec![modding::range::RangeUnitDef {
            weapon: None,
            allied: false,
            kind: RangeUnitKind::Tank,
            at: [300, FLOOR, 336],
        }];
        layout.target = [286, 20, 336];
        let mut charge = config();
        // Keep this historical shove's 18 MJ body budget under the 40/60 split.
        charge.material_energy_j = 45_000_000;
        let mut a = BlastRange::with_layout(charge, layout).unwrap();
        assert!(a.config.hull_impulse_milli > 0, "the shell must push");
        let start = a.units[0].motion.pos;
        let mut impact = None;
        for _ in 0..300 {
            a.step();
            if a.impact.is_some() {
                impact = Some(a.tick);
                break;
            }
        }
        impact.expect("no impact");
        // The push arrives with the wave, a few ticks after the impact,
        // and only once the wave has pressed on the body (ADR-297).
        let mut pushed = false;
        for _ in 0..8 {
            a.step();
            pushed |= a.units[0].motion.shove.len_sq() > Fx::ZERO;
        }
        assert!(pushed, "no shove from the wave");
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.units[0].motion.shove, b.units[0].motion.shove);
        let level = a.units[0].motion.hull.y;
        let mut hopped = Fx::ZERO;
        for _ in 0..90 {
            a.step();
            b.step();
            hopped = hopped.max(a.units[0].motion.hull.y.sub(level));
        }
        assert_eq!(a.state_hash(), b.state_hash());
        let u = &a.units[0];
        assert!(
            u.motion.pos[0].sub(start[0]) > Fx::ONE,
            "the tank did not move: {:?} from {start:?}",
            u.motion.pos
        );
        assert!(
            hopped > Fx::from_ratio(1, 10),
            "the tank did not hop: {hopped:?}"
        );
        assert_eq!(u.motion.shove, phys::V3::ZERO);
    }
    #[test]
    fn a_strong_shell_under_the_tanks_nose_pushes_it_out_and_it_lands() {
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
                .unwrap();
        layout.units = vec![modding::range::RangeUnitDef {
            weapon: None,
            allied: false,
            kind: RangeUnitKind::Tank,
            at: [359, FLOOR, 312],
        }];
        layout.target = [329, FLOOR + 4, 312];
        layout.blocks.clear();
        layout.airburst_on_target = false;
        if let Some(course) = &mut layout.course {
            course.patrols.clear();
        }
        let mut charge = config();
        // Keep this historical shove's 18 MJ body budget under the 40/60 split.
        charge.material_energy_j = 45_000_000;
        charge.energy *= 4;
        let mut a = BlastRange::with_layout(charge, layout).unwrap();
        for _ in 0..300 {
            a.step();
            if a.impact.is_some() {
                break;
            }
        }
        assert!(a.impact.is_some());
        let start = a.units[0].motion.pos;
        let level = a.units[0].motion.hull.y;
        let mut rise = Fx::ZERO;
        for _ in 0..150 {
            a.step();
            rise = rise.max(a.units[0].motion.hull.y.sub(level));
        }
        let u = &a.units[0];
        assert!(u.status.alive);
        assert!(u.motion.pos[0].sub(start[0]) > Fx::from_int(10));
        assert!(
            rise > Fx::from_ratio(1, 2) && rise < Fx::from_int(3),
            "rise {rise:?}"
        );
        assert!(u.motion.hull.y.sub(level).abs() < Fx::from_ratio(1, 5));
        assert_eq!(u.motion.shove, phys::V3::ZERO);
    }
    /// Steel heated to its melting point runs off as a piece of steel
    /// (ADR-290): the cell is gone, the debris holds its matter, the ledger
    /// balances, and the count survives the snapshot; soil never melts.
    #[test]
    fn heated_steel_melts_into_debris_and_soil_does_not() {
        let mut a = BlastRange::new(config());
        // Isolate fragment fallback. Default viscous melting has its own tests.
        a.matter.legacy_melt_for_test();
        let steel = a.matter.economy.mats.get(3).expect("range steel");
        assert!(steel.melt > 0 && steel.kindling == 0);
        assert_eq!(a.matter.economy.mats.get(1).map(|d| d.melt), Some(0));
        // A steel cell of the target wall and a soil cell of the pad.
        let mut wall = None;
        for x in (TARGET[0] - 30)..(TARGET[0] + 30) {
            for y in FLOOR..(FLOOR + 30) {
                for z in (TARGET[2] - 30)..(TARGET[2] + 30) {
                    if material(&a.world, [x, y, z]) == 3 {
                        wall = Some([x as u32, y as u32, z as u32]);
                    }
                }
            }
        }
        let wall = wall.expect("no steel near the target");
        let mut soil = None;
        for x in (TARGET[0] - 120)..(TARGET[0] - 40) {
            for y in (FLOOR - 6)..FLOOR {
                for z in (TARGET[2] - 30)..(TARGET[2] + 30) {
                    if material(&a.world, [x, y, z]) == 1 {
                        soil = Some([x as u32, y as u32, z as u32]);
                    }
                }
            }
        }
        let soil = soil.expect("no soil near the target");
        a.heat.add(&a.world, wall, steel.melt);
        a.heat.add(&a.world, soil, 100_000);
        let pieces = a.matter.debris.fragments.len();
        for _ in 0..4 {
            a.step();
        }
        assert_eq!(
            material(&a.world, wall.map(|v| v as i32)),
            0,
            "the steel stood"
        );
        assert_eq!(
            material(&a.world, soil.map(|v| v as i32)),
            1,
            "the soil melted"
        );
        assert_eq!(a.heat.melted_total, 1);
        // The ground is not enumerated: it reveals the cell's matter and
        // hands it to the piece, which holds exactly one voxel of steel.
        let mut steel_pieces = 0;
        let mut steel_matter = 0;
        for f in &a.matter.debris.fragments[pieces..] {
            if f.material == 3 && f.chunk.is_none() {
                steel_pieces += 1;
                steel_matter += a.matter.economy.ledger.held(f.held);
            }
        }
        assert_eq!(steel_pieces, 1, "steel pieces");
        assert_eq!(steel_matter, a.matter.economy.per_voxel(3));
        assert!(a.matter.economy.ledger.balanced());
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(b.heat.melted_total, 1);
    }
    /// A resting heap of `cells` concrete cells `mm` millimetres wide,
    /// dropped onto the floor below `at`, its matter taken from the
    /// ground. Through the emitter, so that the piece has an id a save
    /// accepts; the container holds a voxel's worth per cell, as a
    /// snapshot of the range requires.
    pub(super) fn drop_heap(a: &mut BlastRange, at: [i32; 3], mm: u16, cells: u64) {
        let volume = cells * u64::from(mm).pow(3) / u64::from(voxel::unit::WORLD_MM).pow(3);
        let held = a
            .matter
            .economy
            .ledger
            .create(crate::matter::Kind::Debris, 0, u64::MAX);
        let amount = a.matter.economy.per_voxel(2) * cells;
        let ground = a.matter.economy.ground;
        a.matter.economy.ledger.reveal(ground, amount);
        a.matter.economy.ledger.transfer(ground, held, amount);
        let mut f = crate::burst::Fragment {
            id: 0,
            position: phys::V3::new(
                Fx::from_int(at[0]),
                Fx::from_int(at[1]),
                Fx::from_int(at[2]),
            ),
            velocity: phys::V3::ZERO,
            material: 2,
            paint: None,
            mm,
            basis: [phys::V3::ZERO; 3],
            mass_g: 2400 * volume,
            count: cells as u32,
            shape: 0,
            side: 4,
            chunk: None,
            held,
            resting: true,
        };
        crate::burst::heap(&mut f, &a.world);
        let tuning = a.matter.tuning;
        a.matter
            .debris
            .emit_body_fragment(f, phys::V3::ZERO, 0, &tuning);
    }
    /// The covered range, quiet: no patrols, no round.
    fn quiet_cover() -> BlastRange {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.patrols_running = false;
        a.fire_tick = u32::MAX;
        a
    }
    /// **A move ordered right after a restore plans over the same rubble**
    /// (ADR-426). The rubble map is derived and not saved; the restored
    /// range held none until its next step, and a command given in between
    /// planned over bare ground where the continuing run drove around the
    /// heap.
    #[test]
    fn support_identity_events_do_not_invalidate_unchanged_navigation_heights() {
        let mut a=BlastRange::new(config());a.patrols_running=false;
        drop_heap(&mut a,[GUN[0]+64,FLOOR,GUN[2]+64],500,32);
        a.world_changed=nav::vehicle::Changed::default();
        a.refresh_rubble(&|_,_|{},&mut |_|{});
        assert!(!a.rubble.is_empty());
        assert!(a.refresh_rubble(&|_,_|{},&mut |_|{}).is_empty());
        assert!(a.rubble.support_changes().is_empty());
        a.matter.debris.fragments[0].id+=1;
        let nav=a.refresh_rubble(&|_,_|{},&mut |_|{});
        assert!(nav.is_empty(),"a same-height identity event must not discard route/floor memoization");
        assert!(!a.rubble.support_changes().is_empty(),"the same event must still reach soles");
    }
    #[test]
    fn support_range_snapshot_preserves_ready_carrier_and_wake_recovery() {
        let dump=|stage:&str,range:&BlastRange| {
            if let Ok(folder)=std::env::var("RTS_SUPPORT_CAPTURE_DIR") {
                let folder=std::path::PathBuf::from(folder);std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join(format!("{stage}.bin")),range.snapshot()).unwrap();
            }
        };
        let mut layout=modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
        layout.size=[2048,512,2048];layout.clear_max=[2048,2048];layout.blocks.clear();
        let course=layout.course.as_mut().unwrap();course.max=[2008,2008];course.ramps.clear();course.patrols.clear();
        layout.units=vec![modding::range::RangeUnitDef{kind:modding::range::RangeUnitKind::Commander,at:[1024,56,1024],allied:true,weapon:None}];
        let mut a=BlastRange::with_layout(config(),layout).unwrap();a.set_physics_workers(1);a.set_navigation_workers(1);
        a.start_free_control().unwrap();
        for dx in [-40,0,40] {for dz in [-40,0,40] {drop_heap(&mut a,[1024+dx,16,1024+dz],1000,64);}}
        for _ in 0..8 {a.step();}
        assert!(a.units[0].motion.feet.iter().all(|f|f.ready() && f.support.source.is_some_and(|s|s.kind==1)),"the fixture must actually use the resting carrier");
        dump("carrier-ready",&a);
        let mut last=("none",0,None);
        let b=BlastRange::restore_observed(a.config,&a.snapshot(),|stage,offset,n|last=(stage,offset,n));
        let mut b=b.unwrap_or_else(||panic!("ready-carrier restore stopped at {last:?}"));assert_eq!(a.state_hash(),b.state_hash());
        for range in [&mut a,&mut b] {
            for f in &mut range.matter.debris.fragments {f.resting=false;f.velocity.x=Fx::ONE;}
        }
        for tick in 0..4 {
            a.step();b.step();assert_eq!(a.state_hash(),b.state_hash(),"wake restore {tick}");
            if a.units[0].motion.feet.iter().any(|f|f.support.reason==crate::gait::SupportReason::Moving && !f.ready()) {
                break;
            }
        }
        assert!(a.units[0].motion.feet.iter().any(|f|f.support.reason==crate::gait::SupportReason::Moving && !f.ready()),"wake must reach the actual feet");
        dump("carrier-wake",&a);
        let mut c=BlastRange::restore(a.config,&a.snapshot()).unwrap();assert_eq!(a.state_hash(),c.state_hash());
        for tick in 0..8 {a.step();c.step();assert_eq!(a.state_hash(),c.state_hash(),"recovery restore {tick}");}
        dump("carrier-recovery",&a);
    }
    #[test]
    fn a_move_ordered_after_a_restore_sees_the_same_rubble() {
        let mut a = BlastRange::new(config());
        a.patrols_running = false;
        let belt = a.gun.motion.shape(&a.gun.body).support[1];
        // Half-metre cells: a heap taller than the belt's step.
        drop_heap(&mut a, [GUN[0] + 30, FLOOR, GUN[2] + belt], 500, 32);
        a.step();
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        b.use_full_rubble_print(true);
        let goal = [GUN[0] + 60, GUN[2]];
        assert!(a.order_move(goal));
        assert!(b.order_move(goal));
        for tick in 0..120 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "diverged at {tick}");
            assert_eq!(a.rubble_print, b.rubble_print, "print at {tick}");
        }
    }
    /// **A search in flight forgets what it probed when the rubble
    /// changes** (ADR-426). A heap coming to rest raises floors without a
    /// world edit: the continuing run kept the floors it had probed where
    /// the restored run, with no memo, asked afresh and met the heap.
    #[test]
    fn a_heap_landing_under_a_search_in_flight_is_seen_by_both_runs() {
        for z in (346..=436).step_by(10) {
            let mut a = quiet_cover();
            assert!(fine_order(&mut a, [128, 470]), "the order was refused");
            assert!(a.gun.motion.searching(), "the route was found at once");
            drop_heap(&mut a, [128, 16, z], 500, 32);
            let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
            for tick in 0..40 {
                a.step();
                b.step();
                assert_eq!(
                    a.state_hash(),
                    b.state_hash(),
                    "heap at z {z}: diverged at {tick}"
                );
            }
        }
    }
    /// **Whether the rubble changed reads the same after a restore**
    /// (ADR-426). A search that forgets restarts its pending runs; the
    /// restored run found its unsaved map empty, took standing rubble for
    /// new and restarted where the continuing run walked on.
    #[test]
    fn a_search_restored_over_standing_rubble_walks_on_unchanged() {
        let mut a = quiet_cover();
        drop_heap(&mut a, [100, 16, 300], 500, 32);
        a.step();
        assert!(!a.rubble.is_empty(), "the heap is not rubble");
        // Around the wall: a search of many slices.
        assert!(fine_order(&mut a, [450, 336]), "the order was refused");
        assert!(a.gun.motion.searching(), "the route was found at once");
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        b.use_full_rubble_print(true);
        for tick in 0..40 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "diverged at {tick}");
            assert_eq!(a.rubble_print, b.rubble_print, "print at {tick}");
        }
    }
    /// **Edits far from a search leave it alone** (ADR-427). Any applied
    /// edit used to restart every unfinished check, so a check longer than
    /// a tick's slice never finished while something was dug each tick
    /// anywhere on the map. Only a change on a page the check has read
    /// restarts it now.
    #[test]
    fn a_search_finishes_while_the_far_side_of_the_map_is_dug() {
        fn answer(dig: bool) -> (u32, Vec<[i32; 2]>) {
            let mut a = quiet_cover();
            assert!(fine_order(&mut a, [128, 470]), "the order was refused");
            let mut ticks = 0;
            while a.gun.motion.searching() && ticks < 400 {
                if dig {
                    let x = 600 - ticks % 16;
                    a.world.queue_edit(voxel::world::Edit::dig(x, 15, 600));
                }
                a.step();
                if dig {
                    assert!(!a.world.edits().is_empty(), "nothing was dug at {ticks}");
                }
                ticks += 1;
            }
            (ticks, a.gun.motion.path.clone())
        }
        let (quiet, path) = answer(false);
        assert!(quiet > 0 && !path.is_empty(), "no route to the woods");
        let (busy, busy_path) = answer(true);
        assert_eq!(busy, quiet, "digging far away delayed the answer");
        assert_eq!(busy_path, path);
    }
    /// A search restored while the world changes near it and far from it
    /// walks on as the continuing one (ADR-427): the pages the last drain
    /// touched are in the snapshot.
    #[test]
    fn a_search_restored_while_digging_near_and_far_answers_the_same() {
        fn dig(r: &mut BlastRange, tick: u32) {
            r.world
                .queue_edit(voxel::world::Edit::dig(600 - tick % 16, 15, 600));
            if tick % 2 == 1 {
                r.world
                    .queue_edit(voxel::world::Edit::dig(170 + tick % 8, 15, 360));
            }
        }
        let mut a = quiet_cover();
        // This regression needs an unfinished frontier, not a route that the
        // current faster startup can finish before the checkpoint. Use the
        // normal scheduler with a deliberately tiny deterministic test share.
        a.navigation.search_nodes_per_tick = 1;
        a.gun.motion.defer_fine(true);
        assert!(fine_order(&mut a, [450, 336]), "the order was refused");
        a.gun.motion.defer_fine(false);
        a.gun.motion.set_global_search_limit(0);
        // The last drain before the snapshot digs near the search too.
        for tick in 0..4 {
            dig(&mut a, tick);
            a.step();
        }
        assert!(a.gun.motion.searching(), "the search ended early");
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        b.navigation.search_nodes_per_tick = 1;
        b.gun.motion.set_global_search_limit(0);
        b.use_full_rubble_print(true);
        for tick in 4..60 {
            dig(&mut a, tick);
            dig(&mut b, tick);
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "diverged at {tick}");
            assert_eq!(a.rubble_print, b.rubble_print, "print at {tick}");
        }
    }
    /// **A snapshot with a round flight cannot hold is refused**
    /// (ADR-459). A corrupt place or speed of the gun's shell or of a
    /// stream round, or a corrupt aim, overflowed the dome and body tests
    /// or swept a billion steps a tick; the restore now answers `None`.
    #[test]
    fn collapse_diagnostics_do_not_change_save_or_authoritative_hash() {
        let mut r = BlastRange::new(config());
        let saved = r.snapshot();
        let hash = r.state_hash();
        r.verify_collapse_frontier_reuse(true);
        r.use_full_rubble_print(true);
        r.rubble_print_work = nav::vehicle::RubblePrintWork {
            changed_columns: usize::MAX,
            dirty_pages: usize::MAX,
            hashed_columns: usize::MAX,
            full_builds: usize::MAX,
        };
        r.collapse_work = CollapseWork {
            fresh_edits: usize::MAX,
            queued: usize::MAX,
            submitted: usize::MAX,
            blocked_by: 7,
            blocked_ticks: u32::MAX,
            gather_candidates: usize::MAX,
            gather_buffer_peak: usize::MAX,
            frontier_walks: usize::MAX,
            frontier_reuses: usize::MAX,
        };
        assert_eq!(r.snapshot(), saved);
        assert_eq!(r.state_hash(), hash);
        let restored = BlastRange::restore(r.config, &saved).unwrap();
        assert_eq!(restored.collapse_work, CollapseWork::default());
        assert!(!restored.full_rubble_print);
        assert_eq!(restored.rubble_print_work, Default::default());
        assert_eq!(restored.state_hash(), hash);
    }

    #[test]
    fn rubble_scratch_does_not_change_save_hash_or_restore() {
        let mut range = quiet_cover();
        drop_heap(&mut range, [GUN[0] + 30, FLOOR, GUN[2]], 100, 32);
        let saved = range.snapshot();
        let hash = range.state_hash();
        let mut scratch = crate::burst::RubbleScratch::default();
        for _ in 0..3 {
            assert_eq!(
                range.current_rubble_with_scratch(&mut scratch, &|_, _| {}),
                range.current_rubble()
            );
        }
        range.rubble_scratch = scratch;
        assert_eq!(range.snapshot(), saved);
        assert_eq!(range.state_hash(), hash);
        let mut restored = BlastRange::restore(range.config, &saved).unwrap();
        for _ in 0..3 {
            range.step();
            restored.step();
            assert_eq!(range.snapshot(), restored.snapshot());
            assert_eq!(range.rubble, restored.rubble);
        }
    }

    #[test]
    fn equal_rubble_retains_its_map_and_changes_still_refresh_after_restore() {
        let mut range = quiet_cover();
        drop_heap(&mut range, [100, FLOOR, 300], 500, 32);
        let changed = range.refresh_rubble(&|_, _| {}, &mut |_| {});
        assert!(!range.rubble.is_empty(), "the support query must do work");
        assert!(!changed.is_empty());
        let original = range.rubble.clone();
        // The new map is built while the old allocation is still alive. Equal
        // columns must retain that allocation rather than discard its caches.
        let address = range.rubble.iter().next().unwrap().0 as *const [i32; 2];
        let saved = range.snapshot();
        for _ in 0..3 {
            let changed = range.refresh_rubble(&|_, _| {}, &mut |_| {});
            assert!(changed.is_empty());
            assert_eq!(range.rubble, original);
            assert_eq!(
                range.rubble.iter().next().unwrap().0 as *const [i32; 2],
                address
            );
            assert_eq!(range.snapshot(), saved);
        }
        let mut restored = BlastRange::restore(range.config, &saved).unwrap();
        assert!(!restored.rubble_fresh);
        assert!(restored.refresh_rubble(&|_, _| {}, &mut |_| {}).is_empty());
        assert_eq!(restored.rubble, original);
        assert_eq!(restored.snapshot(), saved);
        for sim in [&mut range, &mut restored] {
            drop_heap(sim, [300, FLOOR, 100], 500, 32);
            assert!(!sim.refresh_rubble(&|_, _| {}, &mut |_| {}).is_empty());
            assert_ne!(sim.rubble, original);
            assert_eq!(sim.rubble, sim.current_rubble());
        }
        assert_eq!(range.snapshot(), restored.snapshot());
    }

    #[test]
    fn a_large_real_collapse_backlog_is_not_a_corrupt_snapshot() {
        let count = (1u32 << 20) + 1;
        let mut bytes = fx::blob::Blob::new();
        bytes.u32(count);
        for i in 0..count {
            for p in [i % 128, i / 128 % 128, i / (128 * 128)] {
                bytes.u32(p);
            }
            bytes.u32(1);
        }
        let mut scan = fx::blob::Scan::new(&bytes.v);
        let edits = load_collapse_backlog(&mut scan, [128, 128, 65]).unwrap();
        assert_eq!(edits.len(), count as usize);
        assert_eq!(scan.left(), 0);
        assert!(edits.contains_key(&[0, 0, 64]));
        assert!(edits.values().all(|e| e.mat == 1));
        bytes.v.pop();
        assert!(
            load_collapse_backlog(&mut fx::blob::Scan::new(&bytes.v), [128, 128, 65]).is_none()
        );
    }

    #[test]
    fn collapse_backlog_refuses_impossible_counts_coordinates_materials_and_duplicates() {
        let reads = |count, rows: &[[u32; 4]]| {
            let mut b = fx::blob::Blob::new();
            b.u32(count);
            for row in rows {
                for v in row {
                    b.u32(*v);
                }
            }
            load_collapse_backlog(&mut fx::blob::Scan::new(&b.v), [2, 2, 2])
        };
        assert!(reads(1, &[[0, 0, 0, 1]]).is_some());
        assert!(reads(9, &[[0, 0, 0, 1]; 9]).is_none());
        assert!(reads(8, &[[0, 0, 0, 1]]).is_none());
        assert!(reads(1, &[[2, 0, 0, 1]]).is_none());
        assert!(reads(1, &[[0, 0, 0, 65536]]).is_none());
        assert!(reads(2, &[[0, 0, 0, 1]; 2]).is_none());
    }

    #[test]
    fn snapshot_progress_observer_preserves_the_decoder_and_identifies_rejection() {
        let r = BlastRange::new(config());
        let bytes = r.snapshot();
        let mut sections = Vec::new();
        let copy = BlastRange::restore_observed(config(), &bytes, |name, offset, unit| {
            assert!(offset <= bytes.len());
            sections.push((name, offset, unit));
        })
        .unwrap();
        assert_eq!(r.snapshot(), copy.snapshot());
        assert_eq!(sections.first(), Some(&("header", 0, None)));
        assert_eq!(sections.last().unwrap().0, "tail");
        let mut last = None;
        assert!(
            BlastRange::restore_observed(config(), &[0; 4], |name, offset, unit| {
                last = Some((name, offset, unit));
            })
            .is_none()
        );
        assert_eq!(last, Some(("header", 0, None)));
    }

    #[test]
    fn a_snapshot_with_an_impossible_round_is_refused() {
        let restores = |r: &BlastRange| BlastRange::restore(config(), &r.snapshot()).is_some();
        let far = Fx::from_int(1_000_000);
        let mut r = BlastRange::new(config());
        r.shell = Some([Fx::from_int(200), Fx::from_int(30), Fx::from_int(336)]);
        r.velocity = [Fx::from_int(280), Fx::ZERO, Fx::ZERO];
        assert!(restores(&r), "a round in flight was refused");
        r.shell = Some([far, Fx::from_int(30), Fx::from_int(336)]);
        assert!(!restores(&r), "a shell far off the range loaded");
        r.shell = None;
        r.velocity = [Fx::from_int(50_000), Fx::ZERO, Fx::ZERO];
        assert!(!restores(&r), "an impossible speed loaded");
        r.velocity = [Fx::ZERO; 3];
        r.streams.rounds.push(weapons::Round {
            pos: [far, Fx::ZERO, Fx::ZERO],
            velocity: [Fx::ZERO; 3],
            distance: Fx::ONE,
            serial: 0,
        });
        assert!(!restores(&r), "a stream round far off the range loaded");
        r.streams.rounds.clear();
        r.aim = Some([i32::MAX, 0, 0]);
        assert!(!restores(&r), "an aim off the range loaded");
        r.aim = None;
        assert!(restores(&r));
    }
    /// A version-39 snapshot, with one print of the whole rubble map and
    /// no change pages, still loads (ADR-427).
    #[test]
    fn range_version_39_restores_without_change_pages() {
        let mut a = quiet_cover();
        a.step();
        let mut bytes = a.snapshot();
        let mut tail = fx::blob::Blob::new();
        a.save_after(&mut tail, 39);
        bytes.truncate(bytes.len() - tail.v.len());
        let mut print = fx::blob::Blob::new();
        print.u64(0x1234);
        bytes.extend_from_slice(&print.v);
        bytes[8..12].copy_from_slice(&39u32.to_le_bytes());
        let b = BlastRange::restore(a.config, &bytes).unwrap();
        // Version 39 did not store explicit ammunition selections; restoring
        // one intentionally returns every actor to target-based automatic ammo.
        for actor in &mut a.battle.actors {
            actor.weapon = None;
        }
        assert_eq!(a.state_hash(), b.state_hash());
    }
    /// **A parked hull has no speed** (ADR-434). Stopping the patrols
    /// parks the tanks where they stand, but their drive kept the last
    /// patrol speed: the aim led a standing tank by it and missed.
    #[test]
    fn a_parked_patrol_tank_is_not_led_by_its_old_speed() {
        let mut a = quiet_cover();
        a.patrols_running = true;
        for _ in 0..300 {
            a.step();
            if a.units[2].motion.drive.vel > Fx::from_int(10) {
                break;
            }
        }
        assert!(
            a.units[2].motion.drive.vel > Fx::from_int(10),
            "the patrol never got going"
        );
        a.toggle_patrols();
        a.step();
        let u = &a.units[2];
        assert_eq!(
            u.motion.drive.vel,
            Fx::ZERO,
            "the parked tank keeps its speed"
        );
        assert_eq!(u.motion.drive.yaw_rate, 0);
        a.attack = Some(2);
        let core = u.world_pos([
            u.body.core.0 as usize,
            u.body.core.1 as usize,
            u.body.core.2 as usize,
        ]);
        assert_eq!(a.target(), core, "the aim leads a standing tank");
    }
    /// A heap of resting debris under one belt is floor (ADR-292): the
    /// driven tank rides over it with its hull raised where a flat drive
    /// stays level, and still arrives.
    #[test]
    fn a_tank_rides_up_over_a_heap_of_debris() {
        fn drive(heap: bool) -> (Fx, bool) {
            let mut a = BlastRange::new(config());
            a.patrols_running = false;
            let goal = [GUN[0] + 60, GUN[2]];
            if heap {
                let belt = a.gun.motion.shape(&a.gun.body).support[1];
                drop_heap(&mut a, [GUN[0] + 30, FLOOR, GUN[2] + belt], 100, 32);
                a.rubble = a
                    .matter
                    .debris
                    .rubble(&a.world, &a.navigation.fell.materials, &[]);
                assert_eq!(
                    a.rubble.get(&[GUN[0] + 30, GUN[2] + belt]),
                    Some(&(FLOOR as u16 + 2))
                );
            }
            let rubble = a.rubble.clone();
            assert!(a
                .gun
                .motion
                .move_to(&a.world, goal, &a.gun.body, &[], &rubble));
            let mut top = a.gun.motion.hull.y;
            for _ in 0..600 {
                a.step();
                top = top.max(a.gun.motion.hull.y);
                if a.gun.motion.destination.is_none() {
                    break;
                }
            }
            (top, a.gun.motion.destination.is_none())
        }
        let (flat, arrived) = drive(false);
        assert!(arrived, "the flat drive did not arrive");
        let (over, arrived) = drive(true);
        assert!(arrived, "the tank did not get past the heap");
        assert!(
            over.sub(flat) > Fx::from_ratio(1, 2),
            "hull top over the heap {over:?}, flat {flat:?}"
        );
    }
    /// A piece falling onto the parked tank rests on its roof (ADR-293),
    /// and when the tank drives off it falls to the ground (ADR-291).
    #[test]
    fn a_piece_falling_onto_the_tank_rests_on_its_roof_and_falls_when_it_drives_off() {
        let mut a = BlastRange::new(config());
        a.patrols_running = false;
        let height = Fx::from_ratio(
            a.gun.body.vol.ny as i32 * a.gun.body.mm as i32,
            voxel::unit::WORLD_MM as i32,
        );
        let held = a
            .matter
            .economy
            .ledger
            .create(crate::matter::Kind::Debris, 0, u64::MAX);
        let amount = a.matter.economy.per_voxel(2);
        let ground = a.matter.economy.ground;
        a.matter.economy.ledger.reveal(ground, amount);
        a.matter.economy.ledger.transfer(ground, held, amount);
        let pos = a.gun.motion.pos;
        let roof = pos[1].add(height);
        a.matter.debris.fragments.push(crate::burst::Fragment {
            id: 9001,
            position: phys::V3::new(pos[0], roof.add(Fx::from_int(6)), pos[2]),
            velocity: phys::V3::ZERO,
            material: 2,
            paint: None,
            mm: 100,
            basis: crate::burst::IDENTITY,
            mass_g: 2400,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held,
            resting: false,
        });
        let piece = |a: &BlastRange| {
            let f = a
                .matter
                .debris
                .fragments
                .iter()
                .find(|f| f.id == 9001)
                .expect("the piece is gone");
            (f.resting, f.position.y)
        };
        let mut rested = None;
        for _ in 0..300 {
            a.step();
            let (resting, y) = piece(&a);
            if resting {
                rested = Some(y);
                break;
            }
        }
        let y = rested.expect("the piece never rested");
        assert!(
            y > roof && y < roof.add(Fx::from_int(2)),
            "not on the roof: {y:?}, roof {roof:?}"
        );
        assert!(a.order_move([GUN[0] + 60, GUN[2]]));
        let mut low = y;
        for _ in 0..600 {
            a.step();
            low = low.min(piece(&a).1);
            if a.gun.motion.destination.is_none() {
                break;
            }
        }
        assert!(
            low < roof.sub(Fx::from_int(2)),
            "the piece never fell: {low:?}"
        );
    }
    /// A piece falling onto the parked tank's rear deck rests on the deck,
    /// below the top of the tank's box by the turret's height (ADR-469),
    /// and rides there: no heap under the tank, nothing for the settled.
    #[test]
    fn a_piece_falling_onto_the_rear_deck_rests_on_the_deck() {
        let mut a = BlastRange::new(config());
        a.control();
        a.patrols_running = false;
        let u = &a.gun;
        let roof = u.motion.pos[1].add(Fx::from_ratio(
            u.body.vol.ny as i32 * u.body.mm as i32,
            voxel::unit::WORLD_MM as i32,
        ));
        // The middle of the rear deck, and the top of the hull under the
        // piece's box: the four columns its corners fall in.
        let [x, _, z] = u.world_pos([6, 0, 15]);
        let deck = (0..2)
            .flat_map(|dx| (0..2).map(move |dz| [x + dx, z + dz]))
            .filter_map(|[cx, cz]| {
                (0..roof.to_int_trunc() + 2)
                    .rev()
                    .find(|&y| u.solid([cx, y, cz]))
            })
            .max()
            .expect("no deck under the piece")
            + 1;
        assert!(
            Fx::from_int(deck + 8) < roof,
            "the deck at {deck} is not below the roof {roof:?}"
        );
        let held = a
            .matter
            .economy
            .ledger
            .create(crate::matter::Kind::Debris, 0, u64::MAX);
        let amount = a.matter.economy.per_voxel(2);
        let ground = a.matter.economy.ground;
        a.matter.economy.ledger.reveal(ground, amount);
        a.matter.economy.ledger.transfer(ground, held, amount);
        let half = Fx::from_ratio(1, 2);
        a.matter.debris.fragments.push(crate::burst::Fragment {
            id: 9001,
            position: phys::V3::new(
                Fx::from_int(x).add(half),
                roof.add(Fx::from_int(6)),
                Fx::from_int(z).add(half),
            ),
            velocity: phys::V3::ZERO,
            material: 2,
            paint: None,
            mm: 100,
            basis: crate::burst::IDENTITY,
            mass_g: 2400,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held,
            resting: false,
        });
        let mut rested = None;
        for _ in 0..300 {
            a.step();
            let f = a.matter.debris.fragments.iter().find(|f| f.id == 9001);
            let f = f.expect("the piece is gone");
            if f.resting {
                rested = Some(f.position.y.sub(half));
                break;
            }
        }
        let bottom = rested.expect("the piece never rested");
        assert!(
            bottom >= Fx::from_int(deck) && bottom < Fx::from_int(deck).add(half),
            "not on the deck at {deck}: {bottom:?}"
        );
        for _ in 0..30 {
            a.step();
        }
        let f = a.matter.debris.fragments.iter().find(|f| f.id == 9001);
        assert!(f.is_some_and(|f| f.resting), "the piece left the deck");
        assert!(a.rubble.is_empty(), "a piece on the deck is a heap");
    }
    /// A unit's box holds every cell the wave can hit, on a driving unit
    /// with its pose and on a parked one, segments included (ADR-296).
    #[test]
    fn a_units_box_holds_every_cell_the_wave_can_hit() {
        let a = BlastRange::new(config());
        for u in a.units.iter().chain(std::iter::once(&a.gun)) {
            let (lo, hi) = u.bounds();
            let mut hits = 0;
            for x in (lo[0] - 3)..=(hi[0] + 3) {
                for y in (lo[1] - 3)..=(hi[1] + 3) {
                    for z in (lo[2] - 3)..=(hi[2] + 3) {
                        if u.solid([x, y, z]) {
                            hits += 1;
                            assert!(
                                x >= lo[0]
                                    && x <= hi[0]
                                    && y >= lo[1]
                                    && y <= hi[1]
                                    && z >= lo[2]
                                    && z <= hi[2],
                                "cell {:?} outside the box {lo:?}..{hi:?}",
                                [x, y, z]
                            );
                        }
                    }
                }
            }
            assert!(hits > 0, "no cells found in the box");
        }
    }
    #[test]
    fn blast_bounds_hold_frozen_hits_after_the_vehicle_moves_away() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut unit = RangeUnit::of_kind(kind, [200, 24, 200]);
            for yaw in [0, fx::angle::FULL / 7] {
                unit.motion.drive.head = yaw;
                unit.update_pose(yaw);
                let pose = unit.pose;
                let segments = unit.seg_frames.clone();
                let (lo, hi) = unit.bounds_for(Some(&pose), &segments);
                unit.motion.pos[0] = unit.motion.pos[0].add(Fx::from_int(300));
                unit.update_pose(yaw);
                assert_ne!(
                    unit.bounds_for(Some(&unit.pose), &unit.seg_frames),
                    (lo, hi)
                );
                let mut hits = 0;
                for z in lo[2] - 2..=hi[2] + 2 {
                    for y in lo[1] - 2..=hi[1] + 2 {
                        for x in lo[0] - 2..=hi[0] + 2 {
                            let q = [x, y, z];
                            if unit.hit_at(q, &pose, &segments).is_some() {
                                hits += 1;
                                assert!((0..3).all(|a| q[a] >= lo[a] && q[a] <= hi[a]));
                            }
                        }
                    }
                }
                assert!(hits > 100, "the frozen pose must contain a real body");
            }
        }
    }
    /// **A capture cut into slices sees bodies where the wave will**
    /// (ADR-445): in the poses frozen when the burst began. A hull that
    /// drives on between slices leaves the grid as it is captured whole
    /// at the start; captured in its new place, the grid depended on the
    /// size of the slices (ADR-311).
    #[test]
    fn a_sliced_capture_holds_a_moving_hull_in_its_frozen_pose() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.patrols_running = false;
        let at = a.units[0].motion.pos.map(|v| v.to_int_trunc());
        let dents = SurfaceWork::new();
        let whole = Explosion::with_damage(&a.world, at, &c, &a.units, &dents);
        let mut sliced = Explosion::begin(at, &c, &a.units);
        let n = sliced.wave.size();
        assert!(!sliced.capture(&a.world, &c, &a.units, &dents, 500));
        // The hull drives on before the rest of the grid is captured.
        let head = a.units[0].motion.drive.head;
        a.units[0].motion.pos[0] = a.units[0].motion.pos[0].add(Fx::from_int(40));
        a.units[0].update_pose(head);
        let moved = Explosion::with_damage(&a.world, at, &c, &a.units, &dents);
        while !sliced.capture(&a.world, &c, &a.units, &dents, 500) {}
        let cells = (0..n).flat_map(|z| (0..n).flat_map(move |y| (0..n).map(move |x| [x, y, z])));
        assert!(
            cells
                .clone()
                .any(|p| moved.wave.resistance_at(p) != whole.wave.resistance_at(p)),
            "the hull's move does not show in the grid — nothing is tested"
        );
        for p in cells {
            assert_eq!(
                sliced.wave.resistance_at(p),
                whole.wave.resistance_at(p),
                "cell {p:?}"
            );
        }
    }

    #[test]
    fn batched_hit_frames_preserve_live_damage_in_a_frozen_turned_pose() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut u = RangeUnit::of_kind(kind, [200, 24, 200]);
            u.motion.drive.head = fx::angle::FULL / 7;
            u.motion.hull.up = phys::V3::new(Fx::from_ratio(1, 7), Fx::ONE, Fx::from_ratio(-1, 5));
            u.update_pose(-fx::angle::FULL / 9);
            let pose = u.pose;
            let segments = u.seg_frames.clone();
            let delta = u.turret_delta;
            let batch = HitFrames::new(&u, pose, &segments, delta, u.turret_pitch);
            let (lo, hi) = u.bounds();
            for damaged in [false, true] {
                if damaged {
                    u.motion.pos[0] = u.motion.pos[0].add(Fx::from_int(300));
                    u.update_pose(fx::angle::FULL / 3);
                    for (i, col) in u.body.vol.cols.iter_mut().enumerate() {
                        if i % 3 == 0 {
                            *col = 0;
                        }
                    }
                    u.seg_gone[0] = true;
                }
                let mut hits = 0;
                let mut parts = Vec::new();
                let mut pruned = false;
                let mut segment_hits = 0;
                for z in (lo[2] - 1..=hi[2] + 1).step_by(3) {
                    for y in (lo[1] - 1..=hi[1] + 1).step_by(3) {
                        for x in (lo[0] - 1..=hi[0] + 1).step_by(3) {
                            let start = [x, y, z];
                            let end = [0, 1, 2].map(|a| (start[a] + 2).min(hi[a] + 1));
                            batch.parts_in(&u, start, end, &mut parts);
                            pruned |= parts.len() < segments.len();
                            assert!(parts.windows(2).all(|pair| pair[0] < pair[1]));
                            for wz in start[2]..=end[2] {
                                for wy in start[1]..=end[1] {
                                    for wx in start[0]..=end[0] {
                                        let p = [wx, wy, wz];
                                        let reference = u.hit_with_turret(
                                            p,
                                            &pose,
                                            &segments,
                                            delta,
                                            u.turret_pitch,
                                        );
                                        assert_eq!(
                                            batch.hit(&u, p),
                                            reference,
                                            "at {p:?}, damaged={damaged}"
                                        );
                                        assert_eq!(
                                            batch.hit_parts(&u, p, parts.iter().copied()),
                                            reference,
                                            "cell {start:?}..{end:?}, at {p:?}, damaged={damaged}"
                                        );
                                        hits += usize::from(reference.is_some());
                                        segment_hits += usize::from(
                                            reference.is_some_and(|(part, _)| part > 0),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                assert!(hits > 100);
                assert!(pruned && segment_hits > 0);
            }
        }
    }

    #[test]
    fn concurrent_hull_voxel_cache_matches_direct_hits() {
        let unit = RangeUnit::of_kind(RangeUnitKind::Strider, [200, 24, 200]);
        let voxels = UnitVoxels::of(&unit);
        let (lo, hi) = unit.bounds();
        let points: Vec<_> = (lo[2]..=hi[2])
            .step_by(2)
            .flat_map(|z| {
                (lo[1]..=hi[1])
                    .step_by(2)
                    .flat_map(move |y| (lo[0]..=hi[0]).step_by(2).map(move |x| [x, y, z]))
            })
            .collect();
        assert!(points.len() > ASKED_BEFORE_KNOWN as usize);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let points = &points;
                let unit = &unit;
                let voxels = &voxels;
                scope.spawn(move || {
                    for &p in points {
                        assert_eq!(
                            crate::burst::Voxels::solid(voxels, p),
                            unit.hit(p).is_some()
                        );
                    }
                });
            }
        });
    }
    #[test]
    fn warm_hull_voxel_queries_keep_cold_counter_idle_across_workers() {
        let pools: Vec<_> = [1, 2, 4, 8]
            .into_iter()
            .map(|workers| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(workers)
                    .build()
                    .unwrap()
            })
            .collect();
        for kind in [
            RangeUnitKind::Tank,
            RangeUnitKind::Walker04,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
        ] {
            let mut unit = RangeUnit::of_kind(kind, [-20, 24, -20]);
            unit.motion.drive.head = fx::angle::FULL / 7;
            unit.motion.hull.up =
                phys::V3::new(Fx::from_ratio(1, 7), Fx::ONE, Fx::from_ratio(-1, 5));
            unit.update_pose(-fx::angle::FULL / 9);
            for damaged in [false, true] {
                if damaged {
                    for (i, col) in unit.body.vol.cols.iter_mut().enumerate() {
                        if i % 3 == 0 {
                            *col = 0;
                        }
                    }
                    if let Some(gone) = unit.seg_gone.first_mut() {
                        *gone = true;
                    }
                }
                let (lo, hi) = unit.bounds();
                let points: Vec<_> = (0..512)
                    .map(|i| {
                        let sample = [i % 8, i / 8 % 8, i / 64];
                        [0, 1, 2].map(|a| lo[a] - 1 + (hi[a] - lo[a] + 2) * sample[a] / 7)
                    })
                    .collect();
                let expected: Vec<_> = points.iter().map(|&p| unit.hit(p).is_some()).collect();
                assert!(
                    expected.iter().any(|&solid| solid),
                    "empty fixture: {kind:?}"
                );
                for pool in &pools {
                    let voxels = UnitVoxels::of(&unit);
                    for _ in 0..ASKED_BEFORE_KNOWN {
                        assert!(!crate::burst::Voxels::solid(&voxels, lo.map(|v| v - 1)));
                    }
                    assert!(voxels.known.get().is_none());
                    assert!(!crate::burst::Voxels::solid(&voxels, lo.map(|v| v - 1)));
                    assert!(voxels.known.get().is_some());
                    let cold_count = voxels.asked.load(Ordering::Relaxed);
                    for _ in 0..2 {
                        let actual: Vec<_> = pool.install(|| {
                            points
                                .par_iter()
                                .map(|&p| crate::burst::Voxels::solid(&voxels, p))
                                .collect()
                        });
                        assert_eq!(
                            actual,
                            expected,
                            "{kind:?} damaged={damaged} workers={}",
                            pool.current_num_threads()
                        );
                        assert_eq!(voxels.asked.load(Ordering::Relaxed), cold_count);
                    }
                }
            }
        }
    }
    /// A block of four by four by four placed in the air, with a layer of
    /// `cap` on top when that is not air, applied by the range's own
    /// flush; the collapse layer sees those edits the same tick. Returns
    /// the range, the block's cells and the piece count before the block
    /// went in.
    fn a_block_in_the_air(mat: u16, cap: u16) -> (BlastRange, Vec<[i32; 3]>, usize) {
        let mut a = BlastRange::new(config());
        // Legacy collapse/fragment contract, without the separate grain solver.
        a.granular.tuning.materials.clear();
        a.patrols_running = false;
        a.fire_tick = u32::MAX;
        let base = [GUN[0] - 40, FLOOR + 8, GUN[2] + 20];
        let mut cells = Vec::new();
        for x in 0..4 {
            for y in 0..4 {
                for z in 0..4 {
                    let p = [base[0] + x, base[1] + y, base[2] + z];
                    a.world.queue_edit(voxel::world::Edit::put(
                        p[0] as u32,
                        p[1] as u32,
                        p[2] as u32,
                        mat,
                    ));
                    cells.push(p);
                }
            }
        }
        if cap != 0 {
            for x in 0..4 {
                for z in 0..4 {
                    a.world.queue_edit(voxel::world::Edit::put(
                        (base[0] + x) as u32,
                        (base[1] + 4) as u32,
                        (base[2] + z) as u32,
                        cap,
                    ));
                }
            }
        }
        let pieces_before = a.matter.debris.fragments.len();
        a.step();
        assert!(
            cells.iter().all(|p| material(&a.world, *p) == 0),
            "detached source cells must drain in the same tick (ADR-684)"
        );
        (a, cells, pieces_before)
    }
    /// **No hull waits for a search start longer than its turn** (ADR-646).
    /// With a fixed set of hulls wanting a start, each is offered one
    /// within ⌈wanting / starts⌉ consecutive ticks, from any tick. Spatial
    /// order used to hand the single start to the same hull every tick.
    #[test]
    fn start_offers_reach_every_hull_within_its_turn() {
        for (count, starts) in [(1usize, 1usize), (7, 1), (18, 1), (18, 2), (60, 3), (5, 8)] {
            let wanting: Vec<usize> = (0..count).map(|k| k * 3 + 1).collect();
            let bound = count.div_ceil(starts) as u32;
            for from in [0u32, 1, 17, 1000] {
                let mut seen = std::collections::BTreeSet::new();
                for tick in from..from + bound {
                    let offers = start_offers(wanting.clone(), starts, tick);
                    assert!(offers.len() <= starts);
                    assert!(offers.windows(2).all(|w| w[0] < w[1]));
                    seen.extend(offers);
                }
                assert_eq!(
                    seen.len(),
                    count,
                    "{count} hulls, {starts} starts, from tick {from}"
                );
            }
        }
    }
    /// **A body falls whole when the piece pool cannot take its crumbs**
    /// (ADR-645). The concrete block under a soil cap normally sheds the
    /// soil into pieces and falls as 64 cells; with no room in the pool the
    /// soil stays on it, no soil piece appears, and nothing is put back to
    /// hang and be torn off again.
    #[test]
    fn a_body_with_no_room_for_its_crumbs_falls_whole() {
        let mut a = BlastRange::new(config());
        // Test the no-particle-slot fallback, not default conservative grain flow.
        a.granular.tuning.materials.clear();
        a.patrols_running = false;
        a.fire_tick = u32::MAX;
        // A full pool: no slot for a flying piece.
        a.matter.tuning.max_flying = 0;
        let base = [GUN[0] - 40, FLOOR + 8, GUN[2] + 20];
        assert_eq!(a.matter.debris.fragment_room(&a.matter.tuning), 0);
        for x in 0..4 {
            for z in 0..4 {
                for y in 0..5 {
                    a.world.queue_edit(voxel::world::Edit::put(
                        (base[0] + x) as u32,
                        (base[1] + y) as u32,
                        (base[2] + z) as u32,
                        if y == 4 { 1 } else { 2 },
                    ));
                }
            }
        }
        let pieces_before = a.matter.debris.fragments.len();
        a.step();
        assert_eq!(a.bodies.list.len(), 1, "no body torn loose");
        assert_eq!(a.bodies.list[0].voxels.len(), 80, "the soil was shed");
        assert!(
            a.matter.debris.fragments[pieces_before..]
                .iter()
                .all(|f| f.material != 1),
            "a soil piece appeared without room"
        );
    }
    /// **Collapse waits only where a wave is** (ADR-645). A concrete block
    /// left in the air falls in the same tick while a live wave works far
    /// away, and waits while a wave's field reaches its chunk. The layer
    /// used to wait for every wave on the map, and under steady fire never
    /// ran.
    #[test]
    fn collapse_proceeds_while_an_independent_wave_is_active() {
        for (offset, falls) in [(400, true), (60, false)] {
            let mut a = BlastRange::new(config());
            a.patrols_running = false;
            a.fire_tick = u32::MAX;
            let base = [GUN[0] - 40, FLOOR + 8, GUN[2] + 20];
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        a.world.queue_edit(voxel::world::Edit::put(
                            (base[0] + x) as u32,
                            (base[1] + y) as u32,
                            (base[2] + z) as u32,
                            2,
                        ));
                    }
                }
            }
            let at = [base[0] + 4 + offset, base[1], base[2]];
            // A stock burst now finishes within its first tick (ADR-681);
            // a small capture slice keeps this one live across the step.
            a.config.capture_cells_per_tick = 1000;
            a.explosion = Some(Explosion::begin(at, &a.config, &a.units));
            let (lo, hi) = a.explosion.as_ref().unwrap().domain();
            assert!(
                (0..3).any(|k| base[k] + 4 <= lo[k] || base[k] >= hi[k]),
                "the wave's field must not touch the block itself"
            );
            a.step();
            assert!(
                a.explosion.as_ref().is_some_and(|e| e.working()),
                "the wave ended within the tick; it proves nothing"
            );
            assert_eq!(
                a.bodies.list.len(),
                usize::from(falls),
                "offset {offset}: blocked_by={}",
                a.collapse_work.blocked_by
            );
            assert_eq!(
                a.collapse_work.blocked_by & 1 != 0,
                !falls,
                "offset {offset}"
            );
        }
    }
    /// A block of concrete under a layer of soil left in the air falls
    /// whole (ADR-300): the collapse layer tears the lot off as one body,
    /// the soil crumbles off it into pieces, the concrete falls on as the
    /// body, the snapshot mid-fall carries it, and it bakes back on the
    /// ground with every cell, no piece of concrete made and only the
    /// soil counted as removed.
    #[test]
    fn an_unsupported_concrete_block_falls_whole_and_lands() {
        let (mut a, cells, pieces_before) = a_block_in_the_air(2, 1);
        assert_eq!(a.bodies.list.len(), 1, "no body torn loose");
        assert_eq!(
            a.bodies.list[0].voxels.len(),
            64,
            "the soil fell with the body"
        );
        assert_eq!(a.collapsed_cells, 80);
        assert_eq!(a.removed, 16, "the soil cap was not counted");
        let soil: u64 = a.matter.debris.fragments[pieces_before..]
            .iter()
            .filter(|f| f.material == 1)
            .map(|f| u64::from(f.count))
            .sum();
        assert_eq!(soil, 16, "the soil cap did not crumble into pieces");
        for _ in 0..3 {
            a.step();
        }
        assert!(
            cells.iter().all(|p| material(&a.world, *p) == 0),
            "the block stood"
        );
        assert_eq!(a.bodies.list.len(), 1, "the body landed at once");
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(b.bodies.list.len(), 1);
        assert_eq!(b.collapsed_cells, 80);
        let mut landed = None;
        for _ in 0..200 {
            a.step();
            if a.bodies.list.is_empty() {
                landed = Some(a.tick);
                break;
            }
        }
        landed.expect("the body never landed");
        a.step();
        let mut back = 0;
        let mut top = 0;
        for x in 0..4 {
            for z in 0..4 {
                for y in 0..(FLOOR + 8) {
                    if material(&a.world, [GUN[0] - 40 + x, y, GUN[2] + 20 + z]) == 2 {
                        back += 1;
                        top = top.max(y);
                    }
                }
            }
        }
        assert_eq!(back, 64, "the body did not bake back whole");
        assert!(top < FLOOR + 8, "the body did not come down: top {top}");
        assert_eq!(
            a.matter.debris.fragments[pieces_before..]
                .iter()
                .filter(|f| f.material == 2)
                .count(),
            0,
            "concrete crumbled"
        );
        assert_eq!(a.collapsed_cells, 80);
        assert_eq!(a.removed, 16, "a body that came back counted as removed");
        assert!(a.matter.economy.ledger.balanced());
    }
    /// A block of soil left in the air crumbles (ADR-299): the layer digs
    /// it out, the range turns it into pieces of the same matter, they
    /// settle on the ground, the ledger balances, and the snapshot
    /// carries the support graph and the count.
    #[test]
    fn an_unsupported_soil_block_crumbles_into_pieces_of_its_own_matter() {
        let (mut a, cells, pieces_before) = a_block_in_the_air(1, 0);
        assert!(a.bodies.list.is_empty(), "soil fell as a body");
        let mut gone = None;
        for _ in 0..30 {
            a.step();
            if cells.iter().all(|p| material(&a.world, *p) == 0) {
                gone = Some(a.tick);
                break;
            }
        }
        gone.expect("the block never fell");
        assert_eq!(a.collapsed_cells, 64);
        assert_eq!(a.removed, 64);
        let held: u64 = a.matter.debris.fragments[pieces_before..]
            .iter()
            .filter(|f| f.material == 1)
            .map(|f| u64::from(f.count))
            .sum();
        assert_eq!(held, 64, "the pieces do not hold the block's cells");
        assert!(a.matter.economy.ledger.balanced());
        let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(b.collapsed_cells, 64);
        for _ in 0..300 {
            a.step();
        }
        let soil: Vec<_> = a
            .matter
            .debris
            .fragments
            .iter()
            .filter(|f| f.material == 1 && f.chunk.is_none())
            .collect();
        assert!(
            !soil.is_empty() && soil.iter().all(|f| f.resting),
            "pieces still in the air"
        );
        assert!(
            soil.iter().all(|f| f.position.y < Fx::from_int(FLOOR + 8)),
            "the pieces did not come down"
        );
    }
    /// An order onto a parked unit or into the wall is served next to it
    /// at once (P-17, ADR-301): the goal moves to the nearest open cell
    /// instead of the search running the map dry.
    #[test]
    fn an_order_onto_a_parked_unit_or_into_the_wall_is_served_next_to_it() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        assert!(a.order_move([340, 336]), "no route next to the parked tank");
        while a.gun.motion.searching() {
            a.step();
        }
        assert!(
            a.gun.motion.last_plan[0] < 2000,
            "the order cost {} nodes",
            a.gun.motion.last_plan[0]
        );
        assert!(a.order_move([400, 336]), "no route to the wall's foot");
        while a.gun.motion.searching() {
            a.step();
        }
        let end = *a.gun.motion.path.last().unwrap();
        assert!(end[0] < 392, "the route ends inside the wall: {end:?}");
    }
    /// A route too long for one tick is found over several (ADR-306): the
    /// order stands, the hull waits where it is, and a snapshot taken
    /// while the search walks restores into the same search — the restored
    /// range answers the same route on the same tick.
    #[test]
    fn a_long_route_is_searched_over_ticks_and_the_snapshot_keeps_the_search() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.patrols_running = false;
        a.fire_tick = u32::MAX;
        let start = a.gun.motion.pos;
        assert!(fine_order(&mut a, [128, 470]), "the order was refused");
        assert!(
            a.gun.motion.searching(),
            "the woods were found in one tick: {:?}",
            a.gun.motion.last_plan
        );
        assert!(a.gun.motion.path.is_empty());
        // Mid-search: a restored range carries the same frontier.
        // Save after the bounded initial slice. A continuation borrowing
        // idle capacity may already finish on the first following tick.
        assert!(a.gun.motion.searching(), "the search ended too early");
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        let mut answered = None;
        for i in 0..200 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "diverged at slice {i}");
            if answered.is_none() && !a.gun.motion.searching() {
                answered = Some(i);
            }
        }
        answered.expect("the search never ended");
        assert!(!a.gun.motion.path.is_empty(), "no route to the woods");
        assert_eq!(a.gun.motion.path, b.gun.motion.path);
        assert!(
            a.gun.motion.pos[0].sub(start[0]).abs() > Fx::ONE
                || a.gun.motion.pos[2].sub(start[2]).abs() > Fx::ONE,
            "the hull never left: {:?}",
            a.gun.motion.pos
        );
    }
    /// Segment damage is state: a restored range matches tick for tick.
    #[test]
    fn segment_damage_is_saved_and_hashed() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, walker_layout()).unwrap();
        a.control();
        let thigh = a.units[0].body.legs[0].thigh as usize;
        let world = a.units[0].seg_frames[thigh].world([
            Fx::from_ratio(21, 2),
            Fx::from_ratio(9, 2),
            Fx::from_ratio(9, 2),
        ]);
        a.aim = Some([world.x, world.y, world.z].map(|v| v.to_int_trunc()));
        for _ in 0..120 {
            a.step();
        }
        assert!(a.refire());
        for _ in 0..200 {
            a.step();
            if !a.units[0].seg_removed.is_empty() {
                break;
            }
        }
        assert!(
            !a.units[0].seg_removed.is_empty(),
            "no segment damage to save"
        );
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(a.units[0].seg_removed, b.units[0].seg_removed);
        for _ in 0..30 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
    }
    /// The first upper-crown foliage cell of the south-western woods, in
    /// cell order: the round from the gun crosses only the open lane to it.
    fn a_crown(a: &BlastRange) -> [i32; 3] {
        for z in 440..520u32 {
            for x in 80..180u32 {
                for y in (36..60u32).rev() {
                    if a.world.material(x, y, z) == 4 {
                        return [x as i32, y as i32, z as i32];
                    }
                }
            }
        }
        panic!("no crown in the far woods")
    }
    /// A burst in a crown lights it: the fire spreads through the tree,
    /// consumes it into the combustion sink with the ledger balanced, and
    /// dies out; soil and rock never burn (ADR-277).
    #[test]
    fn a_burst_in_a_crown_lights_the_tree_and_the_fire_burns_out_into_the_sink() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.airburst_on_target = false;
        let mut a = BlastRange::with_layout(config(), layout).unwrap();
        a.control();
        a.patrols_running = false;
        a.aim = Some(a_crown(&a));
        // Let the turret traverse to the crown before the round is charged.
        for _ in 0..120 {
            a.step();
        }
        assert!(a.refire());
        let mut lit = None;
        let mut peak = 0;
        let mut out = None;
        for tick in 0..3000 {
            a.step();
            let burning = a.heat.burning();
            peak = peak.max(burning);
            if burning > 0 && lit.is_none() {
                lit = Some(tick);
            }
            assert!(a.matter.economy.ledger.balanced(), "ledger at {tick}");
            if lit.is_some() && burning == 0 && a.heat.hot() == 0 {
                out = Some(tick);
                break;
            }
        }
        let sunk = a
            .matter
            .economy
            .ledger
            .sunk(crate::matter::Sink::Combustion);
        eprintln!(
            "lit {lit:?} out {out:?} peak {peak} burned {} foliage {} trunk {} sunk {sunk}",
            a.heat.burned_total, a.heat.burned_by_material[4], a.heat.burned_by_material[5]
        );
        let (lit, out) = (
            lit.expect("the burst lit nothing"),
            out.expect("the fire never died"),
        );
        // Longer than one burn: the fire moved through crowns the burst
        // never reached, and consumed far more than it lit.
        assert!(out - lit >= 120, "the fire only flashed: {lit}..{out}");
        assert!(peak >= 20 && a.heat.burned_total >= 200, "peak {peak}");
        assert!(sunk > 0);
        let wood = a.heat.burned_by_material[4] + a.heat.burned_by_material[5];
        assert_eq!(
            wood, a.heat.burned_total,
            "something other than wood burned"
        );
    }
    /// A bolt into bare ground lights nothing and leaves no hot cell:
    /// heat is kept on fuel alone.
    #[test]
    fn a_bolt_into_bare_ground_leaves_no_heat_and_no_fire() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut a = BlastRange::new(c);
        a.control();
        a.aim = Some([300, FLOOR, 336]);
        assert!(a.refire());
        for _ in 0..400 {
            a.step();
            assert_eq!(
                (a.heat.hot(), a.heat.burning()),
                (0, 0),
                "bare ground burned"
            );
        }
        assert!(a.impact.is_some(), "the bolt never landed");
    }
    /// **The world's frame is not matter to claim** (ADR-420). A wave against
    /// the edge of the map claimed frame voxels whose digs the edit queue
    /// drops (ADR-034); the claims never cleared, so the collapse layer,
    /// which waits for claims, stayed off for the rest of the match.
    #[test]
    fn a_blast_at_the_edge_of_the_world_leaves_no_stuck_claim() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut a = BlastRange::new(c);
        a.control();
        a.aim = Some([2, FLOOR, 336]);
        assert!(a.refire());
        for _ in 0..600 {
            a.step();
        }
        assert!(a.impact.is_some(), "the shell never landed");
        assert!(a.removed > 0, "the shell broke nothing");
        assert_eq!(
            a.matter.debris.claims(),
            0,
            "a claim on the world's frame never cleared"
        );
    }
    /// Heat is state: a range restored mid-fire matches tick for tick, and
    /// one unit of heat more changes the hash.
    #[test]
    fn heat_and_fire_are_saved_and_hashed() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.airburst_on_target = false;
        let mut a = BlastRange::with_layout(config(), layout).unwrap();
        a.control();
        a.patrols_running = false;
        a.aim = Some(a_crown(&a));
        // Let the turret traverse to the crown before the round is charged.
        for _ in 0..120 {
            a.step();
        }
        assert!(a.refire());
        for _ in 0..400 {
            a.step();
            if a.heat.burning() > 0 {
                break;
            }
        }
        assert!(a.heat.burning() > 0, "nothing burns to save");
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        for _ in 0..60 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        assert_eq!(a.heat.hot(), b.heat.hot());
        let mut c = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        let (p, _) = c.heat.hottest().unwrap();
        c.heat.add(&c.world, p, 1);
        assert_ne!(a.state_hash(), c.state_hash());
    }
    fn shielded_layout() -> RangeLayout {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.airburst_on_target = false;
        layout.shields.push(RangeShieldDef {
            at: [layout.target[0], FLOOR, layout.target[2]],
            radius: 40,
        });
        layout
    }
    fn caught(a: &mut BlastRange) -> Option<ShieldHit> {
        let hits = a.shields[0].hits;
        for _ in 0..300 {
            a.step();
            if let Some(h) = a.shield_hits.first() {
                return Some(*h);
            }
            if a.shields[0].hits > hits || a.impact.is_some() {
                break;
            }
        }
        None
    }
    /// A dome over the target catches the round at its surface: no impact,
    /// no crater, and the weapon's wave energy leaves the charge (ADR-276).
    #[test]
    fn a_dome_stops_the_round_at_its_surface_and_pays_with_charge() {
        let mut a = BlastRange::with_layout(config(), shielded_layout()).unwrap();
        let capacity = a.shields[0].charge;
        let h = caught(&mut a).expect("the round never met the dome");
        assert!(
            a.impact.is_none() && a.explosion.is_none(),
            "the round exploded"
        );
        assert_eq!((a.removed, a.shell), (0, None));
        let s = &a.shields[0];
        assert_eq!(
            (s.hits, s.charge, s.down, h.collapsed, h.drained),
            (1, capacity - a.config.energy, 0, false, a.config.energy)
        );
        let d2: i64 = (0..3).map(|k| i64::from(h.at[k] - s.at[k]).pow(2)).sum();
        let r = i64::from(s.radius);
        assert!(
            (d2 - r * r).abs() <= 4 * r,
            "caught at {:?}, not on a dome of radius {r}",
            h.at
        );
        assert!(a.ready(), "the spent round left the gun busy");
    }
    /// Both weapons drain one dome by their own wave energy: the HE round
    /// leaves less than the energy bolt needs, so the bolt collapses the
    /// dome, a third round passes while it is down, and the charge climbs
    /// back at the tuned rate once it stands again.
    #[test]
    fn two_weapons_on_one_dome_drain_it_and_the_second_collapses_it() {
        let mut a = BlastRange::with_layout(config(), shielded_layout()).unwrap();
        a.control();
        let tuning = *a.shield_tuning();
        let he = config().energy;
        let mut bolt =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        bolt.energy = 2700;
        assert!(
            he < tuning.capacity && he + bolt.energy > tuning.capacity,
            "shield.ron no longer holds one round of each weapon and not two"
        );
        assert!(a.refire());
        let first = caught(&mut a).expect("the HE round passed the dome");
        assert!(!first.collapsed);
        assert_eq!(a.shields[0].charge, tuning.capacity - he);
        let bolt_energy = bolt.energy;
        a.config = bolt;
        assert!(a.refire());
        let second = caught(&mut a).expect("the bolt passed the dome");
        let s = &a.shields[0];
        assert!(second.collapsed && s.down > 0 && s.charge == 0, "{s:?}");
        // The dome recharged a little while the bolt was on its way, but
        // never enough to hold it.
        assert_eq!(s.hits, 2);
        assert!(
            second.drained >= tuning.capacity - he && second.drained < bolt_energy,
            "drained {} of a dome recharging from {}",
            second.drained,
            tuning.capacity - he
        );
        assert!(a.impact.is_none());
        assert!(a.refire());
        assert!(
            caught(&mut a).is_none(),
            "the collapsed dome caught a round"
        );
        assert!(
            a.impact.is_some(),
            "the round neither hit the dome nor the ground"
        );
        assert_eq!(a.shields[0].hits, 2);
        while a.shields[0].down > 0 {
            a.step();
        }
        for _ in 0..20 {
            a.step();
        }
        assert_eq!(
            a.shields[0].charge,
            20 * tuning.recharge_per_tick * modding::clock::STREAM_HZ / modding::clock::HZ
        );
    }
    /// Dome state is saved and hashed: a range restored after a catch
    /// matches tick for tick, and a spent point of charge changes the hash.
    #[test]
    fn dome_charge_and_outage_are_saved_and_hashed() {
        let mut a = BlastRange::with_layout(config(), shielded_layout()).unwrap();
        assert!(caught(&mut a).is_some());
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), b.state_hash());
        for _ in 0..60 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        assert_eq!(a.shields[0].charge, b.shields[0].charge);
        let mut c = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        c.shields[0].charge -= 1;
        assert_ne!(a.state_hash(), c.state_hash());
        let mut wide = shielded_layout();
        wide.shields[0].radius = 200;
        assert!(BlastRange::with_layout(config(), wide).is_err());
    }
    #[test]
    fn a_tank_pushes_through_the_forest_and_the_trees_fall_as_debris() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        a.patrols_running = false;
        assert!(
            a.order_move([128, 470]),
            "no route into the woods from {:?}",
            a.gun.motion.pos
        );
        let mut b: Option<BlastRange> = None;
        let mut cut_ticks = 0;
        let mut released = 0;
        let mut blocked_ticks = 0;
        let mut zero_vel_ticks = 0;
        let mut max_dv = Fx::ZERO;
        let mut reversed = false;
        let mut travelled = Fx::ZERO;
        let mut arrived = None;
        for tick in 0..1200 {
            let before = a.gun.motion.pos;
            let prev_vel = a.gun.motion.drive.vel;
            a.step();
            if let Some(r) = b.as_mut() {
                r.step();
                assert_eq!(a.state_hash(), r.state_hash(), "tick {tick}");
            }
            let m = &a.gun.motion;
            let dx = m.pos[0].sub(before[0]);
            let dz = m.pos[2].sub(before[2]);
            travelled = travelled.add(dx.mul(dx).add(dz.mul(dz)).sqrt());
            blocked_ticks += usize::from(m.blocked);
            if m.destination.is_some() && tick > 2 && m.drive.vel == Fx::ZERO {
                zero_vel_ticks += 1;
            }
            max_dv = max_dv.max(m.drive.vel.sub(prev_vel).abs());
            reversed |= m.drive.vel < Fx::ZERO;
            if !m.cut.is_empty() {
                cut_ticks += 1;
                if b.is_none() {
                    b = Some(BlastRange::restore(c, &a.snapshot()).unwrap());
                }
            }
            released = released.max(a.matter.felling_pending());
            assert!(a.matter.economy.ledger.balanced());
            if m.destination.is_none() {
                arrived.get_or_insert(tick);
                if a.matter.felling_pending() == 0 {
                    break;
                }
            }
        }
        let wood = a.removed_materials[4] + a.removed_materials[5];
        eprintln!(
            "arrived {arrived:?} ticks {} travelled {} blocked {blocked_ticks} reversed {reversed} \
             cut_ticks {cut_ticks} frontier_max {released} foliage {} trunk {} spent_mj {} fragments {}",
            a.tick,
            travelled.to_int_trunc(),
            a.removed_materials[4],
            a.removed_materials[5],
            a.matter.spent_mj,
            a.matter.debris.fragments.len()
        );
        assert!(
            a.gun.motion.destination.is_none(),
            "stuck at {:?} blocked {}",
            a.gun.motion.pos,
            a.gun.motion.blocked
        );
        assert!(!reversed, "the hull backed off a tree");
        assert!(
            zero_vel_ticks <= 4,
            "tank stalled during forest push: zero_vel_ticks={zero_vel_ticks}, max_dv={max_dv:?}"
        );
        assert!(
            cut_ticks > 0 && released > 0,
            "cut {cut_ticks} released {released}"
        );
        assert!(wood > 200 && a.removed_materials[5] > 0, "felled {wood}");
        assert_eq!(a.matter.economy.ledger.sunk_total(), 0);
        let m = &a.matter;
        assert_eq!(
            m.debris
                .fragments
                .iter()
                .map(|f| u64::from(f.count))
                .sum::<u64>(),
            a.removed as u64
        );
        assert!(m.spent_mj <= m.supplied_mj && m.spent_mj > 0);
        // Nothing yielding is left standing inside the hull where it stopped.
        let shape = a.gun.motion.shape(&a.gun.body);
        let mut probe = nav::vehicle::Probe::with_yield(&a.world, &a.navigation.fell.materials);
        assert!(probe
            .crushed(
                [a.gun.motion.pos[0], a.gun.motion.pos[2]],
                a.gun.motion.drive.head,
                shape
            )
            .is_empty());
        assert_eq!(
            a.state_hash(),
            BlastRange::restore(c, &a.snapshot()).unwrap().state_hash()
        );
    }
    #[test]
    fn a_walker_fells_trees_on_the_live_range_and_replays() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        // Only this walker moves; neither gunfire nor a tracked patrol may
        // fell trees on its behalf.
        for u in &mut a.units {
            u.motion.enabled = false;
            u.motion.route.clear();
        }
        let felled_before = a.removed_materials[4] + a.removed_materials[5];
        let id = a
            .units
            .iter()
            .position(|u| u.kind == RangeUnitKind::Strider)
            .expect("a strider on the range");
        let body = a.units[id].body.clone();
        let others: Vec<_> = a
            .units
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != id)
            .map(|(_, u)| motion::Obstacle::of_unit(u))
            .collect();
        a.units[id].motion.route.clear();
        a.units[id]
            .motion
            .move_to(&a.world, [128, 470], &body, &others, &a.rubble);
        let mut cut = false;
        let mut replay: Option<BlastRange> = None;
        for _ in 0..1200 {
            a.step();
            if let Some(b) = replay.as_mut() {
                b.step();
                assert_eq!(a.state_hash(), b.state_hash());
            }
            cut |= !a.units[id].motion.cut.is_empty();
            if cut && replay.is_none() {
                replay = Some(BlastRange::restore(c, &a.snapshot()).unwrap());
            }
            if a.units[id].motion.destination.is_none() && a.matter.felling_pending() == 0 {
                break;
            }
        }
        assert!(cut && replay.is_some(), "walker never cut a tree");
        assert!(
            a.units[id].motion.destination.is_none(),
            "walker stuck at {:?}",
            a.units[id].motion.pos
        );
        assert!(a.removed_materials[4] + a.removed_materials[5] > felled_before);
    }
    #[test]
    fn a_waiting_section_does_not_freeze_damage_elsewhere_on_the_body() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        a.patrols_running = false;
        let u = &mut a.units[0];
        for z in 0..30 {
            for y in 0..30 {
                if u.body.remove(54, y, z) {
                    u.removed.push([54, y as u8, z as u8]);
                }
            }
        }
        u.revision = u.removed.len() as u64;
        a.matter.annihilate_body(0, u.removed.len());
        u.refresh_damage(0);
        let detached = u.status.detached;
        assert!(u.status.alive && detached > 8);
        a.matter.tuning.max_flying = 0;
        a.matter.step_sections(&mut a.units);
        assert!(a.units[0].section.as_ref().unwrap().ready());
        // A hull cell outside the pending section still takes the impulse.
        let u = &a.units[0];
        let job = u.section.as_ref().unwrap();
        let hull = (0..u.body.vol.nx as usize)
            .flat_map(|x| (0..u.body.vol.ny as usize).map(move |y| [x, y, 15]))
            .find(|&[x, y, z]| {
                u.body.vol.get(x, y, z)
                    && !job.holds([x as u8, y as u8, z as u8])
                    && u.body.part_at(x, y, z) == voxel::Part::Armour
            })
            .expect("an armour cell that stays with the hull");
        let after_cut = u.body.solid_count();
        a.units[0].receive_cell(hull, 1_000_000, &c);
        a.matter.annihilate_body(0, 1);
        a.units[0].refresh_damage(0);
        assert_eq!(a.units[0].body.solid_count(), after_cut - 1);
        assert!(a.units[0].status.alive && a.units[0].section.is_some());
        let restored = BlastRange::restore(c, &a.snapshot()).unwrap();
        assert_eq!(a.state_hash(), restored.state_hash());
        assert_eq!(restored.matter.tuning.max_flying, 0);
        a.matter.tuning.max_flying = a.debris_defaults.max_flying;
        for _ in 0..40 {
            a.step();
            if a.units[0].section.is_none() {
                break;
            }
        }
        let u = &a.units[0];
        assert!(u.section.is_none());
        assert!(
            !u.body.vol.get(hull[0], hull[1], hull[2]),
            "commit resurrected the hull cell"
        );
        assert_eq!(u.body.solid_count(), after_cut - 1 - detached);
        assert_eq!(u.status.detached, 0);
        assert_eq!(
            a.matter
                .debris
                .fragments
                .iter()
                .map(|f| f.count)
                .sum::<u32>(),
            detached
        );
        assert!(a.matter.economy.ledger.balanced());
        assert_eq!(
            a.state_hash(),
            BlastRange::restore(c, &a.snapshot()).unwrap().state_hash()
        );
    }
    /// **A section job that ends without a commit hands on** (ADR-444).
    /// Cells cut loose outside a running job's domain wait for the next
    /// job; one that finished in a call with nothing to commit started
    /// none, and they hung detached, with every snapshot refused.
    #[test]
    fn cells_cut_loose_behind_a_running_section_still_leave() {
        let c = config();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        a.patrols_running = false;
        let u = &mut a.units[0];
        // A job already past its last part holds the unit's section slot.
        let mut spent = u.body.vol.clone();
        spent.cols.iter_mut().for_each(|w| *w = 0);
        u.section = Some(crate::damage::SectionJob::new(0, 0, spent));
        for z in 0..30 {
            for y in 0..30 {
                if u.body.remove(54, y, z) {
                    u.removed.push([54, y as u8, z as u8]);
                }
            }
        }
        u.revision = u.removed.len() as u64;
        a.matter.annihilate_body(0, u.removed.len());
        u.refresh_damage(0);
        let detached = u.status.detached;
        assert!(detached > 8, "nothing was cut loose");
        a.matter.step_sections(&mut a.units);
        assert!(
            a.units[0].section.is_some(),
            "the cut-loose cells were left without a job"
        );
        for _ in 0..40 {
            a.step();
            if a.units[0].status.detached == 0 {
                break;
            }
        }
        assert_eq!(a.units[0].status.detached, 0);
        assert!(BlastRange::restore(c, &a.snapshot()).is_some());
    }

    /// The owner's report: a directed-energy hit on a moving tank kept eating
    /// it for almost three seconds after the flash. The pieces cut loose were
    /// leaving one per tick while the wave waited on them (ADR-270).
    #[test]
    fn damage_arrives_with_the_wave_while_sections_are_still_leaving() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.control();
        let mut b: Option<BlastRange> = None;
        // The opening round lands on the default target; `hit` is the impact
        // of the round that actually struck the moving tank.
        let mut current = None;
        let mut hit = None;
        let mut first = None;
        let mut last = None;
        let mut death = None;
        let mut carried = 0;
        let mut stalled = 0;
        let mut previous_examined = 0;
        let mut last_removed = 0;
        for tick in 0..600u32 {
            if tick == 20 {
                a.order_move([235, 365]);
            }
            if tick == 220 {
                assert!(a.order_attack(2));
            }
            // One round only: the reload would otherwise land a second hit.
            if hit.is_some_and(|t| tick == t + 50) {
                break;
            }
            if hit.is_some() {
                carried += usize::from(a.units[2].section.is_some());
            }
            a.step();
            if let Some(r) = b.as_mut() {
                r.step();
                assert_eq!(a.state_hash(), r.state_hash(), "tick {tick}");
            }
            if a.impact.is_some() && current != Some(a.impact_tick) {
                current = Some(a.impact_tick);
                previous_examined = 0;
            }
            let u = &a.units[2];
            if u.removed.len() > last_removed {
                if hit.is_none() {
                    hit = current;
                    first = Some(tick);
                }
                last = Some(tick);
                last_removed = u.removed.len();
            }
            if !u.status.alive {
                death.get_or_insert(tick);
            }
            let examined = a.explosion.as_ref().map_or(0, |e| e.wave.examined);
            let finished = a.explosion.as_ref().is_none_or(|e| e.wave.finished());
            if hit.is_some() && !finished && examined == previous_examined {
                stalled += 1;
            }
            previous_examined = examined;
            if b.is_none() && hit.is_some_and(|t| tick == t + 2) {
                b = Some(BlastRange::restore(c, &a.snapshot()).unwrap());
            }
            assert!(a.matter.economy.ledger.balanced());
        }
        let (impact, first, last) = (hit.unwrap(), first.unwrap(), last.unwrap());
        let u = &a.units[2];
        eprintln!(
            "impact {impact} first {first} death {death:?} last {last} stalled {stalled} \
             carried {carried} removed {} detached {} finished {}",
            u.removed.len(),
            u.detached,
            a.explosion.as_ref().is_none_or(|e| e.wave.finished())
        );
        assert!(b.is_some(), "the replay never forked");
        assert_eq!(stalled, 0, "the wave paused for debris preparation");
        assert_eq!(first, impact);
        // Eight ticks is 0.27 s: the wave budget in energy-cannon.ron sweeps
        // the whole body within that, and nothing else may add to it. Where
        // the round lands on the moving hull depends on the drive model, so
        // the core is not always reached; when it is, it dies inside the same
        // window, and the hit is always a real one.
        assert!(
            last - impact <= 8 && death.is_none_or(|d| d - impact <= 8),
            "impact {impact} first {first} death {death:?} last {last}: destruction lagged the flash"
        );
        assert!(
            u.removed.len() > 2000,
            "a glancing hit: {} cells",
            u.removed.len()
        );
        // Correct centre coverage can ablate the whole struck volume: do
        // not require the old sampling holes to survive as detached sections.
        assert!(u.annihilated_mm3() > 0);
        // Pieces cut loose leave in the tick that frees them; nothing lingers.
        assert!(carried <= 2, "sections waited {carried} ticks");
    }
    #[test]
    fn material_shell_transfers_ground_and_armour_with_finite_energy_and_exact_resume() {
        let c = config();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.target = [359, 28, 312];
        layout.airburst_on_target = false;
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..300 {
            a.step();
            if a.units[0].detached > 0 {
                break;
            }
        }
        assert!(
            a.units[0].detached > 0,
            "body export path was not exercised"
        );
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        for _ in 0..300 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
            let m = &a.matter;
            assert!(m.economy.ledger.balanced());
            assert_eq!(m.economy.ledger.sunk_total(), 0);
            assert!(m.spent_mj <= m.supplied_mj);
            assert!(
                m.debris.motion_mj + m.debris.body_motion_mj
                    <= m.spent_mj * u64::from(m.tuning.motion_pct) / 100
            );
            let body = a.units.iter().map(|u| u.detached as u64).sum::<u64>();
            assert_eq!(
                m.debris
                    .fragments
                    .iter()
                    .map(|f| u64::from(f.count))
                    .sum::<u64>(),
                a.removed as u64 + body
            );
            let ground_mass = a
                .removed_materials
                .iter()
                .enumerate()
                .map(|(i, &n)| {
                    m.economy.mats.get(i as u16).map_or(0, |d| {
                        n as u64
                            * u64::from(d.density)
                            * u64::from(m.tuning.density_kg_m3_per_density)
                    })
                })
                .sum::<u64>();
            assert_eq!(
                m.debris.fragments.iter().map(|f| f.mass_g).sum::<u64>(),
                ground_mass + body * 7850
            );
        }
        assert!(
            a.matter.debris.fragments.iter().any(|f| f.resting),
            "ground={} body={} first={:?}",
            a.removed,
            a.units[0].detached,
            a.matter
                .debris
                .fragments
                .first()
                .map(|f| (f.position, f.velocity))
        );
        assert_eq!(a.units[0].annihilated_mm3(), 0);
        assert!(
            a.units[1].removed.is_empty(),
            "the wall must still protect the rear tank"
        );
    }
    /// Admission-only geometry oracle. A live scene is covered separately:
    /// waiting advances thermal/collapse time and fair finite-energy allocation.
    #[test]
    fn small_fragment_pool_pulverises_or_defers_without_changing_the_crater() {
        struct Soil;
        impl Generator for Soil {
            fn material(&self,_:u32,y:u32,_:u32)->u16 {u16::from(y<64)}
            fn soil_height(&self,_:u32,_:u32)->Option<u32> {Some(64)}
        }
        let trial=|capacity:u32,waits:bool| {
            let mut c=config();c.heat_per_cell=0;c.material_energy_j=4_000_000_000;
            let mut w=World::new(160,128,160,65536,Box::new(Soil));
            let mut dents=SurfaceWork::new();
            let mut e=Explosion::with_damage(&w,[80,63,80],&c,&[],&dents);
            let mut m=matter::Matter::new(&[]);m.begin(c.material_energy_j,c.fragment_box);
            m.tuning.max_flying=capacity;m.hull_reserve=0;m.ground_waits=waits;
            let mut removed=0u64;let mut stalled=false;let mut ticks=0;
            for tick in 0..512 {
                // Explicitly release occupied capacity, not simulated landing:
                // this oracle contains no heat, collapse or moving geometry.
                if tick%3==2 {for f in &mut m.debris.fragments {f.resting=true;f.velocity=phys::V3::ZERO;}}
                let before=removed;
                e.advance_frontier(c.wave_work_per_tick,&w,&[]);
                e.read_contacts_with(&w,c.wave_work_per_tick,&[],Some((&m,&c,m.remaining_mj)));
                e.step_with_room::<true>(&mut w,c.wave_work_per_tick,&mut[],&mut dents,&mut Vec::new(),&c,Some(&mut m),None);
                w.flush();
                removed+=w.completed().iter().filter(|(e,b)|e.mat==0 && *b!=0).count() as u64;
                m.debris.confirm(w.completed(),&mut m.economy,&m.tuning);
                let pieces=m.debris.fragments.iter().map(|f|u64::from(f.count)).sum::<u64>();
                if w.queued()==0 && m.debris.claims()==0 {
                    assert_eq!(pieces+m.admission.pulverized,removed,"unowned or duplicate removal: cap={capacity} waits={waits} tick={tick}");
                }
                assert!(m.debris.fragments.iter().filter(|f|!f.resting).count()<=capacity as usize);
                assert!(m.economy.ledger.balanced());
                stalled|=e.working() && removed==before;ticks=tick+1;
                if !e.working() && w.queued()==0 && m.debris.claims()==0 {break;}
            }
            assert!(!e.working() && w.queued()==0 && m.debris.claims()==0,"admission did not drain");
            assert!(removed>100);assert_eq!(m.admission.ground[1],0,"fixture exhausted its fracture budget");
            if waits {assert!(stalled,"waiting policy never waited");}
            else if capacity==16 {assert!(m.admission.pulverized>0);}
            let profile:Vec<_>=(48..112).flat_map(|z|(0..64).flat_map(move|y|(48..112).map(move|x|(x,y,z))))
                .map(|(x,y,z)|w.material(x,y,z)).collect();
            println!("POOL_CRATER capacity={capacity} waits={waits} ticks={ticks} removed={removed} spent={}",m.spent_mj);
            (profile,removed,m.spent_mj)
        };
        let ordinary=trial(4096,false);
        for waits in [false,true] {assert_eq!(trial(16,waits),ordinary,"waits={waits}");}
    }
    #[test]
    fn switching_to_annihilation_keeps_existing_physical_debris() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut r = BlastRange::with_layout(config(), layout).unwrap();
        for _ in 0..400 {
            r.step();
        }
        let count = r
            .matter
            .debris
            .fragments
            .iter()
            .map(|f| u64::from(f.count))
            .sum::<u64>();
        let detached_before = r
            .units
            .iter()
            .map(|u| (u.detached + u.seg_detached) as u64)
            .sum::<u64>();
        r.config =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        r.aim = Some([359, 28, 312]);
        assert!(r.refire());
        for _ in 0..200 {
            r.step();
        }
        // Whole pieces cut loose stay matter under any weapon: sections of
        // the root and shed segments alike.
        assert_eq!(
            r.matter
                .debris
                .fragments
                .iter()
                .map(|f| u64::from(f.count))
                .sum::<u64>(),
            count
                + r.units
                    .iter()
                    .map(|u| (u.detached + u.seg_detached) as u64)
                    .sum::<u64>()
                - detached_before
        );
        assert!(r.matter.economy.ledger.sunk_total() > 0 && r.matter.economy.ledger.balanced());
        assert_eq!(
            r.state_hash(),
            BlastRange::restore(r.config, &r.snapshot())
                .unwrap()
                .state_hash()
        );
    }
    /// Стойкость мишеней принадлежит раскладке, а не пресету оружия.
    ///
    /// `with_layout` ставит её при сборке; смена оружия заменяет
    /// конфигурацию целиком и обязана вернуть её на место. Раньше это
    /// помнило окно, и проверить это было нечем (ADR-269).
    #[test]
    fn reconfigure_keeps_the_layout_resistance_when_the_weapon_changes() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let wanted = layout.unit_resistance;
        let mut r = BlastRange::with_layout(
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap(),
            layout,
        )
        .unwrap();
        assert_eq!(r.config.unit_ablation_resistance, wanted);
        let shell = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        // Проверка имеет смысл только пока пресет сам по себе даёт другое
        // число: иначе она пройдёт и без единой строки `reconfigure`.
        assert_ne!(shell.unit_ablation_resistance, wanted);
        r.reconfigure(shell);
        assert_eq!(r.config.unit_ablation_resistance, wanted);
    }
    #[test]
    fn course_keeps_the_walkers_higher_step_limit() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let course = layout.course.as_ref().unwrap();
        let r = BlastRange::with_layout(config(), layout.clone()).unwrap();
        assert_eq!(r.gun.motion.step, course.step_height);
        for (u, def) in r.units.iter().zip(&layout.units) {
            if def.kind==RangeUnitKind::Tank {
                assert_eq!(u.motion.step,course.step_height);
            } else {
                assert!(u.motion.step>course.walker_step_height);
                assert!(u.motion.step<=10,"course override lost the multiped capability cap");
            }
        }
        assert!(r.units.iter().any(|u| u.kind == RangeUnitKind::Strider));
    }
    #[test]
    fn patrols_complete_two_laps_and_movement_resumes_exactly() {
        let mut a = BlastRange::with_layout(
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap(),
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap(),
        )
        .unwrap();
        a.control();
        let mut highest = [16; 2];
        let mut tilted = false;
        for _ in 0..9000 {
            a.step();
            for (i, high) in highest.iter_mut().enumerate() {
                *high = (*high).max(a.units[i + 2].at[1]);
            }
            tilted |= a.units[2].motion.hull.up.x.abs() > Fx::from_ratio(1, 100);
            if a.units[2..].iter().all(|u| u.motion.laps >= 2) {
                break;
            }
        }
        for u in &a.units[2..] {
            assert!(
                u.motion.laps >= 2,
                "kind {:?} at {:?} laps {} blocked {} waypoint {} cursor {}/{} head {} path {:?}",
                u.kind,
                u.at,
                u.motion.laps,
                u.motion.blocked,
                u.motion.waypoint,
                u.motion.cursor,
                u.motion.path.len(),
                u.motion.drive.head,
                u.motion.path
            );
        }
        assert!(
            highest[0] > 20 && highest[1] > 19 && tilted,
            "ramps {highest:?}"
        );
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        for _ in 0..100 {
            a.step();
            b.step();
        }
        assert_eq!(a.state_hash(), b.state_hash());
        assert!(a.order_move([245, 340]));
        for _ in 0..300 {
            a.step();
        }
        assert!(
            (a.gun.at[0] - 245).abs() < 8,
            "gun {:?} motion {:?}",
            a.gun.at,
            a.gun.motion
        );
        assert!(a.order_attack(2));
        let removed = a.units[2].removed.len();
        let mut impacted = false;
        for _ in 0..240 {
            a.step();
            impacted |= a.impact.is_some();
        }
        assert!(impacted, "attack never produced an impact");
        assert!(
            a.units[2].removed.len() > removed,
            "moving target must take spatial damage"
        );
    }
    #[test]
    fn player_tank_muzzle_uses_the_actual_tilted_and_turned_barrel() {
        let mut r = BlastRange::new(
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap(),
        );
        r.gun.motion.hull.up =
            crate::damage::V3::new(Fx::from_ratio(1, 10), Fx::ONE, Fx::from_ratio(-1, 5));
        r.turret.angle = fx::angle::FULL / 7;
        r.gun.update_pose(r.turret.angle);
        let actual = r.stream_muzzles();
        assert_eq!(actual.len(), 1);
        assert_eq!(r.muzzle(), actual[0]);
    }
    #[test]
    fn off_axis_aim_rotates_muzzle_without_increasing_horizontal_speed_and_resumes() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.fire_tick = 0;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.blocks.clear();
        layout.units.clear();
        layout.course = None;
        layout.target = [450, 24, 380];
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        let forward = weapons::muzzles(&a.gun, 0)[0];
        assert!(a.muzzle()[2] > forward[2]);
        assert!(a.muzzle()[0] < forward[0]);
        a.step();
        let speed = a.velocity[0]
            .mul(a.velocity[0])
            .add(a.velocity[2].mul(a.velocity[2]))
            .sqrt();
        assert!(speed.sub(Fx::from_int(c.shell_speed)).abs() < Fx::from_ratio(1, 1000));
        let bytes = a.snapshot();
        let mut b = BlastRange::restore(c, &bytes).unwrap();
        for _ in 0..150 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        assert!(a.impact.is_some());
    }
    #[test]
    fn steel_receives_work_and_repeated_rounds_erode_its_front_without_immunity() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..250 {
            r.step();
        }
        let steel: Vec<_> = r
            .surface_work
            .iter()
            .filter(|(p, _)| material(&r.world, **p) == 3)
            .map(|(p, w)| (*p, *w))
            .collect();
        assert!(steel.len() > 100, "steel did not receive surface work");
        assert_eq!(r.removed_materials[3], 0);
        assert!(!r.units[0].dents.is_empty());
        assert!(r.units[1].dents.is_empty() && r.units[1].removed.is_empty());
        // Work is spatial and remains part of the snapshot, not a global HP bar.
        for (p, _) in &steel {
            assert!(p[0] < 400);
        }
        for _ in 0..6 {
            assert!(r.refire());
            assert!(!r.refire(), "a charging shot was overwritten");
            let bytes = r.snapshot();
            let mut resumed = BlastRange::restore(c, &bytes).unwrap();
            for _ in 0..160 {
                r.step();
                resumed.step();
            }
            assert_eq!(r.state_hash(), resumed.state_hash());
        }
        assert!(
            r.removed_materials[3] > 0,
            "steel remained immune to repeated work"
        );
        assert!(
            r.units[1].removed.is_empty(),
            "small front scars punched through the thick core"
        );
    }
    #[test]
    fn stronger_round_breaks_steel_and_work_stays_local_on_the_body() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        c.energy *= 4;
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..300 {
            r.step();
        }
        assert!(r.removed_materials[3] > 0);
        let mut u = RangeUnit::new([100, 16, 100]);
        let mut chosen = None;
        for z in 0..u.body.vol.nz as usize {
            for y in 0..u.body.vol.ny as usize {
                for x in 0..u.body.vol.nx as usize {
                    if u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) == voxel::Part::Armour {
                        chosen = Some([x, y, z]);
                    }
                }
            }
        }
        let p = chosen.unwrap();
        let q = u.world_pos(p);
        let cost = unit_work(&u.body, p, &c);
        u.receive(q, cost / 2, &c);
        assert!(u.solid(q));
        assert_eq!(u.dents.len(), 1);
        assert!(u.removed.is_empty());
        u.receive(q, cost - cost / 2, &c);
        assert!(!u.solid(q));
        assert_eq!(u.removed.len(), 1);
        assert!(u.dents.is_empty());
    }
    #[test]
    fn weapon_switch_restores_the_original_generator_and_roster() {
        let energy =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        for (initial, current) in [(config(), energy), (energy, config())] {
            let mut a = BlastRange::new(initial);
            for _ in 0..200 {
                a.step();
            }
            a.config = current;
            let b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
            assert_eq!(a.state_hash(), b.state_hash());
            assert_eq!(a.units.len(), b.units.len());
            for x in [234, 258, 340, 394, 418] {
                assert_eq!(a.world.material(x, 30, 336), b.world.material(x, 30, 336));
            }
        }
    }

    /// Re-qualified for ADR-681: under the stock policy a ground cell with
    /// no slot is pulverised and the wave never stops inside a contact.
    /// The waiting policy a mod may keep still stops there and resumes.
    #[test]
    fn a_single_fragment_slot_progresses_and_resumes_inside_a_contact() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.target = [359, 28, 312];
        layout.airburst_on_target = false;
        let c = config();
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        a.matter.tuning.max_flying = 1;
        std::sync::Arc::make_mut(&mut a.battle.tuning).ground_waits_for_pool = true;
        for _ in 0..400 {
            a.step();
            if a.explosion
                .as_ref()
                .is_some_and(|e| e.contact_cursor > 0 || e.body_cursor > 0)
            {
                break;
            }
        }
        assert!(a
            .explosion
            .as_ref()
            .is_some_and(|e| e.contact_cursor > 0 || e.body_cursor > 0));
        assert_eq!(a.matter.debris.fragments.len(), 1);
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        b.matter.tuning.max_flying = 1;
        std::sync::Arc::make_mut(&mut b.battle.tuning).ground_waits_for_pool = true;
        for _ in 0..300 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
            assert!(a.matter.economy.ledger.balanced());
            assert!(
                a.matter
                    .debris
                    .fragments
                    .iter()
                    .filter(|f| !f.resting)
                    .count()
                    <= 1
            );
        }
        assert!(
            a.matter
                .debris
                .fragments
                .iter()
                .map(|f| f.count)
                .sum::<u32>()
                > 1
        );
    }

    #[test]
    fn failed_move_retries_after_obstacle_leaves_and_stop_cancels_it() {
        let mut a = BlastRange::new(config());
        let goal = [180, 336];
        let obstacle = motion::Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [
                Fx::from_int(goal[0]),
                Fx::from_int(FLOOR),
                Fx::from_int(goal[1]),
            ],
            head: 0,
            half: [Fx::from_int(32); 2],
            ..Default::default()
        };
        assert!(a
            .gun
            .motion
            .move_to(&a.world, goal, &a.gun.body, &[obstacle], &a.rubble));
        // Global planning ignores moving bodies until contact. Drive into
        // the occupied route before checking recovery from that contact.
        let mut contact_tick = None;
        for tick in 0..300 {
            a.gun.motion.step(
                &a.world,
                &a.gun.body,
                true,
                true,
                a.gun.mobility,
                &[obstacle],
                tick,
                a.config.gravity,
                &a.rubble,
                &nav::vehicle::Changed::default(),
            );
            if a.gun.motion.blocked && !a.gun.motion.searching() {
                contact_tick = Some(tick);
                break;
            }
        }
        let contact_tick = contact_tick.expect("the occupied route did not cause contact");
        assert!(!a.gun.motion.searching());
        assert!(a.gun.motion.blocked);
        assert_eq!(a.gun.motion.destination, Some(goal));
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        let blocked_at = b.gun.motion.pos;
        for tick in contact_tick + 1..contact_tick + 301 {
            b.gun.motion.step(
                &b.world,
                &b.gun.body,
                true,
                true,
                b.gun.mobility,
                &[],
                tick,
                b.config.gravity,
                &b.rubble,
                &nav::vehicle::Changed::default(),
            );
            if b.gun.motion.destination.is_none() {
                break;
            }
        }
        assert!(b.gun.motion.pos[0] > blocked_at[0]);
        assert_eq!(b.gun.motion.destination, None);
        a.gun.motion.stop();
        a.gun.motion.step(
            &a.world,
            &a.gun.body,
            true,
            true,
            a.gun.mobility,
            &[],
            a.gun.motion.replan,
            a.config.gravity,
            &a.rubble,
            &nav::vehicle::Changed::default(),
        );
        assert!(a.gun.motion.path.is_empty());
        assert_eq!(a.gun.motion.destination, None);
    }

    #[test]
    fn a_tick_that_begins_a_search_does_not_also_walk_it() {
        // Beginning a search is a slice of work by itself (ADR-314): the
        // goal is probed from all eight headings over a ring of cells and
        // the straight run to it is walked pose by pose. The frontier
        // waits for the next tick, so one tick never pays for both.
        let mut r = BlastRange::new(config());
        assert!(fine_order(&mut r, [128, 470]), "the order was refused");
        assert!(
            r.gun.motion.searching(),
            "the goal answered at once; this test needs one that does not"
        );
        assert_eq!(
            r.gun.motion.frontier_nodes(),
            0,
            "the tick that began the search also walked its frontier"
        );
        for _ in 0..3 {
            r.step();
        }
        assert!(
            !r.gun.motion.searching() || r.gun.motion.frontier_nodes() > 0,
            "the frontier stood still after the tick that began it"
        );
    }
    #[test]
    fn a_tick_begins_no_more_searches_than_the_ceiling_allows() {
        // Beginning a search costs a hundred times a slice of one
        // (ADR-312), so a tick begins only so many and the hulls over the
        // ceiling keep their orders for the next tick. Every hull still
        // gets its route: the patrol drives on.
        let layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
                .unwrap();
        let mut r = BlastRange::with_layout(config(), layout).unwrap();
        r.control();
        assert_eq!(
            r.navigation.searches_started_per_tick, 1,
            "the data's ceiling"
        );
        let began = |r: &BlastRange| {
            r.units.iter().filter(|u| u.motion.started_search()).count()
                + usize::from(r.gun.motion.started_search())
        };
        let mut started = vec![false; r.units.len()];
        for _ in 0..400 {
            r.step();
            let n = began(&r);
            assert!(n <= 1, "{n} searches began in one tick");
            for (seen, u) in started.iter_mut().zip(&r.units) {
                *seen |= u.motion.started_search();
            }
        }
        for (id, u) in r.units.iter().enumerate() {
            if !u.motion.route.is_empty() {
                assert!(started[id], "patrol {id} was starved by the start ceiling");
            }
        }
        assert!(
            r.units.iter().any(|u| !u.motion.path.is_empty()),
            "no hull ever got a route"
        );
        // Without the ceiling the hulls pile into the same tick, which is
        // what made the dearest tick of the range.
        let layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
                .unwrap();
        let mut loose = BlastRange::with_layout(config(), layout).unwrap();
        loose.control();
        loose.navigation.searches_started_per_tick = usize::MAX;
        let mut worst = 0;
        for _ in 0..400 {
            loose.step();
            worst = worst.max(began(&loose));
        }
        assert!(worst > 1, "the ceiling was not what kept them apart");
    }
    #[test]
    fn a_layout_says_how_wide_its_world_is() {
        // The size of the range lives in its layout, not in the code
        // (ADR-315): the game is to have a kilometre, and the tests a
        // range small enough to build hundreds of times. A preset from
        // before keeps the stock range, and the planner's bounds follow
        // the world instead of the old six hundred and forty.
        let stock = BlastRange::new(config());
        assert_eq!(stock.size(), SIZE, "no layout, stock range");
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
                .unwrap();
        assert_eq!(
            layout.size, SIZE,
            "a preset without a size keeps the stock one"
        );
        layout.size = [1024, 192, 1024];
        let mut wide = BlastRange::with_layout(config(), layout).unwrap();
        assert_eq!(wide.size(), [1024, 192, 1024]);
        assert_eq!(
            [wide.world.nx, wide.world.ny, wide.world.nz],
            [1024, 192, 1024],
            "the world was built to the layout's size"
        );
        assert!(
            material(&wide.world, [900, 10, 900]) != 0,
            "the far corner of the wider world has no ground"
        );
        // An order out where the stock range has no room at all.
        let far = [900, 900];
        wide.gun.motion.move_to(
            &wide.world,
            far,
            &wide.gun.body,
            &[],
            &nav::vehicle::Rubble::new(),
        );
        assert_eq!(
            wide.gun.motion.destination,
            Some(far),
            "the planner's bounds did not follow the world"
        );
        let mut narrow = BlastRange::new(config());
        narrow.gun.motion.move_to(
            &narrow.world,
            far,
            &narrow.gun.body,
            &[],
            &nav::vehicle::Rubble::new(),
        );
        assert_eq!(
            narrow.gun.motion.destination, None,
            "the stock range accepted an order outside itself"
        );
    }
    #[test]
    fn the_column_of_the_range_matches_its_voxels() {
        // The generator answers a whole column at once (ADR-319), with
        // everything that depends only on (x, z) worked out once. The
        // answer has to be the same as the per-voxel walk to the bit,
        // or the world is built one way and read another. Checked on
        // both ranges the code makes: the bare one and the one a layout
        // lays out, with its blocks, its course and its clearings.
        let layouts = [
            None,
            Some(
                modding::range::RangeLayout::from_ron(include_str!(
                    "../../../data/range-cover.ron"
                ))
                .unwrap(),
            ),
        ];
        for layout in layouts {
            for extended in [false, true] {
                let gen = RangeTerrain::new(extended, layout.clone());
                let mut col = vec![0u16; SIZE[1] as usize];
                let mut solid = 0usize;
                let mut kinds = std::collections::BTreeSet::new();
                // Every seventh column: the walk is the reference, and
                // over four hundred thousand columns of it is a minute.
                for z in (0..SIZE[2]).step_by(7) {
                    for x in (0..SIZE[0]).step_by(7) {
                        gen.column(x, z, 0, &mut col);
                        for (y, &m) in col.iter().enumerate() {
                            assert_eq!(
                                m,
                                gen.material(x, y as u32, z),
                                "column {x},{z} at {y}, extended={extended}"
                            );
                            if m != 0 {
                                solid += 1;
                                kinds.insert(m);
                            }
                        }
                    }
                }
                assert!(solid > 100_000, "the range came out empty: {solid}");
                assert!(
                    kinds.len() >= 4,
                    "only {kinds:?} of the range's materials were seen"
                );
            }
        }
    }
    #[test]
    fn cached_tree_columns_and_empty_sky_match_uncached_material() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let plain = RangeTerrain::new(true, Some(layout.clone()));
        let cached = RangeTerrain::new(true, Some(layout.clone())).with_tree_cache(layout.size);
        let mut columns = std::collections::BTreeSet::new();
        for z in (0..layout.size[2]).step_by(397) {
            for x in (0..layout.size[0]).step_by(331) {
                columns.insert((x, z));
            }
        }
        // Cover trunks, crowns, neighbouring cells and the last partial tile.
        for (cx, cz) in [(0u32, 0u32), (12, 7), (75, 93), (200, 250), (356, 356)] {
            let seed = cx.wrapping_mul(73856093u32) ^ cz.wrapping_mul(19349663u32);
            let tx = cx * 28 + 8 + seed % 11;
            let tz = cz * 28 + 8 + (seed >> 7) % 11;
            for dz in -9..=9 {
                for dx in -9..=9 {
                    let x = tx as i32 + dx;
                    let z = tz as i32 + dz;
                    if x >= 0 && z >= 0 && x < layout.size[0] as i32 && z < layout.size[2] as i32 {
                        columns.insert((x as u32, z as u32));
                    }
                }
            }
        }
        let mut expected = [0u16; 192];
        let mut actual = [0u16; 192];
        for (x, z) in columns {
            plain.column(x, z, 0, &mut expected);
            cached.column(x, z, 0, &mut actual);
            assert_eq!(actual, expected, "cached column {x},{z}");
            // Material reads use the independent per-voxel path.
            for (y, &mat) in actual.iter().enumerate() {
                assert_eq!(mat, cached.material(x, y as u32, z), "{x},{y},{z}");
            }
            cached.column(x, z, 64, &mut actual[64..]);
            assert_eq!(actual, expected, "offset column {x},{z}");
        }
    }
    #[test]
    fn all_sector_blocks_cutouts_and_index_boundaries_match_authored_material() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        let mut columns = std::collections::BTreeSet::new();
        for b in &layout.blocks {
            for x in [
                b.min[0] - 1,
                b.min[0],
                (b.min[0] + b.max[0]) / 2,
                b.max[0] - 1,
                b.max[0],
            ] {
                for z in [
                    b.min[2] - 1,
                    b.min[2],
                    (b.min[2] + b.max[2]) / 2,
                    b.max[2] - 1,
                    b.max[2],
                ] {
                    columns.insert([x, z]);
                }
            }
        }
        for zone in &layout.zones {
            for x in (zone.min[0] - 1..=zone.max[0]).step_by(127) {
                for z in (zone.min[1] - 1..=zone.max[1]).step_by(127) {
                    columns.insert([x, z]);
                }
            }
        }
        for [x, z] in columns {
            let mut col = [0u16; 192];
            gen.column(x as u32, z as u32, 0, &mut col);
            for (y, &mat) in col.iter().enumerate() {
                assert_eq!(
                    mat,
                    gen.material(x as u32, y as u32, z as u32),
                    "{x},{y},{z}"
                );
                // Independent full walk verifies broad-phase candidates and last-writer order.
                if let Some(b) = layout
                    .blocks
                    .iter()
                    .rev()
                    .find(|b| b.contains([x, y as i32, z]))
                {
                    assert_eq!(mat, b.material, "authored block at {x},{y},{z}");
                }
            }
        }
    }
    #[test]
    fn road_segment_index_matches_all_segments_at_verges_caps_and_tile_edges() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        let mut points = std::collections::BTreeSet::new();
        for x in (0..layout.size[0] as i32).step_by(128) {
            for z in (0..layout.size[2] as i32).step_by(128) {
                for offset in [-1, 0, 1] {
                    points.insert([x + offset, z]);
                    points.insert([x, z + offset]);
                }
            }
        }
        for road in &layout.roads {
            for segment in road.points.windows(2) {
                for t in 0..=8 {
                    let at = [0, 1].map(|axis| {
                        segment[0][axis] + (segment[1][axis] - segment[0][axis]) * t / 8
                    });
                    for margin in [0, 10, 20] {
                        let radius = road.width / 2 + margin;
                        for delta in [-1, 0, 1] {
                            for axis in 0..2 {
                                for sign in [-1, 1] {
                                    let mut p = at;
                                    p[axis] += sign * (radius + delta);
                                    points.insert(p);
                                }
                            }
                        }
                    }
                }
            }
        }
        for [x, z] in points {
            if x < 0 || z < 0 || x >= layout.size[0] as i32 || z >= layout.size[2] as i32 {
                continue;
            }
            for margin in [0, 10, 20] {
                let expected = layout.roads.iter().any(|road| {
                    let radius = i128::from(road.width / 2 + margin);
                    road.points.windows(2).any(|s| {
                        let [dx, dz] = [0, 1].map(|i| i128::from(s[1][i] - s[0][i]));
                        let px = i128::from(x - s[0][0]);
                        let pz = i128::from(z - s[0][1]);
                        let length = dx * dx + dz * dz;
                        let dot = px * dx + pz * dz;
                        // Independent endpoint/cross-product form of distance.
                        if dot <= 0 {
                            px * px + pz * pz <= radius * radius
                        } else if dot >= length {
                            (px - dx) * (px - dx) + (pz - dz) * (pz - dz) <= radius * radius
                        } else {
                            let cross = px * dz - pz * dx;
                            cross * cross <= radius * radius * length
                        }
                    })
                });
                assert_eq!(
                    gen.road_at(x as u32, z as u32, margin),
                    expected,
                    "{x},{z}+{margin}"
                );
            }
        }
    }
    #[test]
    fn quarries_map_has_deep_cuts_solid_bridges_rock_peaks_and_local_forests() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/range-quarries.ron"
        ))
        .unwrap();
        let layout = RangeLayout::from_ron(&source).unwrap();
        assert_eq!(layout.size, [10000, 1024, 10000]);
        assert_eq!(layout.ground_level, 256);
        assert!(!layout.procedural_relief);
        assert_eq!(layout.canyons.len(), 7);
        assert_eq!(layout.necks.len(), 1);
        assert_eq!(layout.canyon_ramps.len(), 6);
        assert_eq!(layout.peaks.len(), 4);
        let gen = RangeTerrain::new(false, Some(layout.clone())).with_tree_cache(layout.size);
        for y in 0..1024 {
            let expected = if y < 16 { 6 } else { 0 };
            assert_eq!(gen.material(4500, y, 5000), expected, "canyon floor at y={y}");
            let bridge = match y {
                0..=15 => 6,
                240..=255 => 3,
                _ => 0,
            };
            assert_eq!(gen.material(3700, y, 5000), bridge, "west bridge at y={y}");
            let neck = match y {
                0..=254 => 6,
                255 => 8,
                _ => 0,
            };
            assert_eq!(gen.material(5030, y, 5000), neck, "natural neck at y={y}");
            assert_eq!(gen.material(6300, y, 5000), bridge, "east bridge at y={y}");
        }
        assert_eq!(gen.material(3700, 16, 4900), 2);
        assert_eq!(gen.material(3700, 239, 4900), 2);
        assert_eq!(gen.canyon_floor(5030, 5000), None);
        assert_eq!(gen.canyon_ramp_height(1600, 3700), Some(136));
        assert_eq!(gen.material(1600, 135, 3700), 8);
        assert_eq!(gen.material(1600, 136, 3700), 0);
        assert_eq!(layout.canyon_ramps[0].height(2200, 4050), Some(76));
        assert_eq!(gen.canyon_ramp_height(2200, 4050), Some(76));
        for (x, z) in [(4778, 3750), (5234, 3670), (4778, 3838)] {
            assert_eq!(gen.column_of(x, z).rock, None, "prepared approach stone at {x},{z}");
            assert_eq!(gen.material(x, 256, z), 0, "fast-path approach stone at {x},{z}");
        }
        let peak = (0..1024).rev().find(|&y| gen.material(1900, y, 7500) != 0).unwrap();
        assert!(peak > 400);
        assert_eq!(gen.material(1900, peak, 7500), 6);
        assert_eq!(gen.material(1900, 256, 7500), 6);
        assert_eq!(gen.material(1900, 255, 7500), 6);
        let (px, pz) = (0..layout.size[0])
            .step_by(100)
            .flat_map(|x| (0..layout.size[2]).step_by(100).map(move |z| (x, z)))
            .find(|&(x, z)| {
                let column = gen.column_of(x, z);
                column.mountain && column.ground > 400
            })
            .expect("a high rock column for a partial slice");
        let mut peak_slice = [0u16; 72];
        gen.column(px, pz, 160, &mut peak_slice);
        for (dy, &mat) in peak_slice.iter().enumerate() {
            assert_eq!(mat, gen.material(px, 160 + dy as u32, pz), "partial peak column at {dy}");
        }
        let forests = layout.forest_regions.as_ref().unwrap();
        let mut trees = 0;
        for cz in 0..layout.size[2].div_ceil(28) {
            for cx in 0..layout.size[0].div_ceil(28) {
                if let Some((_, _, tx, tz)) = gen.tree_cell(cx, cz) {
                    assert!(forests.iter().any(|f| f.contains(tx as i32, tz as i32)));
                    trees += 1;
                }
            }
        }
        assert!((100..5000).contains(&trees), "unexpected forest size {trees}");
        assert_eq!(gen.soil_height(4500, 5000), Some(16));
        assert_eq!(gen.soil_height(1600, 3700), Some(136));
        assert_eq!(gen.soil_height(600, 600), Some(256));
        assert_eq!(gen.material(600, 32, 600), 6);
        assert_eq!(gen.uniform_box([600, 0, 600], [632, 32, 632]), Some(6));
        assert!(
            gen.material_candidates([600, 0, 600], [632, 32, 632])
                .unwrap()
                .contains(&6)
        );
        for (x, z) in [
            (600, 600),
            (1900, 7500),
            (1700, 6500),
            (5030, 5000),
            (1600, 3700),
            (4500, 5000),
            (4400, 4200),
            (4750, 4700),
            (5250, 5300),
            (5000, 5000),
            (3700, 4500),
            (3700, 5000),
            (3700, 5500),
            (3700, 6500),
            (3722, 6494),
            (6300, 3600),
            (6300, 6500),
            (2800, 5000),
            (7200, 5000),
            (5000, 7000),
            (5000, 2000),
        ] {
            let mut column = [0u16; 1024];
            gen.column(x, z, 0, &mut column);
            for (y, &mat) in column.iter().enumerate() {
                assert_eq!(mat, gen.material(x, y as u32, z), "column {x},{y},{z}");
            }
            // Verify 32-voxel chunk-sized column slices (used by World::materialize) match point queries.
            for y0 in (0..1024u32).step_by(32) {
                let mut slice = [0u16; 32];
                gen.column(x, z, y0, &mut slice);
                assert_eq!(
                    &slice[..],
                    &column[y0 as usize..(y0 as usize + 32)],
                    "chunk slice {x},{y0},{z}"
                );
            }
        }
    }

    #[test]
    fn alpine_pass_quarries_have_closed_walls_and_open_bridge_spans() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/range-alpine-pass.ron"
        ))
        .unwrap();
        let layout = RangeLayout::from_ron(&source).expect("alpine pass layout");
        assert_eq!(layout.size, [10000, 1280, 10000]);
        assert!(layout.battle && layout.canyon_ramps.is_empty());
        placement::Validator.validate(&layout).unwrap();
        let gen = RangeTerrain::new(false, Some(layout));
        for (x, z) in [(2060, 4790), (7940, 5210)] {
            assert_eq!(gen.canyon_floor(x, z), Some(16));
            assert_eq!(gen.material(x, 15, z), 6);
            assert_eq!(gen.material(x, 16, z), 0);
            // Both banks step in from valley level to rock benches.
            for dz in [-850, 850] {
                assert_eq!(gen.canyon_floor(x, (z as i32 + dz) as u32), None);
            }
            for dz in [-600, 600] {
                let terrace = gen.canyon_floor(x, (z as i32 + dz) as u32).unwrap();
                assert!((48..240).contains(&terrace));
            }
        }
        for (x, z) in [(3480, 4880), (6520, 5120)] {
            assert_eq!(gen.material(x, 200, z), 0);
            assert_eq!(gen.material(x, 271, z), 3);
            assert_eq!(gen.material(x, 272, z), 0);
        }
        for (x, z) in [
            (3100, 4880),
            (3860, 4880),
            (6140, 5120),
            (6900, 5120),
        ] {
            assert_eq!(gen.material(x, 271, z), 3);
            assert_eq!(gen.material(x, 272, z), 0);
        }
        assert_eq!(gen.canyon_floor(5000, 5000), None);
        assert_eq!(gen.column_of(5000, 5000).ground, 272);
        assert!(gen.column_of(2110, 7550).ground > 770);
        assert!(gen.column_of(7890, 2450).ground > 770);
    }

    #[test]
    fn roads_link_sectors_and_keep_the_driving_strip_free_of_trees() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout));
        // These two midpoints lie between prepared sectors, where natural
        // hills and the procedural forest would otherwise fill the gap.
        for (x, z) in [(900, 420), (3900, 730)] {
            assert!(gen.road_at(x, z, 0));
            let ground = FLOOR as u32;
            assert_eq!(gen.material(x, ground - 1, z), 8);
            for y in ground..ground + 48 {
                assert_eq!(gen.material(x, y, z), 0, "road blocked at {x},{y},{z}");
            }
        }
        // The north road leaves the flat mobility course beside a natural
        // ridge here; its centerline must not form a step.
        for x in (5180..5580).step_by(20) {
            let z = 800 + (x - 5200).max(0) * 80 / 980;
            assert_eq!(gen.column_of(x as u32, z as u32).ground, FLOOR as u32);
        }
        assert!(gen.road_at(6750, 1490, 0));
        assert_eq!(gen.material(6750, FLOOR as u32 - 1, 1490), 6);
        assert_eq!(gen.material(6750, 40, 1490), 0);
        assert!(!gen.road_at(900, 600, 0));
    }
    #[test]
    fn shield_emitters_leave_the_western_firing_lane_open() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        for x in (6180..6475).step_by(8) {
            assert!(
                !layout
                    .blocks
                    .iter()
                    .any(|b| b.material != 0 && b.contains([x, 24, 880])),
                "shield firing lane blocked at {x}"
            );
        }
    }
    #[test]
    fn viaduct_has_a_clear_underpass_and_a_destructible_span_and_pillar() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        assert!(layout.zones.iter().any(|zone| zone.name == "Эстакада"));
        assert!(gen.road_at(8100, 3500, 0));
        assert_eq!(gen.material(8100, 40, 3500), 0);
        assert_eq!(gen.material(8100, 95, 3500), 3);
        assert_eq!(gen.material(8290, 42, 3490), 2);
        assert_eq!(gen.material(8140, 96, 3490), 3);
        for x in (7800..8280).step_by(8) {
            let z = 3590 - (x - 7800) * 100 / 490;
            assert_eq!(gen.material(x, 42, z), 0, "firing lane blocked at {x},{z}");
        }
    }
    #[test]
    fn timber_depot_has_clear_access_and_two_material_targets() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        assert!(layout.zones.iter().any(|zone| zone.name == "Лесной склад"));
        assert!(gen.road_at(8317, 6000, 0));
        assert!(gen.road_at(8140, 6010, 0));
        assert_eq!(gen.material(8317, 40, 6000), 0);
        assert_eq!(gen.material(8550, 84, 5990), 5);
        assert_eq!(gen.material(8520, 34, 6260), 5);
        for x in (7970..8470).step_by(10) {
            let z = 6010 - (x - 7970) * 20 / 580;
            assert_eq!(
                gen.material(x, 42, z),
                0,
                "depot firing lane blocked at {x},{z}"
            );
        }
    }
    #[test]
    fn full_authored_map_roundtrips_layout_text_above_the_old_64k_ceiling() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let preset = modding::range_skirmish::WorldBattle::from_ron(include_str!(
            "../../../data/battle-world.ron"
        ))
        .unwrap();
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let sim = BlastRange::world_battle(c, layout, preset).unwrap();
        let text = sim.layout.as_ref().unwrap().to_ron().unwrap();
        assert!(
            text.len() > 65536 && text.len() < 256 * 1024,
            "layout bytes {}",
            text.len()
        );
        let bytes = sim.snapshot();
        let restored = BlastRange::restore(c, &bytes).expect("full supported map snapshot");
        assert_eq!(restored.snapshot(), bytes);
        assert_eq!(restored.state_hash(), sim.state_hash());
        // Keep a finite corruption guard, including a real oversized payload.
        let pos = bytes
            .windows(text.len())
            .position(|w| w == text.as_bytes())
            .unwrap();
        let oversized = 256 * 1024 + 1;
        let mut corrupt = bytes[..pos].to_vec();
        corrupt[pos - 4..pos].copy_from_slice(&(oversized as u32).to_le_bytes());
        corrupt.extend_from_slice(text.as_bytes());
        corrupt.resize(pos + oversized, b' ');
        corrupt.extend_from_slice(&bytes[pos + text.len()..]);
        assert!(BlastRange::restore(c, &corrupt).is_none());
    }

    #[test]
    fn caldera_has_two_armies_and_three_open_crossings() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-caldera.ron")).unwrap();
        assert_eq!([layout.size[0], layout.size[2]], [10_000; 2]);
        assert!(layout.battle && !layout.allow_overlap);
        let terrain = placement::Validator::default().prepare(&layout).unwrap();
        let west = layout.units.iter().filter(|u| u.allied);
        assert_eq!(west.clone().count(), 20);
        assert_eq!(layout.units.len(), 40);
        for unit in west {
            let [x, y, z] = unit.at;
            assert!(layout.units.iter().any(|other| {
                !other.allied && other.kind == unit.kind && other.at == [10_000 - x, y, z]
            }));
        }
        // Each main route runs apron to apron through a distinct pass.
        for (index, z) in [(0, 4730), (2, 1580), (3, 8500)] {
            let points = &layout.roads[index].points;
            assert_eq!(points.first(), Some(&[1450, 5000]));
            assert_eq!(points.last(), Some(&[8550, 5000]));
            assert!(points.contains(&[5000, z]));
        }
        // Walk each centreline at one-cell intervals. Check a 4.8 m corridor
        // through the actual generated slopes, trees and authored structures.
        for road in &layout.roads {
            for pair in road.points.windows(2) {
                let [x, z] = pair[0];
                let dx = pair[1][0] - x;
                let dz = pair[1][1] - z;
                let length = (dx * dx + dz * dz).isqrt();
                let n = dx.abs().max(dz.abs());
                for i in 0..=n {
                    let cx = x + i * dx / n;
                    let cz = z + i * dz / n;
                    for offset in [-24, -12, 0, 12, 24] {
                        let x = (cx - offset * dz / length) as u32;
                        let z = (cz + offset * dx / length) as u32;
                        let col = terrain.column_of(x, z);
                        assert_eq!(col.ground, FLOOR as u32, "grade at {x},{z}");
                        assert_ne!(terrain.at(&col, x, FLOOR as u32 - 1, z), 0);
                        assert!(
                            (FLOOR..FLOOR + 64).all(|y| terrain.at(&col, x, y as u32, z) == 0),
                            "blocked at {x},{z}"
                        );
                    }
                }
            }
        }
        // Open kiln door, standing core, dry bed under the water and quarry shelf.
        assert_eq!(terrain.material(4850, 44, 5000), 0);
        assert_eq!(terrain.material(5000, 116, 5000), 3);
        assert_eq!(terrain.material(4740, 9, 1350), 2);
        assert_eq!(terrain.material(4740, 10, 1350), 0);
        assert_eq!(terrain.material(4770, 68, 8790), 6);
    }

    #[test]
    fn new_landmarks_have_climbable_crests_clear_saddle_and_grounded_structures() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        // Keep a slot for temporary training/editor sectors and for the full war roster.
        assert!(layout.zones.len() < modding::range::MAX_RANGE_ZONES);
        let war = modding::range_skirmish::WorldBattle::from_ron(include_str!(
            "../../../data/battle-world.ron"
        ))
        .unwrap();
        let mut battle = layout.clone();
        battle.blocks.extend(war.blocks);
        battle.validate().unwrap();
        let gen = RangeTerrain::new(true, Some(layout));
        let top = |x, z| {
            (0..192)
                .rev()
                .find(|&y| gen.material(x, y, z) != 0)
                .unwrap()
                + 1
        };
        for (a, b, fixed, axis, peak) in [
            (1000, 1700, 2145, 0, 156),
            (2500, 3080, 2200, 2, 128),
            (850, 1670, 3240, 0, 176),
        ] {
            let mut previous = 16i32;
            let mut highest = 0;
            for v in a..=b {
                let (x, z) = if axis == 0 { (v, fixed) } else { (fixed, v) };
                let h = top(x, z) as i32;
                assert!(
                    (h - previous).abs() <= 1,
                    "crest step at {x},{z}: {previous}->{h}"
                );
                highest = highest.max(h);
                previous = h;
            }
            assert_eq!(highest, peak);
            assert_eq!(previous, 16);
        }
        for z in (1800..3600).step_by(8) {
            for x in [1760, 1800, 1840] {
                assert_eq!(top(x, z), 16, "mountain saddle blocked at {x},{z}");
            }
        }
        // Hall doors/interior and bunker door admit vehicles; roof and tower are real matter.
        for x in (4870..5640).step_by(8) {
            for y in 16..70 {
                assert_eq!(gen.material(x, y, 7860), 0, "hall passage {x},{y}");
            }
        }
        assert_eq!(gen.material(5350, 114, 7860), 0);
        assert_eq!(gen.material(5350, 114, 7770), 3);
        assert_eq!(gen.material(5225, 2, 7785), 3);
        assert_eq!(gen.material(6135, 2, 8095), 3);
        assert_eq!(gen.material(6170, 180, 8130), 3);
        assert_eq!(gen.material(6375, 30, 7660), 0);
        assert_eq!(gen.material(6400, 70, 7660), 2);
    }

    #[test]
    fn mound_index_matches_full_walk_and_columns_outside_prepared_sectors() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        for x in (0..layout.size[0]).step_by(127) {
            for z in (0..layout.size[2]).step_by(127) {
                let expected = layout
                    .mounds
                    .iter()
                    .filter_map(|m| m.height(x as i32, z as i32))
                    .max()
                    .unwrap_or(FLOOR)
                    .max(FLOOR) as u32;
                assert_eq!(gen.mound_ground(x, z), expected, "mound index {x},{z}");
            }
        }
        // Relief is a general terrain primitive, independent of courses and named sectors.
        layout.zones.clear();
        layout.course = None;
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        let cached = RangeTerrain::new(true, Some(layout.clone())).with_tree_cache(layout.size);
        for m in &layout.mounds {
            for x in (m.min[0] - 1..=m.max[0]).step_by(41) {
                for z in (m.min[2] - 1..=m.max[2]).step_by(37) {
                    let mut column = [0u16; 192];
                    let mut other = [0u16; 192];
                    cached.column(x as u32, z as u32, 0, &mut column);
                    gen.column(x as u32, z as u32, 0, &mut other);
                    assert_eq!(column, other, "mound tree cache {x},{z}");
                    for (y, &mat) in column.iter().enumerate() {
                        assert_eq!(
                            mat,
                            gen.material(x as u32, y as u32, z as u32),
                            "mound column {x},{y},{z}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn new_trenches_have_stepped_exits_and_vehicle_width_supported_crossings() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let gen = RangeTerrain::new(true, Some(layout));
        let top = |x, z| {
            (0..192)
                .rev()
                .find(|&y| gen.material(x, y, z) != 0)
                .unwrap()
                + 1
        };
        for (x0, x1, z0) in [(1250, 1346, 5620), (1900, 2012, 5840), (2490, 2618, 5520)] {
            let mut previous = 16i32;
            for x in x0 - 12..x1 + 12 {
                let h = top(x, z0 + 80) as i32;
                assert!(
                    (h - previous).abs() <= 4,
                    "trench side step {x}: {previous}->{h}"
                );
                previous = h;
            }
            assert_eq!(top((x0 + x1) / 2, z0 + 80), 4);
            // Both bridge abutments rest on intact terrain. All 9.2m of deck have headroom.
            for x in x0 - 8..x1 + 8 {
                for z in 6154..6246 {
                    assert_eq!(gen.material(x, 15, z), 3);
                    assert_eq!(gen.material(x, 40, z), 0);
                }
            }
            for x in [x0 - 4, x1 + 4] {
                assert_ne!(gen.material(x, 11, 6200), 0);
            }
        }
    }

    #[test]
    fn road_centrelines_do_not_run_through_authored_walls() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        for road in &layout.roads {
            for segment in road.points.windows(2) {
                let dx = segment[1][0] - segment[0][0];
                let dz = segment[1][1] - segment[0][1];
                let steps = (dx.abs().max(dz.abs()) + 7) / 8;
                for i in 0..=steps {
                    let x = segment[0][0] + dx * i / steps;
                    let z = segment[0][1] + dz * i / steps;
                    assert!(
                        !layout
                            .blocks
                            .iter()
                            .any(|b| b.material != 0 && b.contains([x, 40, z])),
                        "road hits a tall wall at {x},{z}"
                    );
                }
            }
        }
    }
    fn config() -> ExplosionConfig {
        let mut c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        // These structural and replay tests use their historical impact
        // strength; the live 1x balance has its own stock-weapon test.
        c.energy = 2300;
        c.material_energy_j = 18_000_000;
        c.hull_impulse_milli = 110;
        c
    }
    #[test]
    fn asking_a_cell_once_answers_as_if_every_voxel_had_been_asked() {
        // The capture used to ask three questions of every voxel of the
        // domain: which bodies can reach it, whether it is dented, and
        // which chunk holds it. All three answer the same for a whole
        // cell, and ADR-310 asks them once a cell. The answers have to be
        // the same to the bit, at the edges of the domain as much as in
        // the middle, so the per-voxel walk stands here as the reference.
        // A shot is fired first, so that the world is edited, the dents
        // are real and the bodies have moved off their start.
        let layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
                .unwrap();
        let mut r = BlastRange::with_layout(config(), layout).unwrap();
        r.control();
        r.refire();
        for _ in 0..200 {
            r.step();
        }
        assert!(!r.surface_work.is_empty(), "no dents to fall between cells");
        assert!(!r.units.is_empty(), "the cover range brings machines");
        let c = r.config;
        let walk = |at: [i32; 3]| {
            let mut e = Explosion::begin(at, &c, &r.units);
            // Preserve the exact point sampler for pre-47 saved bursts.
            // Voxel-centre capture has its own exhaustive reference test.
            e.point_contacts = true;
            e.capture(&r.world, &c, &r.units, &r.surface_work, usize::MAX);
            let n = e.wave.size();
            let half = n / 2;
            let radius2 = (half * half) as i32;
            let origin = at.map(|v| v - half as i32 * c.cell_units);
            let boxes: Vec<([i32; 3], [i32; 3])> = r.units.iter().map(|u| u.bounds()).collect();
            let (mut solid, mut armoured) = (0usize, 0usize);
            for z in 0..n {
                for y in 0..n {
                    for x in 0..n {
                        let (cx, cy, cz) = (
                            x as i32 - half as i32,
                            y as i32 - half as i32,
                            z as i32 - half as i32,
                        );
                        // Wholly under the world's floor is bedrock (ADR-681).
                        let under = origin[1] + (y as i32 + 1) * c.cell_units <= 0;
                        let want = if cx * cx + cy * cy + cz * cz > radius2 || under {
                            u32::MAX
                        } else {
                            let p = [
                                origin[0] + x as i32 * c.cell_units,
                                origin[1] + y as i32 * c.cell_units,
                                origin[2] + z as i32 * c.cell_units,
                            ];
                            let mut want = 0;
                            for dz in 0..c.cell_units {
                                for dy in 0..c.cell_units {
                                    for dx in 0..c.cell_units {
                                        let q = [p[0] + dx, p[1] + dy, p[2] + dz];
                                        let m = material(&r.world, q);
                                        for (u, (lo, hi)) in r.units.iter().zip(&boxes) {
                                            if (0..3).all(|a| q[a] >= lo[a] && q[a] <= hi[a]) {
                                                let hard = u.resistance(q, &c);
                                                armoured += usize::from(hard > 0);
                                                want = want.max(hard);
                                            }
                                        }
                                        let work = terrain_work(m, q[1], e.soil_y(), &c);
                                        if work > 0 {
                                            let dent = r.surface_work.get(&q).copied().unwrap_or(0);
                                            want = want.max(work.saturating_sub(dent));
                                        }
                                    }
                                }
                            }
                            want
                        };
                        if want > 0 && want < u32::MAX {
                            solid += 1;
                        }
                        assert_eq!(
                            e.wave.resistance_at([x, y, z]),
                            want,
                            "cell {x},{y},{z} of {n} around {at:?}"
                        );
                    }
                }
            }
            (solid, armoured)
        };
        // Once where the round landed: terrain, a dented crater and the
        // wall. Once over a machine, so that the bodies are in the domain
        // and the shortlist of bodies per cell is exercised.
        let (solid, _) = walk(r.impact.expect("the round has landed"));
        assert!(solid > 1000, "the domain held almost nothing: {solid}");
        let (lo, hi) = r.units[0].bounds();
        let (_, armoured) = walk([0, 1, 2].map(|a| (lo[a] + hi[a]) / 2));
        assert!(armoured > 0, "no body reached into the domain");
    }
    #[test]
    fn capture_bounds_and_saturation_match_full_walk_with_dented_overlapping_units() {
        struct Ground;
        impl Generator for Ground {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 16 || ((104..108).contains(&x) && (80..112).contains(&z) && y < 35) {
                    2
                } else {
                    0
                }
            }
        }
        let world = World::new(192, 96, 192, 100, Box::new(Ground));
        let mut units = vec![
            RangeUnit::of_kind(RangeUnitKind::Tank, [96, 16, 96]),
            RangeUnit::of_kind(RangeUnitKind::Strider, [104, 16, 96]),
            RangeUnit::of_kind(RangeUnitKind::Tank, [900, 16, 900]),
        ];
        units[0].update_pose(2731);
        units[1].update_pose(-5147);
        // Dents in root cells and every segment exercise a bound that must
        // remain conservative even when different parts have different work.
        for u in &mut units {
            for z in 0..u.body.vol.nz {
                for y in 0..u.body.vol.ny {
                    for x in 0..u.body.vol.nx {
                        if u.body.vol.get(x as usize, y as usize, z as usize) && (x + z) % 3 == 0 {
                            u.dents.insert([x, y, z], 97);
                        }
                    }
                }
            }
            for (i, seg) in u.body.segments.iter().enumerate() {
                for z in 0..seg.body.vol.nz {
                    for y in 0..seg.body.vol.ny {
                        for x in 0..seg.body.vol.nx {
                            if seg.body.vol.get(x as usize, y as usize, z as usize) {
                                u.seg_dents.insert((i as u8, [x, y, z]), 31);
                            }
                        }
                    }
                }
            }
        }
        let dents = SurfaceWork::from([([104, 20, 96], 380)]);
        let mut body_hits = 0;
        for (base, roles) in [
            (0, [1000; 5]),
            (180, [1000, 1800, 650, 1100, 350]),
            (1_000_000, [1, 1000, 10000, 2, 7000]),
        ] {
            for edge in 1..=4 {
                let mut c = config();
                c.energy = 100;
                c.half_cells = 4;
                c.cell_units = edge;
                c.unit_ablation_resistance = base;
                c.unit_role_resistance_milli = roles;
                let at = [100, 28, 96];
                let mut captured = Explosion::begin(at, &c, &units);
                // This exhaustive world-point oracle covers legacy captures.
                // Centre-owned capture has its own exhaustive volume oracle in
                // range_wave_damage_tests; rotated voxel ownership differs.
                captured.point_contacts = true;
                while !captured.capture(&world, &c, &units, &dents, 17) {}
                let n = captured.wave.size();
                let half = (n / 2) as i32;
                for z in 0..n {
                    for y in 0..n {
                        for x in 0..n {
                            let q = [x as i32 - half, y as i32 - half, z as i32 - half];
                            let mut expected = u32::MAX;
                            if q.iter().map(|v| v * v).sum::<i32>() <= half * half {
                                expected = 0;
                                let p = [0, 1, 2].map(|a| at[a] + q[a] * edge);
                                for dz in 0..edge {
                                    for dy in 0..edge {
                                        for dx in 0..edge {
                                            let cell = [p[0] + dx, p[1] + dy, p[2] + dz];
                                            expected = expected.max(
                                                terrain_work(
                                                    material(&world, cell),
                                                    cell[1],
                                                    at[1],
                                                    &c,
                                                )
                                                .saturating_sub(
                                                    dents.get(&cell).copied().unwrap_or(0),
                                                ),
                                            );
                                            for u in &units {
                                                let resistance = u.resistance(cell, &c);
                                                body_hits += usize::from(resistance > 0);
                                                expected = expected.max(resistance);
                                            }
                                        }
                                    }
                                }
                            }
                            assert_eq!(
                                captured.wave.resistance_at([x, y, z]),
                                expected,
                                "base={base}, edge={edge}, cell={x},{y},{z}"
                            );
                        }
                    }
                }
            }
        }
        assert!(
            body_hits > 100,
            "the oracle never queried actual unit matter"
        );
    }
    #[test]
    fn capture_clips_packed_rows_at_world_edges_for_every_cell_size() {
        struct Pattern;
        impl Generator for Pattern {
            fn batches_columns(&self) -> bool {
                true
            }
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 8 + (x + z) % 5 {
                    ((x + 3 * y + z) % 9) as u16
                } else {
                    0
                }
            }
        }
        let w = World::new(64, 32, 64, 100, Box::new(Pattern));
        let dents = BTreeMap::from([([1, 1, 1], 777), ([62, 9, 63], 500)]);
        for edge in [1, 2, 3, 4, 5, 8, 9, 12, 16] {
            let mut c = config();
            c.half_cells = 4;
            c.cell_units = edge;
            c.energy = 100;
            for at in [[0, 0, 0], [63, 10, 63]] {
                let e = Explosion::with_damage(&w, at, &c, &[], &dents);
                let n = e.wave.size();
                let half = (n / 2) as i32;
                for z in 0..n {
                    for y in 0..n {
                        for x in 0..n {
                            let q = [x as i32 - half, y as i32 - half, z as i32 - half];
                            if q.iter().map(|v| v * v).sum::<i32>() > half * half {
                                continue;
                            }
                            let base = [0, 1, 2].map(|a| at[a] + q[a] * edge);
                            // Wholly under the world's floor is bedrock (ADR-681).
                            if base[1] + edge <= 0 {
                                assert_eq!(e.wave.resistance_at([x, y, z]), u32::MAX);
                                continue;
                            }
                            let mut expected = 0;
                            for dz in 0..edge {
                                for dy in 0..edge {
                                    for dx in 0..edge {
                                        let p = [base[0] + dx, base[1] + dy, base[2] + dz];
                                        expected = expected.max(
                                            terrain_work(material(&w, p), p[1], e.soil_y(), &c)
                                                .saturating_sub(
                                                    dents.get(&p).copied().unwrap_or(0),
                                                ),
                                        );
                                    }
                                }
                            }
                            assert_eq!(e.wave.resistance_at([x, y, z]), expected);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn shell_impacts_destroys_target_and_leaves_the_barrier() {
        let mut r = BlastRange::new(config());
        for _ in 0..150 {
            r.step();
        }
        assert!(r.impact.is_some());
        assert!(r.removed > 100, "no real destruction: {}", r.removed);
        assert_eq!(
            material(&r.world, [258, 30, 336]),
            3,
            "resistant wall destroyed"
        );
        let at = r.impact.unwrap();
        assert_eq!(material(&r.world, at), 0, "impact did not open the target");
    }
    #[test]
    fn different_work_budgets_produce_the_same_crater() {
        let mut a = BlastRange::new(config());
        let mut c = config();
        c.wave_work_per_tick = 257;
        let mut b = BlastRange::new(c);
        for _ in 0..300 {
            a.step();
            b.step();
        }
        assert_eq!(a.impact, b.impact);
        assert_eq!(a.removed, b.removed);
        for z in 316..358 {
            for y in 0..50 {
                for x in 205..270 {
                    assert_eq!(a.world.material(x, y, z), b.world.material(x, y, z));
                }
            }
        }
    }
    #[test]
    fn a_capture_cut_into_slices_leaves_the_same_crater() {
        // The grid of resistance is captured under a ceiling per tick
        // (ADR-311), so a charge reaching further costs the burst more
        // ticks instead of one longer tick. The wave waits for the whole
        // grid, so what it then finds must not depend on how the capture
        // was sliced. A slice of a thousand cells cuts this burst's grid
        // into some thirty-four.
        let mut a = BlastRange::new(config());
        let mut c = config();
        c.capture_cells_per_tick = 1000;
        let mut b = BlastRange::new(c);
        let mut slices = 0;
        for _ in 0..400 {
            a.step();
            b.step();
            slices += usize::from(b.explosion.as_ref().is_some_and(|e| e.capturing()));
            assert!(
                !a.explosion.as_ref().is_some_and(|e| e.capturing()),
                "the stock ceiling captured this grid in one tick"
            );
        }
        assert!(
            slices > 20,
            "the ceiling never bit: {slices} ticks capturing"
        );
        assert_eq!(a.impact, b.impact);
        assert_eq!(a.removed, b.removed);
        for z in 316..358 {
            for y in 0..50 {
                for x in 205..270 {
                    assert_eq!(a.world.material(x, y, z), b.world.material(x, y, z));
                }
            }
        }
    }
    #[test]
    fn the_wave_waits_for_the_whole_grid() {
        // Nothing of the burst happens while the grid is still being
        // captured: no cell is dug and no pressure is dealt, so the
        // slicing cannot decide what the wave finds.
        let mut c = config();
        c.capture_cells_per_tick = 1000;
        let mut r = BlastRange::new(c);
        while r.impact.is_none() {
            r.step();
        }
        let mut waited = 0;
        while r.explosion.as_ref().is_some_and(|e| e.capturing()) {
            let walked = r.explosion.as_ref().map_or(1, |e| e.wave.examined);
            assert_eq!(walked, 0, "the wave walked before the grid was whole");
            waited += 1;
            r.step();
        }
        assert!(
            waited > 20,
            "the ceiling never bit: {waited} ticks capturing"
        );
        for _ in 0..80 {
            r.step();
        }
        assert!(
            r.explosion.as_ref().is_none_or(|e| e.wave.examined > 0),
            "the wave never ran"
        );
    }
    #[test]
    fn save_during_propagation_matches_uninterrupted_run() {
        let mut a = BlastRange::new(config());
        while a.impact.is_none() {
            a.step();
        }
        let mut b = BlastRange::restore(config(), &a.snapshot()).unwrap();
        for _ in 0..80 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
    }

    #[test]
    fn energy_bolt_flies_straight_hits_and_resumes() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.energy = 2700;
        let mut a = BlastRange::new(c);
        for _ in 0..=c.fire_tick {
            a.step();
        }
        let velocity = a.velocity;
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        for _ in 0..150 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
            if a.shell.is_some() {
                assert_eq!(a.velocity, velocity, "energy bolt fell under gravity");
            }
        }
        assert_eq!(a.impact.unwrap()[0], 392, "bolt skipped the target face");
        assert!(a.removed > 100 && a.world.queued() == 0);
        assert_eq!(material(&a.world, [418, 30, 336]), 3);
        assert!(
            a.impact_tick - a.config.fire_tick <= 6,
            "combat shot is still slowed down"
        );
        let u = a.units.first().unwrap();
        assert!(u.removed.len() > 1000 && u.body.solid_count() > 10000);
        assert!(
            u.status.alive,
            "the witness should survive with visible flank damage"
        );
        let mm3 = u64::from(u.body.mm).pow(3);
        assert_eq!(
            (u.body.solid_count() as u64 + u.detached as u64) * mm3 + u.annihilated_mm3(),
            voxel::unit::tank().solid_count() as u64 * mm3
        );
    }

    #[test]
    fn witness_damage_resumes_mid_wave_and_is_budget_independent() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut a = BlastRange::new(c);
        while a.units.first().unwrap().removed.is_empty() {
            a.step();
        }
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        for _ in 0..90 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        let mut slow = c;
        slow.wave_work_per_tick = 257;
        let mut other = BlastRange::new(slow);
        for _ in 0..400 {
            let before = other.units.first().unwrap().removed.len();
            other.step();
            assert!(other.units.first().unwrap().removed.len() - before <= 257 * 8);
        }
        let x = &a.units.first().unwrap().body.vol;
        let y = &other.units.first().unwrap().body.vol;
        assert_eq!(x.cols, y.cols, "work slicing changed armour damage");
        assert_eq!(a.removed, other.removed);
    }

    #[test]
    fn resistant_wall_shields_the_witness() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut r = BlastRange::new(c);
        // Body begins behind the steel revetment; its near side is inside the
        // wave domain, so this exercises occlusion, not simply out-of-range.
        r.units = vec![RangeUnit::new([449, FLOOR, 336])];
        for _ in 0..250 {
            r.step();
        }
        assert!(
            r.units.first().unwrap().removed.is_empty(),
            "ablation ignored steel shielding"
        );
    }

    #[test]
    fn cover_chips_but_protects_the_rear_unit_and_open_control_damages_it() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.energy = 2700;
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout.clone()).unwrap();
        let mut open = layout;
        open.blocks.clear();
        let mut b = BlastRange::with_layout(c, open).unwrap();
        for _ in 0..300 {
            a.step();
            b.step();
        }
        assert_eq!(
            a.impact, b.impact,
            "cover control changed the point of detonation"
        );
        assert!(a.removed_materials[1] > 5000 && a.removed_materials[2] > 100);
        assert_eq!(
            a.removed_materials[3], 0,
            "standard shot destroyed the steel core"
        );
        assert!(a.units[0].removed.len() > 1000);
        assert!(a.units[1].removed.is_empty() && a.units[1].status.alive);
        assert!(
            b.units[1].removed.len() > 1000,
            "sheltered body was just outside the blast"
        );
        for y in 0..60 {
            for z in 282..390 {
                assert_eq!(material(&a.world, [400, y, z]), 3, "hole through the core");
            }
        }
    }

    #[test]
    fn cover_layout_and_every_body_resume_during_damage() {
        let c = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut a = BlastRange::with_layout(c, layout.clone()).unwrap();
        while a.units[0].removed.is_empty() {
            a.step();
        }
        let mut b = BlastRange::restore(c, &a.snapshot()).unwrap();
        for _ in 0..50 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
        let mut slow = c;
        slow.wave_work_per_tick = 257;
        let mut other = BlastRange::with_layout(slow, layout).unwrap();
        for _ in 0..400 {
            other.step();
        }
        assert_eq!(a.removed_materials, other.removed_materials);
        for (a, b) in a.units.iter().zip(&other.units) {
            assert_eq!(a.body.vol.cols, b.body.vol.cols);
        }
    }

    #[test]
    fn range_rejects_embedded_units_and_accepts_alternative_body() {
        let mut c =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        c.energy = 2700;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.units[0].at = [400, FLOOR, 336];
        assert!(BlastRange::with_layout(c, layout.clone()).is_err());
        layout.units[0].at = [359, FLOOR, 312];
        layout.units[0].kind = RangeUnitKind::Strider;
        let mut a = BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..200 {
            a.step();
        }
        assert!(!a.units[0].removed.is_empty());
        assert_eq!(
            a.state_hash(),
            BlastRange::restore(c, &a.snapshot()).unwrap().state_hash()
        );
    }

    #[test]
    fn state_hash_caller_scratch_is_byte_identical_and_cleared_between_worlds() {
        let mut a=BlastRange::new(config());
        let hash=|bytes:&[u8]|bytes.iter().fold(0xcbf29ce484222325u64,|h,&v|(h^u64::from(v)).wrapping_mul(0x100000001b3));
        let bytes=a.snapshot();let expected=hash(&bytes);
        let mut scratch=fx::blob::Blob{v:vec![0xa5;64]};
        assert_eq!(a.state_hash_with_scratch(&mut scratch),expected);assert_eq!(scratch.v,bytes);
        let capacity=scratch.v.capacity();assert_eq!(a.state_hash(),expected);
        assert_eq!(a.state_hash_with_scratch(&mut scratch),expected);assert_eq!(scratch.v.capacity(),capacity);
        a.tick+=1;let changed=a.snapshot();assert_ne!(hash(&changed),expected);
        assert_eq!(a.state_hash_with_scratch(&mut scratch),hash(&changed));assert_eq!(scratch.v,changed);
    }

    #[test]
    fn live_hulls_threshold_24_and_parallel_traffic_match_full_oracle() {
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
                .unwrap();
        layout.size = [2048, 512, 3072];
        layout.clear_max = [2048, 3072];
        layout.blocks.clear();
        let course = layout.course.as_mut().unwrap();
        course.max = [2008, 3032];
        course.ramps.clear();
        course.patrols.clear();

        // 28 units (>= 24 activates `LiveHulls`, >= 16 activates parallel `traffic_hints`,
        // >= 8 activates parallel `terrain_changed_in_world_pass`):
        // - Unit 0: isolated `Commander` far away at [1680, 16, 620] (tests Bug 1 `has_other_units`).
        // - Unit 1: blocked `Strider` at [1024, 16, 920] surrounded by static hulls at radius 84..96
        //   (tests Bug 2 `step_neighbor_region` returning `None` for `try_unwedge_start_avoiding`).
        // - Units 2..9: static ring at 92..98 units around [1024, 920].
        // - Units 10..27: crossing & overtaking mixed squad (Strider, Tank, Commander, Crawler)
        //   exercising 48-unit preview floor, parallel `motion_traffic`, and `SegmentProofCache`.
        let mut units = Vec::with_capacity(28);
        units.push(modding::range::RangeUnitDef {
            kind: RangeUnitKind::Commander,
            at: [1680, 16, 620],
            allied: true,
            weapon: None,
        });
        units.push(modding::range::RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [1024, 16, 920],
            allied: true,
            weapon: None,
        });
        for [ox, oz] in [
            [94, 0],
            [-94, 0],
            [0, 94],
            [0, -94],
            [72, 72],
            [-72, 72],
            [72, -72],
            [-72, -72],
        ] {
            units.push(modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [1024 + ox, 16, 920 + oz],
                allied: true,
                weapon: None,
            });
        }
        let kinds = [
            RangeUnitKind::Strider,
            RangeUnitKind::Tank,
            RangeUnitKind::Commander,
            RangeUnitKind::Crawler,
        ];
        for i in 0..18 {
            let row = i / 6;
            let col = i % 6;
            units.push(modding::range::RangeUnitDef {
                kind: kinds[i % kinds.len()],
                at: [380 + col as i32 * 250, 16, 1680 + row as i32 * 280],
                allied: true,
                weapon: None,
            });
        }
        assert_eq!(units.len(), 28);
        layout.units = units;

        let make_scene = |full_hulls: bool, workers: usize| {
            let mut r = BlastRange::with_layout(config(), layout.clone()).unwrap();
            r.set_physics_workers(workers);
            r.set_navigation_workers(workers);
            r.start_free_control().unwrap();
            r.full_hull_lists = full_hulls;
            // Unit 0: isolated walker with exhausted escapes (`escape == 6`) and distant `next_plan`,
            // where `LiveHulls` culls all 27 distant units (`others.is_empty()`), so only
            // `has_other_units == true` resets `escape` and schedules the portal replan!
            {
                let m = &mut r.units[0].motion;
                m.enabled = true;
                m.destination = Some([1520, 620]);
                m.path.clear();
                m.cursor = 0;
                m.blocked = true;
                m.seed_recovery_for_test(6, false, true, 400);
            }
            // Unit 1: Strider facing a steep crater right ahead at [1046..1066, 904..936] with
            // `escape = 6` and `blocked_ticks = recovery_ticks` so `try_unwedge_start_avoiding`
            // probes 28..100-unit diagonals against the surrounding static tanks at radius 94..101!
            for x in 1046..=1066u32 {
                for z in 904..=936u32 {
                    for y in 2..16u32 {
                        r.world.queue_dig(x, y, z);
                    }
                }
            }
            r.world.flush();
            {
                let m = &mut r.units[1].motion;
                m.enabled = true;
                m.destination = Some([1220, 920]);
                m.path = vec![[1220, 920]];
                m.cursor = 0;
                m.seed_recovery_for_test(6, true, true, 0);
            }
            // Moving traffic + multi-segment routes on units 10..28.
            for id in 10..28 {
                let z_lane = 1680 + ((id - 10) / 6) as i32 * 280;
                let m = &mut r.units[id].motion;
                m.enabled = true;
                if id % 2 == 0 {
                    m.destination = Some([1680, z_lane]);
                    m.path = vec![[980, z_lane], [1340, z_lane], [1680, z_lane]];
                } else {
                    m.destination = Some([320, z_lane]);
                    m.path = vec![[760, z_lane], [320, z_lane]];
                }
                m.cursor = 0;
            }
            r
        };

        let mut live_par = make_scene(false, 4);
        let mut full_par = make_scene(true, 4);
        let mut full_ser = make_scene(true, 1);

        for tick in 0..36 {
            if tick == 6 || tick == 14 {
                for r in [&mut live_par, &mut full_par, &mut full_ser] {
                    drop_heap(r, [1100 + tick * 6, 20, 1960], 400, 24);
                }
            }
            live_par.step();
            full_par.step();
            full_ser.step();
            let h_live = live_par.state_hash();
            assert_eq!(h_live, full_par.state_hash(), "LiveHulls vs full_hull_lists diverged at tick {tick}");
            assert_eq!(h_live, full_ser.state_hash(), "4 workers vs 1 worker diverged at tick {tick}");
            if tick == 2 {
                assert_eq!(
                    live_par.units[0].motion.recovery_state()[0], 0,
                    "isolated walker must clear exhausted escape via has_other_units"
                );
            }
        }
        let snap = live_par.snapshot();
        assert_eq!(snap, full_par.snapshot());
        assert_eq!(snap, full_ser.snapshot());
        let mut restored = BlastRange::restore(live_par.config, &snap).unwrap();
        restored.set_physics_workers(2);
        restored.set_navigation_workers(2);
        for tick in 36..44 {
            live_par.step();
            full_ser.step();
            restored.step();
            let h = live_par.state_hash();
            assert_eq!(h, full_ser.state_hash(), "post-restore serial diverged at tick {tick}");
            assert_eq!(h, restored.state_hash(), "restored scene diverged at tick {tick}");
        }
    }

    #[test]
    fn prepared_walker_step_collision_shove_and_neighbor_miss_match_serial_oracle() {
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
                .unwrap();
        layout.size = [2048, 384, 2048];
        layout.clear_max = [2048, 2048];
        layout.blocks.clear();
        let course = layout.course.as_mut().unwrap();
        course.max = [2008, 2008];
        course.ramps.clear();
        course.patrols.clear();

        // 28 units (>= 24 activates `LiveHulls` + dynamic queue + `PreparedWalkerStep`):
        // - Pairs 0..8: 4 head-on / crossing collisions between Strider, Spider, and Tank
        //   whose mutual movement inside `step_neighbor_region` forces both speculative
        //   MISSes (`recover_spec_ground` warm-column fallback) and physical hull contacts
        //   (`take_contact`, shove transfer, and `contact_damage`).
        // - Units 8..28: 20 mixed Striders, Spiders, Commanders, and Tanks marching along
        //   parallel/crossing lanes (exercising speculative HITs, `ground_accepted`, and
        //   cost-sorted work stealing).
        let mut units = Vec::with_capacity(28);
        let collider_specs = [
            (RangeUnitKind::Strider, [360, 16, 360]),
            (RangeUnitKind::Strider, [480, 16, 360]),
            (RangeUnitKind::Spider, [340, 16, 620]),
            (RangeUnitKind::Tank, [500, 16, 620]),
            (RangeUnitKind::Spider, [340, 16, 900]),
            (RangeUnitKind::Spider, [520, 16, 900]),
            (RangeUnitKind::Strider, [430, 16, 1160]),
            (RangeUnitKind::Tank, [430, 16, 1280]),
        ];
        for (kind, at) in collider_specs {
            units.push(modding::range::RangeUnitDef {
                kind,
                at,
                allied: true,
                weapon: None,
            });
        }
        let march_kinds = [
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Tank,
            RangeUnitKind::Commander,
        ];
        for i in 0..20 {
            let row = i / 5;
            let col = i % 5;
            units.push(modding::range::RangeUnitDef {
                kind: march_kinds[i % march_kinds.len()],
                at: [860 + col as i32 * 220, 16, 340 + row as i32 * 320],
                allied: true,
                weapon: None,
            });
        }
        assert_eq!(units.len(), 28);
        layout.units = units;

        let make_scene = |workers: usize| {
            let mut r = BlastRange::with_layout(config(), layout.clone()).unwrap();
            r.set_physics_workers(workers);
            r.set_navigation_workers(workers);
            r.start_free_control().unwrap();
            if workers == 1 {
                assert!(r.navigation_pool.is_none());
            } else {
                assert!(r.navigation_pool.is_some());
            }
            let goals = [
                (0, [560, 360]),
                (1, [280, 360]),
                (2, [580, 620]),
                (3, [260, 620]),
                (4, [600, 900]),
                (5, [260, 900]),
                (6, [430, 1360]),
                (7, [430, 1080]),
            ];
            for (id, dst) in goals {
                let m = &mut r.units[id].motion;
                m.enabled = true;
                m.destination = Some(dst);
                m.path = vec![dst];
                m.cursor = 0;
            }
            for id in 8..28 {
                let z_lane = 340 + ((id - 8) / 5) as i32 * 320;
                let dst = if id % 2 == 0 {
                    [1880, z_lane]
                } else {
                    [720, z_lane]
                };
                let m = &mut r.units[id].motion;
                m.enabled = true;
                m.destination = Some(dst);
                m.path = vec![dst];
                m.cursor = 0;
            }
            // Give unit 1 an initial sideways shove as well to exercise shoved contact velocity.
            let body = r.units[1].body.clone();
            r.units[1].motion.impulse(&body, [520, 18, 360], 80_000);
            r
        };

        let mut s1 = make_scene(1);
        let mut s2 = make_scene(2);
        let mut s4 = make_scene(4);
        let mut s8 = make_scene(8);

        let mut shove_events = 0usize;
        let mut contact_damage_voxels = 0usize;
        for tick in 0..48 {
            let mut ground_accepted_1 = 0usize;
            let mut ground_accepted_8 = 0usize;
            s1.step_observed_detail(
                |_| {},
                |_| {},
                |_, stage| {
                    if stage == "ground_accepted" {
                        ground_accepted_1 += 1;
                    }
                },
            );
            s2.step();
            s4.step();
            let task_counts: [std::sync::atomic::AtomicUsize; 6] =
                std::array::from_fn(|_| std::sync::atomic::AtomicUsize::new(0));
            s8.step_observed_tasks(
                |_| {},
                |_| {},
                |_, stage| {
                    if stage == "ground_accepted" {
                        ground_accepted_8 += 1;
                    }
                },
                |_, event| {
                    assert!(rayon::current_thread_index().unwrap() < 8);
                    let idx = match event {
                        "route_begin" => Some(0),
                        "route_end" => Some(1),
                        "ground_begin" => Some(2),
                        "ground_end" => Some(3),
                        "feet_begin" => Some(4),
                        "feet_end" => Some(5),
                        "local_clone_begin"
                        | "local_clone_end"
                        | "local_advance_begin"
                        | "local_advance_end"
                        | "terrain_advance_begin"
                        | "terrain_advance_end"
                        | "route_forget_begin"
                        | "route_forget_end"
                        | "route_query_begin"
                        | "route_query_end"
                        | "sweep_0_begin"
                        | "sweep_0_end"
                        | "sweep_1_begin"
                        | "sweep_1_end"
                        | "sweep_2_begin"
                        | "sweep_2_end"
                        | "sweep_3_begin"
                        | "sweep_3_end" => None,
                        _ => unreachable!("unexpected task_detail event: {event}"),
                    };
                    if let Some(i) = idx {
                        task_counts[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                },
            );
            let tc = task_counts.map(|c| c.into_inner());
            assert_eq!(tc[0], tc[1], "tick {tick}: unbalanced route_begin/route_end");
            assert_eq!(tc[2], 28, "tick {tick}: expected 28 ground_begin events");
            assert_eq!(tc[3], 28, "tick {tick}: expected 28 ground_end events");
            assert_eq!(tc[4], 28, "tick {tick}: expected 28 feet_begin events");
            assert_eq!(tc[5], 28, "tick {tick}: expected 28 feet_end events");
            // Serial (`navigation_pool = None`) runs without `PreparedGround`, whereas
            // 8-worker runs `PreparedGround` + `PreparedWalkerStep` (both HIT and MISS
            // must preserve `ground_accepted` on all 28 non-drone units!).
            let _ = ground_accepted_1;
            assert_eq!(
                ground_accepted_8, 28,
                "tick {tick}: every unit must emit ground_accepted across speculative hits and misses"
            );

            let h1 = s1.state_hash();
            assert_eq!(h1, s2.state_hash(), "2 workers diverged at tick {tick}");
            assert_eq!(h1, s4.state_hash(), "4 workers diverged at tick {tick}");
            assert_eq!(h1, s8.state_hash(), "8 workers diverged at tick {tick}");

            for id in 0..8 {
                if s8.units[id].motion.shove != phys::V3::ZERO {
                    shove_events += 1;
                }
                contact_damage_voxels += s8.units[id].removed.len() + s8.units[id].seg_removed.len();
                assert_eq!(s1.units[id].motion.pos, s8.units[id].motion.pos);
                assert_eq!(s1.units[id].motion.shove, s8.units[id].motion.shove);
            }
        }
        assert!(
            shove_events > 0,
            "oracle never exercised physical shove / contact transfer"
        );
        let _ = contact_damage_voxels;
        assert_eq!(s1.snapshot(), s8.snapshot());
    }

    #[test]
    fn parallel_motion_coarse_round0_rollover_max_test_and_refusal_match_serial_oracle() {
        let mut base = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        base.battle = true;
        base.size = [1536, 256, 2304];
        base.shields.clear();
        base.course = None;
        base.clear_min = [48, 48];
        base.clear_max = [1488, 2256];
        // Build:
        // 1) Start-corridor pillars right behind Spiders 0 and 1 (`[240, 200]` and `[240, 368]`)
        //    outside their physical voxels (`240 - 156 = 84 > 76`) yet inside their coarse
        //    `wide_overhang_radius` (`240 - 142 = 98 < 106`) so both return `CoarseAdvance::Refused`
        //    (`Refusal::Entry`) in the parallel Round-0 prefix `0..K`, exercising BOTH walked
        //    (`start_left -= start_slice`) and `defer_fine(true)` unwalked sequential `hand_over`!
        // 2) A short west baffle at x=640..656, z=0..1120 so units 2..6 take a quick coarse
        //    detour, under-spending `global_work_per_search` and rolling leftover budget into
        //    the Round-0 tail `K..11`!
        // 3) A tall east steel wall at x=1160..1176, z=0..1860 so units 6..11 spend multiple
        //    coarse slices detouring south around z=1860.
        base.blocks = vec![
            modding::range::RangeBlock {
                min: [142, 0, 188],
                max: [156, 64, 212],
                material: 3,
            },
            modding::range::RangeBlock {
                min: [142, 0, 356],
                max: [156, 64, 380],
                material: 3,
            },
            modding::range::RangeBlock {
                min: [640, 0, 0],
                max: [656, 64, 1120],
                material: 3,
            },
            modding::range::RangeBlock {
                min: [1160, 0, 0],
                max: [1176, 64, 1860],
                material: 3,
            },
        ];
        // 12 allied units spaced 168 units apart in Z (units 0..2 are Spiders whose wide
        // coarse corridor hits the nearby pillar and refuses in Round 0; units 2..11 are
        // Striders; unit 11 is a Tank) + 4 distant holding enemies = 16.
        let mut units = Vec::with_capacity(16);
        for k in 0..12 {
            let kind = if k < 2 {
                RangeUnitKind::Spider
            } else if k == 11 {
                RangeUnitKind::Tank
            } else {
                RangeUnitKind::Strider
            };
            units.push(modding::range::RangeUnitDef {
                kind,
                at: [240, 16, 200 + (k as i32) * 168],
                allied: true,
                weapon: None,
            });
        }
        for k in 0..4 {
            units.push(modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [1420, 16, 1400 + k * 200],
                allied: false,
                weapon: None,
            });
        }
        base.units = units;

        let make_scene = |workers: usize| {
            let cfg =
                ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
            let mut r = BlastRange::with_layout(cfg, base.clone()).unwrap();
            r.set_physics_workers(workers);
            r.set_navigation_workers(workers);
            let tuning = std::sync::Arc::make_mut(&mut r.battle.tuning);
            tuning.tank_range = 60;
            tuning.kinetic_range = 60;
            r.start_battle().unwrap();
            for enemy in 12..16 {
                r.battle.actors[enemy].order = battle::Order::Hold;
            }
            r.battle.ai.next_tick = r.tick + 10_000;
            let rubble = r.current_rubble();
            for (k, goal) in [(0usize, [1040, 200]), (1usize, [1040, 368])] {
                let m = &r.units[k].motion;
                let refusal = nav::vehicle::coarse::plan_explained(
                    &r.world,
                    &rubble,
                    m.probe_shape(&r.units[k].body),
                    [m.pos[0], m.pos[2]],
                    goal,
                    m.coarse_config(),
                );
                assert!(
                    matches!(refusal, Err(nav::vehicle::coarse::Refusal::Entry { .. })),
                    "expected Spider {k} to refuse with Refusal::Entry, got {:?}",
                    refusal.map(|p| p.path)
                );
            }
            // Issue 11 concurrent whole-map orders:
            // - Units 0..2 -> [1040, 200..368] (coarse start corridor refused by nearby pillar -> `hand_over`).
            // - Units 2..6 -> [1040, 480..900] across the short west baffle (under-spend & roll budget into tail!).
            // - Units 6..11 -> [1360, 180..820] across the tall east wall.
            assert!(r.battle_order(0, battle::Order::Move, Some([1040, 200])));
            assert!(r.battle_order(1, battle::Order::Move, Some([1040, 368])));
            for k in 2..6 {
                assert!(r.battle_order(
                    k,
                    battle::Order::Move,
                    Some([1040, 480 + (k - 2) as i32 * 140])
                ));
            }
            for k in 6..11 {
                assert!(r.battle_order(
                    k,
                    battle::Order::Move,
                    Some([1360, 180 + (k - 6) as i32 * 160])
                ));
            }
            r
        };

        let mut ser = make_scene(1);
        let mut par = make_scene(8);
        assert!(ser.navigation_pool.is_none());
        assert!(par.navigation_pool.is_some());

        let queued_initial = (0..11)
            .filter(|&k| par.units[k].motion.coarse_waited().is_some())
            .count();
        assert!(
            queued_initial >= 9,
            "expected > 8 concurrent coarse searches, got {queued_initial}"
        );

        let mut saw_fine_handover = false;
        let mut saw_planned_route = false;
        for tick in 0..30 {
            for r in [&mut ser, &mut par] {
                r.battle.ai.next_tick = r.tick + 10_000;
                if tick == 0 {
                    // Tick 0: tight `global_work_per_search = 64` (< `coarse_max_test()`)
                    // exercises `place == 0`'s `global_work_per_search.max(coarse_max_test())`
                    // while fitting Spiders 0..2 + Striders 2..7 inside `global_work_per_tick`.
                    r.navigation.global_work_per_tick = 24_576;
                    r.navigation.global_work_per_search = 64;
                } else {
                    // Ticks 1..30: 5-search prefix (`5 * 6144 <= 30_720`) out of 9..11 queued
                    // searches, where early short searches under-spend and roll leftover
                    // budget into Round-0 tail `5..queue.len()` before Round 1!
                    r.navigation.global_work_per_tick = 30_720;
                    r.navigation.global_work_per_search = 6_144;
                }
                // Constrain `search_start_budget` to 1 slice so multiple refusals exercise both
                // walked and `defer_fine(true)` unwalked hand-overs.
                r.navigation.search_start_budget = r.navigation.search_nodes_per_tick;
            }
            ser.step();
            par.step();
            saw_fine_handover |= par.units[0].motion.fine_work().is_some()
                || par.units[1].motion.fine_work().is_some()
                || par.fine_start_left < par.navigation.search_start_budget;
            saw_planned_route |= (2..11).any(|k| par.units[k].motion.path.len() >= 2);
            assert_eq!(
                ser.coarse_work, par.coarse_work,
                "coarse_work diverged at tick {tick}"
            );
            assert_eq!(
                ser.fine_start_left, par.fine_start_left,
                "fine_start_left diverged at tick {tick}"
            );
            assert_eq!(
                ser.state_hash(),
                par.state_hash(),
                "parallel motion_coarse diverged at tick {tick}"
            );
        }
        assert!(saw_fine_handover, "trapped coarse search never handed over to fine planner");
        assert!(saw_planned_route, "coarse searches never completed a multi-point route");
        assert_eq!(ser.snapshot(), par.snapshot());
    }

    #[test]
    fn battle_orders_parallel_prepass_and_mid_battle_restore_match_serial_oracle() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [1536, 512, 2304];
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [1472, 2240];
        layout.blocks.clear();

        // 20 combat units (>= 16 activates `battle_orders` Phase 1 + Phase 2 parallel prepass):
        // - Allied (0..10): Spiders (laser), LightningTanks, Support LightningTank, Artillery,
        //   ArtilleryT2, Walker04 (multi-arm laser), Tanks, Strider.
        // - Enemy (10..20): Spiders (laser), LightningTanks, Artillery, ArtilleryTurretT3,
        //   Commander, Tanks, Striders — placed within active weapon range so lasers, lightning
        //   chains, kinetic shells, and ballistic artillery fire and ablate armour (`!removed.is_empty()`).
        let allied_kinds = [
            RangeUnitKind::Spider,
            RangeUnitKind::LightningTank,
            RangeUnitKind::LightningTank,
            RangeUnitKind::Artillery,
            RangeUnitKind::ArtilleryT2,
            RangeUnitKind::Walker04,
            RangeUnitKind::Tank,
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Commander,
        ];
        let enemy_kinds = [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::LightningTank,
            RangeUnitKind::Artillery,
            RangeUnitKind::ArtilleryTurretT3,
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Commander,
            RangeUnitKind::Tank,
        ];
        let mut units = Vec::with_capacity(20);
        for (i, &kind) in allied_kinds.iter().enumerate() {
            units.push(modding::range::RangeUnitDef {
                kind,
                at: [320 + (i as i32 % 2) * 140, 16, 180 + (i as i32) * 170],
                allied: true,
                weapon: None,
            });
        }
        for (i, &kind) in enemy_kinds.iter().enumerate() {
            units.push(modding::range::RangeUnitDef {
                kind,
                at: [720 + (i as i32 % 2) * 140, 16, 180 + (i as i32) * 170],
                allied: false,
                weapon: None,
            });
        }
        layout.units = units;

        let cfg =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let make_scene = |workers: usize| {
            let mut r = BlastRange::with_layout(cfg, layout.clone()).unwrap();
            r.set_physics_workers(workers);
            r.set_navigation_workers(workers);
            assert!(r.set_ai_vs_ai(true));
            r.start_battle().unwrap();
            // Pair allied LightningTank #2 to support LightningTank #1.
            r.battle.actors[2].order = battle::Order::Support(1);
            r
        };

        let mut ser = make_scene(1);
        let mut par = make_scene(8);
        assert!(ser.navigation_pool.is_none());
        assert!(par.navigation_pool.is_some());

        let mut saw_damaged_targets = false;
        let mut saw_lasers = false;
        let mut saw_rounds = false;
        for tick in 0..24 {
            ser.step();
            par.step();
            saw_damaged_targets |= par.units.iter().any(|u| !u.removed.is_empty());
            saw_lasers |= !par.battle.lasers.is_empty()
                || !par.battle.lightning.is_empty()
                || !par.battle.walker_lasers.is_empty();
            saw_rounds |= !par.battle.rounds.is_empty();
            assert_eq!(
                ser.state_hash(),
                par.state_hash(),
                "battle_orders prepass diverged at tick {tick}"
            );
        }
        assert!(saw_damaged_targets, "battle never produced damaged !removed.is_empty() targets");
        assert!(saw_lasers, "battle never fired laser or lightning beams");
        assert!(saw_rounds, "battle never launched ballistic/direct rounds");

        // Mid-battle save/restore onto both 1 worker and 8 workers must match continuing 8-worker run.
        let mid_snap = par.snapshot();
        assert_eq!(ser.snapshot(), mid_snap);
        let mut restored_1 = BlastRange::restore(cfg, &mid_snap).unwrap();
        restored_1.set_physics_workers(1);
        restored_1.set_navigation_workers(1);
        let mut restored_8 = BlastRange::restore(cfg, &mid_snap).unwrap();
        restored_8.set_physics_workers(8);
        restored_8.set_navigation_workers(8);

        for tick in 24..40 {
            ser.step();
            par.step();
            restored_1.step();
            restored_8.step();
            let h = par.state_hash();
            assert_eq!(h, ser.state_hash(), "serial diverged post-snapshot at tick {tick}");
            assert_eq!(h, restored_1.state_hash(), "restored(1) diverged at tick {tick}");
            assert_eq!(h, restored_8.state_hash(), "restored(8) diverged at tick {tick}");
        }
    }

    #[test]
    fn prepared_walker_step_with_local_hunt_unwedge_region_and_dynamic_traffic_match_serial_oracle() {
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
                .unwrap();
        layout.size = [2048, 384, 2048];
        layout.clear_max = [2048, 2048];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [1440, 0, 920],
                max: [1456, 64, 1280],
                material: 3,
            },
            modding::range::RangeBlock {
                min: [1440, 0, 1360],
                max: [1456, 64, 1720],
                material: 3,
            },
        ];
        let course = layout.course.as_mut().unwrap();
        course.max = [2008, 2008];
        course.ramps.clear();
        course.patrols.clear();

        // 28 units:
        // - Units 0..18: distant moving Tanks at x=220..560 (commit earlier in `motion_order`).
        // - Units 18..25: 7 contiguous walkers at indices 18..25 (exercising dynamic `motion_traffic`,
        //   local `step_neighbor_region` under `blocked_ticks >= 3` / `escape == 6`, and fused
        //   `PreparedLocalHunt` + `PreparedWalkerStep` at both `count == 1` and `count >= 2`).
        // - Units 25..28: local tanks near Unit 18/19 forcing both hits and neighbor-move misses.
        let mut units = Vec::with_capacity(28);
        for i in 0..18 {
            units.push(modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [220 + (i as i32 % 3) * 140, 16, 200 + (i as i32 / 3) * 260],
                allied: true,
                weapon: None,
            });
        }
        let walker_specs = [
            (RangeUnitKind::Strider, [1200, 16, 560]),
            (RangeUnitKind::Strider, [1340, 16, 1100]),
            (RangeUnitKind::Spider, [1340, 16, 1540]),
            (RangeUnitKind::Strider, [1180, 16, 820]),
            (RangeUnitKind::Spider, [1180, 16, 1780]),
            (RangeUnitKind::Commander, [1560, 16, 420]),
            (RangeUnitKind::Strider, [1560, 16, 720]),
        ];
        for (kind, at) in walker_specs {
            units.push(modding::range::RangeUnitDef {
                kind,
                at,
                allied: true,
                weapon: None,
            });
        }
        for at in [[1292, 16, 560], [1396, 16, 1100], [1680, 16, 1820]] {
            units.push(modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at,
                allied: true,
                weapon: None,
            });
        }
        assert_eq!(units.len(), 28);
        layout.units = units;

        let make_scene = |workers: usize| {
            let mut r = BlastRange::with_layout(config(), layout.clone()).unwrap();
            r.set_physics_workers(workers);
            r.set_navigation_workers(workers);
            r.start_free_control().unwrap();
            for x in 1222..=1242u32 {
                for z in 544..=576u32 {
                    for y in 2..16u32 {
                        r.world.queue_dig(x, y, z);
                    }
                }
            }
            r.world.flush();
            for id in 0..18 {
                let z = 200 + (id as i32 / 3) * 260;
                let m = &mut r.units[id].motion;
                m.enabled = true;
                m.destination = Some([760, z]);
                m.path = vec![[760, z]];
                m.cursor = 0;
            }
            {
                let u18 = &mut r.units[18];
                u18.motion.enabled = true;
                u18.motion.destination = Some([1360, 560]);
                u18.motion.path = vec![[1360, 560]];
                u18.motion.cursor = 0;
                u18.motion.seed_recovery_for_test(6, true, true, 0);
                u18.motion.allow_start(false);
                let obs18 = motion::Obstacle::of_unit(u18);
                let reg = u18.motion.step_neighbor_region(&obs18, u18.mobility);
                assert!(
                    reg.is_some(),
                    "walker in unwedge state must keep a bounded local step_neighbor_region"
                );
            }
            // Unit 19: start a multi-tick fine `hunt` (`count == 1` initially) with existing prefix path.
            {
                r.units[19].motion.set_search(4096, 120);
                r.units[19].motion.enabled = true;
                r.units[19].motion.queue_move(&r.world, [1660, 1100]);
            }
            for id in 21..25 {
                let z = r.units[id].at[2];
                let m = &mut r.units[id].motion;
                m.enabled = true;
                m.destination = Some([1820, z]);
                m.path = vec![[1400, z], [1620, z], [1820, z]];
                m.cursor = 0;
            }
            // Unit 25 & 26 move locally near Unit 18 and Unit 19.
            for (id, dst) in [(25usize, [1292, 680]), (26usize, [1396, 1220])] {
                let m = &mut r.units[id].motion;
                m.enabled = true;
                m.destination = Some(dst);
                m.path = vec![dst];
                m.cursor = 0;
            }
            r
        };

        let mut s1 = make_scene(1);
        let mut s2 = make_scene(2);
        let mut s8 = make_scene(8);

        let mut local_hunt_accepts = 0usize;
        for tick in 0..28 {
            if tick == 6 {
                // Start a second fine `hunt` on Spider 20 so `count >= 2` is also exercised,
                // and drop rubble along the walker corridor to exercise dynamic `motion_traffic`.
                for r in [&mut s1, &mut s2, &mut s8] {
                    r.units[20].motion.set_search(4096, 120);
                    r.units[20].motion.enabled = true;
                    r.units[20].motion.queue_move(&r.world, [1660, 1540]);
                    drop_heap(r, [1420, 20, 820], 320, 20);
                }
            }
            s1.step();
            s2.step();
            s8.step_observed_detail(
                |_| {},
                |_| {},
                |_, stage| {
                    if stage == "local_hunt_accepted" {
                        local_hunt_accepts += 1;
                    }
                },
            );
            let h1 = s1.state_hash();
            assert_eq!(h1, s2.state_hash(), "2 workers diverged at tick {tick}");
            assert_eq!(h1, s8.state_hash(), "8 workers diverged at tick {tick}");
        }
        assert!(
            local_hunt_accepts > 0,
            "expected parallel local_hunt_accepted events on hunting walkers"
        );
        assert_eq!(s1.snapshot(), s8.snapshot());
    }

    #[test]
    fn c2_p0a_pulverize_if_credits_pulverised_sink_and_says_ignores_failed_cas() {
        let mut r = BlastRange::new(config());
        let p_pulv = [40u32, 8u32, 40u32];
        let p_dig_keep = [42u32, 8u32, 40u32];
        let m_pulv = r.world.material(p_pulv[0], p_pulv[1], p_pulv[2]);
        let m_dig = r.world.material(p_dig_keep[0], p_dig_keep[1], p_dig_keep[2]);
        assert!(m_pulv != 0 && m_dig != 0);

        let pulv_before = r.matter.economy.sunk(crate::matter::Sink::Pulverised);
        let annih_before = r.matter.economy.sunk(crate::matter::Sink::Annihilation);
        let removed_before = r.removed;

        // 1) Queue `Edit::pulverize_if`: must credit `Sink::Pulverised`, NOT `Sink::Annihilation`.
        r.world.queue_edit(voxel::Edit::pulverize_if(
            p_pulv[0], p_pulv[1], p_pulv[2], m_pulv,
        ));
        // 2) Queue an `Edit::pulverize_if` with a mismatched expected material -> CAS no-op!
        r.world.queue_edit(voxel::Edit::pulverize_if(
            44,
            8,
            40,
            m_pulv.wrapping_add(1).max(1),
        ));
        // 3) Queue a real dig on `p_dig_keep`, followed in the same tick by a FAILED
        //    `Edit::replace_if` expecting solid `m_dig` after it already became `AIR`!
        //    `says` must NOT clear `p_dig_keep`'s removal mark on the failed `replace_if`!
        r.world.queue_edit(voxel::Edit::pulverize_if(
            p_dig_keep[0],
            p_dig_keep[1],
            p_dig_keep[2],
            m_dig,
        ));
        r.world.queue_edit(voxel::Edit::replace_if(
            p_dig_keep[0],
            p_dig_keep[1],
            p_dig_keep[2],
            m_dig,
            6,
        ));

        r.step();

        let expected_pulv =
            r.matter.economy.per_voxel(m_pulv) + r.matter.economy.per_voxel(m_dig);
        assert_eq!(
            r.matter.economy.sunk(crate::matter::Sink::Pulverised) - pulv_before,
            expected_pulv,
            "pulverize_if must route strictly to Sink::Pulverised"
        );
        assert_eq!(
            r.matter.economy.sunk(crate::matter::Sink::Annihilation),
            annih_before,
            "pulverize_if must not leak into Sink::Annihilation"
        );
        assert_eq!(
            r.removed - removed_before,
            2,
            "failed CAS replace_if must not wipe an earlier dig's removal mark in says"
        );
        assert!(r.matter.economy.balanced());
    }

    #[test]
    fn c2_p0a_dead_unit_drops_navigation_and_leg_loss_invalidates_stale_hunt_shape() {
        let mut layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
                .unwrap();
        layout.course = None;
        layout.blocks = vec![modding::range::RangeBlock {
            min: [260, 0, 120],
            max: [276, 64, 340],
            material: 3,
        }];
        layout.units = vec![modding::range::RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [180, 16, 220],
            allied: true,
            weapon: None,
        }];
        let mut r = BlastRange::with_layout(config(), layout).unwrap();
        r.set_navigation_workers(2);
        r.start_free_control().unwrap();
        let walker_id = 0usize;
        r.units[walker_id].motion.set_search(4096, 120);
        r.navigation.search_nodes_per_tick = 16;
        r.navigation.search_start_budget = 16;
        r.navigation.search_resume_budget = 16;
        r.navigation.search_resume_per_unit = 16;
        r.units[walker_id].motion.enabled = true;
        r.units[walker_id]
            .motion
            .queue_move(&r.world, [420, 220]);
        r.step();
        assert!(
            r.units[walker_id].motion.searching(),
            "expected multi-tick Hunt frontier across steel wall before leg buckle"
        );

        // Check `UnitBody::edit_rev`, canonical `geometry_fingerprint` (history-free),
        // and `cache_geometry_fingerprint` (sensitive to finish/role edits too).
        let rev0 = r.units[walker_id].body.edit_rev();
        let fp0 = r.units[walker_id].geometry_fingerprint();
        let cfp0 = r.units[walker_id].cache_geometry_fingerprint();
        r.units[walker_id].body.set(0, 0, 0, voxel::Part::Armour);
        assert!(r.units[walker_id].body.edit_rev() > rev0);
        assert_ne!(r.units[walker_id].geometry_fingerprint(), fp0);
        assert_ne!(r.units[walker_id].cache_geometry_fingerprint(), cfp0);
        assert!(r.units[walker_id].body.remove(0, 0, 0));
        assert_eq!(
            r.units[walker_id].geometry_fingerprint(),
            fp0,
            "canonical geometry_fingerprint must return to exact digest when voxel is removed again"
        );
        assert_ne!(
            r.units[walker_id].cache_geometry_fingerprint(),
            cfp0,
            "transient cache_geometry_fingerprint must still advance across add+remove"
        );

        // Buckle a leg so `Shape::passability_key` (`min_up`) changes while a search is live:
        let shape_before = r.units[walker_id]
            .motion
            .probe_shape(&r.units[walker_id].body)
            .passability_key();
        r.units[walker_id].motion.legs_buckled[0] = true;
        let shape_after = r.units[walker_id]
            .motion
            .probe_shape(&r.units[walker_id].body)
            .passability_key();
        assert_ne!(
            shape_before, shape_after,
            "buckled leg must change Shape::passability_key"
        );
        // Disable new starts for one tick so we directly observe the stale `Hunt` being dropped!
        r.navigation.searches_started_per_tick = 0;
        r.step();
        assert!(
            !r.units[walker_id].motion.searching(),
            "stale Hunt with outdated Shape::passability_key must restart rather than continue"
        );

        // Now kill `walker_id` by clearing its core cells and calling `refresh_damage`:
        let dims = [
            usize::from(r.units[walker_id].body.vol.nx),
            usize::from(r.units[walker_id].body.vol.ny),
            usize::from(r.units[walker_id].body.vol.nz),
        ];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    if r.units[walker_id].body.part_at(x, y, z) == voxel::Part::Core {
                        r.units[walker_id].body.remove(x, y, z);
                    }
                }
            }
        }
        r.units[walker_id].refresh_damage(walker_id);
        assert!(!r.units[walker_id].status.alive);
        assert!(!r.units[walker_id].motion.searching());
        assert!(r.units[walker_id].motion.destination.is_none());
        assert!(r.units[walker_id].motion.path.is_empty());

        // Even if a legacy state injected a destination onto a dead unit, `step()` must clear it
        // without spending search work!
        r.units[walker_id].motion.destination = Some([300, 300]);
        let coarse_before = r.coarse_work;
        r.step();
        assert!(r.units[walker_id].motion.destination.is_none());
        assert!(!r.units[walker_id].motion.searching());
        assert_eq!(r.coarse_work, coarse_before);
    }

    #[test]
    fn c2_p1_wave_hibernation_matches_unhibernated_oracle_and_rebases_on_restore() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [180, 16, 220],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Strider,
                at: [500, 16, 500],
                allied: false,
                weapon: None,
            },
        ];
        let mut c = config();
        c.half_cells = 8;
        c.cell_units = 2;
        c.unit_ablation_resistance = layout.unit_resistance;
        c.unit_role_resistance_milli = [1000; 5];
        let mut hibernated = BlastRange::with_layout(c.clone(), layout.clone()).unwrap();
        hibernated.battle.autonomous = false;
        std::sync::Arc::make_mut(&mut hibernated.battle.tuning).ground_waits_for_pool = true;
        hibernated.matter.tuning.max_flying = 0;
        hibernated.matter.tuning.max_fragments = 0;
        hibernated.sync_ground_admission();
        hibernated.matter.begin(100_000_000, 4);
        let center = [180, 16, 220];
        let mut exp = Explosion::with_damage(
            &hibernated.world,
            center,
            &hibernated.config,
            &hibernated.units,
            &hibernated.surface_work,
        );
        exp.advance_frontier(usize::MAX, &hibernated.world, &hibernated.units);
        assert!(exp.wave.finished());
        hibernated.explosion = Some(exp);

        let mut oracle = BlastRange::restore(c.clone(), &hibernated.snapshot()).unwrap();
        std::sync::Arc::make_mut(&mut oracle.battle.tuning).ground_waits_for_pool = true;
        oracle.sync_ground_admission();

        let step_oracle_unhibernated = |ora: &mut BlastRange| {
            if let Some(e) = ora.explosion.as_mut() {
                e.hibernation = None;
            }
            ora.step();
        };

        // Step until hibernation activates on `hibernated` and verify parity on every tick.
        let mut entered_hibernation = false;
        for tick in 0..8 {
            hibernated.step();
            step_oracle_unhibernated(&mut oracle);
            assert_eq!(
                hibernated.matter.admission, oracle.matter.admission,
                "admission diverged at warmup tick {tick}"
            );
            assert_eq!(
                hibernated.state_hash(),
                oracle.state_hash(),
                "state_hash diverged at warmup tick {tick}"
            );
            if hibernated
                .explosion
                .as_ref()
                .is_some_and(|e| e.hibernation.is_some())
            {
                entered_hibernation = true;
            }
        }
        assert!(
            entered_hibernation,
            "deferred explosion wave must enter domain-local hibernation once cursors stabilize"
        );
        assert!(
            hibernated.explosion.as_ref().unwrap().pending.len() >= 2,
            "expected multi-cell deferred contact ring"
        );

        // Out-of-domain terrain edits must NOT wake the hibernated wave and must stay 100% oracle-exact.
        let far_mat = hibernated.world.material(540, 10, 540);
        assert_ne!(far_mat, 0);
        hibernated
            .world
            .queue_edit(voxel::Edit::pulverize_if(540, 10, 540, far_mat));
        oracle
            .world
            .queue_edit(voxel::Edit::pulverize_if(540, 10, 540, far_mat));
        for tick in 0..4 {
            let hib_before = hibernated
                .explosion
                .as_ref()
                .unwrap()
                .hibernation
                .is_some();
            assert!(hib_before);
            hibernated.step();
            step_oracle_unhibernated(&mut oracle);
            assert!(
                hibernated
                    .explosion
                    .as_ref()
                    .unwrap()
                    .hibernation
                    .is_some(),
                "out-of-domain terrain edit must not invalidate domain-local wave hibernation"
            );
            assert_eq!(
                hibernated.matter.admission, oracle.matter.admission,
                "admission diverged after out-of-domain edit at tick {tick}"
            );
            assert_eq!(
                hibernated.snapshot(),
                oracle.snapshot(),
                "snapshot diverged after out-of-domain edit at tick {tick}"
            );
        }

        // Mid-hibernation snapshot/restore must quietly rebase derived domain digests without waking!
        let snap = hibernated.snapshot();
        assert_eq!(
            u32::from_le_bytes(snap[8..12].try_into().unwrap()),
            92,
            "hibernated wave must emit envelope 92"
        );
        let mut restored = BlastRange::restore(c.clone(), &snap).unwrap();
        std::sync::Arc::make_mut(&mut restored.battle.tuning).ground_waits_for_pool = true;
        restored.sync_ground_admission();
        assert_eq!(restored.state_hash(), hibernated.state_hash());
        // `AdmissionProfile` is transient (zeroed on `restore`); zero `hibernated` and `oracle`
        // at the same point so we verify exact per-tick admission deltas after `restore()`!
        hibernated.matter.admission = Default::default();
        oracle.matter.admission = Default::default();
        for tick in 0..4 {
            restored.step();
            hibernated.step();
            step_oracle_unhibernated(&mut oracle);
            assert_eq!(
                restored.matter.admission, oracle.matter.admission,
                "restored admission diverged at tick {tick}"
            );
            assert_eq!(
                restored.state_hash(),
                oracle.state_hash(),
                "restored state_hash diverged at tick {tick}"
            );
        }

        // Opening fragment pool room must immediately wake hibernation and match the unhibernated oracle!
        for sim in [&mut restored, &mut hibernated, &mut oracle] {
            sim.matter.tuning.max_flying = 512;
            sim.matter.tuning.max_fragments = 512;
            sim.sync_ground_admission();
        }
        for tick in 0..6 {
            restored.step();
            hibernated.step();
            step_oracle_unhibernated(&mut oracle);
            assert_eq!(
                restored.matter.admission, oracle.matter.admission,
                "wake admission diverged at tick {tick}"
            );
            assert_eq!(
                restored.state_hash(),
                oracle.state_hash(),
                "wake state_hash diverged at tick {tick}"
            );
            assert_eq!(hibernated.state_hash(), oracle.state_hash());
        }
    }

    #[test]
    fn c2_p1_non_pulverizing_hull_reserve_protects_hull_slots_across_felling_crumbs_and_melt() {
        struct Canopy;
        impl voxel::Generator for Canopy {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 8 {
                    1
                } else if y == 9 && (8..60).contains(&x) && (8..60).contains(&z) {
                    5 // Trunk wood (yielding physical debris, non-dust)
                } else {
                    0
                }
            }
        }
        for optimized in [true, false] {
            let mut r = BlastRange::new(config());
            r.world = World::new(64, 32, 64, 4096, Box::new(Canopy));
            r.size = [64, 32, 64];
            {
                let bt = std::sync::Arc::make_mut(&mut r.battle.tuning);
                bt.hull_piece_reserve = 4;
                bt.ground_waits_for_pool = false;
            }
            r.matter.tuning.max_flying = 16;
            r.matter.tuning.max_fragments = 16;
            r.sync_ground_admission();
            assert_eq!(r.matter.hull_reserve, 4);
            assert!(!r.matter.ground_waits);
            assert_eq!(r.matter.ground_crumb_room(), 12);

            let mut fell = r.navigation.fell.clone();
            fell.dust_materials = [0];
            fell.radius = 0;
            fell.cells_per_tick = 64;
            // 16 targets separated by 8 voxels so each target occupies its own distinct `4^3` claim box!
            let targets: Vec<[u32; 3]> = (0..16u32)
                .map(|i| [10 + (i % 4) * 12, 9, 10 + (i / 4) * 12])
                .collect();
            let _ = r
                .matter
                .fell_in(&mut r.world, &targets, [24, 9, 24], &fell, optimized);
            r.matter.step_felling_in(&mut r.world, &fell, optimized);
            let reserved_after_fell = r.matter.debris.reserved_claims();
            assert_eq!(
                reserved_after_fell, 12,
                "felling (optimized={optimized}) must stop at 12 slots and leave 4 hull_reserve slots free"
            );

            // Terrain melt must also respect the 4-slot hull reserve (0 additional claims).
            assert!(
                !r.matter.melt(&mut r.world, [4, 7, 4]),
                "terrain melt must not consume protected hull_reserve slots"
            );

            // Collapse crumbs must also respect `ground_crumb_room() == 0` while 12 non-hull claims are active.
            let collapse_cells: Vec<([u32; 3], u16)> =
                (0..4u32).map(|i| ([6 + i * 12, 7, 4], 1u16)).collect();
            let (_pieces, sunk_or_pulv) = r.matter.collapse(&mut r.world, &collapse_cells);
            let pools = r.matter.debris.fragment_pools(&r.matter.tuning);
            assert!(
                pools.flying + r.matter.debris.reserved_claims() <= 12,
                "collapse crumbs must leave all 4 hull_reserve slots untouched (sunk={sunk_or_pulv})"
            );
            assert!(r.matter.economy.balanced());
        }
    }

    #[test]
    fn c2_p1_suspect_buckets_match_dense_oracle_across_arbitrary_periods_and_parked_zero_working_room(
    ) {
        struct FlatYard;
        impl voxel::Generator for FlatYard {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                if y < 8 { 1 } else { 0 }
            }
        }
        let mut world = World::new(192, 32, 192, 4096, Box::new(FlatYard));
        let mut matter = matter::Matter::new(&[]);
        let mut tuning = matter.tuning.clone();
        tuning.max_flying = 64;
        tuning.max_fragments = 64;
        tuning.max_resting_fragments = 128;

        // Spawn 24 single-voxel rock shards on the top layer `y = 7` and let them settle onto `y = 6`.
        let spawn_cells: Vec<([u32; 3], u16)> = (0..24u32)
            .map(|i| {
                let x = 32 + (i % 6) * 12;
                let z = 32 + (i / 6) * 12;
                ([x, 7, z], 1u16)
            })
            .collect();
        for &(p, _) in &spawn_cells {
            assert_ne!(world.material(p[0], p[1], p[2]), 0);
        }
        matter.debris.pieces_from_cells_capped(
            &mut world,
            &spawn_cells,
            &mut matter.economy,
            &tuning,
            1,
            64,
        );
        world.flush();
        let gravity = Fx::from_ratio(1, 20);
        for tick in 0..160u64 {
            matter.debris.step_fragments(
                &world,
                &mut matter.economy,
                &tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
        }
        assert_eq!(matter.debris.fragments.len(), 24);
        assert!(
            matter.debris.fragments.iter().all(|f| f.resting),
            "all 24 shards must be resting before suspect period sweep"
        );

        // Dig under several shards and sweep arbitrary periods + u64::MAX wraparound,
        // comparing warm `SuspectBuckets` against a cold reloaded `Bursts` on every tick!
        for i in [0usize, 3, 7, 11, 15, 19, 23] {
            let pos = matter.debris.fragments[i].position;
            let px = pos.x.to_int_trunc() as u32;
            let py = pos.y.to_int_trunc().saturating_sub(1) as u32;
            let pz = pos.z.to_int_trunc() as u32;
            for dx in -1i32..=1 {
                for dz in -1i32..=1 {
                    for dy in 0..=2 {
                        let x = (px as i32 + dx) as u32;
                        let z = (pz as i32 + dz) as u32;
                        let y = py.saturating_sub(dy);
                        if y >= 1 {
                            let m = world.material(x, y, z);
                            if m != 0 {
                                world.queue_edit(voxel::Edit::pulverize_if(x, y, z, m));
                            }
                        }
                    }
                }
            }
        }
        world.flush();

        let schedule: &[(u32, u64)] = &[
            (16, 100),
            (16, 101),
            (7, 102),
            (7, 103),
            (7, 104),
            (3, 105),
            (127, 106),
            (128, 107),
            (u32::MAX, 108),
            (7, u64::MAX - 2),
            (7, u64::MAX - 1),
            (7, u64::MAX),
            (7, 0),
            (2, 1),
            (1, 2),
            (0, 3),
        ];
        for &(period, tick) in schedule {
            tuning.rest_check_ticks = period;
            let mut blob = fx::blob::Blob::new();
            matter.debris.save(&mut blob);
            let mut scan = fx::blob::Scan::new(&blob.v);
            let mut cold = crate::burst::Bursts::load(&mut scan, Some(&world), &tuning)
                .expect("cold reload of Bursts must succeed");
            let mut cold_econ = matter.economy.clone();

            matter.debris.step_fragments(
                &world,
                &mut matter.economy,
                &tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
            cold.step_fragments(
                &world,
                &mut cold_econ,
                &tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
            assert_eq!(
                matter.debris.hash(),
                cold.hash(),
                "SuspectBuckets diverged from cold dense oracle at period={period} tick={tick}"
            );
        }

        // Let everything settle again, then saturate `max_fragments` so `init_working_room == 0`
        // (`parked_end > 0`), dig under a parked shard, and verify parked shards stay asleep!
        tuning.rest_check_ticks = 1;
        for tick in 200..360u64 {
            matter.debris.step_fragments(
                &world,
                &mut matter.economy,
                &tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
        }
        assert!(matter.debris.fragments.len() >= 10);
        assert!(matter.debris.fragments.iter().all(|f| f.resting));
        let total_resting = matter.debris.fragments.len() as u32;
        tuning.max_resting_fragments = total_resting - 4; // First `len - 4` shards are `parked`; last `4` overflow into `working`!
        tuning.max_fragments = 4; // `working == 4 == max_fragments => init_working_room == 0`!
        let parked_pos = matter.debris.fragments[0].position;
        let px = parked_pos.x.to_int_trunc() as u32;
        let py = parked_pos.y.to_int_trunc().saturating_sub(1) as u32;
        let pz = parked_pos.z.to_int_trunc() as u32;
        for dx in -1i32..=1 {
            for dz in -1i32..=1 {
                for dy in 0..=2 {
                    let x = (px as i32 + dx) as u32;
                    let z = (pz as i32 + dz) as u32;
                    let y = py.saturating_sub(dy);
                    if y >= 1 {
                        let m = world.material(x, y, z);
                        if m != 0 {
                            world.queue_edit(voxel::Edit::pulverize_if(x, y, z, m));
                        }
                    }
                }
            }
        }
        world.flush();

        let mut blob = fx::blob::Blob::new();
        matter.debris.save(&mut blob);
        let mut scan = fx::blob::Scan::new(&blob.v);
        let mut cold = crate::burst::Bursts::load(&mut scan, Some(&world), &tuning).unwrap();
        let mut cold_econ = matter.economy.clone();
        let w_idx = matter.debris.fragments.len() - 2; // Open-floor working shard (`w_idx >= parked_end`)!
        let w_pos = matter.debris.fragments[w_idx].position;
        let wakeups_before = matter.debris.wakeups;
        let moving_hull = [crate::burst::Hull {
            pos: [
                w_pos.x.sub(Fx::from_int(1)),
                w_pos.y.sub(Fx::from_int(1)),
                w_pos.z,
            ],
            head: 0,
            half: [Fx::from_int(3), Fx::from_int(3)],
            height: Fx::from_int(6),
            vel: [Fx::from_int(4), Fx::ZERO, Fx::ZERO],
            step: Fx::ZERO,
            solid: None,
        }];
        let around = crate::burst::Surroundings {
            hulls: &moving_hull,
            yielding: &[],
        };
        matter.debris.step_fragments(
            &world,
            &mut matter.economy,
            &tuning,
            gravity,
            300,
            around,
        );
        cold.step_fragments(
            &world,
            &mut cold_econ,
            &tuning,
            gravity,
            300,
            around,
        );
        assert!(
            matter.debris.fragments[0].resting,
            "parked shard must remain asleep while init_working_room == 0"
        );
        assert!(
            matter.debris.wakeups > wakeups_before
                && matter.debris.fragments[w_idx].position != w_pos,
            "moving hull push must still wake and displace non-parked working shard under init_working_room == 0"
        );
        assert_eq!(matter.debris.hash(), cold.hash());
    }

    #[test]
    fn c2_p1_rebake_round_robin_hysteresis_and_incremental_rubble_match_cold_oracle_under_stacked_shard(
    ) {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![modding::range::RangeUnitDef {
            kind: RangeUnitKind::Tank,
            at: [340, 16, 340],
            allied: true,
            weapon: None,
        }];
        let mut c = config();
        c.unit_ablation_resistance = layout.unit_resistance;
        let mut r = BlastRange::with_layout(c.clone(), layout).unwrap();
        r.battle.autonomous = false;
        r.matter.tuning.max_fragments = 2;
        r.matter.tuning.max_flying = 64;
        r.matter.tuning.max_resting_fragments = 64;
        {
            let bt = std::sync::Arc::make_mut(&mut r.battle.tuning);
            bt.rebake_resting_threshold = 4;
            bt.rebake_batch_hysteresis = 3;
            bt.rebake_cells_per_tick = 2;
        }

        let push_resting = |r: &mut BlastRange,
                            x: u32,
                            y: u32,
                            z: u32,
                            mat: u16,
                            paint: Option<[u8; 3]>|
         -> u64 {
            let held = r
                .matter
                .economy
                .ledger
                .create(crate::matter::Kind::Debris, 0, u64::MAX);
            let amount = r.matter.economy.per_voxel(mat);
            r.matter.economy.ledger.reveal(r.matter.economy.ground, amount);
            r.matter
                .economy
                .ledger
                .transfer(r.matter.economy.ground, held, amount);
            r.matter.debris.next_id += 1;
            let id = r.matter.debris.next_id;
            r.matter.economy.wrecks.push(crate::economy::Wreck {
                held,
                x: x as i32,
                y: y as i32,
                z: z as i32,
            });
            r.matter.debris.fragments.push(crate::burst::Fragment {
                id,
                position: phys::V3::new(
                    Fx::from_int(x as i32).add(Fx::from_ratio(1, 2)),
                    Fx::from_int(y as i32).add(Fx::from_ratio(1, 2)),
                    Fx::from_int(z as i32).add(Fx::from_ratio(1, 2)),
                ),
                velocity: phys::V3::ZERO,
                material: mat,
                paint,
                mm: voxel::unit::WORLD_MM,
                basis: crate::burst::IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
            id
        };

        // 1) Ineligible painted shard at the lowest ID (`id = 1`) so round-robin must advance past it!
        let top0 = r.world.column_ceiling(100, 110);
        let low_hull_id = push_resting(&mut r, 100, top0, 110, 3, Some([1, 0, 0]));

        // 2) 8 natural rock shards (`id = 2..=9`) resting directly on solid ground across separated columns.
        for i in 0..8u32 {
            let x = 112 + i * 10;
            let top_y = r.world.column_ceiling(x, 110);
            push_resting(&mut r, x, top_y, 110, 1, None);
        }

        // 3) Painted steel shard (`id = 10`) stacked directly on top of the 2nd rock shard (`x = 122`)!
        //    Since `max_fragments == 2`, the last 2 shards (`id = 9, 10`) are in `working`,
        //    leaving `10 - 2 = 8` shards in `parked` (`>= 4 + 3 = 7`)!
        let stack_top_y = r.world.column_ceiling(122, 110) + 1;
        let _ = push_resting(&mut r, 122, stack_top_y, 110, 3, Some([1, 0, 0]));

        assert_eq!(r.matter.debris.fragments.len(), 10);
        assert!(r.matter.economy.balanced());
        r.refresh_rubble(&|_, _| {}, &mut |_| {});
        assert!(r.rubble_fresh);

        // All 10 shards are resting (`chunk.is_none()` => `parkable() == true`, `parked == 10`).
        // With `resting_threshold = 6, batch_hysteresis = 3` (`min_parked = 9 <= 10`), batch hysteresis admits rebake (`2` cells/tick).
        let baked_1 = r.rebake_settled_natural_debris_hysteresis(6, 3, 2);
        assert_eq!(baked_1, 2);
        let cursor_1 = r.matter.debris.rebake_cursor_id;
        assert!(
            cursor_1.is_some_and(|c| c > low_hull_id),
            "rebake_cursor_id must advance past the ineligible low-ID hull shard"
        );
        r.world.flush();

        // Snapshot/restore mid-rebake must round-trip `rebake_cursor_id` via envelope `92`!
        let snap = r.snapshot();
        assert_eq!(u32::from_le_bytes(snap[8..12].try_into().unwrap()), 92);
        let mut r_restored = BlastRange::restore(c, &snap).unwrap();
        assert_eq!(r_restored.matter.debris.rebake_cursor_id, cursor_1);
        assert_eq!(r_restored.state_hash(), r.state_hash());

        // Now `parked == 8 < 6 + 3 = 9`: hysteresis (`batch_hysteresis = 3`) must skip rebake,
        // while `batch_hysteresis = 1` (`min_parked = 7 <= 8`) continues draining down to `resting_threshold = 6`!
        assert_eq!(r.rebake_settled_natural_debris_hysteresis(6, 3, 2), 0);
        assert_eq!(r_restored.rebake_settled_natural_debris_hysteresis(6, 3, 2), 0);

        let baked_2 = r.rebake_settled_natural_debris_hysteresis(6, 1, 2);
        let baked_2_restored = r_restored.rebake_settled_natural_debris_hysteresis(6, 1, 2);
        assert_eq!(baked_2, 2);
        assert_eq!(baked_2_restored, 2);
        assert!(
            r.matter.debris.rebake_cursor_id.unwrap() > cursor_1.unwrap(),
            "second round-robin pass must advance strictly past cursor_1 without rescanning from index 0"
        );
        r.world.flush();
        r_restored.world.flush();
        assert_eq!(r_restored.state_hash(), r.state_hash());

        // Crucial check (`ADR-918` / `C2-P1.3`): without forcing `rubble_fresh = false`,
        // incremental `refresh_rubble()` must match a cold `current_rubble()` rebuild!
        r.refresh_rubble(&|_, _| {}, &mut |_| {});
        let cold_rubble = r.current_rubble();
        let mut inc_probe = nav::vehicle::Probe::new(&r.world).with_rubble(&r.rubble);
        let mut cold_probe = nav::vehicle::Probe::new(&r.world).with_rubble(&cold_rubble);
        for z in 104..120 {
            for x in 104..196 {
                assert_eq!(
                    inc_probe.floor(x, z),
                    cold_probe.floor(x, z),
                    "incremental Rubble floor diverged from cold oracle at ({x}, {z})"
                );
            }
        }
        assert!(r.matter.economy.balanced());
    }

    #[test]
    fn c2_p1_felling_cursor_single_wrap_matches_reference_oracle_and_saves_envelope_92() {
        struct DenseForest;
        impl voxel::Generator for DenseForest {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 6 {
                    1
                } else if y < 14 && (8..40).contains(&x) && (8..40).contains(&z) {
                    if (x + z) % 3 == 0 {
                        4 // Dust canopy
                    } else {
                        5 // Physical trunk
                    }
                } else {
                    0
                }
            }
        }
        let mut w_opt = World::new(48, 24, 48, 4096, Box::new(DenseForest));
        let mut w_ref = World::new(48, 24, 48, 4096, Box::new(DenseForest));
        let mut m_opt = matter::Matter::new(&[]);
        let mut m_ref = matter::Matter::new(&[]);
        m_ref.set_reference_felling_for_test();
        for m in [&mut m_opt, &mut m_ref] {
            m.tuning.max_flying = 6;
            m.tuning.max_fragments = 64;
            m.hull_reserve = 2;
            m.ground_waits = false;
        }
        let mut fell =
            modding::navigation::Navigation::from_ron(include_str!("../../../data/range-navigation.ron"))
                .unwrap()
                .fell;
        fell.dust_materials = [4];
        fell.cells_per_tick = 5;
        fell.radius = 6;

        let cuts_a = [[12, 7, 12], [20, 7, 20], [32, 7, 32]];
        let _ = m_opt.fell_in(&mut w_opt, &cuts_a, [20, 7, 20], &fell, true);
        let _ = m_ref.fell_in(&mut w_ref, &cuts_a, [20, 7, 20], &fell, false);

        for tick in 0..14u64 {
            if tick == 4 {
                // Inject lower-key cuts behind the advancing cursor to force single-wrap `..=initial_cursor`!
                let cuts_low = [[9, 7, 9], [10, 7, 10]];
                let _ = m_opt.fell_in(&mut w_opt, &cuts_low, [10, 7, 10], &fell, true);
                let _ = m_ref.fell_in(&mut w_ref, &cuts_low, [10, 7, 10], &fell, false);
            }
            m_opt.step_felling_in(&mut w_opt, &fell, true);
            m_ref.step_felling_in(&mut w_ref, &fell, false);
            w_opt.flush();
            w_ref.flush();
            m_opt.flush(&w_opt, true, 98, 1, &[], &fell.materials);
            m_ref.flush(&w_ref, true, 98, 1, &[], &fell.materials);
            let gravity = Fx::from_ratio(1, 20);
            m_opt.debris.step_fragments(
                &w_opt,
                &mut m_opt.economy,
                &m_opt.tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
            m_ref.debris.step_fragments(
                &w_ref,
                &mut m_ref.economy,
                &m_ref.tuning,
                gravity,
                tick,
                crate::burst::Surroundings::NONE,
            );
            assert_eq!(
                m_opt.felling_cursor, m_ref.felling_cursor,
                "felling_cursor diverged between packed Front and reference BTreeSet at tick {tick}"
            );
            assert_eq!(
                m_opt.admission.felling, m_ref.admission.felling,
                "felling admission diverged at tick {tick}"
            );
            assert_eq!(
                m_opt.debris.hash(),
                m_ref.debris.hash(),
                "debris hash diverged at tick {tick}"
            );
        }

        // Also verify `BlastRange` envelope `92` round-trip of `felling_cursor`!
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.course = None;
        layout.shields.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![modding::range::RangeUnitDef {
            kind: RangeUnitKind::Tank,
            at: [340, 16, 340],
            allied: true,
            weapon: None,
        }];
        layout.blocks = vec![modding::range::RangeBlock {
            min: [180, 16, 180],
            max: [212, 26, 212],
            material: 5,
        }];
        let mut c = config();
        c.unit_ablation_resistance = layout.unit_resistance;
        let mut r = BlastRange::with_layout(c.clone(), layout).unwrap();
        r.battle.autonomous = false;
        r.matter.tuning.max_flying = 0;
        r.navigation.fell.cells_per_tick = 3;
        let cuts: Vec<[u32; 3]> = (0..6u32).map(|i| [182 + i * 4, 17, 186]).collect();
        let _ = r
            .matter
            .fell(&mut r.world, &cuts, [194, 17, 186], &r.navigation.fell);
        r.matter.step_felling(&mut r.world, &r.navigation.fell);
        assert!(r.matter.felling_cursor.is_some());
        let saved_cursor = r.matter.felling_cursor;
        let snap = r.snapshot();
        assert_eq!(u32::from_le_bytes(snap[8..12].try_into().unwrap()), 92);
        let mut r2 = BlastRange::restore(c, &snap).unwrap();
        r2.navigation.fell.cells_per_tick = 3;
        assert_eq!(r2.matter.felling_cursor, saved_cursor);
        assert_eq!(r2.state_hash(), r.state_hash());
        r.step();
        r2.step();
        assert_eq!(r2.state_hash(), r.state_hash());
    }

    #[test]
    fn c2_p1_review_regressions_post_wave_flush_omits_stale_envelope_92_and_bridge_preserves_reserve_and_share(
    ) {
        // 1. Post-wave `world.flush()` invalidates a dig-blocked hibernation record before
        // `snapshot_into()`, so `restore()` wakes on the next tick identically to the live run.
        let mut c = config();
        c.material_energy_j = 500_000;
        let mut live = BlastRange::new(c.clone());
        let (tx, tz) = (180i32, 220i32);
        let top_y = (1..live.world.ny)
            .rev()
            .find(|&y| live.world.material(tx as u32, y, tz as u32) != 0)
            .expect("solid ground under crater column");
        let at = [tx, top_y as i32 + 1, tz];
        // Queue a conditional dig with wrong expected material inside the blast crater so the
        // wave parks on `has_pending_dig` while `world.flush()` drops that failed conditional dig!
        let block_cell = [tx as u32, top_y, tz as u32];
        let real_mat = live.world.material(block_cell[0], block_cell[1], block_cell[2]);
        assert_ne!(real_mat, 0);
        live.matter.begin(100_000_000, 4);
        let mut e = Explosion::with_damage(&live.world, at, &c, &live.units, &live.surface_work);
        e.advance_frontier(usize::MAX, &live.world, &live.units);
        assert!(e.wave.finished() && !e.pending.is_empty());
        live.world.queue_edit(voxel::world::Edit::dig_if(
            block_cell[0],
            block_cell[1],
            block_cell[2],
            if real_mat == 2 { 3 } else { 2 },
        ));
        // Drain all non-blocked contacts first so only `block_cell` remains parked.
        for _ in 0..8 {
            if e.pending.is_empty() {
                break;
            }
            e.read_contacts_observed(
                &live.world,
                usize::MAX,
                &live.units,
                Some((&live.matter, &c, live.matter.remaining_mj)),
                &|_| {},
            );
            e.step_with_room_observed::<true>(
                &mut live.world,
                usize::MAX,
                &mut live.units,
                &mut live.surface_work,
                &mut live.surface_changed,
                &c,
                Some(&mut live.matter),
                None,
                &|_| {},
            );
        }
        assert!(
            e.hibernation.is_some(),
            "wave parked on pending dig must enter hibernation"
        );
        live.explosion = Some(e);
        // Now flush the world (as `heat_flush` does later in the same tick): the mismatched
        // `dig_if` is dropped from `PendingDigs`, leaving `real_mat` claimable on the next tick!
        live.world.flush();
        let snap = live.snapshot();
        assert_ne!(
            u32::from_le_bytes(snap[8..12].try_into().unwrap()),
            92,
            "snapshot after post-wave domain flush must omit invalidated hibernation envelope 92"
        );
        let mut restored = BlastRange::restore(c, &snap).unwrap();
        assert_eq!(restored.state_hash(), live.state_hash());
        live.step();
        restored.step();
        assert_eq!(
            restored.state_hash(),
            live.state_hash(),
            "restored run must wake and claim the freed contact identically to the live run"
        );

        // 2. Claim bridge under reserve deficit (`raw_room = 3 < hull_reserve = 4`) must NOT
        // credit allowance to `1` or spend a protected hull slot, and `damage_waiting` share
        // must match bit-for-bit between `optimized = true` and `optimized = false`!
        struct GroveRow;
        impl voxel::Generator for GroveRow {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                if y < 8 {
                    1
                } else if y == 8 {
                    5
                } else {
                    0
                }
            }
        }
        for (damage_waiting, max_cap, expected_extra) in [(false, 5u32, 0usize), (true, 10u32, 2usize)] {
            let mut results = Vec::new();
            for optimized in [true, false] {
                let mut w = World::new(64, 16, 64, 4096, Box::new(GroveRow));
                let mut m = matter::Matter::new(&[]);
                m.tuning.max_flying = max_cap;
                m.tuning.max_fragments = max_cap;
                m.tuning.small_piece_pct = 0;
                m.sync_ground_admission(4, false);
                m.reserve_damage(damage_waiting, 0);
                m.fragment_size(4);
                let mut fell = modding::navigation::Navigation::from_ron(include_str!(
                    "../../../data/range-navigation.ron"
                ))
                .unwrap()
                .fell;
                fell.dust_materials = [0];

                // Pre-claim two disconnected voxels inside the same 4x4x4 ClaimGroup box (`reserved = 2`).
                // When `max_cap = 5`, remaining raw room is `5 - 2 = 3 < hull_reserve (4)` (`-1` deficit!).
                // When `max_cap = 10` (`damage_waiting = true`), raw room is `10 - 2 = 8`, `8 - 4 = 4` above
                // reserve, and even-tick 50% share allows `2` net new disconnected components (not `4`!).
                let mut init_room = 2u32;
                assert!(m.debris.claim_voxel_with_room(
                    &mut w,
                    [8, 8, 8],
                    5,
                    [8, 8, 8],
                    0,
                    4,
                    &m.tuning,
                    &mut init_room,
                ));
                assert!(m.debris.claim_voxel_with_room(
                    &mut w,
                    [10, 8, 8],
                    5,
                    [8, 8, 8],
                    0,
                    4,
                    &m.tuning,
                    &mut init_room,
                ));
                assert_eq!(m.debris.reserved_claims(), 2);

                // In the deficit case (`max_cap == 5`), test bridging `[9, 8, 8]` (`delta = -1`, bringing
                // `reserved` from `2 -> 1` so raw room is `5 - 1 = 4 == hull_reserve`), followed by 4
                // disconnected cells far away: `[9, 8, 8]` bridges (when called via `step_felling_in`),
                // while all 4 disconnected cells MUST be refused (`0` hull_reserve slots stolen!).
                let candidates: Vec<[u32; 3]> = if !damage_waiting {
                    vec![[9, 8, 8], [20, 8, 20], [28, 8, 28], [36, 8, 36], [44, 8, 44]]
                } else {
                    vec![[20, 8, 20], [28, 8, 28], [36, 8, 36], [44, 8, 44]]
                };
                if !damage_waiting {
                    let cut = m.fell_in(&mut w, &candidates, [8, 8, 8], &fell, optimized);
                    assert_eq!(
                        cut, 1,
                        "only the bridge voxel must be cut under deficit (optimized={optimized})"
                    );
                    m.step_felling_in(&mut w, &fell, optimized);
                    assert!(
                        m.debris.claimed([9, 8, 8]),
                        "bridge voxel must be admitted without spending hull_reserve (optimized={optimized})"
                    );
                    assert_eq!(
                        m.debris.reserved_claims(),
                        1,
                        "hull_reserve (4 of 5 slots) must remain 100% protected after bridge (optimized={optimized})"
                    );
                } else {
                    let cut = m.fell_in(&mut w, &candidates, [20, 8, 20], &fell, optimized);
                    assert_eq!(
                        cut, expected_extra,
                        "felling must respect 50% damage_waiting share identically on optimized={optimized}"
                    );
                }
                let mut blob = fx::blob::Blob::new();
                w.save(&mut blob);
                m.save(&mut blob);
                results.push(blob.v);
            }
            assert_eq!(
                results[0], results[1],
                "optimized and scalar felling diverged for damage_waiting={damage_waiting}"
            );
        }
    }

    #[test]
    fn c2_p1_canopy_pulverize_materials_routes_battle_foliage_to_pulverised_sink_preserving_trunks_and_free_control(
    ) {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.course = None;
        layout.shields.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [180, 16, 200],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [520, 16, 200],
                allied: false,
                weapon: None,
            },
        ];
        // Build two trees: Tree A on the tank's drive corridor (felling), and Tree B hit at its
        // trunk base by a blast wave (wave + structural collapse crumble with trunk keep + canopy shed).
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [230, 16, 199],
                max: [232, 32, 201],
                material: 5,
            },
            modding::range::RangeBlock {
                min: [227, 22, 196],
                max: [235, 34, 204],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [340, 16, 340],
                max: [342, 32, 342],
                material: 5,
            },
            modding::range::RangeBlock {
                min: [336, 26, 336],
                max: [346, 36, 346],
                material: 4,
            },
        ];
        let mut c = config();
        c.unit_ablation_resistance = layout.unit_resistance;

        // 1. Free-control (`Phase::Setup`) preserves stock physical `Mat 4` foliage pieces.
        let mut free_sim = BlastRange::with_layout(c.clone(), layout.clone()).unwrap();
        free_sim.start_free_control().unwrap();
        assert_eq!(free_sim.matter.canopy_pulverize_mask, 0);
        assert!(free_sim.battle_order(0, battle::Order::Move, Some([280, 200])));
        for _ in 0..80 {
            free_sim.step();
        }
        assert!(free_sim.matter.economy.ledger.balanced());
        assert!(
            free_sim.matter.debris.fragments.iter().any(|f| f.material == 4),
            "free-control range must retain physical Mat 4 foliage debris"
        );

        // 2. Autonomous active battle (`set_ai_vs_ai(true)` + `start_battle()`, `Phase::Fighting`)
        // pulverizes ALL `Mat 4` canopy foliage across hull felling, direct wave hits, and collapse
        // crumble (`crumb_room == 0` too!) into `Sink::Pulverised`, while keeping `Mat 5` trunks
        // physical and `Ledger` balanced.
        let mut battle_sim = BlastRange::with_layout(c.clone(), layout).unwrap();
        assert!(battle_sim.set_ai_vs_ai(true));
        battle_sim.start_battle().unwrap();
        assert!(battle_sim.battle.autonomous);
        assert_eq!(battle_sim.matter.canopy_pulverize_mask, 1u32 << 4);
        // Also detonate a battle shell at Tree B's trunk base `[341, 17, 341]` so both the live
        // battle wave AND structural collapse crumble (`Mat 5` trunk + `Mat 4` canopy) run!
        let old_rem = battle_sim.matter.remaining_mj;
        battle_sim.matter.begin_mj(
            u64::from(battle_sim.battle.shell_config.material_energy_j) * 1000,
            battle_sim.battle.shell_config.fragment_box,
        );
        battle_sim.matter.remaining_mj = old_rem;
        battle_sim
            .battle
            .push_test_wave(&battle_sim.units, [341, 17, 341]);

        let mut mid_restored: Option<BlastRange> = None;
        for tick in 0..90 {
            battle_sim.step();
            if let Some(copy) = mid_restored.as_mut() {
                copy.step();
                assert_eq!(
                    battle_sim.state_hash(),
                    copy.state_hash(),
                    "save/load parity under canopy pulverization diverged at tick {tick}"
                );
            } else if tick == 20 {
                let snap = battle_sim.snapshot();
                let mut last_stage = ("", 0usize, None);
                let restored = BlastRange::restore_observed(c.clone(), &snap, |st, off, u| {
                    last_stage = (st, off, u);
                })
                .unwrap_or_else(|| {
                    panic!(
                        "restore failed at stage={:?} snap_len={} bodies={} frags={}",
                        last_stage,
                        snap.len(),
                        battle_sim.bodies.list.len(),
                        battle_sim.matter.debris.fragments.len()
                    )
                });
                mid_restored = Some(restored);
            }
            assert!(battle_sim.matter.economy.ledger.balanced());
            assert!(
                !battle_sim.matter.debris.fragments.iter().any(|f| f.material == 4),
                "active combat must not spawn physical Mat 4 foliage fragments (tick {tick})"
            );
            assert!(
                !battle_sim
                    .bodies
                    .list
                    .iter()
                    .any(|b| b.voxels.iter().any(|v| v.mat == 4)),
                "detached tree bodies in active combat must shed Mat 4 canopy leaves immediately (tick {tick})"
            );
        }
        assert!(battle_sim.removed_materials[4] > 0);
        assert!(battle_sim.removed_materials[5] > 0);
        assert!(
            battle_sim.matter.economy.sunk(crate::matter::Sink::Pulverised)
                >= battle_sim.removed_materials[4] as u64 * battle_sim.matter.economy.per_voxel(4),
            "all removed Mat 4 foliage must be accounted in Sink::Pulverised"
        );
        assert!(
            battle_sim.matter.debris.fragments.iter().any(|f| f.material == 5),
            "Mat 5 wooden trunks must remain physical debris"
        );
    }

    #[test]
    fn c2_p2_1_probe_floor_tiles_isolated_from_prepared_floor_tiles() {
        let mut world = World::new(
            64,
            64,
            64,
            4096,
            Box::new(RangeTerrain::new(false, None)),
        );
        // Seed yielding canopy/trunk blocks (`Mat 4` and `Mat 5`) on tile (2, 2) without calling
        // `prepare_navigation`, so `World::floor_tiles` starts 100% cold (`None`).
        world.queue_edit(voxel::Edit::put(18, 22, 19, 5));
        world.queue_edit(voxel::Edit::put(18, 23, 19, 4));
        world.queue_edit(voxel::Edit::put(18, 25, 19, 4));
        world.queue_edit(voxel::Edit::put(20, 22, 21, 3));
        world.flush();

        assert_eq!(world.prepared_floor_tile(2, 2, [4, 5]), None);
        assert_eq!(world.prepared_floor_tile_detail(2, 2, [4, 5]), None);

        let oracle = |w: &World, x: u32, z: u32, yielding: [voxel::store::Mat; 2]| {
            let mut floor = 0u16;
            let mut span = [u16::MAX, 0u16];
            for y in (0..w.column_ceiling(x, z)).rev() {
                if !w.solid(x, y, z) {
                    continue;
                }
                let m = w.material(x, y, z);
                if m != 0 && yielding.contains(&m) {
                    span = [span[0].min(y as u16), span[1].max(y as u16)];
                    continue;
                }
                floor = y as u16 + 1;
                break;
            }
            (floor, span)
        };

        for z in 0..64u32 {
            for x in 0..64u32 {
                assert_eq!(
                    world.probe_floor_column(x, z, [4, 5]),
                    Some(oracle(&world, x, z, [4, 5])),
                    "mismatch for [4, 5] at ({x}, {z})"
                );
                // Alternate profile on an already-cached `[4, 5]` tile must stay exact
                // without evicting the resident `[4, 5]` tile or touching `floor_tiles`.
                assert_eq!(
                    world.probe_floor_column(x, z, [7, 8]),
                    Some(oracle(&world, x, z, [7, 8])),
                    "mismatch for [7, 8] at ({x}, {z})"
                );
            }
        }
        // `World::floor_tiles` MUST still be 100% cold!
        for tz in 0..8u32 {
            for tx in 0..8u32 {
                assert_eq!(
                    world.prepared_floor_tile_detail(tx, tz, [4, 5]),
                    None,
                    "probe_floor_column leaked into World::floor_tiles at tile ({tx}, {tz})"
                );
            }
        }
        let tile = world.probe_floor_tile(2, 2, [4, 5]).unwrap();
        let col_tree = ((19 & 7) * 8 + (18 & 7)) as usize;
        let col_rock = ((21 & 7) * 8 + (20 & 7)) as usize;
        assert_ne!(tile.yielding_mask & (1u64 << col_tree), 0);
        assert_eq!(tile.yielding_mask & (1u64 << col_rock), 0);

        // Mutate `(18, 24, 19)` into solid rock (`Mat 3`): `forget_floor_tile` must
        // invalidate `probe_floor_tiles` on tile `(2, 2)` immediately in the same tick.
        world.queue_edit(voxel::Edit::put(18, 24, 19, 3));
        world.flush();
        assert_eq!(
            world.probe_floor_column(18, 19, [4, 5]),
            Some((25, [25, 25]))
        );
        assert_eq!(world.prepared_floor_tile_detail(2, 2, [4, 5]), None);
    }

    #[test]
    fn c2_p2_2_unified_prepared_motion_step_accepts_tracked_and_walker_units_bit_exact() {
        let make_scene = |workers: usize| {
            let c = config();
            let mut layout =
                RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
            layout.battle = true;
            layout.size = [1024, 256, 1024];
            layout.target = [512, 16, 512];
            layout.blocks.clear();
            layout.shields.clear();
            layout.clear_min = [0, 0];
            layout.clear_max = [1024, 1024];
            let course = layout.course.as_mut().unwrap();
            course.min = [40, 40];
            course.max = [984, 984];
            course.ramps.clear();
            course.patrols.clear();
            layout.units = vec![
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [160, 16, 160],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Artillery,
                    at: [160, 16, 320],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Crawler,
                    at: [160, 16, 480],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Commander,
                    at: [240, 16, 660],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Spider,
                    at: [240, 16, 840],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Strider,
                    at: [760, 16, 520],
                    allied: true,
                    weapon: None,
                },
            ];
            let mut r = BlastRange::with_layout(c, layout).unwrap();
            r.set_navigation_workers(workers);
            r.start_free_control().unwrap();
            // Exercise both `queue_move` (planning + execution) and long multi-waypoint paths
            // (`wants_visible_shortcut() == true` while `can_attempt_visible_shortcut() == false`).
            let goals = [
                ([780, 160], Some(vec![[420, 160], [600, 160], [780, 160]])),
                ([620, 320], None),
                ([780, 480], Some(vec![[420, 480], [600, 480], [780, 480]])),
                ([820, 660], Some(vec![[460, 660], [640, 660], [820, 660]])),
                ([760, 840], None),
                ([260, 520], Some(vec![[560, 520], [400, 520], [260, 520]])),
            ];
            for (id, (goal, preset_path)) in goals.into_iter().enumerate() {
                let m = &mut r.units[id].motion;
                m.enabled = true;
                if let Some(path) = preset_path {
                    m.destination = Some(goal);
                    m.path = path;
                    m.cursor = 0;
                } else {
                    m.queue_move(&r.world, goal);
                }
            }
            r
        };

        let mut s1 = make_scene(1);
        let mut s_full = make_scene(1);
        s_full.full_hull_lists = true;
        let mut s2 = make_scene(2);
        let mut s4 = make_scene(4);
        let mut s8 = make_scene(8);
        let mut tracked_accepts_2 = 0usize;
        let mut walker_accepts_2 = 0usize;
        let mut tracked_accepts_4 = 0usize;
        let mut walker_accepts_4 = 0usize;
        let mut tracked_accepts_8 = 0usize;
        let mut walker_accepts_8 = 0usize;
        let mut mid_snap: Option<Vec<u8>> = None;

        for tick in 0..40 {
            s1.step();
            s_full.step();
            s2.step_observed_detail(
                |_| {},
                |_| {},
                |id, stage| {
                    if stage == "spec_step_accepted" {
                        if id < 3 {
                            tracked_accepts_2 += 1;
                        } else {
                            walker_accepts_2 += 1;
                        }
                    }
                },
            );
            s4.step_observed_detail(
                |_| {},
                |_| {},
                |id, stage| {
                    if stage == "spec_step_accepted" {
                        if id < 3 {
                            tracked_accepts_4 += 1;
                        } else {
                            walker_accepts_4 += 1;
                        }
                    }
                },
            );
            s8.step_observed_detail(
                |_| {},
                |_| {},
                |id, stage| {
                    if stage == "spec_step_accepted" {
                        if id < 3 {
                            tracked_accepts_8 += 1;
                        } else {
                            walker_accepts_8 += 1;
                        }
                    }
                },
            );
            let h1 = s1.state_hash();
            assert_eq!(h1, s_full.state_hash(), "LiveHulls(>=4) vs full_hull_lists diverged at tick {tick}");
            assert_eq!(h1, s2.state_hash(), "1 vs 2 worker hash diverged at tick {tick}");
            assert_eq!(h1, s4.state_hash(), "1 vs 4 worker hash diverged at tick {tick}");
            assert_eq!(h1, s8.state_hash(), "1 vs 8 worker hash diverged at tick {tick}");
            if tick == 19 {
                mid_snap = Some(s8.snapshot());
            }
        }
        let mut restored = BlastRange::restore(s1.config.clone(), mid_snap.as_ref().unwrap()).unwrap();
        restored.set_navigation_workers(8);
        for _ in 20..40 {
            restored.step();
        }
        assert_eq!(restored.state_hash(), s1.state_hash());
        assert!(
            tracked_accepts_2 > 0 && tracked_accepts_4 > 0 && tracked_accepts_8 > 0,
            "expected speculative PreparedMotionStep acceptances on tracked vehicles: 2w={tracked_accepts_2}, 4w={tracked_accepts_4}, 8w={tracked_accepts_8}"
        );
        assert!(
            walker_accepts_2 > 0 && walker_accepts_4 > 0 && walker_accepts_8 > 0,
            "expected speculative PreparedMotionStep acceptances on walkers: 2w={walker_accepts_2}, 4w={walker_accepts_4}, 8w={walker_accepts_8}"
        );
        assert_eq!(tracked_accepts_2, tracked_accepts_4);
        assert_eq!(tracked_accepts_2, tracked_accepts_8);
        assert_eq!(walker_accepts_2, walker_accepts_4);
        assert_eq!(walker_accepts_2, walker_accepts_8);
        assert_eq!(s1.snapshot(), s8.snapshot());

        // Penultimate-waypoint goal-ring blocker parity (`cursor + 2 == path.len()` with a static
        // blocker parked on `destination` inside the `4 * cell_units` ring):
        let make_goal_ring_scene = |workers: usize, force_full: bool| {
            let mut r = make_scene(workers);
            r.full_hull_lists = force_full;
            // Unit 0 at x=300, z=160 with penultimate waypoint 299, final waypoint 303, destination 367:
            r.units[0].motion.pos[0] = Fx::from_int(300);
            r.units[0].motion.pos[2] = Fx::from_int(160);
            r.units[0].motion.drive.head = 0;
            r.units[0].motion.drive.vel = Fx::from_int(24);
            r.units[0].motion.path = vec![[299, 160], [303, 160]];
            r.units[0].motion.cursor = 0;
            r.units[0].motion.destination = Some([367, 160]);
            r.units[0].motion.partial_path = false;
            r.units[0].motion.route.clear();
            // Unit 1 is a parked static blocker right at [367, 160]:
            r.units[1].motion.pos[0] = Fx::from_int(367);
            r.units[1].motion.pos[2] = Fx::from_int(160);
            r.units[1].motion.destination = None;
            r.units[1].motion.path.clear();
            r.units[1].motion.cursor = 0;
            for other in 2..r.units.len() {
                r.units[other].motion.destination = None;
                r.units[other].motion.path.clear();
                r.units[other].motion.cursor = 0;
            }
            for u in &mut r.units {
                let h = u.motion.drive.head;
                u.update_pose(h);
            }
            r
        };
        let mut gr1 = make_goal_ring_scene(1, true);
        let mut gr4 = make_goal_ring_scene(4, false);
        let mut gr8 = make_goal_ring_scene(8, false);
        for t in 0..6 {
            gr1.step();
            gr4.step();
            gr8.step();
            assert_eq!(gr1.state_hash(), gr4.state_hash(), "goal-ring 1w vs 4w diverged at tick {t}");
            assert_eq!(gr1.state_hash(), gr8.state_hash(), "goal-ring 1w vs 8w diverged at tick {t}");
            assert_eq!(gr1.snapshot(), gr8.snapshot(), "goal-ring snapshot diverged at tick {t}");
        }
    }

    #[test]
    fn c2_p2_3_ballistic_prepass_undamaged_targets_and_laser_halo_occupied_slice_oracle() {
        // Part A: 2+ ballistic artillery actors aiming at 100% undamaged enemies and Ground
        // points must execute identically across 1 and 8 workers even with < 16 total units
        // and zero damaged voxels on either side.
        let make_artillery_battle = |workers: usize| {
            let c = config();
            let mut layout =
                RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
            layout.battle = true;
            layout.size = [640, 192, 640];
            layout.blocks.clear();
            layout.shields.clear();
            layout.course = None;
            layout.clear_min = [64, 64];
            layout.clear_max = [600, 600];
            layout.units = vec![
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Artillery,
                    at: [240, 16, 260],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::ArtilleryT2,
                    at: [240, 16, 320],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::ArtilleryTurretT3,
                    at: [240, 16, 380],
                    allied: true,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [520, 16, 300],
                    allied: false,
                    weapon: None,
                },
                modding::range::RangeUnitDef {
                    kind: RangeUnitKind::Commander,
                    at: [540, 16, 360],
                    allied: false,
                    weapon: None,
                },
            ];
            let mut r = BlastRange::with_layout(c, layout).unwrap();
            r.set_navigation_workers(workers);
            r.start_battle().unwrap();
            assert!(r.units.iter().all(|u| u.removed.is_empty()));
            assert!(r.battle_order(2, battle::Order::Ground([510, 18, 340]), None));
            r
        };
        let mut b1 = make_artillery_battle(1);
        let mut b8 = make_artillery_battle(8);
        for tick in 0..24 {
            b1.step();
            b8.step();
            assert_eq!(
                b1.state_hash(),
                b8.state_hash(),
                "ballistic OrdersPrepass diverged at tick {tick}"
            );
        }

        // Part B: Laser halo with `HitFrames::new_occupied` + per-slice `slice_units` prefilter
        // must match the `parallel = false` (`frames = None`) direct-hit oracle bit-for-bit.
        let laser_cfg = ExplosionConfig::from_ron(include_str!("../../../data/laser.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.course = None;
        layout.shields.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [250, 16, 336],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Spider,
                at: [430, 16, 338],
                allied: false,
                weapon: None,
            },
        ];
        let seed = BlastRange::with_layout(laser_cfg, layout).unwrap();
        let snap = seed.snapshot();
        let carve_unit_0 = |r: &mut BlastRange| {
            // Carve voxels off unit 0 so `HitFrames::new_occupied` produces a strictly tighter box
            // than `u.bounds()`, and span a long beam across empty slices + both units.
            for x in 0..8usize {
                for z in 0..usize::from(r.units[0].body.vol.nz) {
                    for y in 0..usize::from(r.units[0].body.vol.ny) {
                        if r.units[0].body.part_at(x, y, z) != voxel::Part::Core
                            && r.units[0].body.remove(x, y, z)
                        {
                            r.units[0].removed.push([x as u8, y as u8, z as u8]);
                        }
                    }
                }
            }
            r.units[0].geom_rev += 1;
            r.units[0].revision += 1;
        };
        let centre = |p: [i32; 3]| p.map(|v| Fx::from_int(v).add(Fx::from_ratio(1, 2)));
        let beams = [
            ([190, 22, 336], [470, 24, 338]),
            ([336, 22, 190], [338, 24, 470]),
            ([250, 12, 336], [252, 90, 336]),
        ];
        let pool8 = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
        for (bi, (from, to)) in beams.into_iter().enumerate() {
            let mut oracle = BlastRange::restore(seed.config.clone(), &snap).unwrap();
            let mut fast = BlastRange::restore(seed.config.clone(), &snap).unwrap();
            carve_unit_0(&mut oracle);
            carve_unit_0(&mut fast);
            let tuning = oracle.streams.tuning.laser.clone();
            oracle.laser_halo_serial_oracle(centre(from), centre(to), None, &tuning, None);
            // Exercise `laser_halo_with_boxes` under 8-worker pool against `frames = None` oracle:
            pool8.install(|| {
                let boxes: Vec<_> = fast.units.iter().map(|u| u.bounds()).collect();
                fast.laser_halo_with_boxes(
                    centre(from),
                    centre(to),
                    None,
                    &tuning,
                    None,
                    (&boxes, &|_, _| {}),
                );
            });
            assert_eq!(
                fast.state_hash(),
                oracle.state_hash(),
                "laser halo occupied+slice prefilter diverged on beam {bi}"
            );
        }

        // Part C: Close-aim `Walker04` forearm (non-unit analytic pitch basis) must enclose
        // 100% of `u.hit(p)` voxels inside `HitFrames::new_occupied` + `occupied_bounds`,
        // and `UnitBody::edit_rev()` must distinguish distinct `Part::Core` placements.
        let mut w04 = RangeUnit::of_kind(RangeUnitKind::Walker04, [320, 48, 320]);
        w04.update_pose(0);
        let shoulder_base = w04.seg_frames[0].base;
        let close_aim = [
            shoulder_base.x.to_int_trunc() + 1,
            shoulder_base.y.to_int_trunc() - 2,
            shoulder_base.z.to_int_trunc(),
        ];
        w04.arm_targets = Some([close_aim; 4]);
        w04.update_pose(0);
        let full_box = w04.bounds();
        let hf_occ = HitFrames::new_occupied(
            &w04,
            w04.pose,
            &w04.seg_frames,
            w04.turret_delta,
            w04.turret_pitch,
        );
        let occ_box = hf_occ.occupied_bounds(&w04);
        let mut hit_count = 0usize;
        for z in full_box.0[2]..=full_box.1[2] {
            for y in full_box.0[1]..=full_box.1[1] {
                for x in full_box.0[0]..=full_box.1[0] {
                    let p = [x, y, z];
                    let direct = w04.hit(p);
                    if direct.is_some() {
                        hit_count += 1;
                        assert!(
                            (0..3).all(|a| p[a] >= occ_box.0[a] && p[a] <= occ_box.1[a]),
                            "occupied_bounds {occ_box:?} excluded direct hit cell {p:?} ({direct:?})"
                        );
                    }
                    assert_eq!(
                        hf_occ.hit(&w04, p),
                        direct,
                        "HitFrames::new_occupied diverged from RangeUnit::hit at {p:?}"
                    );
                }
            }
        }
        assert!(hit_count > 0);

        let mut body_a = voxel::UnitBody::new(4, 2, 2, 1);
        let mut body_b = voxel::UnitBody::new(4, 2, 2, 1);
        for x in 0..4 {
            let role_a = if matches!(x, 1 | 2) { voxel::Part::Core } else { voxel::Part::Armour };
            let role_b = if x >= 1 { voxel::Part::Core } else { voxel::Part::Armour };
            body_a.set(x, 0, 0, role_a);
            body_b.set(x, 0, 0, role_b);
        }
        assert!(body_a.seat_core());
        assert!(body_b.seat_core());
        assert_eq!(body_a.core, body_b.core);
        assert_ne!(body_a.edit_rev(), body_b.edit_rev());
    }

    #[test]
    fn spider_forest_ai_battle_fells_tall_pines_without_naked_vertical_poles_or_backlog() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.course = None;
        layout.shields.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Spider,
                at: [140, 16, 240],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                at: [520, 16, 520],
                allied: false,
                weapon: None,
            },
        ];
        // Dense corridor of tall 3.2m procedural-style pines (`tall = 32 > fell.radius = 14`):
        // - Center-track pines hit directly at their 3x3 Mat 5 trunks by Spider feet
        // - Flanking pines whose outer Mat 4 skirts sit beside the leg track
        let mut blocks = Vec::new();
        for x in (180..360).step_by(28) {
            for z in [226i32, 240, 254, 268] {
                blocks.push(modding::range::RangeBlock {
                    min: [x - 6, 22, z - 6],
                    max: [x + 7, 48, z + 7],
                    material: 4,
                });
                blocks.push(modding::range::RangeBlock {
                    min: [x - 1, 16, z - 1],
                    max: [x + 2, 44, z + 2],
                    material: 5,
                });
            }
        }
        layout.blocks = blocks;
        let mut c = config();
        c.unit_ablation_resistance = layout.unit_resistance;
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        assert_eq!(
            (16..52u32)
                .filter(|&y| r.world.material(180, y, 240) == 5)
                .count(),
            28,
            "fixture must author full-height 28-voxel wooden trunks inside foliage crowns"
        );
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        assert!(r.battle_order(0, battle::Order::Move, Some([420, 240])));
        r.battle.autonomous = true;
        r.battle.ai.next_tick = u32::MAX;
        r.sync_ground_admission();
        // Pre-fill `8` real flying fragments at `max_flying = hull_piece_reserve + 8`
        // (`RoutineBatchRoom == 0`, `ground_crumb_room == 0`) to prove pressure relief grows `max_flying`!
        let initial_cap = r.battle.tuning.hull_piece_reserve + 8;
        r.matter.tuning.max_flying = initial_cap;
        for i in 0..8u32 {
            let held = r
                .matter
                .economy
                .ledger
                .create(crate::matter::Kind::Debris, 0, u64::MAX);
            let amount = r.matter.economy.per_voxel(1);
            r.matter
                .economy
                .ledger
                .reveal(r.matter.economy.ground, amount);
            r.matter
                .economy
                .ledger
                .transfer(r.matter.economy.ground, held, amount);
            r.matter.debris.next_id += 1;
            let id = r.matter.debris.next_id;
            r.matter.economy.wrecks.push(crate::economy::Wreck {
                held,
                x: 80 + i as i32 * 4,
                y: 60,
                z: 80,
            });
            r.matter.debris.fragments.push(crate::burst::Fragment {
                id,
                position: phys::V3::new(
                    Fx::from_int(80 + i as i32 * 4),
                    Fx::from_int(60),
                    Fx::from_int(80),
                ),
                velocity: phys::V3::new(Fx::ZERO, Fx::from_ratio(1, 4), Fx::ZERO),
                material: 1,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: crate::burst::IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: false,
            });
        }
        assert_eq!(r.matter.ground_crumb_room(), 0);

        for _ in 0..240 {
            r.step();
            assert!(
                r.collapse_work.blocked_ticks <= 2,
                "CollapseLayer stalled for {} ticks",
                r.collapse_work.blocked_ticks
            );
            assert!(
                r.matter.felling_pending() < 4096,
                "felling queue bloated to {}",
                r.matter.felling_pending()
            );
        }
        assert!(
            r.matter.tuning.max_flying > initial_cap,
            "relieve_autonomous_damage_pressure must grow max_flying past hull_piece_reserve saturation"
        );
        assert!(r.units[0].at[0] >= 280, "Spider did not advance across forest: {:?}", r.units[0].at);
        for _ in 0..20 {
            if r.matter.felling_pending() == 0 {
                break;
            }
            r.step();
        }
        assert_eq!(r.matter.felling_pending(), 0);
        assert!(r.matter.economy.ledger.balanced());

        // Verify zero naked vertical Mat 5 telephone poles (`height >= 10` without any Mat 4 canopy)!
        for x in (180..360).step_by(28) {
            for z in [226u32, 240, 254, 268] {
                let wood_h = (16..52u32)
                    .filter(|&y| r.world.material(x, y, z) == 5)
                    .count();
                if wood_h >= 10 {
                    let mut nearby_foliage = 0usize;
                    for dz in -6i32..=6 {
                        for dx in -6i32..=6 {
                            for y in 22..48u32 {
                                if r.world.material((x as i32 + dx) as u32, y, (z as i32 + dz) as u32) == 4 {
                                    nearby_foliage += 1;
                                }
                            }
                        }
                    }
                    assert!(
                        nearby_foliage > 0,
                        "naked vertical brown Mat 5 pole left standing at ({x}, {z}) with wood_h={wood_h} and 0 foliage"
                    );
                }
            }
        }
    }

    #[test]
    fn touching_tall_pines_on_undercut_soil_crumble_separately_without_loop_or_poles() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.course = None;
        layout.shields.clear();
        layout.blocks.clear();
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                at: [420, 16, 420],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                at: [540, 16, 540],
                allied: false,
                weapon: None,
            },
        ];
        layout.clear_min = [32, 32];
        layout.clear_max = [600, 600];
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        assert!(r.matter.canopy_pulverize(4));

        // Build two touching-crown tall pines (`3x3x32 = 288` Mat 5 trunk cells each = 576 total
        // Mat 5 cells > former 256 limit!), one standing on a 2-layer overhanging Mat 7 shelf.
        let floor = r.ground_level() as u32;
        for (tx, tz, shelf) in [(64u32, 80u32, true), (78u32, 80u32, false)] {
            if shelf {
                for z in tz - 2..=tz + 2 {
                    for x in tx - 2..=tx + 2 {
                        for y in floor - 6..floor - 2 {
                            r.world.queue_transfer(voxel::Edit::dig(x, y, z));
                        }
                        for y in floor - 2..floor {
                            r.world.queue_transfer(voxel::Edit::put(x, y, z, 7));
                        }
                    }
                }
                // Carve out the perimeter around the 5x2x5 Mat 7 shelf so it has no ground anchor!
                for y in floor - 6..floor {
                    for z in tz - 3..=tz + 3 {
                        for x in tx - 3..=tx + 3 {
                            if x == tx - 3 || x == tx + 3 || z == tz - 3 || z == tz + 3 {
                                r.world.queue_transfer(voxel::Edit::dig(x, y, z));
                            }
                        }
                    }
                }
            } else {
                for z in tz - 2..=tz + 2 {
                    for x in tx - 2..=tx + 2 {
                        r.world.queue_transfer(voxel::Edit::put(x, floor, z, 6));
                    }
                }
            }
            let trunk_y0 = if shelf { floor } else { floor + 1 };
            for dy in 0..32u32 {
                for dz in -1i32..=1 {
                    for dx in -1i32..=1 {
                        r.world.queue_transfer(voxel::Edit::put(
                            (tx as i32 + dx) as u32,
                            trunk_y0 + dy,
                            (tz as i32 + dz) as u32,
                            5,
                        ));
                    }
                }
            }
        }
        r.world.flush_transfers();
        let mut init_edits = r.world.edits().to_vec();
        // Now bridge both crowns with touching `Mat 4` foliage without overwriting committed Mat 5 trunks.
        for y in floor + 18..floor + 26 {
            for z in 77..=83u32 {
                for x in 63..=79u32 {
                    if r.world.material(x, y, z) == 0 {
                        r.world.queue_transfer(voxel::Edit::put(x, y, z, 4));
                    }
                }
            }
        }
        r.world.flush_transfers();
        init_edits.extend_from_slice(r.world.edits());
        r.collapse_backlog.extend(&init_edits);
        // Sever Tree 2's rock base so `{ Mat 7 overhang + Tree 1 (288 Mat 5) + foliage + Tree 2 (288 Mat 5) }`
        // becomes a single unanchored island!
        for z in 78..=82 {
            for x in 76..=80 {
                r.world.queue_edit(voxel::Edit::dig(x, floor, z));
            }
        }
        let mut zero_fall_landings = 0usize;
        for _ in 0..80 {
            r.step();
            zero_fall_landings += r.bodies.landed_log.iter().filter(|l| l.fallen == 0).count();
            assert!(r.matter.economy.ledger.balanced());
        }
        assert_eq!(zero_fall_landings, 0, "tree trunk baked back at fallen == 0 in a loop");
        for tx in [64u32, 78u32] {
            let standing_wood = (floor..floor + 42)
                .filter(|&y| r.world.material(tx, y, 80) == 5)
                .count();
            assert_eq!(
                standing_wood, 0,
                "tall 288-cell pine at x={tx} left an upright Mat 5 pole ({standing_wood} cells)"
            );
        }
    }

    #[test]
    fn mutual_cohesive_granular_cycle_collapses_completely_in_blast_range() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = false;
        layout.size = [640, 192, 640];
        layout.course = None;
        layout.shields.clear();
        layout.blocks.clear();
        layout.units.clear();
        layout.clear_min = [32, 32];
        layout.clear_max = [600, 600];
        let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut r = BlastRange::with_layout(c, layout).unwrap();
        let floor = r.ground_level() as u32;
        let base_y = floor + 20;
        // Anchor pillar `(40, floor..=base_y, 64)` + neck `(41, base_y, 64)` holding two
        // genuinely 6-disconnected non-crumbling cohesive `Mat 5` islands (`battle = false`)
        // where each island has a 5-sided socket trapping a `Mat 8` grain under the other's pin:
        for y in floor..=base_y {
            r.world.queue_transfer(voxel::Edit::put(40, y, 64, 6));
        }
        r.world.queue_transfer(voxel::Edit::put(41, base_y, 64, 6));
        let mut wood = Vec::new();
        for dy in 0..=4u32 {
            wood.push([42, base_y + dy, 64]);
        }
        for dx in 3..=5u32 {
            wood.push([40 + dx, base_y + 4, 64]);
        }
        wood.extend([[45, base_y + 3, 64], [45, base_y + 2, 64]]);
        for dz in 1..=4u32 {
            wood.push([42, base_y, 64 + dz]);
        }
        wood.extend([
            [43, base_y, 68],
            [44, base_y, 68],
            [45, base_y, 68],
            [46, base_y, 68],
            [45, base_y, 67],
            [45, base_y, 69],
            [44, base_y + 1, 68],
            [46, base_y + 1, 68],
            [45, base_y + 1, 67],
            [45, base_y + 1, 69],
        ]);
        // Island B: 5-sided cup around `(45, base_y + 1, 64)`, spine at `x = 48`, upper pin at `(45, base_y + 2, 68)`
        wood.extend([
            [45, base_y, 64],
            [44, base_y, 64],
            [46, base_y, 64],
            [45, base_y, 63],
            [45, base_y, 65],
            [44, base_y + 1, 64],
            [46, base_y + 1, 64],
            [45, base_y + 1, 63],
            [45, base_y + 1, 65],
            [47, base_y, 64],
        ]);
        for dy in 0..=4u32 {
            wood.push([48, base_y + dy, 64]);
        }
        for dz in 1..=4u32 {
            wood.push([48, base_y + 4, 64 + dz]);
        }
        wood.extend([
            [47, base_y + 4, 68],
            [46, base_y + 4, 68],
            [45, base_y + 4, 68],
            [45, base_y + 3, 68],
            [45, base_y + 2, 68],
        ]);
        wood.sort_unstable();
        wood.dedup();
        let wood_cells: Vec<([u32; 3], u16)> = wood.iter().map(|&p| (p, 5u16)).collect();
        assert_eq!(
            split_cohesive_islands(&wood_cells).len(),
            2,
            "Island A and Island B must be two disjoint 6-connected Mat 5 components"
        );
        for p in wood {
            r.world.queue_transfer(voxel::Edit::put(p[0], p[1], p[2], 5));
        }
        r.world.queue_transfer(voxel::Edit::put(45, base_y + 1, 64, 8));
        r.world.queue_transfer(voxel::Edit::put(45, base_y + 1, 68, 8));
        r.world.flush_transfers();
        let init = r.world.edits().to_vec();
        r.collapse_backlog.extend(&init);

        // Sever the neck `(41, base_y, 64)` and step 80 ticks: neither island nor grain may remain suspended,
        // and no body may bake back at `fallen == 0`!
        r.world.queue_edit(voxel::Edit::dig(41, base_y, 64));
        let mut zero_fall_landings = 0usize;
        for _ in 0..80 {
            r.step();
            zero_fall_landings += r.bodies.landed_log.iter().filter(|l| l.fallen == 0).count();
            assert!(r.matter.economy.ledger.balanced());
        }
        assert_eq!(zero_fall_landings, 0, "cycle body baked prematurely at fallen == 0");
        assert!(r.collapsed_cells > 0);
        for y in base_y..base_y + 6 {
            for z in 63..=69 {
                for x in 42..=49 {
                    assert_eq!(
                        r.world.material(x, y, z),
                        0,
                        "stranded voxel remained suspended at ({x}, {y}, {z})"
                    );
                }
            }
        }
    }
}
