//! One set of bounds for the live inspector, click and region command.
use super::BlastRange;
use modding::range_economy::RangeMiningRegions;
use sim_core::blast::economy::mining_region::region_margin;

pub(crate) type Rect = ([i32; 2], [i32; 2]);

#[derive(Clone, Copy)]
pub(crate) struct Draft {
    pub size: [i32; 2],
    pub min: i32,
    pub max: i32,
}

impl Draft {
    pub fn from_sim(sim: &BlastRange) -> Self {
        let cfg = sim
            .mining()
            .map(|m| m.data().regions_config())
            .unwrap_or_else(RangeMiningRegions::fallback);
        let [x, _, z] = sim.size();
        Self {
            size: [x as i32, z as i32],
            min: cfg.min_side,
            max: cfg.max_side,
        }
    }

    pub fn valid(self, (lo, hi): Rect) -> bool {
        let margin = region_margin();
        (0..2).all(|i| {
            lo[i] >= margin
                && hi[i] <= self.size[i] - margin
                && (self.min..=self.max).contains(&hi[i].saturating_sub(lo[i]))
        })
    }

    pub fn centered(self, center: [i32; 2], preferred: i32) -> Rect {
        let margin = region_margin();
        let width = preferred.clamp(self.min, self.max);
        let side = self.size.map(|n| width.min(n - 2 * margin).max(0));
        let lo = [0, 1].map(|i| {
            center[i]
                .saturating_sub(side[i] / 2)
                .clamp(margin, (self.size[i] - margin - side[i]).max(margin))
        });
        (lo, [lo[0] + side[0], lo[1] + side[1]])
    }

    pub fn drag(self, anchor: [i32; 2], end: [i32; 2]) -> Rect {
        // A click including small pointer drift places the surveyed 12 m probe.
        if (0..2).all(|i| anchor[i].abs_diff(end[i]) < 16) {
            return self.centered(anchor, 120);
        }
        let margin = region_margin();
        let clip = |i: usize, v: i32| v.clamp(margin, self.size[i] - margin);
        let lo = [0, 1].map(|i| clip(i, anchor[i].min(end[i])));
        let hi = [0, 1].map(|i| clip(i, anchor[i].max(end[i])));
        (lo, hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_preview_and_command_share_shifts_on_small_maps_and_edges() {
        let m = region_margin();
        let bounds = Draft {
            size: [128, 512],
            min: 40,
            max: 2400,
        };
        for p in [[0, 0], [64, 199], [127, 511]] {
            let rect = bounds.drag(p, p);
            assert!(bounds.valid(rect));
            assert_eq!(rect, bounds.drag(p, [p[0] + 2, p[1] - 1]));
            assert_eq!(rect, bounds.centered(p, 120));
            let (lo, hi) = bounds.centered(p, 260);
            assert_eq!((lo[0], hi[0]), (m, 128 - m));
            assert!(hi[1] <= 512 - m && lo[1] >= m);
            assert_eq!(hi[1] - lo[1], 260);
        }
        let custom = Draft {
            size: [512, 512],
            min: 160,
            max: 201,
        };
        assert_eq!(custom.centered([50, 45], 120), ([m, m], [m + 160, m + 160]));
        assert_eq!(
            custom.centered([512, 512], 260),
            ([311 - m, 311 - m], [512 - m, 512 - m])
        );
        assert!(!custom.valid(custom.drag([0, 60], [511, 511])));
        assert_eq!(custom.drag([315, 418], [0, 20]), ([m, m], [315, 418]));
        assert_eq!(
            custom.centered([i32::MIN, i32::MAX], 160),
            ([m, 352 - m], [m + 160, 512 - m])
        );
        assert!(!custom.valid(([0, 0], [160, 160])));
        assert!(!custom.valid(([i32::MIN, 120], [i32::MAX, 360])));
    }
}
