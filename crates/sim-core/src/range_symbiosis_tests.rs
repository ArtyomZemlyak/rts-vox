use super::super::mycelium::Config;
use super::*;
use modding::{explosion::ExplosionConfig, range::RangeLayout};

fn network(at: Cell) -> Network {
    Network::new(
        at,
        Config {
            max_nodes: 128,
            search_budget: 24,
            growth_budget: 4,
            packet_limit: 4,
            hops_per_tick: 1,
            reinforcement: 8,
            decay: 1,
        },
    )
    .unwrap()
}

fn flat() -> BlastRange {
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.battle = true;
    l.course = None;
    l.blocks.clear();
    l.shields.clear();
    l.clear_min = [64, 64];
    l.clear_max = [600, 600];
    l.size = [640, 192, 640];
    l.units.truncate(3);
    l.units[0].at = [300, 16, 300];
    l.units[1].at = [440, 16, 300];
    l.units[2].at = [155, 16, 300];
    l.units[0].allied = false;
    l.units[1].allied = false;
    l.units[2].allied = true;
    BlastRange::with_layout(cfg, l).unwrap()
}

fn replay(a: &Assaults, r: &BlastRange) -> Assaults {
    let mut b = Blob::new();
    a.save(&mut b);
    let mut s = Scan::new(&b.v);
    let mut restored = Assaults::load(&mut s).expect("parse contact state");
    restored.configure(a.step_ticks, a.seize_ticks);
    assert!(restored.validate(r, Attack::Seize, true) && s.ok() && s.left() == 0);
    assert!(!restored.validate(r, Attack::Bind, true));
    assert!(!restored.validate(r, Attack::Seize, false));
    let mut again = Blob::new();
    restored.save(&mut again);
    assert_eq!(again.v, b.v);
    restored
}

// Locate an exposed plate using the live physics grid of either body.
fn flank(u: &RangeUnit) -> (Cell, Face) {
    let b = &u.body;
    let [cx, cy, _] = core_min(b);
    for x in (cx..b.vol.nx).chain(0..cx) {
        for z in 0..b.vol.nz {
            let p = [x, cy, z];
            let f = Face { cell: p, dir: 4 };
            if !exposed(b, f) || in_core(b, p) {
                continue;
            }
            let anchor = position(u, 0, p, Some(4));
            if let Some((0, face)) = seed_contact(u, anchor, AttackKind::Seize) {
                if face.cell == p && face.dir == 4 && tunnel(u, p).is_some() {
                    return (anchor, face);
                }
            }
        }
    }
    panic!("no connected outer plate");
}

#[test]
fn contact_requires_a_real_face_and_turns_with_the_plate() {
    for mut u in [
        RangeUnit::original_kind(RangeUnitKind::Tank, [300, 16, 300]),
        RangeUnit::of_kind(RangeUnitKind::Tank, [300, 16, 300]),
    ] {
        assert!(seed_contact(&u, [1, 1, 1], AttackKind::Bind).is_none());
        let (anchor, face) = flank(&u);
        let mut strand = Strand::make(0, 0, AttackKind::Bind, anchor, face);
        strand.skin.push(next_face(&u, 0, &strand.skin).unwrap());
        let before = strand.view(&u, 5);
        u.motion.drive.head = fx::angle::FULL / 4;
        u.update_pose(fx::angle::FULL / 4);
        let after = strand.view(&u, 5);
        assert_ne!(before.surface, after.surface);
        assert_eq!(after.surface[0], position(&u, 0, face.cell, Some(face.dir)));
        assert!(after.bore.is_empty());
    }
}

