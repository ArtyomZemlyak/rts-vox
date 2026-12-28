use super::*;
use modding::range::RangeUnitKind;

struct Flat;
impl voxel::Generator for Flat {
    fn material(&self, _: u32, y: u32, _: u32) -> u16 {
        u16::from(y < 16)
    }
}

#[test]
fn adjacent_parked_hulls_get_a_bounded_local_cluster_bypass() {
    let w = World::new(2000, 96, 2000, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    for kind in [
        RangeUnitKind::Tank,
        RangeUnitKind::Commander,
        RangeUnitKind::Crawler,
        RangeUnitKind::Walker04,
        RangeUnitKind::Spider,
    ] {
        let u = super::super::RangeUnit::of_kind(kind, [300, 16, 800]);
        let mut m = u.motion;
        let body = u.body;
        let own = Obstacle::of(&m, &body);
        let radius = if m.leg_side_guard {
            own.half[0]
        } else {
            own.half[0]
                .mul(own.half[0])
                .add(own.half[1].mul(own.half[1]))
                .sqrt()
        };
        m.pos[0] = Fx::from_int(800 - 24 - 40).sub(radius);
        let spacing = 40 + own.half[1].to_int_trunc();
        let walls: Vec<_> = [-1, 0, 1]
            .into_iter()
            .map(|i| Obstacle {
                moving: false,
                pos: [800, 16, 800 + i * spacing].map(Fx::from_int),
                height: Fx::ZERO,
                head: 0,
                half: [24, 20].map(Fx::from_int),
                ..Obstacle::default()
            })
            .collect();
        let goal = [1150, 800];
        assert!(m.queue_move(&w, goal));
        assert!(
            m.flat_hull_detour(&w, goal, &body, &walls, &nav::vehicle::Rubble::new()),
            "{kind:?}: neighbouring hulls forced the slow oriented search"
        );
        assert!(!m.searching());
        assert!(!m.path.is_empty());
        assert!(m.path.iter().any(|p| (p[1] - 800).abs() > spacing));
        let mut arrived = None;
        for tick in 0..3600 {
            m.allow_start(false);
            m.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &walls,
                tick,
                98,
                &nav::vehicle::Rubble::new(),
                &Default::default(),
            );
            assert!(!m.blocked,"{kind:?}: rejected cluster step {tick}, pos={:?}, drive={:?}, path={:?}, cursor={}, ground={:?}",m.pos,m.drive,m.path,m.cursor,m.ground_memo);
            let own = Obstacle::of(&m, &body);
            for wall in &walls {
                assert!(
                    own.penetration(wall) <= HULL_CONTACT_SLOP,
                    "{kind:?} entered wall at {tick}"
                );
            }
            assert!(m.drive.vel.abs() <= Fx::from_int(m.speed));
            if m.destination.is_none() {
                arrived = Some(tick + 1);
                break;
            }
        }
        assert!(
            arrived.is_some(),
            "{kind:?}: cluster route never arrived: {:?}, {:?}",
            m.pos,
            m.path
        );
        eprintln!("cluster {kind:?} arrival={}", arrived.unwrap());
    }
}

#[test]
fn tracked_recovery_checks_the_bypass_itself_when_the_wreck_sheds_debris() {
    let w = World::new(2000, 96, 2000, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    for (kind, attempts) in [
        (RangeUnitKind::Tank, 0),
        (RangeUnitKind::Crawler, 0),
        (RangeUnitKind::Tank, 3),
        (RangeUnitKind::Crawler, 3),
    ] {
        let actor = super::super::RangeUnit::of_kind(kind, [300, 16, 800]);
        let (mut m, body) = (actor.motion, actor.body);
        let own = Obstacle::of(&m, &body);
        let radius = own.half[0]
            .mul(own.half[0])
            .add(own.half[1].mul(own.half[1]))
            .sqrt();
        m.pos[0] = Fx::from_int(800 - 24 - 40).sub(radius);
        let wreck = Obstacle {
            moving: false,
            pos: [800, 16, 800].map(Fx::from_int),
            height: Fx::ZERO,
            head: 0,
            half: [24, 20].map(Fx::from_int),
            ..Obstacle::default()
        };
        let goal = [1150, 800];
        assert!(m.queue_move(&w, goal));
        m.escape = attempts;
        m.recovery_origin = [m.pos[0], m.pos[2]];
        let mut rubble = nav::vehicle::Rubble::new();
        // A tall column at the centre of the wreck overlaps the enclosing
        // rectangle of either detour, but neither vehicle visits this column.
        rubble.insert([800, 800], 79);
        let detour = |m: &mut Motion, debris: &nav::vehicle::Rubble| {
            m.flat_hull_detour(&w, goal, &body, &[wreck], debris)
        };
        m.defer_fine(true);
        assert!(
            !detour(&mut m, &rubble),
            "{kind:?} bypassed the search budget"
        );
        m.defer_fine(false);
        let mut spill = nav::vehicle::Rubble::new();
        for x in 790..=810 {
            for z in 480..=1120 {
                spill.insert([x, z], 79);
            }
        }
        assert!(
            !detour(&mut m, &spill),
            "{kind:?} accepted a blocked bypass {:?}, partial={}",
            m.path,
            m.partial_path
        );
        assert!(m.path.is_empty());
        assert!(
            detour(&mut m, &rubble),
            "{kind:?} ignored an open bypass, attempts={attempts}"
        );
        assert_eq!(m.destination, Some(goal));
        assert!(!m.searching());
        assert!(m.path.iter().any(|p| (p[1] - 800).abs() > 20));
        assert!(
            m.path.last().is_some_and(|p| p[0] > 824),
            "{kind:?} stopped on the near side of the wreck {:?}",
            m.path
        );
        for tick in 0..1200 {
            m.allow_start(false);
            m.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[wreck],
                tick,
                98,
                &rubble,
                &Default::default(),
            );
            assert!(
                Obstacle::of(&m, &body).penetration(&wreck) <= HULL_CONTACT_SLOP,
                "{kind:?} clipped the wreck at {tick}"
            );
            if m.destination.is_none() {
                break;
            }
        }
        assert!(
            m.destination.is_none(),
            "{kind:?} failed to cross the yard at {:?} path {:?}",
            m.pos,
            m.path
        );
    }
}

