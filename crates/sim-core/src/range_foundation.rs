//! Derived terrain and rigid load-bearing support for stationary buildings.
use super::*;

pub(super) fn tuning() -> &'static modding::foundation::Foundation {
    static T: std::sync::OnceLock<modding::foundation::Foundation> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        modding::foundation::Foundation::from_ron(include_str!(
            "../../../data/range-foundation.ron"
        ))
        .expect("foundation tuning")
    })
}

pub(super) fn blocks(layout: &RangeLayout) -> Vec<modding::range::RangeBlock> {
    recipe(layout, true).0
}

// Like the adjacent snapshot envelopes, the tag is only present if the
// corrected recipe actually changes terrain. No additional layout option.
pub(super) const TAG: u32 = u32::from_le_bytes(*b"FND1");

// A free-placement roster can grow without regenerating any ground.
// Freeze the first such *building*, since mobile slots contribute no blocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Source {
    pub fitted: bool,
    pub sole: bool,
    pub first_live: Option<usize>,
}

impl Source {
    const FITTED: u16 = 1 << 15;
    const SOLE: u16 = 1 << 14;
    const COUNT: u16 = Self::SOLE - 1;

    pub fn current(corrected: bool) -> Self {
        Self { fitted: corrected, sole: corrected, first_live: None }
    }

    pub fn encode(self, slots: usize) -> Option<u16> {
        const _: () = assert!(modding::range::MAX_RANGE_UNITS <= Source::COUNT as usize);
        let n = self.first_live.unwrap_or(slots);
        let mut word = n as u16;
        if self.fitted { word |= Self::FITTED; }
        if self.sole { word |= Self::SOLE; }
        (self.fitted || self.sole || self.first_live.is_some()).then_some(word)
    }

    pub fn decode(word: Option<u16>, map: &RangeLayout) -> Option<Self> {
        let Some(word) = word else { return Some(Self::default()) };
        let fitted = word & Self::FITTED != 0;
        let sole = word & Self::SOLE != 0;
        let n = usize::from(word & Self::COUNT);
        let tail = map.units.get(n..)?;
        // Fast reject before world allocation. Preparation also verifies
        // the actual geometry, including the minimum support count.
        if sole && (!map.root_piles || !(0..n).any(|i| {
            rooted(map, i) && map.units[i].at[1] >= 2 && map.unit_body(i).is_some()
                && !map.rail_trains.iter().any(|r| r.mounts.iter().any(|m| m.unit_index == i))
        })) {
            return None;
        }
        if tail.is_empty() {
            return (fitted || sole).then_some(Self { fitted, sole, first_live: None });
        }
        // Only plain, explicitly oriented sandbox actors can join the
        // layout live. Production and rolling stock have their own codecs.
        if !tail[0].kind.emplacement()
            || map.unit_yaws.len() != map.units.len()
            || map.economy.as_ref().is_some_and(|e| e.production.is_some())
            || tail.iter().enumerate().any(|(i, u)| {
                u.kind.rail_car() || u.weapon.is_some() || map.unit_body(n + i).is_some()
            })
            || map.rail_trains.iter().any(|r| r.mounts.iter().any(|m| m.unit_index >= n))
        {
            return None;
        }
        Some(Self { fitted, sole, first_live: Some(n) })
    }
}

// Load is transferred by the first few contiguous cells of the *original*
// foot, never by a new set of points chosen after a hit. No per-tick scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    pub xz: [i32; 2],
    pub cell: [usize; 2],
    pub layers: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct RootGrid {
    pub y: i32,
    pub anchors: Vec<Anchor>,
}
pub(super) type RootGrids = std::collections::BTreeMap<usize, std::sync::Arc<RootGrid>>;

impl Anchor {
    pub fn attached(&self, y: i32, body: &UnitBody, frame: &crate::damage::Frame) -> bool {
        let [x, z] = self.cell;
        // A slipped or rotated building cannot latch onto the neighbour's
        // concrete or swap a severed root for the opposite side of its foot.
        local_in(body, [self.xz[0], y, self.xz[1]], frame) == Some([x, 0, z])
            && self.layers <= usize::from(body.vol.ny)
            && (0..self.layers).all(|v| body.vol.get(x, v, z))
    }
}

