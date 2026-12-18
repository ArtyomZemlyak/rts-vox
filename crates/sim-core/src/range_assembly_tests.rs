use super::*;
use crate::blast::{BlastRange, SnapshotLimits};
use modding::{explosion::ExplosionConfig, range::RangeLayout};
use std::collections::BTreeSet;

fn field(kind: RangeUnitKind, linked: bool) -> BlastRange {
    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut l = RangeLayout::from_ron(include_str!(
        "../../../data/asset-studio/fleet/meridian/scene.ron"
    ))
    .unwrap();
    l.clear_unit_bodies();
    l.units[0].kind = kind;
    l.units[0].at = [256, 80, 256];
    l.linked_parts = linked;
    let mut r = BlastRange::with_layout(c, l).unwrap();
    r.control();
    r
}

fn restored(r: &BlastRange) -> BlastRange {
    let b =
        BlastRange::restore_with_limits(r.config.clone(), &r.snapshot(), SnapshotLimits::DEFAULT)
            .unwrap();
    assert_eq!(b.state_hash(), r.state_hash());
    b
}

fn cut(r: &mut BlastRange, frame: usize, cells: &[Cell]) {
    let u = &mut r.units[0];
    let (a, b) = (u.removed.len(), u.seg_removed.len());
    for c in cells.iter().copied().collect::<BTreeSet<Cell>>() {
        let [x, y, z] = c.map(usize::from);
        if frame == 0 {
            assert!(u.body.remove(x, y, z));
            u.removed.push(c);
        } else {
            assert!(u.body.segments[frame - 1].body.remove(x, y, z));
            u.seg_removed.push(((frame - 1) as u8, c));
        }
        u.revision += 1;
        u.geom_rev += 1;
    }
    r.matter.annihilate_removed(0, u, a, b);
    u.refresh_damage(0);
    assert!(r.matter.economy.ledger.balanced());
}

