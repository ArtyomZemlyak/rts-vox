//! Comprehensive headless tests for modular multi-lane railways, moving
//! mounted buildings, one-way mobile shields, native tunnels/trenches,
//! level crossings, consist-mass ramming, `Ledger` conservation, and
//! bit-exact snapshot/restore + multi-worker determinism.

use super::{
    battle::commands::{Command, Outcome},
    rail::{LoaderMode, SectionKind, TrainState},
    BlastRange,
};
use fx::Fx;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeBlock, RangeLayout, RangeUnitDef, RangeUnitKind},
};

fn flat_rail_range(size: [u32; 3], extra_blocks: Vec<RangeBlock>, extra_units: Vec<RangeUnitDef>) -> BlastRange {
    let size = [size[0].max(128), size[1].max(128), size[2].max(128)];
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.size = size;
    layout.ground_level = 16;
    layout.clear_min = [16, 16];
    layout.clear_max = [size[0] as i32 - 16, size[2] as i32 - 16];
    layout.blocks = extra_blocks;
    layout.shields.clear();
    layout.course = None;
    layout.battle = true;
    layout.endless_battle = true;
    layout.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: true,
            at: [100, 16, 100],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [size[0] as i32 - 100, 16, size[2] as i32 - 100],
            weapon: None,
        },
    ];
    layout.units.extend(extra_units);
    let mut econ = modding::range_economy::RangeEconomy::stock();
    if let Some(b) = econ.balance.as_mut() {
        b.ai = None;
    }
    layout.economy = Some(econ);
    let mut r = BlastRange::with_layout(cfg, layout).unwrap();
    r.start_battle().unwrap();
    r
}

#[test]
fn rail_multi_lane_routing_sharing_and_conserved_construction() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    // Seed allied store so progressive construction can pay for concrete & steel voxels.
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r.matter.economy.ledger.generate(store, 200_000_000);
    assert!(r.matter.economy.ledger.balanced());

    // Build a 3-lane mainline (edge 0, prebuilt) branching at [500, 16, 400] into:
    // - 1-lane spur (edge 1, progressive conserved build!)
    // - 3-lane heavy branch (edge 2, prebuilt)
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [500, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[500, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [500, 16, 780]], 3, true)
        .unwrap();

    // Step until progressive conserved construction completes edge 1; check Ledger every tick!
    for _ in 0..40 {
        r.step();
        assert!(
            r.matter.economy.ledger.balanced(),
            "Ledger conservation violated during rail construction!"
        );
    }
    assert!(
        r.rails.as_ref().unwrap().edge_passable(1),
        "progressively built 1-lane spur must become Operational"
    );

    // Spawn 1-lane scout train AND 2-lane medium train simultaneously on the 3-lane mainline!
    let scout = r
        .spawn_rail_train_at(true, 1, 0, Fx::from_int(140), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .expect("1-lane train fits on 3-lane track");
    let medium = r
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(140),
            1,
            &[(RangeUnitKind::RailLoco, 2, 2), (RangeUnitKind::RailDeck, 2, 2)],
        )
        .expect("2-lane train shares remaining 2 lanes on 3-lane track");

    // Verify independent lane offsets [0..1] vs [1..3].
    {
        let rails = r.rails.as_ref().unwrap();
        let t_scout = rails.trains[usize::from(scout)].as_ref().unwrap();
        let t_med = rails.trains[usize::from(medium)].as_ref().unwrap();
        assert_eq!(t_scout.lane_offset, 0);
        assert_eq!(t_med.lane_offset, 1);
    }

    // 1-lane scout CAN dispatch onto the 1-lane spur (edge 1); 2-lane train MUST be rejected from 1-lane spur,
    // yet CAN dispatch onto the 3-lane heavy branch (edge 2)!
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: scout,
            target_edge: 1,
            target_s: 260,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: medium,
            target_edge: 1,
            target_s: 260,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: medium,
            target_edge: 2,
            target_s: 260,
        }),
        Outcome::Applied
    );

    for _ in 0..120 {
        r.step();
    }
    let rails = r.rails.as_ref().unwrap();
    assert_eq!(rails.trains[usize::from(scout)].as_ref().unwrap().edge, 1);
    assert_eq!(rails.trains[usize::from(medium)].as_ref().unwrap().edge, 2);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_trench_cover_and_crater_derailment() {
    // Author two raised rock embankments flanking z = 360..440 (trench walls 32 cells high = 3.2 m).
    let wall_n = RangeBlock {
        min: [100, 16, 300],
        max: [800, 48, 360],
        material: 6,
    };
    let wall_s = RangeBlock {
        min: [100, 16, 440],
        max: [800, 48, 500],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 96, 1024], vec![wall_n, wall_s], Vec::new());

    r.add_prebuilt_rail_for_test(&[[140, 16, 400], [740, 16, 400]], 1, true)
        .unwrap();

    // Track laid inside the excavated corridor must classify as SectionKind::Trench!
    {
        let rails = r.rails.as_ref().unwrap();
        let sec0 = rails.sections[0].as_ref().unwrap();
        assert_eq!(sec0.kind, SectionKind::Trench);
        assert!(sec0.trench_depth >= rails.tuning.trench_cover_depth_cells);
    }

    // Real 3D LOS from an enemy shooter at z=240 (outside north trench wall) to the
    // sunken train at z=400, y=28 must be physically occluded by the rock wall!
    let blocked = !voxel::los::line_of_sight(&r.world, (400, 28, 240), (400, 28, 400)).clear;
    assert!(blocked, "fortified trench wall must physically block flat 3D LOS");

    // Spawn and accelerate a train down the trench.
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(100),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 560,
        }),
        Outcome::Applied
    );
    for _ in 0..25 {
        r.step();
    }
    assert!(
        r.rails.as_ref().unwrap().train_speed_cells_s(tid) > Fx::from_int(20),
        "train must accelerate down the trench"
    );

    // Blast a deep crater right ahead of the moving train across the next section!
    let lead_x = r.units[r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id]
        .motion
        .pos[0]
        .to_int_trunc();
    for y in 4..=18 {
        for z in 380..=420 {
            for x in (lead_x + 30)..=(lead_x + 190).min(730) {
                r.world.queue_dig(x as u32, y as u32, z as u32);
            }
        }
    }
    r.world.flush();
    r.world_changed.columns(
        ((lead_x + 30)..=(lead_x + 190).min(730))
            .flat_map(|x| (380..=420).map(move |z| [x, z])),
    );

    // Step until the train hits the broken section and derails!
    let mut derailed = false;
    for _ in 0..40 {
        r.step();
        if r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .state
            == TrainState::DerailSettled
        {
            derailed = true;
            break;
        }
    }
    assert!(derailed, "high-speed train entering cratered track section must derail");
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn moving_buildings_on_wide_deck_and_one_way_mobile_shield() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [200, 16, 200],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT1,
                allied: true,
                at: [360, 16, 200],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::ArtilleryTurretT2,
                allied: true,
                at: [300, 16, 560],
                weapon: None,
            },
        ],
    );
    let turret_id = 2usize;
    let plant_id = 3usize;
    let arty_id = 4usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [860, 16, 400]], 3, true)
        .unwrap();

    // Spawn a 3-lane front-pushing fortress consist: twin side-by-side locos + 3-lane x 3-slot flat deck.
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(320),
            1,
            &[(RangeUnitKind::RailLoco, 2, 2), (RangeUnitKind::RailDeck, 3, 3)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;

    // Mount real TurretT1, PowerPlantT1, and ArtilleryTurretT2 directly onto the 3-lane RailDeck
    // with non-overlapping deck placements!
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_id,
            offset: [56, 16, -34],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: plant_id,
            offset: [0, 16, 36],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: arty_id,
            offset: [-36, 16, -24],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(!r.is_immobile(turret_id), "mounted turret must be mobile");

    // Attach a moving one-way faction RangeShield dome to the deck!
    let sh_idx = r.spawn_unit_owned_shield(deck_uid, 90).unwrap();

    // Verify stop-and-brace increments while stationary!
    for _ in 0..22 {
        r.step();
    }
    assert!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .brace_ticks
            >= 20,
        "stationary heavy artillery deck must finish stop-and-brace lock"
    );

    let start_turret_x = r.units[turret_id].motion.pos[0];
    let start_shield_x = r.shields[sh_idx].at[0];

    // Dispatch the fortress train forward and verify turret, plant, and shield move together!
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 680,
        }),
        Outcome::Applied
    );
    for _ in 0..45 {
        r.step();
    }
    assert!(
        r.units[turret_id].motion.pos[0] > start_turret_x.add(Fx::from_int(50)),
        "mounted TurretT1 must travel along with its RailDeck"
    );
    assert!(
        r.shields[sh_idx].at[0] > start_shield_x + 50,
        "owned mobile RangeShield must track its moving host deck"
    );
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .brace_ticks,
        0,
        "moving heavy artillery deck must release brace lock"
    );

    // One-way dome check: allied outbound shot from inside passes cleanly (`None`);
    // enemy inbound shot from outside is intercepted (`Some(sh_idx)`)!
    let center = r.shields[sh_idx].at;
    let outside = [center[0] + 130, center[1], center[2]];
    assert_eq!(
        r.dome_crossed_for(center, outside, Some(true)),
        None,
        "allied outbound fire must exit freely through its own train dome"
    );
    assert_eq!(
        r.dome_crossed_for(outside, center, Some(false)),
        Some(sh_idx),
        "enemy inbound fire must be intercepted by the moving train dome"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn native_horizontal_tunnel_boring_fills_ore_wagons_and_conserves_matter() {
    // Solid cohesive rock ridge (mat = 6) rising to y = 84 across x = 340..560.
    let mountain = RangeBlock {
        min: [340, 16, 260],
        max: [560, 84, 540],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 112, 1024], vec![mountain], Vec::new());

    // Build approach track right up to the mountain face.
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [340, 16, 400]], 1, true)
        .unwrap();

    // Spawn RailBorer «Крот» nose + RailWagon + RailLoco facing +X into the mountain.
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(215),
            1,
            &[
                (RangeUnitKind::RailBorer, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
                (RangeUnitKind::RailLoco, 1, 2),
            ],
        )
        .unwrap();
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;

    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Applied
    );
    for _ in 0..20 {
        r.step();
    }

    // Tunnel gallery inside rock mountain at y=28 must now be hollowed out while
    // overhead cohesive rock roof at y=76 remains solid!
    assert!(!r.world.solid(344, 28, 400), "RailBorer must carve horizontal tunnel opening");
    assert!(r.world.solid(344, 76, 400), "cohesive rock roof above tunnel must stay intact");

    let (held, cap) = r.tank_fill(wagon_uid).expect("RailWagon exposes live cargo fill");
    assert!(held > 0 && held <= cap, "excavated tunnel rock must load into trailing RailWagon");
    assert!(
        r.matter.economy.ledger.balanced(),
        "horizontal tunnel boring must preserve Ledger balance to 1 IU"
    );
}