#[test]
fn seizure_removes_armour_and_transfers_the_same_live_slot_once() {
    let mut r = flat();
    let (anchor, _) = flank(&r.units[0]);
    let mut a = Assaults::default();
    a.configure(1, 4);
    let container = r.matter.body_container(0);
    let held = r.matter.economy.ledger.held(container);
    let net = network(anchor);
    a.step(&mut r, &net, Attack::Seize, true);
    assert_eq!(a.active.len(), 1);
    assert!(!r.allied(0));
    assert_eq!(r.matter.economy.ledger.held(container), held);
    assert_eq!(a.views(&r)[0].bore.len(), 0);
    for _ in 0..TUNNEL + SURFACE + 5 {
        a.step(&mut r, &net, Attack::Seize, true);
        if r.allied(0) {
            break;
        }
        if a.active.first().is_some_and(|s| s.drilled == 1) {
            a = replay(&a, &r);
        }
    }
    assert!(r.allied(0) && r.units[0].status.alive && !r.allied(1));
    assert!(intact_core(&r.units[0].body));
    assert_eq!(r.matter.body_container(0), container);
    assert!(r.matter.economy.ledger.held(container) < held);
    assert_eq!(r.units[0].detached, r.units[0].removed.len());
    assert!(!r.units[0].removed.is_empty());
    assert!(matches!(
        r.battle.actors[0].order,
        crate::blast::battle::Order::Hold
    ));
    assert_eq!(r.battle.actors[0].target, None);
    let mut restored = replay(&a, &r);
    assert!(restored.active.is_empty() && restored.recent.len() == 1);
    let revision = r.units[0].revision;
    restored.step(&mut r, &net, Attack::Seize, true);
    assert!(restored.views(&r)[0].captured);
    assert_eq!(r.units[0].revision, revision);
    for _ in 1..CONFIRM {
        restored.step(&mut r, &net, Attack::Seize, true);
    }
    assert!(restored.recent.is_empty() && restored.views(&r).is_empty());
    assert!(r.allied(0));
    let loaded = BlastRange::restore(r.config, &r.snapshot()).expect("controlled machine");
    assert!(loaded.allied(0));
    assert_eq!(
        loaded.layout.as_ref().unwrap().unit_yaw(0),
        r.layout.as_ref().unwrap().unit_yaw(0)
    );
    assert_eq!(
        loaded.battle.actors[0].order,
        crate::blast::battle::Order::Hold
    );
    assert!(matches!(
        r.battle.actors[0].order,
        crate::blast::battle::Order::Hold
    ));
}

#[test]
fn bind_and_bore_only_publish_completed_physical_steps() {
    let mut r = flat();
    let mut a = Assaults::default();
    a.configure(1, 4);
    let (anchor, face) = flank(&r.units[0]);
    let (second, other) = flank(&r.units[1]);
    a.active
        .push(Strand::make(0, 0, AttackKind::Bind, anchor, face));
    a.active
        .push(Strand::make(1, 0, AttackKind::Bore, second, other));
    let net = network([1, 16, 1]);
    for _ in 0..4 {
        a.step(&mut r, &net, Attack::Mixed, true);
    }
    assert!(r.units[1].detached > 0);
    assert!(r.units[0].detached > 0);
    assert!(!r.allied(0) && !r.allied(1));
    let views = a.views(&r);
    let bind = views.iter().find(|v| v.unit == 0).unwrap();
    assert!(bind.surface.len() > 1 && bind.bore.is_empty());
    if let Some(bore) = views.iter().find(|v| v.unit == 1) {
        assert!(bore.bore.len() <= r.units[1].removed.len());
        assert!(bore
            .bore
            .iter()
            .all(|&p| !bore.surface.is_empty() && p != [0; 3]));
    }
}

