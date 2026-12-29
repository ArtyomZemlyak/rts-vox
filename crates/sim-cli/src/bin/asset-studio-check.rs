//! Validate generated scenarios through the same range constructor as the game.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind},
};
use sim_core::blast::{
    battle::{Order, Weapon},
    material,
    placement::{Rejection, Validator},
    BlastRange, SnapshotLimits, FLOOR,
};
use std::{path::Path, process::ExitCode};

enum Probe {
    Drive([i32; 2]),
    Clear([i32; 3]),
}

fn check(path: &Path, probe: Option<Probe>, save: Option<&Path>) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let layout = RangeLayout::from_ron(&text)?;
    let editor =
        modding::range::RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron"))?;
    let ground = layout.ground_level.max(FLOOR + editor.subsoil_units);
    let layout = layout.with_ground_level(ground)?;
    let bodies = layout.unit_bodies.len() + layout.unit_body_refs.len();
    let blocks = layout.blocks.len();
    let mobile = (0..layout.units.len())
        .filter(|&id| layout.unit_body(id).is_some())
        .find(|&id| layout.units[id].allied && matches!(layout.units[id].kind, RangeUnitKind::Tank | RangeUnitKind::Strider));
    let config = ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))?;
    let mut scene = BlastRange::with_layout(config.clone(), layout)?;
    if let Some(Probe::Drive(target)) = probe {
        let [x, z] = target;
        let [width, _, depth] = scene.size();
        if x < 0 || x >= width as i32 || z < 0 || z >= depth as i32 {
            return Err("drive target is outside the scene".into());
        }
        let id = mobile.ok_or("drive probe requires an allied authored mobile unit")?;
        let [x, _, z] = scene.units[id].at;
        if !scene.battle_order(id, Order::Move, Some(target)) {
            return Err("drive probe order was rejected".into());
        }
        for _ in 0..180 {
            scene.step();
        }
        let [tx, _, tz] = scene.units[id].at;
        if (tx - target[0]).abs().max((tz - target[1]).abs()) > 8 || (tx, tz) == (x, z) {
            return Err(format!(
                "authored mobile unit failed to reach {target:?}, stopped at [{tx}, {tz}]"
            ));
        }
        println!("OK | authored mobile unit moved from [{x}, {z}] to [{tx}, {tz}]");
    } else if let Some(Probe::Clear(target)) = probe {
        let id = mobile.ok_or("clear probe requires an allied authored mobile unit")?;
        if scene.battle_weapon(id) != Some(Weapon::Annihilation) {
            return Err("clear probe requires the Annihilation loadout".into());
        }
        if material(&scene.world, target) == 0 {
            return Err("clear probe target must start inside a solid obstacle".into());
        }
        scene.start_battle()?;
        if !scene.battle_order(id, Order::Ground(target), None) {
            return Err("clear probe order was rejected".into());
        }
        for _ in 0..180 {
            scene.step();
            if material(&scene.world, target) == 0 {
                break;
            }
        }
        if material(&scene.world, target) != 0 {
            return Err(format!("the probe failed to clear voxel {target:?}"));
        }
        println!(
            "OK | authored mobile unit cleared voxel {target:?} on tick {}",
            scene.tick
        );
        if !scene.battle_order(id, Order::Hold, None) {
            return Err("clear probe could not stop additional shots".into());
        }
        for _ in 0..12 {
            scene.step();
        }
    }
    scene.step();
    let hash = scene.state_hash();
    let bytes = scene.snapshot();
    drop(scene);
    let restored = BlastRange::restore_with_limits(config, &bytes, SnapshotLimits::DEFAULT)
        .map_err(|error| format!("generated scenario failed to restore: {error}"))?;
    if restored.state_hash() != hash {
        return Err("generated scenario changed across snapshot restore".into());
    }
    if let Some(path) = save {
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    println!("OK | {bodies} authored bodies | {blocks} blocks | tick and restore {hash:016x}");
    Ok(())
}

/// Find the smallest correction for a footprint touching higher ground.
/// Test the actual pose, including the authored volume and all attachments.
/// Never resolve unit overlaps by stacking one unit on another.
fn fit_ground(mut layout: RangeLayout, limit: i32) -> Result<(RangeLayout, Vec<i32>), String> {
    if !(1..=4).contains(&limit)
        || layout.allow_overlap
        || !layout.battle
        || layout.units.is_empty()
        || layout.units.len() > 24
        || !layout.initial_debris.is_empty()
    {
        return Err(
            "ground fitting needs 1..24 battle units, strict placement and a 1..4 dm limit".into(),
        );
    }
    let mut probe = layout.clone();
    let mut lifts = Vec::new();
    for i in 0..layout.units.len() {
        probe.units = vec![layout.units[i].clone()];
        probe.unit_yaws = vec![layout.unit_yaw(i)];
        probe.clear_unit_bodies();
        if let Some(body) = layout.unit_body(i) {
            probe.unit_bodies.insert(0, body.clone());
        }
        let mut dy = 0;
        loop {
            match Validator.validate(&probe) {
                Ok(()) => break,
                Err(Rejection::Terrain) if dy < limit => {
                    probe.units[0].at[1] += 1;
                    dy += 1;
                }
                Err(reason) => {
                    return Err(format!(
                        "unit {i} {:?} at {:?}, tried 0..={dy} dm: {reason}",
                        layout.units[i].kind, layout.units[i].at
                    ))
                }
            }
        }
        layout.units[i].at[1] += dy;
        lifts.push(dy);
    }
    Validator.validate(&layout).map_err(|e| e.to_string())?;
    Ok((layout, lifts))
}