#[test]
fn rail_snapshot_restore_multiworker_and_published_frame_parity() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            allied: true,
            at: [200, 16, 400],
            weapon: None,
        }],
    );
    let turret_id = 2usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 2, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 420 }),
        Outcome::Applied
    );

    let tid = r
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(180),
            1,
            &[
                (RangeUnitKind::RailLoco, 2, 2),
                (RangeUnitKind::RailDeck, 2, 2),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[2]
        .unit_id;
    let wagon_cid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[2]
        .cargo
        .unwrap();
    r.matter.economy.ledger.generate(wagon_cid, 90_000_000);

    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_id,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    r.spawn_unit_owned_shield(deck_uid, 80).unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 640,
        }),
        Outcome::Applied
    );

    for _ in 0..20 {
        r.step();
    }

    // Snapshot mid-transit via envelope 99 and restore onto 1-worker and 4-worker replicas!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let mut last_sec = ("none", 0usize, None);
    let mut restored_1 = BlastRange::restore_observed(cfg.clone(), &snap, |sec, off, uid| {
        last_sec = (sec, off, uid);
    })
    .unwrap_or_else(|| panic!("envelope 99 restore failed at {:?}", last_sec));
    let mut restored_4 =
        BlastRange::restore(cfg.clone(), &snap).expect("envelope 99 restore must succeed");
    assert!(restored_1.set_physics_workers(1));
    assert!(restored_1.set_navigation_workers(1));
    assert!(restored_4.set_physics_workers(4));
    assert!(restored_4.set_navigation_workers(4));
    assert_eq!(r.state_hash(), restored_1.state_hash());

    for _ in 0..35 {
        r.step();
        restored_1.step();
        restored_4.step();
    }
    assert_eq!(
        r.state_hash(),
        restored_1.state_hash(),
        "snapshot/restore mid-transit must stay bit-identical"
    );
    assert_eq!(
        restored_1.state_hash(),
        restored_4.state_hash(),
        "1-worker and 4-worker (physics + navigation) rail stepping must stay bit-identical"
    );

    // Verify PublishedSimFrame publishes PublishedRail, consist_of, & live wagon tank_fill to replica!
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    let mut replica = BlastRange::restore(cfg, &snap).unwrap();
    replica.set_replica_mode(true);
    replica.apply_published_frame(&mut frame);
    let pub_rail = replica
        .published_rail
        .as_ref()
        .expect("PublishedRail must populate client replica");
    assert_eq!(pub_rail.trains.len(), 1);
    assert_eq!(pub_rail.crossings.len(), 1);
    assert_eq!(replica.consist_of(wagon_uid), Some(tid));
    assert_eq!(replica.tank_fill(wagon_uid), r.tank_fill(wagon_uid));
}

#[test]
fn rail_loader_unloads_with_refining_yield_and_depot_assembles_cars() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [320, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [520, 16, 400],
                weapon: None,
            },
        ],
    );
    let loader_uid = 2usize;
    let depot_uid = 3usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 3, true)
        .unwrap();

    // Register loader (UnloadFromTrain) and 3-lane depot on the 3-lane track.
    {
        let mut rails = r.rails.take().unwrap();
        rails
            .register_loader(
                loader_uid,
                [320, 16, 400],
                true,
                LoaderMode::UnloadFromTrain,
                &mut r.matter.economy.ledger,
            )
            .expect("loader snaps to track");
        rails
            .register_depot(depot_uid, [520, 16, 400], 3, true)
            .expect("depot snaps to track");
        r.rails = Some(rails);
    }

    // Spawn loaded ore train right under the RailLoader!
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(200),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    let wagon_cid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .cargo
        .unwrap();
    r.matter.economy.ledger.generate(wagon_cid, 40_000_000);
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    // Seed allied store so depot pays real conserved matter for the 2-lane RailDeck!
    r.matter.economy.ledger.generate(store, 200_000_000);
    let store_before = r.matter.economy.ledger.held(store);
    let wagon_before = r.matter.economy.ledger.held(wagon_cid);

    // Queue a 2-lane flat deck at the RailDepot (fast-forward ticks_left for unit test speed).
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 2,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    // Direct Command::Produce on a RailDepot must be rejected (prevents off-track car spawns).
    assert_eq!(
        r.execute_command(Command::Produce {
            actor: depot_uid,
            kind: RangeUnitKind::RailLoco,
        }),
        Outcome::Rejected
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 3;

    for _ in 0..8 {
        r.step();
    }

    let wagon_after = r.matter.economy.ledger.held(wagon_cid);
    assert!(
        wagon_after < wagon_before,
        "RailLoader must unload wagon ore into allied store"
    );
    let spawned_tid = r
        .rails
        .as_ref()
        .unwrap()
        .trains
        .iter()
        .flatten()
        .find(|t| t.id != tid)
        .expect("RailDepot must assemble and spawn queued 2-lane RailDeck car")
        .id;
    assert_ne!(
        r.matter.economy.ledger.held(store),
        store_before,
        "conserved store must reflect depot payment & loader refining"
    );

    // Coupling a 2nd car onto `spawned_tid` via `train: Some(spawned_tid)` must append to its consist!
    let cars_before = r.rails.as_ref().unwrap().trains[usize::from(spawned_tid)]
        .as_ref()
        .unwrap()
        .cars
        .len();
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailLoco,
            lanes_w: 1,
            len_slots: 2,
            train: Some(spawned_tid),
        }),
        Outcome::Queued
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 2;
    for _ in 0..5 {
        r.step();
    }
    let cars_after = r.rails.as_ref().unwrap().trains[usize::from(spawned_tid)]
        .as_ref()
        .unwrap()
        .cars
        .len();
    assert_eq!(
        cars_after,
        cars_before + 1,
        "RailDepot order with target_train must couple directly onto the target consist"
    );

    // Occupied-bay retry must NOT leak ghost units into `r.units`!
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 3,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 1;
    let units_before_blocked = r.units.len();
    for _ in 0..6 {
        r.step();
    }
    assert_eq!(
        r.units.len(),
        units_before_blocked,
        "occupied depot bay must not spawn ghost units while waiting for clearance"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn level_crossing_yields_road_vehicle_and_consist_mass_rams_enemy() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            // Allied tank approaching a level crossing at [420, 16, 400] from the north.
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [420, 16, 320],
                weapon: None,
            },
            // Enemy tank parked directly across the track downstream at [620, 16, 400].
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [620, 16, 400],
                weapon: None,
            },
        ],
    );
    let road_tank = 2usize;
    let enemy_tank = 3usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [880, 16, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 300 }),
        Outcome::Applied
    );

    // Spawn heavy 3-car train (loco + 2 ore wagons) and confirm its effective ram mass
    // equals the whole consist's summed mass (not just a single car!).
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(180),
            1,
            &[
                (RangeUnitKind::RailLoco, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let loco_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    let loco_only_mass = r.units[loco_uid].motion.chassis.mass;
    let consist_mass = r.effective_contact_mass(loco_uid);
    assert!(
        consist_mass > loco_only_mass && consist_mass >= 150,
        "rail ram contact mass ({consist_mass}t) must sum full consist mass (> single loco {loco_only_mass}t)"
    );

    // Issue a REAL Move order to the road tank across the level crossing at [420, 400]!
    assert_eq!(
        r.execute_command(Command::Order {
            actor: road_tank,
            order: super::battle::Order::Move,
            destination: Some([420, 490]),
        }),
        Outcome::Applied
    );
    // Dispatch train across crossing (s=300) and into the enemy tank (s=500 -> x=620).
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 700,
        }),
        Outcome::Applied
    );

    r.step(); // closes gate because train is within approach distance
    assert!(
        r.rails.as_ref().unwrap().crossings[0]
            .as_ref()
            .unwrap()
            .gate_closed,
        "approaching train must close LevelCrossing gate"
    );
    let mut yielded_before_track = true;
    let enemy_start_x = r.units[enemy_tank].motion.pos[0];
    let mut rammed = false;
    let mut crushed = false;
    for _ in 0..85 {
        r.step();
        let gate_closed = r.rails.as_ref().unwrap().crossings[0]
            .as_ref()
            .unwrap()
            .gate_closed;
        if gate_closed && r.units[road_tank].motion.pos[2].to_int_trunc() >= 390 {
            yielded_before_track = false;
        }
        if r.units[enemy_tank].motion.pos[0] > enemy_start_x.add(Fx::from_int(5))
            || !r.units[enemy_tank].status.alive
        {
            rammed = true;
        }
        if !r.units[enemy_tank].status.alive
            || !r.units[enemy_tank].removed.is_empty()
            || !r.units[enemy_tank].dents.is_empty()
        {
            crushed = true;
        }
    }
    assert!(
        yielded_before_track,
        "road vehicle on real Move order must stop short of closed level crossing"
    );
    assert!(rammed, "high-speed train consist must physically ram enemy tank off the track");
    assert!(
        crushed,
        "high-speed consist ram must deal real kinetic crush/dent damage to struck enemy hull"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_untrusted_envelope99_and_rejected_build_determinism() {
    let mut r = flat_rail_range([512, 96, 512], Vec::new(), Vec::new());
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let hash_before = r.state_hash();

    // Rejected BuildRail (steep/too-short/out-of-bounds) must NOT leave empty Some(rails)!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[100, 16, 100], [105, 16, 100], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected
    );
    assert!(r.rails.is_none(), "rejected BuildRail must leave self.rails == None");
    assert_eq!(r.state_hash(), hash_before);
    let snap_clean = r.snapshot();
    let restored_clean = BlastRange::restore(cfg.clone(), &snap_clean).unwrap();
    assert_eq!(restored_clean.state_hash(), hash_before);

    // Build a valid 1-lane rail so we get a genuine envelope 99 snapshot to fuzz.
    r.add_prebuilt_rail_for_test(&[[80, 16, 256], [420, 16, 256]], 1, true)
        .unwrap();
    let snap = r.snapshot();
    assert!(BlastRange::restore(cfg.clone(), &snap).is_some());

    // 1. Truncated envelope 99 bytes -> must return None (never panic).
    let truncated = &snap[..snap.len() - 8];
    assert!(
        BlastRange::restore(cfg.clone(), truncated).is_none(),
        "truncated envelope 99 must be rejected cleanly"
    );

    // 2. Append an extra malicious envelope 99 with bogus lanes=9 / huge counts to a clean snapshot -> None.
    let mut hostile = snap_clean.clone();
    // Envelope format: tag u8 (99), len u32 LE, payload...
    let mut bad_payload = Vec::new();
    bad_payload.push(99u8); // inner tag/version bogus
    bad_payload.extend_from_slice(&[0xFF; 32]);
    hostile.push(99u8);
    hostile.extend_from_slice(&(bad_payload.len() as u32).to_le_bytes());
    hostile.extend_from_slice(&bad_payload);
    assert!(
        BlastRange::restore(cfg, &hostile).is_none(),
        "corrupt envelope 99 payload must be rejected without panicking"
    );
}

