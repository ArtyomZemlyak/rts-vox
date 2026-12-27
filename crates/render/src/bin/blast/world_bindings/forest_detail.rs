//! Crown detail on the orthographic scattered-forest map.
//! Each tree crosses a stable screen-size threshold. Camera direction of travel
//! and entity insertion order never decide which trees get the larger mesh.
use super::{Vec3, range_landscape};
use render::world_props::instances::{PINE_LOD_MID_PX, PINE_LOD_NEAR_PX};

// Use the root, never the animated tips or the current LOD's boosted width.
// Spread the two transitions over individual trees within the old 15% band.
#[inline]
fn score(root: Vec3, width_px: f32) -> f32 {
    let seed = (root.x.floor() as u32).rotate_left(16) ^ root.z.floor() as u32;
    let rank = range_landscape::roll(seed, 0x7d24_8591);
    width_px * (0.92 + 0.16 * rank)
}

#[derive(Default)]
pub(super) struct Crowns {
    sizes: Vec<f32>,
    mid: f32,
    near: f32,
}

impl Crowns {
    #[inline]
    pub(super) fn record(&mut self, root: Vec3, pixels: f32) {
        self.sizes.push(score(root, pixels));
    }

    /// Pay for the cheapest silhouette first. Each promotion only costs the
    /// difference between two meshes. A saturated tier keeps the largest crowns,
    /// even if a streamed page happened to publish the smaller trees first.
    pub(super) fn resolve(&mut self, [near, mid, far]: [usize; 3], cap: usize) {
        let mut left = cap.saturating_sub(self.sizes.len() * far);
        self.mid = boundary(
            &mut self.sizes,
            PINE_LOD_MID_PX,
            mid.saturating_sub(far),
            &mut left,
        );
        self.near = if self.mid > PINE_LOD_MID_PX {
            f32::INFINITY
        } else {
            boundary(
                &mut self.sizes,
                PINE_LOD_NEAR_PX,
                near.saturating_sub(mid),
                &mut left,
            )
        };
        self.sizes.clear();
    }

    #[inline]
    pub(super) fn level(&self, root: Vec3, pixels: f32) -> usize {
        let width = score(root, pixels);
        if width > self.near {
            0
        } else if width > self.mid {
            1
        } else {
            2
        }
    }
}

fn boundary(sizes: &mut [f32], minimum: f32, price: usize, left: &mut usize) -> f32 {
    let demand = sizes.iter().filter(|&&w| w > minimum).count();
    let cost = demand * price;
    if cost <= *left {
        *left -= cost;
        return minimum;
    }
    let slots = *left / price;
    *left = 0;
    // The first excluded score. Equal scores stay together at the cheaper
    // level. The strict comparison in level() never exceeds the budget.
    let (_, first_out, _) = sizes.select_nth_unstable_by(slots, |a, b| b.total_cmp(a));
    *first_out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_per_root_thresholds_spread_both_handoffs() {
        let mut c = Crowns::default();
        c.resolve([420, 150, 28], 800_000);
        for (limit, high) in [(PINE_LOD_NEAR_PX, 0), (PINE_LOD_MID_PX, 1)] {
            let mut detailed = 0;
            for x in 0..256 {
                let root = Vec3::new(1990.5 + x as f32 * 28., 320., 8100.5);
                assert_eq!(c.level(root, limit * 0.90), high + 1);
                assert_eq!(c.level(root, limit * 1.10), high);
                let lod = c.level(root, limit);
                assert_eq!(c.level(root + Vec3::Y * 2., limit), lod);
                detailed += usize::from(lod == high);
            }
            assert!((85..170).contains(&detailed));
        }
    }

    #[test]
    fn streamed_pages_use_the_same_budget_in_any_order() {
        let mut c = Crowns::default();
        let trees = [12., 24., 41., 73., 105., 154.];
        let weights = [420, 150, 28];
        for (budget, expected) in [
            (168, [2, 2, 2, 2, 2, 2]),
            (412, [2, 2, 2, 2, 1, 1]),
            (778, [2, 1, 1, 1, 1, 1]),
            (1048, [2, 1, 1, 1, 1, 0]),
            (1588, [2, 1, 1, 0, 0, 0]),
        ] {
            for reverse in [true, false] {
                for j in 0..trees.len() {
                    let i = if reverse { trees.len() - 1 - j } else { j };
                    c.record(Vec3::X * i as f32, trees[i]);
                }
                c.resolve(weights, budget);
                let lods = std::array::from_fn(|i| c.level(Vec3::X * i as f32, trees[i]));
                assert_eq!(lods, expected);
                assert!(lods.map(|i| weights[i]).iter().sum::<usize>() <= budget);
                assert!(c.sizes.is_empty());
            }
        }
        for _ in 0..5 {
            c.record(Vec3::Y, 72.);
        }
        c.resolve(weights, 4 * 150 + 28);
        assert_eq!(c.level(Vec3::Y, 72.), 2);
    }
}