fn outside(b: &UnitBody, member: &str, other: &str) -> Vec<Cell> {
    let j = b.joints.as_ref().unwrap();
    let name = |p| &j.names()[usize::from(j.owner(p))];
    j.pins()
        .iter()
        .filter_map(|&(p, axis)| {
            let mut q = p;
            q[usize::from(axis)] += 1;
            if name(p) == member && name(q) == other {
                Some(q)
            } else if name(q) == member && name(p) == other {
                Some(p)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn registered_assemblies_match_their_pristine_local_grids_and_share_maps_only() {
    let mut n = 0;
    for k in RangeUnitKind::ALL {
        let g = modding::assembly::stock(k)
            .unwrap_or_else(|| panic!("missing stock assembly for {k:?}"));
        let mut a = RangeUnit::of_kind(k, [128, 80, 128]);
        let mut b = RangeUnit::of_kind(k, [128, 80, 128]);
        assert!(a.body.joints.is_none());
        let before = a.body.solid_count();
        a.link_stock();
        b.link_stock();
        let mut changed = a.body.clone();
        let mut bad = g.clone();
        bad.grids[0].shape ^= 1;
        assert!(imported(&mut changed, &bad).is_err());
        assert_eq!(before, a.body.solid_count());
        assert!(Arc::ptr_eq(
            a.body.joints.as_ref().unwrap(),
            b.body.joints.as_ref().unwrap()
        ));
        assert_eq!(
            a.body.joints.as_ref().unwrap().weak_seams(&a.body.vol),
            0,
            "{k:?}"
        );
        assert_eq!(a.body.status(&mut CoreBufs::new()).detached, 0, "{k:?}");
        for (i, s) in a.body.segments.iter().enumerate() {
            if let Some(j) = s.body.joints.as_ref() {
                assert_eq!(j.weak_seams(&s.body.vol), 0, "{k:?} {i}");
                assert_eq!(a.segment_loose_mask(i).solid_count(), 0, "{k:?} {i}");
            }
        }
        n += 1;
    }
    assert_eq!(n, RangeUnitKind::ALL.len());
    assert_eq!(n, RangeUnitKind::COUNT);
}

#[test]
fn tracked_bogie_leaves_with_tread_and_fairing_as_one_piece_even_if_the_skin_still_touches() {
    let mut r = field(RangeUnitKind::Fumarole, true);
    let mut legacy = field(RangeUnitKind::Fumarole, false);
    let min_live = retention_min(RangeUnitKind::Fumarole, 0, "fore", "fore.L.bogie");
    let b = &r.units[0].body;
    let pairs = seam_pins(b, "fore", "fore.L.bogie");
    let links = outside(b, "fore.L.bogie", "fore");
    assert_eq!(links.len(), pairs.len());
    assert!(pairs.len() > min_live);
    let mut by_parent = std::collections::BTreeMap::<Cell, usize>::new();
    for &(p, _) in &pairs {
        *by_parent.entry(p).or_default() += 1;
    }
    let (cut_hold, cut_rest) = if by_parent.len() == pairs.len() {
        let keep_from = links.len() - min_live;
        (links[..keep_from].to_vec(), links[keep_from..].to_vec())
    } else {
        let mut ranked: Vec<(Cell, usize)> = by_parent.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut drop_need = pairs.len() - min_live;
        let mut hold = Vec::new();
        let mut rest = Vec::new();
        for (p, count) in ranked {
            if count <= drop_need {
                drop_need -= count;
                hold.push(p);
            } else {
                rest.push(p);
            }
        }
        assert_eq!(drop_need, 0);
        (hold, rest)
    };
    let v = &b.vol;
    let j = b.joints.clone().unwrap();
    let mut want = BTreeSet::new();
    for x in 0..v.nx {
        for y in 0..v.ny {
            for z in 0..v.nz {
                let p = [x, y, z];
                if v.get(x as usize, y as usize, z as usize)
                    && j.names()[usize::from(j.owner(p))].starts_with("fore.L.")
                {
                    want.insert(p);
                }
            }
        }
    }
    assert!(want.len() > 700);
    cut(&mut legacy, 0, &links);
    assert!(legacy.units[0].status.detached < 10);
    cut(&mut r, 0, &cut_hold);
    assert_eq!(live_pins(&r.units[0].body, &pairs), min_live);
    assert!(r.units[0].status.alive && r.units[0].status.detached < 10);
    cut(&mut r, 0, &cut_rest);
    assert_eq!(live_pins(&r.units[0].body, &pairs), 0);
    assert!(r.units[0].status.alive && r.units[0].status.detached >= want.len() as u32);
    let sink = r.matter.economy.ledger.sunk_total();
    let cap = r.matter.tuning.max_flying;
    r.matter.tuning.max_flying = 0;
    let u = &mut r.units[0];
    u.section.as_mut().unwrap().advance(&u.body, &mut 100);
    r = restored(&r);
    r.matter.step_sections(&mut r.units);
    assert!(r.matter.debris.fragments.is_empty());
    assert!(r.units[0].section.is_some());
    r = restored(&r);
    r.matter.tuning.max_flying = cap;
    let mut other = restored(&r);
    for _ in 0..12 {
        r.step();
        other.step();
        assert_eq!(r.state_hash(), other.state_hash());
    }
    let piece = r
        .matter
        .debris
        .fragments
        .iter()
        .find(|f| f.count as usize == want.len())
        .unwrap();
    let got = piece.chunk.as_ref().unwrap();
    assert!(got.uses_cell_contacts() && got.segment.is_none());
    assert_eq!(got.cells.iter().copied().collect::<BTreeSet<_>>(), want);
    for p in &got.cells {
        let [x, y, z] = p.map(usize::from);
        assert!(!r.units[0].body.vol.get(x, y, z));
    }
    assert!(r.units[0].status.alive);
    assert_eq!(r.matter.economy.ledger.sunk_total(), sink);
    assert!(r.matter.economy.ledger.balanced());
    restored(&r);
}

#[test]
fn an_outer_panel_is_not_the_entire_track() {
    let mut r = field(RangeUnitKind::Fumarole, true);
    let b = &r.units[0].body.segments[0].body;
    let seam = outside(b, "aft.R.fairing", "aft.R.bogie");
    assert!(!seam.is_empty());
    cut(&mut r, 1, &seam);
    assert!(!r.units[0].seg_gone[0]);
    r = restored(&r);
    for _ in 0..8 {
        r.step();
    }
    let f = &r
        .matter
        .debris
        .fragments
        .iter()
        .max_by_key(|f| f.count)
        .unwrap();
    let c = f.chunk.as_ref().unwrap();
    assert_eq!(c.segment, Some(0));
    let j = r.units[0].body.segments[0].body.joints.as_ref().unwrap();
    assert!(
        f.count > 100
            && c.cells
                .iter()
                .all(|&p| j.names()[j.owner(p) as usize] == "aft.R.fairing")
    );
    assert!(r.units[0].status.alive);
    restored(&r);
}

#[test]
fn a_knee_socket_loses_its_shin_and_foot_but_not_its_supported_thigh() {
    let mut r = field(RangeUnitKind::Iris, true);
    let b = &r.units[0].body.segments[1].body;
    let pins = b
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|(p, _)| *p)
        .collect::<Vec<_>>();
    cut(&mut r, 1, &pins);
    assert_eq!(&r.units[0].seg_gone[..4], &[false, true, true, false]);
    assert!(r.units[0].motion.legs_lost[0]);
    r = restored(&r);
    for _ in 0..8 {
        r.step();
    }
    assert!(r.units[0].body.segments[0].body.solid_count() > 0);
    for i in [1, 2] {
        assert_eq!(r.units[0].body.segments[i].body.solid_count(), 0);
        assert!(r
            .matter
            .debris
            .fragments
            .iter()
            .any(|f| f.chunk.as_ref().is_some_and(|c| c.segment == Some(i as u8))));
    }
    restored(&r);
}

#[test]
fn socketed_decorative_leg_caps_keep_support_until_a_load_bearing_joint_fails() {
    let mut r = field(RangeUnitKind::Strider, true);
    let leg0 = r.units[0].body.legs[0];
    let thigh0 = usize::from(leg0.thigh);
    let shin0 = usize::from(leg0.shin);
    let kb0 = usize::from(leg0.knee_ball.unwrap());
    let ab0 = usize::from(leg0.ankle_ball.unwrap());
    let foot0 = usize::from(leg0.foot.unwrap());

    let kb0_child: Vec<Cell> = r.units[0].body.segments[kb0]
        .body
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|&(_, q)| q)
        .collect();
    cut(&mut r, kb0 + 1, &kb0_child);
    assert!(r.units[0].seg_gone[kb0]);
    assert!(!r.units[0].seg_gone[thigh0]);
    assert!(!r.units[0].seg_gone[shin0]);
    assert!(!r.units[0].seg_gone[ab0]);
    assert!(!r.units[0].seg_gone[foot0]);
    assert!(!r.units[0].leg_gone(&leg0));
    assert!(!r.units[0].motion.legs_lost[0]);

    r = restored(&r);
    assert!(r.units[0].seg_gone[kb0]);
    assert!(!r.units[0].leg_gone(&leg0));
    assert!(!r.units[0].motion.legs_lost[0]);

    let shin0_on_thigh: Vec<Cell> = r.units[0].body.segments[shin0]
        .body
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|&(p, _)| p)
        .collect();
    cut(&mut r, thigh0 + 1, &shin0_on_thigh);
    assert!(!r.units[0].seg_gone[thigh0]);
    assert!(r.units[0].seg_gone[shin0]);
    assert!(r.units[0].seg_gone[ab0]);
    assert!(r.units[0].seg_gone[foot0]);
    assert!(r.units[0].leg_gone(&leg0));
    assert!(r.units[0].motion.legs_lost[0]);

    r = restored(&r);
    assert!(r.units[0].leg_gone(&leg0));
    assert!(r.units[0].motion.legs_lost[0]);

    let leg1 = r.units[0].body.legs[1];
    let thigh1 = usize::from(leg1.thigh);
    let shin1 = usize::from(leg1.shin);
    let ab1 = usize::from(leg1.ankle_ball.unwrap());
    let foot1 = usize::from(leg1.foot.unwrap());

    let ab1_child: Vec<Cell> = r.units[0].body.segments[ab1]
        .body
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|&(_, q)| q)
        .collect();
    cut(&mut r, ab1 + 1, &ab1_child);
    assert!(r.units[0].seg_gone[ab1]);
    assert!(!r.units[0].seg_gone[thigh1]);
    assert!(!r.units[0].seg_gone[shin1]);
    assert!(!r.units[0].seg_gone[foot1]);
    assert!(!r.units[0].leg_gone(&leg1));
    assert!(!r.units[0].motion.legs_lost[1]);

    r = restored(&r);
    assert!(r.units[0].seg_gone[ab1]);
    assert!(!r.units[0].leg_gone(&leg1));
    assert!(!r.units[0].motion.legs_lost[1]);

    let foot1_child: Vec<Cell> = r.units[0].body.segments[foot1]
        .body
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|&(_, q)| q)
        .collect();
    cut(&mut r, foot1 + 1, &foot1_child);
    assert!(!r.units[0].seg_gone[thigh1]);
    assert!(!r.units[0].seg_gone[shin1]);
    assert!(r.units[0].seg_gone[foot1]);
    assert!(r.units[0].leg_gone(&leg1));
    assert!(r.units[0].motion.legs_lost[1]);

    r = restored(&r);
    assert!(r.units[0].leg_gone(&leg1));
    assert!(r.units[0].motion.legs_lost[1]);

    let mut legacy = field(RangeUnitKind::Strider, false);
    let legacy_leg = legacy.units[0].body.legs[0];
    let legacy_kb = usize::from(legacy_leg.knee_ball.unwrap());
    legacy.units[0].shed(legacy_kb);
    legacy.units[0].refresh_damage(0);
    assert!(legacy.units[0].seg_gone[usize::from(legacy_leg.thigh)]);
    assert!(legacy.units[0].seg_gone[usize::from(legacy_leg.shin)]);
    assert!(legacy.units[0].seg_gone[legacy_kb]);
    assert!(legacy.units[0].seg_gone[usize::from(legacy_leg.ankle_ball.unwrap())]);
    assert!(legacy.units[0].seg_gone[usize::from(legacy_leg.foot.unwrap())]);
    assert!(legacy.units[0].leg_gone(&legacy_leg));
    assert!(legacy.units[0].motion.legs_lost[0]);
    restored(&legacy);
}