#[test]
fn rail_reversal_switch_steering_and_trail_deadlock_freedom() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    // Y-junction at [500, 16, 400]:
    // edge 0: [120,16,400] -> [500,16,400]
    // edge 1: [500,16,400] -> [840,16,400]
    // edge 2: [500,16,400] -> [500,16,760]
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [500, 16, 400]], 1, true)
        .unwrap();
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [840, 16, 400]], 1, true)
        .unwrap();
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [500, 16, 760]], 1, true)
        .unwrap();

    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(220),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    let car0 = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[0].unit_id;
    let car1 = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[1].unit_id;

    // 1. Forward dispatch across junction onto edge 1 far enough (`s = 310 > 268` consist len) to clear edge 0.
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 1,
            target_s: 310,
        }),
        Outcome::Applied
    );
    for _ in 0..105 {
        r.step();
    }
    assert_eq!(r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().edge, 1);

    // Verify edge 0 block reservations were released once cleared (no trail deadlock!).
    let edge0 = r.rails.as_ref().unwrap().edges[0].as_ref().unwrap();
    assert!(
        edge0.lane_reservations.iter().all(|r| r.is_none()),
        "cleared edge 0 must release block signal reservations"
    );

    // 2. Reverse the 2-car train BACK onto edge 0 — verify zero teleport on first tick!
    let pos0_before = r.units[car0].motion.pos;
    let pos1_before = r.units[car1].motion.pos;
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 160,
        }),
        Outcome::Applied
    );
    r.step();
    let dx0 = (r.units[car0].motion.pos[0].to_int_trunc() - pos0_before[0].to_int_trunc()).abs();
    let dx1 = (r.units[car1].motion.pos[0].to_int_trunc() - pos1_before[0].to_int_trunc()).abs();
    assert!(
        dx0 <= 20 && dx1 <= 20,
        "reversing a multi-car consist must never teleport cars (dx0={dx0}, dx1={dx1})"
    );

    for _ in 0..120 {
        r.step();
    }
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().edge,
        0,
        "reversed train must traverse junction back onto edge 0 without deadlocking"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_bridge_pier_collapse_breaks_section_and_derails_train() {
    // Raise west/east plateaus to y=32 and leave a deep central gorge (x=340..620 at y=16).
    let west_plateau = RangeBlock {
        min: [100, 16, 340],
        max: [340, 32, 460],
        material: 6,
    };
    let east_plateau = RangeBlock {
        min: [620, 16, 340],
        max: [860, 32, 460],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 112, 1024], vec![west_plateau, east_plateau], Vec::new());

    r.add_prebuilt_rail_for_test(&[[140, 32, 400], [820, 32, 400]], 1, true)
        .unwrap();

    let has_bridge = r
        .rails
        .as_ref()
        .unwrap()
        .sections
        .iter()
        .flatten()
        .any(|s| s.kind == SectionKind::Bridge);
    assert!(has_bridge, "elevated track across gorge must classify as SectionKind::Bridge");
    assert!(
        !r.dynamic_spans.is_empty(),
        "prebuilt bridge must register a DynamicSpan for structural pier collapse"
    );

    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(100),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2)],
        )
        .unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 620,
        }),
        Outcome::Applied
    );
    for _ in 0..20 {
        r.step();
    }

    // Demolish the entire bridge span deck & piers mid-gorge (x=360..600) and notify world_changed.
    for z in 376..=424 {
        for y in 16..=34 {
            for x in 360..=600 {
                r.world.queue_dig(x, y, z);
            }
        }
    }
    r.world.flush();
    r.world_changed.columns((360..=600).flat_map(|x| (376..=424).map(move |z| [x, z])));

    let mut derailed = false;
    for _ in 0..60 {
        r.step();
        if r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .state
            == TrainState::DerailSettled
        {
            derailed = true;
            break;
        }
    }
    assert!(derailed, "train running onto collapsed bridge span must derail");
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_crawler_loader_wagon_logistics_and_mounted_artillery_and_factory() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [320, 16, 290],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [320, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailFieldFactory,
                allied: true,
                at: [220, 16, 160],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT1,
                allied: true,
                at: [420, 16, 160],
                weapon: None,
            },
        ],
    );
    let crawler_uid = 2usize;
    let loader_uid = 3usize;
    let factory_uid = 4usize;
    let plant_uid = 5usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 3, true)
        .unwrap();
    // RailLoader was auto-registered as LoadToTrain by BuildRail!
    assert_eq!(r.rails.as_ref().unwrap().loaders.len(), 1);
    assert_eq!(r.rails.as_ref().unwrap().loaders[0].unit_id, loader_uid);

    // Fill Crawler tank and order it to unload directly into the RailLoader!
    let crawler_tank = r.mining.as_ref().unwrap().tank(crawler_uid).expect("crawler tank");
    r.matter.economy.ledger.generate(crawler_tank, 30_000_000);
    assert_eq!(
        r.execute_command(Command::UnloadCrawler {
            actor: crawler_uid,
            dock: Some(loader_uid),
        }),
        Outcome::Applied
    );

    // Spawn 3-lane consist right under loader: loco + wide 3x3 deck (carrying factory + plant) + empty wagon.
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(260),
            1,
            &[
                (RangeUnitKind::RailLoco, 1, 2),
                (RangeUnitKind::RailDeck, 3, 3),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[1].unit_id;
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[2].unit_id;

    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: factory_uid,
            offset: [0, 16, -22],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: plant_uid,
            offset: [0, 16, 34],
            yaw: 0,
        }),
        Outcome::Applied
    );

    // Step so Crawler unloads into RailLoader buffer -> RailLoader fills RailWagon!
    for _ in 0..35 {
        r.step();
    }
    let (wagon_held, _) = r.tank_fill(wagon_uid).expect("wagon cargo");
    assert!(
        wagon_held > 0,
        "Crawler -> RailLoader (LoadToTrain) -> RailWagon must transfer conserved ore into wagon"
    );

    // Ensure global allied store is EMPTY so RailFieldFactory MUST draw exclusively from onboard wagon!
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let store_held = r.matter.economy.ledger.held(store);
    if store_held > 0 {
        r.matter.economy.ledger.sink(store, store_held, crate::matter::Sink::RefiningLoss);
    }
    assert_eq!(r.matter.economy.ledger.held(store), 0);

    // Queue a Tank on the mounted RailFieldFactory — must pay from onboard RailWagon!
    assert_eq!(
        r.execute_command(Command::Produce {
            actor: factory_uid,
            kind: RangeUnitKind::Tank,
        }),
        Outcome::Applied
    );
    let wagon_before_prod = r.tank_fill(wagon_uid).unwrap().0;
    for _ in 0..25 {
        r.step();
    }
    let wagon_after_prod = r.tank_fill(wagon_uid).unwrap().0;
    assert!(
        wagon_after_prod < wagon_before_prod,
        "mounted RailFieldFactory must draw construction matter from onboard RailWagon when global store is empty"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_frontline_ron_scenario_loads_and_steps_cleanly() {
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-rail-frontline.ron"))
        .expect("data/range-rail-frontline.ron must parse and validate");
    let mut econ = modding::range_economy::RangeEconomy::stock();
    if let Some(b) = econ.balance.as_mut() {
        b.ai = None;
    }
    layout.economy = Some(econ);

    let mut r = BlastRange::with_layout(cfg.clone(), layout).expect("frontline scenario builds");
    r.start_battle().unwrap();
    let rails = r.rails.as_ref().expect("layout.rails initialized RailNetwork");
    assert_eq!(rails.edges.iter().flatten().count(), 4);
    assert_eq!(rails.depots.len(), 1);
    assert_eq!(rails.depots[0].lanes, 3);
    assert_eq!(
        rails.loaders.len(),
        2,
        "frontline scenario must register both base UnloadFromTrain and quarry LoadToTrain loaders"
    );
    assert!(
        rails.loaders.iter().any(|l| l.mode == LoaderMode::UnloadFromTrain)
            && rails.loaders.iter().any(|l| l.mode == LoaderMode::LoadToTrain),
        "frontline scenario must auto-configure base unload and quarry load modes"
    );
    assert!(
        rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Trench),
        "frontline southern rock corridor must classify as SectionKind::Trench"
    );
    assert!(
        rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Bridge),
        "frontline canyon mainline must classify as SectionKind::Bridge"
    );
    assert!(!r.dynamic_spans.is_empty(), "bridge span must register collapsible DynamicSpan");
    assert_eq!(rails.crossings.len(), 1, "frontline crossing must register");
    assert_eq!(rails.trains.iter().flatten().count(), 2, "armored frontline train + borer must spawn");
    let front_train = rails.trains[0].as_ref().expect("frontline armored train");
    assert_eq!(front_train.cars[1].mounted.len(), 2, "two turrets must mount onto 3x3 RailDeck");

    for _ in 0..20 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    let snap = r.snapshot();
    let mut last_stage = ("init", 0usize, None);
    let mut restored = BlastRange::restore_observed(cfg, &snap, |st, off, uid| {
        last_stage = (st, off, uid);
    })
    .unwrap_or_else(|| panic!("frontline snapshot restores (failed after stage {last_stage:?})"));
    assert_eq!(r.state_hash(), restored.state_hash());
    for _ in 0..10 {
        r.step();
        restored.step();
    }
    assert_eq!(r.state_hash(), restored.state_hash());
}

