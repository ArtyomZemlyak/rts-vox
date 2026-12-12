//! Validate generated scenarios through the same range constructor as the game.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind},
};
use sim_core::blast::{
    battle::{Order, Weapon},
    material, BlastRange, SnapshotLimits, FLOOR,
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
    let bodies = layout.unit_bodies.len();
    let blocks = layout.blocks.len();
    let mobile = layout
        .unit_bodies
        .keys()
        .copied()
        .find(|&id| layout.units[id].allied && layout.units[id].kind == RangeUnitKind::Tank);
    let config = ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))?;
    let mut scene = BlastRange::with_layout(config.clone(), layout)?;
    if let Some(Probe::Drive(target)) = probe {
        let [x, z] = target;
        let [width, _, depth] = scene.size();
        if x < 0 || x >= width as i32 || z < 0 || z >= depth as i32 {
            return Err("drive target is outside the scene".into());
        }
        let id = mobile.ok_or("drive probe requires an allied authored Tank")?;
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
                "authored Tank failed to reach {target:?}, stopped at [{tx}, {tz}]"
            ));
        }
        println!("OK | authored Tank moved from [{x}, {z}] to [{tx}, {tz}]");
    } else if let Some(Probe::Clear(target)) = probe {
        let id = mobile.ok_or("clear probe requires an allied authored Tank")?;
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
            "OK | authored Tank cleared voxel {target:?} on tick {}",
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

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let parse = |v: &std::ffi::OsStr| v.to_str()?.parse::<i32>().ok();
    let (args, save) = match args.as_slice() {
        [rest @ .., flag, path] if flag == "--snapshot" => (rest, Some(Path::new(path))),
        args => (args, None),
    };
    let result = match args {
        [path] => check(Path::new(path), None, save),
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
            "usage: asset-studio-check SCENE.ron [--drive X Z | --clear X Y Z] [--snapshot FILE]"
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
