//! Bake the menu previews from the same world columns as the in-game minimap.
//! cargo run --offline --profile sim-test -p render --example battle-atlas
#[path = "../src/bin/blast/battle_maps.rs"]
mod maps;
use maps::{FIELDS, SIDE};
use sim_core::blast::{material, BlastRange};

fn preview(sim: &BlastRange) -> Vec<u8> {
    let mut samples = Vec::with_capacity(SIDE * SIDE);
    for row in 0..SIDE {
        for col in 0..SIDE {
            let at = |i| ((i * 10000 + 5000) / SIDE) as u32;
            let (x, z) = (at(col), at(row));
            let h = sim.world.column_ceiling(x, z);
            let m = material(&sim.world, [x as i32, h as i32 - 1, z as i32]);
            samples.push((h as f32, m));
        }
    }
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for (i, &(h, m)) in samples.iter().enumerate() {
        let x = i % SIDE;
        let z = i / SIDE;
        let left = samples[i - usize::from(x > 0)].0;
        let right = samples[i + usize::from(x + 1 < SIDE)].0;
        let up = samples[i - SIDE * usize::from(z > 0)].0;
        let down = samples[i + SIDE * usize::from(z + 1 < SIDE)].0;
        let grade = ((right - left) * 0.004 + (down - up) * 0.005).clamp(-0.49, 0.64);
        let rise = ((h - sim.ground_level() as f32) / 420.).clamp(-0.5, 1.);
        let rgb = match m {
            4 | 5 => [29., 74., 66.],
            2 | 3 | 8 => [120., 148., 153.],
            6 => [83., 109., 121.],
            7 => [48., 92., 78.],
            modding::water::MATERIAL => [24., 84., 116.],
            _ => [61., 84., 93.],
        };
        pixels.extend(rgb.map(|v| (v * (0.91 + grade + rise * 0.68) + rise.max(0.) * 32.) as u8));
        pixels.push(255);
    }
    pixels
}

fn main() -> Result<(), String> {
    let mut atlas = Vec::new();
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))?;
    for field in FIELDS {
        let layout = maps::prepare(field.layout()?, Some(field), false, [50_000_000; 2])?;
        let mut sim = BlastRange::with_layout(config.clone(), layout)
            .map_err(|e| format!("{} {e}", field.name))?;
        sim.start_battle()?;
        let floors = field
            .starts
            .map(|[x, z]| sim.world.column_ceiling(x as u32, z as u32));
        println!(
            "{} {} {floors:?} ground={}",
            field.name,
            field.direction(false),
            sim.ground_level()
        );
        assert_eq!(floors, [sim.ground_level() as u32; 2]);
        atlas.extend(preview(&sim));
    }
    std::fs::write("data/ui/menu/battle-maps.rgba", atlas).map_err(|e| e.to_string())
}
