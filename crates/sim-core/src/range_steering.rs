//! Bounded steering preview. No persistent geometry or route cache.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Steering {
    pub delta: [Fx; 2],
    pub way: i32,
    pub alignment: Fx,
    pub passed: bool,
    pub rounded: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::RangeUnitKind;

    struct Flat;
    impl voxel::Generator for Flat {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            if y < 16 {
                2
            } else {
                0
            }
        }
    }
    fn world() -> World {
        let w = World::new(640, 64, 640, 100000, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        w
    }
    fn motion(kind: RangeUnitKind, body: &UnitBody, path: Vec<[i32; 2]>) -> Motion {
        let mut m = Motion::new([100, 16, 180], kind, body);
        m.enabled = true;
        m.destination = path.last().copied();
        m.path = path;
        m
    }
    fn step(m: &mut Motion, w: &World, b: &UnitBody, tick: u32) {
        m.allow_start(false);
        m.step(
            w,
            b,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &[],
            tick,
            98,
            &nav::vehicle::Rubble::new(),
            &Default::default(),
        );
    }
    fn finish(m: &mut Motion, w: &World, b: &UnitBody) -> (u32, u32) {
        let mut stopped_turns = 0;
        for tick in 0..3000 {
            let head = m.drive.head;
            step(m, w, b, tick);
            assert!(
                m.drive.vel <= Fx::from_int(m.speed),
                "speed limit increased"
            );
            assert!(!m.blocked, "a clear rounded route hit terrain");
            if m.drive.head != head && m.drive.vel <= Fx::ONE {
                stopped_turns += 1;
            }
            if m.destination.is_none() {
                return (tick + 1, stopped_turns);
            }
        }
        panic!(
            "route did not finish: {:?} {:?} cursor={}",
            m.pos, m.drive, m.cursor
        );
    }

    #[test]
    fn checked_corner_brakes_for_continuation_but_final_point_still_stops() {
        let at = [Fx::from_int(280), Fx::from_int(180)];
        let corner = [Fx::from_int(20), Fx::ZERO];
        assert_eq!(
            braking_distance(at, corner, Some([300, 460]), true),
            Fx::from_int(28)
        );
        assert_eq!(
            braking_distance(at, corner, Some([300, 460]), false),
            Fx::from_int(20)
        );
        assert_eq!(braking_distance(at, corner, None, true), Fx::from_int(20));
        assert_eq!(
            braking_distance(
                [Fx::from_int(300), Fx::from_int(455)],
                [Fx::ZERO, Fx::from_int(5)],
                None,
                false
            ),
            Fx::from_int(5)
        );
    }

    #[test]
    fn curvature_regulation_preserves_straight_speed_and_caps_tight_bends() {
        let top = Fx::from_int(84);
        let turn_per_tick = 160 * angle::FULL / (360 * 20);
        assert_eq!(
            regulated_turn_speed([Fx::from_int(24), Fx::ZERO], 0, turn_per_tick, 20, 24, top),
            top
        );
        let tight = regulated_turn_speed(
            [Fx::from_int(10), Fx::from_int(14)],
            0,
            turn_per_tick,
            20,
            24,
            top,
        );
        assert!(tight < top && tight >= top.mul(Fx::from_ratio(35, 100)));
        let gentle_fillet = fillet_exit_speed(
            30 * angle::FULL / 360,
            24,
            turn_per_tick,
            20,
            top,
            Fx::from_ratio(25, 100),
        );
        let sharp_fillet = fillet_exit_speed(
            90 * angle::FULL / 360,
            12,
            turn_per_tick,
            20,
            top,
            Fx::from_ratio(25, 100),
        );
        assert_eq!(gentle_fillet, top);
        assert!(sharp_fillet < gentle_fillet && sharp_fillet >= top.mul(Fx::from_ratio(25, 100)));
    }

    #[test]
    fn open_corners_finish_sooner_without_raising_speed_or_stopping_to_turn() {
        let w = world();
        for (kind, body) in [
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Artillery, voxel::unit::artillery()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
        ] {
            for path in [
                vec![[300, 180], [300, 460]],
                vec![[300, 180], [480, 360]],
                vec![[260, 180], [300, 220], [340, 180], [500, 180]],
            ] {
                let mut flowing = motion(kind, &body, path);
                let mut pivoting = flowing.clone();
                pivoting.navigation.corner_lookahead_units = 0;
                let before = finish(&mut pivoting, &w, &body);
                let after = finish(&mut flowing, &w, &body);
                assert!(after.0 < before.0, "{kind:?}: {before:?} -> {after:?}");
                assert!(
                    after.1 <= before.1,
                    "{kind:?} rounded turn introduced stops: {before:?} -> {after:?}"
                );
            }
        }
    }

    #[test]
    fn nearby_unit_outside_turn_corridor_does_not_cancel_rolling_turn() {
        let w = world();
        let body = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &body, vec![[300, 180], [300, 460]]);
        m.pos[0] = Fx::from_int(280);
        m.drive.vel = Fx::from_int(20);
        let neighbour = Obstacle {
            height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(245), Fx::from_int(16), Fx::from_int(230)],
            head: 0,
            half: [Fx::from_int(8); 2],
            ..Obstacle::default()
        };
        assert!(
            m.moving_steering(
                &w,
                &body,
                &[neighbour],
                &nav::vehicle::Rubble::new(),
                0,
                Fx::ONE
            )
            .is_some(),
            "a neighbour away from the actual turn should not force a pivot"
        );
    }

    #[test]
    fn thin_neighbour_outside_actual_turn_does_not_force_a_pivot() {
        let w = world();
        let b = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &b, vec![[300, 180], [300, 460]]);
        m.pos[0] = Fx::from_int(280);
        m.drive.vel = Fx::from_int(20);
        let own = Obstacle::of(&m, &b);
        let radius = own.half[0]
            .mul(own.half[0])
            .add(own.half[1].mul(own.half[1]))
            .sqrt()
            .add(Fx::from_int(m.navigation.plan_margin));
        let neighbour = Obstacle {
            moving: false,
            height: Fx::ZERO,
            head: 0,
            pos: [
                Fx::from_int(220),
                Fx::from_int(16),
                Fx::from_int(224).add(radius),
            ],
            half: [Fx::from_int(100), Fx::from_int(5)],
            ..Obstacle::default()
        };
        assert!(
            m.moving_steering(
                &w,
                &b,
                &[neighbour],
                &nav::vehicle::Rubble::new(),
                0,
                Fx::ONE
            )
            .is_some(),
            "a long thin hull's bounding circle cancelled a clear turn"
        );
    }

    #[test]
    fn oriented_preview_keeps_every_sampled_circle_contact() {
        let radius = Fx::from_int(13);
        for head in [
            0,
            1234,
            angle::FULL / 8,
            angle::QUARTER,
            angle::HALF,
            angle::FULL - 1234,
        ] {
            let basis = [angle::cos(head), angle::sin(head)];
            let o = Obstacle {
                moving: false,
                height: Fx::ZERO,
                head,
                pos: [100, 16, 100].map(Fx::from_int),
                half: [50, 4].map(Fx::from_int),
                ..Obstacle::default()
            };
            for ax in [-60, -20, 0, 20, 60] {
                for az in [-60, -10, 0, 10, 60] {
                    let a = [100 + ax, 100 + az].map(Fx::from_int);
                    for bx in [-60, 0, 60] {
                        for bz in [-60, 0, 60] {
                            let b = [100 + bx, 100 + bz].map(Fx::from_int);
                            if near_preview_box(&o, basis, a, b, radius) {
                                continue;
                            }
                            for k in 0..=16 {
                                let t = Fx::from_ratio(k, 16);
                                let d = [0, 1]
                                    .map(|i| a[i].add(b[i].sub(a[i]).mul(t)).sub(o.pos[i * 2]));
                                let local = [
                                    d[0].mul(basis[0]).add(d[1].mul(basis[1])),
                                    d[1].mul(basis[0]).sub(d[0].mul(basis[1])),
                                ];
                                let gap =
                                    [0, 1].map(|i| local[i].abs().sub(o.half[i]).max(Fx::ZERO));
                                assert!(
                                    gap[0].mul(gap[0]).add(gap[1].mul(gap[1])) > radius.mul(radius),
                                    "missed contact {head} {ax} {az} {bx} {bz} {k}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_elevated_drone_does_not_cancel_a_ground_turn() {
        let w = world();
        let body = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &body, vec![[300, 180], [300, 460]]);
        m.pos[0] = Fx::from_int(280);
        m.drive.vel = Fx::from_int(20);
        let mut neighbour = Obstacle {
            height: Fx::from_int(10),
            moving: false,
            head: 0,
            pos: [Fx::from_int(300), Fx::from_int(16), Fx::from_int(200)],
            half: [Fx::from_int(8); 2],
            ..Obstacle::default()
        };
        let preview =
            |o| m.moving_steering(&w, &body, &[o], &nav::vehicle::Rubble::new(), 0, Fx::ONE);
        assert!(
            preview(neighbour).is_none(),
            "a hull in the turn must remain solid"
        );
        neighbour.pos[1] = Fx::from_int(500);
        assert!(
            preview(neighbour).is_some(),
            "the shadow of a drone stopped a ground turn"
        );
    }

    #[test]
    fn close_tank_column_turns_on_the_move_without_excess_overlap() {
        let w = world();
        let body = voxel::unit::tank();
        let mut group: Vec<_> = (0..3)
            .map(|i| {
                let z = 140 + i * 80;
                let x = 300 + i * 80;
                let mut m = motion(RangeUnitKind::Tank, &body, vec![[x, z], [x, z + 200]]);
                m.pos[2] = Fx::from_int(z);
                m
            })
            .collect();
        let mut moving_turn = [false; 3];
        let mut stopped_in_turn = [0; 3];
        let rubble = nav::vehicle::Rubble::new();
        for tick in 0..600 {
            let traffic: Vec<_> = group.iter().map(|m| Traffic::of(m, &body, true)).collect();
            for id in 0..group.len() {
                let others: Vec<_> = group
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != id)
                    .map(|(_, m)| Obstacle::of(m, &body))
                    .collect();
                let m = &mut group[id];
                let head = m.drive.head;
                m.set_traffic_hint(m.traffic_hint(
                    &body,
                    id,
                    &traffic,
                    crate::mobility::Mobility::intact(true),
                ));
                m.allow_start(false);
                m.step(
                    &w,
                    &body,
                    true,
                    true,
                    crate::mobility::Mobility::intact(true),
                    &others,
                    tick,
                    98,
                    &rubble,
                    &Default::default(),
                );
                moving_turn[id] |= m.drive.head != head && m.drive.vel > Fx::ONE;
                let angle = angle::diff(m.drive.head, 0).abs();
                if angle > angle::FULL / 36 && angle < angle::FULL * 2 / 9 && m.drive.vel <= Fx::ONE
                {
                    stopped_in_turn[id] += 1;
                }
                assert!(m.drive.vel.abs() <= Fx::from_int(m.speed));
                for other in &others {
                    assert!(Obstacle::of(m, &body).penetration(other) <= HULL_CONTACT_SLOP);
                }
            }
            if group.iter().all(|m| m.destination.is_none()) {
                break;
            }
        }
        assert!(
            group.iter().all(|m| m.destination.is_none()),
            "group did not finish its turn"
        );
        assert!(
            moving_turn.into_iter().all(|v| v),
            "some tanks did not turn while moving"
        );
        assert!(
            stopped_in_turn.into_iter().all(|v| v <= 2),
            "tanks stopped during the turn: {stopped_in_turn:?}"
        );
    }

    #[test]
    fn a_single_voxel_surface_variation_keeps_rolling_preview() {
        struct ShallowStep;
        impl voxel::Generator for ShallowStep {
            fn material(&self, x: u32, y: u32, _: u32) -> u16 {
                if y < 16 || (x >= 304 && y == 16) {
                    2
                } else {
                    0
                }
            }
        }
        let w = World::new(640, 64, 640, 100000, Box::new(ShallowStep));
        w.prepare_navigation([4, 5]);
        let body = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &body, vec![[300, 180], [300, 460]]);
        m.pos[0] = Fx::from_int(280);
        m.drive.vel = Fx::from_int(20);
        assert!(m
            .moving_steering(&w, &body, &[], &nav::vehicle::Rubble::new(), 0, Fx::ONE)
            .is_some());
    }

    #[test]
    fn modest_course_correction_keeps_existing_forward_momentum() {
        let w = world();
        let body = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &body, vec![[300, 250]]);
        m.navigation.corner_lookahead_units = 0;
        m.drive.vel = Fx::from_int(20);
        let before = m.pos;
        step(&mut m, &w, &body, 0);
        assert!(!m.blocked);
        assert!(m.pos[0] > before[0]);
        assert!(
            m.drive.vel > Fx::from_int(20),
            "small turn caused braking: {:?}",
            m.drive
        );
        assert!(m.drive.vel <= Fx::from_int(m.speed));
    }

    #[test]
    fn turn_preview_rejects_live_craters_walls_debris_and_parked_hulls() {
        let mut w = world();
        let body = voxel::unit::tank();
        let mut m = motion(RangeUnitKind::Tank, &body, vec![[300, 180], [300, 460]]);
        m.pos[0] = Fx::from_int(280);
        m.drive.vel = Fx::from_int(20);
        let mut debris = nav::vehicle::Rubble::new();
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_some());
        let parked = Obstacle {
            height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(300), Fx::from_int(16), Fx::from_int(210)],
            head: 0,
            half: [Fx::from_int(8); 2],
            ..Obstacle::default()
        };
        assert!(m
            .moving_steering(&w, &body, &[parked], &debris, 0, Fx::ONE)
            .is_none());
        debris.insert([284, 200], 35);
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_none());
        debris.remove(&[284, 200]);
        w.queue_edit(voxel::Edit::put(284, 16, 200, 2));
        w.flush();
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_none());
        w.prepare_navigation([4, 5]);
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_none());
        w.queue_edit(voxel::Edit::put(284, 16, 200, 0));
        w.flush();
        w.prepare_navigation([4, 5]);
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_some());
        for y in 0..16 {
            w.queue_edit(voxel::Edit::put(284, y, 200, 0));
        }
        w.flush();
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_none());
        w.prepare_navigation([4, 5]);
        assert!(m
            .moving_steering(&w, &body, &[], &debris, 0, Fx::ONE)
            .is_none());
    }

    #[test]
    fn crushable_forest_keeps_moving_turns_but_not_hard_obstacles() {
        struct Forest;
        impl voxel::Generator for Forest {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 16 {
                    2
                } else if (200..380).contains(&x) && (100..400).contains(&z) && y < 40 {
                    4
                } else {
                    0
                }
            }
        }
        for (kind, body) in [
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Artillery, voxel::unit::artillery()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
        ] {
            let mut w = World::new(640, 64, 640, 100000, Box::new(Forest));
            w.prepare_navigation([4, 5]);
            let mut flowing = motion(kind, &body, vec![[300, 180], [300, 460]]);
            let mut pivoting = flowing.clone();
            pivoting.navigation.corner_lookahead_units = 0;
            let before = finish(&mut pivoting, &w, &body);
            let after = finish(&mut flowing, &w, &body);
            assert!(after.0 < before.0, "{kind:?}: {before:?}->{after:?}");
            assert!(after.1 < before.1, "forest still forces a standing turn");
            let mut m = motion(kind, &body, vec![[300, 180], [300, 460]]);
            m.pos[0] = Fx::from_int(280);
            m.drive.vel = Fx::from_int(20);
            let rubble = nav::vehicle::Rubble::new();
            assert!(m
                .moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                .is_some());
            w.queue_edit(voxel::Edit::put(284, 16, 200, 3));
            w.flush();
            assert!(m
                .moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                .is_none());
            w.prepare_navigation([4, 5]);
            assert!(m
                .moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                .is_none());
        }
    }

    #[test]
    fn reversal_keeps_its_pivot_and_a_mid_turn_snapshot_replays_exactly() {
        let w = world();
        let b = voxel::unit::tank();
        let mut a = motion(RangeUnitKind::Tank, &b, vec![[300, 180], [150, 180]]);
        for tick in 0..600 {
            step(&mut a, &w, &b, tick);
            if a.cursor > 0 {
                assert!(a.pos[0].sub(Fx::from_int(300)).abs() <= Fx::ONE);
                assert!(a.pos[2].sub(Fx::from_int(180)).abs() <= Fx::ONE);
                break;
            }
        }
        assert!(a.cursor > 0, "reversal never reached its checked pivot");
        let mut a = motion(RangeUnitKind::Tank, &b, vec![[300, 180], [300, 460]]);
        let mut tick = 0;
        while a.drive.head == 0 {
            step(&mut a, &w, &b, tick);
            tick += 1;
            assert!(tick < 300);
        }
        assert!(a.drive.vel > Fx::ONE);
        let mut saved = Blob::new();
        a.save(&mut saved);
        let mut restored = Motion::new([100, 16, 180], RangeUnitKind::Tank, &b);
        assert!(restored.load(&mut Scan::new(&saved.v)));
        for t in tick..tick + 400 {
            step(&mut a, &w, &b, t);
            step(&mut restored, &w, &b, t);
            let mut left = Blob::new();
            let mut right = Blob::new();
            a.save(&mut left);
            restored.save(&mut right);
            assert_eq!(left.v, right.v, "diverged at {t}");
        }
        assert!(a.destination.is_none());
    }

    #[test]
    fn right_hand_turn_wraps_heading_and_reaches_the_goal() {
        let w = world();
        for (kind, body) in [
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
        ] {
            let mut m = motion(kind, &body, vec![[300, 320], [300, 100]]);
            m.pos[2] = Fx::from_int(320);
            let mut old = m.clone();
            old.navigation.corner_lookahead_units = 0;
            assert!(finish(&mut m, &w, &body).0 < finish(&mut old, &w, &body).0);
        }
    }

    #[test]
    fn walkers_keep_moving_turns_on_continuous_slopes_and_light_rubble() {
        struct ObliqueRamp;
        impl voxel::Generator for ObliqueRamp {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let rise = ((x as i32 - 200).max(0) / 5 + (z as i32 - 140).max(0) / 6).clamp(0, 12);
                u16::from((y as i32) < 16 + rise) * 2
            }
        }
        let w = World::new(640, 192, 640, 100000, Box::new(ObliqueRamp));
        w.prepare_navigation([4, 5]);
        let mut rubble = nav::vehicle::Rubble::new();
        for (kind, body) in [
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
            (RangeUnitKind::Commander, voxel::unit::commander()),
        ] {
            let mut m = motion(kind, &body, vec![[300, 180], [300, 460]]);
            m.pos[0] = Fx::from_int(280);
            m.drive.vel = Fx::from_int(15);
            assert!(
                m.moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                    .is_some(),
                "{kind:?} refused sloped rounded steering"
            );
            rubble.insert([292, 192], 22);
            assert!(
                m.moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                    .is_some(),
                "{kind:?} refused walkable rubble rounded steering"
            );
            rubble.insert([292, 192], 140);
            assert!(
                m.moving_steering(&w, &body, &[], &rubble, 0, Fx::ONE)
                    .is_none(),
                "{kind:?} accepted impassable rubble wall"
            );
            rubble.remove(&[292, 192]);
        }
    }
}

