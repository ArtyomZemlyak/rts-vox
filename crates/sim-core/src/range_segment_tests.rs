use super::*;

#[test]
fn kil_panel_keeps_original_tier_and_custom_panels_restore_on_their_own_grid() {
    use crate::burst::{chunk::{Chunk, Shape}, Fragment, IDENTITY};
    use fx::blob::{Blob, Scan};
    use modding::range::RangeUnitKind::{Base, KilFactoryT1, KilFactoryT2, KilFactoryT3};

    struct Air;
    impl voxel::Generator for Air {
        fn material(&self, _: u32, _: u32, _: u32) -> u16 { 0 }
    }

    let world = voxel::World::new(1024, 256, 1024, 4096, Box::new(Air));
    let at = [256, 80, 256];
    let old = RangeUnit::of_kind(KilFactoryT1, at);
    let layout = RangeLayout::from_ron(include_str!("../../../data/asset-studio/eclipse/eclipse.ron")).unwrap();
    let body = RangeUnit::authored_body(Base, layout.unit_bodies.get(&0).unwrap()).unwrap();
    let mut custom = RangeUnit::with_body(Base, at, body);
    custom.authored_template = Some(std::sync::Arc::new(custom.body.clone()));
    let units = [RangeUnit::of_kind(KilFactoryT3, at), custom];
    let mut matter = matter::Matter::new(&units);
    let roof = [24, 19, 30];
    assert!(old.body.vol.get(24, 19, 30));
    assert!(!units[0].body.vol.get(24, 19, 30));
    let v = &units[1].body.vol;
    let custom_cell = (0..v.nz).find_map(|z| (0..v.ny).find_map(|y| {
        (0..v.nx).find(|&x| v.get(x as usize, y as usize, z as usize)).map(|x| [x, y, z])
    })).unwrap();
    for (id, unit, cell) in [(0, &old, roof), (1, &units[1], custom_cell)] {
        let frame = unit.root_frame(usize::from(cell[1]));
        let mut shape = Shape::default();
        shape.add(cell, unit.body.turret_y);
        let make_panel = || Chunk::new(id, 1, vec![cell], [frame; 2], shape.clone())
            .with_turret_y(unit.body.turret_y);
        let chunk = make_panel().with_dents([(cell, 37)].into_iter().collect());
        if id == 0 {
            let mut first = make_panel();
            first.retain_kil(1);
            let first = first.with_dents(chunk.dents.clone());
            let mut last = make_panel().with_dents(chunk.dents.clone());
            last.retain_kil(1);
            assert_eq!(first.hash(), last.hash());
            assert_eq!(first.geom_hash(), chunk.geom_hash());
        }
        let amount = matter.economy.per_voxel(3);
        let held = matter.economy.ledger.create(crate::matter::Kind::Debris, amount, u64::MAX);
        matter.debris.emit_section(Fragment {
            id: 0, position: chunk.centre, velocity: phys::V3::ZERO, material: 3,
            paint: Some([1, 0, 0]), mm: unit.body.mm, basis: IDENTITY, mass_g: 1,
            count: 1, shape: 1, side: 2, chunk: Some(Box::new(chunk)), held, resting: false,
        });
    }
    let load = |bytes: &[u8]| {
        let mut copy = matter::Matter::new(&units);
        copy.load(&mut Scan::new(bytes), &world, &units)?;
        Some(copy)
    };
    let mut untagged = Blob::new();
    matter.save(&mut untagged);
    let before = matter.debris.hash();
    matter.retain_factory_panels(0, KilFactoryT1);
    assert_ne!(before, matter.debris.hash());
    let once = matter.debris.hash();
    matter.retain_factory_panels(0, KilFactoryT2);
    assert_eq!(once, matter.debris.hash());
    let mut tagged = Blob::new();
    matter.save(&mut tagged);
    for bytes in [&untagged.v, &tagged.v] {
        let copy = load(bytes).unwrap();
        assert_eq!(copy.debris.hash(), once);
        let panel = copy.debris.fragments[0].chunk.as_ref().unwrap();
        assert_eq!(panel.prior_kil(), 1);
        assert_eq!(panel.dents.get(&roof), Some(&37));
        assert_eq!(copy.debris.fragments[1].chunk.as_ref().unwrap().prior_kil(), 0);
        let mut saved = Blob::new();
        copy.save(&mut saved);
        assert_eq!(saved.v, tagged.v);
    }
    let changes: Vec<_> = tagged.v.iter().zip(&untagged.v).enumerate()
        .filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
    assert_eq!(changes.len(), 1);
    for bad in [3, 5, 10, 14, 18, 255] {
        tagged.v[changes[0]] = bad;
        assert!(load(&tagged.v).is_none(), "accepted invalid panel tag {bad}");
    }
}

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
        #[cfg(not(feature = "foundry"))]
        let layout = RangeLayout::from_ron(scene).unwrap();
        #[cfg(feature = "foundry")]
        let layout = {
            let _ = scene;
            let raw = include_str!("../../../data/asset-studio/fleet/meridian/scene.ron");
            let mut l = RangeLayout::from_ron(raw).unwrap();
            l.clear_unit_bodies();
            l.units[0].kind = if name == "strider" {
                modding::range::RangeUnitKind::Strider
            } else {
                modding::range::RangeUnitKind::Meridian
            };
            l.units[0].at = [256, 80, 256];
            l.target = l.units[0].at;
            l
        };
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
            #[cfg(not(feature = "foundry"))]
            _ => unit.body.legs[2].thigh as usize,
            #[cfg(feature = "foundry")]
            _ => unit.body.legs.get(2).unwrap_or(&unit.body.legs[0]).thigh as usize,
        };
        let vol = &unit.body.segments[seg].body.vol;
        let [nx, ny, nz] = [vol.nx, vol.ny, vol.nz].map(usize::from);
        #[cfg(not(feature = "foundry"))]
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
        #[cfg(feature = "foundry")]
        {
            let mut cells: Vec<_> = (0..nx)
                .flat_map(move |x| (0..ny).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
                .filter(|&[x, y, z]| vol.get(x, y, z))
                .collect();
            let seed = *cells
                .iter()
                .min_by_key(|&&[x, y, z]| {
                    let (dx, dz) = (x.abs_diff(nx / 2), z.abs_diff(nz / 2));
                    dx * dx + dz * dz / 2 + ny - 1 - y
                })
                .expect("occupied segment cells");
            cells.sort_by_key(|&c| {
                let d: usize = (0..3).map(|k| c[k].abs_diff(seed[k]).pow(2)).sum();
                (d, c)
            });
            let holes = (cells.len() / 12).clamp(1, 24);
            let dents = (cells.len() / 6).clamp(1, 48).min(cells.len() - holes);
            for (i, cell) in cells.into_iter().take(holes + dents).enumerate() {
                let cost = unit_work(&unit.body.segments[seg].body, cell, &sim.config);
                let work = if i < holes { cost } else { cost * 3 / 4 };
                unit.receive_seg_cell(seg, cell, work, &sim.config);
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
