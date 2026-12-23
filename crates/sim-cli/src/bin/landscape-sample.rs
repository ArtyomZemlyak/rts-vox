//! Export a compact physical ground sample for offline landscape authoring.
//! The caller can also check an existing pack before starting the renderer.
// Compile the same standalone format reader for --check. Linking the full
// render crate here would pull Bevy into the headless map build tool.
#[path = "../../../render/src/ground_survey.rs"]
#[allow(dead_code)] // Texture sampling is used only by the game.
mod ground_survey;
use ground_survey::{GroundSurvey, MAX_BYTES};
use modding::{
    explosion::ExplosionConfig,
    ground_survey::{terrain_key, PITCH},
    range::{RangeEditor, RangeLayout},
};
use sim_core::blast::{BlastRange, RangeTerrain, FLOOR};
use std::io::{BufWriter, Read, Write};
use std::{env, fs, path::Path};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !((args.len() == 3
        && (args[1] == "--samples" || args[1] == "--check" || args[1] == "--water"))
        || (args.len() == 7 && args[1] == "--window"))
    {
        return Err(
            "usage: landscape-sample MAP.ron (--samples OUT.bin | --water OUT.bin | --check SURVEY.bin | --window OUT.bin X Z WIDTH DEPTH)".into(),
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
    if args[1] == "--window" {
        let coord = |i: usize| args[i].to_string_lossy().parse::<u32>();
        let origin = [coord(3)?, coord(4)?];
        let count = [coord(5)?, coord(6)?];
        let rows = RangeTerrain::survey_window(map, origin, count)?;
        let mut out = BufWriter::new(fs::File::create_new(&args[2])?);
        out.write_all(b"RTSWIND1")?;
        out.write_all(&key.to_le_bytes())?;
        for value in origin.into_iter().chain(count) {
            out.write_all(&value.to_le_bytes())?;
        }
        for value in rows.into_iter().flatten() {
            out.write_all(&value.to_le_bytes())?;
        }
        out.flush()?;
        println!("window {key:016x} {origin:?} {count:?}");
        return Ok(());
    }
    if args[1] == "--water" {
        // Only this opt-in export allocates the real voxel world. Reading
        // seed boxes directly would count solid corners as liquid.
        let config = ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))?;
        let sim = BlastRange::with_layout(config, map)?;
        let mut out = BufWriter::new(fs::File::create_new(&args[2])?);
        out.write_all(b"RTSWATR1")?;
        out.write_all(&key.to_le_bytes())?;
        for n in sim
            .size()
            .into_iter()
            .chain([sim.water.tuning.units_per_voxel])
        {
            out.write_all(&n.to_le_bytes())?;
        }
        let mut count = 0usize;
        for ([x, y, z], amount) in sim.water.cells() {
            for n in [x, y, z, amount] {
                out.write_all(&n.to_le_bytes())?;
            }
            count += 1;
        }
        out.flush()?;
        println!("water {key:016x} cells={count} tick={}", sim.tick);
        return Ok(());
    }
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
