use super::*;
use phys::V3;

fn scene(kind: RangeUnitKind, battle: bool, c: ExplosionConfig) -> BlastRange {
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.course = None;
    l.blocks.clear();
    l.clear_min = [64, 64];
    l.clear_max = [600, 600];
    l.battle = battle;
    l.units = vec![modding::range::RangeUnitDef {
        kind,
        allied: false,
        at: [320, FLOOR, 320],
        weapon: None,
    }];
    let probe = RangeUnit::of_kind(kind, l.units[0].at);
    let (lo, hi) = probe.bounds();
    if (0..3).any(|a| lo[a] < 1 || hi[a] >= l.size[a] as i32 - 1) {
        l.size = [4096, 2048, 4096];
        l.units[0].at = [1600, FLOOR, 1600];
        l.clear_max = [4032, 4032];
    }
    let mut r = BlastRange::with_layout(c, l).unwrap();
    r.control();
    r
}
fn shell() -> ExplosionConfig {
    ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap()
}
fn stationary() -> impl Iterator<Item = RangeUnitKind> {
    // Keep the legacy offset/excavation matrix at its original scale.
    // The new 140 m logistics building needs separate bounded probes below.
    RangeUnitKind::ALL
        .into_iter()
        .take(14)
        .filter(|k| k.emplacement())
}
fn burst(r: &mut BlastRange, at: [i32; 3]) {
    let c = r.config;
    let wave = Explosion::begin_impact(
        &r.world,
        at,
        [at[0], at[1] + 1, at[2]],
        &c,
        &r.units,
        r.matter.tuning.body_energy_pct,
    );
    if r.battle_mode() {
        r.battle.shell_config = c;
        r.battle.waves.push(Burst {
            weapon: Weapon::Blast,
            wave,
            energy: u64::from(c.material_energy_j) * 1000,
            side: None,
        });
    } else {
        r.matter.begin(c.material_energy_j, c.fragment_box);
        r.explosion = Some(wave);
    }
}

#[test]
fn rooted_colony_cover_follows_both_seats_and_the_actual_body() {
    use modding::range_frontier::{living_veins, Faction::*};

    for (a, b) in [(Mycelium, Cybers), (Cybers, Mycelium)] {
        let mut layout = living_veins(a, b).unwrap();
        let [x, y, z] = layout.units[0].at;
        layout.rooted_colony = false;
        layout.root_piles = false;
        let stock = foundation::blocks(&layout);
        assert!(!layout.to_ron().unwrap().contains("rooted_colony"));
        layout.rooted_colony = true;
        let blocks = foundation::blocks(&layout);
        assert_eq!(blocks.len(), stock.len() + 9);
        assert_eq!(&blocks[10..], &stock[1..]);
        let slab = &blocks[9];
        assert_eq!(slab.max[1], y - 1);
        assert!(blocks[..9].iter().all(|p| p.max[1] == y && p.min[1] == y - 1));
        let mut rotated = layout.clone();
        rotated.unit_yaws.resize(rotated.units.len(), 0);
        rotated.unit_yaws[0] = (layout.unit_yaw(0) + 1) % 4;
        let turn = foundation::blocks(&rotated);
        assert_eq!(turn[0].min[0] - x, blocks[0].min[2] - z);
        assert_eq!(turn[0].min[2] - z, blocks[0].min[0] - x);

        let terrain = RangeTerrain::new(true, Some(layout));
        let mut col = [0; 2];
        for dx in [0, 2] {
            terrain.column((x + dx) as u32, z as u32, (y - 2) as u32, &mut col);
            assert_eq!(col[0], slab.material);
            assert_eq!(col[1] == slab.material, dx == 0);
            assert_ne!(col[1], 0);
        }
    }
}