#[test]
fn a_wheel_hub_can_lose_its_rim_without_removing_the_whole_hub() {
    let mut r = field(RangeUnitKind::Meridian, true);
    let seat = &r.units[0].body.segments[0].body;
    let cutout = outside(seat, "aft.L.rim", "aft.L.hub");
    assert!(cutout.len() > 1);
    cut(&mut r, 1, &cutout);
    r = restored(&r);
    for _ in 0..6 {
        r.step();
    }
    assert!(!r.units[0].seg_gone[0]);
    let centre = &r.units[0].body.segments[0].body;
    assert!((1..=82).contains(&centre.solid_count()));
    let chunk = r
        .matter
        .debris
        .fragments
        .iter()
        .max_by_key(|f| f.count)
        .unwrap()
        .chunk
        .as_ref()
        .unwrap();
    assert_eq!(chunk.segment, Some(0));
    assert!(chunk.cells.len() > 300);
    restored(&r);
}

#[test]
fn a_building_roof_needs_only_one_of_its_two_load_paths() {
    let mut r = field(RangeUnitKind::KilFactoryT1, true);
    let joints = r.units[0].body.joints.clone().unwrap();
    let left = outside(&r.units[0].body, "roof", "L.wall");
    let right = outside(&r.units[0].body, "roof", "R.wall");
    assert!(!left.is_empty() && !right.is_empty());
    cut(&mut r, 0, &left);
    assert!(r.units[0].status.detached < 100);
    cut(&mut r, 0, &right);
    assert!(r.units[0].status.alive && r.units[0].status.detached == 5444);
    r = restored(&r);
    for _ in 0..64 {
        r.matter.step_sections(&mut r.units);
        if r.units[0].section.is_none() {
            break;
        }
    }
    assert!(r.matter.debris.fragments.iter().any(|f| f.count == 5444
        && f.chunk
            .as_ref()
            .unwrap()
            .cells
            .iter()
            .all(|p| joints.names()[usize::from(joints.owner(*p))] == "roof")));
    assert_eq!(r.units[0].status.detached, 0);
    assert!(r.matter.economy.ledger.balanced());
    let roof = |r: &BlastRange| {
        r.matter
            .debris
            .fragments
            .iter()
            .find(|f| f.count == 5444)
            .unwrap()
            .position
            .y
    };
    let height = roof(&r);
    for _ in 0..28 {
        r.step();
    }
    assert!(
        height.sub(roof(&r)) > fx::Fx::from_int(32),
        "unsupported roof hung in empty air"
    );
    restored(&r);
}

#[test]
fn an_actual_explosion_keeps_its_work_across_deferred_extraction_and_replay() {
    let mut r = field(RangeUnitKind::Tank, true);
    for _ in 0..31 {
        r.step();
    }
    assert!(r.scenario_charge([255, 87, 256], 8400));
    let mut saw_pending = false;
    let mut copy = restored(&r);
    let initial = r.units[0].body.solid_count() as usize
        + r.units[0]
            .body
            .segments
            .iter()
            .map(|s| s.body.solid_count() as usize)
            .sum::<usize>();
    for i in 0..24 {
        r.step();
        copy.step();
        if i < 9 || i == 23 {
            let bytes = r.snapshot();
            assert_eq!(r.state_hash(), copy.state_hash());
            if bytes[8..12] == 95u32.to_le_bytes() {
                saw_pending = true;
                let mut bad = bytes.clone();
                bad[16..20].fill(255);
                assert!(
                    BlastRange::restore_with_limits(r.config, &bad, SnapshotLimits::DEFAULT)
                        .is_err()
                );
                bad = bytes.clone();
                bad[44..52].fill(255);
                assert!(
                    BlastRange::restore_with_limits(r.config, &bad, SnapshotLimits::DEFAULT)
                        .is_err()
                );
                copy = restored(&r);
            }
        }
        let u = &r.units[0];
        let live = u.body.solid_count() as usize
            + u.body
                .segments
                .iter()
                .map(|s| s.body.solid_count() as usize)
                .sum::<usize>();
        assert_eq!(live + u.removed.len() + u.seg_removed.len(), initial);
        assert!(r.matter.economy.ledger.balanced());
        assert!(r.matter.debris.body_motion_mj <= r.matter.spent_mj);
    }
    assert!(saw_pending);
    assert_ne!(r.snapshot()[8..12], 95u32.to_le_bytes());
    assert!(!r.units[0].status.alive);
    assert!(
        r.matter
            .debris
            .fragments
            .iter()
            .filter(|f| f.count >= 1000)
            .count()
            >= 3
    );
    assert_eq!(r.state_hash(), copy.state_hash());
    restored(&r);
}

#[test]
fn intact_support_does_not_depend_on_the_visual_mesh_or_the_presence_of_a_skin() {
    let b = RangeUnit::of_kind(RangeUnitKind::Iris, [200, 80, 200]);
    let g = modding::assembly::stock(RangeUnitKind::Iris).unwrap();
    let mut bad = g.clone();
    bad.grids.retain(|a| a.frame != 1);
    assert!(compile(&b.body, &bad).is_err());
    let mut bad = g.clone();
    bad.grids.iter_mut().find(|a| a.frame == 2).unwrap().sockets[0].1 = [255; 3];
    assert!(compile(&b.body, &bad).is_err());
    let mut bad = g.clone();
    bad.grids.iter_mut().find(|a| a.frame == 1).unwrap().sockets[0].0 = [255; 3];
    assert!(compile(&b.body, &bad).is_err());
}

