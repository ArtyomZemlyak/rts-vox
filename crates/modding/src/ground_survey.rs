//! Stable identity and sample pitch of the authoritative map.
//! Visual metadata and texture sampling belong exclusively to presentation.
use crate::range::RangeLayout;

pub const PITCH: u32 = 16;

// FNV-1a is a deterministic cache key and accidental-corruption check.
// This is not authentication. All length and format checks are independent.
pub fn checksum<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    chunks
        .into_iter()
        .flatten()
        .fold(0xcbf29ce484222325, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        })
}

/// Only inputs to the ground, hydrology and planting pass. Roster, camera,
/// weapons, editor labels and the current battle are deliberately absent.
pub fn terrain_key(map: &RangeLayout) -> u64 {
    let terrain = (
        (
            map.size,
            map.ground_level,
            map.authored_surface,
            map.subsoil_material,
            map.procedural_relief,
            map.clear_min,
            map.clear_max,
        ),
        (
            &map.course,
            &map.roads,
            &map.mounds,
            &map.rock_mounds,
            &map.peaks,
            &map.ridges,
        ),
        (
            &map.canyons,
            &map.canyon_ramps,
            &map.necks,
            &map.heightfield,
            &map.forest_regions,
        ),
        &map.blocks,
        map.zones
            .iter()
            .map(|z| (z.min, z.max, z.level))
            .collect::<Vec<_>>(),
    );
    let text = ron::to_string(&terrain).expect("serializable ground inputs");
    let domain = if map.scattered_forest {
        b"surface/1/scattered-forest\0".as_slice()
    } else {
        b"surface/1\0".as_slice()
    };
    // Empty extra bytes preserve the original key exactly. Retain the
    // lens-only byte order for layouts authored before structural beds.
    let mut extra = Vec::new();
    if let Some(lenses) = map.ore_lenses {
        extra.extend_from_slice(b"ore-lenses/1\0");
        extra.extend_from_slice(&lenses.seed.to_le_bytes());
        if lenses.retention() != 0 {
            extra.extend_from_slice(b"ore-retention/1\0");
            extra.push(lenses.retention());
        }
        if let Some(axis) = lenses.strike {
            extra.extend_from_slice(b"ore-strike/1\0");
            extra.push(match axis {
                crate::range::OreStrike::X => 0,
                crate::range::OreStrike::Z => 1,
            });
        }
    }
    if let Some(bed) = map.rockbed {
        extra.extend_from_slice(b"rockbed/1\0");
        extra.extend_from_slice(&bed.seed.to_le_bytes());
        if bed.massifs {
            let large = map.mounds.iter().any(|m| m.large_exposure());
            extra.extend_from_slice(if large { b"massifs/3\0" } else { b"massifs/1\0" });
        }
    }
    checksum([domain, extra.as_slice(), text.as_bytes()])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ground_identity_includes_terrain_and_trees_but_ignores_roster() {
        let mut map =
            RangeLayout::from_ron(include_str!("../../../data/range-alpine-pass.ron")).unwrap();
        let k = terrain_key(&map);
        map.ore_lenses = Some(crate::range::OreLenses::new(0));
        let lenses = terrain_key(&map);
        assert_ne!(k, lenses);
        let original = map.ore_lenses.unwrap();
        map.ore_lenses = Some(original.retaining(70).unwrap());
        assert_ne!(lenses, terrain_key(&map));
        let mut joint = original;
        joint.strike = Some(crate::range::OreStrike::X);
        map.ore_lenses = Some(joint);
        let across = terrain_key(&map);
        assert_ne!(across, lenses);
        joint.strike = Some(crate::range::OreStrike::Z);
        map.ore_lenses = Some(joint);
        assert_ne!(across, terrain_key(&map));
        map.ore_lenses = Some(original.retaining(0).unwrap());
        assert_eq!(lenses, terrain_key(&map));
        map.ore_lenses = Some(crate::range::OreLenses::new(1));
        assert_ne!(lenses, terrain_key(&map));
        map.ore_lenses = None;
        assert_eq!(k, terrain_key(&map));
        map.scattered_forest = true;
        assert_ne!(k, terrain_key(&map));
        map.scattered_forest = false;
        map.gun[0] += 100;
        map.units.clear();
        map.battle = false;
        map.zones[0].name.clear();
        assert_eq!(terrain_key(&map), k);
        map.roads[0].width += 1;
        assert_ne!(terrain_key(&map), k);
        map.roads[0].width -= 1;
        map.blocks[0].max[1] += 1;
        assert_ne!(terrain_key(&map), k);
        map.blocks[0].max[1] -= 1;
        map.forest_regions = Some(Vec::new());
        assert_ne!(terrain_key(&map), k);
    }
}
