//! Read-only coverage of the world grid by a posed unit. Query cell
//! centres in the same fixed-point frame as RangeUnit::hit. A single
//! sample at each body voxel's centre cannot cover a coarser body grid.
use super::{frame_local_preimage_bounds_span, vol_occupied_span, LocalMap, RangeUnit, UnitBody};
use crate::damage::Frame;
use fx::Fx;
use std::ops::Range;

impl RangeUnit {
    /// Inclusive broad-phase bounds for the same inverse query. A
    /// compressed segment basis can map centres beyond its forward
    /// corners, so include the preimage used by the hit test.
    pub fn occupancy_bounds(&self) -> ([i32; 3], [i32; 3]) {
        let mut min = [i32::MAX; 3];
        let mut max = [i32::MIN; 3];
        let mut include = |b: &UnitBody, frame: &Frame| {
            let v = &b.vol;
            if frame.scale <= Fx::ZERO {
                return;
            }
            let (lo, hi) = frame_local_preimage_bounds_span(frame, [0; 3], [v.nx, v.ny, v.nz]);
            min = std::array::from_fn(|i| min[i].min(lo[i]));
            max = std::array::from_fn(|i| max[i].max(hi[i]));
        };
        include(&self.body, &self.pose);
        if self.turret_delta != 0 || self.turret_pitch != 0 {
            include(
                &self.body,
                &self.root_frame(usize::from(self.body.turret_y)),
            );
        }
        for (i, (segment, frame)) in self.body.segments.iter().zip(&self.seg_frames).enumerate() {
            if !self.seg_gone.get(i).copied().unwrap_or(false) {
                include(&segment.body, frame);
            }
        }
        (min, max)
    }

    /// Enumerate occupied X intervals clipped to the half-open world
    /// box [min, max). Each callback gets the first world cell and the
    /// exclusive X endpoint. Parts can overlap. Consumers union the runs.
    pub fn occupied_world_rows(
        &self,
        min: [i32; 3],
        max: [i32; 3],
        mut emit: impl FnMut([i32; 3], i32),
    ) {
        let ny = usize::from(self.body.vol.ny);
        let pivot = usize::from(self.body.turret_y).min(ny);
        let upper = self.root_frame(pivot);
        let clip = (min, max);
        if (self.turret_delta == 0 && self.turret_pitch == 0) || upper == self.pose || pivot == ny {
            part(&self.body, &self.pose, 0..ny, clip, None, &mut emit);
        } else {
            part(&self.body, &self.pose, 0..pivot, clip, None, &mut emit);
            // root_local gives the lower coordinate frame precedence
            // inside its box, even at holes in the lower volume.
            let lower = LocalMap::new(&self.pose, &self.body);
            part(&self.body, &upper, pivot..ny, clip, Some(&lower), &mut emit);
        }
        for (i, (segment, frame)) in self.body.segments.iter().zip(&self.seg_frames).enumerate() {
            if !self.seg_gone.get(i).copied().unwrap_or(false) {
                let b = &segment.body;
                part(b, frame, 0..usize::from(b.vol.ny), clip, None, &mut emit);
            }
        }
    }
}

