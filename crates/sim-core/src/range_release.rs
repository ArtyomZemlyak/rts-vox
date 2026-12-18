//! A capped chip rarely uses its whole kinetic allowance. Only this
//! already-paid difference can launch freshly disconnected assemblies.
//! No second damage pass, extra blast work, random state or cloned mass.
use super::{Blob, Fx, Matter, RangeUnit, Scan, V3};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct Work {
    origin: [Fx; 3],
    mj: u64,
    // Derived demand at the start of this tick's serial section phase.
    grams: u64,
}
#[derive(Default)]
pub(in crate::blast) struct Releases(BTreeMap<usize, Work>);

impl Releases {
    pub(super) fn credit(&mut self, unit: usize, at: [i32; 3], unused: u64) {
        let unused = (u128::from(unused) * u128::from(modding::assembly::response().transfer_pct)
            / 100) as u64;
        if unused == 0 {
            return;
        }
        let at = at.map(Fx::from_int);
        let entry = self.0.entry(unit).or_insert(Work {
            origin: at,
            mj: 0,
            grams: 0,
        });
        // Merge simultaneous sources by paid kinetic work, independent of
        // chip counts. Q32 keeps the centre between sources on long bursts.
        let added = unused.min(u64::MAX - entry.mj);
        if entry.origin != at {
            let total = i128::from(entry.mj + added);
            for (prev, new) in entry.origin.iter_mut().zip(at) {
                let moment = i128::from(prev.raw()) * i128::from(entry.mj)
                    + i128::from(new.raw()) * i128::from(added);
                *prev = Fx((moment / total) as i64);
            }
        }
        entry.mj += added;
    }
    pub(super) fn prepare(&mut self, units: &[RangeUnit], masses: &[Vec<u64>]) {
        self.0.retain(|&id, w| {
            let Some(u) = units.get(id) else {
                return false;
            };
            // The current connectivity report includes new loose cells outside
            // an older job domain. Lost segments can still be waiting for
            // their first job. Count them once, even when they already have one.
            let cells = std::iter::once(u.status.detached).chain(
                u.seg_sections.iter().enumerate().map(|(i, job)| {
                    if u.seg_gone[i] {
                        u.body.segments[i].body.solid_count()
                    } else {
                        job.as_ref().map_or(0, |j| j.held_cells())
                    }
                }),
            );
            w.grams = cells
                .zip(&masses[id])
                .map(|(count, &mass)| u64::from(count).saturating_mul(mass))
                .fold(0, u64::saturating_add);
            w.grams != 0 && w.mj != 0
        });
    }
    pub(super) fn finish(&mut self) {
        self.0.retain(|_, w| w.mj != 0 && w.grams != 0);
    }
    pub(in crate::blast) fn save(&self, b: &mut Blob) {
        if self.0.is_empty() {
            return;
        }
        b.u32(95);
        b.u32(self.0.len() as u32);
        for (&unit, w) in &self.0 {
            b.u32(unit as u32);
            for v in w.origin {
                b.fx(v);
            }
            b.u64(w.mj);
        }
    }
    pub(in crate::blast) fn read(s: &mut Scan) -> Option<Self> {
        let count = s.list(36);
        if count == 0 || count > modding::range::MAX_RANGE_UNITS {
            return None;
        }
        let mut out = Self::default();
        for _ in 0..count {
            let id = s.u32() as usize;
            let origin = std::array::from_fn(|_| s.fx());
            let mj = s.u64();
            if mj == 0 || out.0.last_key_value().is_some_and(|(&prev, _)| id <= prev) {
                return None;
            }
            out.0.insert(
                id,
                Work {
                    origin,
                    mj,
                    grams: 0,
                },
            );
        }
        s.ok().then_some(out)
    }
    pub(in crate::blast) fn install(
        self,
        m: &mut Matter,
        units: &[RangeUnit],
        size: [u32; 3],
    ) -> Option<()> {
        let mut total = 0u64;
        for (&id, w) in &self.0 {
            let u = units.get(id)?;
            total = total.checked_add(w.mj)?;
            if u.body.joints.is_none()
                || total > m.spent_mj.saturating_sub(m.debris.body_motion_mj)
                || (0..3).any(|k| {
                    let raw = i128::from(w.origin[k].raw());
                    !((-384i128 << 32)..=((i128::from(size[k]) + 384) << 32)).contains(&raw)
                })
            {
                return None;
            }
        }
        m.releases = self;
        Some(())
    }
}