/// Verify that every mixed 8x8 tile in `[lo_tile..hi_tile]` continues both its
/// low and high floor into at least one 8-connected prepared neighbour tile,
/// admitting continuous ridges/ramps while rejecting isolated sub-tile spikes or pits.
pub(super) fn continuous_prepared_slope(
    world: &World,
    lo_tile: [u32; 2],
    hi_tile: [u32; 2],
    fell: [voxel::store::Mat; 2],
) -> Option<u16> {
    let mut min_floor = u16::MAX;
    let tx_limit = world.nx.div_ceil(8);
    let tz_limit = world.nz.div_ceil(8);
    for tz in lo_tile[1]..hi_tile[1] {
        for tx in lo_tile[0]..hi_tile[0] {
            let [low, high] = world.prepared_floor_tile(tx, tz, fell)?;
            min_floor = min_floor.min(low);
            if low != high {
                let mut low_continued = false;
                let mut high_continued = false;
                for dz in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dz == 0 {
                            continue;
                        }
                        let nx = tx as i32 + dx;
                        let nz = tz as i32 + dz;
                        if nx >= 0
                            && nz >= 0
                            && (nx as u32) < tx_limit
                            && (nz as u32) < tz_limit
                        {
                            let [n_low, n_high] =
                                world.prepared_floor_tile(nx as u32, nz as u32, fell)?;
                            low_continued |= n_low <= low;
                            high_continued |= n_high >= high;
                        }
                    }
                }
                if !low_continued || !high_continued {
                    return None;
                }
            }
        }
    }
    (min_floor < u16::MAX).then_some(min_floor)
}

