use super::water::Water;
use super::*;
use voxel::Edit;

#[test]
fn water_free_flight_matches_gravity_and_preserves_a_falling_volume() {
    let w = world();
    let mut f = liquid(&w, [28, 56, 28], [30, 59, 30]);
    let volume = sum(&f);
    let mut copy = None;
    let mut previous = 56;
    let mut drops = Vec::new();
    for n in 1..=20 {
        f.step(&w, &[]);
        let low = f.cells().map(|(p, _)| p[1]).min().unwrap() as i32;
        let analytic = 56 - 98 * n * n / (2 * crate::TICKS_PER_SECOND * crate::TICKS_PER_SECOND);
        assert!(
            (low - analytic).abs() <= 1,
            "tick {n}: y={low}, ballistic y={analytic}"
        );
        assert_eq!(sum(&f), volume);
        assert!(
            f.cells()
                .all(|(p, _)| (28..30).contains(&p[0]) && (28..30).contains(&p[2])),
            "water must not diffuse sideways in free air"
        );
        assert_eq!(
            f.cells().count(),
            12,
            "the whole finite volume must fall together"
        );
        drops.push(previous - low);
        previous = low;
        if n == 7 {
            let mut b = fx::blob::Blob::new();
            f.save(&mut b);
            let mut restored = Water::new();
            restored
                .load(&mut fx::blob::Scan::new(&b.v), [64; 3])
                .unwrap();
            copy = Some(restored);
        } else if let Some(back) = &mut copy {
            back.step(&w, &[]);
            let mut a = fx::blob::Blob::new();
            let mut b = fx::blob::Blob::new();
            f.save(&mut a);
            back.save(&mut b);
            assert_eq!(a.v, b.v);
        }
    }
    assert!(
        drops[19] > drops[3],
        "free-flight velocity must actually accelerate"
    );
    f.step(&w, &[]);
    assert_eq!(
        f.cells().map(|(p, _)| p[1]).min(),
        Some(4),
        "5.2 m free fall must reach the floor by 1.05 s"
    );
    for _ in 0..30 {
        f.step(&w, &[]);
        assert_eq!(sum(&f), volume);
    }
    assert!(
        f.cells().all(|(p, _)| p[1] >= 4),
        "fast water must not tunnel through the ground"
    );
    assert!(
        f.cells().any(|(p, _)| p[1] == 4),
        "water must reach the floor"
    );
}

#[test]
fn water_free_fall_acceleration_does_not_depend_on_liquid_viscosity() {
    let w = world();
    let mut reference = None;
    for viscosity in [0, 200, 950] {
        let mut f = liquid(&w, [30, 56, 30], [31, 57, 31]);
        f.tuning.viscosity_milli = viscosity;
        let mut positions = Vec::new();
        for _ in 0..18 {
            f.step(&w, &[]);
            positions.push(f.cells().map(|(p, _)| p).collect::<Vec<_>>());
        }
        if let Some(expected) = &reference {
            assert_eq!(&positions, expected);
        } else {
            reference = Some(positions);
        }
    }
}

#[test]
fn water_falling_speed_is_available_through_the_whole_moving_column() {
    let w = world();
    let mut f = liquid(&w, [30, 50, 30], [31, 53, 31]);
    for _ in 0..5 {
        f.step(&w, &[]);
    }
    let column = f.cells().map(|(p, _)| p).collect::<Vec<_>>();
    let low = *column.iter().min_by_key(|p| p[1]).unwrap();
    let speed = f.falling_speed_at(low).expect("moving water speed");
    assert!(speed > Fx::ZERO);
    assert!(column.iter().all(|p| f.falling_speed_at(*p) == Some(speed)));
    assert_eq!(f.falling_speed_at([29, low[1], 30]), None);
}

#[test]
fn water_free_flight_moves_a_whole_column_even_with_one_work_item_per_tick() {
    let w = world();
    let mut slow = liquid(&w, [30, 40, 30], [31, 56, 31]);
    let mut normal = liquid(&w, [30, 40, 30], [31, 56, 31]);
    slow.tuning.checks_per_tick = 1;
    for _ in 0..15 {
        slow.step(&w, &[]);
        normal.step(&w, &[]);
        assert_eq!(
            slow.cells().collect::<Vec<_>>(),
            normal.cells().collect::<Vec<_>>()
        );
        assert!(slow.checks <= 1);
    }
}

#[test]
fn water_motion_rejects_corrupt_velocity_and_loads_legacy_volume_without_motion() {
    let w = world();
    let mut f = liquid(&w, [30, 50, 30], [31, 51, 31]);
    f.step(&w, &[]);
    let mut b = fx::blob::Blob::new();
    f.save_legacy(&mut b);
    let mut old = Water::new();
    old.load_legacy(&mut fx::blob::Scan::new(&b.v), [64; 3])
        .unwrap();
    assert!(!old.has_motion());
    assert_eq!(sum(&old), sum(&f));
    let mut motion = fx::blob::Blob::new();
    f.save_motion(&mut motion);
    assert!(motion.v.len() >= 40);
    motion.v[16..24].copy_from_slice(&(-1i64).to_le_bytes());
    assert!(old
        .load_motion(&mut fx::blob::Scan::new(&motion.v), [64; 3])
        .is_none());
}

