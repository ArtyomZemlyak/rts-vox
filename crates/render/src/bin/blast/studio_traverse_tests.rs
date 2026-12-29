//! Opt-in CPU broadside test for an actual released Ranger and Scout.
//! Run alone in a fresh process because the model catalog is a OnceLock.
use super::{load, studio_set, unit_names, BlastRange, PathBuf};
use super::super::{config, moving};
use bevy::prelude::Vec3;
use fx::Fx;
use modding::range::RangeLayout;
use render::model::pbr_cut::Surface;
use sim_core::blast::{battle::{Order, Weapon}, RangeUnit};

fn serial(r: &mut BlastRange) {
    r.set_navigation_workers(1);
    r.set_physics_workers(1);
}

fn resume(r: &BlastRange) -> BlastRange {
    let bytes = r.snapshot();
    let mut copy = BlastRange::restore(r.config, &bytes).expect("restore Studio combat");
    serial(&mut copy);
    assert_eq!(copy.state_hash(), r.state_hash());
    for id in 0..2 {
        assert_eq!(copy.battle_muzzles(id), r.battle_muzzles(id));
        assert_eq!(copy.units[id].removed, r.units[id].removed);
        assert_eq!(
            unit_names::picture(&copy, id).unwrap().catalog_index(),
            unit_names::picture(r, id).unwrap().catalog_index(),
        );
    }
    copy
}

fn world(v: [Fx; 3]) -> Vec3 {
    Vec3::from(v.map(|x| x.to_f64_lossy() as f32))
}

fn point(u: &RangeUnit, cell: [usize; 3]) -> [Fx; 3] {
    let p = u.root_frame(cell[1]).world(cell.map(|n| Fx::from_ratio(n as i32 * 2 + 1, 2)));
    [p.x, p.y, p.z]
}

fn hit_cell(u: &RangeUnit, cell: [usize; 3]) {
    assert!(u.body.vol.get(cell[0], cell[1], cell[2]));
    let p = point(u, cell).map(|x| (x.raw() >> 32) as i32);
    let (part, local) = u.hit(p).expect("the authored cell must still have a collision");
    assert_eq!(part, 0);
    assert_eq!(local[1] < usize::from(u.body.turret_y), cell[1] < usize::from(u.body.turret_y));
    // A rotated world sample is the enclosing decimetre cell centre.
    assert!((0..3).all(|i| local[i].abs_diff(cell[i]) <= 1));
}

