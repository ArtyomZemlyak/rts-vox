//! Stationary direct guns can wait or slew, but cannot flank their own base.
//! Predict contact in the current poses. Do not suppress collisions in flight.
use super::*;

type Bounds = ([i32; 3], [i32; 3]);

// Horizontal broad phase only. Two cells cover integer endpoint rounding,
// including kinetic shots aimed at a voxel centre. Height and holes in a
// building are decided only by the real ballistic path and unit.solid below.
fn overlaps(a: [i32; 3], b: [i32; 3], (lo, hi): Bounds) -> bool {
    if [0, 2]
        .iter()
        .any(|&k| a[k].min(b[k]) > hi[k] + 2 || a[k].max(b[k]) < lo[k] - 2)
    {
        return false;
    }
    let (dx, dz) = (i64::from(b[0] - a[0]), i64::from(b[2] - a[2]));
    let x = i64::from(lo[0] + hi[0] - 2 * a[0]);
    let z = i64::from(lo[2] + hi[2] - 2 * a[2]);
    (dx * z - dz * x).abs()
        <= dx.abs() * i64::from(hi[2] - lo[2] + 4) + dz.abs() * i64::from(hi[0] - lo[0] + 4)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Lane {
    Clear,
    Friendly,
    Cover,
}

#[derive(Clone, Copy)]
pub(super) struct Gun<'a> {
    weapon: Weapon,
    config: &'a ExplosionConfig,
    reach_sq: Fx,
}

impl<'a> Gun<'a> {
    pub(super) fn new(
        kind: RangeUnitKind,
        order: Order,
        tuning: &Tuning,
        kinetic: &'a ExplosionConfig,
        energy: &'a ExplosionConfig,
    ) -> Option<Self> {
        if !matches!(kind, RangeUnitKind::TurretT1 | RangeUnitKind::TurretT2)
            || !matches!(order, Order::Auto | Order::Move | Order::Attack(_))
        {
            return None;
        }
        let weapon = effective_weapon(kind, None, false, None, tuning)?;
        let config = match weapon {
            Weapon::Kinetic => kinetic,
            Weapon::Energy => energy,
            _ => return None,
        };
        let reach = Fx::from_int(attack_range(tuning, kind, weapon, 0));
        Some(Self {
            weapon,
            config,
            reach_sq: reach.mul(reach),
        })
    }

    // Check the planned bearing during traverse, then recheck the real muzzle
    // immediately before admission (the barrel can be within aim tolerance).
    pub(super) fn predicted(
        self,
        r: &BlastRange,
        id: usize,
        actor: &Actor,
        other: usize,
        distance: Fx,
        cache: &mut [Option<CachedTargetAim>],
        alternative: bool,
    ) -> Lane {
        let u = &r.units[id];
        let victim = &r.units[other];
        let from = u.motion.pos;
        let eye = (!victim.removed.is_empty()).then(|| {
            weapons::muzzles(u, actor.turret.angle)
                .first()
                .copied()
                .unwrap_or(from)
        });
        let mut p = aim_point_cached(&r.units, cache, other, eye);
        let time = distance.sqrt().div(Fx::from_int(self.config.shell_speed));
        let v = victim.motion.velocity();
        p[0] += v.x.mul(time).to_int_trunc();
        p[2] += v.z.mul(time).to_int_trunc();
        let dx = Fx::from_int(p[0]).sub(from[0]);
        let dz = Fx::from_int(p[2]).sub(from[2]);
        let yaw = fx::angle::atan2(dz.raw(), dx.raw());
        let bearing = if actor.turret.aligned(yaw, r.turret_limits) {
            actor.turret.angle
        } else {
            yaw
        };
        let Some(&muzzle) = weapons::muzzles(u, bearing).first() else {
            return Lane::Cover;
        };
        self.trace(r, id, muzzle, p, alternative)
    }

    pub(super) fn in_range(self, d: Fx) -> bool {
        d <= self.reach_sq
    }