fn part(
    body: &UnitBody,
    frame: &Frame,
    y_range: Range<usize>,
    clip: ([i32; 3], [i32; 3]),
    lower: Option<&LocalMap>,
    emit: &mut impl FnMut([i32; 3], i32),
) {
    let v = &body.vol;
    if frame.scale <= Fx::ZERO {
        return;
    }
    let Some((lo, hi)) = vol_occupied_span(v, y_range) else {
        return;
    };
    let (a, b) = frame_local_preimage_bounds_span(frame, lo, hi);
    let map = LocalMap::new(frame, body);
    let mut min: [i32; 3] = std::array::from_fn(|i| a[i].max(clip.0[i]));
    let mut end: [i32; 3] = std::array::from_fn(|i| b[i].saturating_add(1).min(clip.1[i]));
    for (i, base) in [(0, map.base_xz[0]), (2, map.base_xz[1])] {
        min[i] = min[i].max(base.saturating_sub(map.radius));
        end[i] = end[i].min(base.saturating_add(map.radius).saturating_add(1));
    }
    if (0..3).any(|i| min[i] >= end[i]) {
        return;
    }
    // Move one world cell at a time along X. Each dot product advances
    // by an exact integer increment. Multiplication by the frame scale
    // stays after the sum, so there is no rounding drift on oblique runs.
    let advance = map.axes.map(|axis| axis[0]);
    let row = map.axes.map(|axis| axis[1]);
    let plane = map.axes.map(|axis| axis[2]);
    let mut layer: [i64; 3] = std::array::from_fn(|i| {
        (0..3).fold(map.offset[i], |acc, j| {
            acc.wrapping_add(map.axes[i][j].wrapping_mul(i64::from(min[j])))
        })
    });
    let slabs = [0, 1, 2].map(|i| Slab::new(&map, i, lo[i], hi[i]));
    let width = i64::from(end[0]) - i64::from(min[0]);
    let centre = map.centre.map(|v| v.raw());
    let step = map.scale.raw();
    for z in min[2]..end[2] {
        let mut start = layer;
        for y in min[1]..end[1] {
            let mut first = 0;
            let mut limit = width;
            if slabs[1].clip(start[1], &mut first, &mut limit)
                && slabs[2].clip(start[2], &mut first, &mut limit)
                && slabs[0].clip(start[0], &mut first, &mut limit)
            {
                let x0 = (i64::from(min[0]) + first) as i32;
                let x1 = (i64::from(min[0]) + limit) as i32;
                let mut cursor: [i64; 3] = std::array::from_fn(|a| start[a] + advance[a] * first);
                let mut open = None;
                if step == Fx::ONE.raw() / 2 && lower.is_none() {
                    cursor = std::array::from_fn(|a| cursor[a] + 2 * centre[a]);
                    let mut at = x0;
                    while at < x1 {
                        let n = (x1 - at).min(64);
                        let bits = half_word(v, &mut cursor, advance, n);
                        append_word(bits, [at, y, z], n, &mut open, emit);
                        at += n;
                    }
                } else {
                    for x in x0..x1 {
                        let [i, j, k] = std::array::from_fn(|a| {
                            ((Fx(cursor[a]).mul(Fx(step)).raw() + centre[a]) >> 32) as usize
                        });
                        let filled = v.get(i, j, k)
                            && !lower.is_some_and(|h| {
                                h.local_in(body, [x, y, z])
                                    .is_some_and(|q| q[1] < usize::from(body.turret_y))
                            });
                        if filled {
                            open.get_or_insert(x);
                        } else if let Some(from) = open.take() {
                            emit([from, y, z], x);
                        }
                        cursor = std::array::from_fn(|a| cursor[a] + advance[a]);
                    }
                }
                if let Some(from) = open {
                    emit([from, y, z], x1);
                }
            }
            start = std::array::from_fn(|a| start[a].wrapping_add(row[a]));
        }
        layer = std::array::from_fn(|a| layer[a].wrapping_add(plane[a]));
    }
}

// Invert one half-open local interval for world points on a scanline.
// 'at' and 'step' are still unscaled dot products, including cell centres.
#[derive(Clone, Copy)]
struct Slab {
    start: i64,
    end: i64,
    step: i64,
    reversed: bool,
}
impl Slab {
    fn new(map: &LocalMap, axis: usize, lo: u8, hi: u8) -> Self {
        let scale = i128::from(map.scale.raw());
        let boundary = |c: u8| {
            let f = i128::from(Fx::from_int(i32::from(c)).sub(map.centre[axis]).raw());
            (-((-(f << 32)).div_euclid(scale))) as i64
        };
        let step = map.axes[axis][0];
        let (start, end) = if step >= 0 {
            (boundary(lo), boundary(hi))
        } else {
            (1 - boundary(hi), 1 - boundary(lo))
        };
        Self {
            start,
            end,
            step: step.abs(),
            reversed: step < 0,
        }
    }
    #[inline(always)]
    fn clip(self, at: i64, low: &mut i64, high: &mut i64) -> bool {
        if self.step == 0 {
            return self.start <= at && at < self.end;
        }
        let at = if self.reversed { -at } else { at };
        // ceil(distance / step), clipped to the positive half-line.
        if at >= self.end {
            return false;
        }
        if at < self.start {
            *low = (*low).max(1 + (self.start - at - 1) / self.step);
        }
        *high = (*high).min(1 + (self.end - at - 1) / self.step);
        *low < *high
    }
}

// One packed occupancy bit per sample. For the common 20 cm grid,
// floor((floor(dot / 2) + centre) / 2^32) = (dot + 2 * centre) >> 33.
// Gather a word first to avoid a branch at every empty voxel.
#[inline]
fn half_word(
    v: &voxel::topo::unit::UnitVol,
    cursor: &mut [i64; 3],
    advance: [i64; 3],
    n: i32,
) -> u64 {
    #[inline(always)]
    fn sample(
        cursor: &mut [i64; 3],
        advance: [i64; 3],
        n: i32,
        mut occupied: impl FnMut(usize, usize, usize) -> bool,
    ) -> u64 {
        let mut bits = 0;
        for bit in 0..n {
            let [i, j, k] = cursor.map(|q| (q >> 33) as usize);
            bits |= u64::from(occupied(i, j, k)) << bit;
            *cursor = std::array::from_fn(|a| cursor[a] + advance[a]);
        }
        bits
    }
    if v.words == 1 {
        if advance[1] == 0 && advance[2] == 0 {
            let [_, j, k] = cursor.map(|q| (q >> 33) as usize);
            let word = v.cols[k * usize::from(v.ny) + j];
            if word == 0 {
                cursor[0] += advance[0] * i64::from(n);
                return 0;
            }
            return sample(cursor, advance, n, |i, _, _| word & (1u64 << i) != 0);
        }
        sample(cursor, advance, n, |i, j, k| {
            v.cols[k * usize::from(v.ny) + j] & (1u64 << i) != 0
        })
    } else {
        sample(cursor, advance, n, |i, j, k| v.get(i, j, k))
    }
}