#[test]
fn rooted_colony_piles_leave_native_terrain_between_independent_columns() {
    use modding::range_frontier::{living_veins, Faction::*};
    for (a, b) in [(Mycelium, Cybers), (Cybers, Mycelium)] {
        let mut layout = living_veins(a, b).unwrap();
        layout.rooted_colony = true;
        layout.root_piles = false;
        let old = foundation::blocks(&layout);
        assert!(!layout.to_ron().unwrap().contains("root_piles"));
        let [x, y, z] = layout.units[0].at;
        layout.root_piles = true;
        let anchors = foundation::blocks(&layout);
        let n = anchors.len() - (old.len() - 10);
        assert_eq!(&anchors[n..], &old[10..]);
        assert!(anchors[..n-9].iter().all(|p| p.material == modding::range::strata::MAT_BEDROCK));
        let terrain = RangeTerrain::new(true, Some(layout));
        let at = |wx: i32, wz: i32| {
            let mut col = vec![0; y as usize];
            terrain.column(wx as u32, wz as u32, 0, &mut col);
            for (j, &id) in col.iter().enumerate() {
                assert_eq!(id, terrain.material(wx as u32, j as u32, wz as u32));
            }
            col
        };
        let floor = old[9].min[1] as usize;
        for p in &anchors[n-9..n] {
            assert!(at(p.min[0], p.min[2])[floor..].iter().all(|&v| v == old[9].material));
        }
        let toe = at(x+1, z);
        assert_eq!(toe[floor], modding::range::strata::MAT_BEDROCK);
        assert_ne!(toe[y as usize - 1], old[9].material);
        assert!(!at(x+12, z+12)[floor..].contains(&old[9].material));
    }
}

#[test]
fn rooted_colony_piles_survive_replay_and_release_when_cut() {
    root_loss_after_cut(true);
}

#[test]
fn rooted_colony_remains_anchored_until_undermined() {
    root_loss_after_cut(false);
}

fn root_loss_after_cut(piles: bool) {
    use modding::range_frontier::{living_veins, Faction::*};
    let mut layout = living_veins(Mycelium, Cybers).unwrap();
    layout.rooted_colony = true;
    layout.root_piles = false;
    let footing = foundation::blocks(&layout);
    layout.root_piles = piles;
    let mut sim = BlastRange::with_layout(shell(), layout).unwrap();
    sim.set_navigation_workers(1);
    sim.set_physics_workers(1);
    sim.start_battle().unwrap();
    let origin = sim.units[0].motion.pos;
    sim.units[0].motion.hull.vy = Fx::from_int(10);
    sim.step();
    assert_eq!(sim.units[0].motion.pos, origin);
    assert_eq!(sim.units[0].motion.hull.vy, Fx::ZERO);

    let slab = &footing[9];
    for x in slab.min[0]..slab.max[0] {
        for z in slab.min[2]..slab.max[2] {
            for y in slab.min[1]..=slab.max[1] {
                sim.world.queue_dig(x as u32, y as u32, z as u32);
                if sim.world.queued() >= 8192 {
                    sim.world.flush();
                }
            }
        }
    }
    while sim.world.queued() > 0 {
        sim.world.flush();
    }
    let mut copy = BlastRange::restore(sim.config, &sim.snapshot()).unwrap();
    copy.set_physics_workers(1);
    copy.set_navigation_workers(1);
    for _ in 0..24 {
        sim.step();
        copy.step();
    }
    assert_eq!(sim.state_hash(), copy.state_hash());
    assert!(sim.units[0].motion.pos[1] < origin[1]);
}

#[test]
fn new_emplacements_have_complete_footings_and_hold_their_foundation() {
    for kind in RangeUnitKind::ALL
        .into_iter()
        .skip(14)
        .filter(|k| k.emplacement())
    {
        let mut r = scene(kind, true, shell());
        let f = foundation::blocks(r.layout.as_ref().unwrap())
            .pop()
            .unwrap();
        let [cx, _, cz] = r.units[0].at;
        for (x, z) in [(f.min[0], f.min[2]), (cx, cz), (f.max[0] - 1, f.max[2] - 1)] {
            assert_eq!(
                r.world.material(x as u32, (FLOOR - 1) as u32, z as u32),
                2,
                "{kind:?}"
            );
        }
        let before = r.units[0].motion.pos;
        r.units[0].motion.hull.vy = Fx::from_int(10);
        for _ in 0..3 {
            r.step();
        }
        assert_eq!(r.units[0].motion.pos, before, "{kind:?}");
        assert_eq!(r.units[0].motion.hull.vy, Fx::ZERO);
        assert!(r.matter.economy.ledger.balanced());
    }
}

