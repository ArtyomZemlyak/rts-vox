//! Stationary direct guns can wait or slew. Mobile guns check the muzzle exit only.
//! Predict contact in the current poses. Do not suppress collisions in flight.
use super::*;

type Bounds = ([i32; 3], [i32; 3]);

// Both coordinates are quantised only after extending the actual flight.
// Two cells cover the fractional endpoints and the last sub-voxel sample.
// This is only a broad phase. The sweep still tests each unit's live voxels.
fn overlaps(a: [i32; 3], b: [i32; 3], (lo, hi): Bounds) -> bool {
    // Widen *before* subtraction. A thin body near the map edge may
    // straddle the origin and a projected endpoint may lie off the map.
    let axis = |k: usize| {
        let (start, end) = (i64::from(a[k]), i64::from(b[k]));
        let (min, max) = (i64::from(lo[k]) - 2, i64::from(hi[k]) + 2);
        if start.min(end) > max || start.max(end) < min {
            return None;
        }
        Some((end - start, min + max - 2 * start, max - min))
    };
    let (Some((dx, x, w)), Some((dz, z, h))) = (axis(0), axis(2)) else {
        return false;
    };
    // Coordinates in play are bounded by the map and direct fire ranges.
    // Cast products too, so custom wide bounds can never overflow the test.
    let prod = |x: i64, y: i64| i128::from(x) * i128::from(y);
    (prod(dx, z) - prod(dz, x)).abs() <= prod(dx.abs(), h) + prod(dz.abs(), w)
}

// Energy and kinetic rounds keep constant horizontal velocity. Bound their
// reach in XZ using the dominant component of one real simulation step.
// Include the last *whole* step, which battle_flight sweeps before expiring a
// round. A vertical shot has no horizontal extent, even at fractional x/z.
fn horizon(muzzle: [Fx; 3], step: [Fx; 3], travel: Fx) -> [i32; 3] {
    let span = step[0].abs().max(step[2].abs());
    let mut end = muzzle.map(Fx::to_int_trunc);
    if span > Fx::ZERO {
        for k in [0, 2] {
            end[k] = muzzle[k]
                .add(step[k].div(span).mul(travel))
                .add(step[k])
                .to_int_trunc();
        }
    }
    end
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
    reach_sq: u128,
    flight: Fx,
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
            reach_sq: reach.sq_u128(),
            flight: reach.add(reach),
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
        distance_sq: u128,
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
        let time = Fx::sqrt_wide(distance_sq).div(Fx::from_int(self.config.shell_speed));
        let v = victim.motion.velocity();
        p[0] += v.x.mul(time).to_int_trunc();
        p[2] += v.z.mul(time).to_int_trunc();
        let dx = Fx::from_int(p[0]).sub(from[0]);
        let dz = Fx::from_int(p[2]).sub(from[2]);
        let yaw = fx::angle::atan2(dz.raw(), dx.raw());
        // Select a target by its desired bearing throughout the traverse.
        // Crossing the tolerance boundary can otherwise cause an endless
        // switch to a fallback and reset both charge timers. The actual
        // barrel is still checked in the admission pass on the firing tick.
        let Some(&muzzle) = weapons::muzzles(u, yaw).first() else {
            return Lane::Cover;
        };
        self.trace(r, id, muzzle, p, alternative)
    }

    pub(super) fn in_range(self, d: u128) -> bool {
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
        let protected = |i: usize| r.units[i].status.alive && r.allied(i) == allied;
        let (velocity, gravity) = match self.weapon {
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
        // The aim point is a lead estimate. A missed or elevated round
        // continues beyond it and can still strike a friendly body.
        let left = self.flight;
        let end = horizon(muzzle, velocity.map(|v| v.mul(dt)), left);
        let risk = (0..r.units.len())
            .any(|i| i != id && protected(i) && overlaps(start, end, r.units[i].bounds()));
        if !alternative && !risk {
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
                overlaps(start, end, bounds).then_some((i, bounds))
            })
            .collect();
        let flight = Flight {
            pos: muzzle,
            velocity,
            gravity,
            left,
        };
        // The stationary guard protects through the full effective flight.
        // Very slow custom rounds may run out of its bounded safety window.
        flight.sweep(r, allied, &bodies, 128).unwrap_or(if risk {
            Lane::Friendly
        } else {
            Lane::Cover
        })
    }
}