#[test]
fn tracked_recovery_rounds_a_diagonal_wreck_in_one_visible_corner() {
    let w = World::new(2000, 96, 2000, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    for kind in [RangeUnitKind::Tank, RangeUnitKind::Crawler] {
        let actor = super::super::RangeUnit::of_kind(kind, [300, 16, 800]);
        let (mut m, body) = (actor.motion, actor.body);
        let own = Obstacle::of(&m, &body);
        let radius = own.half[0]
            .mul(own.half[0])
            .add(own.half[1].mul(own.half[1]))
            .sqrt();
        m.pos[0] = Fx::from_int(800 - 24 - 40).sub(radius);
        m.pos[2] = m.pos[0];
        let wreck = Obstacle {
            moving: false,
            pos: [800, 16, 800].map(Fx::from_int),
            height: Fx::ZERO,
            head: 0,
            half: [24, 20].map(Fx::from_int),
            ..Obstacle::default()
        };
        let goal = [1150, 1150];
        assert!(m.queue_move(&w, goal));
        let mut debris = nav::vehicle::Rubble::new();
        debris.insert([800, 800], 79);
        assert!(m.flat_hull_detour(&w, goal, &body, &[wreck], &debris));
        assert!(m.partial_path);
        assert_eq!(m.path.len(), 1, "{kind:?} bypass {:?}", m.path);
        let [x, z] = m.path[0];
        assert!(
            (x < 776 && z > 820) || (x > 824 && z < 780),
            "{kind:?} wrong corner at {x} {z}"
        );
        assert_eq!(m.destination, Some(goal));
    }
}

#[test]
fn dense_cluster_falls_back_without_losing_the_order() {
    let w = World::new(1200, 96, 1200, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [350, 16, 500]);
    let body = u.body;
    let mut m = u.motion;
    let walls: Vec<_> = (0..10)
        .map(|i| Obstacle {
            moving: false,
            height: Fx::ZERO,
            head: 0,
            pos: [500, 16, 365 + i * 30].map(Fx::from_int),
            half: [30, 20].map(Fx::from_int),
            ..Obstacle::default()
        })
        .collect();
    let goal = [850, 500];
    m.queue_move(&w, goal);
    assert!(!m.flat_hull_detour(&w, goal, &body, &walls, &nav::vehicle::Rubble::new()));
    assert_eq!(m.destination, Some(goal));
}

#[test]
fn large_biped_yard_proof_includes_rotated_terrain_probes_at_map_edge() {
    let w = World::new(1200, 96, 1200, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Walker04, [236, 16, 500]);
    let body = u.body;
    let mut m = u.motion;
    let walls: Vec<_> = [-1, 0, 1]
        .into_iter()
        .map(|i| Obstacle {
            moving: false,
            height: Fx::ZERO,
            head: 0,
            pos: [500, 16, 500 + i * 240].map(Fx::from_int),
            half: [24, 20].map(Fx::from_int),
            ..Obstacle::default()
        })
        .collect();
    m.queue_move(&w, [850, 500]);
    assert!(
        !m.flat_hull_detour(&w, [850, 500], &body, &walls, &nav::vehicle::Rubble::new()),
        "yawed terrain samples extend beyond the world"
    );
    assert_eq!(m.destination, Some([850, 500]));
}

#[test]
fn divergent_local_waypoints_keep_biped_passing_in_the_command_frame() {
    let kinds = [RangeUnitKind::Commander, RangeUnitKind::Walker04];
    let starts = [[600, 16, 747], [838, 16, 708]];
    let goals = [[800, 1350], [800, 350]];
    let mut units: Vec<_> = kinds
        .into_iter()
        .zip(starts)
        .map(|(k, p)| super::super::RangeUnit::of_kind(k, p))
        .collect();
    for (id, u) in units.iter_mut().enumerate() {
        u.motion.enabled = true;
        u.motion.destination = Some(goals[id]);
        u.motion.path = vec![if id == 0 { [619, 745] } else { [822, 710] }];
        u.motion.drive.vel = Fx::from_int(20);
    }
    let traffic: Vec<_> = units
        .iter()
        .map(|u| Traffic::of(&u.motion, &u.body, true))
        .collect();
    let hints: Vec<_> = units
        .iter()
        .enumerate()
        .map(|(id, u)| {
            u.motion
                .traffic_hint(
                    &u.body,
                    id,
                    &traffic,
                    crate::mobility::Mobility::intact(true),
                )
                .unwrap()
                .way
                .unwrap()
        })
        .collect();
    assert!(
        angle::cos(hints[0]) < Fx::ZERO,
        "commander must pass left of the larger hull"
    );
    assert!(
        angle::cos(hints[1]) > Fx::ZERO,
        "walker must maintain its other side"
    );
}

#[test]
fn authored_yard_has_four_controllable_movers_and_clear_initial_hulls() {
    let layout =
        modding::range::RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
            .unwrap();
    let orders: Vec<_> = layout
        .course
        .as_ref()
        .unwrap()
        .patrols
        .iter()
        .map(|p| (p.unit, p.points[0]))
        .collect();
    let cfg =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
            .unwrap();
    let mut s = super::super::BlastRange::with_layout(cfg, layout).unwrap();
    s.set_physics_workers(1);
    s.set_navigation_workers(1);
    s.start_free_control().unwrap();
    assert_eq!(orders.len(), 4);
    assert_eq!(s.battle_group_move(&orders, [1300, 350]), 4);
    for a in 0..s.units.len() {
        for b in a + 1..s.units.len() {
            assert!(
                Obstacle::of_unit(&s.units[a]).penetration(&Obstacle::of_unit(&s.units[b]))
                    <= HULL_CONTACT_SLOP
            );
        }
    }
}

#[test]
fn offset_bipeds_keep_clear_opposing_lanes_without_extra_sidestep() {
    let mut units: Vec<_> = [RangeUnitKind::Commander, RangeUnitKind::Walker04]
        .into_iter()
        .map(|k| super::super::RangeUnit::of_kind(k, [900, 16, 900]))
        .collect();
    let hulls: Vec<_> = units.iter().map(Obstacle::of_unit).collect();
    let gap = hulls.iter().map(|o| o.half[1].to_int_trunc()).sum::<i32>()
        + units[0].motion.navigation.plan_margin + 4;
    for (id, u) in units.iter_mut().enumerate() {
        let m = &mut u.motion;
        m.pos[0] = Fx::from_int(if id == 0 { 600 } else { 1050 });
        m.pos[2] = Fx::from_int(900 + id as i32 * gap);
        let goal = [if id == 0 { 1500 } else { 300 }, m.pos[2].to_int_trunc()];
        m.enabled = true;
        m.destination = Some(goal);
        m.path = vec![goal];
        m.drive.head = if id == 0 { 0 } else { angle::HALF };
        m.drive.vel = Fx::from_int(20);
    }
    let traffic: Vec<_> = units.iter().map(|u| Traffic::of(&u.motion, &u.body, true)).collect();
    for (id, u) in units.iter().enumerate() {
        let hint = u.motion.traffic_hint(&u.body, id, &traffic,
            crate::mobility::Mobility::intact(true));
        assert!(hint.is_none_or(|h| h.way.is_none()),
            "clear opposing lane caused unnecessary sidestep for {:?}", u.kind);
    }
}

#[test]
fn visible_route_repair_keeps_live_obstacles_rubble_and_fresh_craters() {
    let mut w = World::new(2000, 512, 2000, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [700, 16, 800]);
    let body = u.body;
    let mut m = u.motion;
    m.enabled = true;
    m.destination = Some([1000, 800]);
    m.path = vec![[650, 600], [1000, 600], [1000, 800]];
    m.drive.vel = Fx::from_int(20);
    let before = m.clone();
    let mut rubble = nav::vehicle::Rubble::new();
    assert!(m.shorten_visible_route(&w, &body, &[], &rubble));
    assert_eq!(m.path, vec![[1000, 800]]);
    assert_eq!(m.destination, before.destination);
    assert_eq!(m.drive.vel, before.drive.vel);
    assert_eq!(m.drive.head, before.drive.head);
    for moving in [false, true] {
        m = before.clone();
        let wall = Obstacle { moving, height: Fx::ZERO, head: angle::QUARTER / 2,
            pos: [850, 16, 800].map(Fx::from_int), half: [30, 20].map(Fx::from_int), ..Obstacle::default() };
        assert!(!m.shorten_visible_route(&w, &body, &[wall], &rubble));
        assert_eq!(m.path, before.path, "lost usable route on failed proof");
    }
    m = before.clone();
    rubble.insert([850, 800], 20);
    assert!(!m.shorten_visible_route(&w, &body, &[], &rubble));
    assert_eq!(m.path, before.path);
    rubble.remove(&[850, 800]);
    w.queue_edit(voxel::Edit::dig(850, 15, 800));
    w.flush();
    assert!(!m.shorten_visible_route(&w, &body, &[], &rubble),
        "same-tick crater was bypassed with a stale terrain certificate");
    assert_eq!(m.path, before.path);
    w.prepare_navigation([4, 5]);
    assert!(!m.shorten_visible_route(&w, &body, &[], &rubble));
}

#[test]
fn visible_route_repair_is_local_and_preserves_a_pending_order() {
    let w = World::new(2000, 512, 2000, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [700, 16, 800]);
    let body = u.body;
    let mut m = u.motion;
    m.enabled = true;
    m.destination = Some([1800, 800]);
    m.path = vec![[750, 600], [1800, 800]];
    let path = m.path.clone();
    assert!(!m.shorten_visible_route(&w, &body, &[], &nav::vehicle::Rubble::new()));
    assert_eq!(m.path, path);
    m.destination = Some([1000, 800]);
    m.needs_recovery = true;
    assert!(!m.shorten_visible_route(&w, &body, &[], &nav::vehicle::Rubble::new()));
    assert_eq!(m.path, path);
    assert_eq!(m.destination, Some([1000, 800]));
}

#[test]
fn tank_touching_a_large_factory_can_back_off_and_resume_its_order() {
    let w = World::new(2400, 512, 2400, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Tank, [1003, 16, 650]);
    let factory = super::super::RangeUnit::of_kind(RangeUnitKind::KilFactoryT1, [1350, 16, 500]);
    let wall = Obstacle::of_unit(&factory);
    let body = u.body;
    let mut m = u.motion;
    m.pos[0] = Fx::from_ratio(1003857849, 1000000);
    m.queue_move(&w, [1800, 650]);
    let start = m.pos;
    let mut moved = false;
    for tick in 0..2000 {
        m.allow_start(true);
        m.step(&w, &body, true, true, crate::mobility::Mobility::intact(true),
            &[wall], tick, 98, &nav::vehicle::Rubble::new(), &Default::default());
        moved |= m.pos[0].sub(start[0]).abs() > Fx::from_int(8)
            || m.pos[2].sub(start[2]).abs() > Fx::from_int(8);
        assert!(Obstacle::of(&m, &body).penetration(&wall) <= HULL_CONTACT_SLOP);
        if m.destination.is_none() { break; }
    }
    assert!(moved, "factory-side stall: pos={:?} path={:?} recovery={:?} fine={:?} coarse={:?}",
        m.pos,m.path,m.recovery_state(),m.fine_work(),m.coarse_waited());
    assert!(m.destination.is_none(), "factory route did not finish: {:?} {:?}",m.pos,m.path);
}

#[test]
fn commander_finishes_a_factory_bypass_with_a_parked_tank_near_the_exit() {
    let w = World::new(2400, 512, 2400, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [450, 16, 700]);
    let walls: Vec<_> = [(RangeUnitKind::KilFactoryT1,[1350,16,500]),
        (RangeUnitKind::Base,[1000,16,1000]),(RangeUnitKind::GrebenStorage,[1000,16,1400]),
        (RangeUnitKind::Tank,[1800,16,850])].into_iter().map(|(k,p)|
            Obstacle::of_unit(&super::super::RangeUnit::of_kind(k,p))).collect();
    let body = u.body;
    let mut m = u.motion;
    m.queue_move(&w, [1800,700]);
    for tick in 0..2500 {
        m.allow_start(true);
        m.step(&w, &body, true, true, crate::mobility::Mobility::intact(true),
            &walls, tick, 98, &nav::vehicle::Rubble::new(), &Default::default());
        if m.blocked {
            let contact = m.take_contact().map(|(id,_)|id);
            eprintln!("factory commander blocked tick={tick} pos={:?} path={:?} cursor={} contact={contact:?}",m.pos,m.path,m.cursor);
        }
        for wall in &walls { assert!(Obstacle::of(&m, &body).penetration(wall) <= HULL_CONTACT_SLOP); }
        if m.destination.is_none() { break; }
    }
    assert!(m.destination.is_none(),"commander factory loop: {:?} {:?} {}",m.pos,m.path,m.cursor);
}

#[test]
fn mixed_building_yard_has_non_overlapping_destinations() {
    let layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../data/range-motion-buildings.ron")).unwrap();
    let goals: Vec<_> = layout.course.as_ref().unwrap().patrols.iter().map(|p| {
        let def = &layout.units[p.unit];
        let at = [p.points[0][0], def.at[1], p.points[0][1]];
        let u = super::super::RangeUnit::of_kind(def.kind, at);
        Obstacle::of_unit(&u)
    }).collect();
    assert_eq!(goals.len(), 8);
    for i in 0..goals.len() {
        for j in i+1..goals.len() {
            assert_eq!(goals[i].penetration(&goals[j]), Fx::ZERO,
                "impossible overlapping destinations {i}/{j}");
        }
    }
}

#[test]
fn biped_keeps_clear_translation_along_a_moving_hull() {
    let w = World::new(1600, 512, 1600, 65536, Box::new(Flat));
    w.prepare_navigation([4,5]);
    let u = super::super::RangeUnit::of_kind(RangeUnitKind::Commander,[700,16,800]);
    let body = u.body;
    let mut m = u.motion;
    m.enabled = true;
    m.destination = Some([1100,1100]);
    m.path = vec![[1100,1100]];
    m.drive.head = angle::FULL/8;
    m.drive.vel = Fx::from_int(20);
    let own = Obstacle::of(&m,&body);
    let wall = Obstacle { moving:true, height:Fx::ZERO, head:0,
        pos:[m.pos[0].add(own.half[0]).add(Fx::from_int(20)).sub(HULL_CONTACT_SLOP)
            .add(Fx::from_ratio(1,10)),Fx::from_int(16),Fx::from_int(800)],
        half:[20,100].map(Fx::from_int), ..Obstacle::default() };
    m.allow_start(false);
    m.step(&w,&body,true,true,crate::mobility::Mobility::intact(true),&[wall],0,98,
        &nav::vehicle::Rubble::new(),&Default::default());
    assert!(!m.blocked,"a clear forward tangent was discarded with the blocked component");
    assert_eq!(m.pos[0],Fx::from_int(700));
    assert!(m.pos[2]>Fx::from_int(800));
    assert!(m.drive.vel>Fx::ZERO && m.drive.vel<=Fx::from_int(m.speed));
    assert!(Obstacle::of(&m,&body).penetration(&wall)<=HULL_CONTACT_SLOP);
    assert_eq!(m.path,vec![[1100,1100]],"dynamic avoidance replaced the route");
}

#[test]
fn a_tank_drives_across_a_supported_one_cell_ditch() {
    struct Ditch;
    impl voxel::Generator for Ditch {
        fn material(&self,x:u32,y:u32,_:u32)->u16 {
            u16::from(y<if x==150 {4} else {16})*2
        }
    }
    let w=World::new(512,128,256,65536,Box::new(Ditch));
    w.prepare_navigation([4,5]);
    let u=super::super::RangeUnit::of_kind(RangeUnitKind::Tank,[110,16,128]);
    let body=u.body;
    let mut m=u.motion;
    m.queue_move(&w,[280,128]);
    for tick in 0..180 {
        m.allow_start(true);
        m.step(&w,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,
            &nav::vehicle::Rubble::new(),&Default::default());
        assert!(m.pos[1].sub(Fx::from_int(16)).abs()<Fx::ONE,
            "supported track fell into a one-cell ditch at {tick}: {:?}",m.pos);
        if m.destination.is_none(){break;}
    }
    assert!(m.destination.is_none(),"supported ditch stranded tank at {:?}, {:?}",m.pos,m.path);
}

#[test]
fn spider_escapes_breached_redoubt_pocket_between_wrecks_and_debris() {
    struct RedoubtSector;
    impl voxel::Generator for RedoubtSector {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if y < 16 {
                return 1;
            }
            // Exact Training Battle redoubt wall & steel T-mast geometry shifted by (-3300, -1900).
            if (400..416).contains(&x) && (230..310).contains(&z) && y < 58 {
                return 2;
            }
            if (400..416).contains(&x) && (360..440).contains(&z) && y < 58 {
                return 2;
            }
            if (400..416).contains(&x) && (310..360).contains(&z) && y < 29 {
                return 2;
            }
            if (690..700).contains(&x) && (700..710).contains(&z) && y < 118 {
                return 3;
            }
            if (660..730).contains(&x) && (694..716).contains(&z) && (102..110).contains(&y) {
                return 3;
            }
            0
        }
    }
    let w = World::new(1280, 192, 1024, 65536, Box::new(RedoubtSector));
    w.prepare_navigation([4, 5]);
    let mut rubble = nav::vehicle::Rubble::new();
    for x in 468..=482 {
        for z in 436..=452 {
            rubble.insert([x, z], 20);
        }
    }

    // Case 1: Dead Artillery + dead Strider wrecks & debris right against Spider's front/side legs.
    let spider = super::super::RangeUnit::of_kind(RangeUnitKind::Spider, [536, 16, 476]);
    let mut dead_arty = super::super::RangeUnit::of_kind(RangeUnitKind::Artillery, [488, 16, 526]);
    let mut dead_strider = super::super::RangeUnit::of_kind(RangeUnitKind::Strider, [474, 16, 444]);
    dead_arty.status.alive = false;
    dead_strider.status.alive = false;
    let wrecks = [Obstacle::of_unit(&dead_arty), Obstacle::of_unit(&dead_strider)];
    let body = spider.body;
    let mut m = spider.motion.clone();
    m.drive.head = -(3 * angle::FULL / 8);
    assert!(m.move_to(&w, [220, 420], &body, &wrecks, &rubble));
    for tick in 0..900 {
        m.allow_start(true);
        m.step(
            &w,
            &body,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &wrecks,
            tick,
            98,
            &rubble,
            &Default::default(),
        );
        for wr in &wrecks {
            assert!(
                Obstacle::of(&m, &body).penetration(wr) <= HULL_CONTACT_SLOP,
                "spider penetrated wreck obstacle at tick {tick}"
            );
        }
        if m.destination.is_none() {
            break;
        }
    }
    assert!(
        m.destination.is_none(),
        "spider wedged on dead wrecks near redoubt: pos={:?} path={:?} blocked={}",
        m.pos,
        m.path,
        m.blocked
    );

    // Case 2: Live parked hulls flanking Spider beside the redoubt wall — Spider must still
    // un-wedge omnidirectionally without corner-camming and reach its goal across the sector.
    let live_arty = super::super::RangeUnit::of_kind(RangeUnitKind::Artillery, [468, 16, 548]);
    let live_strider = super::super::RangeUnit::of_kind(RangeUnitKind::Strider, [462, 16, 412]);
    let live_hulls = [Obstacle::of_unit(&live_arty), Obstacle::of_unit(&live_strider)];
    let mut m_live = spider.motion;
    m_live.drive.head = angle::FULL / 8;
    assert!(m_live.move_to(&w, [860, 460], &body, &live_hulls, &rubble));
    for tick in 0..900 {
        m_live.allow_start(true);
        m_live.step(
            &w,
            &body,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &live_hulls,
            tick,
            98,
            &rubble,
            &Default::default(),
        );
        for h in &live_hulls {
            assert!(
                Obstacle::of(&m_live, &body).penetration(h) <= HULL_CONTACT_SLOP,
                "spider penetrated live hull at tick {tick}"
            );
        }
        if m_live.destination.is_none() {
            break;
        }
    }
    assert!(
        m_live.destination.is_none(),
        "spider wedged between live hulls & redoubt: pos={:?} path={:?} esc={}",
        m_live.pos,
        m_live.path,
        m_live.escape
    );
}

