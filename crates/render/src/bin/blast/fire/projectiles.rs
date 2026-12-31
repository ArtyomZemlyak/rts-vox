//! Screen-sized, depth-tested strategic ammunition dots. Presentation only.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    eye: Vec3,
    rotation: Quat,
    height: f32,
    aspect: f32,
    pixel: f32,
    near: f32,
    far: f32,
}
impl View {
    pub(super) fn world_per_pixel(self) -> f32 {
        self.pixel
    }
    pub fn camera(transform: &Transform, camera: &Camera, projection: &Projection) -> Option<Self> {
        let Projection::Orthographic(p) = projection else {
            return None;
        };
        let size = camera.logical_viewport_size()?;
        if size.x <= 0.0 || size.y <= 0.0 {
            return None;
        }
        // Framing changes the mode before Bevy refreshes projection.area.
        let height = match p.scaling_mode {
            bevy::camera::ScalingMode::FixedVertical { viewport_height } => {
                viewport_height * p.scale
            }
            _ => p.area.height(),
        };
        if !height.is_finite() || height <= 0.0 {
            return None;
        }
        Some(Self {
            eye: transform.translation,
            rotation: transform.rotation,
            height,
            aspect: size.x / size.y,
            pixel: height / size.y,
            near: p.near,
            far: p.far,
        })
    }
    fn alpha(self, edge: f32) -> f32 {
        let projected = edge / self.pixel;
        // Fade both ends: no enlarged dots at close range, and no sea of
        // tiny machine-gun bullets at the furthest strategic scales.
        smooth01((projected - 0.08) / 0.12) * (1.0 - smooth01((projected - 0.7) / 1.8))
    }
    fn visible(self, at: Vec3) -> bool {
        let p = self.rotation.inverse() * (at - self.eye);
        let margin = self.pixel * 3.0;
        -p.z >= self.near
            && -p.z <= self.far
            && p.x.abs() <= self.height * self.aspect * 0.5 + margin
            && p.y.abs() <= self.height * 0.5 + margin
    }
    fn dot(self, mesh: &mut MeshBuf, at: Vec3, edge: f32) {
        let alpha = self.alpha(edge);
        if alpha <= 0.001 || !self.visible(at) {
            return;
        }
        let right = self.rotation * Vec3::X;
        let up = self.rotation * Vec3::Y;
        let normal = self.rotation * Vec3::Z;
        for (diameter, colour) in [
            (4.2, [1.1, 0.55, 0.025, alpha * 0.25]),
            (2.8, [2.0, 1.45, 0.055, alpha * 0.95]),
        ] {
            let r = right * (self.pixel * diameter * 0.5);
            let u = up * (self.pixel * diameter * 0.5);
            let start = mesh.pos.len() as u32;
            for p in [at - r - u, at + r - u, at + r + u, at - r + u] {
                mesh.pos.push(p.to_array());
                mesh.nrm.push(normal.to_array());
                mesh.col.push(colour);
            }
            mesh.idx
                .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        }
    }
}
pub(super) fn append(
    mesh: &mut MeshBuf,
    sim: &BlastRange,
    view: View,
    fraction: f32,
    single: (Option<Vec3>, f32),
) {
    let fraction = fraction.clamp(0.0, 1.0);
    if sim.battle_mode() {
        for round in &sim.battle.rounds {
            let edge = match round.weapon {
                BattleWeapon::MachineGun => 0.7,
                BattleWeapon::Flame => 2.4,
                BattleWeapon::Canister => 2.1,
                BattleWeapon::Siege => 3.2,
                BattleWeapon::Nuclear => 8.0,
                BattleWeapon::Blast | BattleWeapon::Kinetic => 2.0,
                BattleWeapon::Energy => 4.0,
                BattleWeapon::Annihilation => 6.0,
                BattleWeapon::Laser | BattleWeapon::Lightning => continue,
            };
            view.dot(
                mesh,
                point(round.previous).lerp(point(round.pos), fraction),
                edge,
            );
        }
    } else if sim.config.delivery == Delivery::MachineGun {
        for round in &sim.streams.rounds {
            let head = point(round.pos);
            // Straight bullet interpolation stays behind the surviving head.
            let tail = head - point(round.velocity) / sim_core::TICKS_PER_SECOND as f32;
            view.dot(mesh, tail.lerp(head, fraction), 0.7);
        }
    } else if matches!(sim.config.delivery, Delivery::Blast | Delivery::Kinetic) {
        if let Some(shell) = sim.shell {
            let head = point(shell);
            view.dot(
                mesh,
                single.0.unwrap_or(head).lerp(head, fraction),
                single.1,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(pixel: f32) -> View {
        View {
            eye: Vec3::new(0.0, 0.0, 1000.0),
            rotation: Quat::IDENTITY,
            height: pixel * 720.0,
            aspect: 16.0 / 9.0,
            pixel,
            near: 1.0,
            far: 4000.0,
        }
    }
    #[test]
    fn live_shell_dot_interpolates_without_changing_sim_and_disappears_on_contact() {
        let mut sim = BlastRange::new(weapon_config(false, false, 1000, Delivery::Kinetic));
        for _ in 0..120 {
            sim.step();
            if sim.shell.is_some() {
                break;
            }
        }
        let head = point(sim.shell.expect("live solid round"));
        let tail = head - Vec3::new(12.0, 0.0, 0.0);
        let mut camera = view(5.0);
        camera.eye = head + Vec3::Z * 100.0;
        let hash = sim.state_hash();
        let mut mesh = MeshBuf::default();
        append(&mut mesh, &sim, camera, 0.25, (Some(tail), 2.0));
        assert_eq!(mesh.pos.len(), 8);
        let centre = mesh.pos[..4].iter().map(|&p| Vec3::from(p)).sum::<Vec3>() / 4.0;
        assert!(centre.distance(tail.lerp(head, 0.25)) < 0.001);
        assert_eq!(sim.state_hash(), hash);
        for _ in 0..240 {
            sim.step();
            if sim.impact.is_some() {
                break;
            }
        }
        assert!(sim.impact.is_some());
        let mut after = MeshBuf::default();
        append(&mut after, &sim, camera, 0.5, (Some(tail), 2.0));
        assert!(
            after.is_empty(),
            "contact must not leave a strategic dot behind"
        );
    }
    #[test]
    fn frozen_frame_key_changes_on_camera_resize_pan_or_toggle() {
        let v = view(5.0);
        let frame = (10.0, Some(v), true);
        assert_ne!(frame, (10.0, Some(v), false));
        let mut resized = v;
        resized.pixel *= 2.0;
        assert_ne!(frame, (10.0, Some(resized), true));
        let mut moved = v;
        moved.eye.x += 1.0;
        assert_ne!(frame, (10.0, Some(moved), true));
    }
    #[test]
    fn zoomed_small_layout_keeps_the_projectile_inside_the_camera_far_plane() {
        assert_eq!(framing_far(1200.0, Vec3::Z * 600.0, 300.0, 192), 1200.0);
        let distance = 2400.0;
        let mut camera = view(5.0);
        camera.eye = Vec3::Z * distance;
        camera.far = 1200.0;
        assert!(!camera.visible(Vec3::ZERO));
        camera.far = framing_far(1200.0, camera.eye, camera.height, 192);
        assert!(camera.visible(Vec3::ZERO));
        assert_eq!(
            framing_far(30_000.0, Vec3::Z * 9000.0, 11000.0, 192),
            30_000.0
        );
    }
    #[test]
    fn strategic_dots_keep_screen_size_and_filter_small_ammunition_first() {
        assert_eq!(view(0.1).alpha(2.0), 0.0);
        assert!(view(1.0).alpha(2.0) > 0.1);
        assert_eq!(view(10.0).alpha(0.7), 0.0);
        assert!(view(10.0).alpha(2.0) > 0.99);
        assert_eq!(view(100.0).alpha(6.0), 0.0);
        for pixel in [1.0, 5.0, 10.0] {
            let mut buf = MeshBuf::default();
            view(pixel).dot(&mut buf, Vec3::ZERO, 2.0);
            assert_eq!(buf.pos.len(), 8);
            assert!(((buf.pos[1][0] - buf.pos[0][0]) / pixel - 4.2).abs() < 0.001);
        }
        assert!(!view(1.0).visible(Vec3::new(0.0, 0.0, 1001.0)));
        assert!(!view(1.0).visible(Vec3::new(3000.0, 0.0, 0.0)));
    }
}

/// Use only spare tiled slots. Iteration order breaks ties deterministically.
pub(super) fn prev_skimming_positions(params: &render::gas::GasParams) -> ([Vec3; 4], usize) {
    let mut positions = [Vec3::ZERO; 4];
    let mut n = 0usize;
    for src in &params.energy_sources {
        if (src.weapon.x - 4.0).abs() < 0.01 && src.energy.w > 0.0 && n < 4 {
            positions[n] = src.energy.truncate();
            n += 1;
        }
    }
    (positions, n)
}

#[cfg(test)]
pub(super) fn skimming_lights(
    sim: &BlastRange,
    events: &timeline::Timeline,
    params: &mut render::gas::GasParams,
    count: usize,
    fraction: f32,
) -> usize {
    skimming_lights_with_incumbents(sim, events, params, count, fraction, &([Vec3::ZERO; 4], 0))
}

pub(super) fn skimming_lights_with_incumbents(
    sim: &BlastRange,
    events: &timeline::Timeline,
    params: &mut render::gas::GasParams,
    count: usize,
    fraction: f32,
    incumbents: &([Vec3; 4], usize),
) -> usize {
    use render::gas::{EnergySource, ENERGY_SOURCES};
    let limit = (ENERGY_SOURCES - count).min(4);
    if limit == 0 {
        return 0;
    }
    let now = timeline::seconds(sim.tick, fraction);
    let mut best = [(f32::NEG_INFINITY, EnergySource::default()); 4];
    let mut offer = |at: Vec3, strength: f32, colour: Vec3| {
        let mut score = strength / (400.0 + at.distance_squared(params.camera.truncate()));
        if incumbents.0[..incumbents.1]
            .iter()
            .any(|&prev| prev.distance_squared(at) < 49.0)
        {
            score *= 1.24;
        }
        let index = best.partition_point(|(s, _)| *s >= score);
        if index >= limit {
            return;
        }
        best[index..limit].rotate_right(1);
        best[index] = (
            score,
            EnergySource {
                energy: at.extend(strength),
                beam: Vec4::ZERO,
                control: colour.extend(1.0),
                weapon: Vec4::new(4.0, now, 0.0, 0.0),
            },
        );
    };
    for r in &sim.battle.rounds {
        if !matches!(
            r.weapon,
            BattleWeapon::Blast
                | BattleWeapon::Kinetic
                | BattleWeapon::Canister
                | BattleWeapon::Siege
        ) {
            continue;
        }
        let at = point(r.previous).lerp(point(r.pos), fraction);
        let rail = r.weapon == BattleWeapon::Kinetic;
        offer(
            at,
            if r.weapon == BattleWeapon::Siege {
                1.2
            } else {
                0.87
            },
            if rail {
                Vec3::new(0.55, 0.82, 1.0)
            } else {
                Vec3::new(1.0, 0.48, 0.12)
            },
        );
    }
    for e in events
        .events
        .iter()
        .rev()
        .take_while(|e| now - e.born < 0.09)
    {
        if e.kind == timeline::Kind::Muzzle && (e.source as usize) < sim.units.len() {
            offer(
                e.at + e.axis * 2.0,
                1.2 * (1.0 - smooth01((now - e.born) / 0.09)),
                Vec3::new(1.0, 0.56, 0.16),
            );
        }
    }
    let used = best
        .iter()
        .take_while(|(score, _)| score.is_finite())
        .count();
    for (slot, (_, light)) in params.energy_sources[count..]
        .iter_mut()
        .zip(best)
        .take(used)
    {
        *slot = light;
    }
    used
}

pub(super) fn round_born_this_tick(events: &timeline::Timeline, tick: u32, start: Vec3) -> bool {
    let tick_start = timeline::seconds(tick, 0.0);
    events
        .events
        .iter()
        .rev()
        .take_while(|e| tick_start - e.born <= 0.06)
        .any(|e| {
            e.kind == timeline::Kind::Muzzle
                && tick_start >= e.born - 0.005
                && e.at.distance_squared(start) < 25.0
        })
}

pub(super) fn ribbons(
    out: &mut MeshBuf,
    sim: &BlastRange,
    events: &timeline::Timeline,
    eye: Vec3,
    fraction: f32,
    pixel: f32,
) {
    for round in sim.battle.rounds.iter().take(TRACER_CAP) {
        let colour = match round.weapon {
            BattleWeapon::Energy => Vec3::new(0.35, 2.4, 6.0),
            BattleWeapon::Kinetic => Vec3::new(2.6, 4.6, 6.5),
            BattleWeapon::Blast | BattleWeapon::Canister | BattleWeapon::Siege => {
                Vec3::new(5.5, 2.1, 0.4)
            }
            _ => continue,
        };
        let start = point(round.previous);
        let delta = point(round.pos) - start;
        let head = start + delta * fraction;
        let tail_reach = if round_born_this_tick(events, sim.tick, start) {
            fraction.min(0.44)
        } else {
            0.44
        };
        let tail = head - delta.clamp_length_max(60.0 / 0.44) * tail_reach;
        if (head - tail).length_squared() < 1e-4 {
            continue;
        }
        let w = (pixel * 0.8).max(if round.weapon == BattleWeapon::Energy {
            1.2
        } else {
            0.48
        });
        let fade = 1.0 - smooth01((pixel - 0.8) / 1.8);
        if fade <= 0.0 {
            continue;
        }
        render::splat::streak(
            out,
            tail,
            head,
            eye,
            w * 3.1,
            colour.extend(0.21 * fade).to_array(),
        );
        render::splat::streak(
            out,
            tail.lerp(head, 0.12),
            head,
            eye,
            w,
            colour.extend(0.86 * fade).to_array(),
        );
    }
}

#[cfg(test)]
mod ribbon_and_skimming_tests {
    use super::*;

    #[test]
    fn mid_flight_ribbons_keep_constant_length_at_zero_fraction_tick_boundary() {
        let layout = effects_battle_layout();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.start_battle().unwrap();
        assert!(sim.battle_order(0, sim_core::blast::battle::Order::Attack(1), None));
        sim.battle.actors[1].order = sim_core::blast::battle::Order::Hold;
        let mut fx = Effects::default();
        fx.before(&sim);
        for _ in 0..160 {
            sim.step();
            fx.capture(&sim);
            if sim.battle.rounds.iter().any(|r| r.pos != r.previous) {
                break;
            }
        }
        assert!(
            sim.battle.rounds.iter().any(|r| r.pos != r.previous),
            "expected moving round on first flight tick"
        );
        let eye = Vec3::new(300.0, 24.0, 4000.0);
        let max_quad_len = |b: &MeshBuf| {
            b.pos
                .chunks_exact(4)
                .map(|q| {
                    (0..4)
                        .map(|i| Vec3::from(q[i]).distance(Vec3::from(q[(i + 1) % 4])))
                        .fold(0.0f32, f32::max)
                })
                .fold(0.0f32, f32::max)
        };
        // First flight tick from muzzle: fraction=0.0 clamps tail to muzzle (0 length, no rear poke).
        let mut birth_zero = MeshBuf::default();
        ribbons(&mut birth_zero, &sim, &fx.timeline, eye, 0.0, 0.4);
        assert!(
            max_quad_len(&birth_zero) < 0.05,
            "muzzle-exit ribbon at fraction=0 must not extend behind muzzle, got {}",
            max_quad_len(&birth_zero)
        );

        // Next tick (mid-flight): fraction=0.0 must preserve full ribbon length instead of collapsing to 0!
        sim.step();
        fx.capture(&sim);
        assert!(!sim.battle.rounds.is_empty(), "round should remain in flight on mid-flight tick");
        let mut flight_zero = MeshBuf::default();
        let mut flight_mid = MeshBuf::default();
        ribbons(&mut flight_zero, &sim, &fx.timeline, eye, 0.0, 0.4);
        ribbons(&mut flight_mid, &sim, &fx.timeline, eye, 0.5, 0.4);
        assert!(
            max_quad_len(&flight_zero) > 6.0
                && (max_quad_len(&flight_zero) - max_quad_len(&flight_mid)).abs() < 0.05,
            "mid-flight ribbon collapsed at tick boundary: zero={} mid={}",
            max_quad_len(&flight_zero),
            max_quad_len(&flight_mid)
        );
    }

    #[test]
    fn skimming_lights_use_camera_focus_and_incumbent_hysteresis() {
        let layout = effects_battle_layout();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.tick = 20;
        let now = timeline::seconds(sim.tick, 0.5);
        // Fill 23 primary slots so only 1 spare skimming slot (`ENERGY_SOURCES - 23 == 1`) competes.
        let count = render::gas::ENERGY_SOURCES - 1;
        let focus = Vec3::new(400.0, 20.0, 300.0);
        let mut events = timeline::Timeline::default();
        events.push(
            timeline::Kind::Muzzle,
            0,
            Vec3::new(379.0, 22.0, 300.0),
            Vec3::X,
            1.0,
            now - 0.01,
        );
        events.push(
            timeline::Kind::Muzzle,
            1,
            Vec3::new(10.0, 22.0, 10.0),
            Vec3::X,
            1.0,
            now - 0.01,
        );
        let mut params = render::gas::GasParams::default();
        params.camera = focus.extend(1.0);
        let none = ([Vec3::ZERO; 4], 0);
        assert_eq!(
            skimming_lights_with_incumbents(&sim, &events, &mut params, count, 0.5, &none),
            1
        );
        assert!(
            params.energy_sources[count].energy.truncate().distance(focus) < 25.0,
            "skimming light must select muzzle near active camera focus, not origin (0,0,0)"
        );

        // Add an almost-tied challenger at distance 18u while incumbent is at distance 19u:
        // incumbent hysteresis keeps the incumbent slot rather than strobing.
        let inc = prev_skimming_positions(&params);
        let mut events2 = timeline::Timeline::default();
        events2.push(
            timeline::Kind::Muzzle,
            0,
            Vec3::new(379.0, 22.0, 300.0),
            Vec3::X,
            1.0,
            now - 0.01,
        );
        events2.push(
            timeline::Kind::Muzzle,
            1,
            Vec3::new(416.0, 22.0, 300.0),
            Vec3::X,
            1.0,
            now - 0.01,
        );
        assert_eq!(
            skimming_lights_with_incumbents(&sim, &events2, &mut params, count, 0.5, &inc),
            1
        );
        assert!(
            (params.energy_sources[count].energy.x - 381.0).abs() < 1.0,
            "incumbent slot hysteresis must hold against a marginal challenger"
        );
    }
}