struct Flat;
impl Generator for Flat {
    fn material(&self, _: u32, y: u32, _: u32) -> u16 {
        if y < 4 {
            6
        } else {
            0
        }
    }
}
fn world() -> World {
    World::new(64, 64, 64, 65536, Box::new(Flat))
}
fn put(w: &mut World, min: [u32; 3], max: [u32; 3], mat: u16) {
    for z in min[2]..max[2] {
        for y in min[1]..max[1] {
            for x in min[0]..max[0] {
                w.queue_transfer(Edit::put(x, y, z, mat));
            }
        }
    }
    w.flush_transfers();
}
fn liquid(w: &World, min: [i32; 3], max: [i32; 3]) -> Water {
    let mut l =
        modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
            .unwrap();
    l.blocks = vec![modding::range::RangeBlock {
        min,
        max,
        material: 11,
    }];
    let mut water = Water::new();
    water.seed(w, Some(&l));
    water
}
fn sum(w: &Water) -> u64 {
    w.cells().map(|(_, v)| u64::from(v)).sum()
}
#[test]
fn large_water_volume_spreads_promptly_and_preserves_mass() {
    let w = world();
    for (name, min, max) in [
        ("fall", [20, 35, 20], [28, 43, 28]),
        ("spread", [20, 4, 18], [37, 16, 54]),
    ] {
        let mut water = liquid(&w, min, max);
        let total = sum(&water);
        for tick in 1..=20 {
            water.step(&w, &[]);
            if [1, 5, 10, 20].contains(&tick) {
                let low = water.cells().map(|(p, _)| p[1]).min().unwrap();
                let outside = water
                    .cells()
                    .filter(|(p, _)| {
                        p[0] < min[0] as u32
                            || p[0] >= max[0] as u32
                            || p[2] < min[2] as u32
                            || p[2] >= max[2] as u32
                    })
                    .map(|(_, v)| u64::from(v))
                    .sum::<u64>();
                if name == "fall" && tick == 10 {
                    assert_eq!(low, 23);
                }
                if name == "spread" && tick == 5 {
                    assert!(outside >= 1_000_000, "large pool barely moved: {outside}");
                }
                if name == "spread" && tick == 20 {
                    assert!(
                        outside >= 1_800_000,
                        "large pool spread too slowly: {outside}"
                    );
                }
            }
            assert_eq!(sum(&water), total);
        }
    }
}
#[test]
fn water_spread_from_a_grounded_column_is_prompt_and_conservative() {
    let w = world();
    let mut f = liquid(&w, [28, 4, 28], [32, 12, 32]);
    let initial = sum(&f);
    for tick in 1..=40 {
        f.step(&w, &[]);
        assert_eq!(sum(&f), initial);
        if [10, 20, 40].contains(&tick) {
            let threshold = f.tuning.units_per_voxel / 8;
            let reach = f
                .cells()
                .filter(|(p, v)| p[1] == 4 && *v >= threshold)
                .map(|(p, _)| p[0].abs_diff(30).max(p[2].abs_diff(30)))
                .max()
                .unwrap_or(0);
            let sum_axis = |axis: usize, low: bool| {
                f.cells()
                    .filter(|(p, _)| if low { p[axis] < 28 } else { p[axis] >= 32 })
                    .map(|(_, v)| u64::from(v))
                    .sum::<u64>()
            };
            eprintln!("tick={tick} reach={reach} cells={} active={} checks={} transfers={} outward=[{},{},{},{}]",f.stats().cells,f.stats().active,f.checks,f.transfers,sum_axis(0,true),sum_axis(0,false),sum_axis(2,true),sum_axis(2,false));
            if tick == 20 {
                assert!(reach >= 9, "water spread too slowly: reach={reach}");
                assert!(
                    [
                        sum_axis(0, true),
                        sum_axis(0, false),
                        sum_axis(2, true),
                        sum_axis(2, false)
                    ]
                    .into_iter()
                    .all(|v| v > initial / 5),
                    "the flow favours one direction"
                );
            }
        }
    }
}
#[test]
fn faster_water_respects_a_wall_and_passes_through_an_opening() {
    let mut w = world();
    put(&mut w, [30, 4, 1], [31, 24, 63], 2);
    let mut f = liquid(&w, [25, 4, 28], [29, 10, 32]);
    let volume = sum(&f);
    for _ in 0..30 {
        f.step(&w, &[]);
    }
    assert!(
        f.cells().all(|(p, _)| p[0] < 30),
        "water crossed a closed wall"
    );
    assert_eq!(sum(&f), volume);
    put(&mut w, [30, 4, 27], [31, 9, 33], 0);
    f.observe(w.edits(), [64; 3]);
    for _ in 0..45 {
        f.step(&w, &[]);
    }
    let beyond = f
        .cells()
        .filter(|(p, _)| p[0] > 30)
        .map(|(_, v)| u64::from(v))
        .sum::<u64>();
    assert!(
        beyond >= u64::from(f.tuning.units_per_voxel),
        "water did not cross the opening"
    );
    assert_eq!(sum(&f), volume);
}
fn basin(w: &mut World) {
    for (min, max) in [
        ([12, 4, 12], [14, 24, 42]),
        ([40, 4, 12], [42, 24, 42]),
        ([14, 4, 12], [40, 24, 14]),
        ([14, 4, 40], [40, 24, 42]),
    ] {
        put(w, min, max, 2);
    }
}

#[test]
fn water_falls_spreads_and_preserves_exact_subvoxel_volume() {
    let mut w = world();
    basin(&mut w);
    let mut f = liquid(&w, [24, 20, 24], [28, 24, 28]);
    let volume = sum(&f);
    for _ in 0..700 {
        f.step(&w, &[]);
        assert_eq!(sum(&f), volume);
    }
    assert!(f.cells().all(|(p, _)| p[1] < 8), "water stayed aloft");
    assert!(
        f.cells().any(|(p, _)| p[0] < 24 || p[0] >= 28),
        "water did not spread"
    );
    assert!(f
        .cells()
        .all(|(p, _)| p[0] >= 14 && p[0] < 40 && p[2] >= 14 && p[2] < 40));
    assert_eq!(volume, 64 * u64::from(f.tuning.units_per_voxel));
}