// Sample the outermost aperture on the real intact VXM2 upper layer.
// A generic mesh bound could accidentally measure a side pod or a sensor.
fn aperture(r: &BlastRange, id: usize) -> Vec3 {
    let u = &r.units[id];
    let pack = unit_names::picture(r, id).expect("custom Studio pack");
    let slot = studio_set::installed()
        .find(|slot| slot.index() == pack.catalog_index())
        .expect("registered Studio pack");
    let (key, split, expected) = if id == 0 {
        ("ranger", 12, Vec3::new(40., 14., 11.))
    } else {
        ("scout", 10, Vec3::new(28., 11., 7.))
    };
    assert_eq!(slot.id, key);
    assert_eq!(u.body.mm, slot.scale * 100);
    assert_eq!(u.body.turret_y, split);
    let expected_weapon = match (slot.id, slot.variant) {
        ("ranger", "default") => Weapon::Blast,
        ("ranger", "energy") => Weapon::Energy,
        ("ranger", "kinetic") | ("scout", "default" | "mast") => Weapon::Kinetic,
        other => panic!("unexpected Studio variant {other:?}"),
    };
    assert_eq!(r.battle_weapon(id), Some(expected_weapon));
    let path = u.weapon_path(0).expect("physical weapon path");
    assert_eq!(path.axis, 0);
    assert_eq!(f32::from(path.max[0]), expected.x);
    assert_eq!(f32::from(path.min[1] + path.max[1]) * 0.5, expected.y);
    assert_eq!(f32::from(path.min[2] + path.max[2]) * 0.5, expected.z);
    assert!(u.barrel_connected(0));

    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut count = 0;
    for (surface, mesh) in pack.pbr_surfaces(
        None, [0.; 3], [1.; 3], |p| p[1] >= split, |_| 0., None,
    ) {
        assert_ne!(surface, Surface::Cut);
        if surface != Surface::Shell(pack.catalog_index()) {
            continue;
        }
        for xyz in mesh.pos {
            let p = Vec3::from(xyz);
            if (p.x - expected.x).abs() < 0.05 && (p - expected).length() < 1.1 {
                count += 1;
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    assert!(count >= 8 && hi.y - lo.y > 0.5 && hi.z - lo.z > 0.5, "{key} missing lip");
    let centre = (lo + hi) * 0.5;
    assert!((centre - expected).length() < 0.08, "{key} aperture {centre:?}");
    centre
}

fn launch(r: &BlastRange, id: usize, tip: Vec3, hull: Vec3) {
    let u = &r.units[id];
    let sign = if id == 0 { 1. } else { -1. };
    let (rotation, offset) = moving::weapon_picture(u);
    let forward = rotation * Vec3::X;
    assert!(forward.z * sign > 0.98 && forward.x.abs() < 0.12, "wrong traverse {forward:?}");
    assert_eq!(u.motion.drive.head, 0, "turret traverse must not rotate the hull");
    assert_eq!(u.root_frame(0), u.pose);
    let now = world(point(u, [5, 5, 8]));
    assert!((now.x - hull.x).abs() < 0.15 && (now.z - hull.z).abs() < 0.15);
    hit_cell(u, [5, 5, 8]);
    hit_cell(u, [tip.x as usize - 2, tip.y as usize, tip.z as usize]);

    let scale = f32::from(u.body.mm) / f32::from(voxel::unit::WORLD_MM);
    let pivot = Vec3::new(f32::from(u.body.vol.nx) / 2., 0., f32::from(u.body.vol.nz) / 2.);
    let visible = moving::pose(u).pos + offset + rotation * ((tip - pivot) * scale);
    let muzzles = r.battle_muzzles(id);
    assert_eq!(muzzles.len(), 1);
    // The shot starts one *physical body cell* forward of the visual lip.
    let muzzle = world(muzzles[0]);
    assert!((visible + forward * scale - muzzle).length() < 0.10 * scale);
    let round = r.battle.rounds.iter().find(|q| q.owner == id).expect("launched round");
    assert_eq!(round.previous, muzzles[0]);
    let direction = world(round.pos) - world(round.previous);
    assert!(direction.z * sign > 0. && direction.x.abs() < direction.z.abs() * 0.12);
    assert_eq!(Some(round.weapon), r.battle_weapon(id));
    eprintln!("TRAVERSE actor={id} tick={} weapon={:?} lip={visible:?} muzzle={muzzle:?}", r.tick, round.weapon);
}

fn scars(r: &BlastRange, id: usize) -> (usize, usize) {
    let u = &r.units[id];
    let pack = unit_names::picture(r, id).expect("damaged hull keeps the released pack");
    let mut shell = 0;
    let mut cut = 0;
    // No synthetic hidden cell. Read the real surviving part of both layers.
    for (surface, mesh) in pack.pbr_surfaces(
        None, [0.; 3], [1.; 3],
        |p| u.body.vol.get(p[0] as usize, p[1] as usize, p[2] as usize),
        |_| 0., None,
    ) {
        if surface == Surface::Cut {
            cut += mesh.idx.len() / 3;
        } else {
            shell += mesh.idx.len() / 3;
        }
    }
    (shell, cut)
}

fn broadside(mut r: BlastRange, shooter: usize) {
    let target = 1 - shooter;
    serial(&mut r);
    let tip = aperture(&r, shooter);
    let hull = world(point(&r.units[shooter], [5, 5, 8]));
    let (shell, cut) = scars(&r, target);
    assert!(shell > 0 && cut == 0);
    r.start_battle().unwrap();
    assert_eq!(r.battle.actors[target].order, Order::Hold);
    assert!(r.battle_order(shooter, Order::Attack(target), None));
    let mut saved_turn = false;
    for _ in 0..200 {
        r.step();
        if r.battle.actors[shooter].fired != 0 {
            break;
        }
        let angle = r.units[shooter].turret_delta.abs();
        if !saved_turn && (fx::angle::FULL / 16..fx::angle::FULL / 5).contains(&angle) {
            r = resume(&r);
            saved_turn = true;
        }
    }
    assert!(saved_turn, "no intermediate traverse before firing");
    assert_eq!(r.battle.actors[shooter].fired, 1);
    launch(&r, shooter, tip, hull);
    assert!(r.battle_order(shooter, Order::Hold, None));
    let mut other = resume(&r);
    let mut impact = None;
    for _ in 0..150 {
        r.step();
        if impact.is_none() {
            if let Some(first) = r.battle.impacts.first() {
                // The continuation is still at the previous completed tick.
                // This identifies an actual target cell before the round clears it.
                let (part, xyz) = other.units[target].hit(first.at)
                    .expect("first impact must be on the stationary target");
                assert_eq!(part, 0);
                impact = Some((r.tick, first.at, xyz));
            }
        }
        other.step();
        assert!(r.matter.economy.ledger.balanced() && other.matter.economy.ledger.balanced());
        assert_eq!(r.units[target].removed, other.units[target].removed);
        if impact.is_some_and(|(t, _, _)| r.tick >= t + 6) && !r.units[target].removed.is_empty() {
            break;
        }
    }
    let (tick, at, xyz) = impact.expect("no target impact");
    assert_eq!(r.state_hash(), other.state_hash());
    assert_eq!(r.battle.actors[shooter].fired, 1);
    assert_eq!(r.battle.actors[target].fired, 0);
    assert!(!r.units[target].removed.is_empty());
    let (shell, cut) = scars(&r, target);
    assert!(shell > 0 && cut > 0, "no local VXM2 breach after a physical hit");
    let mut restored = resume(&r);
    assert_eq!(scars(&restored, target), (shell, cut));
    for _ in 0..4 {
        r.step();
        restored.step();
    }
    assert_eq!(r.state_hash(), restored.state_hash());
    eprintln!("TRAVERSE hit={tick} world={at:?} target={target} cell={xyz:?} removed={} shell={shell} cut={cut}",
        r.units[target].removed.len());
}

#[test]
#[ignore = "requires a generated Ranger/Scout pair and the matching Studio test scene"]
fn studio_pair_traverses_fires_hits_and_restores() {
    let root = PathBuf::from(std::env::var_os("RTS_VOX_STUDIO_TEST_MODELS").unwrap());
    let scene = std::env::var_os("RTS_VOX_STUDIO_TEST_LAYOUT").unwrap();
    let text = std::fs::read_to_string(scene).unwrap();
    let mut map = RangeLayout::from_ron(&text).unwrap();
    assert!(map.battle && map.idle_enemies && map.endless_battle);
    assert_eq!(map.units.len(), 2);
    assert!(map.units[0].allied && !map.units[1].allied);
    assert_eq!(map.units[0].at, [256, 80, 112]);
    assert_eq!(map.units[1].at, [256, 80, 400]);
    assert_eq!(map.unit_yaws, [0, 0]);
    let sim = BlastRange::with_layout(config(false, false), map.clone()).unwrap();
    load(&sim, &root).expect("load the real matching VXM2 pair before lookup");
    broadside(sim, 0);

    // Start a fresh reverse-direction engagement. The two template indices,
    // coordinates and explicit hull yaws remain identical to the exported RON.
    map.units[0].allied = false;
    map.units[1].allied = true;
    broadside(BlastRange::with_layout(config(false, false), map).unwrap(), 1);
}
