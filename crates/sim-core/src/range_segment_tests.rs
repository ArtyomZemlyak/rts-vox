use super::*;

// Deterministic damage fixture: edit through the normal cell work and
// ledger APIs so the same local scars can be compared before and after
// death, without debris obscuring the exact area being checked.
#[test]
fn moving_part_scars_survive_death_detachment_and_restore() {
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    for (name, scene) in [
        (
            "tank",
            include_str!("../../../data/asset-studio/tank-t1/t1.ron"),
        ),
        (
            "reverse",
            include_str!("../../../data/asset-studio/tank-t1/t1.ron"),
        ),
        (
            "strider",
            include_str!("../../../data/asset-studio/strider/demo.ron"),
        ),
    ] {
        let layout = RangeLayout::from_ron(scene).unwrap();
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        let check = |sim: &BlastRange, stage: &str| {
            let bytes = sim.snapshot();
            let restored = BlastRange::restore(config, &bytes).unwrap();
            assert_eq!(restored.state_hash(), sim.state_hash(), "{name} {stage}");
            assert!(restored.matter.economy.ledger.balanced());
            assert_eq!(restored.units[0].seg_dents, sim.units[0].seg_dents);
            assert_eq!(restored.units[0].seg_removed, sim.units[0].seg_removed);
            assert_eq!(restored.units[0].seg_gone, sim.units[0].seg_gone);
            use crate::blast::read_model::geometry::{Cursor, Sampling, View};
            let mut view = View::default();
            view.update(
                &restored,
                1,
                Cursor {
                    generation: 1,
                    counts: &[],
                },
                Sampling {
                    stride: std::num::NonZeroUsize::new(1).unwrap(),
                    per_unit: 4,
                },
            );
            let mesh = view.mesh(&restored, 1, 0).unwrap();
            let client = restored.build_replica().unwrap();
            assert_eq!(client.units[0].seg_shed, restored.units[0].seg_shed);
            let visible = view.mesh(&client, 1, 0).unwrap();
            assert_eq!(visible.seg_gone, mesh.seg_gone);
            assert_eq!(visible.segment_dents, mesh.segment_dents);
            for (i, &gone) in restored.units[0].seg_gone.iter().enumerate() {
                let pending = restored.units[0]
                    .segment_shed_pending()
                    .contains(&(i as u8));
                assert_eq!(mesh.seg_gone[i], gone && !pending);
            }
            if let Some(dir) = std::env::var_os("VOX_SEGMENT_CAPTURES") {
                let path = std::path::PathBuf::from(dir).join(format!("{name}-{stage}.bin"));
                std::fs::write(path, bytes).unwrap();
            }
        };
        check(&sim, "intact");
        let unit = &mut sim.units[0];
        let seg = match name {
            "tank" => 3,
            "reverse" => 2,
            _ => unit.body.legs[2].thigh as usize,
        };
        let vol = &unit.body.segments[seg].body.vol;
        let [nx, ny, nz] = [vol.nx, vol.ny, vol.nz].map(usize::from);
        for x in 0..nx {
            for y in 0..ny {
                for z in 0..nz {
                    let dx = x.abs_diff(nx / 2);
                    let dz = z.abs_diff(nz / 2);
                    let d = if name != "strider" {
                        dx * dx + dz * dz / 2 + ny - 1 - y
                    } else {
                        dx * dx + y.min(ny - 1 - y) + z.min(nz - 1 - z)
                    };
                    if d > 12 {
                        continue;
                    }
                    let cell = [x, y, z];
                    let cost = unit_work(&unit.body.segments[seg].body, cell, &sim.config);
                    unit.receive_seg_cell(
                        seg,
                        cell,
                        if d <= 4 { cost } else { cost * 3 / 4 },
                        &sim.config,
                    );
                }
            }
        }
        sim.matter.annihilate_removed(0, unit, 0, 0);
        unit.refresh_damage(0);
        assert!(unit.status.alive && !unit.seg_gone[seg]);
        assert!(!unit.seg_dents.is_empty() && !unit.seg_removed.is_empty());
        let dents = unit.seg_dents.clone();
        let holes = unit.seg_removed.clone();
        check(&sim, "scarred");
        let unit = &mut sim.units[0];
        for x in 0..unit.body.vol.nx as usize {
            for y in 0..unit.body.vol.ny as usize {
                for z in 0..unit.body.vol.nz as usize {
                    if unit.body.vol.get(x, y, z) && unit.body.part_at(x, y, z) == voxel::Part::Core
                    {
                        unit.receive_cell([x, y, z], u32::MAX, &sim.config);
                    }
                }
            }
        }
        sim.matter.annihilate_removed(0, unit, 0, holes.len());
        unit.refresh_damage(0);
        assert!(!unit.status.alive);
        assert_eq!(unit.seg_dents, dents);
        assert_eq!(unit.seg_removed, holes);
        check(&sim, "wreck");

        sim.units[0].shed(seg);
        check(&sim, "pending");
        for _ in 0..20 {
            sim.matter.shed_segments(&mut sim.units);
            if sim.units[0].seg_shed.is_empty() {
                break;
            }
        }
        assert!(sim.units[0].seg_dents.is_empty());
        let signature = |world: &BlastRange| {
            let mut found = std::collections::BTreeMap::new();
            for chunk in world
                .matter
                .debris
                .fragments
                .iter()
                .filter_map(|f| f.chunk.as_deref())
            {
                if chunk.segment != Some(seg as u8) {
                    continue;
                }
                for (&cell, &work) in &chunk.dents {
                    assert!(chunk.cells.contains(&cell));
                    assert!(!holes.contains(&(seg as u8, cell)));
                    assert!(found.insert((seg as u8, cell), work as u32).is_none());
                }
                assert!(chunk
                    .cells
                    .iter()
                    .all(|&p| !holes.contains(&(seg as u8, p))));
            }
            found
        };
        assert_eq!(signature(&sim), dents);
        let restored = BlastRange::restore(config, &sim.snapshot()).unwrap();
        assert_eq!(signature(&restored), dents);
        check(&sim, "detached");
        if std::env::var_os("VOX_SEGMENT_CAPTURES").is_some() {
            for _ in 0..28 {
                sim.step();
            }
            check(&sim, "fallen");
        }
    }
}
