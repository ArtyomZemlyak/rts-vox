//! Actor occluders use the same ten-centimetre grid as the terrain.
//! Coarse bodies can cover many cells per voxel. Fill runs in packed
//! words without materialising a vector of every covered world cell.
use super::{packed::Word, RangeUnit, TerrainWindow, WindowIndex};

pub(super) fn scaled(u: &RangeUnit) -> bool {
    u.pose.scale != fx::Fx::ONE || u.seg_frames.iter().any(|f| f.scale != fx::Fx::ONE)
}

fn end(window: TerrainWindow) -> [i32; 3] {
    [0, 1, 2].map(|i| window.span(i).end)
}

#[inline]
fn bits(out: &mut Vec<Word>, mut at: usize, mut count: usize) {
    while count > 0 {
        let start = at & 63;
        let n = count.min(64 - start);
        let mask = (u64::MAX >> (64 - n)) << start;
        if let Some((_, m)) = out.last_mut().filter(|(i, _)| *i == at >> 6) {
            *m |= mask;
        } else {
            out.push((at >> 6, mask));
        }
        at += n;
        count -= n;
    }
}

pub(super) fn encode(u: &RangeUnit, index: &WindowIndex, out: &mut Vec<Word>) {
    let win = index.window;
    let nx = win.dims[0] as usize;
    out.clear();
    u.occupied_world_rows(win.origin, end(win), |p, until| {
        // A clipped span is never wider than the toroidal window, but
        // its end may precede its start in storage. Split at the X seam.
        let first = index.index(p).expect("row inside clip");
        let x = WindowIndex::div_rem(p[0] as u32, win.dims[0], index.reciprocal[0]).1 as usize;
        let n = (until - p[0]) as usize;
        let left = n.min(nx - x);
        bits(out, first, left);
        if left < n {
            bits(out, first - x, n - left);
        }
    });
    out.sort_unstable_by_key(|&(i, _)| i);
    out.dedup_by(|a, b| {
        if a.0 != b.0 {
            return false;
        }
        // Vec::dedup_by removes a, retaining the preceding element b.
        b.1 |= a.1;
        true
    });
}

#[cfg(test)]
mod tests {
    use super::super::packed;
    use super::*;
    use fx::{angle, Fx};
    use modding::range::RangeUnitKind;

    #[test]
    fn runs_union_hull_turret_and_legs_at_word_and_window_seams() {
        let w = TerrainWindow {
            origin: [84, 0, 68],
            dims: [96, 128, 112],
        };
        let index = WindowIndex::new(w);
        let mut spans = Vec::new();
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut u = RangeUnit::of_kind(kind, [96, 24, 112]);
            for pass in 0..3 {
                if pass == 1 {
                    u.motion.drive.head = angle::FULL / 7;
                    u.turret_pitch = -angle::FULL / 48;
                    u.motion.hull.up = sim_core::damage::V3::new(
                        Fx::from_ratio(1, 10),
                        Fx::ONE,
                        Fx::from_ratio(-1, 5),
                    );
                    u.update_pose(angle::FULL / 10);
                } else if pass == 2 {
                    u.body.vol.cols.fill(0);
                    if let Some(gone) = u.seg_gone.first_mut() {
                        *gone = true;
                    }
                    u.revision += 1;
                }
                encode(&u, &index, &mut spans);
                assert!(spans.windows(2).all(|s| s[0].0 < s[1].0));
                let mut expected = Vec::new();
                let (lo, hi) = u.occupancy_bounds();
                for z in lo[2].max(w.origin[2])..=hi[2].min(w.span(2).end - 1) {
                    for y in lo[1].max(w.origin[1])..=hi[1].min(w.span(1).end - 1) {
                        for x in lo[0].max(w.origin[0])..=hi[0].min(w.span(0).end - 1) {
                            let p = [x, y, z];
                            if u.solid(p) {
                                expected.push(w.index(p).unwrap());
                            }
                        }
                    }
                }
                expected.sort_unstable();
                if pass == 0 {
                    assert!(!expected.is_empty());
                }
                let actual = packed::cells(&spans);
                assert_eq!(actual.len(), expected.len(), "{kind:?} pass {pass}");
                assert!(actual == expected, "{kind:?} pass {pass}");
            }
        }
        let mut full = Vec::new();
        bits(&mut full, 61, 132);
        assert_eq!(
            full,
            vec![(0, 7 << 61), (1, u64::MAX), (2, u64::MAX), (3, 1)]
        );
    }
}