#[test]
fn bore_advances_one_paid_cell_at_a_time_and_kills_without_gunfire_on_either_side() {
    for side in [true, false] {
        let mut r = flat();
        let id = if side { 0 } else { 2 };
        let (anchor, _) = flank(&r.units[id]);
        let net = network(anchor);
        let mut a = Assaults::default();
        a.configure(2, 4);
        let container = r.matter.body_container(id);
        let initial = r.matter.economy.ledger.held(container);
        let mut last = initial;
        let mut hits = 0;
        let mut last_hit = None;
        let mut in_core_while_alive = false;
        let max_work = SURFACE + TUNNEL + usize::from(r.units[id].body.core_size).pow(3);
        for step in 0..=2 * max_work {
            let before = r.units[id].removed.len();
            a.step(&mut r, &net, Attack::Bore, side);
            let u = &r.units[id];
            let now = r.matter.economy.ledger.held(container);
            let removed = u.removed.len() - before;
            assert!(removed <= 1);
            assert_eq!(removed == 1, now < last);
            assert!(r.matter.economy.ledger.balanced());
            if removed == 1 {
                hits += 1;
                if let Some(previous) = last_hit {
                    assert!(step >= previous + usize::from(a.step_ticks));
                }
                last_hit = Some(step);
            }
            last = now;
            assert_ne!(r.allied(id), side);
            if !u.status.alive {
                break;
            }
            if !intact_core(&u.body) {
                in_core_while_alive = true;
                assert!(a.active.iter().any(|s| s.id == id && s.drilled < s.route.len()));
            }
        }
        assert!(in_core_while_alive && hits > 1);
        assert!(!r.units[id].status.alive);
        assert!(r.battle.actors.iter().all(|actor| actor.fired == 0));
        // A completed fatal cut is a one-tick report, not another active
        // drill. Retain compatibility with SYM2 saves made on that tick.
        let completed = a.recent.iter().find(|note| note.id == id).unwrap();
        assert_eq!((completed.kind, completed.ttl), (AttackKind::Bore, 1));
        assert_eq!(completed.drilled, completed.route.len());
        assert!(!completed.captured && completed.anchor_node.is_none());
        let mut bytes = Blob::new();
        a.save(&mut bytes);
        let mut scan = Scan::new(&bytes.v);
        let mut saved = Assaults::load(&mut scan).unwrap();
        saved.configure(a.step_ticks, a.seize_ticks);
        assert!(scan.ok() && scan.left() == 0 && saved.validate(&r, Attack::Bore, side));
        let mut again = Blob::new();
        saved.save(&mut again);
        assert_eq!(bytes.v, again.v);
        let removed = r.units[id].removed.len();
        saved.step(&mut r, &net, Attack::Bore, side);
        assert!(saved.views(&r).iter().all(|view| view.unit != id));
        assert_eq!(removed, r.units[id].removed.len());
        assert_eq!(last, r.matter.economy.ledger.held(container));
    }
}

#[test]
fn mixed_uses_the_reachable_plate_instead_of_waiting_forever_for_a_pristine_core() {
    let mut r = flat();
    let (anchor, _) = flank(&r.units[0]);
    let net = network(anchor);
    let core = core_min(&r.units[0].body);
    assert!(chip(&mut r, 0, 0, core));
    assert!(r.units[0].status.alive && !intact_core(&r.units[0].body));
    let mut a = Assaults::default();
    a.configure(1, 4);
    a.serial = 2;
    assert_eq!(a.kind(&Attack::Mixed), AttackKind::Seize);
    a.step(&mut r, &net, Attack::Seize, true);
    assert!(a.active.is_empty());
    a.step(&mut r, &net, Attack::Mixed, true);
    assert_eq!(a.serial, 3);
    assert_eq!(a.active.len(), 1);
    assert_eq!((a.active[0].id, a.active[0].kind), (0, AttackKind::Bore));
    assert!(!r.allied(0));
    assert!(a.validate(&r, Attack::Mixed, true));
}

#[test]
fn exposed_core_stops_the_wrap_and_charges_exactly_one_cell_for_a_bore() {
    let mut r = flat();
    let cell = core_min(&r.units[0].body);
    let other = shift(cell, 1).unwrap();
    assert!(in_core(&r.units[0].body, other));
    // Open two adjacent underside faces without removing any core. The
    // old side-height heuristic would walk along these faces before entry.
    for p in [cell, other] {
        let below = shift(p, 2).unwrap();
        if occupied(&r.units[0].body, below) {
            assert!(chip(&mut r, 0, 0, below));
        }
    }
    let face = Face { cell, dir: 2 };
    let u = &r.units[0];
    assert!(exposed(&u.body, face) && intact_core(&u.body));
    assert!(next_face(u, 0, &[face]).is_some());
    let at = position(u, 0, cell, Some(face.dir));
    let container = r.matter.body_container(0);
    let before = r.matter.economy.ledger.held(container);
    let removed = u.removed.len();

    let mut seize = Strand::make(0, 0, AttackKind::Seize, at, face);
    assert_eq!(seize.advance(&mut r, true, 1, 4), Advance::Continue);
    assert_eq!(seize.skin, vec![face]);
    assert_eq!(seize.route, vec![cell]);
    assert_eq!(seize.advance(&mut r, true, 1, 4), Advance::Continue);
    assert_eq!(seize.lock, 1);
    assert_eq!(r.matter.economy.ledger.held(container), before);

    let mut bore = Strand::make(0, 0, AttackKind::Bore, at, face);
    assert_eq!(bore.advance(&mut r, true, 1, 4), Advance::Continue);
    assert_eq!(bore.skin, vec![face]);
    assert_eq!(bore.drilled, 1);
    assert_eq!(bore.route[0], cell);
    assert_eq!(r.units[0].removed.len(), removed + 1);
    assert!(!occupied(&r.units[0].body, cell));
    assert!(occupied(&r.units[0].body, other));
    assert!(r.matter.economy.ledger.held(container) < before);
    assert!(r.matter.economy.ledger.balanced());
    assert!(tunnel(&r.units[0], cell).is_none(), "no fresh entry at an empty core cell");
}