fn rooted(layout: &RangeLayout, i: usize) -> bool {
    let u = &layout.units[i];
    layout.rooted_colony && u.kind == RangeUnitKind::Base
        && layout.colony.is_some_and(|s| s.allied == u.allied)
}

// Select in model space before yaw, so translated, rotated and aliased
// instances inherit the same tissue. Prefer deep columns away from free
// edges. Start centrally, then cover the widest remaining gaps.
fn foot(body: &UnitBody) -> Vec<([usize; 2], usize)> {
    let v = &body.vol;
    let [nx, ny, nz] = [v.nx, v.ny, v.nz].map(usize::from);
    let depth = ny.min(3);
    let mut cells = Vec::new();
    let mut protected = 0;
    for z in 0..nz {
        for x in 0..nx {
            let layers = (0..depth).take_while(|&y| v.get(x, y, z)).count();
            if layers == 0 { continue; }
            let inner = x > 0 && x + 1 < nx && z > 0 && z + 1 < nz
                && v.get(x-1, 0, z) && v.get(x+1, 0, z)
                && v.get(x, 0, z-1) && v.get(x, 0, z+1);
            let strong = inner && layers == depth;
            protected += usize::from(strong);
            cells.push(([x, z], layers, strong, usize::MAX));
        }
    }
    if protected >= 9 {
        cells.retain(|c| c.2);
    }
    if cells.len() < tuning().supports { return Vec::new(); }
    let n = cells.len();
    let sx = cells.iter().map(|c| c.0[0]).sum::<usize>();
    let sz = cells.iter().map(|c| c.0[1]).sum::<usize>();
    let mut out = Vec::new();
    for _ in 0..n.min(9) {
        let i = cells.iter().enumerate().max_by_key(|(_, (p, h, _, gap))| {
            // Centre breaks equal gaps. Studio axes are at most 128.
            let centre = ((p[0] * n).abs_diff(sx) as u64).pow(2)
                       + ((p[1] * n).abs_diff(sz) as u64).pow(2);
            (*h, *gap, std::cmp::Reverse(centre), std::cmp::Reverse(*p))
        }).unwrap().0;
        let (p, layers, _, _) = cells.swap_remove(i);
        out.push((p, layers));
        for (q, _, _, gap) in &mut cells {
            *gap = (*gap).min(q[0].abs_diff(p[0]).pow(2) + q[1].abs_diff(p[1]).pow(2));
        }
    }
    out
}

// Project centres through the damage frame. For a 100 mm body of odd
// width a centre is on a world-cell boundary; round to the side whose
// *world cell centre* actually hits this column, even after a half turn.
fn root_grid(
    b: &UnitBody,
    foot: &[([usize; 2], usize)],
    at: [i32; 3],
    yaw: u8,
) -> Option<RootGrid> {
    if foot.is_empty() { return None; }
    let [x, y, z] = at.map(Fx::from_int);
    let frame = crate::damage::Frame::new(
        b, phys::V3::new(x, y, z), i32::from(yaw) * fx::angle::QUARTER, phys::V3::UP,
    );
    let mut anchors = Vec::with_capacity(foot.len());
    for &(cell, layers) in foot {
        let [i, j] = cell;
        let pos = frame.world([i, 0, j].map(|k| Fx::from_ratio(2 * k as i32 + 1, 2)));
        let [u, w] = [pos.x, pos.z].map(|a| (a.raw() >> 32) as i32);
        let xz = [[u, w], [u-1, w], [u, w-1], [u-1, w-1]].into_iter().find(|&[a, c]| {
            local_in(b, [a, at[1], c], &frame) == Some([i, 0, j])
        })?;
        anchors.push(Anchor { xz, cell, layers });
    }
    Some(RootGrid { y: at[1], anchors })
}

pub(super) fn recipe(
    layout: &RangeLayout,
    fit_slabs: bool,
) -> (Vec<modding::range::RangeBlock>, bool, RootGrids) {
    recipe_for(layout, Source::current(fit_slabs))
}