#[test]
fn rail_kupel_mount_auto_shield_loader_toggle_and_bridge_underpass() {
    // High twin plateaus (y = 56 -> 4.0 m clearance above y = 16 floor) spanning an open gorge
    // so a ground Tank can drive cleanly UNDERNEATH the elevated rail bridge!
    let west = RangeBlock {
        min: [80, 16, 340],
        max: [320, 56, 460],
        material: 6,
    };
    let east = RangeBlock {
        min: [640, 16, 340],
        max: [880, 56, 460],
        material: 6,
    };
    let mut r = flat_rail_range(
        [1024, 160, 1024],
        vec![west, east],
        vec![
            // Base-adjacent RailLoader (within 260 cells of allied Base at [100, 16, 100]) -> auto UnloadFromTrain!
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [240, 16, 220],
                weapon: None,
            },
            // Shield generator module to mount onto a wide RailDeck (within loading reach).
            RangeUnitDef {
                kind: RangeUnitKind::KupelT4,
                allied: true,
                at: [380, 16, 120],
                weapon: None,
            },
            // Ground tank north of the high rail bridge (at x = 480, z = 280), ordered to drive UNDER it to z = 540!
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [480, 16, 280],
                weapon: None,
            },
        ],
    );
    let loader_uid = 2usize;
    let kupel_uid = 3usize;
    let under_tank = 4usize;

    // 1. Build a surface line past the base-adjacent loader -> auto-registers as `UnloadFromTrain`!
    r.add_prebuilt_rail_for_test(&[[140, 16, 220], [520, 16, 220]], 3, true)
        .unwrap();
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::UnloadFromTrain,
        "RailLoader built beside allied Base must auto-register as UnloadFromTrain"
    );

    // Toggle loader mode via Command::ToggleRailLoaderMode -> LoadToTrain and back!
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::LoadToTrain
    );
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::UnloadFromTrain
    );

    // 2. Mount `KupelT4` onto a 3-lane RailDeck -> MUST auto-spawn a moving one-way `RangeShield`!
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailDeck, 3, 2)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    let shields_before = r.shields.len();
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: kupel_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.shields.len(),
        shields_before + 1,
        "mounting KupelT4 onto a RailDeck must auto-activate a moving one-way RangeShield"
    );
    let sh_idx = r.shields.len() - 1;
    assert_eq!(r.shields[sh_idx].owner_unit, Some(kupel_uid));
    assert_eq!(r.shields[sh_idx].allied, Some(true));
    let sc = r.shields[sh_idx].at;
    let outside = [sc[0] + 150, sc[1], sc[2]];
    assert_eq!(r.dome_crossed_for(sc, outside, Some(true)), None);
    assert_eq!(r.dome_crossed_for(outside, sc, Some(false)), Some(sh_idx));

    // 3. Build high elevated rail bridge (y = 56) over the gorge and drive `under_tank` underneath it!
    r.add_prebuilt_rail_for_test(&[[120, 56, 400], [840, 56, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::Order {
            actor: under_tank,
            order: super::battle::Order::Move,
            destination: Some([480, 540]),
        }),
        Outcome::Applied
    );
    for _ in 0..40 {
        r.step();
    }
    // Mid-underpass snapshot/restore MUST be bit-exact (re-syncs `underpass_ref` + `Hunt`!)
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap_mid = r.snapshot();
    let mut restored_mid = BlastRange::restore(cfg, &snap_mid).expect("underpass snapshot restores");
    assert_eq!(r.state_hash(), restored_mid.state_hash());
    for _ in 0..110 {
        r.step();
        restored_mid.step();
    }
    assert_eq!(
        r.state_hash(),
        restored_mid.state_hash(),
        "mid-underpass save/restore must stay bit-exact across remaining steps"
    );
    let tank_pos = r.units[under_tank].motion.pos;
    assert!(
        tank_pos[2].to_int_trunc() >= 450,
        "ground tank must drive cleanly UNDERNEATH the high rail bridge (got z={})",
        tank_pos[2].to_int_trunc()
    );
    assert!(
        tank_pos[1].to_int_trunc() < 30,
        "tank driving under rail bridge must stay on the y=16 gorge floor, not climb onto y=56 deck (got y={})",
        tank_pos[1].to_int_trunc()
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_review_fixes_security_tunnel_rock_check_depot_cancel_and_loader_haul_restore() {
    let solid_mountain = RangeBlock {
        min: [400, 16, 620],
        max: [720, 88, 800],
        material: 6,
    };
    let mut r = flat_rail_range(
        [1024, 256, 1024],
        vec![solid_mountain],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [300, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [520, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [520, 16, 280],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT3,
                allied: true,
                at: [220, 16, 660],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [880, 16, 120],
                weapon: None,
            },
        ],
    );
    let depot_uid = 2usize;
    let loader_uid = 3usize;
    let crawler_uid = 4usize;
    let huge_plant_uid = 5usize;
    let far_turret_uid = 6usize;

    // 1. Live-battle security: enemy track & free prebuilt track MUST be rejected during Fighting!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[120, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: false,
            prebuilt: false,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[120, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: true,
        }),
        Outcome::Rejected
    );
    // 2. Native tunnel rule: laying track straight through undug solid rock MUST be rejected!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[320, 16, 700], [780, 16, 700], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected
    );

    // 3. Build a 3-lane mainline cleanly -> depot registers as 3-lane and supports queue/cancel/HUD!
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(r.rails.as_ref().unwrap().depots[0].lanes, 3);
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 3,
            len_slots: 3,
            train: None,
        }),
        Outcome::Queued
    );
    assert_eq!(r.production_queue(depot_uid), Some(vec![RangeUnitKind::RailDeck]));
    assert_eq!(r.production_front(depot_uid), Some(RangeUnitKind::RailDeck));
    assert!(r.production_progress(depot_uid).is_some());
    assert!(r.production_lines().contains(&depot_uid));
    assert_eq!(
        r.execute_command(Command::Cancel { actor: depot_uid }),
        Outcome::Applied
    );
    assert_eq!(r.production_queue(depot_uid), None);

    // 4. Mount guards: oversized PowerPlantT3 on 1-lane deck, far turret (>360), huge offset[1],
    //    and ToggleRailBore on non-borer train MUST all be rejected!
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(280),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailDeck, 1, 2)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: huge_plant_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: far_turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: huge_plant_uid,
            offset: [0, 5000, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Rejected
    );

    // 5. Save/restore while Crawler is actively hauling to RailLoader (`store == 0`) MUST succeed!
    let crawler_tank = r.mining.as_ref().unwrap().tank(crawler_uid).unwrap();
    r.matter.economy.ledger.generate(crawler_tank, 20_000_000);
    assert_eq!(
        r.execute_command(Command::UnloadCrawler {
            actor: crawler_uid,
            dock: Some(loader_uid),
        }),
        Outcome::Applied
    );
    r.step();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let restored = BlastRange::restore(cfg, &snap)
        .expect("snapshot while Crawler is hauling to RailLoader must restore cleanly");
    assert_eq!(r.state_hash(), restored.state_hash());

    // 6. PublishedRail replica parity checks (`sample_stride_cells == 16`, `edge`/`s_cells`).
    let pr = r
        .rails
        .as_ref()
        .unwrap()
        .publish(&r.matter.economy.ledger);
    assert_eq!(pr.sections[0].sample_stride_cells, 16);
    assert_eq!(pr.sections[0].s0_cells, 0);
    assert_eq!(pr.trains[0].edge, 0);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn carbon_p0_crossing_overflow_mounted_collapse_and_dead_train_retirement() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [400, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [300, 16, 260],
                weapon: None,
            },
        ],
    );
    let tank_uid = 2usize;
    let turret_uid = 3usize;
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [860, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 280 }),
        Outcome::Applied
    );

    // P0-01: distant destination (`|dx|, |dz| > 2000`) must not overflow in `crossing_holds_unit`.
    r.units[tank_uid].motion.destination = Some([4800, 4800]);
    let _ = r.crossing_holds_unit(tank_uid);

    // Spawn a custom 3x3 RailDeck consist and mount a TurretT1 onto it.
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailDeck, 3, 3)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );

    // Destroy the RailDeck core canonically and step so mounted collapse + dead-train retirement run!
    {
        let u = &mut r.units[deck_uid];
        let root_before = u.removed.len();
        let seg_before = u.seg_removed.len();
        let (nx, ny, nz) = (
            usize::from(u.body.vol.nx),
            usize::from(u.body.vol.ny),
            usize::from(u.body.vol.nz),
        );
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) == voxel::Part::Core {
                        let k = [x as u8, y as u8, z as u8];
                        if u.body.remove(x, y, z) {
                            u.removed.push(k);
                        }
                    }
                }
            }
        }
        u.refresh_damage(deck_uid);
        r.matter
            .annihilate_removed(deck_uid, &r.units[deck_uid], root_before, seg_before);
    }
    r.step();
    assert!(r.matter.economy.ledger.balanced());

    // P0-02: mounted TurretT1 must be canonically dead (0 core voxels, !alive).
    assert!(
        !r.units[turret_uid].status.alive,
        "mounted building must collapse when host RailDeck is destroyed"
    );
    // NEW-P0-1: 100%-destroyed train must retire and release edge lane reservations.
    let rails = r.rails.as_ref().unwrap();
    assert!(
        rails.trains[usize::from(tid)].is_none(),
        "train with all cars dead must retire and free its slot"
    );
    assert!(
        rails.edges[0]
            .as_ref()
            .unwrap()
            .lane_reservations
            .iter()
            .all(Option::is_none),
        "retired dead train must release all lane reservations"
    );

    // P0-02 + NEW-P0-2: snapshot/restore after retirement of custom 3x3 RailDeck & collapsed turret
    // must restore bit-exactly without resurrecting the turret or mismatching body tables!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let restored = BlastRange::restore(cfg, &snap)
        .expect("snapshot with retired custom 3x3 RailDeck & collapsed mounted turret must restore");
    assert!(!restored.units[turret_uid].status.alive);
    assert_eq!(r.state_hash(), restored.state_hash());
}

