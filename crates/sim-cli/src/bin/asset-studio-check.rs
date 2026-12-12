//! Validate generated scenarios through the same range constructor as the game.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind},
};
use sim_core::blast::{battle::Order, BlastRange, FLOOR};
use std::{path::Path, process::ExitCode};

fn check(path: &Path, drive: Option<[i32; 2]>) -> Result<(), String> {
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
    if let Some([x, z]) = drive {
        if x < 0 || x >= layout.size[0] as i32 || z < 0 || z >= layout.size[2] as i32 {
            return Err("drive target is outside the scene".into());
        }
    }
    let mut scene = BlastRange::with_layout(config.clone(), layout)?;
    if let Some(target) = drive {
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
    }
    scene.step();
    let hash = scene.state_hash();
    let bytes = scene.snapshot();
    drop(scene);
    let restored =
        BlastRange::restore(config, &bytes).ok_or("generated scenario failed to restore")?;
    if restored.state_hash() != hash {
        return Err("generated scenario changed across snapshot restore".into());
    }
    println!("OK | {bodies} authored bodies | {blocks} blocks | tick and restore {hash:016x}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let parse = |v: &std::ffi::OsStr| v.to_str()?.parse::<i32>().ok();
    let result = match args.as_slice() {
        [path] => check(Path::new(path), None),
        [path, flag, x, z] if flag == "--drive" => match (parse(x), parse(z)) {
            (Some(x), Some(z)) => check(Path::new(path), Some([x, z])),
            _ => Err("expected integer coordinates after --drive".into()),
        },
        _ => Err("usage: asset-studio-check SCENE.ron [--drive X Z]".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