#[test]
fn foundations_cover_every_emplacement_and_both_generator_paths() {
    for kind in stationary() {
        let r = scene(kind, true, shell());
        let [cx, _, cz] = r.units[0].at;
        let l = r.layout.as_ref().unwrap();
        let f = foundation::blocks(l).pop().unwrap();
        let g = RangeTerrain::new(true, Some(l.clone()));
        let mut column = vec![0; 32];
        for (x, z) in [(f.min[0], f.min[2]), (cx, cz), (f.max[0] - 1, f.max[2] - 1)] {
            g.column(x as u32, z as u32, 0, &mut column);
            for y in 0..32 {
                assert_eq!(column[y as usize], g.material(x as u32, y, z as u32));
                if y as i32 >= f.min[1] && (y as i32) < f.max[1] {
                    assert_eq!(
                        column[y as usize],
                        foundation::tuning().material,
                        "{kind:?}"
                    );
                }
            }
        }
        assert_eq!(r.world.material(cx as u32, 15, cz as u32), 2);
        assert_eq!(r.world.material(cx as u32, 3, cz as u32), 1);
    }
    let r = scene(RangeUnitKind::Tank, true, shell());
    assert!(foundation::blocks(r.layout.as_ref().unwrap()).is_empty());
    assert_ne!(r.world.material(320, 15, 320), 2);
}

#[test]
fn the_stationary_test_gun_has_a_footing_but_a_hidden_battle_gun_does_not() {
    let r = scene(RangeUnitKind::Tank, false, shell());
    let mut l = r.layout.unwrap();
    l.gun_kind = RangeUnitKind::TurretT2;
    let manual = BlastRange::with_layout(shell(), l.clone()).unwrap();
    let [x, y, z] = l.gun;
    assert_eq!(manual.world.material(x as u32, (y - 1) as u32, z as u32), 2);
    l.battle = true;
    let battle = BlastRange::with_layout(shell(), l).unwrap();
    assert_ne!(battle.world.material(x as u32, (y - 1) as u32, z as u32), 2);
}

#[test]
fn rubble_cannot_lift_an_attached_building_and_zero_speed_does_not_anchor_a_tank() {
    for kind in stationary() {
        let mut r = scene(kind, true, shell());
        let pos = r.units[0].motion.pos;
        let [cx, _, cz] = r.units[0].at;
        let mut rubble = nav::vehicle::Rubble::from_sorted(
            (cx - 70..cx + 70)
                .flat_map(|x| (cz - 70..cz + 70).map(move |z| ([x, z], 40)))
                .collect(),
        );
        for enabled in [false, true] {
            let u = &mut r.units[0];
            u.motion.enabled = enabled;
            u.motion.step(
                &r.world,
                &u.body,
                true,
                false,
                crate::mobility::Mobility::intact(false),
                &[],
                0,
                98,
                &rubble,
                &nav::vehicle::Changed::everywhere(),
            );
            assert_eq!(u.motion.pos, pos, "{kind:?}");
            assert_eq!(u.motion.hull.up, V3::UP);
        }
        rubble = nav::vehicle::Rubble::new();
        let body = voxel::unit::tank();
        let mut tank = motion::Motion::new([320, FLOOR, 320], RangeUnitKind::Tank, &body);
        tank.speed = 0;
        tank.hull.vy = Fx::from_int(10);
        tank.passive(
            &r.world,
            &rubble,
            &body,
            98,
            crate::mobility::Mobility::intact(true),
            &[],
        );
        assert!(tank.pos[1] > pos[1], "zero-speed mobile tank was attached");
    }
}

