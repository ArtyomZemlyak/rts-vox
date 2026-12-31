//! Small authoring interchange. The game owns layout decoding, validation,
//! authored trees and limits. A plan can replace samples and append physical
//! boxes. It cannot smuggle a replacement roster, field transform or mission
//! through a round trip in an external editor.
use crate::{
    map_studio,
    range::{RangeBlock, RangeHeightfield, RangeLayout, MAX_RANGE_BLOCKS},
    water::Tuning,
};
use serde::Deserialize;
use serde_json::json;

/// A continuously sampled blank field is also useful for newly authored
/// missions and maps that do not start with a landscape generator.
pub fn blank(side: u32, level: i32) -> Result<RangeLayout, String> {
    let mut world = map_studio::plain(side, level)?;
    let count = (side / 16).pow(2) as usize;
    world.heightfield = Some(RangeHeightfield {
        origin: [0, 0],
        cell: 16,
        size: [side / 16; 2],
        heights: vec![level; count],
        materials: vec![0; count],
        interpolated: true,
        relief: Vec::new(),
    });
    world.authored_surface = true;
    world.validate()?;
    Ok(world)
}

/// Eligibility of a scene for the optional player chassis. Actual placement
/// is checked only after applying all landscape edits.
pub fn allows_player_tank(world: &RangeLayout) -> bool {
    world.gun_point && !world.battle && !world.laboratory && !world.allow_overlap
        && world.units.is_empty() && world.zones.is_empty() && world.course.is_none()
        && world.colony.is_none() && world.expedition.is_none() && world.lab_devices.is_empty()
}

pub fn describe(world: &RangeLayout, roots: &[[u32; 4]], shoulder: i32) -> Result<String, String> {
    describe_with_tank(world, roots, shoulder, None)
}

/// The simulation owns the chassis dimensions. The authoring client may
/// preview the same half-open ground rectangle without guessing its size.
pub fn describe_with_tank(
    world: &RangeLayout,
    roots: &[[u32; 4]],
    shoulder: i32,
    bounds: Option<([i32; 3], [i32; 3])>,
) -> Result<String, String> {
    world.validate()?;
    let field = world.heightfield.as_ref().ok_or("this map has no editable heightfield")?;
    let water = Tuning::stock();
    let spawns: Vec<_> = world.units.iter().map(|u| u.at).collect();
    let pads: Vec<_> = world.zones.iter()
        .map(|z| (&z.min, &z.max, &z.spawn, &z.target, z.level)).collect();
    let lines: Vec<_> = world.rails.iter().map(|line| &line.waypoints).collect();
    let data = json!({
        "schema": "range-land/1",
        "size": world.size,
        "level": world.ground_level,
        "field": field,
        "blocks": world.blocks,
        "blockLimit": MAX_RANGE_BLOCKS,
        "waterLimit": water.authoring_limit(),
        "waterCells": world.authored_water_cells(),
        "units": spawns,
        "zones": pads,
        "gun": world.gun,
        "spawnBounds": bounds,
        "canSpawn": allows_player_tank(world) && world.authored_surface && field.interpolated,
        "target": world.target,
        "roads": world.roads,
        "shoulder": shoulder,
        "rails": lines,
        "trees": roots,
        "scatteredForest": world.scattered_forest,
        "colony": world.colony.as_ref().map(|c| c.root),
        "authored": world.authored_surface,
        "procedural": world.procedural_relief,
        "reliefPitch": crate::ground_survey::PITCH,
        "mounds": world.mounds,
        "peaks": world.peaks,
        "ridges": world.ridges,
        "canyons": world.canyons,
        "ramps": world.canyon_ramps,
    });
    serde_json::to_string(&data).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    heights: Vec<i32>,
    materials: Vec<u16>,
    blocks: Vec<RangeBlock>,
}

pub fn apply(mut world: RangeLayout, json: &str) -> Result<RangeLayout, String> {
    let patch: Patch = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let grid = world.heightfield.as_mut().ok_or("this map has no editable heightfield")?;
    if grid.heights.len() != patch.heights.len() || grid.materials.len() != patch.materials.len() {
        return Err("landscape patch has the wrong dimensions".into());
    }
    if patch.blocks.len() > MAX_RANGE_BLOCKS.saturating_sub(world.blocks.len()) {
        return Err("landscape patch exceeds the collision volume budget".into());
    }
    grid.heights = patch.heights;
    grid.materials = patch.materials;
    world.blocks.extend(patch.blocks);
    world.validate()?;
    Ok(world)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn patch(world: &RangeLayout) -> serde_json::Value {
        let grid = world.heightfield.as_ref().unwrap();
        json!({"heights": grid.heights, "materials": grid.materials, "blocks":[]})
    }

    #[test]
    fn landscape_exchange_round_trips_and_only_changes_authored_layers() {
        for original in [blank(512, 80).unwrap(), map_studio::bases(2048, 80).unwrap()] {
            let encoded = describe(&original, &[[100, 80, 300, 52]], 80).unwrap();
            let view: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            assert_eq!(view["trees"][0][3], 52);
            assert_eq!(view["canSpawn"], !original.battle);
            let unchanged = apply(original.clone(), &patch(&original).to_string()).unwrap();
            assert_eq!(original.to_ron().unwrap(), unchanged.to_ron().unwrap());
            let mut edit = patch(&original);
            edit["heights"][0] = json!(102);
            edit["materials"][0] = json!(10);
            edit["blocks"] = json!([{"min":[8,102,8],"max":[12,104,12],"material":6}]);
            let changed = apply(original.clone(), &edit.to_string()).unwrap();
            assert_eq!(changed.heightfield.as_ref().unwrap().height(8, 8), Some(102));
            assert_eq!(changed.blocks.len(), original.blocks.len() + 1);
            assert_eq!(changed.units, original.units);
            assert_eq!(RangeLayout::from_ron(&changed.to_ron().unwrap()).unwrap(), changed);
        }
    }

    #[test]
    fn landscape_exchange_rejects_extra_keys_wrong_shape_invalid_material_and_overflow() {
        let world = blank(512, 80).unwrap();
        let mut bad = patch(&world);
        bad["units"] = json!([]);
        assert!(apply(world.clone(), &bad.to_string()).is_err());
        for key in ["materials", "heights"] {
            let mut bad = patch(&world);
            bad[key] = json!([]);
            assert!(apply(world.clone(), &bad.to_string()).is_err());
        }
        for (key, n) in [("materials", 16), ("heights", 4096), ("heights", 0)] {
            let mut bad = patch(&world);
            bad[key][0] = json!(n);
            assert!(apply(world.clone(), &bad.to_string()).is_err());
        }
        let mut bad = patch(&world);
        bad["blocks"] = json!([{"min":[-2147483648,0,0],"max":[2147483647,2,2],"material":11}]);
        assert!(apply(world, &bad.to_string()).is_err());
    }
}