#[test]
fn carbon_p0_underpass_hunt_restore_envelope99_isolation_and_replica_near_rail() {
    let mut r = flat_rail_range(
        [1024, 160, 1024],
        vec![
            RangeBlock {
                min: [120, 16, 340],
                max: [260, 56, 460],
                material: 6,
            },
            RangeBlock {
                min: [620, 16, 340],
                max: [780, 56, 460],
                material: 6,
            },
        ],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [440, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [440, 16, 560],
                weapon: None,
            },
        ],
    );
    let allied_tank = 2usize;
    let enemy_tank = 3usize;
    r.add_prebuilt_rail_for_test(&[[180, 56, 400], [700, 56, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::Order {
            actor: allied_tank,
            order: super::battle::Order::Attack(enemy_tank),
            destination: None,
        }),
        Outcome::Applied
    );
    for _ in 0..8 {
        r.step();
    }

    // P0-03: active Hunt crossing under an elevated rail bridge restores bit-exactly!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let mut restored = BlastRange::restore(cfg.clone(), &snap).expect("underpass Hunt restores");
    assert_eq!(r.state_hash(), restored.state_hash());
    for _ in 0..6 {
        r.step();
        restored.step();
    }
    assert_eq!(r.state_hash(), restored.state_hash());

    // P0-08: client replica (`rails == None`, `published_rail == Some`) answers `near_allied_rail`.
    let mut frame = super::published_frame::PublishedSimFrame::default();
    r.export_published_frame(&mut frame);
    let mut replica = BlastRange::restore(cfg.clone(), &snap).unwrap();
    replica.set_replica_mode(true);
    replica.rails = None;
    replica.apply_published_frame(&mut frame);
    assert!(replica.rails.is_none());
    assert!(
        replica.near_allied_rail([440, 16, 400], true),
        "replica must recognize allied rail proximity from published_rail"
    );
    assert!(!replica.near_allied_rail([900, 16, 900], true));

    // P0-04: Envelope 99 must reject aliased container IDs (e.g. loader buffer == allied store).
    let store_id = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let bad_rails = {
        let mut clone = r.rails.clone().unwrap();
        clone.loaders.push(super::rail::RailLoaderState {
            unit_id: allied_tank,
            edge: 0,
            s: Fx::from_int(200),
            allied: true,
            mode: LoaderMode::LoadToTrain,
            buffer: store_id,
        });
        clone
    };
    let mut non_rail = std::collections::BTreeSet::new();
    non_rail.insert(store_id);
    let bad_snap = super::rail::SavedRailEnvelope {
        network: bad_rails,
        dynamic_spans: Vec::new(),
        owned_shields: Vec::new(),
        custom_bodies: Vec::new(),
    };
    assert!(
        !bad_snap.validate_against(
            r.size(),
            &r.units,
            |id| r.allied(id),
            &r.matter.economy.ledger,
            &non_rail,
        ),
        "validate_against must reject a loader buffer aliasing the allied store container"
    );
}

#[test]
fn carbon_p0_borer_post_flush_credit_full_hopper_pause_and_zero_pulverised() {
    let ore_mountain = RangeBlock {
        min: [340, 16, 300],
        max: [620, 96, 500],
        material: 17,
    };
    let mut r = flat_rail_range([1024, 160, 1024], vec![ore_mountain], Vec::new());
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [336, 16, 400]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(210),
            1,
            &[(RangeUnitKind::RailBorer, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    // Fill borer & wagon hoppers almost to capacity so the borer must credit confirmed digs
    // and then pause cleanly without ever pulverising rock!
    let (borer_cid, wagon_cid) = {
        let t = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap();
        (t.cars[0].cargo.unwrap(), t.cars[1].cargo.unwrap())
    };
    let cap_b = r.matter.economy.ledger.room(borer_cid);
    let cap_w = r.matter.economy.ledger.room(wagon_cid);
    r.matter.economy.ledger.generate(borer_cid, cap_b);
    r.matter.economy.ledger.generate(wagon_cid, cap_w.saturating_sub(25_000));
    let pulv_before = r.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised);

    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Applied
    );
    for _ in 0..30 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    assert_eq!(
        r.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised),
        pulv_before,
        "RailBorer must NEVER sink bored rock to Sink::Pulverised"
    );
    assert!(
        r.matter.economy.ledger.held(wagon_cid) > cap_w.saturating_sub(25_000),
        "RailBorer must credit confirmed post-flush ore into wagon hopper"
    );
    // Once full, velocity must halt at zero (hopper-full pause).
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .vel,
        Fx::ZERO,
        "RailBorer must pause when all hoppers are full"
    );

    // P1-09: WaitingSignal cannot be bypassed by ToggleRailBore.
    r.rails.as_mut().unwrap().trains[usize::from(tid)]
        .as_mut()
        .unwrap()
        .state = TrainState::WaitingSignal;
    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Rejected
    );
}

