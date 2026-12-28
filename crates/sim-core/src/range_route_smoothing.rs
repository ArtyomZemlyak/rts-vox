//! The corridor planner remains terrain-only. Test proposed shortcuts,
//! waypoint corrections and corner skips against the frozen obstacle slice
//! as well as the terrain profile before changing the route.
use super::*;

/// Frozen contacts for *new* route shortcuts. Borrow the positions already
/// collected for the tick. Terrain-only search, budget deferral and column
/// invalidation do not need a copied list of hulls.
#[derive(Clone, Copy, Default)]
pub(crate) struct RouteHulls<'a> {
    all: &'a [Obstacle],
    exclude: Option<usize>,
    gun: Option<&'a Obstacle>,
}

impl<'a> RouteHulls<'a> {
    pub(crate) fn frozen(
        all: &'a [Obstacle],
        id: usize,
        gun_id: usize,
        gun: Option<&'a Obstacle>,
    ) -> Self {
        Self {
            all,
            // Large debris follows the vehicle slots. Its first index may
            // coincide with the separate gun id, and it must stay visible.
            exclude: (id != gun_id).then_some(id),
            gun: gun.filter(|_| id != gun_id),
        }
    }

    fn others(self) -> impl Iterator<Item = &'a Obstacle> {
        self.all
            .iter()
            .enumerate()
            .filter_map(move |(idx, o)| (Some(idx) != self.exclude).then_some(o))
            .chain(self.gun)
    }

    pub(crate) fn fine_obstacles(self) -> Vec<Obstacle> {
        let mut out = Vec::with_capacity(self.all.len() + 1);
        out.extend(self.others().copied());
        out
    }

    fn accepts(self, own: &Obstacle, margin: i32, a: [i32; 2], b: [i32; 2]) -> bool {
        let a = a.map(Fx::from_int);
        let b = b.map(Fx::from_int);
        // A cheap world-axis bound precedes the fixed point box projection.
        let pad = Fx::from_int(margin);
        let reach = own.half[0]
            .add(own.half[1])
            .add(pad)
            .add(Fx::from_int(3))
            .mul(Fx::from_int(2));
        let blocks = |o: &Obstacle| {
            if o.moving {
                return false;
            }
            let limit = reach.add(o.half[0]).add(o.half[1]);
            if [0, 1].into_iter().any(|k| {
                let center = o.pos[k * 2];
                center < a[k].min(b[k]).sub(limit) || center > a[k].max(b[k]).add(limit)
            }) || !own.overlaps_obstacle(o)
            {
                return false;
            }
            let h = own.effective_half(o);
            let radius = h[0].mul(h[0]).add(h[1].mul(h[1])).sqrt().add(pad);
            let mut target = *o;
            target.half = o.effective_half(own);
            steering::near_preview_box(
                &target,
                [angle::cos(o.head), angle::sin(o.head)],
                a,
                b,
                radius,
            )
        };
        !self.others().any(blocks)
    }
}

impl Motion {
    pub(super) fn smooth_accepted_path(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) {
        self.smooth_corridor(
            w,
            b,
            rubble,
            RouteHulls {
                all: others,
                ..Default::default()
            },
        );
    }

    pub(super) fn smooth_corridor(
        &mut self,
        w: &World,
        b: &UnitBody,
        rubble: &nav::vehicle::Rubble,
        hulls: RouteHulls<'_>,
    ) {
        self.unsmoothed_plan = false;
        self.segment_proofs.clear();
        if self.cursor > 0 && self.cursor < self.path.len() {
            self.path.drain(..self.cursor);
            self.cursor = 0;
        }
        if self.path.len() < 2 {
            return;
        }
        let mut shape = self.shape(b);
        if !self.rigs.is_empty()
            && !shape.wide_high_belly()
            && (shape.half[0] < shape.support[0] || shape.half[1] < shape.support[1])
        {
            let pad = self.navigation.plan_margin;
            for a in 0..2 {
                shape.half[a] = shape.half[a].max(shape.support[a] + pad);
            }
        }
        let own = Obstacle::of(self, b);
        let margin = self.navigation.plan_margin;
        let cfg = self.coarse_config();
        let start = [self.pos[0], self.pos[2]];
        let under = self.underpass_ref;
        let actors_clear = |a, to| hulls.accepts(&own, margin, a, to);
        nav::vehicle::coarse::smooth_corridor_path_underpass(
            w,
            rubble,
            shape,
            cfg,
            under,
            start,
            &mut self.path,
            48,
            actors_clear,
        );

        if self.rigs.is_empty() || self.path.len() < 2 {
            return;
        }
        let clear = |a, to| {
            actors_clear(a, to)
                && nav::vehicle::coarse::corridor_segment_clear_underpass(
                    w, rubble, shape, cfg, under, a, to,
                )
        };
        self.sanitize_walker_waypoints(w, b, rubble, clear);
        self.skip_ankle_waypoints(clear);
    }