#[test]
fn ordinary_ground_blast_keeps_all_buildings_rigid_in_both_modes() {
    for kind in stationary() {
        for battle in [false, true] {
            for offset in [
                [0, 0],
                [25, 0],
                [-25, 0],
                [0, 18],
                [0, -18],
                [25, 18],
                [-25, -18],
                [40, 0],
                [-40, 0],
            ] {
                let mut r = scene(kind, battle, shell());
                let pos = r.units[0].motion.pos;
                let [cx, _, cz] = r.units[0].at;
                burst(&mut r, [cx + offset[0], 15, cz + offset[1]]);
                for _ in 0..90 {
                    r.step();
                    assert_eq!(
                        r.units[0].motion.pos, pos,
                        "{kind:?} battle={battle} offset={offset:?}"
                    );
                    assert_eq!(r.units[0].motion.hull.vy, Fx::ZERO);
                    assert_eq!(r.units[0].motion.hull.up, V3::UP);
                    assert_eq!(r.units[0].motion.hull.w, V3::ZERO);
                    assert!(r.matter.economy.ledger.balanced());
                }
                assert!(
                    r.removed_materials[2] > 0,
                    "test must damage concrete: {kind:?} offset={offset:?}"
                );
            }
        }
    }
}

#[test]
fn heavy_ground_blast_can_destroy_a_turrets_footing() {
    let c = ExplosionConfig::from_ron(include_str!("../../../data/siege-shell.ron")).unwrap();
    // The actual T3 charge, without a class-specific concrete bypass.
    c.validate().unwrap();
    let mut r = scene(RangeUnitKind::TurretT1, true, c);
    let before = r.units[0].motion.pos[1];
    burst(&mut r, [320, 15, 320]);
    let mut min = before;
    for _ in 0..120 {
        r.step();
        min = min.min(r.units[0].motion.pos[1]);
        assert!(r.matter.economy.ledger.balanced());
    }
    assert!(r.removed_materials[2] > 0);
    assert!(
        min < before.sub(Fx::ONE),
        "heavy blast left turret anchored: {min:?}"
    );
}

#[test]
fn undermined_footings_fall_and_replay_across_workers() {
    for kind in stationary() {
        let mut r = scene(kind, true, shell());
        let f = foundation::blocks(r.layout.as_ref().unwrap())
            .pop()
            .unwrap();
        for x in f.min[0]..f.max[0] {
            for z in f.min[2]..f.max[2] {
                for y in 8..FLOOR {
                    r.world.queue_dig(x as u32, y as u32, z as u32);
                    if r.world.queued() >= 8192 {
                        r.world.flush();
                    }
                }
            }
        }
        while r.world.queued() > 0 {
            r.world.flush();
        }
        let bytes = r.snapshot();
        let mut copy = BlastRange::restore(r.config, &bytes).unwrap();
        assert_eq!(copy.snapshot(), bytes);
        r.set_physics_workers(1);
        copy.set_physics_workers(4);
        for _ in 0..90 {
            r.step();
            copy.step();
            assert_eq!(r.state_hash(), copy.state_hash(), "{kind:?}");
        }
        assert!(
            r.units[0].motion.pos[1] < Fx::from_int(10),
            "{kind:?} floats"
        );
    }
}

#[test]
fn warm_reset_rebuilds_moved_and_removed_footings() {
    let mut r = scene(RangeUnitKind::TurretT1, true, shell());
    let mut l = r.layout.clone().unwrap();
    l.units[0].at[0] += 100;
    assert!(!r.same_authored_terrain(&l));
    let mut warm = r
        .rebuilt_with_layout(shell(), l.clone(), &placement::Validator::default())
        .unwrap();
    let fresh = BlastRange::with_layout(shell(), l).unwrap();
    assert_eq!(warm.state_hash(), fresh.state_hash());
    assert_eq!(warm.world.material(420, 15, 320), 2);
    assert_ne!(warm.world.material(320, 15, 320), 2);
    let mut l = warm.layout.clone().unwrap();
    l.units[0].kind = RangeUnitKind::Tank;
    assert!(!warm.same_authored_terrain(&l));
    let warm = warm
        .rebuilt_with_layout(shell(), l.clone(), &placement::Validator::default())
        .unwrap();
    assert_eq!(
        warm.state_hash(),
        BlastRange::with_layout(shell(), l).unwrap().state_hash()
    );
}

