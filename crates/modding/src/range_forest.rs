//! Integer planting pattern shared by voxel generation, surveys and both
//! forest renderers. Trees keep their (cx, cz) key even when their crowns
//! cross cell, page or chunk boundaries.
use super::{RangeForest, RangeLayout};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreeSite {
    pub x: u32,
    pub z: u32,
    pub seed: u32,
    pub height: u32,
}

fn mix(mut x: u32) -> u32 {
    x = (x ^ (x >> 16)).wrapping_mul(0x7feb_352d);
    x = (x ^ (x >> 15)).wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

impl TreeSite {
    /// The largest actual crown has dx² + dz² < 81. A candidate can
    /// therefore affect columns up to eight decimetres away on either axis.
    pub const REACH: u32 = 8;

    #[inline]
    pub fn covers(x: u32, z: u32, tx: u32, tz: u32) -> bool {
        let (dx, dz) = (x.abs_diff(tx), z.abs_diff(tz));
        dx <= Self::REACH && dz <= Self::REACH && dx * dx + dz * dz < 81
    }

    /// Find a column's owner, considering at most four cells. A square
    /// approximation can assign a diagonal overlap to the wrong tree.
    #[inline]
    pub fn covering<T>(
        x: u32,
        z: u32,
        mut lookup: impl FnMut(u32, u32) -> Option<(u32, u32, T)>,
    ) -> Option<T> {
        for cz in z.saturating_sub(Self::REACH) / 28..=z.saturating_add(Self::REACH) / 28 {
            for cx in x.saturating_sub(Self::REACH) / 28..=x.saturating_add(Self::REACH) / 28 {
                if let Some((tx, tz, value)) = lookup(cx, cz) {
                    if Self::covers(x, z, tx, tz) {
                        return Some(value);
                    }
                }
            }
        }
        None
    }

    fn position(cx: u32, cz: u32, scattered: bool) -> (u32, u32, u32) {
        let seed = cx.wrapping_mul(73_856_093) ^ cz.wrapping_mul(19_349_663);
        let (ox, oz) = if scattered {
            (mix(seed ^ 0x2ccc_6f21) % 28, mix(seed ^ 0x5d23_d40b) % 28)
        } else {
            (8 + seed % 11, 8 + (seed >> 7) % 11)
        };
        (cx * 28 + ox, cz * 28 + oz, seed)
    }

    fn height(map: Option<&RangeLayout>, x: u32, z: u32, seed: u32) -> Option<u32> {
        if let Some(layout) = map {
            if layout.scattered_forest
                && (x < Self::REACH
                    || z < Self::REACH
                    || x + Self::REACH >= layout.size[0]
                    || z + Self::REACH >= layout.size[2])
            {
                return None;
            }
            if let Some(regions) = &layout.forest_regions {
                return RangeForest::height_at(regions, x as i32, z as i32, seed);
            }
        }
        (!seed.is_multiple_of(5)).then(|| 19 + (seed >> 13) % 18)
    }

    /// One candidate per 2.8 m habitat cell. On opt-in maps compare its
    /// priority against eligible *raw* neighbours, before road/cut exclusions.
    /// This one-hop rule gives the same answer for streaming and a cold
    /// voxel query. Two cells apart the nearest roots are already 29 dm
    /// apart. At 18 dm separation even the two largest crowns are disjoint.
    pub fn in_cell(map: Option<&RangeLayout>, cx: u32, cz: u32) -> Option<Self> {
        if cx >= i32::MAX as u32 / 28 || cz >= i32::MAX as u32 / 28 {
            return None;
        }
        let scattered = map.is_some_and(|m| m.scattered_forest);
        let (x, z, seed) = Self::position(cx, cz, scattered);
        let height = Self::height(map, x, z, seed)?;
        if scattered {
            let priority = (mix(seed ^ 0x6acd_384b), cz, cx);
            for j in cz.saturating_sub(1)..=cz + 1 {
                for i in cx.saturating_sub(1)..=cx + 1 {
                    if i == cx && j == cz {
                        continue;
                    }
                    let (u, v, other) = Self::position(i, j, true);
                    if x.abs_diff(u).pow(2) + z.abs_diff(v).pow(2) < 18 * 18
                        && (mix(other ^ 0x6acd_384b), j, i) > priority
                        && Self::height(map, u, v, other).is_some()
                    {
                        return None;
                    }
                }
            }
        }
        Some(Self { x, z, seed, height })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn scene() -> RangeLayout {
        let mut map = crate::map_studio::plain(1024, 80).unwrap();
        map.scattered_forest = true;
        map.forest_regions = Some(vec![RangeForest {
            min: [0; 2],
            max: [1024; 2],
            density: 100,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: Some([27, 60]),
        }]);
        map
    }

    #[test]
    fn scattered_forest_is_opt_in_and_roundtrips_with_its_seed() {
        let mut map = scene();
        let data = map.to_ron().unwrap();
        let decoded = RangeLayout::from_ron(&data).unwrap();
        assert_eq!(map, decoded);
        assert!(decoded.scattered_forest);
        for (i, j, x, z, seed) in [
            (0, 0, 15, 12, 0),
            (1, 4, 46, 137, 16_512_545),
            (27, 38, 775, 1084, 1_560_826_453),
            (190, 98, 5342, 2765, 896_524_760),
            (290, 340, 8138, 9540, 1_954_611_830),
            (316, 336, 8865, 9428, 3_968_955_004),
            (357, 357, 9997, 10021, 3_090_143_242),
        ] {
            assert_eq!(TreeSite::position(i, j, true), (x, z, seed));
            assert_eq!(
                TreeSite::position(i, j, false),
                (28 * i + 8 + seed % 11, 28 * j + 8 + (seed >> 7) % 11, seed)
            );
        }
        map.scattered_forest = false;
        let old = map.to_ron().unwrap();
        assert!(!old.contains("scattered_forest"));
        assert!(!RangeLayout::from_ron(&old).unwrap().scattered_forest);
        assert!(TreeSite::in_cell(Some(&decoded), u32::MAX, 0).is_none());
    }

    #[test]
    fn scattered_crowns_do_not_overlap_and_are_found_across_seams() {
        let map = scene();
        let root = |i, j| TreeSite::in_cell(Some(&map), i, j);
        let mut live = BTreeMap::new();
        let mut crossings = 0;
        for j in 0..37 {
            for i in 0..37 {
                let Some(t) = root(i, j) else {
                    continue;
                };
                assert_eq!((t.x / 28, t.z / 28), (i, j));
                for z in t.z - 8..=t.z + 8 {
                    for x in t.x - 8..=t.x + 8 {
                        assert!(x < map.size[0] && z < map.size[2]);
                        if !TreeSite::covers(x, z, t.x, t.z) {
                            continue;
                        }
                        assert_eq!(live.insert((x, z), (i, j)), None);
                        if x / 28 != i || z / 28 != j {
                            crossings += 1;
                        }
                    }
                }
            }
        }
        assert!(crossings > 10000);
        for (&(x, z), key) in &live {
            let got = TreeSite::covering(x, z, |a, b| root(a, b).map(|p| (p.x, p.z, (a, b))));
            assert_eq!(got.as_ref(), Some(key));
        }
        // Diagonal squares can overlap without their discs touching.
        assert!(!TreeSite::covers(34, 34, 41, 41));
        assert!(TreeSite::covers(34, 34, 28, 28));
    }
}
