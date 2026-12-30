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
    let t = tuning();
    let mut out = Vec::new();
    for (kind, at, rooted) in layout
        .units
        .iter()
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
            (u.kind, u.at, rooted.then_some(i))
        })
        .chain((!layout.battle).then_some((layout.gun_kind, layout.gun, None)))
        .filter(|(kind, _, _)| kind.emplacement())
    {
        let unit = RangeUnit::of_kind(kind, at);
        let mut shape = unit.motion.probe_shape(&unit.body);
        if let Some(i) = rooted {
            // The support grid follows the actual authored body. Avoid
            // constructing or decoding a second copy of its voxel volume.
            if let Some(def) = layout.unit_body(i) {
                let mm = i32::from(def.cell_mm.unwrap_or(voxel::unit::BODY_MM));
                shape.half = [def.size[0], def.size[2]]
                    .map(|n| i32::from(n) * mm / voxel::unit::WORLD_MM as i32 / 2);
            }
        }
        let mut span = std::array::from_fn::<_, 2, _>(|a| shape.half[a].max(shape.support[a]));
        if rooted.is_some_and(|i| layout.unit_yaw(i) % 2 != 0) {
            span.swap(0, 1);
        }
        let half = span.map(|r| r + t.margin);
        let mut slab = modding::range::RangeBlock {
            min: [at[0] - half[0], (at[1] - t.depth).max(0), at[2] - half[1]],
            max: [at[0] + half[0] + 1, at[1], at[2] + half[1] + 1],
            material: t.material,
        };
        if rooted.is_some() && layout.root_piles && slab.max[1] - slab.min[1] >= 2 {
            mineral_roots(&mut out, &slab, at, span);
            continue;
        }
        if rooted.is_some() && slab.max[1] - slab.min[1] >= 2 {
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
    out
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