fn bearing_grid(layout: &RangeLayout, id: usize) -> Vec<[i32; 2]> {
    let def = &layout.units[id];
    let unit = if let Some(body) = layout.unit_body(id) {
        RangeUnit::with_body(def.kind, def.at, RangeUnit::authored_body(def.kind, body).unwrap())
    } else {
        RangeUnit::of_kind(def.kind, def.at)
    };
    let shape = unit.motion.probe_shape(&unit.body);
    let (c, s) = crate::ride::heading_of(i32::from(layout.unit_yaw(id)) * fx::angle::QUARTER);
    let mut out = Vec::new();
    for sx in -1..=1 {
        for sz in -1..=1 {
            let dx = Fx::from_int(sx * shape.half[0].max(shape.support[0]));
            let dz = Fx::from_int(sz * shape.half[1].max(shape.support[1]));
            out.push([
                unit.motion.pos[0].add(dx.mul(c)).sub(dz.mul(s)).to_int_trunc(),
                unit.motion.pos[2].add(dx.mul(s)).add(dz.mul(c)).to_int_trunc(),
            ]);
        }
    }
    out.sort_unstable();
    out.dedup();
    assert_eq!(out.len(), 9);
    out
}

fn bearing_count(terrain: &RangeTerrain, map: &RangeLayout, id: usize) -> usize {
    let y = map.units[id].at[1];
    let t = foundation::tuning();
    let grid = terrain.index.root_grids.get(&id).map_or_else(
        || bearing_grid(map, id),
        |grid| grid.anchors.iter().map(|a| a.xz).collect(),
    );
    grid.into_iter().filter(|&[x, z]| {
        let mut col = vec![0; y as usize];
        terrain.column(x as u32, z as u32, 0, &mut col);
        col.iter().enumerate().all(|(h, &mat)| {
            assert_eq!(mat, terrain.material(x as u32, h as u32, z as u32));
            if (h as i32) < y - t.depth { mat != 0 } else { mat == t.material }
        })
    }).count()
}

fn slab_layout(kind: RangeUnitKind, yaw: u8) -> RangeLayout {
    let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    map.course = None;
    map.blocks.clear();
    map.battle = true;
    map.clear_min = [64, 64];
    map.clear_max = [600, 600];
    map.units.truncate(1);
    map.units[0].kind = kind;
    map.units[0].at = [320, FLOOR, 320];
    map.unit_yaws = vec![yaw];
    map
}

#[test]
fn fitted_slabs_only_change_deficient_ordinary_support_grids() {
    use RangeUnitKind::*;
    for kind in [TurretT1, TurretT2, PowerPlantT1] {
        for yaw in 0..4 {
            let map = slab_layout(kind, yaw);
            let legacy = RangeTerrain::with_slabs(true, Some(map.clone()), false);
            let current = RangeTerrain::new(true, Some(map.clone()));
            let changes = yaw % 2 == 1 && kind != TurretT2;
            assert_eq!(current.index.fitted_slabs, changes, "{kind:?} {yaw}");
            assert_eq!(bearing_count(&legacy, &map, 0), if changes { 3 } else { 9 });
            assert_eq!(bearing_count(&current, &map, 0), 9);
            if !changes {
                assert_eq!(current.index.foundations, legacy.index.foundations);
            }
        }
    }
}

#[test]
fn fitted_slabs_follow_body_aliases_independently_of_root_piles() {
    use modding::range_frontier::{living_veins, Faction::*};
    for (a, b) in [(Mycelium, Cybers), (Cybers, Mycelium)] {
        let mut map = living_veins(a, b).unwrap();
        let other = map.units.iter().position(|u| {
            u.kind == RangeUnitKind::Base && u.allied != map.units[0].allied
        }).unwrap();
        assert!(!foundation::recipe(&map, true).1);
        map.unit_body_refs.insert(other, 0);
        map.unit_yaws.resize(map.units.len(), 0);
        map.unit_yaws[other] = 3;
        map.unit_yaws[0] = 1;
        for (rooted, piles) in [(false, false), (true, false), (true, true)] {
            map.rooted_colony = rooted;
            map.root_piles = piles;
            map.validate().unwrap();
            let legacy = RangeTerrain::with_slabs(true, Some(map.clone()), false);
            let current = RangeTerrain::new(true, Some(map.clone()));
            assert_eq!(bearing_count(&legacy, &map, 0), if rooted { 9 } else { 1 });
            assert_eq!(bearing_count(&legacy, &map, other), 1);
            assert_eq!(current.index.root_grids.contains_key(&0), piles);
            assert!(!current.index.root_grids.contains_key(&other));
            for id in [0, other] {
                assert_eq!(bearing_count(&current, &map, id), 9);
            }
        }
    }
}