impl Matter {
    pub(super) fn launch_section(&mut self, id: usize, mass: u64, centre: V3, inherited: V3) -> V3 {
        let Some(w) = self.releases.0.get_mut(&id) else {
            return inherited;
        };
        if w.grams == 0 || w.mj == 0 || mass == 0 {
            return inherited;
        }
        let share = (u128::from(w.mj) * u128::from(mass.min(w.grams)) / u128::from(w.grams)) as u64;
        w.grams = w.grams.saturating_sub(mass);
        w.mj -= share;
        let response = modding::assembly::response();
        let (speed, used) = launch(
            inherited,
            centre,
            w.origin,
            mass,
            share.min(response.per_section_mj),
            self.tuning.lift_pct,
            self.tuning.max_speed_mm_s.min(response.max_speed_mm_s),
        );
        self.debris.body_motion_mj = self.debris.body_motion_mj.saturating_add(used);
        speed
    }
}

fn squared_velocity(v: V3) -> u128 {
    [v.x, v.y, v.z]
        .into_iter()
        .map(|x| u128::from(x.raw().unsigned_abs()).pow(2))
        .sum()
}

/// Round the fixed-point difference up, including when a heavy part only
/// moves at a fraction of a millimetre per second. The UI kinetic counter
/// rounds to whole mm/s, so it must not be used to mint available work.
pub(super) fn work_mj(before: V3, after: V3, mass: u64) -> u64 {
    let extra = squared_velocity(after).saturating_sub(squared_velocity(before));
    let units = u128::from(voxel::unit::WORLD_MM) * crate::TICKS_PER_SECOND as u128;
    extra
        .div_ceil(1 << 32)
        .saturating_mul(u128::from(mass))
        .saturating_mul(units.pow(2))
        .div_ceil(2_000_000u128 << 32)
        .min(u128::from(u64::MAX)) as u64
}

