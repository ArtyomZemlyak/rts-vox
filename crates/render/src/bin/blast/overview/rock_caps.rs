//! Carry pristine profiled rock through the ordinary wide distant columns.
//! Occasional full rebuilds keep only the small list of authored mounds.
//! Sparse refreshes consult the same profile without copying a layout.
use super::{AtomicBool, Ordering, distant};
use modding::range::{RangeLayout, RangeMound, Rockbed};

fn enabled() -> bool {
    static ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var("RTS_RIM_CAP").as_deref() == Ok("1"))
}

fn mounds(map: &RangeLayout) -> impl Iterator<Item = (&RangeMound, Rockbed)> {
    map.rock_mounds.iter().filter_map(move |&index| {
        Some((map.mounds.get(index as usize)?, map.rockbed?))
    })
}

fn tag(words: &mut [u32], mound: &RangeMound, bed: Rockbed, x: i32, z: i32) {
    if let Some(y) = mound.profiled_height(x, z, Some(bed)) {
        if y > mound.min[1] && y > 0 && words.chunks_exact(2).any(|run| {
            run[0] == (y as u32) << 16 && ((run[1] >> 4) & 15) == 6
        }) {
            // This check also rejects encoded loss, unsupported spans and
            // non-ground substrate. Never remove an excavation marker.
            distant::mark_surface(words, y as u32);
        }
    }
}

pub(super) fn live(words: &mut [u32], map: &RangeLayout, x: i32, z: i32) {
    if enabled() && map.rockbed.is_some() {
        for (mound, bed) in mounds(map) {
            tag(words, mound, bed, x, z);
        }
    }
}

pub(super) fn capture(map: Option<&RangeLayout>) -> Vec<(RangeMound, Rockbed)> {
    let Some(map) = map.filter(|m| enabled() && m.rockbed.is_some() && m.size[1] > 255) else {
        return Vec::new();
    };
    mounds(map).map(|(m, b)| (m.clone(), b)).collect()
}

pub(super) fn install(
    words: &mut [u32],
    size: [u32; 3],
    beds: &[(RangeMound, Rockbed)],
    cancel: &AtomicBool,
) {
    if words.is_empty() || size[1] <= 255 || beds.is_empty() {
        return;
    }
    let [nx, nz, step] = distant::grid(size);
    let stride = distant::column_words(size[1]);
    for (mound, bed) in beds {
        let cells = |i: usize, n: u32| {
            let lo = mound.min[i].max(0) as u32;
            let hi = mound.max[i].max(0) as u32;
            (lo / step).min(n)..hi.div_ceil(step).min(n)
        };
        for j in cells(2, nz) {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let z = (j * step + step / 2).min(size[2] - 1) as i32;
            for i in cells(0, nx) {
                let x = (i * step + step / 2).min(size[0] - 1) as i32;
                let k = (j * nx + i) as usize * stride;
                tag(&mut words[k..k + stride], mound, *bed, x, z);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rim_cap_grid_matches_live_columns_and_skips_unsupported_faces() {
        let size = [34, 320, 37];
        let mound = RangeMound { min: [3, 112, 1], max: [34, 217, 36] };
        let [nx, nz, step] = distant::grid(size);
        let stride = distant::column_words(size[1]);
        for massifs in [false, true] {
            let bed = Rockbed { seed: 73, massifs };
            let mut full = Vec::new();
            let mut live = Vec::new();
            for j in 0..nz {
                for i in 0..nx {
                    let x = (i * step + step / 2).min(size[0] - 1) as i32;
                    let z = (j * step + step / 2).min(size[2] - 1) as i32;
                    let h = mound.profiled_height(x, z, Some(bed)).unwrap_or(112) as usize;
                    let mut column = [0u16; 320];
                    column[..h].fill(6);
                    let mut words = distant::encode_presentation(&column);
                    full.extend_from_slice(&words);
                    tag(&mut words, &mound, bed, x, z);
                    live.extend_from_slice(&words);
                    for (bottom, top, code) in [(0, h - 1, 6), (1, h, 6), (0, h, 3)] {
                        column.fill(0);
                        column[bottom..top].fill(code);
                        let mut other = distant::encode_presentation(&column);
                        let unmarked = other;
                        tag(&mut other, &mound, bed, x, z);
                        assert_eq!(other, unmarked);
                    }
                }
            }
            assert_ne!(full, live);
            let cancel = AtomicBool::new(false);
            install(&mut full, size, &[(mound.clone(), bed)], &cancel);
            assert_eq!(full, live);
            assert!(full.chunks_exact(stride).any(|w| w[1] & distant::AUTHORED_SURFACE != 0));
        }
    }
}