#[test]
fn carbon_p0_p1_depot_escrow_couple_unmount_mid_edge_split_repair_demolish_and_shuttle() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        vec![
            RangeBlock {
                min: [120, 16, 620],
                max: [240, 36, 740],
                material: 6,
            },
            RangeBlock {
                min: [380, 16, 620],
                max: [520, 36, 740],
                material: 6,
            },
        ],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [260, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [360, 16, 260],
                weapon: None,
            },
        ],
    );
    let depot_uid = 2usize;
    let turret_uid = 3usize;
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r.matter.economy.ledger.generate(store, 200_000_000);

    // Mainline edge 0: [120, 16, 400] -> [840, 16, 400].
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [840, 16, 400]], 3, true)
        .unwrap();
    // P1-04 / mid-edge junction split: branch starting midway along edge 0 at [500, 16, 400]!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[500, 16, 400], [500, 16, 200], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    assert!(
        r.rails.as_ref().unwrap().edges.iter().flatten().count() >= 3,
        "branching off mid-edge must split the host edge and create a junction node"
    );

    // P1-01: progressive bridge across chasm (x=240..380 at y=36, z=680) registers DynamicSpan on completion!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[180, 36, 680], [440, 36, 680], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    let bridge_edge = (r.rails.as_ref().unwrap().edges.len() - 1) as u16;
    for _ in 0..160 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
        if r.rails.as_ref().unwrap().edge_passable(bridge_edge) {
            break;
        }
    }
    assert!(
        r.rails.as_ref().unwrap().edge_passable(bridge_edge),
        "progressive bridge must finish construction"
    );
    assert!(
        !r.dynamic_spans.is_empty(),
        "progressively built rail bridge must register collapsible DynamicSpan piers"
    );

    // P0-10: depot streams escrow per tick and Cancel refunds escrow cleanly!
    let store_before_q = r.matter.economy.ledger.held(store);
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 2,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    for _ in 0..5 {
        r.step();
    }
    let (_, _, paid_mid, price_mid) = r.rail_depot_progress(depot_uid).expect("active depot progress");
    assert!(
        paid_mid > 0 && paid_mid < price_mid,
        "RailDepot must stream escrow incrementally each tick (paid={paid_mid}, price={price_mid})"
    );
    assert_eq!(
        r.execute_command(Command::Cancel { actor: depot_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.matter.economy.ledger.held(store),
        store_before_q,
        "cancelling a RailDepot order must refund streamed escrow back to the side store"
    );
    assert!(r.matter.economy.ledger.balanced());

    // P0-10 (`CoupleTrains`) + P1-16 (`UnmountFromRailDeck`) + P1-15 (`AppendRailStop`) + P1-02 reversal:
    let t_lead = r
        .spawn_rail_train_at(true, 1, 0, Fx::from_int(300), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .unwrap();
    let t_rear = r
        .spawn_rail_train_at(true, 2, 0, Fx::from_int(140), 1, &[(RangeUnitKind::RailDeck, 2, 2)])
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(t_rear)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::CoupleTrains {
            lead: t_lead,
            rear: t_rear,
        }),
        Outcome::Applied
    );
    assert!(r.rails.as_ref().unwrap().trains[usize::from(t_rear)].is_none());
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .cars
            .len(),
        2
    );

    // Mount -> Unmount roundtrip (`P1-16`).
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(r.is_mounted_on_rail(turret_uid));
    assert_eq!(
        r.execute_command(Command::UnmountFromRailDeck {
            building: turret_uid,
        }),
        Outcome::Applied
    );
    assert!(!r.is_mounted_on_rail(turret_uid));

    // P1-15 (`AppendRailStop`) shuttle loop:
    assert_eq!(
        r.execute_command(Command::AppendRailStop {
            train: t_lead,
            edge: 0,
            s: 360,
            action: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::AppendRailStop {
            train: t_lead,
            edge: 0,
            s: 120,
            action: 0,
        }),
        Outcome::Applied
    );
    // Origin stop (300) is auto-seeded on first AppendRailStop so Shift+RMB forms a shuttle loop!
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .schedule
            .len(),
        3
    );

    // P1-11 (`RepairRail` & `DemolishRail`) on the unoccupied bridge edge:
    if let Some(sid) = r.rails.as_ref().unwrap().edges[usize::from(bridge_edge)]
        .as_ref()
        .unwrap()
        .sections
        .first()
        .copied()
    {
        r.rails.as_mut().unwrap().sections[sid as usize]
            .as_mut()
            .unwrap()
            .state = super::rail::SectionState::Damaged;
    }
    assert_eq!(
        r.execute_command(Command::RepairRail { edge: bridge_edge }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::DemolishRail { edge: bridge_edge }),
        Outcome::Applied
    );
    assert!(r.rails.as_ref().unwrap().edges[usize::from(bridge_edge)].is_none());
    assert!(r.matter.economy.ledger.balanced());

    // P0-10 (`UncoupleTrain`): detach the 2-lane RailDeck back off `t_lead` cleanly!
    assert_eq!(
        r.execute_command(Command::UncoupleTrain { train: t_lead }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .cars
            .len(),
        1
    );
    assert!(
        r.rails.as_ref().unwrap().trains.iter().flatten().count() >= 2,
        "UncoupleTrain must split the tail car into its own independent consist"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn polish_rail_field_factory_rally_loader_buffer_drain_and_stock_skirmish_28() {
    // 1. Verify STOCK[28] (`skirmish-rail-frontline.ron`) applies onto `range-km.ron` at ground_level=80
    //    and loads cleanly into `BlastRange` with all rails, depots, and loaders registered (`P1-13`)!
    let preset = modding::range_skirmish::stock(28).expect("stock skirmish 28 exists");
    assert_eq!(preset.title, "Железнодорожный рубеж");
    let stock_km =
        RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let layout = preset
        .apply_to(stock_km)
        .expect("skirmish 28 applies to range-km")
        .with_ground_level(80)
        .expect("skirmish 28 shifts cleanly to ground_level 80");
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut r_skirm = BlastRange::with_layout(cfg.clone(), layout).expect("skirmish 28 builds BlastRange");
    r_skirm.start_battle().unwrap();
    {
        let rails = r_skirm.rails.as_ref().unwrap();
        assert_eq!(rails.edges.iter().flatten().count(), 4);
        assert_eq!(rails.loaders.len(), 2);
        assert_eq!(rails.depots.len(), 1);
        assert_eq!(rails.crossings.len(), 1);
        assert_eq!(rails.trains.iter().flatten().count(), 2);
        assert!(rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Bridge));
        assert!(rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Trench));
        assert_eq!(rails.trains[0].as_ref().unwrap().cars[1].mounted.len(), 2);
    }
    for _ in 0..5 {
        r_skirm.step();
        assert!(r_skirm.matter.economy.ledger.balanced());
    }
    let snap = r_skirm.snapshot();
    let mut restored_skirm = BlastRange::restore(cfg, &snap).expect("skirmish 28 snapshot restores");
    assert_eq!(r_skirm.state_hash(), restored_skirm.state_hash());
    // Client replica must receive both starting trains AND wide 3x3 RailDeck voxel geometry!
    let replica = r_skirm.build_replica().expect("skirmish 28 replica builds");
    assert_eq!(replica.units.len(), r_skirm.units.len());
    let deck_uid = r_skirm.rails.as_ref().unwrap().trains[0].as_ref().unwrap().cars[1].unit_id;
    assert_eq!(
        (
            replica.units[deck_uid].body.vol.nx,
            replica.units[deck_uid].body.vol.nz,
            replica.units[deck_uid].body.mm,
        ),
        (
            r_skirm.units[deck_uid].body.vol.nx,
            r_skirm.units[deck_uid].body.vol.nz,
            r_skirm.units[deck_uid].body.mm,
        ),
        "client replica must sync custom wide 3x3 RailDeck voxel body dimensions"
    );
    for _ in 0..5 {
        r_skirm.step();
        restored_skirm.step();
    }
    assert_eq!(r_skirm.state_hash(), restored_skirm.state_hash());

    // 2. Verify `Order::Rally` on `RailFieldFactory` (`P2-8`) and `RailLoader` buffer drain
    //    when toggled to `UnloadFromTrain` (`P2-6`)!
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailFieldFactory,
                allied: true,
                at: [300, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [400, 16, 400],
                weapon: None,
            },
        ],
    );
    let factory_uid = 2usize;
    let loader_uid = 3usize;
    assert_eq!(
        r.execute_command(Command::Order {
            actor: factory_uid,
            order: super::battle::Order::Rally([500, 260]),
            destination: None,
        }),
        Outcome::Applied,
        "RailFieldFactory must accept Order::Rally"
    );

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 1, true)
        .unwrap();
    let buf_cid = r.rails.as_ref().unwrap().loaders[0].buffer;
    r.matter.economy.ledger.generate(buf_cid, 20_000_000);
    // Toggle loader from LoadToTrain -> UnloadFromTrain: leftover buffer ore must refine & drain into allied store!
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let store_before = r.matter.economy.ledger.held(store);
    for _ in 0..8 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    assert!(
        r.matter.economy.ledger.held(buf_cid) < 20_000_000
            && r.matter.economy.ledger.held(store) > store_before,
        "UnloadFromTrain RailLoader must drain leftover buffer ore into allied store"
    );
}

