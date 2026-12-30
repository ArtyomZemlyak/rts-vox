//! Static broad phase for authored range geometry. Candidate order is the
//! original data order, so overlapping solids and air cutouts keep last-writer semantics.
use super::ROAD_GRADE_SHOULDER;
use modding::range::RangeLayout;
pub(super) const TILE: usize = 128;
#[derive(Clone, Default)]
pub(super) struct Bin {
    pub foundations: Vec<usize>,
    pub blocks: Vec<usize>,
    pub zones: Vec<usize>,
    pub ramps: Vec<usize>,
    pub mounds: Vec<usize>,
    pub canyons: Vec<usize>,
    pub necks: Vec<usize>,
    pub canyon_ramps: Vec<usize>,
    pub peaks: Vec<usize>,
    pub ridges: Vec<usize>,
    /// Road and segment indices, both in authored order. A nearby segment
    /// must not bring the rest of a kilometre-long road into every query.
    pub roads: Vec<(usize, usize)>,
}
pub(super) struct Index {
    pub foundations: Vec<modding::range::RangeBlock>,
    pub fitted_slabs: bool,
    pub root_grids: super::foundation::RootGrids,
    nx: usize,
    bins: Vec<Bin>,
    empty: Bin,
}
impl Index {
    pub fn new(layout: Option<&RangeLayout>, source: super::foundation::Source) -> Self {
        let size = layout.map_or(modding::range::stock_size(), |r| r.size);
        let nx = (size[0] as usize).div_ceil(TILE);
        let nz = (size[2] as usize).div_ceil(TILE);
        let (foundations, fitted_slabs, root_grids) = layout
            .map(|map| super::foundation::recipe_for(map, source))
            .unwrap_or_default();
        let mut out = Self {
            foundations,
            fitted_slabs,
            root_grids,
            nx,
            bins: vec![Bin::default(); nx * nz],
            empty: Bin::default(),
        };
        for i in 0..out.foundations.len() {
            let f = &out.foundations[i];
            out.insert([f.min[0], f.min[2]], [f.max[0], f.max[2]], |bin| {
                bin.foundations.push(i)
            });
        }
        if let Some(r) = layout {
            for (i, b) in r.blocks.iter().enumerate() {
                out.insert([b.min[0], b.min[2]], [b.max[0], b.max[2]], |bin| {
                    bin.blocks.push(i)
                });
            }
            for (i, m) in r.mounds.iter().enumerate() {
                out.insert([m.min[0], m.min[2]], [m.max[0], m.max[2]], |bin| {
                    bin.mounds.push(i)
                });
            }
            for (i, c) in r.canyons.iter().enumerate() {
                let (lo, hi) = c.bounds();
                out.insert(lo, hi, |bin| bin.canyons.push(i));
            }
            for (i, n) in r.necks.iter().enumerate() {
                let (lo, hi) = n.bounds();
                out.insert(lo, hi, |bin| bin.necks.push(i));
            }
            for (i, ramp) in r.canyon_ramps.iter().enumerate() {
                let (lo, hi) = ramp.bounds();
                out.insert(lo, hi, |bin| bin.canyon_ramps.push(i));
            }
            for (i, p) in r.peaks.iter().enumerate() {
                let (lo, hi) = p.bounds();
                out.insert(lo, hi, |bin| bin.peaks.push(i));
            }
            for (i, ridge) in r.ridges.iter().enumerate() {
                let (lo, hi) = ridge.bounds();
                out.insert(lo, hi, |bin| bin.ridges.push(i));
            }
            for (i, z) in r.zones.iter().enumerate() {
                out.insert(z.min, z.max, |bin| bin.zones.push(i));
            }
            for (i, road) in r.roads.iter().enumerate() {
                for (segment_id, segment) in road.points.windows(2).enumerate() {
                    let pad = road.width / 2 + ROAD_GRADE_SHOULDER;
                    let lo = [
                        segment[0][0].min(segment[1][0]) - pad,
                        segment[0][1].min(segment[1][1]) - pad,
                    ];
                    let hi = [
                        segment[0][0].max(segment[1][0]) + pad + 1,
                        segment[0][1].max(segment[1][1]) + pad + 1,
                    ];
                    out.insert(lo, hi, |bin| bin.roads.push((i, segment_id)));
                }
            }
            if let Some(c) = &r.course {
                for (i, b) in c.ramps.iter().enumerate() {
                    out.insert([b.min[0], b.min[2]], [b.max[0], b.max[2]], |bin| {
                        bin.ramps.push(i)
                    });
                }
            }
        }
        out
    }
    fn insert(&mut self, lo: [i32; 2], hi: [i32; 2], mut put: impl FnMut(&mut Bin)) {
        // Layout validation precedes construction. Clamp defensively for reference tests.
        for z in lo[1].max(0) as usize / TILE..=(hi[1] - 1).max(0) as usize / TILE {
            for x in lo[0].max(0) as usize / TILE..=(hi[0] - 1).max(0) as usize / TILE {
                if x < self.nx {
                    if let Some(bin) = self.bins.get_mut(z * self.nx + x) {
                        put(bin);
                    }
                }
            }
        }
    }
    pub fn at(&self, x: u32, z: u32) -> &Bin {
        let x = x as usize / TILE;
        if x >= self.nx {
            return &self.empty;
        }
        self.bins
            .get(z as usize / TILE * self.nx + x)
            .unwrap_or(&self.empty)
    }
}