    fn sanitize_walker_waypoints(
        &mut self,
        w: &World,
        b: &UnitBody,
        rubble: &nav::vehicle::Rubble,
        clear: impl Fn([i32; 2], [i32; 2]) -> bool,
    ) {
        if self.rigs.is_empty() || self.path.is_empty() {
            return;
        }
        let shape = self.shape(b);
        if !shape.wide_high_belly() {
            return;
        }
        let check_hip_cliff = self.leg_side_guard && shape.half[1] >= 120;
        if !check_hip_cliff {
            return;
        }
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding)
            .with_rubble(rubble)
            .with_underpass_ref_opt(self.underpass_ref);
        let max_drop = shape.step + 4;
        let in_bounds = |p: [i32; 2]| {
            p[0] >= EDGE && p[1] >= EDGE && p[0] < w.nx as i32 - EDGE && p[1] < w.nz as i32 - EDGE
        };
        let has_hip_cliff = |p: [i32; 2], probe: &mut nav::vehicle::Probe<'_>| -> bool {
            let c_fl = probe.floor(p[0], p[1]);
            for [ox, oz] in [[-44, 0], [44, 0], [0, -44], [0, 44]] {
                let sx = (p[0] + ox).clamp(1, w.nx as i32 - 2);
                let sz = (p[1] + oz).clamp(1, w.nz as i32 - 2);
                if c_fl - probe.floor(sx, sz) > max_drop {
                    return true;
                }
            }
            false
        };
        let nudges = [
            [0, -16],
            [0, 16],
            [-16, 0],
            [16, 0],
            [0, -24],
            [0, 24],
            [-24, 0],
            [24, 0],
            [-16, -16],
            [16, -16],
            [-16, 16],
            [16, 16],
            [0, -32],
            [0, 32],
            [-32, 0],
            [32, 0],
        ];
        // The wide side guard keeps the rig at a fixed heading even when the
        // drive steers. Test that same pose, then both adjoining chords.
        let head = 0;
        let mut checks = 16;
        let last_idx = self.path.len() - 1;
        for i in self.cursor..last_idx {
            let wp = self.path[i];
            let refused = !in_bounds(wp)
                || probe
                    .geometry_pose(wp.map(Fx::from_int), head, shape)
                    .refused();
            if !refused && !has_hip_cliff(wp, &mut probe) {
                continue;
            }
            let prev = if i == self.cursor {
                [self.pos[0], self.pos[2]].map(Fx::to_int_trunc)
            } else {
                self.path[i - 1]
            };
            let next = self.path[i + 1];
            for [ox, oz] in nudges {
                let alt = [wp[0] + ox, wp[1] + oz];
                if in_bounds(alt)
                    && !probe
                        .geometry_pose(alt.map(Fx::from_int), head, shape)
                        .refused()
                    && !has_hip_cliff(alt, &mut probe)
                {
                    if checks == 0 {
                        return;
                    }
                    checks -= 1;
                    if clear(prev, alt) && clear(alt, next) {
                        self.path[i] = alt;
                        break;
                    }
                }
            }
        }
    }

    fn skip_ankle_waypoints(&mut self, clear: impl Fn([i32; 2], [i32; 2]) -> bool) {
        if self.rigs.is_empty() || self.drive.vel <= Fx::from_int(2) {
            return;
        }
        let here = [self.pos[0], self.pos[2]];
        let reach = Fx::from_int(self.navigation.cell_units + 6);
        let reach_sq = reach.mul(reach);
        let cap = self.cursor.saturating_add(8);
        while self.cursor + 1 < self.path.len() && self.cursor < cap {
            let wp0 = self.path[self.cursor].map(Fx::from_int);
            let wp1 = self.path[self.cursor + 1].map(Fx::from_int);
            let dx = here[0].sub(wp0[0]);
            let dz = here[1].sub(wp0[1]);
            let leg_x = wp1[0].sub(wp0[0]);
            let leg_z = wp1[1].sub(wp0[1]);
            if dx.mul(dx).add(dz.mul(dz)) > reach_sq
                || dx.mul(leg_x).add(dz.mul(leg_z)) < Fx::ZERO
                || !clear(here.map(Fx::to_int_trunc), self.path[self.cursor + 1])
            {
                break;
            }
            self.cursor += 1;
        }
        if self.cursor > 0 && self.cursor < self.path.len() {
            self.path.drain(..self.cursor);
            self.cursor = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::RangeUnitKind;

    struct Bench;
    impl voxel::Generator for Bench {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            u16::from(y < 16)
        }
    }

    #[test]
    fn borrowed_hulls_guard_shortcuts_without_changing_transit_priority() {
        let w = World::new(1024, 128, 1024, 100, Box::new(Bench));
        let body = voxel::unit::tank();
        let motion = Motion::new([280, 16, 280], RangeUnitKind::Tank, &body);
        let rubble = nav::vehicle::Rubble::new();
        let check = |hulls: RouteHulls<'_>| {
            let mut m = motion.clone();
            m.path = vec![[280, 740], [880, 740], [880, 880]];
            m.smooth_corridor(&w, &body, &rubble, hulls);
            assert_eq!(m.path.last(), Some(&[880, 880]));
            m.path.len()
        };
        let own = Obstacle::of(&motion, &body);
        let mut barrier = Obstacle {
            pos: [Fx::from_int(580), Fx::from_int(16), Fx::from_int(580)],
            half: [Fx::from_int(17); 2],
            moving: false,
            wreck: true,
            ..Obstacle::default()
        };
        assert_eq!(
            check(RouteHulls::frozen(&[own], 0, 1, None)),
            1,
            "self blocks its own start"
        );
        assert!(
            check(RouteHulls::frozen(&[own, barrier], 0, 2, None)) > 1,
            "a wreck on the diagonal"
        );
        assert!(
            check(RouteHulls::frozen(&[own], 0, 1, Some(&barrier))) > 1,
            "stationary gun"
        );
        assert_eq!(
            check(RouteHulls::frozen(&[], 0, 0, Some(&own))),
            1,
            "the gun is the moving unit"
        );
        let debris = [barrier];
        let contacts = RouteHulls::frozen(&debris, 0, 0, Some(&own));
        assert!(
            check(contacts) > 1,
            "a gun must still see the first debris slot"
        );
        let copied = contacts.fine_obstacles();
        assert_eq!(copied.len(), 1);
        assert!(copied[0].wreck);
        assert_eq!(copied[0].pos, barrier.pos);
        barrier.wreck = false;
        barrier.moving = true;
        assert_eq!(
            check(RouteHulls::frozen(&[own, barrier], 0, 2, None)),
            1,
            "moving contacts are handled by traffic"
        );
    }

    #[test]
    fn ankle_skip_checks_actual_chord_from_the_live_hull() {
        let body = voxel::unit::strider();
        let mut m = Motion::new([280, 16, 280], RangeUnitKind::Strider, &body);
        m.drive.vel = Fx::from_int(5);
        let corner = [278, 279];
        let final_wp = [880, 880];
        m.path = vec![corner, final_wp];
        m.skip_ankle_waypoints(|from, to| {
            assert_eq!(from, [280, 280]);
            assert_eq!(to, final_wp);
            false
        });
        assert_eq!(m.path, [corner, final_wp]);
        m.skip_ankle_waypoints(|_, _| true);
        assert_eq!(m.path, [final_wp]);
        assert_eq!(m.cursor, 0);
    }
}