struct Flight {
    pos: [Fx; 3],
    velocity: [Fx; 3],
    gravity: i32,
    left: Fx,
}

// Diagnostic only. Reuse the exact sweep, including wrecks, shields and
// terrain precedence. Truncation must never masquerade as a clear lane.
pub(super) fn forecast(r: &BlastRange, shot: &Round, gravity: i32) -> Forecast {
    let allied = shot.fired_by_allied(r);
    let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
    let start = shot.pos.map(Fx::to_int_trunc);
    let end = horizon(shot.pos, shot.velocity.map(|v| v.mul(dt)), shot.distance);
    let bodies: Vec<_> = r.units.iter().enumerate().filter_map(|(i, u)| {
        if i == shot.owner {
            return None;
        }
        let bounds = u.bounds();
        overlaps(start, end, bounds).then_some((i, bounds))
    }).collect();
    let mut hit = None;
    let lane = Flight {
        pos: shot.pos,
        velocity: shot.velocity,
        gravity,
        left: shot.distance,
    }.observe(r, allied, &bodies, 128, |step, receiver| {
        let alive = match receiver {
            ContactReceiver::Body { id, .. } => Some(r.units[id].status.alive),
            _ => None,
        };
        hit = Some(Forecast::Hit { step, receiver, alive });
    });
    hit.unwrap_or(if lane.is_some() { Forecast::Expired } else { Forecast::Limited })
}

impl Flight {
    // Same quantisation, gravity order, shield, cover and unit ordering as
    // battle_flight. None means an unobstructed but unfinished look-ahead.
    fn sweep(
        self,
        r: &BlastRange,
        allied: bool,
        bodies: &[(usize, Bounds)],
        ticks: u32,
    ) -> Option<Lane> {
        self.observe(r, allied, bodies, ticks, |_, _| {})
    }

    fn observe(
        self,
        r: &BlastRange,
        allied: bool,
        bodies: &[(usize, Bounds)],
        ticks: u32,
        mut contact: impl FnMut(u32, ContactReceiver),
    ) -> Option<Lane> {
        let Self {
            mut pos,
            mut velocity,
            gravity,
            mut left,
        } = self;
        let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
        let protected = |i: usize| r.units[i].status.alive && r.allied(i) == allied;
        for step in 0..ticks {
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
                if !r.shields.is_empty() {
                    if let Some(id) = r.dome_crossed_for(prev, cell, Some(allied)) {
                        contact(step + 1, ContactReceiver::Shield(id));
                        return Some(Lane::Clear); // attacking a hostile shield is useful
                    }
                }
                if material(&r.world, cell) != 0 {
                    contact(step + 1, ContactReceiver::Terrain);
                    return Some(Lane::Cover);
                }
                for &(j, (lo, hi)) in bodies {
                    if (0..3).all(|k| cell[k] >= lo[k] && cell[k] <= hi[k])
                        && r.units[j].solid(cell)
                    {
                        contact(step + 1, ContactReceiver::Body { id: j, allied: r.allied(j) });
                        return Some(if protected(j) {
                            Lane::Friendly
                        } else if !r.units[j].status.alive {
                            Lane::Cover
                        } else {
                            Lane::Clear
                        });
                    }
                }
                prev = cell;
            }
            pos = std::array::from_fn(|k| pos[k].add(delta[k]));
            let travel = delta.iter().fold(Fx::ZERO, |n, v| n.add(v.mul(*v))).sqrt();
            left = left.sub(travel);
            if left <= Fx::ZERO
                || !super::super::in_flight_bounds(pos, r.size, velocity[1], gravity)
            {
                return Some(Lane::Clear);
            }
        }
        None
    }
}