pub(super) fn recipe_for(
    layout: &RangeLayout,
    source: Source,
) -> (Vec<modding::range::RangeBlock>, bool, RootGrids) {
    let fit_slabs = source.fitted;
    let t = tuning();
    let mut out = Vec::new();
    let mut changed = false;
    let mut collar_conflict = false;
    let mut grids = RootGrids::new();
    let mut soles = std::collections::BTreeMap::new();
    for (kind, at, index, rooted) in layout
        .units
        .iter()
        .take(source.first_live.unwrap_or(layout.units.len()))
        .enumerate()
        .filter(|&(idx, _)| {
            !layout
                .rail_trains
                .iter()
                .any(|tr| tr.mounts.iter().any(|m| m.unit_index == idx))
        })
        .map(|(i, u)| (u.kind, u.at, Some(i), rooted(layout, i)))
        .chain((!layout.battle).then_some((layout.gun_kind, layout.gun, None, false)))
        .filter(|(kind, _, _, _)| kind.emplacement())
    {
        let unit = RangeUnit::of_kind(kind, at);
        let mut shape = unit.motion.probe_shape(&unit.body);
        let stock = std::array::from_fn::<_, 2, _>(|a| shape.half[a].max(shape.support[a]));
        if let Some(i) = index {
            // The support grid follows the actual authored body. Avoid
            // constructing or decoding a second copy of its voxel volume.
            if let Some(def) = layout.unit_body(i) {
                let mm = i32::from(def.cell_mm.unwrap_or(voxel::unit::BODY_MM));
                shape.half = [def.size[0], def.size[2]]
                    .map(|n| i32::from(n) * mm / voxel::unit::WORLD_MM as i32 / 2);
            }
        }
        let mut span = std::array::from_fn::<_, 2, _>(|a| shape.half[a].max(shape.support[a]));
        if index.is_some_and(|i| layout.unit_yaw(i) % 2 != 0) {
            span.swap(0, 1);
        }
        if !rooted {
            // Preserve the original slab and its damage wherever all nine
            // bearings already fit. Legacy saves always used that slab.
            if fit_slabs && (0..2).any(|a| span[a] > stock[a] + t.margin) {
                changed = true;
            } else {
                span = stock;
            }
        }
        let half = span.map(|r| r + t.margin);
        let mut slab = modding::range::RangeBlock {
            min: [at[0] - half[0], (at[1] - t.depth).max(0), at[2] - half[1]],
            max: [at[0] + half[0] + 1, at[1], at[2] + half[1] + 1],
            material: t.material,
        };
        if rooted && layout.root_piles && slab.max[1] - slab.min[1] >= 2 {
            let start = out.len();
            // The stock metallic base has clearance at y=0. Keep its
            // conventional mounting, as for old saves and tiny footprints.
            let grid = index.filter(|_| source.sole).and_then(|i| {
                let def = layout.unit_body(i)?;
                let owner = layout.unit_body_owner(i);
                let (body, cells) = soles.entry(owner).or_insert_with(|| {
                    let body = RangeUnit::authored_body(kind, def).ok()?;
                    let cells = foot(&body);
                    Some((body, cells))
                }).as_ref()?;
                let grid = root_grid(body, cells, at, layout.unit_yaw(i))?;
                grids.insert(i, std::sync::Arc::new(grid));
                Some(i)
            });
            mineral_roots(&mut out, &slab, at, span, grid.map(|i| grids[&i].as_ref()));
            // Non-overlapping hulls can still share ground. A later mineral
            // collar must not replace part of an earlier concrete support.
            if fit_slabs && !collar_conflict {
                let (previous, pile) = out.split_at(start);
                collar_conflict = previous.iter().any(|a| {
                    a.material == t.material && pile.iter().any(|b| {
                        b.material != t.material && (0..3).all(|k| {
                            a.min[k] < b.max[k] && b.min[k] < a.max[k]
                        })
                    })
                });
            }
            continue;
        }
        if rooted && slab.max[1] - slab.min[1] >= 2 {
            // Leave the original topsoil above the buried slab. Only the
            // nine real bearings used by hold_foundation reach the surface.
            // Each can be dug out independently, like the slab beneath it.
            slab.max[1] -= 1;
            for x in [at[0] - span[0], at[0], at[0] + span[0]] {
                for z in [at[2] - span[1], at[2], at[2] + span[1]] {
                    out.push(modding::range::RangeBlock {
                        min: [x, at[1] - 1, z],
                        max: [x + 1, at[1], z + 1],
                        material: t.material,
                    });
                }
            }
        }
        out.push(slab);
    }
    if collar_conflict {
        // Last writer wins in both terrain generators. Only intersections
        // change material. Preserve relative order within each material.
        out.sort_by_key(|b| b.material == t.material);
    }
    (out, changed || collar_conflict, grids)
}

