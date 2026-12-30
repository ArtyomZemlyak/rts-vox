//! Small legal RON quotas must not freeze a crowded battle's waves.
use super::*;

fn crowded_waves(count: usize, capture: usize, propagation: usize) -> BlastRange {
    let layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(config, layout).unwrap();
    let mut tiny = config;
    tiny.half_cells = 2;
    tiny.cell_units = 1;
    tiny.energy = 1;
    tiny.material_energy_j = 0;
    tiny.capture_cells_per_tick = capture;
    tiny.wave_work_per_tick = propagation;
    // These are accepted mod configurations, not invalid zero budgets.
    tiny.validate().unwrap();
    r.battle.shell_config = tiny;
    assert_eq!(r.battle.shell_config.capture_cells_per_tick, capture);
    assert_eq!(r.battle.shell_config.wave_work_per_tick, propagation);
    // The tick's ceiling as small as one wave's budget: the legal quota
    // is smaller than the queue, as the shared quota was (ADR-681).
    ceilings(&mut r, capture, propagation);
    for i in 0..count {
        r.battle.waves.push(Burst {
            side: None,
            weapon: Weapon::Blast,
            wave: Explosion::begin(
                [320 + i as i32 * 5, 120, 336],
                &r.battle.shell_config,
                &r.units,
            ),
            energy: 0,
        });
    }
    r
}

fn ceilings(r: &mut BlastRange, capture: usize, work: usize) {
    let t = std::sync::Arc::make_mut(&mut r.battle.tuning);
    t.wave_capture_ceiling = capture;
    t.wave_work_ceiling = work;
    t.wave_contact_ceiling = work;
}

fn apply(r: &mut BlastRange) {
    let mut b = std::mem::replace(&mut r.battle, Battle::new(&r.units, 1));
    r.battle_waves(&mut b, &mut |_| {}, &|_, _| {});
    r.battle = b;
    r.tick += 1;
}

#[test]
fn crowded_waves_capture_even_when_the_legal_budget_is_smaller_than_the_queue() {
    for count in [3, 16] {
        let mut r = crowded_waves(count, 1, 1);
        for _ in 0..count {
            apply(&mut r);
        }
        assert_eq!(r.battle.waves.len(), count);
        assert!(
            r.battle.waves.iter().all(|w| w.wave.captured > 0),
            "a legal capture quota of one froze {count} waves"
        );
        for _ in 0..1200 {
            apply(&mut r);
            if r.battle.waves.is_empty() {
                break;
            }
        }
        assert!(
            r.battle.waves.is_empty(),
            "capture/propagation never completed"
        );
        assert!(r.matter.economy.ledger.balanced());
    }
}

