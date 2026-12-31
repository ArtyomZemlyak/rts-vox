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
    Ride([i32; 2]),
    CheckSpawn([i32; 2]),
    Clear([i32; 3]),
}

fn at_destination([x, z]: [i32; 2], [u, w]: [i32; 2]) -> bool {
    x.abs_diff(u).max(z.abs_diff(w)) <= 8
}

fn check_spawn(layout: &RangeLayout, [x, z]: [i32; 2]) -> Result<(), String> {
    if layout.battle || layout.gun_point || layout.gun_kind != RangeUnitKind::Tank
        || !layout.zones.is_empty() || [layout.gun[0], layout.gun[2]] != [x, z]
    {
        return Err("source/spawn.json does not match the player tank in scene.ron".into());
    }
    Ok(())
}

fn check(path: &Path, probe: Option<Probe>, save: Option<&Path>) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let layout = RangeLayout::from_ron(&text)?;
    if let Some(Probe::CheckSpawn(at)) = probe {
        check_spawn(&layout, at)?;
    }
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
    if let Some(Probe::Ride(target)) = probe {
        let [x, z] = target;
        let [width, _, depth] = scene.size();
        if !scene.physical_gun() || scene.gun.kind != RangeUnitKind::Tank
            || x < 0 || x >= width as i32 || z < 0 || z >= depth as i32
        {
            return Err("ride requires a physical player tank and a destination inside the scene".into());
        }
        scene.set_physics_workers(1);
        scene.set_navigation_workers(1);
        let [x, _, z] = scene.gun.at;
        if at_destination([x, z], target) {
            return Err("ride target already within the 8 dm arrival tolerance".into());
        }
        scene.control();
        if !scene.order_move(target) {
            return Err("player tank order rejected".into());
        }
        for _ in 0..180 {
            scene.step();
        }
        let [tx, _, tz] = scene.gun.at;
        if !scene.gun.status.alive || !at_destination([tx, tz], target)
        {
            return Err(format!("player tank failed to reach {target:?}, stopped at [{tx}, {tz}]"));
        }
        println!("OK | player tank moved from [{x}, {z}] to [{tx}, {tz}]");
    } else if let Some(Probe::Drive(target)) = probe {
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
fn spawn_tank(mut world: RangeLayout, [x, z]: [i32; 2]) -> Result<RangeLayout, String> {
    use sim_core::blast::RangeTerrain;
    // A player tank may replace only the empty sandbox's model-free emitter.
    if !modding::map_studio::exchange::allows_player_tank(&world)
        || x < 32 || z < 32 || x >= world.size[0] as i32 - 32 || z >= world.size[2] as i32 - 32
    {
        return Err("--spawn requires an empty, unzoned Studio field and an interior position".into());
    }
    world.gun_point = false;
    world.gun_kind = RangeUnitKind::Tank;
    let (lo, hi) = Validator.runtime_bounds(world.gun_kind, [x, 0, z], 0);
    // Footprint bounds are half-open. Require solid soil and no seeded
    // water in every column, including the outer corners of the pad.
    let pad = RangeTerrain::survey_window(
        world.clone(), [lo[0] as u32, lo[2] as u32],
        [(hi[0] - lo[0]) as u32, (hi[2] - lo[2]) as u32],
    )?;
    let level = pad[0][0];
    if level == 0 || pad.iter().any(|&[height, material, water, _]| {
        height != level || material == 0 || material == modding::water::MATERIAL || water != 0
    }) {
        return Err("--spawn requires a flat, dry, solid pad under the entire tank".into());
    }
    world.gun = [x, i32::from(level), z];
    // Independent exact voxel collision test for trees, walls and chassis.
    Validator.validate(&world).map_err(|e| format!("--spawn at {x},{z}: {e}"))?;
    Ok(world)
}

fn read_land(path: &Path) -> Result<String, String> {
    if path.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
        return Err("landscape input exceeds 64 MiB".into());
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

// Editor context only. Keep authored heights in the same coordinate frame
// as --describe-land, before any subsoil lift made on entering the game.
// Props, foundations and trunks have their own meshes in the editor.
#[cfg(feature = "foundry")]
fn relief_view(mut world: RangeLayout) -> Vec<[u16; 4]> {
    world.blocks.clear();
    world.units.clear();
    world.unit_yaws.clear();
    world.forest_regions = Some(Vec::new());
    sim_core::blast::RangeTerrain::survey_layout(world)
}

#[cfg(feature = "foundry")]
fn write_relief(input: &Path, out: &Path) -> Result<(), String> {
    use std::io::{BufWriter, Write};
    let world = RangeLayout::from_ron(&read_land(input)?)?;
    let pitch = modding::ground_survey::PITCH;
    let [w, _, d] = world.size;
    if w % pitch != 0 || d % pitch != 0 || w > 16384 || d > 16384 {
        return Err("expected a survey-aligned Studio map".into());
    }
    let samples = relief_view(world);
    let file = std::fs::File::create_new(out).map_err(|e| e.to_string())?;
    let mut file = BufWriter::new(file);
    for [h, material, _, _] in samples {
        let [lo, hi] = h.to_le_bytes();
        file.write_all(&[lo, hi, material.min(255) as u8]).map_err(|e| e.to_string())?;
    }
    file.flush().map_err(|e| e.to_string())
}

#[cfg(feature = "foundry")]
fn exchange(input: &Path, edit: Option<&Path>, out: &Path, spawn: Option<[i32; 2]>) -> Result<(), String> {
    use modding::map_studio::exchange;
    let world = RangeLayout::from_ron(&read_land(input)?)?;
    let text = match edit {
        Some(path) => {
            let world = exchange::apply(world, &read_land(path)?)?;
            match spawn {
                Some(at) => spawn_tank(world, at)?.to_ron()?,
                None => world.to_ron()?,
            }
        }
        None => {
            let roots = sim_core::blast::RangeTerrain::survey_trees(world.clone());
            let bounds = exchange::allows_player_tank(&world)
                .then(|| Validator.runtime_bounds(RangeUnitKind::Tank, [0; 3], 0));
            exchange::describe_with_tank(&world, &roots, sim_core::blast::ROAD_GRADE_SHOULDER, bounds)?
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
            exchange(Path::new(input), None, Path::new(out), None),
        #[cfg(feature = "foundry")]
        [input, flag, out] if flag == "--preview-relief" && save.is_none() =>
            write_relief(Path::new(input), Path::new(out)),
        #[cfg(feature = "foundry")]
        [input, flag, edits, out] if flag == "--apply-land" && save.is_none() =>
            exchange(Path::new(input), Some(Path::new(edits)), Path::new(out), None),
        #[cfg(feature = "foundry")]
        [input, flag, edits, out, mode, x, z]
            if flag == "--apply-land" && mode == "--spawn" && save.is_none() =>
        {
            parse(x).zip(parse(z)).ok_or_else(|| "expected integer coordinates after --spawn".to_owned())
                .and_then(|(x, z)| exchange(Path::new(input), Some(Path::new(edits)),
                                           Path::new(out), Some([x, z])))
        }
        // Older Studio maps lack a zone count. Read the actual RON without
        // building the sandbox, extracting a full terrain grid or ticking it.
        [input, flag] if flag == "--zone-count" && save.is_none() => read_land(Path::new(input))
            .and_then(|text| RangeLayout::from_ron(&text))
            .map(|layout| println!("{}", layout.zones.len())),
        [path] => check(Path::new(path), None, save),
        [path, flag, limit] if flag == "--fit-ground" && save.is_none() => {
            parse(limit).ok_or_else(|| "expected a ground lift in dm".to_owned())
                .and_then(|limit| fit_scene(Path::new(path), limit))
        }
        [path, flag, x, z] if flag == "--check-spawn" => match (parse(x), parse(z)) {
            (Some(x), Some(z)) => check(Path::new(path), Some(Probe::CheckSpawn([x, z])), save),
            _ => Err("expected integer coordinates after --check-spawn".into()),
        },
        [path, flag, x, z] if flag == "--ride" => match (parse(x), parse(z)) {
            (Some(x), Some(z)) => check(Path::new(path), Some(Probe::Ride([x, z])), save),
            _ => Err("expected integer coordinates after --ride".into()),
        },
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
            "usage: asset-studio-check SCENE.ron [--drive X Z | --ride X Z | --check-spawn X Z | --clear X Y Z] [--snapshot FILE] or SCENE.ron --fit-ground DM\nfoundry: --blank SIDE OUT.ron | SCENE.ron --zone-count | SCENE.ron --describe-land OUT.json | SCENE.ron --preview-relief OUT.bin | SCENE.ron --apply-land PATCH.json OUT.ron [--spawn X Z]"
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

    #[cfg(feature = "foundry")]
    #[test]
    fn studio_relief_samples_the_native_massif_beyond_the_editable_grid() {
        use modding::range::{RangeMound, Rockbed};
        let mut layout = modding::map_studio::exchange::blank(512, 80).unwrap();
        let field = layout.heightfield.as_mut().unwrap();
        field.size = [16, 16];
        field.heights.truncate(256);
        field.materials.truncate(256);
        assert!(field.height(408, 264).is_none());
        layout.mounds.push(RangeMound { min: [336, 80, 192], max: [480, 160, 336] });
        layout.rock_mounds = vec![0];
        layout.rockbed = Some(Rockbed { massifs: true, ..Rockbed::new(4101) });
        layout.validate().unwrap();
        let preview = relief_view(layout.clone());
        assert_eq!(preview.len(), 32 * 32);
        assert_eq!(preview[16 * 32 + 25][..2], [160, 6]);
        for (x, z) in [(360, 232), (408, 264), (424, 296)] {
            let h = layout.mound_height(0, x, z).unwrap();
            let index = (z / 16 * 32 + x / 16) as usize;
            assert_eq!(i32::from(preview[index][0]), h);
        }
        assert_eq!(preview[0][0], 80);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn studio_spawn_preserves_terrain_and_requires_a_dry_clear_pad() {
        use modding::{ground_survey::terrain_key, map_studio::exchange::blank, range::RangeBlock};
        let start = blank(512, 80).unwrap();
        let tank = spawn_tank(start.clone(), [300, 224]).unwrap();
        assert_eq!(tank.gun, [300, 80, 224]);
        assert!(check_spawn(&tank, [300, 224]).is_ok());
        assert!(check_spawn(&tank, [300, 225]).is_err());
        assert!(check_spawn(&start, [256, 256]).is_err());
        assert!(at_destination([300, 224], [308, 216]));
        assert!(!at_destination([300, 224], [309, 216]));
        assert!(!tank.gun_point && !tank.battle && tank.zones.is_empty());
        assert_eq!(terrain_key(&start), terrain_key(&tank));
        assert!(spawn_tank(tank, [240, 240]).is_err());
        assert!(spawn_tank(start.clone(), [i32::MAX, 240]).is_err());
        for (y, material) in [(79, 0), (80, modding::water::MATERIAL), (80, 5)] {
            let mut obstructed = start.clone();
            obstructed.blocks.push(RangeBlock {
                min: [292, y, 216], max: [308, 100, 232], material,
            });
            assert!(spawn_tank(obstructed, [300, 224]).is_err());
        }
    }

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