#[test]
fn carbon_final_p0_p1_replica_rails_single_lane_uncouple_and_no_prod_restore() {
    // 1. P0-1 + P1-4: On STOCK[28] (`prebuilt: true` rails -> `build_replica` via `fork_for_worker`),
    //    `replica.rails` MUST be `None`, `replica.published_rail` MUST reflect live server updates
    //    (new depot queue, progress, cancel), and `replica` pre-validates rejected rail commands!
    let preset = modding::range_skirmish::stock(28).expect("stock 28");
    let stock_km = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let layout = preset.apply_to(stock_km).unwrap();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut sim = BlastRange::with_layout(cfg.clone(), layout).unwrap();
    sim.start_battle().unwrap();

    let mut replica = sim.build_replica().expect("replica builds");
    assert!(
        replica.rails.is_none(),
        "P0-1: client replica must clear stale local `rails` so all queries read live `published_rail`"
    );
    assert!(replica.published_rail.is_some());

    // Queue a car in depot on authoritative sim, publish frame, and verify replica sees live queue!
    let depot_uid = sim.rails.as_ref().unwrap().depots[0].unit_id;
    assert!(
        sim.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailWagon,
            lanes_w: 1,
            len_slots: 2,
            train: None,
        })
        .accepted()
    );
    sim.step();
    let mut frame = crate::blast::published_frame::PublishedSimFrame::new();
    sim.export_published_frame_for_epoch(1, &mut frame);
    replica.apply_published_frame(&mut frame);
    assert!(replica.rails.is_none());
    assert_eq!(
        replica.rail_depot_queue_kinds(depot_uid).unwrap().len(),
        1,
        "P0-1: replica must observe live RailDepot queue via published_rail"
    );
    assert!(
        replica.rail_depot_progress(depot_uid).is_some(),
        "P0-1: replica must observe live RailDepot build progress"
    );
    // P1-4: Replica must reject BuildRail straight through the solid eastern ridge (`x = 1264..1480`)!
    assert_eq!(
        replica.execute_command(Command::BuildRail {
            waypoints: [[1240, 32, 680], [1420, 32, 680], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected,
        "P1-4: client replica must reject BuildRail through solid unbored rock"
    );

    // Leaving replica mode clears stale `published_rail` (`P0-1`).
    replica.set_replica_mode(false);
    assert!(replica.published_rail.is_none());

    // 2. P0-2: Longitudinal uncoupling MUST succeed on BOTH the 1-lane borer consist (edge 3)
    //    AND the full-width 3-lane armored frontline consist (edge 2) in STOCK[28], keeping
    //    `Ledger::balanced()` and clean re-coupling!
    let pre_trains = sim.rails.as_ref().unwrap().trains.iter().flatten().count();
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 1 }),
        Outcome::Applied,
        "P0-2: 1-lane RailBorer consist on edge 3 must uncouple longitudinally"
    );
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P0-2: full-width 3-lane frontline train on edge 2 must uncouple longitudinally"
    );
    assert_eq!(
        sim.rails.as_ref().unwrap().trains.iter().flatten().count(),
        pre_trains + 2
    );
    for _ in 0..4 {
        sim.step();
        assert!(sim.matter.economy.ledger.balanced());
    }
    // Re-couple the detached tail back onto the 3-lane frontline consist cleanly.
    assert_eq!(
        sim.execute_command(Command::CoupleTrains { lead: 0, rear: 3 }),
        Outcome::Applied,
        "P0-2: longitudinally uncoupled consist must re-couple cleanly"
    );
    assert!(sim.matter.economy.ledger.balanced());

    // 3. P0-3: Snapshot -> Restore MUST succeed on a map with `rail_trains` and `economy: None`!
    let mut no_econ = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    no_econ.size = [512, 128, 512];
    no_econ.ground_level = 16;
    no_econ.clear_min = [16, 16];
    no_econ.clear_max = [496, 496];
    no_econ.blocks.clear();
    no_econ.shields.clear();
    no_econ.course = None;
    no_econ.battle = true;
    no_econ.endless_battle = true;
    no_econ.economy = None;
    no_econ.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: true,
            at: [100, 16, 100],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [400, 16, 100],
            weapon: None,
        },
    ];
    no_econ.rails = vec![modding::rail::RangeRailLine {
        waypoints: vec![[80, 16, 300], [420, 16, 300]],
        lanes: 1,
        allied: true,
        prebuilt: true,
    }];
    no_econ.rail_trains = vec![modding::rail::RangeRailTrain {
        allied: true,
        edge: 0,
        s: 240,
        dir: 1,
        lanes: 1,
        cars: vec![(RangeUnitKind::RailLoco, 1, 2)],
        mounts: Vec::new(),
    }];
    let mut r_ne = BlastRange::with_layout(cfg.clone(), no_econ).expect("no-econ rail layout");
    r_ne.start_battle().unwrap();
    r_ne.step();
    let snap = r_ne.snapshot();
    let mut restored_ne =
        BlastRange::restore(cfg, &snap).expect("P0-3: rail_trains without economy must restore");
    assert_eq!(r_ne.state_hash(), restored_ne.state_hash());
    r_ne.step();
    restored_ne.step();
    assert_eq!(r_ne.state_hash(), restored_ne.state_hash());
}

#[test]
fn carbon_v2_p0_p1_replica_prebuilt_reset_deadlock_pass1_and_outbox() {
    use crate::blast::placement::Validator;

    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    // 1. P0-1: Resetting an ALREADY-ACTIVE client replica onto `STOCK[28]` MUST stamp
    // 100% of `prebuilt: true` canyon bridge voxels in `replica.world` AND keep `rails == None`!
    let base_layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../data/range-rail-frontline.ron"
    ))
    .expect("rail frontline layout");
    let mut replica = BlastRange::new(cfg.clone());
    replica.set_replica_mode(true);
    let validator = Validator::default();
    replica
        .reset_world(cfg.clone(), Some(base_layout.clone()), &validator)
        .expect("reset replica onto prebuilt rail layout");
    assert!(replica.replica_mode);
    assert!(
        replica.rails.is_none(),
        "P0-1: replica must never keep authoritative rails after reset_world"
    );
    assert!(
        replica.published_rail.is_some(),
        "P0-1: replica must publish initial rail snapshot after reset_world"
    );
    let bridge_solid_count = (540..700u32)
        .filter(|&x| replica.world.solid(x, 31, 680))
        .count();
    assert!(
        bridge_solid_count >= 50,
        "P0-1: prebuilt 3-lane canyon bridge deck voxels must be present in replica.world (found {bridge_solid_count})"
    );

    // 2. P1-3 & P2-3: Rejected replica rail command must NEVER enter `client_outbox`,
    // and valid `QueueRailCar` on replica must return `Outcome::Queued`.
    replica.enable_client_outbox(true);
    let _ = replica.take_client_outbox();
    let bad_rail = Command::BuildRail {
        waypoints: [[100, 32, 400], [500, 32, 400], [0, 0, 0]],
        count: 2,
        lanes: 1,
        allied: true,
        prebuilt: true,
    };
    assert_eq!(replica.execute_command(bad_rail), Outcome::Rejected);
    assert!(
        replica.take_client_outbox().is_empty(),
        "P1-3: rejected replica rail commands must NOT be forwarded into client_outbox"
    );
    let depot_uid = replica
        .units
        .iter()
        .position(|u| u.kind == RangeUnitKind::RailDepot && u.status.alive)
        .expect("depot in rail frontline layout");
    assert_eq!(
        replica.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailWagon,
            lanes_w: 1,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued,
        "P2-3: replica QueueRailCar must return Outcome::Queued"
    );
    assert_eq!(replica.take_client_outbox().len(), 1);

    // 3. P0-2: Dead-end spur (`dist_to_exit <= 260 && next_info.is_none()`) must NEVER deadlock
    // in `WaitingSignal`, and `Boring` must brake into `WaitingSignal` when blocked ahead.
    let mut sim = BlastRange::with_layout(cfg.clone(), base_layout.clone()).unwrap();
    for x in 540..700u32 {
        assert_eq!(
            replica.world.material(x, 31, 680),
            sim.world.material(x, 31, 680),
            "P0-1: replica.world bridge voxel must match worker world bit-for-bit at x={x}"
        );
    }
    sim.start_battle().unwrap();
    {
        let rails = sim.rails.as_mut().unwrap();
        // Borer train `tid = 1` sits on dead-end spur `edge 3` at `s = 296` (length 320, dist_to_exit = 24 <= 260).
        rails.trains[1].as_mut().unwrap().state = TrainState::WaitingSignal;
        rails.step_signals();
        assert_ne!(
            rails.trains[1].as_ref().unwrap().state,
            TrainState::WaitingSignal,
            "P0-2: clear dead-end spur must release WaitingSignal instead of deadlocking forever"
        );
    }

    // 4. P1-1 & P2-2: Carbon's exact 2× uncouple repro on `STOCK[28]` 3-lane frontline train (`tid = 0`):
    // - 1st uncouple detaches `RailWagon(1)` (`tid = 2`) longitudinally without sideways teleport.
    // - 2nd uncouple detaches `RailDeck(3)` (`tid = 3`) while `tid = 0` narrows to `RailLoco(1)`.
    // - Now `tid = 0` (1 lane, lower ID) and `tid = 3` (3 lanes, higher ID) share `edge 2`:
    //   `step_signals()` Pass 1 MUST reserve ALL 3 lanes (`res[0]=Some(0)`, `res[1]=Some(3)`, `res[2]=Some(3)`).
    let (wagon_uid, deck_uid) = {
        let t0 = sim.rails.as_ref().unwrap().trains[0].as_ref().unwrap();
        (t0.cars[2].unit_id, t0.cars[1].unit_id)
    };
    let wp_before = sim.units[wagon_uid].motion.pos.map(Fx::to_int_trunc);
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P2-2: 1st longitudinal uncouple on 3-lane frontline train must succeed"
    );
    let wp_after = sim.units[wagon_uid].motion.pos.map(Fx::to_int_trunc);
    assert!(
        (wp_after[0] - wp_before[0]).abs() <= 4 && (wp_after[2] - wp_before[2]).abs() <= 4,
        "P2-2: uncoupled RailWagon must not teleport sideways (before={wp_before:?}, after={wp_after:?})"
    );
    let dp_before = sim.units[deck_uid].motion.pos.map(Fx::to_int_trunc);
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P1-1: 2nd longitudinal uncouple (detaching 3-lane RailDeck behind 1-lane RailLoco) must succeed"
    );
    let dp_after = sim.units[deck_uid].motion.pos.map(Fx::to_int_trunc);
    assert!(
        (dp_after[0] - dp_before[0]).abs() <= 4 && (dp_after[2] - dp_before[2]).abs() <= 4,
        "P2-2: uncoupled RailDeck must not teleport sideways (before={dp_before:?}, after={dp_after:?})"
    );
    {
        let rails = sim.rails.as_mut().unwrap();
        rails.step_signals();
        let res = rails.edges[2].as_ref().unwrap().lane_reservations;
        assert_eq!(
            res[0],
            Some(3),
            "P1-1: wide consist lane 0 must NOT be left None behind centered narrow lower-ID train"
        );
        assert_eq!(res[1], Some(0), "centered narrow lead loco holds lane 1");
        assert_eq!(
            res[2],
            Some(3),
            "P1-1: wide consist lane 2 must NOT be left None behind centered narrow lower-ID train"
        );
    }
    let _ = base_layout;
}