#[test]
fn uniform_chunks_honour_depressions_interpolation_and_buried_edits() {
    use crate::blast::RangeTerrain;
    use voxel::Generator;
    let mut l = RangeLayout::from_ron(include_str!(
        "../../../data/asset-studio/fleet/meridian/scene.ron"
    ))
    .unwrap();
    let lo = [256, 32, 256];
    let hi = [288, 64, 288];
    let plain = RangeTerrain::new(false, Some(l.clone()));
    assert_eq!(plain.uniform_box(lo, hi), None);
    assert_eq!(plain.uniform_chunk(lo, hi), Some(l.subsoil_material));
    let f = l.heightfield.as_mut().unwrap();
    f.interpolated = true;
    f.heights[8 * 16 + 7] = 24;
    let valley = RangeTerrain::new(false, Some(l.clone()));
    assert_eq!(valley.uniform_chunk(lo, hi), None);
    l.blocks.push(modding::range::RangeBlock {
        min: [330, 49, 330],
        max: [331, 50, 331],
        material: 3,
    });
    let gen = RangeTerrain::new(false, Some(l));
    assert_eq!(gen.uniform_chunk([320, 32, 320], [352, 64, 352]), None);
    let mut checked = 0;
    for z in (192..384).step_by(32) {
        for x in (192..384).step_by(32) {
            for y in [0, 32, 64] {
                if let Some(m) = gen.uniform_chunk([x, y, z], [x + 32, y + 32, z + 32]) {
                    checked += 1;
                    for k in z..z + 32 {
                        for i in x..x + 32 {
                            let mut col = [0; 32];
                            gen.column(i, k, y, &mut col);
                            assert_eq!(col, [m; 32]);
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 30);
}

#[test]
fn paid_repair_can_grow_through_bearings_but_not_across_an_unfastened_seam() {
    for (frame, key) in [(0, "fore.L."), (1, "aft.R.")] {
        let mut r = field(RangeUnitKind::Fumarole, true);
        let source = r.matter.economy.ledger.create(
            crate::matter::Kind::Depot,
            1_000_000_000,
            1_000_000_000,
        );
        let initial = r.matter.economy.ledger.held(source);
        let unit = &r.units[0];
        let b = local(&unit.body, frame).unwrap();
        let qty = b.solid_count();
        let pins = outside(b, &format!("{key}fairing"), &format!("{key}bogie"))
            .into_iter()
            .collect::<BTreeSet<_>>();
        let links = pins.iter().copied().collect::<Vec<_>>();
        let price = r.matter.body_quantum(0, frame);
        cut(&mut r, frame, &links);
        assert_eq!(r.repair_from_source(0, source, initial, None), 0);
        for _ in 0..12 {
            r.matter.step_unit_sections(&mut r.units);
        }
        let count = |r: &BlastRange| local(&r.units[0].body, frame).unwrap().solid_count();
        let lost = qty - count(&r);
        assert!(lost > 100 && lost < 512);
        // All the pins were cut from the bearing side. The first paid pass
        // has to repair them before any detached panel cell can be printed.
        assert_eq!(
            r.repair_from_source(0, source, initial, None),
            links.len() as u64 * price
        );
        assert_eq!(count(&r), qty - lost + links.len() as u32);
        for _ in 0..50 {
            if count(&r) == qty {
                break;
            }
            assert!(r.repair_from_source(0, source, initial, None) > 0);
        }
        assert_eq!(count(&r), qty);
        assert_eq!(
            initial - r.matter.economy.ledger.held(source),
            u64::from(lost) * price
        );
        assert!(r.matter.economy.ledger.balanced());
        assert_eq!(r.units[0].status.detached, 0);
    }
}

#[test]
fn assembly_drive_validation_rejects_unknown_duplicate_and_excess_gears() {
    let base = modding::assembly::stock(RangeUnitKind::Fumarole)
        .unwrap()
        .clone();
    assert!(base.valid());
    let mut bad = base.clone();
    bad.grids[0].drive = vec!["missing".into()];
    assert!(!bad.valid());
    let mut bad = base.clone();
    bad.grids[0].drive = vec!["aft.L.tread".into()];
    assert!(!bad.valid());
    let mut bad = base.clone();
    bad.grids[0].drive = vec!["fore.L.tread".into(), "fore.L.tread".into()];
    assert!(!bad.valid());
    let mut many = base.clone();
    many.grids[0].drive = std::iter::once(many.grids[0].base.clone())
        .chain(many.grids[0].parts.iter().take(4).map(|p| p.0.clone()))
        .collect();
    many.grids[1].drive = std::iter::once(many.grids[1].base.clone())
        .chain(many.grids[1].parts.iter().take(3).map(|p| p.0.clone()))
        .collect();
    assert!(!many.valid());
    many.grids[0].drive.pop();
    assert!(many.valid());
    assert!(modding::assembly::stock(RangeUnitKind::Tank)
        .unwrap()
        .grids
        .iter()
        .all(|g| g.drive.is_empty()));
}

fn repair_from_depot(r: &mut BlastRange) -> (u64, u64) {
    let source = r.matter.economy.ledger.create(
        crate::matter::Kind::Depot,
        1_000_000_000,
        1_000_000_000,
    );
    let budget = r.matter.economy.ledger.held(source);
    let mut paid = 0u64;
    let mut idle = 0usize;
    for _ in 0..1024 {
        let u = &r.units[0];
        let pending_root = u.removed.len();
        let pending_seg = u
            .seg_removed
            .iter()
            .filter(|(s, _)| !u.seg_gone[usize::from(*s)])
            .count();
        if pending_root == 0 && pending_seg == 0 {
            break;
        }
        let step = r.repair_from_source(0, source, budget, None);
        paid += step;
        if step == 0 {
            idle += 1;
            let wrap = r.units[0]
                .removed
                .len()
                .max(r.units[0].seg_removed.len())
                .div_ceil(512);
            if idle > wrap {
                break;
            }
        } else {
            idle = 0;
        }
        r.tick += 1;
    }
    (paid, budget - r.matter.economy.ledger.held(source))
}

#[test]
fn losing_two_wheels_on_linked_meridian_stops_drive_and_survives_save_load() {
    let mut r = field(RangeUnitKind::Meridian, true);
    let mut legacy = field(RangeUnitKind::Meridian, false);
    assert_eq!(r.units[0].integrity.gear_count, 4);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
    assert_eq!(legacy.units[0].integrity.gear_count, 0);
    assert_eq!(legacy.units[0].integrity.drive, fx::Fx::ONE);

    let rim_cut = outside(&r.units[0].body.segments[0].body, "aft.L.rim", "aft.L.hub");
    cut(&mut r, 1, &rim_cut);
    cut(&mut legacy, 1, &rim_cut);
    assert_eq!(r.units[0].integrity.gears[0], fx::Fx::ZERO);
    assert!(r.units[0].integrity.drive > fx::Fx::ZERO && r.units[0].integrity.drive < fx::Fx::ONE);
    r = restored(&r);

    let hub_mount: Vec<Cell> = r.units[0].body.segments[1]
        .body
        .joints
        .as_ref()
        .unwrap()
        .mount()
        .iter()
        .map(|&(p, _)| p)
        .collect();
    cut(&mut r, 0, &hub_mount);
    cut(&mut legacy, 0, &hub_mount);
    assert!(r.units[0].status.alive && r.units[0].seg_gone[1]);
    assert_eq!(r.units[0].integrity.gears[1], fx::Fx::ZERO);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ZERO);
    assert_eq!(legacy.units[0].integrity.drive, fx::Fx::ONE);
    r = restored(&r);
    for _ in 0..8 {
        r.step();
    }
    for _ in 0..64 {
        r.matter.step_unit_sections(&mut r.units);
        if r.units[0].section.is_none() && r.units[0].seg_sections.iter().all(Option::is_none) {
            break;
        }
    }
    assert!(r.units[0].status.alive);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ZERO);
    r = restored(&r);

    let lost_root = r.units[0].removed.len();
    let lost_seg0 = r.units[0]
        .seg_removed
        .iter()
        .filter(|(s, _)| *s == 0)
        .count();
    let expected = lost_root as u64 * r.matter.body_quantum(0, 0)
        + lost_seg0 as u64 * r.matter.body_quantum(0, 1);
    let (paid, spent) = repair_from_depot(&mut r);
    assert_eq!(paid, expected);
    assert_eq!(spent, expected);
    assert!(r.units[0].removed.is_empty());
    assert!(r.units[0]
        .seg_removed
        .iter()
        .all(|(s, _)| r.units[0].seg_gone[usize::from(*s)]));
    assert!(r.units[0].seg_gone[1]);
    assert_eq!(r.units[0].body.segments[1].body.solid_count(), 0);
    assert_eq!(r.units[0].integrity.gears[0], fx::Fx::ONE);
    assert_eq!(r.units[0].integrity.gears[1], fx::Fx::ZERO);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::from_ratio(3, 4));
    assert!(r.matter.economy.ledger.balanced());
    restored(&r);
}

#[test]
fn fumarole_fairing_loss_keeps_drive_while_losing_two_treads_stops_and_repairs() {
    let mut r = field(RangeUnitKind::Fumarole, true);
    assert_eq!(r.units[0].integrity.gear_count, 4);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);

    let fore_fairing = outside(&r.units[0].body, "fore.L.fairing", "fore.L.bogie");
    let aft_fairing = outside(
        &r.units[0].body.segments[0].body,
        "aft.R.fairing",
        "aft.R.bogie",
    );
    cut(&mut r, 0, &fore_fairing);
    cut(&mut r, 1, &aft_fairing);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
    r = restored(&r);
    for _ in 0..10 {
        r.step();
    }
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
    r = restored(&r);

    let fore_bogie = outside(&r.units[0].body, "fore.L.bogie", "fore");
    cut(&mut r, 0, &fore_bogie);
    assert_eq!(r.units[0].integrity.gears[0], fx::Fx::ZERO);
    assert!(r.units[0].integrity.drive > fx::Fx::ZERO && r.units[0].integrity.drive < fx::Fx::ONE);
    let aft_tread = outside(
        &r.units[0].body.segments[0].body,
        "aft.R.tread",
        "aft.R.bogie",
    );
    cut(&mut r, 1, &aft_tread);
    assert_eq!(r.units[0].integrity.gears[3], fx::Fx::ZERO);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ZERO);
    r = restored(&r);

    for _ in 0..64 {
        r.matter.step_unit_sections(&mut r.units);
        if r.units[0].section.is_none() && r.units[0].seg_sections.iter().all(Option::is_none) {
            break;
        }
    }
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ZERO);
    r = restored(&r);

    let lost_root = r.units[0].removed.len();
    let lost_seg = r.units[0].seg_removed.len();
    assert!(lost_root > 512);
    let expected = lost_root as u64 * r.matter.body_quantum(0, 0)
        + lost_seg as u64 * r.matter.body_quantum(0, 1);
    let (paid, spent) = repair_from_depot(&mut r);
    assert!(
        r.units[0].removed.is_empty() && r.units[0].seg_removed.is_empty(),
        "unrepaired cells left: root={} seg={} detached={}",
        r.units[0].removed.len(),
        r.units[0].seg_removed.len(),
        r.units[0].status.detached,
    );
    assert_eq!(paid, expected);
    assert_eq!(spent, expected);
    assert_eq!(r.units[0].status.detached, 0);
    assert_eq!(r.units[0].integrity.gears[..4], [fx::Fx::ONE; 4]);
    assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
    assert!(r.matter.economy.ledger.balanced());
    restored(&r);
}