#[test]
fn four_walker_morphologies_cross_pillared_plaza_cleanly() {
    use crate::blast::{
        battle::{
            commands::{BattleLifecycle, Command},
            Order,
        },
        BlastRange,
    };
    let layout = modding::range::RangeLayout::from_ron(
        r#"(
            size: (1024, 464, 1024),
            ground_level: 16,
            battle: true,
            laboratory: true,
            gun_point: true,
            idle_enemies: true,
            gun: (96, 24, 512),
            target: (512, 24, 512),
            airburst_on_target: true,
            clear_min: (1, 1),
            clear_max: (1023, 1023),
            units: [
                (kind: Walker04, allied: true, at: (224, 16, 512)),
                (kind: Spider, allied: true, at: (832, 16, 512)),
                (kind: Commander, allied: true, at: (512, 16, 176)),
                (kind: Strider, allied: true, at: (512, 16, 848)),
            ],
            unit_yaws: [0, 2, 1, 3],
            shields: [],
            power_milli: [500, 1000, 2000, 4000],
            unit_resistance: 180,
            blocks: [
                (min: (440, 16, 440), max: (460, 36, 460), material: 2),
                (min: (564, 16, 440), max: (584, 36, 460), material: 2),
                (min: (440, 16, 564), max: (460, 36, 584), material: 2),
                (min: (564, 16, 564), max: (584, 36, 584), material: 2),
            ],
        )"#,
    )
    .expect("crossing layout");
    let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
        "../../../data/explosion.ron"
    ))
    .expect("explosion");
    let mut sim = BlastRange::with_layout(cfg, layout).expect("sim");
    let _ = sim.set_physics_workers(1);
    let _ = sim.set_navigation_workers(1);
    let _ = sim.execute_command(Command::BattleLifecycle(BattleLifecycle::FreeControl));
    let goals = [[784, 512], [208, 512], [512, 848], [512, 176]];
    for (actor, to) in goals.into_iter().enumerate() {
        let _ = sim.execute_command(Command::Order {
            actor,
            order: Order::Move,
            destination: Some(to),
        });
    }
    let mut trace_u0 = Vec::new();
    for tick in 0..900 {
        sim.step();
        if tick % 20 == 0 || sim.units[0].motion.escape_left > 0 {
            let m = &sim.units[0].motion;
            trace_u0.push(format!(
                "t={tick} pos=({},{},{}) path={:?} cur={} hunt={} coarse={} blk={} bt={} esc={}/{} nr={} dry={}",
                m.pos[0].to_int_trunc(),
                m.pos[1].to_int_trunc(),
                m.pos[2].to_int_trunc(),
                m.path,
                m.cursor,
                m.hunt.is_some(),
                m.coarse.is_some(),
                m.blocked,
                m.blocked_ticks,
                m.escape,
                m.escape_left,
                m.needs_recovery,
                m.dry,
            ));
        }
        if sim
            .units
            .iter()
            .take(4)
            .all(|u| u.motion.destination.is_none())
        {
            break;
        }
    }
    for (idx, goal) in goals.into_iter().enumerate() {
        let m = &sim.units[idx].motion;
        let dx = m.pos[0].sub(Fx::from_int(goal[0]));
        let dz = m.pos[2].sub(Fx::from_int(goal[1]));
        let arrived = m.destination.is_none()
            || dx.mul(dx).add(dz.mul(dz)) <= Fx::from_int(25 * 25);
        assert!(
            arrived,
            "u{idx} ({:?}) did not finish walk-crossing: pos=({},{},{}) goal={goal:?}\nu0 trace:\n{}",
            sim.units[idx].kind,
            m.pos[0].to_int_trunc(),
            m.pos[1].to_int_trunc(),
            m.pos[2].to_int_trunc(),
            trace_u0.join("\n")
        );
    }
}