    pub(super) fn trace(
        self,
        r: &BlastRange,
        id: usize,
        muzzle: [Fx; 3],
        p: [i32; 3],
        alternative: bool,
    ) -> Lane {
        let start = muzzle.map(Fx::to_int_trunc);
        let allied = r.allied(id);
        let protected = |i: usize| {
            r.units[i].kind.emplacement() && r.units[i].status.alive && r.allied(i) == allied
        };
        // Preserve terrain clearing on the original bearing. Do not redirect
        // an automatic shot to a mountainside just to avoid a blocked base.
        if !alternative
            && !(0..r.units.len())
                .any(|i| i != id && protected(i) && overlaps(start, p, r.units[i].bounds()))
        {
            return Lane::Clear;
        }
        let bodies: Vec<_> = r
            .units
            .iter()
            .enumerate()
            .filter_map(|(i, u)| {
                if i == id {
                    return None;
                }
                let bounds = u.bounds();
                overlaps(start, p, bounds).then_some((i, bounds))
            })
            .collect();
        let (mut velocity, gravity) = match self.weapon {
            Weapon::Kinetic => (
                weapons::kinetic_velocity(muzzle, p, self.config),
                self.config.gravity,
            ),
            Weapon::Energy => (
                weapons::flight_velocity(
                    std::array::from_fn(|k| Fx::from_int(p[k]).sub(muzzle[k])),
                    self.config.shell_speed,
                ),
                0,
            ),
            _ => unreachable!(),
        };
        let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
        let axis = if velocity[0].abs() > velocity[2].abs() {
            0
        } else {
            2
        };
        let mut pos = muzzle;
        // Bounded for custom very slow ammunition. Stock eligible shots
        // cross the whole tactical range in substantially fewer ticks.
        for _ in 0..128 {
            velocity[1] = velocity[1].sub(Fx::from_int(gravity).mul(dt));
            let delta = velocity.map(|v| v.mul(dt));
            let steps = (delta
                .iter()
                .map(|v| v.abs().to_int_trunc())
                .max()
                .unwrap_or(0)
                + 1)
                * 2;
            let mut prev = pos.map(Fx::to_int_trunc);
            for i in 1..=steps {
                let q: [Fx; 3] =
                    std::array::from_fn(|k| pos[k].add(delta[k].mul(Fx::from_ratio(i, steps))));
                let cell = q.map(Fx::to_int_trunc);
                if !r.shields.is_empty() && r.dome_crossed_for(prev, cell, Some(allied)).is_some() {
                    return Lane::Clear; // attacking a hostile shield is useful
                }
                if material(&r.world, cell) != 0 {
                    return Lane::Cover;
                }
                for &(j, (lo, hi)) in &bodies {
                    if (0..3).all(|k| cell[k] >= lo[k] && cell[k] <= hi[k])
                        && r.units[j].solid(cell)
                    {
                        return if protected(j) {
                            Lane::Friendly
                        } else if r.allied(j) == allied || !r.units[j].status.alive {
                            Lane::Cover
                        } else {
                            Lane::Clear
                        };
                    }
                }
                if (velocity[axis] >= Fx::ZERO && cell[axis] >= p[axis])
                    || (velocity[axis] < Fx::ZERO && cell[axis] <= p[axis])
                {
                    return Lane::Clear;
                }
                prev = cell;
            }
            pos = std::array::from_fn(|k| pos[k].add(delta[k]));
        }
        Lane::Cover
    }
}

// Check the former fallback first. Only a real change of lock should reset
// the charging deadline. Never change the requested order or the AI plan.
pub(super) fn alternate(
    previous: Option<usize>,
    blocked: usize,
    mut candidates: Vec<(Fx, usize)>,
    mut open: impl FnMut(usize, Fx) -> bool,
) -> Option<(usize, Fx)> {
    candidates.sort_unstable_by_key(|&(d, i)| (Some(i) != previous, d, i));
    candidates
        .into_iter()
        .find(|&(d, i)| i != blocked && open(i, d))
        .map(|(d, i)| (i, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_sector_and_behind_muzzle() {
        let bounds = ([180, 1, 160], [240, 150, 200]);
        for (a, b) in [([0, 15, 0], [500, 15, 500]), ([500, 15, 500], [0, 15, 0])] {
            assert!(overlaps(a, b, bounds));
        }
        assert!(!overlaps([0, 15, 0], [500, 15, 300], bounds));
        assert!(!overlaps([260, 15, 190], [500, 15, 190], bounds));
        assert!(!overlaps([0, 15, 190], [170, 15, 190], bounds));
    }

    #[test]
    fn stable_fallback_rechecks_a_closed_lane_without_retrying_the_primary() {
        let choices = || {
            vec![
                (Fx::ONE, 3),
                (Fx::ONE, 2),
                (Fx::ZERO, 1),
                (Fx::from_int(9), 4),
            ]
        };
        assert_eq!(
            alternate(None, 1, choices(), |i, _| {
                assert_ne!(i, 1);
                true
            })
            .unwrap()
            .0,
            2
        );
        assert_eq!(alternate(Some(4), 1, choices(), |_, _| true).unwrap().0, 4);
        assert_eq!(
            alternate(Some(4), 1, choices(), |i, _| i == 3).unwrap().0,
            3
        );
        assert_eq!(alternate(Some(3), 1, choices(), |_, _| false), None);
        assert_eq!(alternate(None, 1, choices(), |i, _| i == 4).unwrap().0, 4);
    }
}