fn retention_min(kind: RangeUnitKind, frame: usize, parent: &str, child: &str) -> usize {
    let spec = modding::assembly::stock(kind)
        .unwrap_or_else(|| panic!("missing stock assembly for {kind:?}"));
    let grid = spec
        .grids
        .iter()
        .find(|g| usize::from(g.frame) == frame)
        .unwrap_or_else(|| panic!("missing grid frame {frame} for {kind:?}"));
    let (_, _, min_live) = grid
        .retention
        .iter()
        .find(|(p, c, _)| p == parent && c == child)
        .unwrap_or_else(|| {
            panic!("missing retention rule {parent}->{child} on {kind:?} frame {frame}")
        });
    assert!(
        *min_live >= 2,
        "retention rule {parent}->{child} on {kind:?} frame {frame} must be >= 2"
    );
    usize::from(*min_live)
}

fn seam_pins(b: &UnitBody, parent: &str, child: &str) -> Vec<(Cell, Cell)> {
    let j = b.joints.as_ref().unwrap();
    let name = |p| j.names()[usize::from(j.owner(p))].as_str();
    j.pins()
        .iter()
        .filter_map(|&(p, axis)| {
            let mut q = p;
            q[usize::from(axis)] += 1;
            if name(p) == parent && name(q) == child {
                Some((p, q))
            } else if name(q) == parent && name(p) == child {
                Some((q, p))
            } else {
                None
            }
        })
        .collect()
}

fn live_pins(b: &UnitBody, pairs: &[(Cell, Cell)]) -> usize {
    pairs
        .iter()
        .filter(|&&(p, c)| {
            b.vol
                .get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2]))
                && b.vol
                    .get(usize::from(c[0]), usize::from(c[1]), usize::from(c[2]))
        })
        .count()
}

fn member_cells(b: &UnitBody, member: &str) -> BTreeSet<Cell> {
    let v = &b.vol;
    let j = b.joints.as_ref().unwrap();
    let mut out = BTreeSet::new();
    for x in 0..v.nx {
        for y in 0..v.ny {
            for z in 0..v.nz {
                let p = [x, y, z];
                if v.get(usize::from(x), usize::from(y), usize::from(z))
                    && j.names()[usize::from(j.owner(p))] == member
                {
                    out.insert(p);
                }
            }
        }
    }
    out
}

fn any_occupied(b: &UnitBody, cells: &[Cell]) -> bool {
    cells.iter().any(|&p| {
        b.vol
            .get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2]))
    })
}

fn has_non_pin_neighbor(
    b: &UnitBody,
    cell: Cell,
    member_all: &BTreeSet<Cell>,
    pin_cells: &BTreeSet<Cell>,
) -> bool {
    let dims = [b.vol.nx, b.vol.ny, b.vol.nz];
    for axis in 0..3 {
        if cell[axis] > 0 {
            let mut n = cell;
            n[axis] -= 1;
            if member_all.contains(&n) && !pin_cells.contains(&n) {
                return true;
            }
        }
        if usize::from(cell[axis]) + 1 < usize::from(dims[axis]) {
            let mut n = cell;
            n[axis] += 1;
            if member_all.contains(&n) && !pin_cells.contains(&n) {
                return true;
            }
        }
    }
    false
}

fn frame_detached(r: &BlastRange, frame: usize) -> usize {
    if frame == 0 {
        r.units[0].status.detached as usize
    } else {
        r.units[0].segment_loose_mask(frame - 1).solid_count() as usize
    }
}