#[test]
fn tracked_hulls_bypass_power_plant_from_nose_contact_without_recollision_loop() {
    struct Flat;
    impl voxel::Generator for Flat {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            u16::from(y < 16)
        }
    }
    let mut w = World::new(1536, 192, 1536, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    // Concrete foundation pad under PowerPlantT1 invalidates prepared_floor_tile
    // just like player-constructed buildings in live skirmish, forcing multi-tick
    // oriented Hunt instead of the synchronous flat_hull_detour shortcut.
    for z in 776..=824 {
        for x in 716..=884 {
            w.queue_edit(voxel::Edit::put(x, 15, z, 2));
        }
    }
    while w.queued() > 0 {
        w.flush();
    }
    let plant = super::super::RangeUnit::of_kind(RangeUnitKind::PowerPlantT1, [800, 16, 800]);
    let mut plant_obs = Obstacle::of_unit(&plant);
    plant_obs.moving = false;
    let obstacles = [plant_obs];
    let rubble = nav::vehicle::Rubble::new();
    let changed = nav::vehicle::Changed::everywhere();
    let unchanged = nav::vehicle::Changed::default();

    for kind in [
        RangeUnitKind::Tank,
        RangeUnitKind::Artillery,
        RangeUnitKind::Crawler,
    ] {
        // Case A: parked 20 units clear of PowerPlantT1's short end — must hold
        // during pending Hunt, pivot on tracks, and bypass with zero collisions/escapes.
        let sample = super::super::RangeUnit::of_kind(kind, [700, 16, 800]);
        let own_half = Obstacle::of_unit(&sample).half;
        let own_half_x = own_half[0].to_int_trunc();
        let own_half_z = own_half[1].to_int_trunc();
        let plant_half_x = plant_obs.half[0].to_int_trunc();
        let plant_half_z = plant_obs.half[1].to_int_trunc();
        let goal = [
            800 + plant_half_x + own_half_x + 32,
            800 - plant_half_z - own_half_z - 24,
        ];
        let near_x = 800 - plant_half_x - own_half_x - 20;
        let u_near = super::super::RangeUnit::of_kind(kind, [near_x, 16, 800]);
        let body = u_near.body;
        let mut m_near = u_near.motion;
        m_near.drive.head = 0;
        assert!(m_near.queue_move(&w, goal));
        let mut max_esc_near = 0;
        for tick in 0..720 {
            m_near.allow_start(true);
            m_near.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &obstacles,
                tick,
                98,
                &rubble,
                if tick == 0 { &changed } else { &unchanged },
            );
            max_esc_near = max_esc_near.max(m_near.escape);
            assert!(
                Obstacle::of(&m_near, &body).penetration(&plant_obs) <= HULL_CONTACT_SLOP,
                "{kind:?} penetrated PowerPlantT1 at tick {tick}"
            );
            if m_near.destination.is_none() {
                break;
            }
        }
        assert!(
            m_near.destination.is_none(),
            "{kind:?} near PowerPlantT1 never arrived: pos={:?} path={:?} esc={max_esc_near}",
            m_near.pos,
            m_near.path
        );
        assert_eq!(
            max_esc_near, 0,
            "{kind:?} parked 20u from PowerPlantT1 crashed into it instead of pivoting onto detour"
        );

        // Case B: already nose-wedged flush against PowerPlantT1's short end
        // (exact user screenshot state) — must reverse once, hold clear while
        // Hunt plans, pivot on tracks, and bypass without re-colliding.
        let flush_x = 800 - plant_half_x - own_half_x;
        let u_flush = super::super::RangeUnit::of_kind(kind, [flush_x, 16, 800]);
        let mut m_flush = u_flush.motion;
        m_flush.drive.head = 0;
        assert!(m_flush.queue_move(&w, goal));
        let max_allowed_escapes = 1;
        let mut flush_escapes_started = 0;
        let mut finished_first_escape = false;
        let mut max_flush_post_blocked = 0;
        for tick in 0..960 {
            let prev_left = m_flush.escape_left;
            m_flush.allow_start(true);
            m_flush.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &obstacles,
                tick,
                98,
                &rubble,
                if tick == 0 { &changed } else { &unchanged },
            );
            if prev_left == 0 && m_flush.escape_left > 0 {
                flush_escapes_started += 1;
            }
            if flush_escapes_started >= max_allowed_escapes && m_flush.escape_left == 0 {
                finished_first_escape = true;
            }
            if finished_first_escape {
                max_flush_post_blocked = max_flush_post_blocked.max(m_flush.blocked_ticks);
            }
            assert!(
                Obstacle::of(&m_flush, &body).penetration(&plant_obs) <= HULL_CONTACT_SLOP,
                "{kind:?} penetrated PowerPlantT1 from flush start at tick {tick}"
            );
            if m_flush.destination.is_none() {
                break;
            }
        }
        assert!(
            m_flush.destination.is_none(),
            "{kind:?} nose-flush against PowerPlantT1 looped instead of bypassing: pos={:?} path={:?} esc={flush_escapes_started}",
            m_flush.pos,
            m_flush.path
        );
        assert!(
            flush_escapes_started <= max_allowed_escapes,
            "{kind:?} repeated escape cycle ({flush_escapes_started}) instead of bypassing cleanly"
        );
        assert!(
            max_flush_post_blocked < m_flush.navigation.recovery_ticks / 2,
            "{kind:?} stalled against PowerPlantT1 after reversing (blocked_ticks={max_flush_post_blocked})"
        );

        // Case C: nose-pinned at the HULL_CONTACT_SLOP limit (flush_x + 1) after
        // ramming PowerPlantT1 head-on, where every in-place turn is refused so
        // the hull MUST execute an astern escape, hold clear while Hunt plans,
        // pivot on tracks, and bypass without driving back into PowerPlantT1.
        let pinned_x = flush_x + 1;
        let u_pinned = super::super::RangeUnit::of_kind(kind, [pinned_x, 16, 800]);
        let mut m_pinned = u_pinned.motion;
        m_pinned.drive.head = 0;
        assert!(m_pinned.queue_move(&w, goal));
        let mut pinned_escapes_started = 0;
        let mut finished_pinned_escape = false;
        let mut max_post_escape_blocked = 0;
        for tick in 0..960 {
            let prev_left = m_pinned.escape_left;
            m_pinned.allow_start(true);
            m_pinned.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &obstacles,
                tick,
                98,
                &rubble,
                if tick == 0 { &changed } else { &unchanged },
            );
            if prev_left == 0 && m_pinned.escape_left > 0 {
                pinned_escapes_started += 1;
            }
            if pinned_escapes_started >= max_allowed_escapes && m_pinned.escape_left == 0 {
                finished_pinned_escape = true;
            }
            if finished_pinned_escape {
                max_post_escape_blocked = max_post_escape_blocked.max(m_pinned.blocked_ticks);
            }
            assert!(
                Obstacle::of(&m_pinned, &body).penetration(&plant_obs) <= HULL_CONTACT_SLOP,
                "{kind:?} penetrated PowerPlantT1 from pinned start at tick {tick}"
            );
            if m_pinned.destination.is_none() {
                break;
            }
        }
        assert!(
            m_pinned.destination.is_none(),
            "{kind:?} pinned against PowerPlantT1 looped instead of bypassing: pos={:?} path={:?} esc={pinned_escapes_started}",
            m_pinned.pos,
            m_pinned.path
        );
        assert!(
            (1..=max_allowed_escapes).contains(&pinned_escapes_started),
            "{kind:?} pinned against PowerPlantT1 had unexpected escapes ({pinned_escapes_started})"
        );
        assert!(
            max_post_escape_blocked < m_pinned.navigation.recovery_ticks / 2,
            "{kind:?} stalled against PowerPlantT1 after reversing (blocked_ticks={max_post_escape_blocked})"
        );
    }
}