#[test]
fn water_pressure_equalizes_vessels_through_a_submerged_passage() {
    let mut w = world();
    basin(&mut w);
    // Divider touches both side walls; its only opening is below y=6.
    put(&mut w, [26, 6, 14], [28, 24, 40], 2);
    let mut f = liquid(&w, [14, 4, 14], [26, 12, 40]);
    let volume = sum(&f);
    for _ in 0..900 {
        f.step(&w, &[]);
    }
    assert_eq!(sum(&f), volume);
    let left: u64 = f
        .cells()
        .filter(|(p, _)| p[0] < 26)
        .map(|(_, v)| u64::from(v))
        .sum();
    let right: u64 = f
        .cells()
        .filter(|(p, _)| p[0] >= 28)
        .map(|(_, v)| u64::from(v))
        .sum();
    assert!(
        right > volume / 4,
        "pressure never filled the far reservoir: {left} {right}"
    );
    assert!(
        f.cells()
            .any(|(p, v)| p[0] > 30 && p[1] >= 7 && v > f.tuning.units_per_voxel / 2),
        "no upward pressure flow"
    );
    assert!(
        left.abs_diff(right) < volume / 4,
        "levels did not approach each other: {left} {right}"
    );
}

#[test]
fn laboratory_vessels_move_water_much_faster_without_changing_volume() {
    let exp = modding::laboratory::experiments::stock()
        .into_iter()
        .find(|e| e.id == "water-vessels")
        .unwrap();
    let cfg =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut amounts = Vec::new();
    for legacy in [true, false] {
        let mut sim = BlastRange::with_layout(cfg, exp.layout.clone()).unwrap();
        if legacy {
            sim.water.tuning.pressure_checks = 2048;
            sim.water.tuning.pressure_packets = 64;
            sim.water.tuning.pressure_interval = 4;
            sim.water.tuning.transfers_per_tick = 1024;
        }
        let volume = sim.water.stats().initial_units;
        for _ in 0..10 {
            sim.water.step(&sim.world, &[]);
            assert_eq!(sim.water.stats().units, volume);
            assert!(sim.water.checks <= sim.water.tuning.checks_per_tick);
            assert!(sim.water.transfers <= sim.water.tuning.transfers_per_tick);
        }
        let right: u64 = sim
            .water
            .cells()
            .filter(|(p, _)| p[0] >= 385)
            .map(|(_, n)| u64::from(n))
            .sum();
        assert!(
            legacy || right > volume / 100,
            "new flow did not reach the second vessel"
        );
        amounts.push(right);
    }
    assert!(
        amounts[1] >= amounts[0].saturating_mul(10),
        "old={} new={}",
        amounts[0],
        amounts[1]
    );
}

#[test]
fn water_intact_dam_holds_then_opening_releases_the_same_water() {
    let mut w = world();
    basin(&mut w);
    put(&mut w, [26, 4, 14], [28, 24, 40], 2);
    let mut f = liquid(&w, [14, 4, 14], [26, 10, 40]);
    let volume = sum(&f);
    for _ in 0..200 {
        f.step(&w, &[]);
    }
    assert!(
        !f.cells().any(|(p, _)| p[0] >= 28),
        "water leaked through a wall"
    );
    put(&mut w, [26, 4, 22], [28, 8, 30], 0);
    f.observe(w.edits(), [64; 3]);
    for _ in 0..700 {
        f.step(&w, &[]);
    }
    assert!(
        f.cells()
            .any(|(p, v)| p[0] > 32 && v > f.tuning.units_per_voxel / 2),
        "opening did not release water"
    );
    assert_eq!(sum(&f), volume);
}

#[test]
fn water_inserting_a_solid_displaces_instead_of_destroying_liquid() {
    let mut w = world();
    basin(&mut w);
    let mut f = liquid(&w, [14, 4, 14], [40, 8, 40]);
    let volume = sum(&f);
    put(&mut w, [24, 4, 24], [28, 10, 28], 6);
    f.observe(w.edits(), [64; 3]);
    for _ in 0..600 {
        f.step(&w, &[]);
    }
    assert_eq!(sum(&f), volume);
    assert!(
        !f.cells().any(|(p, _)| w.solid(p[0], p[1], p[2])),
        "water stayed inside the inserted stone"
    );
}

#[test]
fn water_budget_midstream_restore_and_corruption_are_checked() {
    let mut w = world();
    basin(&mut w);
    let mut f = liquid(&w, [24, 18, 24], [28, 22, 28]);
    f.tuning.checks_per_tick = 7;
    f.tuning.transfers_per_tick = 5;
    for _ in 0..40 {
        f.step(&w, &[]);
        assert!(f.checks <= 7 && f.transfers <= 5);
    }
    assert!(f.stats().transferred > 0);
    let mut b = fx::blob::Blob::new();
    f.save(&mut b);
    let mut copy = Water::new();
    copy.load(&mut fx::blob::Scan::new(&b.v), [64; 3]).unwrap();
    copy.tuning = f.tuning.clone();
    for _ in 0..160 {
        f.step(&w, &[]);
        copy.step(&w, &[]);
        let mut a = fx::blob::Blob::new();
        let mut b = fx::blob::Blob::new();
        f.save(&mut a);
        copy.save(&mut b);
        assert_eq!(a.v, b.v);
    }
    let mut b = fx::blob::Blob::new();
    f.save(&mut b);
    b.v[0] ^= 1;
    assert!(Water::new()
        .load(&mut fx::blob::Scan::new(&b.v), [64; 3])
        .is_none());
}