// Keep the nine load paths used by hold_foundation, including their exact
// fracture cost. Mineral concretions taper below soil and surround a single
// dense column. The ground, ore, voids and water between them stay untouched.
// The very last block owns the column in both scalar and span generators.
fn mineral_roots(
    out: &mut Vec<modding::range::RangeBlock>,
    slab: &modding::range::RangeBlock,
    [cx, y, cz]: [i32; 3],
    [rx, rz]: [i32; 2],
    grid: Option<&RootGrid>,
) {
    use modding::range::{strata::MAT_BEDROCK, RangeBlock};
    let mut width = rx.min(rz).div_euclid(4).min(6);
    let mut points = Vec::with_capacity(9);
    if let Some(grid) = grid {
        for (i, a) in grid.anchors.iter().enumerate() {
            let [x, z] = a.xz;
            for b in &grid.anchors[..i] {
                let gap = (x - b.xz[0]).abs().max((z - b.xz[1]).abs());
                width = width.min((gap - 1) / 2);
            }
            points.push((x, z, if i == 0 { 2 } else { 1 }));
        }
    } else {
        for x in [cx - rx, cx, cx + rx] {
            for z in [cz - rz, cz, cz + rz] {
                points.push((x, z, (x == cx) as i32 + (z == cz) as i32));
            }
        }
    }
    for &(x, z, inner) in &points {
        let r = (width - 2 + inner).max(0);
        // Two nested spans leave a narrow toe and overburden; never
        // extend a collar outside the previous footing footprint.
        let collar = |a: i32, b: i32, above: i32| RangeBlock {
            min: [(x - a).max(slab.min[0]), slab.min[1], (z - b).max(slab.min[2])],
            max: [(x + a + 1).min(slab.max[0]), y - above, (z + b + 1).min(slab.max[2])],
            material: MAT_BEDROCK,
        };
        if r > 0 {
            out.push(collar(r, r / 2, 1));
            if y - slab.min[1] > 2 {
                out.push(collar(r / 2, r, 2));
            }
        }
    }
    // Emit all bearings after the collars, even on small custom bodies
    // where adjacent supports may coincide.
    for (x, z, _) in points {
        out.push(RangeBlock {
            min: [x, slab.min[1], z],
            max: [x + 1, y, z + 1],
            material: slab.material,
        });
    }
}

#[cfg(test)]
#[test]
fn rooted_sole_odd_centres_follow_damage_cells_and_small_feet_fall_back() {
    use voxel::unit::Part;
    for mm in [100, 200] {
        let mut b = UnitBody::new_scaled(9, 4, 7, 1, mm);
        for x in 1..5 {
            b.set(x, 0, 2, Part::Armour);
        }
        assert!(foot(&b).is_empty());
        for x in 1..=5 {
            for z in 1..=4 {
                for y in 0..4 {
                    b.set(x, y, z, Part::Armour);
                }
            }
        }
        let cells = foot(&b);
        assert_eq!(cells.len(), 9);
        for yaw in 0..4 {
            let grid = root_grid(&b, &cells, [200, 16, 240], yaw).unwrap();
            let frame = crate::damage::Frame::new(
                &b, phys::V3::new(Fx::from_int(200), Fx::from_int(16), Fx::from_int(240)),
                i32::from(yaw) * fx::angle::QUARTER, phys::V3::UP,
            );
            let a = grid.anchors.iter().min_by_key(|a| a.cell[0]).unwrap();
            let mut damaged = b.clone();
            assert!(damaged.remove(a.cell[0], 0, a.cell[1]));
            for p in &grid.anchors {
                assert!(p.attached(16, &b, &frame));
                assert_eq!(p.attached(16, &damaged, &frame), p != a);
            }
        }
    }
}