// Emit complete runs. An open run at the right edge continues in the
// next word and is flushed by the caller at the end of the scanline.
#[inline]
fn append_word(
    mut bits: u64,
    [at, y, z]: [i32; 3],
    n: i32,
    open: &mut Option<i32>,
    emit: &mut impl FnMut([i32; 3], i32),
) {
    if bits & 1 == 0 {
        if let Some(from) = open.take() {
            emit([from, y, z], at);
        }
    }
    while bits != 0 {
        let lo = bits.trailing_zeros();
        let hi = lo + (bits >> lo).trailing_ones();
        let from = open.take().unwrap_or(at + lo as i32);
        if hi == n as u32 {
            *open = Some(from);
            break;
        }
        emit([from, y, z], at + hi as i32);
        bits &= u64::MAX << hi;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fx::angle::FULL;
    use modding::range::RangeUnitKind;

    fn compare(u: &RangeUnit, lo: [i32; 3], end: [i32; 3]) -> usize {
        let [nx, ny, nz] = [0, 1, 2].map(|i| (end[i] - lo[i]) as usize);
        let index = |[x, y, z]: [i32; 3]| {
            ((z - lo[2]) as usize * ny + (y - lo[1]) as usize) * nx + (x - lo[0]) as usize
        };
        let mut actual = vec![false; nx * ny * nz];
        u.occupied_world_rows(lo, end, |p, until| {
            assert!(p[0] < until && until <= end[0]);
            assert!((0..3).all(|a| (lo[a]..end[a]).contains(&p[a])));
            let first = index(p);
            actual[first..first + (until - p[0]) as usize].fill(true);
        });
        for z in lo[2]..end[2] {
            for y in lo[1]..end[1] {
                for x in lo[0]..end[0] {
                    let p = [x, y, z];
                    assert_eq!(
                        actual[index(p)],
                        u.hit(p).is_some(),
                        "{:?} {}mm at {p:?}",
                        u.kind,
                        u.body.mm
                    );
                }
            }
        }
        actual.into_iter().filter(|x| *x).count()
    }

    #[test]
    fn exact_for_cardinal_axes_and_noninteger_scales_even_when_clipped() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::Tank, [23, 24, 11]);
        for (mm, yaw) in [
            (100, 0),
            (150, FULL / 2),
            (200, 0),
            (200, FULL / 4),
            (250, -FULL / 7),
        ] {
            u.body.mm = mm;
            u.motion.drive.head = yaw;
            u.update_pose(yaw);
            assert_eq!(u.pose.scale, Fx::from_ratio(100, i32::from(mm)));
            let (a, b) = u.occupancy_bounds();
            assert!(compare(&u, a.map(|x| x - 2), b.map(|x| x + 3)) > 0);
        }
        u.occupied_world_rows([0; 3], [99, 0, 99], |_, _| panic!("empty y range"));
        u.occupied_world_rows([0; 3], [-1, 99, 99], |_, _| panic!("empty x range"));
    }

    #[test]
    fn tilted_root_and_aimed_parts_respect_holes_and_missing_segments() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut u = RangeUnit::of_kind(kind, [5560, 272, 3890]);
            u.motion.drive.head = FULL / 7;
            u.motion.hull.up =
                crate::damage::V3::new(Fx::from_ratio(1, 10), Fx::ONE, Fx::from_ratio(-1, 5));
            u.turret_pitch = -FULL / 32;
            u.update_pose(FULL / 11);
            let (a, b) = u.occupancy_bounds();
            let min = a.map(|x| x - 1);
            let end = b.map(|x| x + 2);
            let size = compare(&u, min, end);
            let top = std::array::from_fn(|i| (min[i] + end[i]) / 2 + 1);
            let partial = compare(&u, min, top);
            assert!(partial > 0 && partial < size);
            if let Some(first) = u.seg_gone.first_mut() {
                *first = true;
            }
            for w in &mut u.body.vol.cols {
                *w &= 0x3333_3333_3333_3333;
            }
            let remaining = compare(&u, min, end);
            assert!(remaining < size);
        }
    }
}