/// Bounded multi-pose `Probe` clearance check along a walker's rounded turn arc
/// or straight shortcut chord when a distant boulder/wall invalidates the conservative AABB.
#[allow(clippy::too_many_arguments)]
pub(super) fn walker_corridor_poses_clear(
    world: &World,
    yielding: &[voxel::store::Mat],
    rubble: &nav::vehicle::Rubble,
    shape: nav::vehicle::Shape,
    from: [Fx; 2],
    end: [Fx; 2],
    corner: Option<[Fx; 2]>,
    start_head: i32,
    end_head: i32,
    steps: i32,
) -> bool {
    let mut probe = nav::vehicle::Probe::with_yield(world, yielding).with_rubble(rubble);
    walker_corridor_poses_clear_with_probe(
        &mut probe, shape, from, end, corner, start_head, end_head, steps,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn walker_corridor_poses_clear_with_probe(
    probe: &mut nav::vehicle::Probe<'_>,
    shape: nav::vehicle::Shape,
    from: [Fx; 2],
    end: [Fx; 2],
    corner: Option<[Fx; 2]>,
    start_head: i32,
    end_head: i32,
    steps: i32,
) -> bool {
    let n = steps.max(2);
    let head_diff = angle::diff(end_head, start_head);
    let mut prev: Option<([Fx; 2], nav::vehicle::Pose)> = None;
    for k in 0..=n {
        let t = Fx::from_ratio(k, n);
        let pt = if let Some(c) = corner {
            let omt = Fx::ONE.sub(t);
            let w0 = omt.mul(omt);
            let w1 = Fx::from_int(2).mul(omt).mul(t);
            let w2 = t.mul(t);
            [0, 1].map(|a| from[a].mul(w0).add(c[a].mul(w1)).add(end[a].mul(w2)))
        } else {
            [0, 1].map(|a| from[a].add(end[a].sub(from[a]).mul(t)))
        };
        let head = if k == 0 {
            start_head
        } else if (corner.is_none() && shape.wide_high_belly()) || k == n {
            end_head
        } else {
            angle::norm(
                start_head
                    .wrapping_add(((i128::from(head_diff) * i128::from(t.raw())) >> 32) as i32),
            )
        };
        let pose = probe.pose_crush_flag(pt, head, shape);
        if pose.blocked != 0 || pose.tilt || (k > 0 && pose.steep) {
            return false;
        }
        if let Some((prev_pt, prev_pose)) = prev {
            if !TransitionProof::geometry(
                prev_pt,
                pt,
                prev_pose,
                pose,
                shape,
                TransitionPolicy::motor(shape, prev_pose.steep, k == 1),
            )
            .accepted()
            {
                return false;
            }
        }
        prev = Some((pt, pose));
    }
    if corner.is_some() {
        let half = Fx::from_ratio(1, 2);
        let mid = [0, 1].map(|a| from[a].add(end[a]).mul(half));
        let p0 = probe.pose_crush_flag(from, end_head, shape);
        let pm = probe.pose_crush_flag(mid, end_head, shape);
        let pe = probe.pose_crush_flag(end, end_head, shape);
        if pm.blocked != 0
            || pm.tilt
            || pm.steep
            || !TransitionProof::geometry(
                from,
                mid,
                p0,
                pm,
                shape,
                TransitionPolicy::motor(shape, p0.steep, true),
            )
            .accepted()
            || !TransitionProof::geometry(
                mid,
                end,
                pm,
                pe,
                shape,
                TransitionPolicy::motor(shape, pm.steep, false),
            )
            .accepted()
        {
            return false;
        }
    }
    true
}

/// A rounded waypoint has a verified continuation. Allow a short distance
/// beyond the preview, capped by the conservative bound to the next point.
pub(super) fn braking_distance(
    position: [Fx; 2],
    delta: [Fx; 2],
    next: Option<[i32; 2]>,
    rounded: bool,
) -> Fx {
    let preview = delta[0].abs().max(delta[1].abs());
    if !rounded {
        return preview;
    }
    next.map_or(preview, |p| {
        let next = Fx::from_int(p[0])
            .sub(position[0])
            .abs()
            .max(Fx::from_int(p[1]).sub(position[1]).abs());
        next.min(preview.add(Fx::from_int(8)))
    })
}

/// Inscribed quadratic-Bezier fillet speed ceiling (`sqrt`-free `Fx`):
/// `v_max = omega_max * d_c * cos^2(bend / 2) / sin(bend / 2)`.
pub(super) fn fillet_exit_speed(
    bend: i32,
    lookahead_units: i32,
    turn_per_tick: i32,
    ticks_per_sec: i32,
    speed: Fx,
    min_floor: Fx,
) -> Fx {
    const TAU: Fx = Fx::from_ratio(710, 113);
    if speed <= Fx::ZERO || lookahead_units <= 0 {
        return speed.max(Fx::ZERO);
    }
    let half_bend = bend.abs().min(angle::HALF - 2) / 2;
    let s = angle::sin(half_bend);
    if s <= Fx::from_ratio(1, 64) {
        return speed;
    }
    let c = angle::cos(half_bend).max(Fx::ZERO);
    let omega_max = Fx::from_ratio(
        turn_per_tick.max(1).saturating_mul(ticks_per_sec.max(1)),
        angle::FULL,
    )
    .mul(TAU);
    let dc = Fx::from_int(lookahead_units);
    let v_curv = omega_max.mul(dc).mul(c).mul(c).div(s);
    v_curv.min(speed).max(speed.mul(min_floor))
}

/// Regulated Pure-Pursuit squared-chord curvature speed ceiling (`sqrt`-free `Fx`):
/// `kappa = 2 * |e_y| / L_d^2` -> `v_curv = omega_max * L_d^2 / (2 * |e_y|)`.
pub(super) fn regulated_turn_speed(
    aim: [Fx; 2],
    head: i32,
    turn_per_tick: i32,
    ticks_per_sec: i32,
    lookahead_units: i32,
    speed: Fx,
) -> Fx {
    const TAU: Fx = Fx::from_ratio(710, 113);
    if speed <= Fx::ZERO {
        return Fx::ZERO;
    }
    let (hc, hs) = (angle::cos(head), angle::sin(head));
    let ey = aim[1].mul(hc).sub(aim[0].mul(hs)).abs();
    if ey <= Fx::from_ratio(1, 16) {
        return speed;
    }
    let min_l = Fx::from_int((lookahead_units / 2).max(6));
    let ld_sq = aim[0]
        .mul(aim[0])
        .add(aim[1].mul(aim[1]))
        .max(min_l.mul(min_l));
    let omega_max = Fx::from_ratio(
        turn_per_tick.max(1).saturating_mul(ticks_per_sec.max(1)),
        angle::FULL,
    )
    .mul(TAU);
    let v_curv = omega_max.mul(ld_sq).div(ey.mul(Fx::from_int(2)));
    v_curv.min(speed).max(speed.mul(Fx::from_ratio(35, 100)))
}

/// Conservative capsule around a preview leg. Only a neighbour close to
/// the actual leg can force a stop; the broad bounding rectangle alone is
/// far too large for a column of units driving in parallel.
fn near_preview_leg(p: [Fx; 2], a: [Fx; 2], b: [Fx; 2], radius: Fx) -> bool {
    let d = [b[0].sub(a[0]), b[1].sub(a[1])];
    let v = [p[0].sub(a[0]), p[1].sub(a[1])];
    let length2 = d[0].mul(d[0]).add(d[1].mul(d[1]));
    let t = if length2 <= Fx::ZERO {
        Fx::ZERO
    } else {
        v[0].mul(d[0])
            .add(v[1].mul(d[1]))
            .div(length2)
            .max(Fx::ZERO)
            .min(Fx::ONE)
    };
    let dx = v[0].sub(d[0].mul(t));
    let dz = v[1].sub(d[1].mul(t));
    dx.mul(dx).add(dz.mul(dz)) <= radius.mul(radius)
}

/// The swept circle of our hull versus the neighbour's oriented rectangle.
/// Its rectangle expanded by that circle is a conservative superset. A
/// separating axis proves clearance even when two bounding circles overlap.
pub(super) fn near_preview_box(o: &Obstacle, basis: [Fx; 2], a: [Fx; 2], b: [Fx; 2], radius: Fx) -> bool {
    let local = |p: [Fx; 2]| {
        let d = [p[0].sub(o.pos[0]), p[1].sub(o.pos[2])];
        [
            d[0].mul(basis[0]).add(d[1].mul(basis[1])),
            d[1].mul(basis[0]).sub(d[0].mul(basis[1])),
        ]
    };
    let a = local(a);
    let b = local(b);
    // Guard the fixed-point basis/projection rounding with one world unit.
    let half = o.half.map(|h| h.add(radius).add(Fx::ONE));
    if (0..2).any(|k| a[k].min(b[k]) > half[k] || a[k].max(b[k]) < half[k].neg()) {
        return false;
    }
    let dx = i128::from(b[0].raw()) - i128::from(a[0].raw());
    let dz = i128::from(b[1].raw()) - i128::from(a[1].raw());
    let side = dx
        .checked_mul(i128::from(a[1].raw()))
        .and_then(|v| {
            dz.checked_mul(i128::from(a[0].raw()))
                .and_then(|r| v.checked_sub(r))
        })
        .and_then(i128::checked_abs);
    let reach = dx
        .abs()
        .checked_mul(i128::from(half[1].raw()))
        .and_then(|v| {
            dz.abs()
                .checked_mul(i128::from(half[0].raw()))
                .and_then(|r| v.checked_add(r))
        });
    // Overflow means no proof; keep the previous conservative circle test.
    match (side, reach) {
        (Some(s), Some(r)) => s <= r,
        _ => true,
    }
}

impl Motion {
    #[cfg(test)]
    pub(super) fn moving_steering(
        &self,
        world: &World,
        body: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        straight_way: i32,
        straight_alignment: Fx,
    ) -> Option<Steering> {
        self.moving_steering_with_probe(
            world,
            body,
            others,
            rubble,
            straight_way,
            straight_alignment,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn moving_steering_with_probe(
        &self,
        world: &World,
        body: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        straight_way: i32,
        straight_alignment: Fx,
        ground: Option<&mut nav::vehicle::Probe<'_>>,
    ) -> Option<Steering> {
        let preview = Fx::from_int(self.navigation.corner_lookahead_units);
        let stopped_after_escape =
            self.rigs.is_empty() && self.escape > 0 && self.drive.vel <= Fx::ZERO;
        if preview <= Fx::ZERO || stopped_after_escape || self.drive.vel < Fx::ZERO || self.blocked
        {
            return None;
        }
        let p = [self.pos[0], self.pos[2]];
        let corner = self.path[self.cursor].map(Fx::from_int);
        let to = [0, 1].map(|a| corner[a].sub(p[a]));
        let extent = |d: [Fx; 2]| d[0].abs().max(d[1].abs());
        if (extent(to) > preview || self.cursor + 1 == self.path.len())
            && straight_alignment > Fx::from_ratio(self.alignment, 100)
        {
            return None;
        }
        let forward = if self.leg_side_guard {
            [angle::cos(straight_way), angle::sin(straight_way)]
        } else {
            [angle::cos(self.drive.head), angle::sin(self.drive.head)]
        };
        let dot = |a: [Fx; 2], b: [Fx; 2]| a[0].mul(b[0]).add(a[1].mul(b[1]));
        let mut aim = corner;
        let mut passed = false;
        let mut rounded = false;
        let mut leg_way_opt: Option<i32> = None;
        if extent(to) <= preview {
            if let Some(next) = self.path.get(self.cursor + 1) {
                let next = next.map(Fx::from_int);
                let leg = [0, 1].map(|a| next[a].sub(corner[a]));
                let length = extent(leg);
                // Reversals retain their checked pivot. A rounded corner is
                // consumed only once it falls behind the moving hull.
                let non_reversal = if self.leg_side_guard {
                    self.cursor == 0 || {
                        let prev = self.path[self.cursor - 1].map(Fx::from_int);
                        dot([0, 1].map(|a| corner[a].sub(prev[a])), leg) >= Fx::ZERO
                    }
                } else {
                    dot(leg, forward) >= Fx::ZERO
                };
                if length > Fx::ZERO && non_reversal {
                    let along_leg_passed = dot(to, leg) <= Fx::ZERO
                        && dot([0, 1].map(|a| next[a].sub(p[a])), leg) > Fx::ZERO;
                    passed = if self.leg_side_guard {
                        along_leg_passed
                    } else {
                        (dot(to, forward) <= Fx::ZERO
                            && dot([0, 1].map(|a| next[a].sub(p[a])), forward) > Fx::ZERO)
                            || (!self.rigs.is_empty()
                                && extent(to) <= Fx::from_int(self.navigation.cell_units + 2)
                                && along_leg_passed)
                    };
                    let lead = preview.min(length.div(Fx::from_int(2)));
                    aim = [0, 1].map(|a| corner[a].add(leg[a].mul(lead.div(length))));
                    rounded = !passed;
                    leg_way_opt = Some(angle::atan2(leg[1].raw(), leg[0].raw()));
                }
            }
        }
        let delta = [0, 1].map(|a| aim[a].sub(p[a]));
        let length = extent(delta);
        if length <= Fx::ZERO {
            return None;
        }
        let way = if rounded || passed {
            angle::atan2(delta[1].raw(), delta[0].raw())
        } else {
            straight_way
        };
        let alignment = if rounded || passed {
            if self.leg_side_guard {
                let by_corner = angle::cos(angle::diff(way, straight_way));
                let by_leg =
                    leg_way_opt.map_or(Fx::from_int(-1), |lw| angle::cos(angle::diff(way, lw)));
                if passed {
                    by_leg
                } else {
                    by_corner.max(by_leg)
                }
            } else {
                angle::cos(angle::diff(way, self.drive.head))
            }
        } else {
            straight_alignment
        };
        if !rounded && !passed && alignment > Fx::from_ratio(self.alignment, 100) {
            return None;
        }
        if alignment <= Fx::from_ratio(self.navigation.moving_turn_alignment_pct, 100) {
            return None;
        }
        let lead = preview.min(length).div(length);
        let end = if rounded || passed {
            aim
        } else {
            [0, 1].map(|a| p[a].add(delta[a].mul(lead)))
        };
        let shape = self.shape(body);
        let reach = shape.half[0] + shape.half[1] + self.navigation.plan_margin;
        let coast = [0, 1].map(|a| p[a].add(forward[a].mul(preview)));
        let lo = [0, 1].map(|a| {
            let low = p[a].min(end[a]).min(coast[a]);
            (if rounded || passed {
                low.min(corner[a])
            } else {
                low
            })
            .to_int_trunc()
                - reach
        });
        let hi = [0, 1].map(|a| {
            let high = p[a].max(end[a]).max(coast[a]);
            (if rounded || passed {
                high.max(corner[a])
            } else {
                high
            })
            .to_int_trunc()
                + 1
                + reach
        });
        if (0..2)
            .any(|a| lo[a] + reach < EDGE || hi[a] - reach >= [world.nx, world.nz][a] as i32 - EDGE)
        {
            return None;
        }
        // Crushable trees do not require a pivot; the normal live pose still
        // prices/cuts vegetation on every step.
        if (0..2).any(|a| lo[a] < 0 || hi[a] >= [world.nx, world.nz][a] as i32) {
            return None;
        }
        if self.rigs.is_empty() {
            // A uniform tile may lie 10 cm above its neighbour. A mixed tile
            // still forces the exact route for tracked vehicles.
            let mut floor: Option<[u16; 2]> = None;
            for z in lo[1] as u32 / 8..=hi[1] as u32 / 8 {
                for x in lo[0] as u32 / 8..=hi[0] as u32 / 8 {
                    let [low, high] =
                        world.prepared_floor_tile(x, z, self.navigation.fell.materials)?;
                    let [min, max] = floor.map_or([low, high], |[a, b]| [a.min(low), b.max(high)]);
                    if low != high || max.saturating_sub(min) > 1 {
                        return None;
                    }
                    floor = Some([min, max]);
                }
            }
            if rubble.touches(lo, hi) {
                return None;
            }
        } else {
            let lo_tile = [lo[0] as u32 / 8, lo[1] as u32 / 8];
            let hi_tile = [hi[0] as u32 / 8 + 1, hi[1] as u32 / 8 + 1];
            let local_grade = self.coarse_local_grade || !self.rigs.is_empty();
            let tiles_clear = !rubble.touches(lo, hi)
                && world.prepared_floor_passage(
                    lo_tile,
                    hi_tile,
                    self.navigation.fell.materials,
                    local_grade,
                    shape.step,
                ) == Some(true)
                && continuous_prepared_slope(
                    world,
                    lo_tile,
                    hi_tile,
                    self.navigation.fell.materials,
                )
                .is_some();
            if !tiles_clear {
                let margin = self.navigation.plan_margin.max(0);
                let splay_legs = shape.half[0] < shape.support[0] || shape.half[1] < shape.support[1];
                let padded = nav::vehicle::Shape {
                    reach: if shape.span >= 2 && splay_legs { margin } else { 0 },
                    ..shape
                };
                let clear = match ground {
                    Some(probe) => walker_corridor_poses_clear_with_probe(
                        probe,
                        padded,
                        p,
                        end,
                        rounded.then_some(corner),
                        self.drive.head,
                        way,
                        4,
                    ),
                    None => walker_corridor_poses_clear(
                        world,
                        &self.yielding,
                        rubble,
                        padded,
                        p,
                        end,
                        rounded.then_some(corner),
                        self.drive.head,
                        way,
                        4,
                    ),
                };
                if !clear {
                    return None;
                }
            }
        }
        let own = Obstacle::of(self, body);
        let radius = |half: [Fx; 2]| half[0].mul(half[0]).add(half[1].mul(half[1])).sqrt();
        if others.iter().any(|o| {
            if !own.overlaps_obstacle(o) {
                return false;
            }
            let own_eff = own.effective_half(o);
            let o_eff = o.effective_half(&own);
            let own_radius = radius(own_eff).add(Fx::from_int(self.navigation.plan_margin));
            let broad_radius = o_eff[0].add(o_eff[1]);
            if !(0..2).all(|a| {
                let center = o.pos[a * 2];
                center.add(broad_radius) >= Fx::from_int(lo[a])
                    && center.sub(broad_radius) <= Fx::from_int(hi[a])
            }) {
                return false;
            }
            let center = [o.pos[0], o.pos[2]];
            let basis = [angle::cos(o.head), angle::sin(o.head)];
            let mut o_box = *o;
            o_box.half = o_eff;
            let mut circle = None;
            let mut near = |a, b| {
                // A moving neighbour may turn during this preview. Keep its
                // swept circle; the tighter rectangle proves static clearance.
                if !o.moving && !near_preview_box(&o_box, basis, a, b, own_radius) {
                    return false;
                }
                let clearance = *circle.get_or_insert_with(|| own_radius.add(radius(o_eff)));
                near_preview_leg(center, a, b, clearance)
            };
            near(p, end)
                || near(p, coast)
                || ((rounded || passed) && (near(p, corner) || near(corner, end)))
        }) {
            return None;
        }
        Some(Steering {
            delta,
            way,
            alignment,
            passed,
            rounded,
        })
    }
}