#[test]
fn crawler_parallel_to_greben_with_borehole_ahead_backs_clear_without_oscillating() {
    struct Flat;
    impl voxel::Generator for Flat {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            u16::from(y < 16)
        }
    }
    let mut w = World::new(1536, 192, 1536, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    // Concrete pad under GrebenStorage plus an excavated 24-radius borehole
    // directly ahead of a Crawler parked parallel along GrebenStorage's long wall.
    for z in 716..=884 {
        for x in 620..=980 {
            w.queue_edit(voxel::Edit::put(x, 15, z, 2));
        }
    }
    let bore_r = i32::from(voxel::unit::CRAWLER_BORE_RADIUS);
    let (bore_x, bore_z) = (960i32, 684i32);
    for dz in -bore_r..=bore_r {
        for dx in -bore_r..=bore_r {
            if dx * dx + dz * dz <= bore_r * bore_r {
                for y in 2..16u32 {
                    w.queue_edit(voxel::Edit::dig((bore_x + dx) as u32, y, (bore_z + dz) as u32));
                }
            }
        }
    }
    while w.queued() > 0 {
        w.flush();
    }

    let greben = super::super::RangeUnit::of_kind(RangeUnitKind::GrebenStorage, [800, 16, 800]);
    let mut greben_obs = Obstacle::of_unit(&greben);
    greben_obs.moving = false;
    let obstacles = [greben_obs];
    let rubble = nav::vehicle::Rubble::new();
    let changed = nav::vehicle::Changed::everywhere();
    let unchanged = nav::vehicle::Changed::default();

    // Crawler sits 4 units off GrebenStorage's -Z side wall (Z = 800 - 80 - 40 - 4 = 676),
    // deep along the 352-unit wall at X = 830 facing +X right into the borehole at X = 960.
    let crawler = super::super::RangeUnit::of_kind(RangeUnitKind::Crawler, [830, 16, 676]);
    let body = crawler.body;
    let mut m = crawler.motion;
    m.drive.head = 0;
    let goal = [1120, 800];
    assert!(m.queue_move(&w, goal));

    let mut forward_escape_ticks = 0u32;
    for tick in 0..1400 {
        m.allow_start(true);
        m.step(
            &w,
            &body,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &obstacles,
            tick,
            98,
            &rubble,
            if tick == 0 { &changed } else { &unchanged },
        );
        if m.escape_left > 0 && m.drive.vel > Fx::ZERO {
            forward_escape_ticks += 1;
        }
        assert!(
            Obstacle::of(&m, &body).penetration(&greben_obs) <= HULL_CONTACT_SLOP,
            "Crawler penetrated GrebenStorage at tick {tick}"
        );
        if m.destination.is_none() {
            break;
        }
    }
    assert_eq!(
        forward_escape_ticks, 0,
        "Crawler drove forward back toward the borehole during escape ({forward_escape_ticks} ticks)"
    );
    assert!(
        m.destination.is_none(),
        "Crawler failed to back clear of GrebenStorage + borehole and reach goal: pos={:?} path={:?} esc={:?}",
        m.pos,
        m.path,
        m.recovery_state()
    );
}

