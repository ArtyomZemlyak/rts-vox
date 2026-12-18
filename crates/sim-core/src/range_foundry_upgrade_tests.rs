use super::super::super::BlastRange;
use super::RangeUnit;
use crate::matter::Amount;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef, RangeUnitKind};
use modding::range_economy::RangeEconomy;

fn config() -> ExplosionConfig {
    ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap()
}

fn flat_layout(units: Vec<RangeUnitDef>) -> RangeLayout {
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.battle = true;
    l.idle_enemies = true;
    l.linked_parts = true;
    l.size = [1024, 512, 1024];
    l.clear_min = [64, 64];
    l.clear_max = [960, 960];
    l.blocks = vec![
        RangeBlock { min: [0, 0, 0], max: [1024, 512, 1024], material: 0 },
        RangeBlock { min: [0, 0, 0], max: [1024, 16, 1024], material: 1 },
    ];
    l.shields.clear();
    l.course = None;
    let mut e = RangeEconomy::stock();
    e.balance = None;
    e.bank.as_mut().unwrap().base_store = 1 << 40;
    l.economy = Some(e);
    l.units = units;
    l
}

fn seed(r: &mut BlastRange, allied: bool, amount: Amount) {
    let store = r.mining().unwrap().haul().unwrap().store(allied);
    let e = &mut r.matter.economy;
    e.ledger.reveal(e.ground, amount);
    assert_eq!(e.ledger.transfer(e.ground, store, amount), amount);
}

fn crew_layout(units: Vec<RangeUnitDef>, unit_yaws: Vec<u8>) -> RangeLayout {
    let mut l = flat_layout(units);
    l.allow_overlap = false;
    l.size = [2048, 512, 2048];
    l.clear_min = [64, 64];
    l.clear_max = [1984, 1984];
    l.blocks = vec![
        RangeBlock { min: [0, 0, 0], max: [2048, 512, 2048], material: 0 },
        RangeBlock { min: [0, 0, 0], max: [2048, 16, 2048], material: 1 },
    ];
    l.unit_yaws = unit_yaws;
    l
}

#[test]
fn greben_starting_crews_validate_all_four_quarter_turns() {
    let validator = crate::blast::placement::Validator::default();
    for allied in [true, false] {
        let default_yaw = if allied { 0 } else { 2 };
        for yaw in 0..4u8 {
            let yaws = if yaw == default_yaw { vec![] } else { vec![yaw] };
            let mut l = crew_layout(
                vec![RangeUnitDef {
                    kind: RangeUnitKind::GrebenStorage,
                    allied,
                    at: [1024, 16, 1024],
                    weapon: None,
                }],
                yaws,
            );
            super::starting_crews(&mut l);
            assert_eq!(l.units.len(), 10, "allied={allied} yaw={yaw}");
            let drones: Vec<usize> = l
                .units
                .iter()
                .enumerate()
                .filter(|(_, u)| u.kind == RangeUnitKind::SkobaDrone)
                .map(|(i, _)| i)
                .collect();
            assert_eq!(drones.len(), 8, "allied={allied} yaw={yaw}");
            for &id in &drones {
                assert_eq!(l.units[id].allied, allied);
                assert_eq!(l.unit_yaw(id), yaw, "allied={allied} yaw={yaw} id={id}");
            }
            assert_eq!(
                l.units
                    .iter()
                    .filter(|u| u.kind == RangeUnitKind::Crawler)
                    .count(),
                1
            );
            if yaw == default_yaw {
                assert!(l.unit_yaws.is_empty());
            }
            validator
                .validate(&l)
                .unwrap_or_else(|e| panic!("allied={allied} yaw={yaw} failed: {e:?}"));
        }
    }
}

#[test]
fn greben_starting_crews_avoid_explicit_drones_and_keep_classic_pads() {
    let validator = crate::blast::placement::Validator::default();
    for yaw in 0..4u8 {
        let mut station = RangeUnit::placed(
            RangeUnitKind::GrebenStorage,
            true,
            [1024, 16, 1024],
            true,
        );
        station.motion.drive.head = i32::from(yaw) * fx::angle::FULL / 4;
        station.update_pose(station.motion.drive.head);
        let explicit_at = station.greben_drone_pad(2);
        let yaws = if yaw == 0 { vec![] } else { vec![yaw, yaw] };
        let mut l = crew_layout(
            vec![
                RangeUnitDef {
                    kind: RangeUnitKind::GrebenStorage,
                    allied: true,
                    at: [1024, 16, 1024],
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::SkobaDrone,
                    allied: true,
                    at: explicit_at,
                    weapon: None,
                },
            ],
            yaws,
        );
        super::starting_crews(&mut l);
        assert_eq!(l.units.len(), 10, "yaw={yaw}");
        let mut positions: Vec<[i32; 3]> = l
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.kind == RangeUnitKind::SkobaDrone)
            .map(|(id, u)| {
                assert_eq!(l.unit_yaw(id), yaw, "yaw={yaw} id={id}");
                u.at
            })
            .collect();
        assert_eq!(positions.len(), 8, "yaw={yaw}");
        positions.sort_unstable();
        positions.dedup();
        assert_eq!(positions.len(), 8, "duplicate drone pad at yaw={yaw}");
        validator
            .validate(&l)
            .unwrap_or_else(|e| panic!("explicit drone yaw={yaw} failed: {e:?}"));
    }

    let mut classic = RangeUnit::placed(
        RangeUnitKind::GrebenStorage,
        true,
        [1024, 16, 1024],
        true,
    );
    classic.body.mm = 200;
    assert_eq!(classic.greben_pitch_div(), 1);
    for (slot, &pad) in voxel::unit::GREBEN_DRONE_PADS.iter().enumerate() {
        assert_eq!(classic.greben_drone_pad(slot), classic.greben_world_pos(pad));
    }
}