fn fit_scene(path: &Path, limit: i32) -> Result<(), String> {
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let (layout, lifts) = fit_ground(RangeLayout::from_ron(&source)?, limit)?;
    // The Studio caller stages this copy, then runs the full tick/restore check.
    println!("{lifts:?}\n{}", layout.to_ron()?);
    Ok(())
}

#[cfg(feature = "foundry")]
fn export(path: &Path, text: String) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(feature = "foundry")]
fn exchange(input: &Path, edit: Option<&Path>, out: &Path) -> Result<(), String> {
    use modding::map_studio::exchange;
    let read = |file: &Path| -> Result<String, String> {
        if file.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
            return Err("landscape input exceeds 64 MiB".into());
        }
        std::fs::read_to_string(file).map_err(|e| e.to_string())
    };
    let world = RangeLayout::from_ron(&read(input)?)?;
    let text = match edit {
        Some(path) => exchange::apply(world, &read(path)?)?.to_ron()?,
        None => {
            let roots = sim_core::blast::RangeTerrain::survey_trees(world.clone());
            exchange::describe(&world, &roots, sim_core::blast::ROAD_GRADE_SHOULDER)?
        }
    };
    export(out, text)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let parse = |v: &std::ffi::OsStr| v.to_str()?.parse::<i32>().ok();
    let (args, save) = match args.as_slice() {
        [rest @ .., flag, path] if flag == "--snapshot" => (rest, Some(Path::new(path))),
        args => (args, None),
    };
    let result = match args {
        #[cfg(feature = "foundry")]
        [flag, side, out] if flag == "--blank" && save.is_none() => parse(side)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| "expected a positive side in dm".to_string())
            .and_then(|side| modding::map_studio::exchange::blank(side, 80))
            .and_then(|map| map.to_ron())
            .and_then(|text| export(Path::new(out), text)),
        #[cfg(feature = "foundry")]
        [input, flag, out] if flag == "--describe-land" && save.is_none() =>
            exchange(Path::new(input), None, Path::new(out)),
        #[cfg(feature = "foundry")]
        [input, flag, edits, out] if flag == "--apply-land" && save.is_none() =>
            exchange(Path::new(input), Some(Path::new(edits)), Path::new(out)),
        [path] => check(Path::new(path), None, save),
        [path, flag, limit] if flag == "--fit-ground" && save.is_none() => {
            parse(limit).ok_or_else(|| "expected a ground lift in dm".to_owned())
                .and_then(|limit| fit_scene(Path::new(path), limit))
        }
        [path, flag, x, z] if flag == "--drive" => match (parse(x), parse(z)) {
            (Some(x), Some(z)) => check(Path::new(path), Some(Probe::Drive([x, z])), save),
            _ => Err("expected integer coordinates after --drive".into()),
        },
        [path, flag, x, y, z] if flag == "--clear" => match (parse(x), parse(y), parse(z)) {
            (Some(x), Some(y), Some(z)) => {
                check(Path::new(path), Some(Probe::Clear([x, y, z])), save)
            }
            _ => Err("expected integer coordinates after --clear".into()),
        },
        _ => Err(
            "usage: asset-studio-check SCENE.ron [--drive X Z | --clear X Y Z] [--snapshot FILE] or SCENE.ron --fit-ground DM\nfoundry: --blank SIDE OUT.ron | SCENE.ron --describe-land OUT.json | SCENE.ron --apply-land PATCH.json OUT.ron"
                .into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor() -> RangeLayout {
        RangeLayout::from_ron(include_str!("../../../../data/asset-studio/tank-t1/t1.ron")).unwrap()
    }

    #[test]
    fn exact_minimum_lift_retains_pose_and_ground() {
        let scene = floor();
        let mut low = scene.clone();
        low.units[1].at[1] -= 2;
        assert!(fit_ground(low.clone(), 1).is_err());
        let (corrected, lifts) = fit_ground(low, 3).unwrap();
        assert_eq!(lifts, [0, 2]);
        assert_eq!(corrected, scene);
    }

    #[test]
    fn never_allow_overlap_or_stack_units() {
        let mut scene = floor();
        scene.units[1].at = scene.units[0].at;
        assert!(fit_ground(scene.clone(), 4).is_err());
        scene.allow_overlap = true;
        assert!(fit_ground(scene, 4).is_err());
        for limit in [0, 5] {
            assert!(fit_ground(floor(), limit).is_err());
        }
    }

    #[test]
    fn quarry_uses_the_minimum_for_each_actual_pose() {
        let scene = RangeLayout::from_ron(include_str!(
            "../../../../data/asset-studio/facets/shift.ron"
        ))
        .unwrap();
        let mut raw = scene.clone();
        raw.units[1].at[1] -= 1;
        raw.units[2].at[1] -= 1;
        let (fixed, lifts) = fit_ground(raw, 1).unwrap();
        assert_eq!(lifts, [0, 1, 1]);
        assert_eq!(fixed, scene);
    }
}