#[test]
fn fitted_slabs_restore_the_saved_generator_and_reset_to_the_new_one() {
    let map = slab_layout(RangeUnitKind::TurretT1, 1);
    let mut fresh = BlastRange::with_layout(shell(), map.clone()).unwrap();
    let before = fresh.snapshot();
    let pos = crate::blast::snapshot_payload_offset(&before);
    assert_eq!(&before[pos..pos + 4], &foundation::TAG.to_le_bytes());
    let mut old_bytes = before.clone();
    // This undamaged map uses the same authored RON and initial actor state.
    old_bytes.drain(pos..pos + 6);
    let mut old = BlastRange::restore(shell(), &old_bytes).unwrap();
    assert_eq!(old.snapshot(), old_bytes);
    assert!(!old.same_authored_terrain(&map));
    assert_ne!(old.world.material(320, 15, 345), foundation::tuning().material);
    let reset = old.rebuilt_with_layout(shell(), map.clone(), &placement::Validator::default()).unwrap();
    assert_eq!(reset.snapshot(), before);
    assert_eq!(reset.world.material(320, 15, 345), foundation::tuning().material);
    drop(reset);
    drop(old);
    fresh.control();
    let at = fresh.units[0].motion.pos;
    fresh.units[0].motion.hull.vy = Fx::from_int(10);
    fresh.step();
    assert_eq!(fresh.units[0].motion.pos, at);
    assert_eq!(fresh.units[0].motion.hull.vy, Fx::ZERO);
    fresh.world.queue_dig(320, 15, 345);
    fresh.world.flush();
    let saved = fresh.snapshot();
    let restored = BlastRange::restore(shell(), &saved).unwrap();
    assert_eq!(restored.snapshot(), saved);
    assert_eq!(restored.world.material(320, 15, 345), 0);
    assert_eq!(restored.world.material(320, 14, 345), foundation::tuning().material);
}

#[test]
fn fitted_slabs_reject_a_spurious_envelope() {
    let map = slab_layout(RangeUnitKind::TurretT1, 0);
    let mut bytes = BlastRange::with_layout(shell(), map).unwrap().snapshot();
    let pos = crate::blast::snapshot_payload_offset(&bytes);
    let forged = foundation::TAG.to_le_bytes().into_iter().chain(0x8001u16.to_le_bytes());
    bytes.splice(pos..pos, forged);
    assert!(BlastRange::restore(shell(), &bytes).is_none());
}


#[test]
fn fitted_slabs_protect_the_neighbour_even_when_the_root_is_placed_last() {
    let mut map = slab_layout(RangeUnitKind::TurretT1, 0);
    map.units[0].at[0] += 68;
    map.units.push(modding::range::RangeUnitDef {
        allied: true,
        kind: RangeUnitKind::Base,
        at: [320, FLOOR, 320],
        weapon: None,
    });
    map.unit_yaws.push(0);
    map.rooted_colony = true;
    map.root_piles = true;
    map.colony = RangeLayout::from_ron(include_str!("../../../data/range-mycelium.ron")).unwrap().colony;
    map.colony.as_mut().unwrap().root = [250, FLOOR, 320];
    map.allow_overlap = false;
    let validator = placement::Validator::default();
    // The bodies have a 10 dm gap. T1's bearing at x=363 still lies inside
    // the collar of the outer pile at x=360, one cell below its top.
    let old = validator.prepare_with_slabs(&map, false).unwrap();
    assert_eq!(old.material(363, 14, 320), modding::range::strata::MAT_BEDROCK);
    assert_eq!(bearing_count(&old, &map, 0), 8);
    let first = validator.prepare(&map).unwrap();
    assert!(first.index.fitted_slabs);
    for id in 0..2 {
        assert_eq!(bearing_count(&first, &map, id), 9);
    }
    map.units.swap(0, 1);
    let second = validator.prepare(&map).unwrap();
    assert!(!second.index.fitted_slabs);
    for id in 0..2 {
        assert_eq!(bearing_count(&second, &map, id), 9);
    }
    for x in 356..=364 {
        for z in 318..=322 {
            for y in 4..16 {
                assert_eq!(first.material(x, y, z), second.material(x, y, z));
            }
        }
    }
    assert_eq!(first.material(357, 14, 320), modding::range::strata::MAT_BEDROCK);
    assert_eq!(first.material(363, 14, 320), foundation::tuning().material);
}