#[test]
fn spider_and_strider_bypass_friendly_turret_emplacements_on_battle_world_road() {
    use crate::blast::{battle::Order, BlastRange};
    use modding::explosion::ExplosionConfig;
    use modding::range::{RangeLayout, RangeUnitDef};

    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let editor =
        modding::range::RangeEditor::from_ron(include_str!("../../../data/range-editor.ron"))
            .unwrap();
    let level = layout
        .ground_level
        .max(crate::blast::FLOOR + editor.subsoil_units);
    layout = layout.with_ground_level(level).unwrap();
    let mut preset = modding::range_skirmish::WorldBattle::from_ron(include_str!(
        "../../../data/battle-world.ron"
    ))
    .unwrap();
    let dy = layout.ground_level - crate::blast::FLOOR;
    for b in &mut preset.blocks {
        b.min[1] += dy;
        b.max[1] += dy;
    }
    layout.blocks.retain(|b| !preset.blocks.contains(b));
    layout.blocks.extend(preset.blocks);
    layout.battle = true;
    layout.idle_enemies = false;
    layout.unit_yaws.clear();
    if let Some(c) = &mut layout.course {
        c.patrols.clear();
    }
    layout.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [5120, 80, 5850],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Spider,
            allied: true,
            at: [8640, 80, 8200],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            allied: true,
            at: [8860, 80, 8390],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            allied: true,
            at: [8200, 80, 7400],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::ArtilleryTurretT2,
            allied: true,
            at: [8120, 80, 7830],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::TurretT2,
            allied: true,
            at: [8270, 80, 7670],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            allied: true,
            at: [8500, 80, 8350],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            allied: true,
            at: [7920, 80, 7330],
            weapon: None,
        },
    ];
    let mut r = BlastRange::with_layout(
        ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap(),
        layout,
    )
    .unwrap();
    r.set_physics_workers(4);
    r.set_navigation_workers(4);
    r.start_battle().unwrap();
    assert!(r.battle_order(1, Order::Attack(0), None));
    assert!(r.battle_order(2, Order::Move, Some([8140, 8310])));
    assert!(r.battle_order(3, Order::Move, Some([6240, 6597])));
    let turret_ids = [4usize, 5, 6, 7];
    for step in 1..=1300u32 {
        r.step();
        let turrets: Vec<_> = turret_ids
            .into_iter()
            .map(|tid| Obstacle::of(&r.units[tid].motion, &r.units[tid].body))
            .collect();
        for id in [1usize, 2, 3] {
            let own = Obstacle::of(&r.units[id].motion, &r.units[id].body);
            for (t_idx, t_obs) in turrets.iter().enumerate() {
                let pen = own.penetration(t_obs);
                assert!(
                    pen <= HULL_CONTACT_SLOP,
                    "step={step} walker id={id} ({:?}) penetrated turret idx={t_idx} by {pen:?}",
                    r.units[id].kind
                );
            }
        }
    }
    let spider_pos = r.units[1].motion.pos.map(Fx::to_int_trunc);
    let strider_se_pos = r.units[2].motion.pos.map(Fx::to_int_trunc);
    let strider_nw_pos = r.units[3].motion.pos.map(Fx::to_int_trunc);
    assert!(
        spider_pos[0] < 8010,
        "Spider failed to bypass friendly ArtilleryTurretT2 at [8120, 7830]: pos={spider_pos:?} rec={:?}",
        r.units[1].motion.recovery_state()
    );
    assert!(
        strider_se_pos[0] < 7000,
        "SE Strider failed to bypass friendly TurretT1 at [8500, 8350]: pos={strider_se_pos:?} rec={:?}",
        r.units[2].motion.recovery_state()
    );
    assert!(
        strider_nw_pos[0] < 5600,
        "NW Strider failed to bypass friendly TurretT1 at [7920, 7330]: pos={strider_nw_pos:?} rec={:?}",
        r.units[3].motion.recovery_state()
    );
}

