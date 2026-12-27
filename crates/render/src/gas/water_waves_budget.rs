//! Opt-in measurement on the native Proving Ground water sample.
//! Run with RTS_WATER_SAMPLE=<output of landscape-sample --water>.
use super::*;
use std::time::Instant;

fn load() -> Water {
    let path = std::env::var_os("RTS_WATER_SAMPLE")
        .expect("set RTS_WATER_SAMPLE to the native water dump");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..8], b"RTSWATR1");
    assert_eq!(bytes.len(), 32 + 16 * 160136);
    // The survey hash changes when a dry ridge or forest is edited. Check
    // both the *current* map key and the unchanged liquid fixture, so a
    // terrain change never makes us silently accept a different body of water.
    let world = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let raw = modding::range::RangeLayout::from_ron(
        &std::fs::read_to_string(world.join("range-proving-ground-v2.ron")).unwrap(),
    )
    .unwrap();
    let editor = modding::range::RangeEditor::from_ron(
        &std::fs::read_to_string(world.join("range-editor.ron")).unwrap(),
    )
    .unwrap();
    let ground = raw
        .ground_level
        .max(sim_core::blast::FLOOR + editor.subsoil_units);
    let map = raw.with_ground_level(ground).unwrap();
    let key = modding::ground_survey::terrain_key(&map);
    assert_eq!(
        &bytes[8..16],
        &key.to_le_bytes(),
        "stale Proving Ground dump"
    );
    assert_eq!(
        modding::ground_survey::checksum([&bytes[32..]]),
        0x5297_e33c_5eda_8ca9,
        "review the pool geometry, contact positions and volume tolerances"
    );
    let mut water = Water::new();
    let word = |cell: &[u8], i: usize| u32::from_le_bytes(cell[i..i + 4].try_into().unwrap());
    assert_eq!([16, 20, 24].map(|i| word(&bytes, i)), map.size);
    assert_eq!(word(&bytes, 28), water.tuning.units_per_voxel);
    for cell in bytes[32..].chunks_exact(16) {
        let p = [word(cell, 0), word(cell, 4), word(cell, 8)];
        assert_eq!(word(cell, 12), water.tuning.units_per_voxel);
        assert!(water.edit_volume(p, true));
    }
    water
}

fn summary(mut a: Vec<f64>) -> String {
    a.sort_unstable_by(f64::total_cmp);
    format!(
        "median={:.3} p95={:.3} max={:.3} ms n={}",
        a[a.len() / 2],
        a[(a.len() - 1) * 95 / 100],
        a.last().unwrap(),
        a.len()
    )
}

#[test]
#[ignore = "manual CPU measurement requires a native water dump, no GPU"]
fn real_contact_budget() {
    let water = load();
    let rev = water.revision();
    for (name, at, n) in [
        ("puddle", [3716.5, 312., 4151.5], 1),
        ("pond", [4968.5, 267., 3798.5], 1),
        ("three", [4968.5, 267., 3798.5], PATCHES),
    ] {
        let events: Vec<_> = (0..n)
            .map(|id| Impact {
                at: [at[0] + id as f32 * 2., at[1], at[2]],
                born: 0.,
                seed: id as u32,
            })
            .collect();
        let mut start = Vec::new();
        let mut tick = Vec::new();
        let mut max_mm = 0f32;
        let mut max_err = 0f64;
        for round in 0..6 {
            let mut player = Player::default();
            for frame in 0..64 {
                let t = (frame as f32 + 0.125) * DT;
                let before = Instant::now();
                let snap = player.sample(1, &water, t, events.iter().copied());
                let ms = before.elapsed().as_secs_f64() * 1000.;
                if round > 0 {
                    if frame == 0 {
                        start.push(ms);
                    } else {
                        tick.push(ms);
                    }
                }
                assert_eq!(snap.words().len(), 1 + n * STRIDE);
                assert!(
                    !player
                        .sample(1, &water, t, events.iter().copied())
                        .changed(&snap)
                );
                for (i, p) in player.patches.iter().enumerate() {
                    let g = &p.grid;
                    assert_eq!(p.tick, frame);
                    if round == 0 && frame == 0 && i == 0 {
                        println!(
                            "wet {} cells={} faces={} substeps={} upload={}",
                            name,
                            g.wet.len(),
                            g.faces.len(),
                            g.steps,
                            4 * snap.words().len()
                        );
                    }
                    if round == 0 {
                        let volume =
                            g.wet.iter().map(|&i| g.point[i].eta as f64).sum::<f64>() * 10.;
                        max_err = max_err.max(volume.abs());
                        for &j in &g.wet {
                            let eta = g.point[j].eta.abs() * 1000.;
                            assert!(eta.is_finite());
                            max_mm = max_mm.max(eta);
                        }
                    }
                }
            }
            assert_eq!(
                player
                    .sample(1, &water, LIFE, events.iter().copied())
                    .words(),
                &[0u32]
            );
        }
        println!("{name}: peak={max_mm:.3} mm max drift={max_err:.9} L");
        println!("{name}: creation {}", summary(start));
        println!("{name}: steady {}", summary(tick));
        assert!(max_mm > 1. && max_mm < 180. && max_err < 0.001);
        assert_eq!(rev, water.revision());
    }
}