#[test]
fn water_wood_floats_stone_sinks_and_draining_releases_a_float() {
    let mut w = world();
    basin(&mut w);
    let mats = modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
        .unwrap();
    let t = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    for mat in [5, 6] {
        let mut ww = world();
        basin(&mut ww);
        let mut f = liquid(&ww, [14, 4, 14], [40, 14, 40]);
        put(&mut ww, [24, 20, 24], [28, 24, 28], mat);
        let cells: Vec<_> = (24..28)
            .flat_map(|z| (20..24).flat_map(move |y| (24..28).map(move |x| (x, y, z))))
            .collect();
        let mut bodies = Bodies::new(8, crate::gravity_per_tick(&t));
        assert!(bodies.detach(&mut ww, &cells));
        ww.flush_transfers();
        for _ in 0..200 {
            bodies.step_supported(&mut ww, |b, w| f.support_body(b, w, &mats));
            ww.flush_transfers();
        }
        if mat == 5 {
            assert_eq!(bodies.list.len(), 1, "wood was baked into the river bottom");
            assert!(
                (10..=12).contains(&bodies.list[0].oy),
                "wood did not float near the surface: {}",
                bodies.list[0].oy
            );
            f = Water::new();
            for _ in 0..200 {
                bodies.step_supported(&mut ww, |b, w| f.support_body(b, w, &mats));
                ww.flush_transfers();
            }
            assert!(bodies.list.is_empty(), "drained float stayed in mid-air");
        } else {
            assert!(bodies.list.is_empty(), "stone floated");
            assert_eq!(ww.material(25, 4, 25), 6);
        }
    }
}

#[test]
fn water_authoring_is_not_solid_and_shared_engine_replays_with_fluid() {
    let e = modding::laboratory::experiments::stock()
        .into_iter()
        .find(|e| e.id == "water-fall")
        .unwrap();
    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(c, e.layout).unwrap();
    r.control();
    assert!(r.water.stats().units > 0);
    assert_eq!(r.world.material(384, 40, 336), 0);
    let mut column = [0; 64];
    r.world.column(384, 336, 0, &mut column);
    assert_eq!(column[40], 0);
    for _ in 0..30 {
        r.step();
    }
    let mut copy = BlastRange::restore(r.config, &r.snapshot()).expect("water checkpoint");
    let volume = r.water.stats().units;
    for _ in 0..180 {
        r.step();
        copy.step();
        assert_eq!(r.state_hash(), copy.state_hash());
    }
    assert_eq!(
        sum(&r.water) + r.water.stats().absorbed_units + r.water.stats().vapor_units,
        volume
    );
    assert_eq!(r.water.stats().units, volume);
    assert!(r.matter.economy.ledger.balanced());
    assert!(r.impact.is_none());
}

#[test]
fn water_wetting_cools_wood_and_keeps_liquid_absorbed_and_vapour_balanced() {
    let mut w = world();
    basin(&mut w);
    put(&mut w, [24, 4, 24], [28, 8, 28], 5);
    let mut f = liquid(&w, [14, 4, 14], [40, 8, 40]);
    let initial = f.stats().units;
    for _ in 0..40 {
        f.step(&w, &[]);
    }
    let p = [24, 5, 24];
    assert!(f.moisture(p) > 0, "wood never became wet");
    let mats = modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
        .unwrap();
    let mut h = crate::heat::Heat::default();
    h.add(&w, p, 240);
    f.cool(&w, &mut h, &mats);
    assert!(h.cell(p).heat < 120, "wet wood did not cool");
    assert!(f.stats().vapor_units > 0);
    assert_eq!(f.stats().units, initial);
    put(&mut w, [24, 5, 24], [25, 6, 25], 0);
    for _ in 0..40 {
        f.step(&w, &[]);
    }
    assert_eq!(f.moisture(p), 0);
    assert_eq!(f.stats().units, initial);
    assert_eq!(
        sum(&f) + f.stats().absorbed_units + f.stats().vapor_units,
        initial
    );
    let mut b = fx::blob::Blob::new();
    f.save(&mut b);
    let mut copy = Water::new();
    copy.load(&mut fx::blob::Scan::new(&b.v), [64; 3]).unwrap();
    for _ in 0..20 {
        f.step(&w, &[]);
        copy.step(&w, &[]);
        let mut a = fx::blob::Blob::new();
        let mut b = fx::blob::Blob::new();
        f.save(&mut a);
        copy.save(&mut b);
        assert_eq!(a.v, b.v);
    }
}

#[test]
fn water_shared_float_scene_keeps_wood_dynamic_after_displacing_its_own_water() {
    let e = modding::laboratory::experiments::stock()
        .into_iter()
        .find(|e| e.id == "water-float")
        .unwrap();
    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(c, e.layout).unwrap();
    r.control();
    assert!(!r.world.solid(376, 20, 330));
    for _ in 0..300 {
        r.step();
    }
    assert!(
        r.bodies
            .list
            .iter()
            .any(|b| b.voxels.first().is_some_and(|v| v.mat == 5) && b.oy >= 23),
        "wood sank after its own water displacement"
    );
    assert!(
        r.bodies
            .list
            .iter()
            .filter(|b| b.voxels.first().is_some_and(|v| v.mat == 6))
            .all(|b| b.resting && b.oy <= 20 && !b.can_fall(&r.world)),
        "stone remained above the basin floor"
    );
    assert_eq!(r.water.stats().units, r.water.stats().initial_units);
}