#[test]
fn a_bore_needs_unbroken_material_to_plan_and_never_exceeds_the_tunnel_limit() {
    // A one-cell-wide physical path with the seat exactly at the last
    // representable step. Moving the seat around a corner costs one more.
    let mut u = RangeUnit::original_kind(RangeUnitKind::Tank, [300, 16, 300]);
    let end = TUNNEL - 1;
    let mut material = UnitBody::new(TUNNEL as u8, 2, 1, 1);
    material.turret_y = 2;
    for x in 0..end {
        material.set(x, 0, 0, Part::Armour);
    }
    material.set(end, 0, 0, Part::Core);
    material.core = (end as u8, 0, 0);
    u.body = material;
    let entry = [0, 0, 0];
    let path = tunnel(&u, entry).expect("exactly at the length bound");
    assert_eq!(path.len(), TUNNEL);
    assert!(u.body.remove(end / 2, 0, 0));
    assert!(tunnel(&u, entry).is_none(), "a gap must break the route");
    u.body.set(end / 2, 0, 0, Part::Armour);
    u.body.set(end, 0, 0, Part::Armour);
    u.body.set(end, 1, 0, Part::Core);
    u.body.core = (end as u8, 1, 0);
    assert!(tunnel(&u, entry).is_none());
    assert_eq!(tunnel(&u, [1, 0, 0]).unwrap().len(), TUNNEL);
}

#[test]
fn codec_rejects_truncation_and_lateral_jumps() {
    let mut a = Assaults::default();
    let mut p = Strand::make(
        0,
        0,
        AttackKind::Bore,
        [8, 16, 9],
        Face {
            cell: [1, 2, 3],
            dir: 4,
        },
    );
    p.route = vec![[1, 2, 3], [1, 2, 4]];
    a.active.push(p);
    let mut bytes = Blob::new();
    a.save(&mut bytes);
    for n in 0..bytes.len() {
        assert!(Assaults::load(&mut Scan::new(&bytes.v[..n])).is_none());
    }
    *bytes.v.last_mut().unwrap() = 40;
    assert!(Assaults::load(&mut Scan::new(&bytes.v)).is_none());
}

#[test]
fn switching_teams_preserves_implicit_yaw_and_disarms_old_fire_orders() {
    use crate::blast::battle::Order;
    let mut r = flat();
    let layout = r.layout.as_mut().unwrap();
    layout.unit_yaws = vec![3];
    assert_eq!(layout.unit_yaw(1), 2);
    let old: Vec<_> = (0..layout.units.len())
        .map(|id| layout.unit_yaw(id))
        .collect();
    let pose = r.units[1].pose;
    r.battle.actors[2].order = Order::Attack(1);
    r.battle.actors[2].target = Some(1);
    r.battle.actors[1].order = Order::Attack(2);
    r.battle.actors[1].target = Some(2);
    assert!(r.transfer_colony_control(1, true));
    assert_eq!(r.units[1].pose, pose);
    let layout = r.layout.as_ref().unwrap();
    assert_eq!(layout.unit_yaws, vec![3, 2]);
    assert_eq!(
        old,
        (0..layout.units.len())
            .map(|id| layout.unit_yaw(id))
            .collect::<Vec<_>>()
    );
    let roundtrip = RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap();
    assert!(roundtrip.units[1].allied);
    assert_eq!(roundtrip.unit_yaw(1), 2);
    assert_eq!(r.battle.actors[1].order, Order::Hold);
    assert_eq!(r.battle.actors[2].order, Order::Auto);
    assert_eq!(r.battle.actors[1].target, None);
    assert_eq!(r.battle.actors[2].target, None);
    assert!(!r.transfer_colony_control(1, true));
    assert!(!r.economy_ai_order(1, Order::Auto, false));
    assert!(r.economy_ai_order(1, Order::Auto, true));
    assert_eq!(r.battle.actors[1].order, Order::Auto);
}

