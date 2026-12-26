//! Integer footprint of a circular prospecting scan. The strata sampler
//! stays bounded. Only blocks on the circumference need scanline counts.
#[derive(Clone, Copy)]
pub(super) struct Disc {
    pub center: [i32; 2],
    pub radius: i32,
}

impl Disc {
    // All bounds are non-empty half-open intervals in world cells. The
    // circle includes its rim. Return one probe inside the covered area
    // and its exact number of horizontal cells, not the bounding area.
    pub(super) fn probe(self, x0: u32, x1: u32, z0: u32, z1: u32) -> Option<(u32, u32, u64)> {
        let [cx, cz] = self.center.map(i64::from);
        let [lx, hx, lz, hz] = [x0, x1 - 1, z0, z1 - 1].map(i64::from);
        let r2 = i64::from(self.radius).unsigned_abs().pow(2);
        let near_x = cx.abs_diff(cx.clamp(lx, hx));
        let near_z = cz.abs_diff(cz.clamp(lz, hz));
        if near_x * near_x + near_z * near_z > r2 {
            return None;
        }
        let far_x = cx.abs_diff(lx).max(cx.abs_diff(hx));
        let far_z = cz.abs_diff(lz).max(cz.abs_diff(hz));
        if far_x * far_x + far_z * far_z <= r2 {
            return Some((
                (x0 + x1) / 2,
                (z0 + z1) / 2,
                u64::from(x1 - x0) * u64::from(z1 - z0),
            ));
        }

        // Every row between these limits intersects the block. The centre
        // of a cut block can fall outside the disc. Use the covered centroid
        // rounded to a valid row and clamped to that row's covered interval.
        let extent_z = (r2 - near_x * near_x).isqrt() as i64;
        let row = |iz: i64| {
            let width = (r2 - cz.abs_diff(iz).pow(2)).isqrt() as i64;
            ((cx - width).max(lx) as u64, (cx + width).min(hx) as u64)
        };
        let (mut area, mut mx, mut mz) = (0u64, 0u64, 0u64);
        for iz in lz.max(cz - extent_z)..=hz.min(cz + extent_z) {
            let (left, right) = row(iz);
            let count = right - left + 1;
            area += count;
            mx += count * (left + right) / 2;
            mz += count * iz as u64;
        }
        let sz = mz / area;
        let (left, right) = row(sz as i64);
        Some(((mx / area).clamp(left, right) as u32, sz as u32, area))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(d: Disc, width: u32, height: u32, step: u32) {
        let [cx, cz] = d.center.map(i64::from);
        let inside = |x: u32, z: u32| {
            cx.abs_diff(i64::from(x)).pow(2) + cz.abs_diff(i64::from(z)).pow(2)
                <= i64::from(d.radius).unsigned_abs().pow(2)
        };
        let mut area = 0;
        for z in (0..height).step_by(step as usize) {
            for x in (0..width).step_by(step as usize) {
                let x1 = width.min(x + step);
                let z1 = height.min(z + step);
                let expected = (z..z1)
                    .map(|row| (x..x1).filter(|&i| inside(i, row)).count() as u64)
                    .sum::<u64>();
                let probe = d.probe(x, x1, z, z1);
                assert_eq!(probe.map_or(0, |p| p.2), expected, "block at {x},{z}");
                if let Some((sx, sz, count)) = probe {
                    assert!(inside(sx, sz) && (x..x1).contains(&sx) && (z..z1).contains(&sz));
                    assert_eq!(probe, d.probe(x, x1, z, z1));
                    area += count;
                }
            }
        }
        assert_eq!(
            area,
            (0..height)
                .map(|z| (0..width).filter(|&x| inside(x, z)).count() as u64)
                .sum::<u64>()
        );
    }

    #[test]
    fn clipped_disc_matches_every_cell_even_for_partial_rows_and_a_singleton() {
        for center in [[0, 0], [1, 21], [16, 11], [33, 17], [-12, 7], [i32::MIN, 0]] {
            for radius in 0..=23 {
                for step in [2, 7, 8, 29] {
                    check(Disc { center, radius }, 33, 22, step);
                }
            }
        }
    }

    #[test]
    fn both_beacon_ranges_match_full_and_edge_clipped_footprints() {
        for radius in [640, 840] {
            for center in [[850, 850], [60, 990], [1660, 2]] {
                check(
                    Disc { center, radius },
                    1701,
                    1730,
                    (radius as u32 * 2 + 1).div_ceil(32),
                );
            }
        }
    }
}
