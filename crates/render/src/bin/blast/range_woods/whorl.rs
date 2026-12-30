//! Reproject the dense middle of the actual tree onto the four existing
//! upper branches. A rooted vertical image alone has no overhead silhouette.
use super::{pines, Vec2};
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(super) struct Whorl {
    pub peak: Vec2,
    pub radius: f32,
    lift: f32,
    pub height: f32,
    uv_origin: Vec2,
    uv_scale: f32,
    reach_scale: f32,
}

impl Whorl {
    pub(super) fn tip(self, t: f32, reach: f32, u: f32, v: f32) -> (f32, f32, Vec2) {
        let uv = self.uv_origin + Vec2::new(u * self.uv_scale, v);
        (t + self.lift, 1. + (reach - 1.) * self.reach_scale, uv)
    }
}

#[derive(Clone, Copy)]
struct Band {
    top: f32,
    centre: f32,
    bottom: f32,
}

// Once per atlas, 32 by 56 samples per chart. Omit the buried bole.
// Use the quartiles of covered area so a long isolated leader or a few
// asymmetric branches cannot drag the entire upper layer off the foliage.
fn band(mut covered: impl FnMut(usize, usize) -> bool) -> Option<Band> {
    let mut rows = [(0usize, 0usize); 56];
    let mut total = 0;
    for (j, (count, sum)) in rows.iter_mut().enumerate() {
        for i in 0..32 {
            if covered(8 * i + 4, 8 * j + 4) {
                *count += 1;
                *sum += i;
            }
        }
        total += *count;
    }
    // A Studio atlas can have a single thin strip of coverage. Reuse the
    // original whorl in that case instead of stretching one narrow line.
    if total < 16 {
        return None;
    }
    let at = |mut rank: usize| {
        rows.iter().enumerate().find_map(|(j, &(count, sum))| {
            if rank < count {
                Some(((j as f32 + 0.5) / 64., (sum as f32 / count as f32 + 0.5) / 32.))
            } else {
                rank -= count;
                None
            }
        })
    };
    let (top, centre) = at(total / 4)?;
    let (bottom, _) = at(3 * total / 4)?;
    (bottom - top >= 0.125).then_some(Band { top, centre, bottom })
}

fn fit(pivot: f32, band: Option<Band>, scattered: bool) -> Whorl {
    let mut w = Whorl {
        peak: Vec2::new(pivot, 0.175),
        radius: 0.427,
        lift: 0.,
        height: 0.74,
        uv_origin: Vec2::new(pivot, 0.),
        uv_scale: 1.,
        reach_scale: 1.,
    };
    if let Some(Band { top, centre, bottom }) = band {
        // One UV footprint per chart across a mixed page, independent of
        // the tree, camera and wind. Keep the four joins continuous.
        let mid = 0.5 * (top + bottom);
        let open = ((0.51 - mid) / 0.12).clamp(0., 1.);
        // A dense skirt needs more negative space in the upper fan.
        w.peak = Vec2::new(0.25 + 0.5 * centre, top - 0.12 * (1. - open));
        w.uv_origin = Vec2::new(0.5, bottom - 0.72);
        w.uv_scale = 1.08 - 0.28 * open;
        if scattered {
            // Open boles carry wide, high crowns. A long fir skirt keeps
            // a steeper and narrower upper layer. Constrain the longest
            // branch to 0.64 times the live crown width. Planted and stock
            // crowns retain their original physical-space dimensions.
            w.radius = 0.52 + 0.07 * open;
            w.lift = (0.535 - mid).clamp(0.06, 0.18);
            // Move the apex with the ring. This limits the side profile
            // while retaining positive slopes over all four triangles.
            w.height = 0.51 + w.lift;
            w.reach_scale = 0.46;
        }
    }
    w
}

pub(super) fn for_chart(tile: usize, pivot: f32, scattered: bool) -> Whorl {
    static BANDS: OnceLock<[Option<Band>; 8]> = OnceLock::new();
    let bands = BANDS.get_or_init(|| {
        let atlas = pines();
        std::array::from_fn(|k| {
            band(|x, y| {
                let pixel = (k / 4 * 512 + y) * 1024 + k % 4 * 256 + x;
                atlas[pixel * 4 + 3] >= 108
            })
        })
    });
    fit(pivot, bands[tile], scattered)
}

#[cfg(test)]
#[path = "whorl_tests.rs"]
mod tests;