fn launch(
    inherited: V3,
    centre: V3,
    origin: [Fx; 3],
    mass: u64,
    allowance: u64,
    lift: u32,
    vmax: u32,
) -> (V3, u64) {
    if allowance == 0 || mass == 0 {
        return (inherited, 0);
    }
    let [x, y, z] = origin;
    let mut radial = centre.sub(V3::new(x, y, z));
    // Bound the squared length even for a long deferred job or distant
    // coordinates. A lateral blast at the axle can lift a low track off
    // the ground; a steep one from above still pushes downwards.
    let extent = radial.x.abs().max(radial.y.abs()).max(radial.z.abs());
    if extent > Fx::ONE {
        radial = radial.scale(Fx::ONE.div(extent));
    }
    let horizontal = radial.x.abs().add(radial.z.abs());
    let rise = Fx::from_ratio(lift as i32, 100).mul(horizontal);
    if radial.y < Fx::ZERO {
        radial.y = radial.y.add(horizontal).min(Fx::ZERO);
    }
    radial.y = radial.y.add(rise);
    let d = radial.len_sq();
    if d <= Fx::ZERO {
        radial = V3::UP;
    } else {
        radial = radial.scale(Fx::ONE.div(d.sqrt()));
    }
    let units = voxel::unit::WORLD_MM as i32 * crate::TICKS_PER_SECOND;
    let denom = mass as u128 * (units as u128).pow(2);
    let bound = Fx::from_ratio(vmax as i32, units);
    let initial = inherited.len_sq();
    let extra = ((u128::from(allowance) * 2_000_000) << 32) / denom;
    // Reserve a few Q32 units for the final direction and speed rounding.
    let limit = Fx((initial.raw() as u128 + extra)
        .min(bound.mul(bound).raw() as u128)
        .saturating_sub(64) as i64);
    if limit <= initial {
        return (inherited, 0);
    }
    // Solve |inherited + radial*s|² <= limit. For retreating pieces never
    // reverse existing travel for free by treating it as new launch energy.
    let along = inherited.dot(radial).max(Fx::ZERO);
    let speed = along.mul(along).add(limit.sub(initial)).sqrt().sub(along);
    let v = inherited.add(radial.scale(speed));
    let v = if v.len_sq() > limit {
        v.scale(limit.sqrt().div(v.len_sq().sqrt()))
    } else {
        v
    };
    let used = work_mj(inherited, v, mass);
    if used > allowance || squared_velocity(v) > u128::from(bound.raw().unsigned_abs()).pow(2) {
        return (inherited, 0);
    }
    (v, used)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_work_cannot_exceed_paid_energy_or_turn_a_stationary_cut_into_a_launch() {
        let t = modding::assembly::response();
        let vmax = t.max_speed_mm_s;
        let rate = i32::from(voxel::unit::WORLD_MM) * crate::TICKS_PER_SECOND;
        let cap = u128::from(Fx::from_ratio(vmax as i32, rate).raw().unsigned_abs()).pow(2);
        let mut moved = 0;
        for mass in [1, 62_800, 25_810_800, 88_578_400, 400_000_000_000] {
            for energy in [0, 1, 65_000, 20_000_000, t.per_section_mj, u64::MAX] {
                for speed in [-3, -1, 0, 2, 4] {
                    let before = V3::new(Fx::from_int(speed), Fx::ZERO, Fx::ZERO);
                    for pos in [
                        [1, 0, 1],
                        [-7, -2, -1],
                        [1, 3, 7],
                        [0, 0, 0],
                        [60_000, -55_000, 98_000],
                    ] {
                        let [x, y, z] = pos.map(Fx::from_int);
                        let (after, used) = launch(
                            before,
                            V3::new(x, y, z),
                            [Fx::ZERO; 3],
                            mass,
                            energy,
                            45,
                            vmax,
                        );
                        assert_eq!(used, work_mj(before, after, mass));
                        assert!(used <= energy && squared_velocity(after) <= cap);
                        if energy == 0 {
                            assert_eq!(after, before);
                        }
                        if speed == 0 && energy >= 20_000_000 && mass < 100_000_000 {
                            assert!(used > 0);
                            moved += 1;
                        }
                    }
                }
            }
        }
        assert!(moved >= 60);
        let kick = |pos| {
            launch(
                V3::ZERO,
                pos,
                [Fx::ZERO; 3],
                12_345_678,
                t.per_section_mj,
                45,
                vmax,
            )
            .0
        };
        assert!(kick(V3::UP).y > Fx::ZERO);
        assert!(kick(V3::ZERO.sub(V3::UP)).y < Fx::ZERO);
        let left = kick(V3::new(Fx::from_int(-5), Fx::from_int(-1), Fx::ZERO));
        assert!(left.x < Fx::ZERO && left.y > Fx::ZERO && left.z == Fx::ZERO);
    }
    #[test]
    fn delayed_simultaneous_sources_have_a_mass_independent_centre() {
        let mut r = Releases::default();
        for _ in 0..4 {
            r.credit(0, [100, 10, 50], 5000);
        }
        for _ in 0..20 {
            r.credit(0, [220, 10, 50], 3000);
        }
        let v = r.0[&0].origin;
        assert!(v[0].sub(Fx::from_int(190)).abs() < Fx::from_ratio(1, 10000));
        assert_eq!(v[1], Fx::from_int(10));
    }
    #[test]
    fn launch_work_record_rejects_duplicate_zero_and_truncated_entries() {
        let mut b = Blob::new();
        let mut data = Releases::default();
        for index in 0..2 {
            data.credit(index, [1, 2, 3], 2_500_000);
        }
        data.save(&mut b);
        assert_eq!(b.v.len(), 80);
        assert!(Releases::read(&mut Scan::new(&b.v[4..])).is_some());
        for n in 4..b.v.len() {
            assert!(Releases::read(&mut Scan::new(&b.v[4..n])).is_none());
        }
        for r in [44..48, 36..44] {
            let mut s = b.v.clone();
            s[r].fill(0);
            assert!(Releases::read(&mut Scan::new(&s[4..])).is_none());
        }
    }
}