#[test]
fn starved_tall_falling_water_column_clamps_fraction_and_roundtrips_snapshot() {
    let w = World::new(64, 128, 64, 65536, Box::new(Flat));
    let mut f = Water::new();
    // Create many tall suspended columns and starve motion_checks so columns
    // wait tens of ticks between visits (previously causing fraction > ny and
    // snapshot load failure).
    f.tuning.motion.checks_per_tick = 160;
    for x in 10..26 {
        for y in 90..110 {
            assert!(f.edit_volume([x, y, 20], true));
        }
    }
    let initial = f.stats().initial_units;
    for _ in 0..80 {
        f.step(&w, &[]);
        assert_eq!(f.stats().units, initial);
        let mut b = fx::blob::Blob::new();
        f.save(&mut b);
        let mut restored = Water::new();
        restored.tuning = f.tuning.clone();
        restored
            .load(&mut fx::blob::Scan::new(&b.v), [64, 128, 64])
            .expect("starved falling water snapshot must always reload");
    }
}

#[test]
fn radial_heat_boils_epicentre_despite_large_river_at_lower_z_in_same_x_slab() {
    let w = World::new(64, 64, 64, 65536, Box::new(Flat));
    let mut f = Water::new();
    f.tuning.checks_per_tick = 64; // Tiny scan cap to force X-slab starvation if present.
    // Fill a large river at low Z (z=2..22) across the exact same X range.
    for x in 20..36 {
        for z in 2..22 {
            for y in 4..6 {
                assert!(f.edit_volume([x, y, z], true));
            }
        }
    }
    // Place target puddle at high Z (z=50) in the same X-slab.
    assert!(f.edit_volume([28, 4, 50], true));
    let before = f.amount([28, 4, 50]);
    f.absorb_radial_heat(&w, [28, 4, 50], 6, 8000);
    assert!(
        f.amount([28, 4, 50]) < before,
        "epicentre water must boil even when low-Z river exceeds checks_per_tick"
    );
    assert!(f.stats().vapor_units > 0);
    assert_eq!(f.stats().units, f.stats().initial_units);
}

#[test]
fn disconnected_and_oversized_pools_relax_round_robin_and_sleep() {
    let mut w = world();
    // Build two separate sealed stone basins (including impermeable floors)
    // at x=6..14 and x=40..50, z=10..20.
    for (x0, x1) in [(5u32, 15u32), (39u32, 51u32)] {
        put(&mut w, [x0, 3, 9], [x1 + 1, 4, 22], 6);
        for z in 9..=21 {
            for y in 4..12 {
                put(&mut w, [x0, y, z], [x0 + 1, y + 1, z + 1], 6);
                put(&mut w, [x1, y, z], [x1 + 1, y + 1, z + 1], 6);
            }
        }
        for x in x0..=x1 {
            for y in 4..12 {
                put(&mut w, [x, y, 9], [x + 1, y + 1, 10], 6);
                put(&mut w, [x, y, 21], [x + 1, y + 1, 22], 6);
            }
        }
    }
    let mut f = Water::new();
    // Cap pressure_checks below total cells so both oversized and disconnected
    // sleep paths are exercised.
    f.tuning.pressure_checks = 40;
    for x in 6..15 {
        for z in 10..21 {
            assert!(f.edit_volume([x, 4, z], true));
        }
    }
    for x in 40..51 {
        for z in 10..21 {
            assert!(f.edit_volume([x, 4, z], true));
        }
    }
    // Add an unequal mound in the second disconnected pool so round-robin
    // pressure projection must reach past the first pool to level it.
    assert!(f.edit_volume([45, 5, 15], true));
    let initial = f.stats().initial_units;
    assert!(f.cells().count() > f.tuning.pressure_checks * 4);
    for _ in 0..600 {
        f.step(&w, &[]);
        assert_eq!(f.stats().units, initial);
    }
    assert!(
        f.amount([45, 5, 15]) < f.tuning.units_per_voxel,
        "round-robin must relax the second disconnected pool"
    );
    assert!(
        !f.pressure_active(),
        "settled disconnected oversized pools must sleep instead of running BFS forever (active={}, cells={})",
        f.stats().active,
        f.stats().cells
    );
    // Snapshot roundtrip preserves pressure state identically.
    let mut b = fx::blob::Blob::new();
    f.save(&mut b);
    let mut copy = Water::new();
    copy.tuning = f.tuning.clone();
    copy.load(&mut fx::blob::Scan::new(&b.v), [64; 3]).unwrap();
    assert!(!copy.pressure_active());
    // Editing the second pool wakes pressure again.
    assert!(f.edit_volume([45, 5, 15], true));
    assert!(f.pressure_active());
}

#[test]
fn cached_body_buoyancy_floats_masted_wood_raft_and_sinks_wood_tipped_steel() {
    let mats =
        modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
            .unwrap();
    let mut w = world();
    // Deep water basin x=10..30, z=10..30, y=4..14.
    let f = liquid(&w, [10, 4, 10], [30, 14, 30]);
    // 1) Wooden raft 4x4x1 (y=12) with a tall 1x1x6 wooden mast (y=13..19):
    //    only 22 wood voxels inside a 4x7x4=112 box -> must float!
    let mut raft_cells = Vec::new();
    for x in 14..18 {
        for z in 14..18 {
            put(&mut w, [x, 12, z], [x + 1, 13, z + 1], 5);
            raft_cells.push((x, 12, z));
        }
    }
    for y in 13..19 {
        put(&mut w, [15, y, 15], [16, y + 1, 16], 5);
        raft_cells.push((15, y, 15));
    }
    // 2) Solid steel block 3x2x3 (17 steel voxels) with ONE wood voxel first in cells:
    //    must SINK despite voxels[0] being wood!
    let mut steel_cells = Vec::new();
    put(&mut w, [22, 11, 22], [23, 12, 23], 5); // wood voxel at index 0
    steel_cells.push((22, 11, 22));
    for x in 22..25 {
        for y in 11..13 {
            for z in 22..25 {
                if (x, y, z) == (22, 11, 22) {
                    continue;
                }
                put(&mut w, [x, y, z], [x + 1, y + 1, z + 1], 3);
                steel_cells.push((x, y, z));
            }
        }
    }
    let mut bodies = voxel::bodies::Bodies::new(16, Fx::from_ratio(1, 2));
    assert!(bodies.detach(&mut w, &raft_cells));
    assert!(bodies.detach(&mut w, &steel_cells));
    assert_eq!(bodies.list[1].voxels[0].mat, 5);
    assert!(
        f.support_body(&mut bodies.list[0], &w, &mats),
        "masted wooden raft must float using true voxel mass"
    );
    assert!(
        !f.support_body(&mut bodies.list[1], &w, &mats),
        "steel block with one wood voxel at index 0 must sink"
    );
    // Snapshot roundtrip preserves derived material_counts identically.
    let mut b = fx::blob::Blob::new();
    bodies.save(&mut b);
    let mut loaded = voxel::bodies::Bodies::new(16, Fx::from_ratio(1, 2));
    assert!(loaded.load(&mut fx::blob::Scan::new(&b.v)));
    assert!(f.support_body(&mut loaded.list[0], &w, &mats));
    assert!(!f.support_body(&mut loaded.list[1], &w, &mats));
}

