//! Contact probes are read-only and bounded even over a deep void.
use super::*;
use timeline::Kind;

#[derive(Clone, Copy, Default)]
pub(super) enum Motion {
    #[default]
    Free,
    Bounce {
        time: f32,
        at: Vec3,
    },
    Front(f32),
    Spray,
    // Short, pressure-driven exhaust from a ruptured hull.
    Vent,
    Track,
    Vortex(Vec3),
    Muzzle {
        source: u32,
        local: Vec3,
        local_axis: Vec3,
        axis: Vec3,
    },
}

fn wet(sim: &BlastRange, q: IVec3) -> bool {
    q.min_element() >= 0 && sim.water.amount(q.as_uvec3().to_array()) != 0
}
fn solid(sim: &BlastRange, q: IVec3) -> u16 {
    sim_core::blast::material(&sim.world, q.to_array())
}
fn water_top(sim: &BlastRange, at: Vec3) -> Option<Vec3> {
    let q = at.floor().as_ivec3();
    if !wet(sim, q) {
        return None;
    }
    for i in 0..32 {
        let p = q + IVec3::Y * i;
        if !wet(sim, p + IVec3::Y) {
            let fill = sim.water.amount(p.as_uvec3().to_array()) as f32
                / sim.water.tuning.units_per_voxel as f32;
            return Some(at.with_y(p.y as f32 + fill.min(1.0)));
        }
    }
    None
}
/// A solid bed is dry inside the struck voxel. Test the liquid directly
/// above that bed, as well as the final point on the incoming segment.
pub(crate) fn submerged_contact(sim: &BlastRange, from: Vec3, to: Vec3) -> bool {
    if sim.water.is_empty() {
        return false;
    }
    let q = to.floor().as_ivec3();
    wet(sim, q) || wet(sim, q + IVec3::Y) || (wet(sim, from.floor().as_ivec3()) && from.y >= to.y)
}
pub(super) fn water_at_foot(sim: &BlastRange, at: Vec3) -> Option<Vec3> {
    if sim.water.is_empty() {
        return None;
    }
    // Suspension can place a contact inside the bed by one voxel. In
    // that case only the exposed top face can be wet. Never sample through
    // a deck, even if the water underneath is within three decimetres.
    if solid(sim, at.floor().as_ivec3()) != 0 {
        return water_below(sim, at + Vec3::Y, 0, 0);
    }
    water_below(sim, at, 0, 3)
}
/// Scan downward from `at.y + up` to `at.y - down` for exposed water before any
/// solid roof/bridge. Mirrors `dry_floor`'s probe range for hovering hulls.
fn water_below(sim: &BlastRange, at: Vec3, up: i32, down: i32) -> Option<Vec3> {
    let p = super::super::water::exposed_water_cell(&sim.world, &sim.water, at, up, down)?;
    water_top(sim, at.with_y(p.y as f32))
}
fn dry_floor(sim: &BlastRange, at: Vec3, up: i32, down: i32) -> Option<(Vec3, u16)> {
    let q = at.floor().as_ivec3();
    for h in (-down..=up).rev() {
        let p = q + IVec3::Y * h;
        // A freshly placed deck takes precedence over pending displacement.
        let m = solid(sim, p);
        if m != 0 {
            if h == up && solid(sim, p + IVec3::Y) != 0 {
                return None;
            }
            return Some((at.with_y(p.y as f32 + 1.0), m));
        }
        if wet(sim, p) {
            return None;
        }
    }
    None
}
fn trajectory(p: &Particle, t: f32, g: f32) -> Vec3 {
    p.at + p.velocity * t - Vec3::Y * (0.5 * g * t * t)
}
pub(super) fn plan_bounce(sim: &BlastRange, p: &mut Particle) {
    let g = contact_gravity(sim).max(1.0);
    // Integrate only at birth. A descending segment crossing a dry voxel
    // top stores one impact time and position for all subsequent frames.
    let mut previous = p.at;
    for i in 1..=32 {
        let t = p.life * i as f32 / 32.0;
        let pos = trajectory(p, t, g);
        if pos.y < previous.y {
            let q = pos.floor().as_ivec3();
            if wet(sim, q) {
                p.life = t;
                return;
            }
            if solid(sim, q) != 0 {
                let top = q.y as f32 + 1.0;
                let k = ((previous.y - top) / (previous.y - pos.y)).clamp(0.0, 1.0);
                let time = t - (1.0 - k) * p.life / 32.0;
                p.motion = Motion::Bounce {
                    time,
                    at: previous.lerp(pos, k).with_y(top + 0.08),
                };
                return;
            }
        }
        previous = pos;
    }
}
pub(super) fn position(sim: &BlastRange, p: &Particle, age: f32, raw: Vec3) -> Option<Vec3> {
    let pos = match p.motion {
        Motion::Bounce { time, at } if age >= time => {
            let dt = age - time;
            let g = contact_gravity(sim).max(1.0);
            let v = p.velocity.with_y(0.0) * 0.62
                + Vec3::Y * ((g * time - p.velocity.y).max(0.0) * 0.32);
            let x = at + v * dt - Vec3::Y * (0.5 * g * dt * dt);
            if solid(sim, x.floor().as_ivec3()) != 0 {
                return None;
            }
            x
        }
        Motion::Front(radius) => {
            if age < 0.025 {
                return None;
            }
            let r = 1.65 * radius * (1.0 - (-4.5 * age).exp());
            let x = p.at + p.velocity * r;
            dry_floor(sim, x, 10, 16)?.0 + Vec3::Y * (0.4 + age * 1.1)
        }
        Motion::Spray => {
            let x = raw - Vec3::Y * (72.0 * age * age);
            if x.y < p.at.y - 0.2 {
                return None;
            }
            x
        }
        Motion::Vortex(centre) => {
            let turn = Quat::from_rotation_y(age * 3.1);
            let x = centre + turn * (p.at - centre) * (1.0 + age * 0.42);
            dry_floor(sim, x, 4, 8)?.0 + Vec3::Y * (0.45 + age * 2.8)
        }
        _ => raw,
    };
    if (p.dust_material != 0 || p.burst_dust || p.contact == Some(ContactKind::Dust))
        && wet(sim, pos.floor().as_ivec3() - IVec3::Y)
    {
        return None;
    }
    Some(pos)
}