#[test]
fn non_omnidirectional_walkers_recover_when_nose_in_against_stationary_turret() {
    let w = World::new(1600, 64, 1600, 65536, Box::new(Flat));
    w.prepare_navigation([4, 5]);
    let rubble = nav::vehicle::Rubble::new();
    let changed = nav::vehicle::Changed::default();
    for kind in [
        RangeUnitKind::Spider,
        RangeUnitKind::Strider,
        RangeUnitKind::Walker04,
        RangeUnitKind::Commander,
        RangeUnitKind::Tank,
    ] {
        let turret_u = super::super::RangeUnit::of_kind(RangeUnitKind::ArtilleryTurretT2, [800, 16, 800]);
        let turret = Obstacle::of(&turret_u.motion, &turret_u.body);
        let others = [turret];
        let mut u = super::super::RangeUnit::of_kind(kind, [960, 16, 800]);
        let own0 = Obstacle::of(&u.motion, &u.body);
        // Place nose-in along -X just outside contact slop, well inside turning diagonal.
        let nose_gap = turret.half[0].add(own0.half[0]).add(Fx::from_int(3));
        u.motion.pos[0] = Fx::from_int(800).add(nose_gap);
        u.motion.pos[2] = Fx::from_int(806);
        u.motion.drive.head = angle::HALF;
        let goal = [520, 800];
        assert!(u.motion.queue_move(&w, goal));
        let mut reached = false;
        for tick in 0..1600u32 {
            u.motion.allow_start(true);
            u.motion.step(
                &w,
                &u.body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &others,
                tick,
                98,
                &rubble,
                &changed,
            );
            let cur_obs = Obstacle::of(&u.motion, &u.body);
            assert!(
                cur_obs.penetration(&turret) <= HULL_CONTACT_SLOP,
                "{kind:?} penetrated turret at tick {tick}: {:?}",
                cur_obs.penetration(&turret)
            );
            let dx = u.motion.pos[0].sub(Fx::from_int(goal[0]));
            let dz = u.motion.pos[2].sub(Fx::from_int(goal[1]));
            if dx.mul(dx).add(dz.mul(dz)) <= Fx::from_int(48 * 48) {
                reached = true;
                break;
            }
        }
        assert!(
            reached,
            "{kind:?} got stuck nose-in against turret: pos={:?} path={:?} rec={:?} blk={} bt={}",
            u.motion.pos.map(Fx::to_int_trunc),
            u.motion.path,
            u.motion.recovery_state(),
            u.motion.blocked,
            u.motion.blocked_ticks
        );
    }
}