fn planted(yaw: u8) -> RangeLayout {
    let mut map = slab_layout(RangeUnitKind::Base, yaw);
    let mut living = RangeLayout::from_ron(include_str!("../../../data/range-living-veins.ron")).unwrap();
    map.unit_bodies.insert(0, living.unit_bodies.remove(&0).unwrap());
    map.units[0].allied = true;
    map.rooted_colony = true;
    map.root_piles = true;
    map.colony = RangeLayout::from_ron(include_str!("../../../data/range-mycelium.ron")).unwrap().colony;
    map.colony.as_mut().unwrap().root = [250, FLOOR, 320];
    map
}

#[test]
fn rooted_sole_columns_meet_real_cells_at_all_yaws_and_on_both_sides() {
    let mut map = planted(0);
    let b = RangeUnit::authored_body(RangeUnitKind::Base, map.unit_body(0).unwrap()).unwrap();
    let mut unit = RangeUnit::with_body(RangeUnitKind::Base, map.units[0].at, b);
    let mut previous = None;
    for yaw in 0..4 {
        map.unit_yaws[0] = yaw;
        map.units[0].allied = yaw % 2 == 0;
        map.colony.as_mut().unwrap().allied = map.units[0].allied;
        unit.motion.drive.head = i32::from(yaw) * fx::angle::QUARTER;
        unit.update_pose(unit.motion.drive.head);
        let terrain = RangeTerrain::new(true, Some(map.clone()));
        let grid = &terrain.index.root_grids[&0];
        assert_eq!(bearing_count(&terrain, &map, 0), 9);
        let mut cells = std::collections::BTreeSet::new();
        for a in &grid.anchors {
            assert!(cells.insert(a.cell));
            assert_eq!(a.layers, 3);
            let [x, z] = a.xz;
            assert_eq!(local_in(&unit.body, [x, FLOOR, z], &unit.pose), Some([a.cell[0], 0, a.cell[1]]));
            assert!(a.attached(FLOOR, &unit.body, &unit.pose));
        }
        assert_eq!(cells.len(), 9);
        if let Some(first) = previous.replace(cells.clone()) {
            assert_eq!(first, cells);
        }
    }
    // A second instance can share the template without sharing a world point.
    let mut other = map.units[0].clone();
    other.at[0] += 160;
    map.units.push(other);
    map.unit_body_refs.insert(1, 0);
    map.unit_yaws.push(0);
    let (_, _, grids) = foundation::recipe(&map, true);
    assert_eq!(grids.len(), 2);
    for (a, b) in grids[&0].anchors.iter().zip(&grids[&1].anchors) {
        assert_eq!(a.cell, b.cell);
        assert_ne!(a.xz, b.xz);
    }
}

