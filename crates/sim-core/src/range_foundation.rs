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