#[test]
fn twelve_live_captures_allow_a_thirteenth_real_contact() {
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.battle = true;
    l.course = None;
    l.blocks.clear();
    l.shields.clear();
    l.clear_min = [64, 64];
    l.clear_max = [600, 600];
    l.size = [640, 192, 640];
    l.units = vec![l.units[0].clone(); ACTIVE + 2];
    for (id, def) in l.units.iter_mut().enumerate() {
        def.at = [132 + (id as i32 % 4) * 124, 16, 132 + (id as i32 / 4) * 124];
        def.allied = id > ACTIVE;
    }
    let mut r = BlastRange::with_layout(cfg, l).unwrap();
    let mut a = Assaults::default();
    a.configure(1, 2);
    // Twelve simultaneous attachments, each obtained by an actual hit.
    for id in 0..ACTIVE {
        let (anchor, face) = flank(&r.units[id]);
        a.active
            .push(Strand::make(id, 0, AttackKind::Seize, anchor, face));
    }
    let distant = network([1, 16, 1]);
    for _ in 0..TUNNEL + 3 {
        a.step(&mut r, &distant, Attack::Seize, true);
        if a.active.is_empty() {
            break;
        }
    }
    assert!((0..ACTIVE).all(|id| r.allied(id) && r.units[id].status.alive));
    assert_eq!((a.active.len(), a.recent.len()), (0, ACTIVE));
    let mut restored = replay(&a, &r);
    let (anchor, _) = flank(&r.units[ACTIVE]);
    restored.step(&mut r, &network(anchor), Attack::Seize, true);
    assert_eq!(restored.active.len(), 1);
    assert_eq!(restored.active[0].id, ACTIVE);
    assert_eq!(restored.views(&r).len(), ACTIVE + 1);
    assert_eq!(restored.views(&r)[0].unit, ACTIVE);
}

#[test]
fn severing_the_seed_cuts_only_the_tether_and_damage_hides_the_confirmation_mesh() {
    let mut r = flat();
    let (anchor, face) = flank(&r.units[0]);
    let mut net = network(anchor);
    let mut a = Assaults::default();
    a.configure(3, 4);
    a.step(&mut r, &net, Attack::Bind, true);
    assert_eq!(a.active[0].anchor_node, Some(0));
    assert!(net.cut(anchor));
    a.step(&mut r, &net, Attack::Bind, true);
    assert_eq!(a.active[0].anchor_node, None);
    let hit = &a.views(&r)[0];
    assert_eq!(hit.anchor, hit.surface[0]);

    // Isolate post-capture presentation from transfer itself. Losing a
    // support cannot restore the old owner or leave a floating mesh.
    let mut note = a.active.remove(0);
    note.kind = AttackKind::Seize;
    note.captured = true;
    note.ttl = CONFIRM;
    note.lock = a.seize_ticks;
    assert!(r.transfer_colony_control(0, true));
    a.recent.push(note);
    assert!(!a.views(&r)[0].surface.is_empty());
    let vol = &r.units[0].body.vol;
    let mut held = voxel::topo::unit::UnitVol::new(vol.nx, vol.ny, vol.nz);
    let [x, y, z] = face.cell.map(usize::from);
    held.set(x, y, z, true);
    r.units[0].section = Some(crate::damage::SectionJob::new(0, 0, held));
    assert!(a.views(&r)[0].surface.is_empty());
    r.units[0].section = None;
    assert!(chip(&mut r, 0, 0, face.cell));
    let hit = &a.views(&r)[0];
    assert!(hit.captured && hit.surface.is_empty() && hit.bore.is_empty());
    assert!(a.active.is_empty() && r.allied(0));
}