#[test]
fn molten_steel_and_droplets_quench_against_water_and_heat_terrain() {
    let config =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut sim = BlastRange::new(config);
    sim.control();
    // Place molten steel (13) at [28, 17, 28] adjacent to water at [29, 17, 28]
    // on a stone floor at y=16.
    for x in 25..=32 {
        for z in 25..=32 {
            sim.world.queue_transfer(Edit::put(x, 16, z, 6));
            sim.world.queue_transfer(Edit::put(x, 17, z, 0));
            sim.world.queue_transfer(Edit::put(x, 18, z, 0));
        }
    }
    sim.world.queue_transfer(Edit::put(28, 17, 28, 13));
    sim.world.flush_transfers();
    sim.heat.add(&sim.world, [28, 17, 28], 1000);
    sim.heat.mark_molten([28, 17, 28]);
    assert!(sim.water.edit_volume([29, 17, 28], true));
    let initial_water = sim.water.stats().initial_units;
    sim.step();
    assert_eq!(
        sim.world.material(28, 17, 28),
        3,
        "molten steel adjacent to water must quench immediately into solid steel crust"
    );
    assert!(
        sim.water.stats().vapor_units > 0,
        "quenching molten steel must boil water into conserved steam"
    );
    assert_eq!(sim.water.stats().units, initial_water);
    assert!(sim.matter.economy.ledger.balanced());
}

#[test]
fn open_steel_frame_sinks_while_sealed_hull_floats_until_breached_and_survives_save() {
    let mats =
        modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
            .unwrap();
    let mut w = world();
    let f = liquid(&w, [6, 4, 6], [56, 22, 56]);

    // 1) Review #21 exact pair: 34-voxel steel rod (34x1x1) vs 34-voxel 12x12x12
    //    open 3-edge steel frame (density 785 vs water 100) — BOTH must sink!
    let mut rod_cells = Vec::new();
    for x in 10..44 {
        put(&mut w, [x, 8, 12], [x + 1, 9, 13], 3);
        rod_cells.push((x, 8, 12));
    }
    let mut frame_cells = Vec::new();
    for i in 0..12u32 {
        frame_cells.push((14 + i, 8, 20));
    }
    for j in 1..12u32 {
        frame_cells.push((25, 8, 20 + j));
    }
    for k in 1..12u32 {
        frame_cells.push((25, 8 + k, 31));
    }
    assert_eq!(rod_cells.len(), 34);
    assert_eq!(frame_cells.len(), 34);
    for &(x, y, z) in &frame_cells {
        put(&mut w, [x, y, z], [x + 1, y + 1, z + 1], 3);
    }

    // 2) Sealed 9x6x9 vitrified-sand pontoon (mat=12, density=160): 290 solid shell
    //    cells + 196 enclosed air cavity = 486 displaced cells -> effective density 96 < 100!
    let mut sealed_cells = Vec::new();
    for x in 10..19 {
        for y in 8..14 {
            for z in 36..45 {
                let on_shell =
                    x == 10 || x == 18 || y == 8 || y == 13 || z == 36 || z == 44;
                if on_shell {
                    put(&mut w, [x, y, z], [x + 1, y + 1, z + 1], 12);
                    sealed_cells.push((x, y, z));
                }
            }
        }
    }
    // 3) Identical 9x6x9 pontoon with a single 1-voxel breach in its side wall:
    //    interior cavity connects to exterior -> floods -> effective density 160 >= 100 -> sinks!
    let mut breached_cells = Vec::new();
    for x in 32..41 {
        for y in 8..14 {
            for z in 36..45 {
                let on_shell =
                    x == 32 || x == 40 || y == 8 || y == 13 || z == 36 || z == 44;
                let breach = (x, y, z) == (32, 10, 40);
                if on_shell && !breach {
                    put(&mut w, [x, y, z], [x + 1, y + 1, z + 1], 12);
                    breached_cells.push((x, y, z));
                }
            }
        }
    }
    // 4) Partial immersion check: 4x4x4 solid wood block (density=70 -> needs >=3 layers
    //    submerged out of 4; at y=20 where only 2 water layers 20..22 touch it, must NOT
    //    support; at y=19 where 3 layers 19..22 touch it, MUST support without rising!).
    let mut wood_cube = Vec::new();
    for x in 44..48 {
        for y in 20..24 {
            for z in 14..18 {
                put(&mut w, [x, y, z], [x + 1, y + 1, z + 1], 5);
                wood_cube.push((x, y, z));
            }
        }
    }

    let mut bodies = voxel::bodies::Bodies::new(16, Fx::from_ratio(1, 2));
    assert!(bodies.detach(&mut w, &rod_cells));
    assert!(bodies.detach(&mut w, &frame_cells));
    assert!(bodies.detach(&mut w, &sealed_cells));
    assert!(bodies.detach(&mut w, &breached_cells));
    assert!(bodies.detach(&mut w, &wood_cube));
    w.flush_transfers();

    let mut snap = fx::blob::Blob::new();
    bodies.save(&mut snap);
    let mut restored = voxel::bodies::Bodies::new(16, Fx::from_ratio(1, 2));
    assert!(restored.load(&mut fx::blob::Scan::new(&snap.v)));

    for set in [&mut bodies, &mut restored] {
        let oy_frame_before = set.list[1].oy;
        assert!(!f.support_body(&mut set.list[0], &w, &mats), "steel rod must sink");
        assert!(
            !f.support_body(&mut set.list[1], &w, &mats),
            "12x12x12 open steel frame must sink, not float on empty AABB air"
        );
        assert_eq!(set.list[1].oy, oy_frame_before, "open steel frame must not rise");
        assert!(
            f.support_body(&mut set.list[2], &w, &mats),
            "sealed hollow pontoon must float via enclosed cavity displacement"
        );
        assert!(
            !f.support_body(&mut set.list[3], &w, &mats),
            "breached hollow pontoon must flood its cavity and sink"
        );
        assert!(
            !f.support_body(&mut set.list[4], &w, &mats),
            "4x4x4 wood block with only 2/4 layers submerged (50% < 70%) must sink further"
        );
        set.list[4].oy = 19; // 3/4 layers submerged (75% >= 70%)
        assert!(
            f.support_body(&mut set.list[4], &w, &mats),
            "4x4x4 wood block with 3/4 layers submerged must float"
        );
        assert_eq!(
            set.list[4].oy, 19,
            "draft-equilibrium wood block must rest at y=19 without bobbing up to y=20"
        );
    }
}