impl Effects {
    // Single-vehicle diagnostic only. No effect state or replay cursor changes.
    pub(crate) fn profile_wake(sim: &BlastRange) -> bool {
        render::gas::wakes::profiling() && sim.units.len() == 1 && sim.battle_mode()
    }
    /// Matches the leading ordnance slots in publish_surface. Keep the
    /// physical contact height here even though analytic rings only need XZ.
    pub(crate) fn shell_splashes(&self, now: f32) -> impl Iterator<Item=render::gas::water_waves::Impact> + '_ {
        use render::gas::water_waves::{Impact, LIFE};
        self.timeline.events.iter().rev()
            .filter(move |e| e.kind == Kind::Splash && now - e.born < LIFE)
            .map(|e| Impact { at: e.at.to_array(), born: e.born, seed: e.seed })
    }

    pub(crate) fn publish_surface(
        &self,
        sim: &BlastRange,
        params: &mut render::gas::GasParams,
        now: f32,
    ) {
        params.ripples.fill(Vec4::ZERO);
        params.pressure.fill(Vec4::ZERO);
        let (mut rings, mut waves) = (0, 0);
        // Reserve up to 6 slots for ordnance `Kind::Splash` impacts first so
        // wading-tank `Kind::Wake` streams can never starve shell splashes.
        for e in self.timeline.events.iter().rev() {
            let age = (now - e.born).max(0.0);
            match e.kind {
                Kind::Splash if age < render::gas::water_waves::LIFE && rings < 6 => {
                    params.ripples[rings] = Vec4::new(e.at.x, e.at.z, age, e.radius);
                    rings += 1;
                }
                Kind::Blast if age < 10.0 && waves < params.pressure.len() => {
                    params.pressure[waves] = e.at.extend(e.radius);
                    params.pressure_age[waves / 4][waves % 4] = age;
                    waves += 1;
                }
                _ => {}
            }
        }
        let mut extra_splashes = 0usize;
        for e in self.timeline.events.iter().rev() {
            if rings >= params.ripples.len() {
                break;
            }
            let age = (now - e.born).max(0.0);
            if age >= 3.2 {
                continue;
            }
            match e.kind {
                Kind::Wake => {
                    params.ripples[rings] = Vec4::new(e.at.x, e.at.z, age, e.radius);
                    rings += 1;
                }
                Kind::Splash => {
                    extra_splashes += 1;
                    if extra_splashes > 6 {
                        params.ripples[rings] = Vec4::new(e.at.x, e.at.z, age, e.radius);
                        rings += 1;
                    }
                }
                _ => {}
            }
        }
        let timeline_slots = rings;
        // A negative radius identifies a live cushion in spare surface slots.
        // Old dust travels independently. A luminous trail must never follow it.
        // Hover units skimming over water emit crisp downdraft ripples into spare
        // ripple slots without disturbing dry-ground pressure or ordnance splashes.
        use render::gas::ground_detail::{classify_chassis, ChassisClass};
        for u in sim
            .units
            .iter()
            .chain((!sim.battle_mode()).then_some(&sim.gun))
        {
            if waves == params.pressure.len() && rings == params.ripples.len() {
                break;
            }
            if !hover_powered(u) || classify_chassis(u) != ChassisClass::Hover {
                continue;
            }
            let pos = point(u.motion.pos);
            let width =
                u.body.vol.nz as f32 * u.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            if let Some((floor, mat)) = dry_floor(sim, pos, 2, 12) {
                if waves < params.pressure.len() && dust_strength(mat) > 0.0 {
                    params.pressure[waves] = floor.extend(-0.74 * width);
                    waves += 1;
                }
            } else if rings < params.ripples.len() {
                if let Some(surface) = water_below(sim, pos, 2, 12) {
                    let pulse_age = now.rem_euclid(0.75) * 0.55;
                    let strength = (0.18 + width * 0.012).clamp(0.22, 0.42);
                    params.ripples[rings] = Vec4::new(surface.x, surface.z, pulse_age, strength);
                    rings += 1;
                }
            }
        }
        if Self::profile_wake(sim) && self.timeline.tick == Some(sim.tick) {
            // capture() stamps particles at the beginning of this tick.
            // Count retained history separately from fresh contacts.
            let born = timeline::seconds(sim.tick, 0.0);
            let spray = self.particles.iter()
                .filter(|p| matches!(p.motion, Motion::Spray) && p.born == born)
                .count();
            let events = |kind| self.timeline.events.iter()
                .filter(|e| e.tick == sim.tick && e.kind == kind)
                .count();
            println!(
                "WAKE_FX tick={} sampled={} pulse={} history={} wake_new={} spray_new={} splash_new={}",
                sim.tick, u8::from(self.last_dust_tick == Some(sim.tick)), rings - timeline_slots,
                timeline_slots, events(Kind::Wake), spray, events(Kind::Splash)
            );
        }
    }
    pub(super) fn water_impact(
        &mut self,
        sim: &BlastRange,
        from: Vec3,
        to: Vec3,
        now: f32,
    ) -> bool {
        // A submerged round already splashed on entry. Reaching the bed
        // does not trigger a second column or a dry blast.
        self.water_entry(sim, from, to, now) || submerged_contact(sim, from, to)
    }
    pub(crate) fn water_entry(&mut self, sim: &BlastRange, from: Vec3, to: Vec3, now: f32) -> bool {
        if sim.water.is_empty() {
            return false;
        }
        let steps = ((to - from).abs().max_element() * 2.0)
            .ceil()
            .clamp(1.0, 256.0) as usize;
        if wet(sim, from.floor().as_ivec3()) {
            return wet(sim, to.floor().as_ivec3());
        }
        for i in 1..=steps {
            let p = from.lerp(to, i as f32 / steps as f32);
            if let Some(top) = water_top(sim, p).filter(|top| p.y <= top.y) {
                self.splash(top, (to - from).normalize_or_zero(), now, true);
                return true;
            }
        }
        false
    }
    pub(super) fn splash(&mut self, at: Vec3, axis: Vec3, now: f32, impact: bool) {
        let count = if impact { BURST_PARTICLES } else { 4 };
        if !impact && self.particles.len() >= CAP - 128 {
            return;
        }
        let needed = (self.particles.len() + count).saturating_sub(CAP);
        self.timeline.evict(needed);
        self.particles.drain(..needed);
        self.timeline.push(
            if impact { Kind::Splash } else { Kind::Wake },
            self.serial,
            at,
            axis,
            if impact { 0.64 } else { 0.25 },
            now,
        );
        for i in 0..count {
            let seed = self.serial;
            let a = i as f32 * 2.39996 + noise(seed) * 0.33;
            let lateral = Vec3::new(a.cos(), 0.0, a.sin());
            let n = noise(seed.wrapping_add(31));
            let (rise, spread, size) = if !impact {
                (10.0 + n * 8.0, 6.0, 2.4)
            } else if i < 13 {
                (79.0 + n * 49.0, 7.0 + n * 18.0, 4.5 + n * 4.5)
            } else if i < 29 {
                (38.0 + n * 54.0, 23.0 + n * 25.0, 0.65 + n)
            } else if i < 41 {
                (34.0 + n * 22.0, 15.0 + n * 10.0, 6.0 + n * 6.0)
            } else {
                (16.0 + n * 14.0, 35.0 + n * 17.0, 3.4 + n * 2.0)
            };
            let v = lateral * spread + Vec3::Y * rise + axis.with_y(0.0) * 9.0;
            self.add(at, v, now, rise / 72.0, size, true);
            self.particles.last_mut().unwrap().motion = Motion::Spray;
        }
    }
    pub(super) fn muzzle_surface(
        &mut self,
        sim: &BlastRange,
        at: Vec3,
        axis: Vec3,
        scale: f32,
        now: f32,
    ) {
        for drop in 0..=25 {
            let x = at - Vec3::Y * drop as f32;
            if let Some(top) = water_top(sim, x) {
                self.splash(top, axis, now, false);
                return;
            }
            let mat = solid(sim, x.floor().as_ivec3());
            if mat == 0 {
                continue;
            }
            let strength = dust_strength(mat);
            if strength > 0.0 {
                let side = Vec3::Y.cross(axis).normalize_or(Vec3::Z);
                for i in -2..=2 {
                    self.add_dust(
                        x + Vec3::Y * 1.6,
                        axis.with_y(0.0) * 18.0 + side * i as f32 * 10.0 + Vec3::Y * 5.0,
                        now,
                        0.63,
                        (9.0 - drop as f32 * 0.15) * scale * strength,
                        mat,
                    );
                }
            }
            return;
        }
    }
    fn hover_water(
        &mut self,
        sim: &BlastRange,
        u: &sim_core::blast::RangeUnit,
        surface: Vec3,
        width: f32,
        now: f32,
        remaining: usize,
    ) -> usize {
        if remaining == 0 || self.particles.len() >= CAP - 128 {
            return 0;
        }
        let heading = point([u.pose.x.x, u.pose.x.y, u.pose.x.z]).with_y(0.0);
        let speed = u.motion.drive.vel.to_f64_lossy() as f32;
        let has_recent_wake = self.timeline.events.iter().rev().any(|e| {
            matches!(e.kind, Kind::Wake)
                && (now - e.born).abs() < 0.28
                && Vec2::new(e.at.x - surface.x, e.at.z - surface.z).length_squared()
                    <= (width * 0.75).max(4.0).powi(2)
        });
        if !hover_powered(u) {
            // An unpowered hull can coast. Use the same four-particle
            // contact as a wading hull, without radial cushion spray.
            if has_recent_wake || remaining < 4 || !hull_wake_speed(speed) {
                return 0;
            }
            let before = self.particles.len();
            self.splash(surface, heading * speed.signum(), now, false);
            if Self::profile_wake(sim) {
                println!("WAKE_SPRAY tick={} radial=0 contact={}", sim.tick, self.particles.len() - before);
            }
            return 4;
        }
        if !has_recent_wake {
            self.timeline.push(
                Kind::Wake,
                self.serial,
                surface,
                heading,
                (0.22 + width * 0.012).clamp(0.24, 0.42),
                now,
            );
        }
        let mut emitted = 0;
        for i in 0..remaining.min(3) {
            let a = now * 2.6 + i as f32 * (std::f32::consts::TAU / 3.0);
            let radial = Vec3::new(a.cos(), 0.0, a.sin());
            let probe = surface + radial * width * 0.56;
            let spray_pos = water_below(sim, probe + Vec3::Y * 2.0, 2, 6).unwrap_or(surface);
            let n = noise(self.serial.wrapping_add(17));
            let rise = 11.0 + n * 7.0;
            let spread = 7.5 + width * 0.45;
            let vel = radial * spread
                + Vec3::Y * rise
                + heading * (speed * 0.35).clamp(-12.0, 12.0);
            self.add(
                spray_pos + Vec3::Y * 0.25,
                vel,
                now,
                rise / 72.0,
                1.8 + n * 1.1,
                true,
            );
            self.particles.last_mut().unwrap().motion = Motion::Spray;
            emitted += 1;
        }
        if Self::profile_wake(sim) {
            println!("WAKE_SPRAY tick={} radial={emitted} contact=0", sim.tick);
        }
        emitted
    }
    pub(super) fn hover(
        &mut self,
        sim: &BlastRange,
        u: &sim_core::blast::RangeUnit,
        now: f32,
        remaining: usize,
    ) -> usize {
        if !u.status.alive {
            return 0;
        }
        let centre = point(u.motion.pos);
        let width = u.body.vol.nz as f32 * u.body.mm as f32 / voxel::unit::WORLD_MM as f32;
        if let Some(surface) = water_below(sim, centre, 2, 12) {
            return self.hover_water(sim, u, surface, width, now, remaining);
        }
        if !hover_powered(u) {
            return 0;
        }
        let Some((floor, _)) = dry_floor(sim, centre, 2, 12) else {
            return 0;
        };
        let mut emitted = 0;
        for i in 0..remaining.min(3) {
            let a = now * 2.6 + i as f32 * (std::f32::consts::TAU / 3.0);
            let x = floor + Vec3::new(a.cos(), 0.0, a.sin()) * width * 0.63;
            let Some((pos, m)) = dry_floor(sim, x, 4, 5) else {
                continue;
            };
            if dust_strength(m) == 0.0 {
                continue;
            }
            let r0 = (pos - floor).with_y(0.0);
            let swirl_vel = r0 * 0.65 + Vec3::Y.cross(r0) * 2.6 + Vec3::Y * 2.8;
            self.add_dust(pos, swirl_vel, now, 0.78, width * 0.32, m);
            self.particles.last_mut().unwrap().motion = Motion::Vortex(floor);
            emitted += 1;
        }
        emitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spark_bounces_once_at_the_real_floor_and_front_breaks_over_void() {
        let sim = BlastRange::new(config(false, false));
        let base = point(sim.gun.motion.pos);
        let (floor, _) = dry_floor(&sim, base, 3, 12).unwrap();
        let mut fx = Effects::default();
        fx.add(
            floor + Vec3::Y,
            Vec3::new(1.0, -6.0, 0.0),
            0.0,
            0.8,
            1.0,
            false,
        );
        let p = &mut fx.particles[0];
        plan_bounce(&sim, p);
        let Motion::Bounce { time, at } = p.motion else {
            panic!("expected a floor hit")
        };
        assert!(time > 0.0 && time < 0.25);
        assert!(position(&sim, p, time + 0.01, Vec3::ZERO).unwrap().y > at.y);
        assert!(dry_floor(&sim, Vec3::splat(-100.0), 4, 8).is_none());
    }
    #[test]
    fn water_entry_ripples_are_bounded_and_do_not_mutate_volume() {
        let mut sim = BlastRange::new(config(false, false));
        let mut fx = Effects::default();
        let pos = Vec3::new(120.5, 120.5, 120.5);
        assert!(!fx.water_entry(&sim, pos + Vec3::Y, pos, 0.0));
        sim.water.edit_volume([120, 120, 120], true);
        let hash = sim.state_hash();
        assert!(fx.water_entry(&sim, pos + Vec3::Y, pos - Vec3::Y, 0.0));
        assert!(fx.water_impact(&sim, pos, pos - Vec3::Y, 0.05));
        assert_eq!(fx.particles.len(), BURST_PARTICLES);
        assert!(fx
            .particles
            .iter()
            .all(|p| matches!(p.motion, Motion::Spray)));
        for _ in 0..12 {
            fx.splash(pos, Vec3::X, 0.1, false);
        }
        let mut params = render::gas::GasParams::default();
        fx.publish_surface(&sim, &mut params, 0.3);
        let hits: Vec<_> = fx.shell_splashes(0.3).collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].at, [120.5,121.0,120.5]);
        assert_eq!(params.ripples[0].x, hits[0].at[0]);
        assert_eq!(params.ripples[0].y, hits[0].at[2]);
        let mut player = render::gas::water_waves::Player::default();
        let _ = player.sample(0, &sim.water, 0.3, hits.into_iter());
        assert!(params.ripples.iter().all(|r| r.w > 0.0));
        assert!(
            params.ripples.iter().any(|r| (r.w - 0.64).abs() < 1e-5),
            "wading wakes must never evict ordnance Kind::Splash ripples"
        );
        fx.publish_surface(&sim, &mut params, 4.0);
        assert_eq!(params.ripples, [Vec4::ZERO; 8]);
        assert_eq!(hash, sim.state_hash());
    }

    #[test]
    fn foot_probe_sees_the_wet_bed_but_not_water_under_a_deck() {
        let mut sim = BlastRange::new(config(false, false));
        let (bed, material) = dry_floor(&sim, point(sim.gun.motion.pos), 3, 12).unwrap();
        let [x, y, z] = bed.floor().as_uvec3().to_array();
        assert!(sim.water.edit_volume([x, y, z], true));
        let top = Some(bed + Vec3::Y);
        assert_eq!(water_at_foot(&sim, bed - Vec3::Y), top);
        assert_eq!(water_at_foot(&sim, bed + 3.0 * Vec3::Y), top);
        assert!(water_at_foot(&sim, bed + 4.0 * Vec3::Y).is_none());

        sim.world
            .apply_published_edits(&[voxel::Edit::put(x, y + 1, z, material)], 0);
        assert!(water_at_foot(&sim, bed + Vec3::Y).is_none());
        let hull = bed + 2.0 * Vec3::Y;
        assert!(water_at_foot(&sim, hull).is_none());
        assert!(water_below(&sim, hull, 2, 12).is_none());
        assert!(sim.water.edit_volume([x, y + 2, z], true));
        let flooded = Some(bed + 3.0 * Vec3::Y);
        assert_eq!(water_at_foot(&sim, bed + Vec3::Y), flooded);
        assert_eq!(water_below(&sim, hull, 2, 12), flooded);
        assert!(dry_floor(&sim, hull, 2, 12).is_none());

        // A second layer is published before the old liquid redistributes.
        sim.world
            .apply_published_edits(&[voxel::Edit::put(x, y + 2, z, material)], 0);
        assert!(water_at_foot(&sim, bed + Vec3::Y).is_none());
        assert!(water_below(&sim, hull, 2, 12).is_none());
        assert_eq!(dry_floor(&sim, hull, 2, 12).unwrap().1, material);
    }

    #[test]
    fn hover_over_water_emits_water_spray_and_ripples_without_dirt_dust() {
        use render::gas::ground_detail::{classify_chassis, ChassisClass};
        let mut sim = BlastRange::new(config(false, false));
        let base = point(sim.gun.motion.pos);
        let (floor, _) = dry_floor(&sim, base, 3, 12).expect("open range floor");
        let bx = floor.x.floor() as i32;
        let by = floor.y.floor() as i32;
        let bz = floor.z.floor() as i32;
        // Fill a shallow 5x5x2 water basin directly on the open floor under the hover craft.
        for x in (bx - 2)..=(bx + 2) {
            for z in (bz - 2)..=(bz + 2) {
                for y in by..=(by + 1) {
                    assert!(
                        sim.water.edit_volume([x as u32, y as u32, z as u32], true),
                        "expected water cell insertion at ({x}, {y}, {z})"
                    );
                }
            }
        }
        for kind in [RangeUnitKind::EidolonTank, RangeUnitKind::AegisVortexT1] {
            let mut unit = sim_core::blast::RangeUnit::of_kind(kind, [bx, by + 4, bz]);
            unit.motion.pos = [
                fx::Fx::from_int(bx),
                fx::Fx::from_int(by + 4),
                fx::Fx::from_int(bz),
            ];
            assert_eq!(classify_chassis(&unit), ChassisClass::Hover);
            sim.units = vec![unit];
            let hash = sim.state_hash();

            let mut fx = Effects::default();
            let emitted = fx.hover(&sim, &sim.units[0], 0.5, 8);
            assert!(emitted > 0, "{kind:?} hovering over water must emit spray particles");
            assert_eq!(fx.particles.len(), emitted);
            assert!(
                fx.particles.iter().all(|p| {
                    matches!(p.motion, Motion::Spray)
                        && p.dust_material == 0
                        && !p.burst_dust
                }),
                "{kind:?} over water must emit crisp water spray, never dirt dust"
            );
            assert!(
                fx.timeline
                    .events
                    .iter()
                    .any(|e| matches!(e.kind, Kind::Wake)),
                "{kind:?} over water must push a Kind::Wake ripple event"
            );

            let mut params = render::gas::GasParams::default();
            fx.publish_surface(&sim, &mut params, 0.5);
            assert!(
                params.ripples[0].w > 0.0,
                "{kind:?} over water must publish a water ripple"
            );
            assert_eq!(
                params.pressure,
                [Vec4::ZERO; 8],
                "{kind:?} over water must not emit a dry-ground dust pressure cushion"
            );

            // A real wake must fade on its own timeline. The idle pulse
            // and the source of fresh spray stop as soon as the engine fails.
            let speed = sim.units[0].motion.drive.vel;
            sim.units[0].status.engine = false;
            sim.units[0].motion.drive.vel = fx::Fx::ZERO;
            let old_events = fx.timeline.events.len();
            assert_eq!(fx.hover(&sim, &sim.units[0], 1., 8), 0);
            assert_eq!(fx.timeline.events.len(), old_events);
            assert_eq!(fx.particles.len(), emitted);
            fx.publish_surface(&sim, &mut params, 1.);
            assert_eq!(params.ripples.iter().filter(|r| r.w > 0.).count(), 1);
            assert_eq!(params.ripples[0].z, 0.5);
            fx.publish_surface(&sim, &mut params, 4.);
            assert_eq!(params.ripples, [Vec4::ZERO; 8]);
            assert_eq!(params.pressure, [Vec4::ZERO; 8]);

            // A sliding hull still splashes once, without a stationary pulse.
            let mut drift = Effects::default();
            sim.units[0].motion.drive.vel = fx::Fx::from_int(-10);
            assert_eq!(drift.hover(&sim, &sim.units[0], 4., 8), 4);
            assert_eq!(drift.hover(&sim, &sim.units[0], 4.1, 8), 0);
            assert_eq!(drift.timeline.events.len(), 1);
            assert_eq!(drift.timeline.events[0].kind, Kind::Wake);
            drift.publish_surface(&sim, &mut params, 4.1);
            assert_eq!(params.ripples.iter().filter(|r| r.w > 0.).count(), 1);
            sim.units[0].motion.drive.vel = speed;
            sim.units[0].status.engine = true;

            // Moving the same hover unit over dry terrain must restore dry-ground cushion & dust.
            sim.units[0].motion.pos = [
                fx::Fx::from_int(bx + 16),
                fx::Fx::from_int(by + 2),
                fx::Fx::from_int(bz),
            ];
            let mut dry_fx = Effects::default();
            let dry_emitted = dry_fx.hover(&sim, &sim.units[0], 0.5, 8);
            assert!(dry_emitted > 0);
            assert!(
                dry_fx
                    .particles
                    .iter()
                    .all(|p| matches!(p.motion, Motion::Vortex(_)) && p.dust_material != 0),
                "{kind:?} over dry ground must still emit dust vortex"
            );
            let mut dry_params = render::gas::GasParams::default();
            dry_fx.publish_surface(&sim, &mut dry_params, 0.5);
            assert!(
                dry_params.pressure[0].w < 0.0,
                "{kind:?} over dry ground must publish a dry cushion pressure slot"
            );
            assert_eq!(dry_params.ripples, [Vec4::ZERO; 8]);
            sim.units[0].status.engine = false;
            assert_eq!(dry_fx.hover(&sim, &sim.units[0], 1., 8), 0);
            dry_fx.publish_surface(&sim, &mut dry_params, 1.);
            assert_eq!(dry_params.pressure, [Vec4::ZERO; 8]);
            sim.units[0].status.engine = true;
            sim.units[0].motion.pos = [
                fx::Fx::from_int(bx),
                fx::Fx::from_int(by + 4),
                fx::Fx::from_int(bz),
            ];
            assert_eq!(hash, sim.state_hash());
        }
    }
}