#[test]
fn reserved_armour_is_skipped_and_a_blocked_drill_yields_its_slot() {
    use voxel::topo::unit::UnitVol;
    let mut r = flat();
    let (anchor, face) = flank(&r.units[0]);
    let route = tunnel(&r.units[0], face.cell).unwrap();
    let mut a = Assaults::default();
    a.configure(1, 4);
    let mut drill = Strand::make(0, 0, AttackKind::Bore, anchor, face);
    drill.route = route;
    a.active.push(drill);
    let vol = &r.units[0].body.vol;
    let mut held = UnitVol::new(vol.nx, vol.ny, vol.nz);
    let [x, y, z] = face.cell.map(usize::from);
    held.set(x, y, z, true);
    r.units[0].section = Some(crate::damage::SectionJob::new(0, 0, held));
    assert!(tunnel(&r.units[0], face.cell).is_none());
    let before = r.units[0].detached;
    let net = network(anchor);
    a.step(&mut r, &net, Attack::Bore, true);
    assert!(a.active.is_empty());
    assert_eq!(a.cooldown, vec![(0, RETRY)]);
    assert_eq!(r.units[0].detached, before);
    let mut bytes = Blob::new();
    a.save(&mut bytes);
    let mut restored = Assaults::load(&mut Scan::new(&bytes.v)).unwrap();
    restored.configure(1, 4);
    assert!(restored.validate(&r, Attack::Bore, true));
    assert_eq!(restored.cooldown, a.cooldown);
    r.units[0].section = None;
    for _ in 0..RETRY {
        restored.step(&mut r, &net, Attack::Bore, true);
    }
    assert_eq!(restored.active[0].id, 0);
}

#[test]
fn an_external_breach_costs_no_second_fragment_and_a_broken_core_rejects_seize() {
    let mut r = flat();
    let (anchor, face) = flank(&r.units[0]);
    let mut drill = Strand::make(0, 0, AttackKind::Seize, anchor, face);
    drill.route = tunnel(&r.units[0], face.cell).unwrap();
    assert!(chip(&mut r, 0, 0, face.cell));
    let detached = r.units[0].detached;
    assert_eq!(drill.advance(&mut r, true, 1, 4), Advance::Continue);
    assert_eq!((drill.drilled, r.units[0].detached), (1, detached));
    let core = core_min(&r.units[0].body);
    assert!(chip(&mut r, 0, 0, core));
    assert_eq!(drill.advance(&mut r, true, 1, 4), Advance::Abort);
    assert!(!r.allied(0));
    let mut a = Assaults::default();
    a.configure(1, 4);
    a.step(&mut r, &network(anchor), Attack::Seize, true);
    assert!(a.active.is_empty() && a.serial == 0);
    drill.lock = 1200;
    assert_eq!(drill.view(&r.units[0], 1).progress, u16::MAX);
}

#[test]
fn short_wrap_with_only_reserved_neighbours_finishes_and_releases_the_slot() {
    let mut r = flat();
    let (anchor, face) = flank(&r.units[0]);
    let [x, y, z] = face.cell.map(usize::from);
    let mut mask = r.units[0].body.vol.clone();
    mask.set(x, y, z, false);
    r.units[0].section = Some(crate::damage::SectionJob::new(0, 0, mask));
    let mut a = Assaults::default();
    a.configure(1, 4);
    a.active
        .push(Strand::make(0, 0, AttackKind::Bind, anchor, face));
    let net = network(anchor);
    for _ in 0..7 {
        a.step(&mut r, &net, Attack::Bind, true);
        if a.active.is_empty() {
            break;
        }
    }
    assert_eq!(r.units[0].detached, 0);
    assert!(a.active.is_empty());
    assert_eq!(a.views(&r)[0].progress, u16::MAX);
    a.step(&mut r, &net, Attack::Bind, true);
    assert!(a.views(&r).is_empty());
    assert!(a.cooldown.iter().any(|&(id, _)| id == 0));
}