fn frame_pending(r: &BlastRange, frame: usize) -> bool {
    if frame == 0 {
        r.units[0].section.is_some()
    } else {
        r.units[0].seg_sections[frame - 1].is_some()
    }
}

fn frame_removed_len(r: &BlastRange, frame: usize) -> usize {
    if frame == 0 {
        r.units[0].removed.len()
    } else {
        r.units[0]
            .seg_removed
            .iter()
            .filter(|(s, _)| usize::from(*s) == frame - 1)
            .count()
    }
}

fn drain_sections(r: &mut BlastRange) {
    for _ in 0..128 {
        r.matter.step_unit_sections(&mut r.units);
        let u = &r.units[0];
        if u.section.is_none() && u.seg_sections.iter().all(Option::is_none) {
            break;
        }
    }
    let u = &r.units[0];
    assert!(u.section.is_none() && u.seg_sections.iter().all(Option::is_none));
}

fn fragment_cells_for_frame(r: &BlastRange, frame: usize) -> BTreeSet<Cell> {
    let want_seg = frame.checked_sub(1).map(|seg| seg as u8);
    let mut out = BTreeSet::new();
    for f in &r.matter.debris.fragments {
        if let Some(chunk) = f.chunk.as_ref() {
            if chunk.segment == want_seg {
                for &cell in &chunk.cells {
                    assert!(out.insert(cell));
                }
            }
        }
    }
    out
}

#[test]
fn fumarole_fairing_retention_keeps_surviving_stud_and_repairs_one_cell_per_tick() {
    for (frame, key) in [(0, "fore.L."), (1, "aft.R.")] {
        let parent = format!("{key}bogie");
        let child = format!("{key}fairing");
        let tread = format!("{key}tread");
        let min_live = retention_min(RangeUnitKind::Fumarole, frame, &parent, &child);

        let mut r = field(RangeUnitKind::Fumarole, true);
        let b0 = local(&r.units[0].body, frame).unwrap();
        let qty = b0.solid_count();
        let pairs = seam_pins(b0, &parent, &child);
        assert!(pairs.len() > min_live);
        let pin_parents: BTreeSet<Cell> = pairs.iter().map(|&(p, _)| p).collect();
        let pin_children: BTreeSet<Cell> = pairs.iter().map(|&(_, c)| c).collect();
        assert_eq!(pin_parents.len(), pairs.len());
        assert_eq!(pin_children.len(), pairs.len());

        let child_all = member_cells(b0, &child);
        let parent_all = member_cells(b0, &parent);
        let tread_all = member_cells(b0, &tread);
        assert!(child_all.len() > 100);
        let non_pin_child: Vec<Cell> = child_all.difference(&pin_children).copied().collect();
        assert!(!non_pin_child.is_empty());

        let surv_idx = pairs
            .iter()
            .position(|&(_, c)| has_non_pin_neighbor(b0, c, &child_all, &pin_children))
            .expect("surviving stud should border a non-pin child cell");
        let (stud_parent, stud_child) = pairs[surv_idx];
        let cut_order: Vec<(Cell, Cell)> = pairs
            .iter()
            .enumerate()
            .filter_map(|(i, &pair)| (i != surv_idx).then_some(pair))
            .collect();
        assert_eq!(cut_order.len(), pairs.len() - 1);

        // Gentle loss of a single fastener keeps the fairing attached.
        cut(&mut r, frame, &[cut_order[0].0]);
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(live_pins(b, &pairs), pairs.len() - 1);
            assert_eq!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
            assert_eq!(member_cells(b, &child), child_all);
        }
        assert_eq!(frame_detached(&r, frame), 0);
        assert!(!frame_pending(&r, frame));
        assert!(r.units[0].status.alive);
        assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
        assert!(r.matter.economy.ledger.balanced());

        // Cutting down to the exact retention threshold still keeps the panel attached.
        let to_threshold = pairs.len() - min_live;
        if to_threshold > 1 {
            let batch: Vec<Cell> = cut_order[1..to_threshold]
                .iter()
                .map(|&(p, _)| p)
                .collect();
            cut(&mut r, frame, &batch);
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(live_pins(b, &pairs), min_live);
            assert_eq!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
            assert_eq!(member_cells(b, &child), child_all);
            assert_eq!(frame_detached(&r, frame), 0);
            assert!(!frame_pending(&r, frame));
        }

        // Destructive loss of all but one live supporting pin drops the panel while the stud stays.
        let rest: Vec<Cell> = cut_order[to_threshold..].iter().map(|&(p, _)| p).collect();
        assert!(!rest.is_empty());
        cut(&mut r, frame, &rest);
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(live_pins(b, &pairs), 1);
            assert_ne!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
        }
        assert!(frame_pending(&r, frame));
        assert_eq!(frame_detached(&r, frame), child_all.len() - 1);
        assert!(r.units[0].status.alive);
        assert!(!r.units[0].seg_gone[0]);
        assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
        assert!(r.matter.economy.ledger.balanced());

        let source = r.matter.economy.ledger.create(
            crate::matter::Kind::Depot,
            1_000_000_000,
            1_000_000_000,
        );
        let depot_start = r.matter.economy.ledger.held(source);
        let price = r.matter.body_quantum(0, frame);
        assert!(price > 0);
        assert_eq!(r.repair_from_source(0, source, depot_start, None), 0);

        // Save and restore while the break is still pending.
        r = restored(&r);
        assert!(frame_pending(&r, frame));
        assert_eq!(frame_detached(&r, frame), child_all.len() - 1);

        let sink_before_extract = r.matter.economy.ledger.sunk_total();
        drain_sections(&mut r);
        assert_eq!(r.matter.economy.ledger.sunk_total(), sink_before_extract);
        assert!(r.matter.economy.ledger.balanced());

        let cut_parents: BTreeSet<Cell> = cut_order.iter().map(|&(p, _)| p).collect();
        let expected_parent: BTreeSet<Cell> =
            parent_all.difference(&cut_parents).copied().collect();
        let mut expected_dropped = child_all.clone();
        assert!(expected_dropped.remove(&stud_child));

        let lost = {
            let b = local(&r.units[0].body, frame).unwrap();
            assert!(b.vol.get(
                usize::from(stud_parent[0]),
                usize::from(stud_parent[1]),
                usize::from(stud_parent[2]),
            ));
            assert!(b.vol.get(
                usize::from(stud_child[0]),
                usize::from(stud_child[1]),
                usize::from(stud_child[2]),
            ));
            assert_eq!(member_cells(b, &child), BTreeSet::from([stud_child]));
            assert_eq!(member_cells(b, &parent), expected_parent);
            assert_eq!(member_cells(b, &tread), tread_all);
            qty - b.solid_count()
        };
        assert_eq!(fragment_cells_for_frame(&r, frame), expected_dropped);
        assert_eq!(lost as usize, cut_order.len() + expected_dropped.len());
        assert_eq!(frame_removed_len(&r, frame), lost as usize);
        assert_eq!(frame_detached(&r, frame), 0);
        assert!(r.units[0].status.alive);
        assert!(!r.units[0].seg_gone[0]);
        assert_eq!(r.units[0].integrity.gears[..4], [fx::Fx::ONE; 4]);
        assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);

        // One-cell-per-tick repair restores pins first, never re-detaches, and finishes cleanly.
        let mut total_paid = 0u64;
        let mut repaired = 0usize;
        let mut saw_weak_repair = false;
        let mut saw_strong_repair = false;
        let mut idle = 0usize;
        let max_ticks = lost as usize * (lost as usize).div_ceil(512) + 64;
        for _ in 0..max_ticks {
            let pending = frame_removed_len(&r, frame);
            if pending == 0 {
                break;
            }
            let (was_weak, before_count) = {
                let b = local(&r.units[0].body, frame).unwrap();
                (
                    b.joints.as_ref().unwrap().weak_seams(&b.vol) != 0,
                    b.solid_count(),
                )
            };
            let paid = r.repair_from_source(0, source, price, None);
            assert!(paid == 0 || paid == price);
            if paid > 0 {
                idle = 0;
                total_paid += paid;
                repaired += 1;
                let b = local(&r.units[0].body, frame).unwrap();
                assert_eq!(b.solid_count(), before_count + 1);
                if was_weak {
                    saw_weak_repair = true;
                    assert!(!any_occupied(b, &non_pin_child));
                } else {
                    saw_strong_repair = true;
                }
                assert!(!frame_pending(&r, frame));
                assert_eq!(frame_detached(&r, frame), 0);
            } else {
                idle += 1;
                let wrap = pending.div_ceil(512);
                assert!(idle < wrap, "repair stalled with {pending} cells left");
            }
            r.tick += 1;
        }

        assert!(saw_weak_repair && saw_strong_repair);
        assert_eq!(frame_removed_len(&r, frame), 0);
        assert!(r.units[0].removed.is_empty() && r.units[0].seg_removed.is_empty());
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(b.solid_count(), qty);
            assert_eq!(live_pins(b, &pairs), pairs.len());
            assert_eq!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
            assert_eq!(member_cells(b, &child), child_all);
            assert_eq!(member_cells(b, &parent), parent_all);
            assert_eq!(member_cells(b, &tread), tread_all);
        }
        assert_eq!(repaired, lost as usize);
        assert_eq!(total_paid, u64::from(lost) * price);
        assert_eq!(
            depot_start - r.matter.economy.ledger.held(source),
            u64::from(lost) * price
        );
        assert_eq!(r.units[0].status.detached, 0);
        assert_eq!(r.units[0].integrity.gears[..4], [fx::Fx::ONE; 4]);
        assert_eq!(r.units[0].integrity.drive, fx::Fx::ONE);
        assert!(r.matter.economy.ledger.balanced());
        restored(&r);
    }
}

