//! Local route repair after avoidance. Reads live geometry, no search or cache.
use super::*;

impl Motion {
    pub(in crate::blast) fn wants_visible_shortcut(&self) -> bool {
        self.flat_detours && self.enabled && self.pilot.is_none()
            && self.destination.is_some() && self.damage_detour.is_none() && !self.searching()
            && !self.blocked && !self.needs_recovery && self.escape_left == 0
            && self.cursor < self.path.len()
            && (self.partial_path || self.cursor + 1 < self.path.len())
    }

    /// Pure self+body precheck for [`Self::shorten_visible_route`] that never
    /// reads `others`, `world`, or `rubble`. When `false`, `shorten_visible_route`
    /// is guaranteed to return `false` before inspecting `others`, keeping the
    /// unit's `step_neighbor_region` local and parallel in `PreparedMotionStep`.
    pub(in crate::blast) fn can_attempt_visible_shortcut(&self, body: &UnitBody) -> bool {
        if !self.wants_visible_shortcut() {
            return false;
        }
        let goal = self.destination.unwrap();
        let from = [self.pos[0], self.pos[2]];
        let end = goal.map(Fx::from_int);
        let shape = self.shape(body);
        let range = self.navigation.global_min_distance.max(
            4 * (shape.half[0].max(shape.half[1]) + self.navigation.cell_units),
        );
        if (0..2).any(|a| end[a].sub(from[a]).abs() > Fx::from_int(range)) {
            return false;
        }
        let way = angle::atan2(end[1].sub(from[1]).raw(), end[0].sub(from[0]).raw());
        if !self.omnidirectional_walk()
            && angle::cos(angle::diff(way, self.drive.head))
                < angle::cos(self.navigation.recovery_turn_deg * angle::FULL / 360)
        {
            return false;
        }
        true
    }

    /// One bounded candidate: the current order, never a later queued order.
    /// Failure retains the usable route. The phase admits only a shared quota
    /// of these proofs, independently of its search-start quota.
    pub(in crate::blast) fn shorten_visible_route(&mut self, world: &World, body: &UnitBody,
        others: &[Obstacle], rubble: &nav::vehicle::Rubble) -> bool {
        if !self.can_attempt_visible_shortcut(body) { return false; }
        let goal = self.destination.unwrap();
        let from = [self.pos[0], self.pos[2]];
        let end = goal.map(Fx::from_int);
        let shape = self.shape(body);
        let way = angle::atan2(end[1].sub(from[1]).raw(), end[0].sub(from[0]).raw());
        let own = Obstacle::of(self, body);
        let radius = own.half[0].mul(own.half[0]).add(own.half[1].mul(own.half[1])).sqrt()
            .add(Fx::from_int(self.navigation.plan_margin));
        // Includes moving hulls too, at their serially accepted position.
        // A swept circumscribed circle covers every intermediate hull yaw.
        if others.iter().any(|o| own.overlaps_obstacle(o)
            && steering::near_preview_box(o, [angle::cos(o.head), angle::sin(o.head)],
                from, end, radius)) { return false; }
        let wide_belly = shape.wide_high_belly();
        let x = Fx::from_int(if wide_belly { shape.support[0] } else { shape.half[0].max(shape.support[0]) });
        let z = Fx::from_int(if wide_belly { shape.support[1] } else { shape.half[1].max(shape.support[1]) });
        let reach = if wide_belly {
            x.mul(x).add(z.mul(z)).sqrt().to_int_trunc() + 1
                + shape.detail_halo() + shape.span.max(0) + shape.step.max(0) + 4
        } else {
            (x.mul(x).add(z.mul(z)).sqrt().to_int_trunc() + 1
                + shape.span.max(0) + shape.step.max(0) + 2)
                .max(radius.to_int_trunc() + 1)
        };
        let lo = [0, 1].map(|a| from[a].min(end[a]).to_int_trunc() - reach - 1);
        let hi = [0, 1].map(|a| from[a].max(end[a]).to_int_trunc() + reach + 1);
        let hull_reach = radius.to_int_trunc() + 2;
        let hull_lo = [0, 1].map(|a| from[a].min(end[a]).to_int_trunc() - hull_reach);
        let hull_hi = [0, 1].map(|a| from[a].max(end[a]).to_int_trunc() + hull_reach);
        if hull_lo.iter().any(|&v| v < 0) || hull_hi[0] >= world.nx as i32
            || hull_hi[1] >= world.nz as i32 { return false; }
        let lo_tile = lo.map(|v| v as u32 / 8);
        let hi_tile = hi.map(|v| v as u32 / 8 + 1);
        let local_grade = self.coarse_local_grade || !self.rigs.is_empty();
        let step = if local_grade { shape.step } else { 0 };
        if self.rigs.is_empty() {
            if world.prepared_floor_passage(
                lo_tile,
                hi_tile,
                self.navigation.fell.materials,
                local_grade,
                step,
            ) != Some(true)
            {
                return false;
            }
            let _ = world
                .prepared_flat_area(lo, hi, self.navigation.fell.materials)
                .unwrap_or(0);
            if rubble.touches(lo, hi) {
                return false;
            }
        } else {
            let mut tiles_ok = world.prepared_floor_passage(
                lo_tile,
                hi_tile,
                self.navigation.fell.materials,
                local_grade,
                step,
            ) == Some(true);
            let mut min_floor = 0u16;
            if tiles_ok {
                if let Some(mf) = steering::continuous_prepared_slope(
                    world,
                    lo_tile,
                    hi_tile,
                    self.navigation.fell.materials,
                ) {
                    min_floor = mf;
                } else {
                    tiles_ok = false;
                }
            }
            if tiles_ok && wide_belly {
                let max_belly = i32::from(min_floor)
                    + shape.clearance.max(Fx::from_int(shape.step)).to_int_trunc();
                match world.prepared_floor_upper(hull_lo, hull_hi, self.navigation.fell.materials) {
                    Some(upper) if i32::from(upper) <= max_belly => {}
                    _ => tiles_ok = false,
                }
                if tiles_ok
                    && rubble.touches(hull_lo, hull_hi)
                    && i32::from(rubble.upper_in(hull_lo, hull_hi)) > max_belly
                {
                    tiles_ok = false;
                }
            }
            if tiles_ok && rubble.touches(lo, hi) {
                let chip_cap = min_floor.saturating_add(shape.detail.max(1) as u16);
                if rubble.upper_in(lo, hi) > chip_cap {
                    tiles_ok = false;
                } else {
                    if !steering::walker_corridor_poses_clear(
                        world,
                        &self.yielding,
                        rubble,
                        shape,
                        from,
                        end,
                        None,
                        self.drive.head,
                        way,
                        4,
                    ) {
                        return false;
                    }
                }
            }
            if !tiles_ok {
                let dist = end[0]
                    .sub(from[0])
                    .abs()
                    .max(end[1].sub(from[1]).abs())
                    .to_int_trunc();
                let max_dist = if self.leg_side_guard { 64 } else { 240 };
                if dist > max_dist {
                    return false;
                }
                let steps = if self.leg_side_guard {
                    ((dist + 3) / 4).clamp(4, 16)
                } else {
                    ((dist + 11) / 12).clamp(4, 20)
                };
                if !steering::walker_corridor_poses_clear(
                    world,
                    &self.yielding,
                    rubble,
                    shape,
                    from,
                    end,
                    None,
                    self.drive.head,
                    way,
                    steps,
                ) {
                    return false;
                }
            }
        }
        self.path.clear();
        self.path.push(goal);
        self.cursor = 0;
        self.partial_path = false;
        true
    }
}