#[test]
fn old_tether_stays_severed_even_if_the_same_slot_and_position_return() {
    let mut r = flat();
    let (anchor, _) = flank(&r.units[0]);
    let mut net = network(anchor);
    let mut a = Assaults::default();
    a.configure(3, 4);
    a.step(&mut r, &net, Attack::Bind, true);
    let same_address = net.clone();
    assert_eq!(a.active[0].anchor_node, Some(0));
    assert!(net.cut(anchor));
    a.release_dead_anchors(&net);
    assert_eq!(a.active[0].anchor_node, None);
    a.step(&mut r, &same_address, Attack::Bind, true);
    assert_eq!(a.active[0].anchor_node, None);
    let view = &a.views(&r)[0];
    assert_eq!(view.anchor, view.surface[0]);
}


fn queue_attack_pair(r: &mut BlastRange) {
    use crate::blast::battle::{commands::Command, Order};
    for target in [0, 1] {
        assert!(r.execute_command(Command::QueueOrder {
            actor: 2, order: Order::Attack(target), destination: None,
        }).accepted());
    }
    assert_eq!(r.order_queue(2).len(), 2);
    assert_eq!(r.battle.actors[2].order, Order::Attack(0));
}

#[test]
fn seizure_plan_drops_old_issuer_before_any_replay_or_continuation() {
    use crate::blast::battle::{commands::Command, Order};
    let mut r = flat();
    r.start_battle().unwrap();
    queue_attack_pair(&mut r);
    // Keep another player hull and exercise the actual opposing capture.
    assert!(r.transfer_colony_control(1, true));
    let old_plan = r.build_plans.clone();
    assert!(r.transfer_colony_control(2, false));
    assert!(r.order_queue(2).is_empty());
    assert_eq!(r.battle.actors[2].order, Order::Hold);
    assert!(r.battle.actors[2].target.is_none());
    assert!(r.units[2].motion.destination.is_none());
    assert_eq!(r.validate_build_plans(), Some(()));
    let bytes = r.snapshot();
    let mut copy = BlastRange::restore_serial(r.config, &bytes).expect("opposing seizure");
    assert_eq!(copy.state_hash(), r.state_hash());
    for a in [&mut r, &mut copy] {
        a.order_plan_phase();
        assert_eq!(a.battle.actors[2].order, Order::Hold);
        assert!(!a.execute_command(Command::QueueOrder {
            actor: 2, order: Order::Attack(1), destination: None,
        }).accepted());
        assert!(a.transfer_colony_control(2, true));
        a.order_plan_phase();
        assert_eq!(a.battle.actors[2].order, Order::Hold);
        assert!(a.order_queue(2).is_empty());
    }
    assert_eq!(copy.state_hash(), r.state_hash());
    assert!(r.transfer_colony_control(2, false));
    r.build_plans = old_plan;
    assert_eq!(r.validate_build_plans(), None);
}

#[test]
fn seizure_plan_resumes_the_next_valid_target_without_issuing_new_player_input() {
    use crate::blast::battle::{commands::Command, Order};
    let mut r = flat();
    r.start_battle().unwrap();
    queue_attack_pair(&mut r);
    assert!(r.execute_command(Command::QueueOrder {
        actor: 2, order: Order::Hold, destination: None,
    }).accepted());
    assert!(r.transfer_colony_control(0, true));
    assert!(r.battle.actors[2].target.is_none());
    assert_eq!(r.battle.actors[2].order, Order::Auto);
    let mut copy = BlastRange::restore_serial(r.config, &r.snapshot()).expect("captured target");
    for a in [&mut r, &mut copy] {
        a.order_plan_phase();
        assert_eq!(a.battle.actors[2].order, Order::Attack(1));
        assert_eq!(a.order_queue(2).len(), 2);
        assert_eq!(a.order_queue(2)[1].order, Order::Hold);
        assert!(a.transfer_colony_control(1, true));
        a.order_plan_phase();
        assert_eq!(a.battle.actors[2].order, Order::Hold);
        assert_eq!(a.order_queue(2).len(), 1);
    }
    assert_eq!(copy.state_hash(), r.state_hash());
}