#[test]
fn carbon_v3_solid_6connected_bridges_bore_reset_trail_and_derail_factory() {
    use super::rail::SectionState;
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../data/range-rail-frontline.ron"
    ))
    .expect("rail frontline layout");

    // 1. P0-1 (Ловушка А + Prebuilt bridge vs CollapseLayer):
    // Western canyon abutment section (`sec 2`, x=420..580) MUST be `SectionKind::Bridge`,
    // and perturbing a voxel in the bridge's `cy=0` chunk must NOT collapse ANY bridge deck voxel!
    let mut sim = BlastRange::with_layout(cfg.clone(), layout).unwrap();
    sim.start_battle().unwrap();
    {
        let rails = sim.rails.as_ref().unwrap();
        let sec2 = rails.sections[2].as_ref().expect("edge 0 sec 2");
        assert_eq!(
            sec2.kind,
            SectionKind::Bridge,
            "P0-1 Ловушка А: western canyon section x=420..580 must be Bridge, not Surface"
        );
    }
    // Perturb a canyon-floor voxel in the exact `cy=0` chunk beneath the bridge deck.
    sim.world.queue_edit(voxel::Edit::dig(600, 3, 680));
    let collapsed_before = sim.collapsed_cells;
    for _ in 0..10 {
        sim.step();
        assert!(sim.matter.economy.ledger.balanced());
    }
    assert_eq!(
        sim.collapsed_cells, collapsed_before,
        "P0-1: prebuilt 6-connected bridge must NOT collapse when a voxel in its chunk changes!"
    );
    let solid_span = (540..700u32)
        .filter(|&x| sim.world.solid(x, 31, 680))
        .count();
    assert_eq!(
        solid_span, 160,
        "P0-1: all 160 longitudinal bridge deck cells x=540..700 must be solid (zero 2x2 gaps)"
    );
    for &sid in &sim.rails.as_ref().unwrap().edges[0].as_ref().unwrap().sections {
        assert_eq!(
            sim.rails.as_ref().unwrap().sections[sid as usize]
                .as_ref()
                .unwrap()
                .state,
            SectionState::Operational
        );
    }

    // 2. P1-1: `ToggleRailBore { enabled: true }` after `DispatchTrain` clears stale schedule/route/target_vel
    // so a temporary `WaitingSignal` recovers cleanly into `TrainState::Boring`.
    assert_eq!(
        sim.execute_command(Command::DispatchTrain {
            train: 1,
            target_edge: 3,
            target_s: 280,
        }),
        Outcome::Applied
    );
    assert_eq!(
        sim.execute_command(Command::ToggleRailBore {
            train: 1,
            enabled: true,
        }),
        Outcome::Applied
    );
    {
        let rails = sim.rails.as_mut().unwrap();
        let t1 = rails.trains[1].as_mut().unwrap();
        assert_eq!(t1.state, TrainState::Boring);
        assert!(t1.schedule.is_empty(), "P1-1: ToggleRailBore must clear stale schedule");
        assert!(t1.route.is_empty(), "P1-1: ToggleRailBore must clear stale route");
        assert_eq!(t1.target_vel, Fx::ZERO, "P1-1: ToggleRailBore must zero target_vel");
        t1.state = TrainState::WaitingSignal;
        rails.step_signals();
        assert_eq!(
            rails.trains[1].as_ref().unwrap().state,
            TrainState::Boring,
            "P1-1: boring train paused by WaitingSignal must recover into TrainState::Boring"
        );
    }

    // 3. P0-1 (Ловушки Б & В): Player-built (`prebuilt: false`) 45° DIAGONAL bridge over a deep
    // canyon built under live `rail_edits_in_flight = 2048` + `CollapseLayer` every single tick!
    let mut diag = flat_rail_range(
        [768, 128, 768],
        vec![
            RangeBlock {
                min: [140, 16, 140],
                max: [260, 32, 520],
                material: 6,
            },
            RangeBlock {
                min: [380, 16, 140],
                max: [520, 32, 520],
                material: 6,
            },
            RangeBlock {
                min: [260, 4, 140],
                max: [380, 16, 520],
                material: 0,
            },
        ],
        Vec::new(),
    );
    let store = diag.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    diag.matter.economy.ledger.generate(store, 300_000_000);
    assert_eq!(
        diag.execute_command(Command::BuildRail {
            waypoints: [[200, 32, 200], [440, 32, 440], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied,
        "45-degree diagonal player-built bridge must be accepted"
    );
    let mut built_tick = None;
    for tick in 0..140 {
        diag.step();
        assert!(diag.matter.economy.ledger.balanced());
        let all_op = diag
            .rails
            .as_ref()
            .unwrap()
            .sections
            .iter()
            .flatten()
            .all(|s| s.state == SectionState::Operational);
        if all_op {
            built_tick = Some(tick);
            break;
        }
    }
    assert!(
        built_tick.is_some(),
        "P0-1: 45-degree diagonal bridge must complete within 140 ticks under live budget"
    );
    // Step 15 MORE ticks AFTER completion so `CollapseLayer` + `invalidate_rail_from_changes`
    // run completely on the finished diagonal bridge!
    for _ in 0..15 {
        diag.step();
        assert!(diag.matter.economy.ledger.balanced());
    }
    assert_eq!(
        diag.collapsed_cells, 0,
        "P0-1 Ловушки Б & В: 45-degree player-built bridge must have ZERO collapsed cells!"
    );
    for sec in diag.rails.as_ref().unwrap().sections.iter().flatten() {
        assert_eq!(
            sec.state,
            SectionState::Operational,
            "P0-1: finished diagonal bridge section must remain Operational after CollapseLayer"
        );
    }
    // NEW-P1-1: Verify zero duplicate piers in `DynamicSpan.piers` across section junctions
    // AND after running `Command::RepairRail` on the bridge edge!
    let span_idx = diag.rails.as_ref().unwrap().edges[0]
        .as_ref()
        .unwrap()
        .dynamic_span_idx
        .expect("diagonal bridge dynamic span");
    let piers_before = diag.dynamic_spans[span_idx].piers.clone();
    assert!(!piers_before.is_empty());
    for (i, p) in piers_before.iter().enumerate() {
        assert!(
            !piers_before[..i].contains(p),
            "NEW-P1-1: bridge DynamicSpan.piers must never contain duplicate pier blocks"
        );
    }
    diag.rails.as_mut().unwrap().sections[0]
        .as_mut()
        .unwrap()
        .state = SectionState::Damaged;
    assert_eq!(
        diag.execute_command(Command::RepairRail { edge: 0 }),
        Outcome::Applied
    );
    for _ in 0..10 {
        diag.step();
    }
    assert_eq!(
        diag.dynamic_spans[span_idx].piers.len(),
        piers_before.len(),
        "NEW-P1-1: RepairRail must NOT duplicate piers in DynamicSpan.piers"
    );

    // 4. P2-1: `couple_trains` and `uncouple_tail` preserve `poff + lanes <= pe.lanes` on `trail`.
    let mut r_tr = flat_rail_range([1024, 128, 1024], Vec::new(), Vec::new());
    r_tr.add_prebuilt_rail_for_test(&[[100, 16, 400], [420, 16, 400]], 2, true)
        .unwrap();
    r_tr.add_prebuilt_rail_for_test(&[[420, 16, 400], [740, 16, 400]], 2, true)
        .unwrap();
    let t_lead = r_tr
        .spawn_rail_train_at(
            true,
            1,
            1,
            Fx::from_int(60),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2)],
        )
        .unwrap();
    let t_rear = r_tr
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailDeck, 2, 2)],
        )
        .unwrap();
    {
        let rails = r_tr.rails.as_mut().unwrap();
        // Simulate 1-lane lead having entered from edge 0 on lane `poff = 1`.
        rails.trains[usize::from(t_lead)]
            .as_mut()
            .unwrap()
            .trail
            .push((0, 1, 1));
        rails.trains[usize::from(t_lead)].as_mut().unwrap().lane_offset = 1;
        rails.couple_trains(t_lead, t_rear).expect("P2-1 couple with trail");
        let lead = rails.trains[usize::from(t_lead)].as_ref().unwrap();
        assert_eq!(lead.lanes, 2);
        assert_eq!(lead.lane_offset, 0);
        assert_eq!(
            lead.trail[0].2, 0,
            "P2-1: expanding consist must clamp trailing edge poff to pe.lanes - new_lanes (0)"
        );
    }

    // 5. P2-2: Mounted `RailFieldFactory` during `TrainState::Derailing` must NOT draw base store.
    let mut r_df = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![RangeUnitDef {
            kind: RangeUnitKind::RailFieldFactory,
            allied: true,
            at: [300, 16, 260],
            weapon: None,
        }],
    );
    let fact_uid = r_df
        .units
        .iter()
        .position(|u| u.kind == RangeUnitKind::RailFieldFactory)
        .unwrap();
    let df_store = r_df.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r_df.matter.economy.ledger.generate(df_store, 200_000_000);
    r_df.add_prebuilt_rail_for_test(&[[100, 16, 400], [820, 16, 400]], 2, true)
        .unwrap();
    let df_tid = r_df
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(420),
            1,
            &[(RangeUnitKind::RailDeck, 2, 2)],
        )
        .unwrap();
    let deck_uid = r_df.rails.as_ref().unwrap().trains[usize::from(df_tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r_df.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: fact_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(
        r_df.execute_command(Command::Produce {
            actor: fact_uid,
            kind: RangeUnitKind::Tank,
        })
        .accepted()
    );
    r_df.rails.as_mut().unwrap().trains[usize::from(df_tid)]
        .as_mut()
        .unwrap()
        .state = TrainState::Derailing;
    let store_before_derail = r_df.matter.economy.ledger.held(df_store);
    for _ in 0..6 {
        r_df.step();
        assert!(r_df.matter.economy.ledger.balanced());
    }
    assert_eq!(
        r_df.matter.economy.ledger.held(df_store),
        store_before_derail,
        "P2-2: mounted RailFieldFactory during TrainState::Derailing must NOT draw base store!"
    );
}