#[test]
fn kil_factory_upgrade_preserves_matter_links_and_restores() {
    let l = flat_layout(vec![RangeUnitDef {
        kind: RangeUnitKind::KilFactoryT1,
        allied: true,
        at: [500, 16, 500],
        weapon: None,
    }]);
    let mut r = BlastRange::with_saved_layout(config(), l).unwrap();
    seed(&mut r, true, 1 << 30);

    for next in [
        RangeUnitKind::KilFactoryT2,
        RangeUnitKind::KilFactoryT3,
        RangeUnitKind::KilFactoryT4,
    ] {
        let store = r.mining().unwrap().haul().unwrap().store(true);
        let body = r.matter.body_container(0);
        let total_before =
            r.matter.economy.ledger.held(store) + r.matter.economy.ledger.held(body);
        assert!(r.upgrade_kil(0), "upgrade to {next:?} should succeed");
        assert_eq!(r.units[0].kind, next);
        let total_after =
            r.matter.economy.ledger.held(store) + r.matter.economy.ledger.held(body);
        assert_eq!(total_after, total_before);
        assert_eq!(
            r.matter.economy.ledger.held(body),
            r.matter.template_matter(&r.units[0])
        );
        let restored = BlastRange::restore(r.config, &r.snapshot())
            .expect("upgraded factory snapshot restores");
        assert_eq!(restored.units[0].kind, next);
        assert_eq!(restored.state_hash(), r.state_hash());
        r = restored;
    }
}

#[test]
fn greben_pitch_interface_points_and_snapshot_restore() {
    let l = flat_layout(vec![RangeUnitDef {
        kind: RangeUnitKind::GrebenStorage,
        allied: true,
        at: [500, 16, 500],
        weapon: None,
    }]);
    let r = BlastRange::with_saved_layout(config(), l).unwrap();
    let greben = &r.units[0];
    assert!(greben.full_greben());

    let legacy = RangeUnit::of_kind_original_geometry(
        RangeUnitKind::GrebenStorage,
        [500, 16, 500],
        true,
        false,
    );
    assert!(!legacy.full_greben());
    assert_eq!(legacy.greben_pitch_div(), 1);

    let div = greben.greben_pitch_div();
    if greben.body.vol.nx == 88 {
        assert_eq!(div, 2);
        assert_eq!(greben.body.vol.ny, 52);
        assert_eq!(greben.body.vol.nz, 40);
        assert_eq!(
            greben.greben_local_point(voxel::unit::GREBEN_DRONE_PADS[0]),
            [11, 13, 5]
        );
        assert_eq!(
            greben.greben_local_point(voxel::unit::GREBEN_DRONE_PADS[3]),
            [11, 13, 35]
        );
        assert_eq!(
            greben.greben_local_point(voxel::unit::GREBEN_DRONE_PADS[4]),
            [30, 52, 5]
        );
        assert_eq!(
            greben.greben_local_point(voxel::unit::GREBEN_DRONE_PADS[7]),
            [30, 52, 35]
        );
        assert_eq!(
            greben.greben_local_point([0, 14, voxel::unit::GREBEN_CRAWLER_SOCKET_Z[0]]),
            [0, 7, 10]
        );
        assert_eq!(
            greben.greben_local_point([0, 14, voxel::unit::GREBEN_CRAWLER_SOCKET_Z[1]]),
            [0, 7, 30]
        );
    } else {
        assert_eq!(div, 1);
        assert_eq!(greben.body.vol.nx, 176);
        assert_eq!(
            greben.greben_local_point(voxel::unit::GREBEN_DRONE_PADS[0]),
            [22, 27, 10]
        );
        assert_eq!(
            greben.greben_local_point([0, 14, voxel::unit::GREBEN_CRAWLER_SOCKET_Z[0]]),
            [0, 14, 20]
        );
        assert_eq!(
            greben.greben_local_point([0, 14, voxel::unit::GREBEN_CRAWLER_SOCKET_Z[1]]),
            [0, 14, 60]
        );
    }

    for slot in 0..8 {
        let p = greben.greben_drone_pad(slot);
        assert!((0..3).all(|a| p[a] > 0 && p[a] < r.size[a] as i32));
    }
    for bay in 0..2 {
        let m = greben.greben_crawler_mouth(bay);
        assert!((0..3).all(|a| m[a] > 0 && m[a] < r.size[a] as i32));
    }

    let restored =
        BlastRange::restore(r.config, &r.snapshot()).expect("greben snapshot restores");
    assert!(restored.units[0].full_greben());
    assert_eq!(restored.units[0].body.vol.nx, greben.body.vol.nx);
    assert_eq!(restored.units[0].body.vol.ny, greben.body.vol.ny);
    assert_eq!(restored.units[0].body.vol.nz, greben.body.vol.nz);
    assert_eq!(restored.state_hash(), r.state_hash());
}