// An explicit player Attack, Ground and Pilot must stay fully physical.
// A moving vehicle fires on its automatically acquired target. Rules AI
// may also maintain an Attack designation for either controlled side.
pub(super) fn guard_mobile(
    kind: RangeUnitKind,
    weapon: Weapon,
    order: Order,
    autonomous: bool,
    allied: bool,
) -> bool {
    !kind.emplacement()
        && matches!(
            weapon,
            Weapon::Kinetic
                | Weapon::Energy
                | Weapon::MachineGun
                | Weapon::Flame
                | Weapon::Annihilation
                | Weapon::Blast
        )
        && match order {
            Order::Auto | Order::Move => true,
            Order::Attack(_) => autonomous || !allied,
            _ => false,
        }
}

const EXIT_TICKS: u32 = 2;

// The physical launch has already resolved muzzle offsets, spread, lead,
// barrel elevation and the current salvo serial, without spending a round.
// Use one bounded candidate list for the pair. A far-away ally is not a
// reason to freeze a moving gun for the whole duration of an artillery arc.
pub(super) fn obstructed(r: &BlastRange, rounds: &[Round], gravity: i32) -> bool {
    let Some(first) = rounds.first() else {
        return false;
    };
    debug_assert!(rounds.len() <= 2);
    let allied = r.allied(first.owner);
    let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
    let mut lo = first.pos.map(Fx::to_int_trunc);
    let mut hi = lo;
    for shot in rounds {
        let mut pos = shot.pos;
        let mut velocity = shot.velocity;
        for step in 0..=EXIT_TICKS {
            if step != 0 {
                velocity[1] = velocity[1].sub(Fx::from_int(gravity).mul(dt));
                pos = std::array::from_fn(|k| pos[k].add(velocity[k].mul(dt)));
            }
            let at = pos.map(Fx::to_int_trunc);
            for k in 0..3 {
                lo[k] = lo[k].min(at[k]);
                hi[k] = hi[k].max(at[k]);
            }
        }
    }
    let mut bodies = Vec::new();
    let mut risk = false;
    for (id, unit) in r.units.iter().enumerate() {
        if id == first.owner {
            continue;
        }
        let bounds = unit.bounds();
        if (0..3).all(|k| lo[k] <= bounds.1[k] && hi[k] >= bounds.0[k]) {
            risk |= unit.status.alive && r.allied(id) == allied;
            bodies.push((id, bounds));
        }
    }
    risk && rounds.iter().any(|round| {
        Flight {
            pos: round.pos,
            velocity: round.velocity,
            gravity,
            left: round.distance,
        }
        .sweep(r, allied, &bodies, EXIT_TICKS)
            == Some(Lane::Friendly)
    })
}

// Check the former fallback first. Only a real change of lock should reset
// the charging deadline. Never change the requested order or the AI plan.
pub(super) fn alternate(
    previous: Option<usize>,
    blocked: usize,
    mut candidates: Vec<(u128, usize)>,
    mut open: impl FnMut(usize, u128) -> bool,
) -> Option<(usize, u128)> {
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
    fn broad_phase_includes_the_last_step_and_handles_fractional_vertical_aim() {
        let start = [
            Fx::from_ratio(27, 4),
            Fx::from_int(24),
            Fx::from_ratio(63, 4),
        ];
        let travel = Fx::from_int(200);
        let v = [Fx::ZERO, Fx::from_int(-23), Fx::ZERO];
        assert_eq!(horizon(start, v, travel), [6, 24, 15]);
        for s in [-1, 1] {
            let v = [Fx::from_int(20 * s), Fx::ZERO, Fx::from_int(10 * s)];
            let end = horizon(start, v, travel);
            assert_eq!(end, [6 + 220 * s, 24, 15 + 110 * s]);
            let p = [6 + 219 * s, 3, 15 + 109 * s];
            assert!(overlaps(start.map(Fx::to_int_trunc), end, (p, p)));
        }
    }

    #[test]
    fn projected_bounds_widen_before_integer_products() {
        let lo = [i32::MIN, 0, i32::MIN];
        let hi = [i32::MAX, 1, i32::MAX];
        let other = [i32::MIN, 1, i32::MAX];
        assert!(overlaps(lo, hi, (hi, hi)));
        assert!(!overlaps(lo, hi, (other, other)));
    }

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
                (Fx::ONE.sq_u128(), 3),
                (Fx::ONE.sq_u128(), 2),
                (Fx::ZERO.sq_u128(), 1),
                (Fx::from_int(9).sq_u128(), 4),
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