#[test]
fn weak_seam_blocks_reserve_buy_for_non_pin_child_cells() {
    for (frame, key) in [(0, "fore.L."), (1, "aft.R.")] {
        let parent = format!("{key}bogie");
        let child = format!("{key}fairing");
        let min_live = retention_min(RangeUnitKind::Fumarole, frame, &parent, &child);

        let mut r = field(RangeUnitKind::Fumarole, true);
        let b0 = local(&r.units[0].body, frame).unwrap();
        let pairs = seam_pins(b0, &parent, &child);
        assert!(pairs.len() > min_live);
        let pin_children: BTreeSet<Cell> = pairs.iter().map(|&(_, c)| c).collect();
        let child_all = member_cells(b0, &child);
        let non_pin_child: Vec<Cell> = child_all.difference(&pin_children).copied().collect();
        let surv_idx = pairs
            .iter()
            .position(|&(_, c)| has_non_pin_neighbor(b0, c, &child_all, &pin_children))
            .expect("surviving stud should border a non-pin child cell");
        let stud_child = pairs[surv_idx].1;
        let cut_parents: Vec<Cell> = pairs
            .iter()
            .enumerate()
            .filter_map(|(i, &(p, _))| (i != surv_idx).then_some(p))
            .collect();

        cut(&mut r, frame, &cut_parents);
        drain_sections(&mut r);

        let source = r.matter.economy.ledger.create(
            crate::matter::Kind::Depot,
            1_000_000_000,
            1_000_000_000,
        );
        let depot_start = r.matter.economy.ledger.held(source);
        let price = r.matter.body_quantum(0, frame);

        // Pass 1: weak seam with missing parent pins buys only parent pins, never child cells.
        let paid1 = r.repair_from_source(0, source, depot_start, None);
        assert_eq!(paid1, cut_parents.len() as u64 * price);
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(live_pins(b, &pairs), 1);
            assert_ne!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
            assert_eq!(member_cells(b, &child), BTreeSet::from([stud_child]));
        }
        assert_eq!(frame_detached(&r, frame), 0);
        assert!(!frame_pending(&r, frame));

        // Pass 2: seam is still weak at pass start, so only child pin studs may be bought.
        r.tick += 1;
        let paid2 = r.repair_from_source(0, source, depot_start, None);
        assert_eq!(paid2, cut_parents.len() as u64 * price);
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert_eq!(live_pins(b, &pairs), pairs.len());
            assert_eq!(b.joints.as_ref().unwrap().weak_seams(&b.vol), 0);
            assert_eq!(member_cells(b, &child), pin_children);
            assert!(!any_occupied(b, &non_pin_child));
        }
        assert_eq!(frame_detached(&r, frame), 0);
        assert!(!frame_pending(&r, frame));

        // Pass 3: once pin count is restored, non-pin child cells can now grow from reserve.
        r.tick += 1;
        let paid3 = r.repair_from_source(0, source, depot_start, None);
        assert!(paid3 > 0);
        {
            let b = local(&r.units[0].body, frame).unwrap();
            assert!(any_occupied(b, &non_pin_child));
        }
        assert_eq!(frame_detached(&r, frame), 0);
        assert_eq!(
            depot_start - r.matter.economy.ledger.held(source),
            paid1 + paid2 + paid3
        );
        assert!(r.matter.economy.ledger.balanced());
    }
}