#[test]
fn autonomous_battle_services_every_admitted_wave_under_a_tiny_shared_budget() {
    let mut r = crowded_waves(4, 1, 1);
    r.battle.autonomous = true;
    apply(&mut r);
    assert!(
        r.battle.waves.iter().all(|w| w.wave.captured > 0),
        "an accepted wave was held behind the shared limit"
    );
    assert_eq!(r.battle.wave_held[0], 0);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn accepted_waves_above_the_old_admission_limit_survive_a_snapshot() {
    let mut r = crowded_waves(20, 1, 1);
    r.battle.autonomous = true;
    assert!(r.battle.waves.len() > r.battle.tuning.max_waves);
    let saved = r.snapshot();
    let restored = BlastRange::restore(r.config, &saved).expect("restore all accepted waves");
    assert_eq!(restored.battle.waves.len(), 20);
    assert_eq!(restored.snapshot(), saved);
}

#[test]
fn crowded_waves_propagate_and_release_capacity_with_a_small_legal_budget() {
    let mut r = crowded_waves(16, 40000, 1);
    for _ in 0..32 {
        apply(&mut r);
        if r.battle.waves.is_empty() {
            break;
        }
    }
    assert!(
        r.battle.waves.is_empty(),
        "captured waves held admission forever"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn crowded_wave_budget_turn_survives_loading_a_partial_capture() {
    let mut a = crowded_waves(3, 2, 1);
    let mut b = crowded_waves(3, 2, 1);
    for _ in 0..2 {
        apply(&mut a);
        apply(&mut b);
    }
    assert!(
        a.battle.waves.iter().any(|w| w.wave.captured > 0),
        "no partial capture to save"
    );
    assert!(a.battle.waves.iter().all(|w| w.wave.capturing()));
    let mut bytes = Blob::new();
    b.battle.save(&mut bytes);
    b.battle.save_wave_contacts(&mut bytes);
    let mut scan = Scan::new(&bytes.v);
    let mut restored = Battle::new(&b.units, 1);
    restored.shell_config = b.battle.shell_config;
    // The ceilings are data, not saved state: the restored battle runs the
    // same tuning (ADR-681).
    restored.tuning = b.battle.tuning.clone();
    let allied: Vec<_> = (0..b.units.len()).map(|id| b.allied(id)).collect();
    restored
        .load(
            &mut scan,
            &b.units,
            b.size,
            b.turret_limits,
            (52, b.tick, &allied, allied.len()),
        )
        .unwrap();
    restored.load_wave_contacts(&mut scan, &b.units).unwrap();
    assert!(scan.ok() && scan.left() == 0);
    b.battle = restored;
    assert_eq!(a.state_hash(), b.state_hash());
    for _ in 0..160 {
        apply(&mut a);
        apply(&mut b);
        assert_eq!(a.state_hash(), b.state_hash(), "saved budget turn changed");
        if a.battle.waves.is_empty() {
            break;
        }
    }
    assert!(a.battle.waves.is_empty());
}

/// Re-qualified for ADR-681: the shared quota split into shares is gone;
/// each wave takes its preset's own budget while the tick's ceiling over
/// all waves lasts. The ceiling still caps the tick, a wave past it waits
/// and is counted, and the rotation brings every wave into service.
#[test]
fn wave_ceilings_hold_the_tick_and_rotate_every_wave_into_service() {
    for count in [1, 3, 16] {
        for ceiling in [1, 2, 5] {
            let mut r = crowded_waves(count, 1, 1);
            ceilings(&mut r, ceiling, ceiling);
            let mut served = vec![0; count];
            for _ in 0..count {
                let before: Vec<_> = r.battle.waves.iter().map(|w| w.wave.captured).collect();
                apply(&mut r);
                assert_eq!(r.battle.waves.len(), count);
                let mut charged = 0;
                for (k, w) in r.battle.waves.iter().enumerate() {
                    if w.wave.captured > before[k] {
                        served[k] += 1;
                        charged += 1;
                    }
                }
                assert!(charged <= ceiling, "the ceiling did not cap the tick");
                assert_eq!(r.battle.wave_held[0], count.saturating_sub(ceiling));
            }
            assert!(
                served.iter().all(|&s| s >= 1),
                "a wave never came into service: {served:?}"
            );
        }
    }
}

/// A wave's side survives a snapshot (version 60), and a wave restored
/// from an older one has none and counts against neither half (ADR-649).
#[test]
fn wave_sides_survive_a_snapshot() {
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    for u in &mut layout.units {
        u.kind = RangeUnitKind::Tank;
    }
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(config, layout).unwrap();
    for i in 0..3 {
        r.battle.waves.push(Burst {
            side: None,
            weapon: Weapon::Blast,
            wave: Explosion::begin([320 + i * 5, 120, 336], &r.battle.shell_config, &r.units),
            energy: 0,
        });
    }
    r.battle.waves[0].side = Some(true);
    r.battle.waves[1].side = Some(false);
    let saved = r.snapshot();
    assert_eq!(u32::from_le_bytes(saved[8..12].try_into().unwrap()), 60);
    let restored = BlastRange::restore(r.config, &saved).unwrap();
    let sides: Vec<_> = restored.battle.waves.iter().map(|w| w.side).collect();
    assert_eq!(sides, [Some(true), Some(false), None]);
    assert_eq!(restored.state_hash(), r.state_hash());
    assert_eq!(restored.snapshot(), saved);
    // Waves with no side save in an older format without the section, as
    // before version 60, and come back with none: they count against the
    // whole ceiling only.
    for w in &mut r.battle.waves {
        w.side = None;
    }
    let older = r.snapshot();
    assert!(u32::from_le_bytes(older[8..12].try_into().unwrap()) < 60);
    let restored = BlastRange::restore(r.config, &older).unwrap();
    assert!(restored.battle.waves.iter().all(|w| w.side.is_none()));
}

#[test]
fn zero_pop_frontier_does_not_bypass_wave_work_ceiling_via_contact_budget() {
    let mut r = crowded_waves(0, 40000, 2);
    r.battle.shell_config.half_cells = 4;
    r.battle.shell_config.energy = 500;
    for i in 0..2 {
        r.battle.waves.push(Burst {
            side: None,
            weapon: Weapon::Blast,
            wave: Explosion::new(
                &r.world,
                [320 + i * 15, 120, 336],
                &r.battle.shell_config,
                &r.units,
            ),
            energy: 0,
        });
    }
    let t = std::sync::Arc::make_mut(&mut r.battle.tuning);
    t.wave_capture_ceiling = 80000;
    t.wave_work_ceiling = 2;
    t.wave_contact_ceiling = 8;
    r.tick = 0;
    apply(&mut r);
    assert_eq!(r.battle.waves.len(), 2);
    assert!(r.battle.waves[0].wave.wave.examined > 0);
    assert_eq!(
        r.battle.waves[1].wave.wave.examined, 0,
        "zero-pop wave popped heap cells through contact_budget"
    );
}

#[test]
fn autonomous_pool_pressure_relief_stops_at_configured_caps() {
    let mut r = crowded_waves(1, 40000, 1);
    r.layout.as_mut().unwrap().battle = true;
    r.battle.autonomous = true;
    r.battle.waves[0].energy = 1_000_000;
    r.battle.shell_config.material_energy_j = 1_000;
    let t = std::sync::Arc::make_mut(&mut r.battle.tuning);
    t.autonomous_pool_caps = [512, 1024, 2048, 256];
    r.matter.tuning.max_flying = 0;
    r.matter.tuning.max_fragments = 0;
    r.matter.tuning.max_resting_fragments = 1900;
    r.matter.tuning.max_claims = 0;
    r.matter.reserve_damage(true, 0);
    for step in 0..5 {
        r.tick = step * 10;
        r.relieve_autonomous_damage_pressure();
    }
    assert_eq!(r.matter.tuning.max_claims, 256);
    assert!(r.matter.tuning.max_flying >= 256 && r.matter.tuning.max_flying <= 512);
    assert!(r.matter.tuning.max_fragments >= 256 && r.matter.tuning.max_fragments <= 1024);
    assert!(r.matter.tuning.max_resting_fragments <= 2048);
}

#[test]
fn razlom_wave_rounds_rotate_across_ticks_while_preserving_round_order() {
    let mut r = crowded_waves(0, 40000, 1);
    assert!(r.units.len() >= 2);
    r.units[0].kind = RangeUnitKind::RazlomT3;
    r.units[1].kind = RangeUnitKind::RazlomT3;
    let wall_y = 24;
    let t = std::sync::Arc::make_mut(&mut r.battle.tuning);
    // Enough budget for one Razlom front through the concrete wall, not two.
    t.razlom_wave.half_width = 6;
    t.razlom_wave.half_height = 2;
    t.razlom_wave.speed = 40;
    t.razlom_wave.fracture_j_per_tick = 1_000_000_000;
    t.razlom_wave.cells_per_tick = 150;
    let mk_round = |owner: usize, z: i32| Round {
        switched: false,
        owner,
        weapon: Weapon::Laser,
        pos: [Fx::from_int(393), Fx::from_int(wall_y), Fx::from_int(z)],
        previous: [Fx::from_int(393), Fx::from_int(wall_y), Fx::from_int(z)],
        velocity: [Fx::from_int(40), Fx::ZERO, Fx::ZERO],
        distance: Fx::from_int(200),
    };
    r.battle.rounds = vec![mk_round(0, 310), mk_round(1, 360)];

    r.tick = 0;
    let mut b = std::mem::replace(&mut r.battle, Battle::new(&r.units, 1));
    r.battle_flight(&mut b);
    assert_eq!(b.rounds.len(), 2);
    assert_eq!([b.rounds[0].owner, b.rounds[1].owner], [0, 1]);
    let x0_after_t0 = b.rounds[0].pos[0];
    let x1_after_t0 = b.rounds[1].pos[0];
    assert!(x0_after_t0 > Fx::from_int(393), "slot 0 should advance on tick 0");
    assert_eq!(x1_after_t0, Fx::from_int(393), "slot 1 should wait on tick 0");

    r.tick = 1;
    r.battle_flight(&mut b);
    assert_eq!(b.rounds.len(), 2);
    assert_eq!([b.rounds[0].owner, b.rounds[1].owner], [0, 1]);
    assert_eq!(b.rounds[0].pos[0], x0_after_t0, "slot 0 should wait on tick 1");
    assert!(b.rounds[1].pos[0] > Fx::from_int(393), "slot 1 should advance on tick 1");
    r.battle = b;
}

#[test]
fn blast_range_rebake_roundtrips_snapshot_and_conserves_ledger() {
    let mut r = crowded_waves(0, 40000, 1);
    let baseline_initial = r.matter.economy.ledger.sunk_and_initial().1;
    let x = 280u32;
    let z = 320u32;
    let top_y = r.world.column_ceiling(x, z);
    assert!(top_y >= 2 && top_y + 2 < r.world.ny);
    assert_eq!(r.world.material(x, top_y, z), 0);
    assert!(r.world.solid(x, top_y - 1, z));

    let held = r
        .matter
        .economy
        .ledger
        .create(crate::matter::Kind::Debris, 0, u64::MAX);
    let amount = r.matter.economy.per_voxel(1);
    r.matter.economy.ledger.reveal(r.matter.economy.ground, amount);
    r.matter
        .economy
        .ledger
        .transfer(r.matter.economy.ground, held, amount);
    r.matter.debris.fragments.push(crate::burst::Fragment {
        id: 1,
        position: phys::V3::new(
            Fx::from_int(x as i32).add(Fx::from_ratio(1, 2)),
            Fx::from_int(top_y as i32).add(Fx::from_ratio(1, 2)),
            Fx::from_int(z as i32).add(Fx::from_ratio(1, 2)),
        ),
        velocity: phys::V3::ZERO,
        material: 1,
        paint: None,
        mm: voxel::unit::WORLD_MM,
        basis: crate::burst::IDENTITY,
        mass_g: 1200,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held,
        resting: true,
    });
    assert!(r.matter.economy.ledger.balanced());
    assert_eq!(r.rebake_settled_natural_debris(0, 16), 1);
    assert_eq!(r.world.material(x, top_y, z), 1);
    assert!(r.matter.debris.fragments.is_empty());
    assert_eq!(
        r.matter.economy.ledger.sunk_and_initial().1,
        baseline_initial
    );
    assert!(r.matter.economy.ledger.balanced());

    let saved = r.snapshot();
    let restored = BlastRange::restore(r.config, &saved).expect("restore rebaked terrain");
    assert_eq!(restored.world.material(x, top_y, z), 1);
    assert!(restored.matter.economy.ledger.balanced());
    assert_eq!(restored.state_hash(), r.state_hash());
}

#[test]
fn in_flight_razlom_front_preserves_launch_origin_and_width_across_restore() {
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.battle = true;
    layout.size = [640, 192, 640];
    layout.blocks.clear();
    layout.shields.clear();
    layout.course = None;
    layout.clear_min = [64, 64];
    layout.clear_max = [600, 600];
    layout.units = vec![
        modding::range::RangeUnitDef {
            weapon: None,
            kind: RangeUnitKind::RazlomT3,
            at: [170, 16, 336],
            allied: true,
        },
        modding::range::RangeUnitDef {
            weapon: None,
            kind: RangeUnitKind::Tank,
            at: [450, 16, 336],
            allied: false,
        },
    ];
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(config, layout).unwrap();
    r.start_battle().unwrap();
    let launch = [Fx::from_int(260), Fx::from_int(24), Fx::from_int(336)];
    r.battle.rounds.push(Round {
        switched: false,
        owner: 0,
        weapon: Weapon::Laser,
        pos: launch,
        previous: launch,
        velocity: [Fx::from_int(120), Fx::ZERO, Fx::ZERO],
        distance: Fx::from_int(300),
    });
    r.step();
    assert_eq!(r.battle.rounds.len(), 1);
    assert_eq!(r.battle.rounds[0].previous, launch);
    assert!(r.battle.rounds[0].pos[0] > launch[0]);

    let saved = r.snapshot();
    let mut restored = BlastRange::restore(r.config, &saved).expect("restore razlom origin");
    assert_eq!(restored.battle.rounds[0].previous, launch);
    assert_eq!(restored.state_hash(), r.state_hash());
    for _ in 0..4 {
        r.step();
        restored.step();
        assert_eq!(restored.state_hash(), r.state_hash());
    }
}
