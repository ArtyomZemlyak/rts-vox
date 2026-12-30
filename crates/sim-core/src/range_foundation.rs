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
    pub first_live: Option<usize>,
}

impl Source {
    const FITTED: u16 = 1 << 15;

    pub fn encode(self, slots: usize) -> Option<u16> {
        const _: () = assert!(modding::range::MAX_RANGE_UNITS < (1 << 15));
        let n = self.first_live.unwrap_or(slots);
        (self.fitted || self.first_live.is_some())
            .then_some(n as u16 | if self.fitted { Self::FITTED } else { 0 })
    }

    pub fn decode(word: Option<u16>, map: &RangeLayout) -> Option<Self> {
        let Some(word) = word else { return Some(Self::default()) };
        let fitted = word & Self::FITTED != 0;
        let n = usize::from(word & !Self::FITTED);
        let tail = map.units.get(n..)?;
        if tail.is_empty() {
            return fitted.then_some(Self { fitted, first_live: None });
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
        Some(Self { fitted, first_live: Some(n) })
    }
}

pub(super) fn recipe(
    layout: &RangeLayout,
    fit_slabs: bool,
) -> (Vec<modding::range::RangeBlock>, bool) {
    recipe_for(layout, Source { fitted: fit_slabs, first_live: None })
}

pub(super) fn recipe_for(
    layout: &RangeLayout,
    source: Source,
) -> (Vec<modding::range::RangeBlock>, bool) {
    let fit_slabs = source.fitted;
    let t = tuning();
    let mut out = Vec::new();
    let mut changed = false;
    let mut collar_conflict = false;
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
        .map(|(i, u)| {
            let rooted = layout.rooted_colony
                && u.kind == RangeUnitKind::Base
                && layout.colony.is_some_and(|s| s.allied == u.allied);
            (u.kind, u.at, Some(i), rooted)
        })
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
            mineral_roots(&mut out, &slab, at, span);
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
    (out, changed || collar_conflict)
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
) {
    use modding::range::{strata::MAT_BEDROCK, RangeBlock};
    let width = rx.min(rz).div_euclid(4).min(6);
    for x in [cx - rx, cx, cx + rx] {
        for z in [cz - rz, cz, cz + rz] {
            let inner = (x == cx) as i32 + (z == cz) as i32;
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
    }
    // Emit all bearings after the collars, even on small custom bodies
    // where adjacent supports may coincide.
    for x in [cx - rx, cx, cx + rx] {
        for z in [cz - rz, cz, cz + rz] {
            out.push(RangeBlock {
                min: [x, slab.min[1], z],
                max: [x + 1, y, z + 1],
                material: slab.material,
            });
        }
    }
}
