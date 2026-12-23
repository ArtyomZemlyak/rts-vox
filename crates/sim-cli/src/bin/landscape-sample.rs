//! Export a compact physical ground sample for offline landscape authoring.
//! The caller can also check an existing pack before starting the renderer.
// Compile the same standalone format reader for --check. Linking the full
// render crate here would pull Bevy into the headless map build tool.
#[path = "../../../render/src/ground_survey.rs"]
#[allow(dead_code)] // Texture sampling is used only by the game.
mod ground_survey;
use ground_survey::{GroundSurvey, MAX_BYTES};
use modding::{
    ground_survey::{terrain_key, PITCH},
    range::{RangeEditor, RangeLayout},
};
use sim_core::blast::{RangeTerrain, FLOOR};
use std::io::{BufWriter, Read, Write};
use std::{env, fs, path::Path};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 3 || !(args[1] == "--samples" || args[1] == "--check") {
        return Err(
            "usage: landscape-sample MAP.ron (--samples OUT.bin | --check SURVEY.bin)".into(),
        );
    }
    let raw = RangeLayout::from_ron(&fs::read_to_string(&args[0])?)?;
    let editor = RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron"))?;
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let map = raw.with_ground_level(ground)?;
    if args[1] == "--check" {
        let mut bytes = Vec::new();
        fs::File::open(&args[2])?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let mut magic = [0; 8];
        if let Some(tag) = bytes.get(..8) {
            magic.copy_from_slice(tag);
        }
        let pack = GroundSurvey::decode(bytes.into())?;
        pack.validate_for(&map)?;
        println!(
            "valid {} {:016x} {:?}",
            std::str::from_utf8(&magic)?,
            pack.key,
            pack.grid()
        );
        return Ok(());
    }
    if Path::new(&args[0]) == Path::new(&args[2]) {
        return Err("input and output must be different".into());
    }
    let key = terrain_key(&map);
    let [nx, _, nz] = map.size.map(|v| v / PITCH);
    let mut out = BufWriter::new(fs::File::create_new(&args[2])?);
    out.write_all(b"RTSVGSMP")?;
    for n in [nx, nz, PITCH, map.roads.len() as u32] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&key.to_le_bytes())?;
    for road in &map.roads {
        out.write_all(&road.width.to_le_bytes())?;
        out.write_all(&(road.points.len() as u32).to_le_bytes())?;
        for &coordinate in road.points.iter().flatten() {
            out.write_all(&coordinate.to_le_bytes())?;
        }
    }
    for value in RangeTerrain::survey_layout(map).into_iter().flatten() {
        out.write_all(&value.to_le_bytes())?;
    }
    out.flush()?;
    println!("sampled {key:016x} {nx}x{nz}");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("landscape-sample: {error}");
        std::process::exit(2);
    }
}