#[test]
fn occluded_cell_displaces_at_exact_max_cells_and_brick_cap_while_rejecting_partial_split() {
    // 1) Review #22 exact reproducer: 63 sealed 1-cell pockets + 1 occluded cell
    //    at [24, 7, 24] (also crossing the 8x8x8 brick boundary y=7 -> y=8!) with
    //    `max_cells = 64` and thermal remainder carried along.
    let mut w = world();
    let mut f = Water::new();
    f.tuning.max_cells = 64;
    for idx in 0..63u32 {
        let px = 4 + (idx % 9) * 5;
        let pz = 4 + (idx / 9) * 5;
        let py = 5;
        for dx in -1i32..=1 {
            for dy in -1i32..=1 {
                for dz in -1i32..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    put(
                        &mut w,
                        [(px as i32 + dx) as u32, (py as i32 + dy) as u32, (pz as i32 + dz) as u32],
                        [
                            (px as i32 + dx + 1) as u32,
                            (py as i32 + dy + 1) as u32,
                            (pz as i32 + dz + 1) as u32,
                        ],
                        6,
                    );
                }
            }
        }
        assert!(f.edit_volume([px, py, pz], true));
    }
    let src = [52u32, 7, 52]; // y=7 (`by=0`), air above at [52, 8, 52] (`by=1`, crosses 8^3 brick!)
    for dx in -1i32..=1 {
        for dz in -1i32..=1 {
            put(
                &mut w,
                [(src[0] as i32 + dx) as u32, 6, (src[2] as i32 + dz) as u32],
                [
                    (src[0] as i32 + dx + 1) as u32,
                    7,
                    (src[2] as i32 + dz + 1) as u32,
                ],
                6,
            );
            if dx != 0 || dz != 0 {
                put(
                    &mut w,
                    [(src[0] as i32 + dx) as u32, 7, (src[2] as i32 + dz) as u32],
                    [
                        (src[0] as i32 + dx + 1) as u32,
                        9,
                        (src[2] as i32 + dz + 1) as u32,
                    ],
                    6,
                );
            }
        }
    }
    assert!(f.edit_volume(src, true));
    assert_eq!(f.stats().cells, 64);
    assert_eq!(f.stats().units, 64 * 4096);
    assert_eq!(f.absorb_heat(src, 5, [64; 3]), 5);

    // Partial split (`request < src`) into an empty cell at `max_cells == 64` MUST be refused!
    assert_eq!(f.transfer(src, [52, 8, 52], 2048, [64; 3]), 0);
    assert_eq!(f.amount(src), 4096);
    assert_eq!(f.amount([52, 8, 52]), 0);

    // Now occlude `src` with solid stone: full evacuation across y=7 -> y=8 MUST succeed!
    put(&mut w, src, [src[0] + 1, src[1] + 1, src[2] + 1], 6);
    f.observe(&[Edit::put(src[0], src[1], src[2], 6)], [64; 3]);
    for _ in 0..20 {
        f.step(&w, &[]);
    }
    assert_eq!(f.amount(src), 0, "no water may remain trapped inside solid stone at max_cells=64");
    assert_eq!(f.amount([52, 8, 52]), 4096, "full displaced volume must arrive above");
    assert_eq!(f.stats().cells, 64);
    assert_eq!(f.stats().units, 262_144);

    // Verify thermal remainder moved with the displaced cell and survives save/load!
    let mut b = fx::blob::Blob::new();
    f.save(&mut b);
    let mut copy = Water::new();
    copy.tuning = f.tuning.clone();
    copy.load(&mut fx::blob::Scan::new(&b.v), [64; 3]).unwrap();
    let rem_needed = f.tuning.evaporation_heat - 5;
    assert_eq!(copy.absorb_heat([52, 8, 52], rem_needed, [64; 3]), rem_needed);
    assert_eq!(copy.stats().vapor_units, 1);
}