#[test]
fn rooted_sole_shares_the_damage_threshold_and_never_reselects_after_restore() {
    let mut scene = BlastRange::with_layout(shell(), planted(3)).unwrap();
    let grid = scene.units[0].motion.root_grid.clone().unwrap();
    let holds = |r: &mut BlastRange| {
        let u = &mut r.units[0];
        u.motion.hold_foundation(&r.world, &u.body)
    };
    let cut = |r: &mut BlastRange, cell: [usize; 3]| {
        let u = &mut r.units[0];
        let (old, seg) = (u.removed.len(), u.seg_removed.len());
        assert!(u.body.remove(cell[0], cell[1], cell[2]));
        u.removed.push(cell.map(|v| v as u8));
        u.revision += 1;
        u.geom_rev += 1;
        r.matter.annihilate_removed(0, u, old, seg);
        u.refresh_damage(0);
    };
    assert!(holds(&mut scene));
    let [x, z] = grid.anchors[0].cell;
    let top = (3..usize::from(scene.units[0].body.vol.ny)).rev()
        .find(|&y| scene.units[0].body.vol.get(x, y, z)).unwrap();
    cut(&mut scene, [x, top, z]);
    // Cut four independent columns in earth. A roof hit must not cost a fifth.
    for a in &grid.anchors[1..5] {
        scene.world.queue_dig(a.xz[0] as u32, (FLOOR-2) as u32, a.xz[1] as u32);
    }
    scene.world.flush();
    assert!(holds(&mut scene));
    // Cut the middle of the still-solid centre toe, leaving its bottom cell.
    cut(&mut scene, [x, 1, z]);
    assert!(!holds(&mut scene));
    let saved = scene.snapshot();
    let mut copy = BlastRange::restore(scene.config, &saved).unwrap();
    assert_eq!(saved, copy.snapshot());
    assert_eq!(copy.units[0].motion.root_grid.as_ref().unwrap(), &grid);
    assert!(!holds(&mut copy));
    assert!(copy.matter.economy.ledger.balanced());
}

#[test]
fn rooted_sole_keeps_both_legacy_recipes_and_the_live_slot_boundary() {
    use foundation::Source;
    let mut map = planted(1);
    for fitted in [false, true] {
        if fitted {
            let mut other = map.units[0].clone();
            other.at = [160, FLOOR, 160];
            other.kind = RangeUnitKind::TurretT1;
            map.units.push(other);
            map.unit_yaws.push(1);
        }
        let src = Source { fitted, sole: false, first_live: None };
        let old = BlastRange::with_saved_layout_for_restore(shell(), map.clone(), src).unwrap();
        let bytes = old.snapshot();
        let loaded = BlastRange::restore(old.config, &bytes).unwrap();
        assert_eq!(bytes, loaded.snapshot());
        assert_eq!(loaded.foundation_source, src);
        assert!(loaded.units[0].motion.root_grid.is_none());
        assert!(!loaded.same_authored_terrain(&map));
        let at = crate::blast::snapshot_payload_offset(&bytes);
        if fitted {
            assert_eq!(&bytes[at..at+6], b"FND1\x02\x80");
        } else {
            assert_ne!(&bytes[at..at+4], b"FND1");
        }
    }
    let mut fresh = BlastRange::with_layout(shell(), map).unwrap();
    let id = fresh.place_sandbox_unit(RangeUnitKind::TurretT1, true, [480, FLOOR, 470], 0).unwrap();
    assert_eq!(id, 2);
    let bytes = fresh.snapshot();
    let at = crate::blast::snapshot_payload_offset(&bytes);
    assert_eq!(&bytes[at..at+6], b"FND1\x02\xc0");
    let loaded = BlastRange::restore(fresh.config, &bytes).unwrap();
    assert_eq!(loaded.snapshot(), bytes);
    assert!(loaded.units[0].motion.root_grid.is_some());
    assert!(loaded.units[id].motion.root_grid.is_none());
    assert_eq!(loaded.world.material(480, (FLOOR-1) as u32, 470), 1);
    assert_eq!(loaded.foundation_source.first_live, Some(id));
    let mut map = planted(0);
    assert_eq!(Source::decode(Some(0x4001), &map).unwrap().encode(1), Some(0x4001));
    for word in [0x4000, 0x4002, 0xc002, 0xffff] {
        assert!(Source::decode(Some(word), &map).is_none());
    }
    map.root_piles = false;
    assert!(Source::decode(Some(0x4001), &map).is_none());
    map.root_piles = true;
    map.unit_bodies.clear();
    assert!(Source::decode(Some(0x4001), &map).is_none());
    assert!(foundation::recipe(&map, true).2.is_empty());
}