#[test]
fn factory_roof_retention_threshold_stud_and_bounded_scan_repair() {
    let min_left = retention_min(RangeUnitKind::KilFactoryT1, 0, "L.wall", "roof");
    let min_right = retention_min(RangeUnitKind::KilFactoryT1, 0, "R.wall", "roof");

    let mut r = field(RangeUnitKind::KilFactoryT1, true);
    let b0 = &r.units[0].body;
    let qty = b0.solid_count();
    let left_pairs = seam_pins(b0, "L.wall", "roof");
    let right_pairs = seam_pins(b0, "R.wall", "roof");
    assert!(left_pairs.len() > min_left && right_pairs.len() > min_right);

    let roof_all = member_cells(b0, "roof");
    assert!(roof_all.len() > 512);
    let pin_children: BTreeSet<Cell> = left_pairs
        .iter()
        .chain(&right_pairs)
        .map(|&(_, c)| c)
        .collect();
    assert_eq!(pin_children.len(), left_pairs.len() + right_pairs.len());
    let non_pin_roof: Vec<Cell> = roof_all.difference(&pin_children).copied().collect();
    assert!(non_pin_roof.len() > 512);

    let surv_idx = right_pairs
        .iter()
        .position(|&(_, c)| has_non_pin_neighbor(b0, c, &roof_all, &pin_children))
        .expect("surviving roof stud should border a non-pin roof cell");
    let (stud_parent, stud_child) = right_pairs[surv_idx];
    let left_parents: Vec<Cell> = left_pairs.iter().map(|&(p, _)| p).collect();
    let right_cut: Vec<(Cell, Cell)> = right_pairs
        .iter()
        .enumerate()
        .filter_map(|(i, &pair)| (i != surv_idx).then_some(pair))
        .collect();

    // Severing the left wall leaves the roof supported by the right wall.
    cut(&mut r, 0, &left_parents);
    assert_eq!(live_pins(&r.units[0].body, &left_pairs), 0);
    assert_eq!(live_pins(&r.units[0].body, &right_pairs), right_pairs.len());
    let after_left = r.units[0].status.detached;
    assert!(after_left as usize <= left_pairs.len());

    // Gentle loss of one fastener on the sole remaining seam keeps the roof up.
    cut(&mut r, 0, &[right_cut[0].0]);
    assert_eq!(
        live_pins(&r.units[0].body, &right_pairs),
        right_pairs.len() - 1
    );
    assert_eq!(r.units[0].status.detached, after_left);

    // Dropping right down to exact min_right still keeps the roof attached.
    let to_threshold = right_pairs.len() - min_right;
    if to_threshold > 1 {
        let batch: Vec<Cell> = right_cut[1..to_threshold]
            .iter()
            .map(|&(p, _)| p)
            .collect();
        cut(&mut r, 0, &batch);
        assert_eq!(live_pins(&r.units[0].body, &right_pairs), min_right);
        assert_eq!(r.units[0].status.detached, after_left);
    }

    // Leaving only one live pin drops the heavy roof while preserving the physical stud.
    let rest: Vec<Cell> = right_cut[to_threshold..].iter().map(|&(p, _)| p).collect();
    assert!(!rest.is_empty());
    cut(&mut r, 0, &rest);
    assert_eq!(live_pins(&r.units[0].body, &right_pairs), 1);
    assert!(r.units[0].status.alive);
    assert!(r.units[0].section.is_some());
    assert_eq!(r.units[0].status.detached as usize, roof_all.len() - 1);

    // Save and restore at the pending break.
    r = restored(&r);
    assert!(r.units[0].section.is_some());
    assert_eq!(r.units[0].status.detached as usize, roof_all.len() - 1);

    let sink_before_extract = r.matter.economy.ledger.sunk_total();
    drain_sections(&mut r);
    assert_eq!(r.matter.economy.ledger.sunk_total(), sink_before_extract);
    assert!(r.matter.economy.ledger.balanced());

    let mut expected_dropped = roof_all.clone();
    assert!(expected_dropped.remove(&stud_child));
    assert!(r.units[0].body.vol.get(
        usize::from(stud_parent[0]),
        usize::from(stud_parent[1]),
        usize::from(stud_parent[2]),
    ));
    assert!(r.units[0].body.vol.get(
        usize::from(stud_child[0]),
        usize::from(stud_child[1]),
        usize::from(stud_child[2]),
    ));
    assert_eq!(
        member_cells(&r.units[0].body, "roof"),
        BTreeSet::from([stud_child])
    );
    assert_eq!(fragment_cells_for_frame(&r, 0), expected_dropped);

    let lost = qty - r.units[0].body.solid_count();
    assert!(lost > 512);
    assert_eq!(r.units[0].removed.len(), lost as usize);

    let source = r.matter.economy.ledger.create(
        crate::matter::Kind::Depot,
        1_000_000_000,
        1_000_000_000,
    );
    let depot_start = r.matter.economy.ledger.held(source);
    let price = r.matter.body_quantum(0, 0);
    assert!(price > 0);

    // Phase A: one-cell-per-tick budget crosses the retention threshold with bounded 512 scans.
    let mut total_paid = 0u64;
    let mut saw_weak_repair = false;
    let mut strong_single_cells = 0usize;
    let mut idle = 0usize;
    let max_phase_a = (left_pairs.len() * 2 + right_pairs.len() * 2 + 16)
        * (lost as usize).div_ceil(512)
        + 64;
    for _ in 0..max_phase_a {
        let pending = r.units[0].removed.len();
        assert!(pending > 0);
        let both_weak = live_pins(&r.units[0].body, &left_pairs) < min_left
            && live_pins(&r.units[0].body, &right_pairs) < min_right;
        let before_count = r.units[0].body.solid_count();
        let paid = r.repair_from_source(0, source, price, None);
        assert!(paid == 0 || paid == price);
        r.tick += 1;
        if paid > 0 {
            idle = 0;
            total_paid += paid;
            assert_eq!(r.units[0].body.solid_count(), before_count + 1);
            assert!(r.units[0].section.is_none());
            assert_eq!(r.units[0].status.detached, 0);
            if both_weak {
                saw_weak_repair = true;
                assert!(!any_occupied(&r.units[0].body, &non_pin_roof));
            } else {
                strong_single_cells += 1;
                if strong_single_cells >= 8 && any_occupied(&r.units[0].body, &non_pin_roof) {
                    break;
                }
            }
        } else {
            idle += 1;
            let wrap = pending.div_ceil(512);
            assert!(idle < wrap, "phase A stalled with {pending} cells left");
        }
    }
    assert!(saw_weak_repair && strong_single_cells >= 8);
    assert!(any_occupied(&r.units[0].body, &non_pin_roof));

    // Phase B: finish restoring the >512-cell roof with real tick progress across 512-cell scans.
    idle = 0;
    for _ in 0..4096 {
        let pending = r.units[0].removed.len();
        if pending == 0 {
            break;
        }
        let paid = r.repair_from_source(0, source, depot_start, None);
        r.tick += 1;
        if paid > 0 {
            idle = 0;
            total_paid += paid;
            assert!(r.units[0].section.is_none());
            assert_eq!(r.units[0].status.detached, 0);
        } else {
            idle += 1;
            let wrap = pending.div_ceil(512);
            assert!(idle < wrap, "phase B stalled with {pending} cells left");
        }
    }

    assert!(r.units[0].removed.is_empty());
    assert_eq!(r.units[0].body.solid_count(), qty);
    assert_eq!(live_pins(&r.units[0].body, &left_pairs), left_pairs.len());
    assert_eq!(live_pins(&r.units[0].body, &right_pairs), right_pairs.len());
    assert_eq!(
        r.units[0]
            .body
            .joints
            .as_ref()
            .unwrap()
            .weak_seams(&r.units[0].body.vol),
        0
    );
    assert_eq!(total_paid, u64::from(lost) * price);
    assert_eq!(
        depot_start - r.matter.economy.ledger.held(source),
        u64::from(lost) * price
    );
    assert!(r.matter.economy.ledger.balanced());
    restored(&r);
}