#[test]
fn body_impact_carries_distinct_pore_moisture_along_grain_chain_and_survives_save() {
    // Review #23: three identical sand grains (mat=10) at [20,4,20], [21,4,20], [22,4,20]
    // with distinct pore moistures (120, 340, 620) in a sealed stone channel open at +X ([23,4,20]).
    let run_case = |budget: u32, body_width: u32| {
        let cfg =
            ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut sim = BlastRange::new(cfg);
        sim.control();
        sim.water.tuning.drying_units = 0;
        sim.water.tuning.capillary_units = 0;
        sim.granular.tuning.contact_moves_per_tick = budget;
        // Build stone floor y=3 and channel side walls z=19, z=21, back wall x=19.
        for x in 18..=26 {
            for z in 18..=22 {
                sim.world.queue_transfer(Edit::put(x, 3, z, 6));
                for y in 4..=10 {
                    let wall = z == 19 || z == 21 || x == 19;
                    sim.world
                        .queue_transfer(Edit::put(x, y, z, if wall && y == 4 { 6 } else { 0 }));
                }
            }
        }
        for x in [20u32, 21, 22] {
            sim.world.queue_transfer(Edit::put(x, 4, 20, 10));
        }
        sim.world.flush_transfers();
        // Seed exact distinct pore moistures (120, 340, 620) in isolated wells at y=5
        // (temporary stone dividers prevent liquid from spreading across x=19..23 before soaking).
        for x in [20u32, 21, 22] {
            sim.world.queue_transfer(Edit::put(x - 1, 5, 20, 6));
            sim.world.queue_transfer(Edit::put(x + 1, 5, 20, 6));
            sim.world.queue_transfer(Edit::put(x, 5, 19, 6));
            sim.world.queue_transfer(Edit::put(x, 5, 21, 6));
            sim.world.flush_transfers();
            let target_m = match x {
                20 => 120u32,
                21 => 340,
                _ => 620,
            };
            assert!(sim.water.edit_volume([x, 5, 20], true));
            let excess = 4096 - target_m;
            assert_eq!(sim.water.absorb_heat([x, 5, 20], excess * 8, sim.size), excess * 8);
            assert_eq!(sim.water.amount([x, 5, 20]), target_m);
            while sim.water.amount([x, 5, 20]) > 0 {
                sim.water.step(&sim.world, &[]);
            }
            assert_eq!(sim.water.moisture([x, 4, 20]), target_m);
            sim.world.queue_transfer(Edit::put(x - 1, 5, 20, 0));
            sim.world.queue_transfer(Edit::put(x + 1, 5, 20, 0));
            sim.world.queue_transfer(Edit::put(x, 5, 19, 0));
            sim.world.queue_transfer(Edit::put(x, 5, 21, 0));
            sim.world.flush_transfers();
        }
        // Detach a heavy falling stone body right above `[20..20+body_width, 5, 20]`.
        let mut body_cells = Vec::new();
        for x in 20..(20 + body_width) {
            for y in 6..9 {
                sim.world.queue_transfer(Edit::put(x, y, 20, 6));
                body_cells.push((x, y, 20));
            }
        }
        sim.world.flush_transfers();
        assert!(sim.bodies.detach(&mut sim.world, &body_cells));
        sim.world.flush_transfers();
        sim.bodies.list[0].fresh = false;
        sim.bodies.list[0].fallen = 4;
        sim.bodies.list[0].oy = 5;
        sim.bodies.list[0].vy = Fx::ONE;

        sim.step();
        let snap = sim.snapshot();
        let mut restored = BlastRange::restore(sim.config, &snap).unwrap();
        restored.water.tuning.drying_units = 0;
        restored.water.tuning.capillary_units = 0;
        restored.granular.tuning.contact_moves_per_tick = budget;
        assert_eq!(sim.state_hash(), restored.state_hash());
        (sim, restored)
    };

    // Case A: budget=3, 1-wide body at x=20 pushes all three grains +X:
    // [20]->[21] (120), [21]->[22] (340), [22]->[23] (620), leaving [20] vacated (0).
    let (mut sim_a, mut res_a) = run_case(3, 1);
    for s in [&sim_a, &res_a] {
        assert_eq!(s.water.moisture([20, 4, 20]), 0);
        assert_eq!(s.water.moisture([21, 4, 20]), 120);
        assert_eq!(s.water.moisture([22, 4, 20]), 340);
        assert_eq!(s.water.moisture([23, 4, 20]), 620);
    }
    sim_a.step();
    res_a.step();
    assert_eq!(sim_a.state_hash(), res_a.state_hash());

    // Case B: tighter budget=2 with 2-wide body covering x=20..22:
    // x=20 needs 3 moves (>2, skipped), x=21 needs 2 moves (<=2, shifts [21]->[22] (340)
    // and [22]->[23] (620), while [20] keeps its sand & 120 moisture!).
    let (sim_b, res_b) = run_case(2, 2);
    for s in [&sim_b, &res_b] {
        assert_eq!(s.world.material(20, 4, 20), 10);
        assert_eq!(s.water.moisture([20, 4, 20]), 120);
        assert_eq!(s.water.moisture([21, 4, 20]), 0);
        assert_eq!(s.world.material(22, 4, 20), 10);
        assert_eq!(s.water.moisture([22, 4, 20]), 340);
        assert_eq!(s.world.material(23, 4, 20), 10);
        assert_eq!(s.water.moisture([23, 4, 20]), 620);
    }
}
